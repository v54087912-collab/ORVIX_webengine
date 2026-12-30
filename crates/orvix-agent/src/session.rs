//! Headless browser session engine tying together networking, DOM, CSS, layout, and screenshots.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use orvix_dom::{
    apply_styles_subtree, apply_styles_with_compiled, build_form_submission,
    build_snapshot_with_options, compile_stylesheet, extract_ddg_results, extract_links_only,
    extract_selector_content, extract_structured_data, format_agent_snapshot, is_spa_shell,
    parse_html, resolve_url, set_input_value, url_encode, CompiledStylesheet, Document,
    ExtractMode, ExtractOptions, NodeId, NodeKind, PageSnapshot, SearchResult,
};
use orvix_js::{JsConfig, JsError, JsRuntime, JsStats};
use orvix_layout::{draw_chrome_bar, render_layout, LayoutResult};
#[cfg(not(feature = "visual"))]
use orvix_layout::layout_document;
#[cfg(feature = "visual")]
use orvix_layout::{decode_image_bytes, layout_document_with_images, ImageStore};
use orvix_net::{
    decode_text, encode_form, CookieJar, HttpClient, NetError, PrivacyPolicy, ProxyConfig,
    ResourceKind, Response, RuntimeProfile, SharedConnPool, SharedDnsCache, SharedRateLimiter,
};

use crate::captcha::{CaptchaConfig, CaptchaDetection};
use crate::json::{parse_json, JsonValue};

/// Maximum number of external stylesheets fetched per page.
const MAX_EXTERNAL_STYLESHEETS: usize = 16;
/// Maximum byte size allowed per external stylesheet.
const MAX_STYLESHEET_BYTES: usize = 512 * 1024;
/// Maximum entries kept in the in-memory stylesheet cache.
const MAX_STYLESHEET_CACHE_ENTRIES: usize = 64;

/// Cached stylesheet storing raw text plus its compiled index for the last viewport width.
#[derive(Clone, Debug)]
pub struct CachedStylesheet {
    pub raw: Arc<str>,
    pub compiled_viewport: u32,
    pub compiled: Arc<CompiledStylesheet>,
}

/// Thread-safe stylesheet cache shared across parallel crawl workers.
pub type SharedStylesheetCache = Arc<Mutex<HashMap<String, CachedStylesheet>>>;

/// Default QuickJS-ng soft memory limit per page runtime (in MiB).
pub const DEFAULT_JS_MEM_MB: usize = 64;
/// Default QuickJS-ng auto-escalation ceiling (in MiB). Lower on Android to protect device RAM.
pub const DEFAULT_JS_MEM_MAX_MB: usize = if cfg!(target_os = "android") { 128 } else { 256 };
/// Default QuickJS-ng per-turn execution timeout (in ms).
pub const DEFAULT_JS_TIMEOUT_MS: u64 = 8000;
/// Maximum number of OOM escalation retry steps per navigation (e.g., 64 -> 128 -> 256 MB).
const MAX_JS_OOM_ESCALATIONS: usize = 2;

fn is_js_oom_error(err: Option<&str>) -> bool {
    let Some(msg) = err else {
        return false;
    };
    let lower = msg.to_ascii_lowercase();
    lower.contains("memory limit exceeded") || lower.contains("out of memory")
}

fn did_js_hit_oom(stats: &JsStats, limit_mb: usize) -> bool {
    if is_js_oom_error(stats.last_error.as_deref()) {
        return true;
    }
    if stats.scripts_failed == 0 || limit_mb == 0 {
        return false;
    }
    let limit_bytes = limit_mb.saturating_mul(1024 * 1024);
    if stats.memory_used_bytes.saturating_mul(100) < limit_bytes.saturating_mul(85) {
        return false;
    }
    match stats.last_error.as_deref().map(|s| s.trim().to_ascii_lowercase()) {
        None => true,
        Some(ref s) => {
            s.contains("null")
                || s.is_empty()
                || s.contains("out of memory")
                || s.contains("memory limit")
        }
    }
}

/// Sample a framebuffer to detect blank/nearly-uniform renders (e.g. unhydrated white SPAs).
pub fn is_blank_framebuffer(pixels: &[u8], width: u32, height: u32) -> bool {
    let total_pixels = (width as usize).saturating_mul(height as usize);
    if total_pixels == 0 || pixels.len() < 4 {
        return true;
    }
    let step = (total_pixels / 4096).max(1);
    let r0 = pixels[0];
    let g0 = pixels[1];
    let b0 = pixels[2];
    let a0 = pixels[3];
    let mut sampled = 0usize;
    let mut matching = 0usize;
    let mut idx = 0usize;
    while idx < total_pixels {
        let off = idx * 4;
        if off + 3 >= pixels.len() {
            break;
        }
        sampled += 1;
        if pixels[off] == r0
            && pixels[off + 1] == g0
            && pixels[off + 2] == b0
            && pixels[off + 3] == a0
        {
            matching += 1;
        }
        idx += step;
    }
    if sampled == 0 {
        return true;
    }
    matching * 1000 >= sampled * 995
}

/// Configuration for a `BrowserSession`, mirroring `PrivacyPolicy` plus viewport & CSS options.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub profile: RuntimeProfile,
    pub block_trackers: bool,
    pub strip_tracking_params: bool,
    pub https_only: bool,
    pub allow_local_http: bool,
    pub allow_http: bool,
    pub block_third_party_cookies: bool,
    pub send_dnt_gpc: bool,
    pub max_redirects: usize,
    pub max_response_bytes: usize,
    pub timeout_secs: u64,
    pub user_agent: String,
    pub custom_blocked_domains: Vec<String>,
    pub viewport: (u32, u32),
    pub fetch_stylesheets: bool,
    pub skip_css_cascade: bool,
    pub main_only: bool,
    pub skip_interactive: bool,
    pub extract_mode: ExtractMode,
    pub keep_history: bool,
    pub build_snapshot_on_nav: bool,
    pub enable_js: bool,
    pub js_memory_limit_mb: usize,
    pub js_memory_max_mb: usize,
    pub js_timeout_ms: u64,
    /// Optional persistent Netscape-format cookie jar file (loaded on start, saved after navigations).
    pub cookie_jar_path: Option<String>,
    /// Optional forward proxy (`http://` CONNECT or `socks5://`).
    pub proxy: Option<ProxyConfig>,
    /// Minimum delay between requests to the same host (0 = unlimited; Retry-After still honored).
    pub rate_limit_ms: u64,
    /// Optional CAPTCHA solver configuration (opt-in; without it manual tokens still work).
    pub captcha: Option<CaptchaConfig>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        let policy = PrivacyPolicy::default();
        Self {
            profile: policy.profile,
            block_trackers: policy.block_trackers,
            strip_tracking_params: policy.strip_tracking_params,
            https_only: policy.https_only,
            allow_local_http: policy.allow_local_http,
            allow_http: policy.allow_http,
            block_third_party_cookies: policy.block_third_party_cookies,
            send_dnt_gpc: policy.send_dnt_gpc,
            max_redirects: policy.max_redirects,
            max_response_bytes: policy.max_response_bytes,
            timeout_secs: policy.timeout_secs,
            user_agent: policy.user_agent,
            custom_blocked_domains: policy.custom_blocked_domains,
            viewport: (1024, 768),
            fetch_stylesheets: true,
            skip_css_cascade: false,
            main_only: false,
            skip_interactive: false,
            extract_mode: ExtractMode::Both,
            keep_history: true,
            build_snapshot_on_nav: true,
            enable_js: false,
            js_memory_limit_mb: DEFAULT_JS_MEM_MB,
            js_memory_max_mb: DEFAULT_JS_MEM_MAX_MB,
            js_timeout_ms: DEFAULT_JS_TIMEOUT_MS,
            cookie_jar_path: None,
            proxy: None,
            rate_limit_ms: 0,
            captcha: None,
        }
    }
}

impl SessionConfig {
    /// Session defaults for a runtime profile (`privacy` keeps JS off; `compat` turns JS on).
    pub fn for_profile(profile: RuntimeProfile) -> Self {
        let policy = PrivacyPolicy::for_profile(profile);
        Self {
            profile,
            block_trackers: policy.block_trackers,
            strip_tracking_params: policy.strip_tracking_params,
            https_only: policy.https_only,
            allow_local_http: policy.allow_local_http,
            allow_http: policy.allow_http,
            block_third_party_cookies: policy.block_third_party_cookies,
            send_dnt_gpc: policy.send_dnt_gpc,
            max_redirects: policy.max_redirects,
            max_response_bytes: policy.max_response_bytes,
            timeout_secs: policy.timeout_secs,
            user_agent: policy.user_agent,
            custom_blocked_domains: policy.custom_blocked_domains,
            viewport: (1024, 768),
            fetch_stylesheets: profile.default_fetch_css(),
            skip_css_cascade: profile == RuntimeProfile::Ai,
            main_only: profile == RuntimeProfile::Ai,
            skip_interactive: profile == RuntimeProfile::Ai,
            extract_mode: ExtractMode::Both,
            keep_history: true,
            build_snapshot_on_nav: true,
            enable_js: profile.default_enable_js(),
            js_memory_limit_mb: DEFAULT_JS_MEM_MB,
            js_memory_max_mb: DEFAULT_JS_MEM_MAX_MB,
            js_timeout_ms: DEFAULT_JS_TIMEOUT_MS,
            cookie_jar_path: None,
            proxy: None,
            rate_limit_ms: 0,
            captcha: None,
        }
    }

    pub fn to_privacy_policy(&self) -> PrivacyPolicy {
        PrivacyPolicy {
            profile: self.profile,
            block_trackers: self.block_trackers,
            strip_tracking_params: self.strip_tracking_params,
            https_only: self.https_only && !self.allow_http,
            allow_local_http: self.allow_local_http,
            allow_http: self.allow_http,
            block_third_party_cookies: self.block_third_party_cookies,
            send_dnt_gpc: self.send_dnt_gpc,
            max_redirects: self.max_redirects,
            max_response_bytes: self.max_response_bytes,
            timeout_secs: self.timeout_secs,
            user_agent: self.user_agent.clone(),
            custom_blocked_domains: self.custom_blocked_domains.clone(),
            proxy: self.proxy.clone(),
            rate_limit_ms: self.rate_limit_ms,
        }
    }
}

/// Errors returned by `BrowserSession` and the control protocol.
#[derive(Debug)]
pub enum AgentError {
    Net(NetError),
    Js(JsError),
    Io(std::io::Error),
    NoDocument,
    InvalidRef(usize),
    NotFound(String),
    NoForm(String),
    InvalidHistory(String),
    InvalidInput(String),
    UnsupportedFormat(String),
    RefusedBind(String),
    HttpRejected {
        status: u16,
        status_text: String,
        snippet: String,
    },
}

impl fmt::Display for AgentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AgentError::Net(e) => write!(f, "network error: {}", e),
            AgentError::Js(e) => write!(f, "{}", e),
            AgentError::Io(e) => write!(f, "I/O error: {}", e),
            AgentError::NoDocument => write!(f, "no document loaded"),
            AgentError::InvalidRef(r) => write!(f, "invalid element ref [{}]", r),
            AgentError::NotFound(msg) => write!(f, "not found: {}", msg),
            AgentError::NoForm(msg) => write!(f, "no form found: {}", msg),
            AgentError::InvalidHistory(msg) => write!(f, "history error: {}", msg),
            AgentError::InvalidInput(msg) => write!(f, "invalid input: {}", msg),
            AgentError::UnsupportedFormat(fmt_name) => {
                write!(f, "unsupported format: {}", fmt_name)
            }
            AgentError::RefusedBind(msg) => write!(f, "refused bind address: {}", msg),
            AgentError::HttpRejected {
                status,
                status_text,
                snippet,
            } => {
                write!(
                    f,
                    "form submission rejected: HTTP {} {}",
                    status, status_text
                )?;
                if !snippet.is_empty() {
                    write!(f, " ({})", snippet)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for AgentError {}

impl From<NetError> for AgentError {
    fn from(e: NetError) -> Self {
        AgentError::Net(e)
    }
}

impl From<JsError> for AgentError {
    fn from(e: JsError) -> Self {
        AgentError::Js(e)
    }
}

impl From<std::io::Error> for AgentError {
    fn from(e: std::io::Error) -> Self {
        AgentError::Io(e)
    }
}

/// A saved navigation history entry (kept strictly in memory).
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub url: String,
    pub status: u16,
    pub body: Vec<u8>,
    pub content_type: String,
    pub is_tls: bool,
    pub was_upgraded_https: bool,
    pub stylesheets: Vec<String>,
    pub css_skipped_count: usize,
}

/// Security, privacy, DOM, and memory statistics for a session.
#[derive(Debug, Clone)]
pub struct SessionStats {
    pub url: String,
    pub status: u16,
    pub is_tls: bool,
    pub was_upgraded_https: bool,
    pub blocked_requests: usize,
    pub blocked_urls: Vec<String>,
    pub stripped_params: usize,
    pub stylesheets_loaded: usize,
    pub stylesheets_skipped: usize,
    pub node_count: usize,
    pub element_count: usize,
    pub history_len: usize,
    pub history_index: Option<usize>,
    pub viewport: (u32, u32),
    pub rss_kb: u64,
    pub js_enabled: bool,
    pub js_scripts_run: usize,
    pub js_scripts_blocked: usize,
    pub js_scripts_failed: usize,
    pub js_events_dispatched: usize,
    pub js_fetch_requests: usize,
    pub js_fetch_blocked: usize,
    pub js_console_messages: usize,
    pub js_memory_used_bytes: usize,
    pub js_memory_limit_mb: usize,
    pub js_memory_max_mb: usize,
    pub js_memory_escalated: bool,
    pub js_last_error: Option<String>,
}

impl SessionStats {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object(vec![
            ("url", JsonValue::string(&self.url)),
            ("status", JsonValue::Number(self.status as f64)),
            ("is_tls", JsonValue::Bool(self.is_tls)),
            ("was_upgraded_https", JsonValue::Bool(self.was_upgraded_https)),
            (
                "blocked_requests",
                JsonValue::Number(self.blocked_requests as f64),
            ),
            (
                "blocked_urls",
                JsonValue::Array(
                    self.blocked_urls
                        .iter()
                        .map(|u| JsonValue::string(u))
                        .collect(),
                ),
            ),
            (
                "stripped_params",
                JsonValue::Number(self.stripped_params as f64),
            ),
            (
                "stylesheets_loaded",
                JsonValue::Number(self.stylesheets_loaded as f64),
            ),
            (
                "stylesheets_skipped",
                JsonValue::Number(self.stylesheets_skipped as f64),
            ),
            ("node_count", JsonValue::Number(self.node_count as f64)),
            ("element_count", JsonValue::Number(self.element_count as f64)),
            ("history_len", JsonValue::Number(self.history_len as f64)),
            (
                "history_index",
                match self.history_index {
                    Some(i) => JsonValue::Number(i as f64),
                    None => JsonValue::Null,
                },
            ),
            (
                "viewport",
                JsonValue::object(vec![
                    ("width", JsonValue::Number(self.viewport.0 as f64)),
                    ("height", JsonValue::Number(self.viewport.1 as f64)),
                ]),
            ),
            ("rss_kb", JsonValue::Number(self.rss_kb as f64)),
            ("js_enabled", JsonValue::Bool(self.js_enabled)),
            (
                "js_scripts_run",
                JsonValue::Number(self.js_scripts_run as f64),
            ),
            (
                "js_scripts_blocked",
                JsonValue::Number(self.js_scripts_blocked as f64),
            ),
            (
                "js_scripts_failed",
                JsonValue::Number(self.js_scripts_failed as f64),
            ),
            (
                "js_events_dispatched",
                JsonValue::Number(self.js_events_dispatched as f64),
            ),
            (
                "js_fetch_requests",
                JsonValue::Number(self.js_fetch_requests as f64),
            ),
            (
                "js_fetch_blocked",
                JsonValue::Number(self.js_fetch_blocked as f64),
            ),
            (
                "js_console_messages",
                JsonValue::Number(self.js_console_messages as f64),
            ),
            (
                "js_memory_used_bytes",
                JsonValue::Number(self.js_memory_used_bytes as f64),
            ),
            (
                "js_memory_limit_mb",
                JsonValue::Number(self.js_memory_limit_mb as f64),
            ),
            (
                "js_memory_max_mb",
                JsonValue::Number(self.js_memory_max_mb as f64),
            ),
            (
                "js_memory_escalated",
                JsonValue::Bool(self.js_memory_escalated),
            ),
            (
                "js_last_error",
                self.js_last_error
                    .as_deref()
                    .map(JsonValue::string)
                    .unwrap_or(JsonValue::Null),
            ),
        ])
    }
}

/// Read current process resident set size (RSS) in KiB (Linux `/proc` + Windows Win32).
pub fn read_rss_kb() -> u64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn K32GetProcessMemoryInfo(
                process: *mut std::ffi::c_void,
                ppsmemcounters: *mut ProcessMemoryCounters,
                cb: u32,
            ) -> i32;
        }
        unsafe {
            let mut counters = ProcessMemoryCounters {
                cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
                page_fault_count: 0,
                peak_working_set_size: 0,
                working_set_size: 0,
                quota_peak_paged_pool_usage: 0,
                quota_paged_pool_usage: 0,
                quota_peak_non_paged_pool_usage: 0,
                quota_non_paged_pool_usage: 0,
                pagefile_usage: 0,
                peak_pagefile_usage: 0,
            };
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) != 0 {
                return (counters.working_set_size / 1024) as u64;
            }
        }
        return 0;
    }
    #[cfg(not(windows))]
    {
        if let Ok(statm) = fs::read_to_string("/proc/self/statm") {
            if let Some(pages_str) = statm.split_whitespace().nth(1) {
                if let Ok(pages) = pages_str.parse::<u64>() {
                    if let Ok(status) = fs::read_to_string("/proc/self/status") {
                        for line in status.lines() {
                            if let Some(rest) = line.strip_prefix("VmRSS:") {
                                if let Some(kb_str) = rest.split_whitespace().next() {
                                    if let Ok(kb) = kb_str.parse::<u64>() {
                                        return kb;
                                    }
                                }
                            }
                        }
                    }
                    return pages.saturating_mul(4);
                }
            }
        }
        0
    }
}

/// Headless browser session managing HTTP client, history, DOM, snapshot, and layout.
pub struct BrowserSession {
    pub client: HttpClient,
    pub js: Option<JsRuntime>,
    pub history: Vec<HistoryEntry>,
    pub history_idx: Option<usize>,
    pub doc: Option<Document>,
    pub snapshot: Option<PageSnapshot>,
    pub layout: Option<LayoutResult>,
    pub viewport: (u32, u32),
    pub current_url: String,
    pub current_status: u16,
    pub last_etag: Option<String>,
    pub last_modified: Option<String>,
    pub is_tls: bool,
    pub was_upgraded_https: bool,
    pub fetch_stylesheets: bool,
    pub skip_css_cascade: bool,
    pub styles_skipped: bool,
    pub main_only: bool,
    pub skip_interactive: bool,
    pub extract_mode: ExtractMode,
    pub keep_history: bool,
    pub build_snapshot_on_nav: bool,
    pub stylesheets_loaded: usize,
    pub stylesheets_skipped: usize,
    stylesheet_cache: SharedStylesheetCache,
    current_compiled_sheets: Vec<Arc<CompiledStylesheet>>,
    js_enabled: bool,
    js_config: Option<JsConfig>,
    js_memory_limit_mb: usize,
    js_memory_max_mb: usize,
    last_js_memory_limit_mb: usize,
    js_memory_escalated: bool,
    js_timeout_ms: u64,
    js_reset_pending: bool,
    current_doc_is_spa_shell: bool,
    png_raw_buf: Vec<u8>,
    png_zlib_buf: Vec<u8>,
    cookie_jar_path: Option<String>,
    captcha: Option<CaptchaConfig>,
    /// Result of the most recent successful `solve_captcha` on this page.
    pub last_captcha_result: Option<JsonValue>,
    /// Last auto/manual CAPTCHA solve error, if any.
    pub last_captcha_error: Option<String>,
}

impl BrowserSession {
    pub fn new(config: SessionConfig) -> Self {
        let viewport = (config.viewport.0.max(1), config.viewport.1.max(1));
        let fetch_stylesheets = config.fetch_stylesheets;
        let skip_css_cascade = config.skip_css_cascade && !fetch_stylesheets && !config.enable_js;
        let main_only = config.main_only;
        let skip_interactive = config.skip_interactive;
        let extract_mode = config.extract_mode;
        let keep_history = config.keep_history;
        let build_snapshot_on_nav = config.build_snapshot_on_nav;
        let js_enabled = config.enable_js;
        let js_memory_limit_mb = config.js_memory_limit_mb.max(1);
        let js_memory_max_mb = config.js_memory_max_mb.max(js_memory_limit_mb);
        let js_timeout_ms = config.js_timeout_ms.max(1);
        let js_config = if js_enabled {
            Some(JsConfig {
                memory_limit_bytes: js_memory_limit_mb.saturating_mul(1024 * 1024),
                timeout_ms: js_timeout_ms,
                ..JsConfig::default()
            })
        } else {
            None
        };
        let cookie_jar_path = config.cookie_jar_path.clone();
        let captcha = config.captcha.clone();
        let client = HttpClient::new(config.to_privacy_policy());
        let session = Self {
            client,
            js: None,
            history: Vec::new(),
            history_idx: None,
            doc: None,
            snapshot: None,
            layout: None,
            viewport,
            current_url: String::new(),
            current_status: 0,
            last_etag: None,
            last_modified: None,
            is_tls: false,
            was_upgraded_https: false,
            fetch_stylesheets,
            skip_css_cascade,
            styles_skipped: false,
            main_only,
            skip_interactive,
            extract_mode,
            keep_history,
            build_snapshot_on_nav,
            stylesheets_loaded: 0,
            stylesheets_skipped: 0,
            stylesheet_cache: Arc::new(Mutex::new(HashMap::new())),
            current_compiled_sheets: Vec::new(),
            js_enabled,
            js_config,
            js_memory_limit_mb,
            js_memory_max_mb,
            last_js_memory_limit_mb: js_memory_limit_mb,
            js_memory_escalated: false,
            js_timeout_ms,
            js_reset_pending: false,
            current_doc_is_spa_shell: false,
            png_raw_buf: Vec::new(),
            png_zlib_buf: Vec::new(),
            cookie_jar_path,
            captcha,
            last_captcha_result: None,
            last_captcha_error: None,
        };
        if let Some(ref path) = session.cookie_jar_path {
            let _ = session.client.cookies.load_file(path);
        }
        session
    }

    /// Path of the persistent cookie jar configured for this session, if any.
    pub fn cookie_jar_path(&self) -> Option<&str> {
        self.cookie_jar_path.as_deref()
    }

    /// Load cookies from a Netscape-format cookie file and persist future changes to it.
    pub fn load_cookie_jar(&mut self, path: &str) -> Result<usize, AgentError> {
        let count = self.client.cookies.load_file(path)?;
        self.cookie_jar_path = Some(path.to_string());
        Ok(count)
    }

    /// Save current session cookies to a Netscape-format cookie file.
    pub fn save_cookie_jar(&self, path: &str) -> Result<usize, AgentError> {
        Ok(self.client.cookies.save_file(path)?)
    }

    fn persist_cookies(&self) {
        if let Some(ref path) = self.cookie_jar_path {
            let _ = self.client.cookies.save_file(path);
        }
    }

    /// CAPTCHA solver configuration for this session, if configured.
    pub fn captcha_config(&self) -> Option<&CaptchaConfig> {
        self.captcha.as_ref()
    }

    /// Returns whether automatic CAPTCHA solving is enabled and configured with an API key.
    pub fn auto_captcha_enabled(&self) -> bool {
        self.captcha
            .as_ref()
            .map(|c| c.auto && !c.api_key.trim().is_empty())
            .unwrap_or(false)
    }

    /// If a solver key is configured (and auto mode is on, or `force` is true), detect and
    /// solve any CAPTCHA on the current page. Errors are recorded on `last_captcha_error`
    /// instead of failing navigation.
    pub fn auto_solve_captcha_if_needed(&mut self, force: bool) {
        if self.last_captcha_result.is_some() || self.last_captcha_error.is_some() {
            return;
        }
        let available = self
            .captcha
            .as_ref()
            .map(|c| !c.api_key.trim().is_empty() && (c.auto || force))
            .unwrap_or(false);
        if !available || self.detect_captcha().is_none() {
            return;
        }
        match self.solve_captcha(None, None, None) {
            Ok(_) => {
                self.last_captcha_error = None;
            }
            Err(e) => {
                self.last_captcha_result = None;
                self.last_captcha_error = Some(e.to_string());
            }
        }
    }

    /// Detect a CAPTCHA widget or anti-bot challenge on the current page.
    pub fn detect_captcha(&self) -> Option<CaptchaDetection> {
        crate::captcha::detect_in_session(self)
    }

    /// Solve the current page's CAPTCHA via the configured provider, or inject a manually
    /// supplied `token`. Injects the token into the page and returns solve details as JSON.
    pub fn solve_captcha(
        &mut self,
        kind_hint: Option<&str>,
        sitekey_hint: Option<&str>,
        token_override: Option<&str>,
    ) -> Result<JsonValue, AgentError> {
        let result = crate::captcha::solve_in_session(self, kind_hint, sitekey_hint, token_override)?;
        self.last_captcha_result = Some(result.clone());
        self.last_captcha_error = None;
        Ok(result)
    }

    /// Lazily construct the QuickJS-ng runtime on first script execution or `eval_js()`.
    fn ensure_js(&mut self) -> Option<&mut JsRuntime> {
        if !self.js_enabled {
            return None;
        }
        if self.js.is_none() {
            if let Some(cfg) = self.js_config.clone() {
                self.js = JsRuntime::new(cfg).ok();
                self.js_reset_pending = false;
            }
        }
        self.js.as_mut()
    }

    /// Build the `PageSnapshot` on demand when `build_snapshot_on_nav` is disabled.
    pub fn ensure_snapshot(&mut self) -> Result<&PageSnapshot, AgentError> {
        if self.snapshot.is_none() {
            let base = self.effective_base_url();
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            self.snapshot = Some(build_snapshot_with_options(
                doc,
                &base,
                ExtractOptions {
                    main_only: self.main_only,
                    skip_interactive: self.skip_interactive,
                    mode: self.extract_mode,
                },
            ));
        }
        self.snapshot.as_ref().ok_or(AgentError::NoDocument)
    }

    /// Returns true if the loaded DOM looks like an empty client-rendered SPA shell.
    pub fn is_spa_shell(&self) -> bool {
        self.doc.as_ref().map(is_spa_shell).unwrap_or(false)
    }

    /// Fast-path link extraction directly from the DOM (works even with `navigate_no_snapshot`).
    pub fn links_only(&self) -> Vec<(String, String)> {
        let Some(doc) = self.doc.as_ref() else {
            return Vec::new();
        };
        let base = self.effective_base_url();
        extract_links_only(doc, &base, self.main_only)
    }

    /// Returns the document `<title>` directly from the DOM (works without a built snapshot).
    pub fn document_title(&self) -> String {
        self.doc.as_ref().map(|d| d.title()).unwrap_or_default()
    }

    /// Extracts `(text, markdown)` exclusively from DOM nodes matching `selector`.
    pub fn extract_selector(&self, selector: &str) -> (String, String) {
        let Some(doc) = self.doc.as_ref() else {
            return (String::new(), String::new());
        };
        let base = self.effective_base_url();
        extract_selector_content(
            doc,
            &base,
            selector,
            ExtractOptions {
                main_only: self.main_only,
                skip_interactive: true,
                mode: ExtractMode::Both,
            },
        )
    }

    /// Returns zero-JS structured metadata (`description`, `canonical`, `og`, `json_ld`,
    /// `embedded_json`) extracted directly from the current HTML DOM.
    pub fn structured_data_json(&self) -> JsonValue {
        let Some(doc) = self.doc.as_ref() else {
            return JsonValue::Null;
        };
        let base = self.effective_base_url();
        let data = extract_structured_data(doc, &base);
        let og_pairs = data
            .og
            .into_iter()
            .map(|(k, v)| (k, JsonValue::string(v)))
            .collect();
        let json_ld = data
            .json_ld
            .into_iter()
            .map(|raw| parse_json(&raw).unwrap_or_else(|_| JsonValue::string(raw)))
            .collect();
        let embedded = data
            .embedded_json
            .into_iter()
            .map(|(k, raw)| (k, parse_json(&raw).unwrap_or_else(|_| JsonValue::string(raw))))
            .collect();
        JsonValue::object(vec![
            (
                "description",
                data.description
                    .map(JsonValue::string)
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "canonical",
                data.canonical
                    .map(JsonValue::string)
                    .unwrap_or(JsonValue::Null),
            ),
            ("og", JsonValue::Object(og_pairs)),
            ("json_ld", JsonValue::Array(json_ld)),
            ("embedded_json", JsonValue::Object(embedded)),
        ])
    }

    /// Create an empty thread-safe compiled stylesheet cache to share across crawl workers.
    pub fn new_shared_stylesheet_cache() -> SharedStylesheetCache {
        Arc::new(Mutex::new(HashMap::new()))
    }

    /// Attach shared DNS and compiled-stylesheet caches (used by parallel batch crawls).
    pub fn set_shared_caches(
        &mut self,
        dns_cache: SharedDnsCache,
        stylesheet_cache: SharedStylesheetCache,
    ) {
        self.client.set_shared_dns_cache(dns_cache);
        self.stylesheet_cache = stylesheet_cache;
    }

    /// Attach a shared HTTP/1.1 keep-alive connection pool across parallel workers.
    pub fn set_shared_conn_pool(&mut self, pool: SharedConnPool) {
        self.client.set_shared_conn_pool(pool);
    }

    /// Share a synchronized cookie jar with other sessions/workers.
    pub fn set_shared_cookie_jar(&mut self, jar: CookieJar) {
        self.client.set_shared_cookie_jar(jar);
    }

    /// Clone a handle to this session's cookie jar (clones share the same store).
    pub fn cookie_jar(&self) -> CookieJar {
        self.client.cookie_jar()
    }

    /// Attach a shared per-host rate limiter across parallel workers.
    pub fn set_shared_rate_limiter(&mut self, limiter: SharedRateLimiter) {
        self.client.set_shared_rate_limiter(limiter);
    }

    /// Clone a handle to this session's rate limiter.
    pub fn rate_limiter(&self) -> SharedRateLimiter {
        self.client.rate_limiter()
    }

    pub fn with_defaults() -> Self {
        Self::new(SessionConfig::default())
    }

    /// Search the web without API keys via DuckDuckGo HTML (default) or a custom SearXNG JSON URL.
    /// Does not modify the session's currently loaded document or navigation history.
    pub fn search_web(
        &mut self,
        query: &str,
        limit: usize,
        search_url: Option<&str>,
    ) -> Result<(&'static str, Vec<SearchResult>), AgentError> {
        let q = query.trim();
        if q.is_empty() {
            return Err(AgentError::InvalidInput("search query must not be empty".into()));
        }
        let max_results = limit.clamp(1, 50);
        let encoded = url_encode(q);

        if let Some(base) = search_url.map(str::trim).filter(|s| !s.is_empty()) {
            let sep = if base.contains('?') { '&' } else { '?' };
            let target = format!("{}{}q={}&format=json", base, sep, encoded);
            let resp = self.client.get(&target)?;
            let ct = resp.header("content-type").unwrap_or("application/json");
            let text = decode_text(&resp.body, ct);
            let val = parse_json(&text).map_err(|e| {
                AgentError::InvalidInput(format!("invalid SearXNG JSON from '{}': {}", base, e))
            })?;
            let mut results = Vec::new();
            if let Some(arr) = val.get("results").and_then(JsonValue::as_array) {
                for item in arr {
                    if results.len() >= max_results {
                        break;
                    }
                    let url = item.get_str("url").unwrap_or("").trim().to_string();
                    let title = item.get_str("title").unwrap_or("").trim().to_string();
                    let snippet = item
                        .get_str("content")
                        .or_else(|| item.get_str("snippet"))
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if !url.is_empty() && !title.is_empty() {
                        results.push(SearchResult {
                            title,
                            url,
                            snippet,
                        });
                    }
                }
            }
            return Ok(("searxng", results));
        }

        let target = format!("https://html.duckduckgo.com/html/?q={}", encoded);
        let resp = self.client.get(&target)?;
        let ct = resp.header("content-type").unwrap_or("text/html; charset=utf-8");
        let html = decode_text(&resp.body, ct);
        let doc = parse_html(&html);
        let results = extract_ddg_results(&doc, max_results);
        Ok(("duckduckgo-html", results))
    }

    /// Navigate to a URL (HTTP, HTTPS, file://, or data:).
    pub fn navigate(&mut self, url: &str) -> Result<&PageSnapshot, AgentError> {
        let target = if self.current_url.is_empty() {
            url.trim().to_string()
        } else {
            resolve_url(&self.current_url, url.trim())
        };
        let resp = self.client.get(&target)?;
        self.load_response(resp, true)
    }

    /// Perform a conditional GET with `ETag` / `Last-Modified` validators.
    /// Returns `Ok(false)` on HTTP `304 Not Modified` (skipping HTML parse & DOM build),
    /// or `Ok(true)` when fresh content was fetched and loaded.
    pub fn navigate_conditional(
        &mut self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<bool, AgentError> {
        let target = if self.current_url.is_empty() {
            url.trim().to_string()
        } else {
            resolve_url(&self.current_url, url.trim())
        };
        let resp = self.client.get_conditional(&target, etag, last_modified)?;
        if resp.status == 304 {
            return Ok(false);
        }
        self.load_response(resp, true)?;
        Ok(true)
    }

    /// Navigate without eagerly building a `PageSnapshot` (ideal for `--screenshot`).
    pub fn navigate_no_snapshot(&mut self, url: &str) -> Result<(), AgentError> {
        let target = if self.current_url.is_empty() {
            url.trim().to_string()
        } else {
            resolve_url(&self.current_url, url.trim())
        };
        let resp = self.client.get(&target)?;
        let prev = self.build_snapshot_on_nav;
        self.build_snapshot_on_nav = false;
        let res = self.load_response(resp, true).map(|_| ());
        self.build_snapshot_on_nav = prev;
        match res {
            Ok(()) | Err(AgentError::NoDocument) if self.doc.is_some() => Ok(()),
            Ok(()) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Go back one step in session history.
    pub fn back(&mut self) -> Result<&PageSnapshot, AgentError> {
        let idx = self
            .history_idx
            .ok_or_else(|| AgentError::InvalidHistory("history is empty".into()))?;
        if idx == 0 {
            return Err(AgentError::InvalidHistory("already at first page".into()));
        }
        let next_idx = idx - 1;
        let entry = self.history[next_idx].clone();
        self.history_idx = Some(next_idx);
        self.apply_entry(&entry);
        self.snapshot.as_ref().ok_or(AgentError::NoDocument)
    }

    /// Go forward one step in session history.
    pub fn forward(&mut self) -> Result<&PageSnapshot, AgentError> {
        let idx = self
            .history_idx
            .ok_or_else(|| AgentError::InvalidHistory("history is empty".into()))?;
        if idx + 1 >= self.history.len() {
            return Err(AgentError::InvalidHistory("already at latest page".into()));
        }
        let next_idx = idx + 1;
        let entry = self.history[next_idx].clone();
        self.history_idx = Some(next_idx);
        self.apply_entry(&entry);
        self.snapshot.as_ref().ok_or(AgentError::NoDocument)
    }

    /// Reload the current URL from the network / filesystem.
    pub fn reload(&mut self) -> Result<&PageSnapshot, AgentError> {
        if self.current_url.is_empty() {
            return Err(AgentError::NoDocument);
        }
        let url = self.current_url.clone();
        let resp = self.client.get(&url)?;
        self.load_response(resp, false)
    }

    /// Click an interactive element by its snapshot reference id (`[1]`, `[2]`, ...).
    pub fn click_ref(&mut self, ref_id: usize) -> Result<String, AgentError> {
        let node_id = {
            let snap = self.snapshot.as_ref().ok_or(AgentError::NoDocument)?;
            snap.elements
                .iter()
                .find(|e| e.ref_id == ref_id)
                .map(|e| e.node_id)
                .ok_or(AgentError::InvalidRef(ref_id))?
        };
        self.click_node(node_id)
    }

    /// Click the first element matching a CSS selector.
    pub fn click_selector(&mut self, selector: &str) -> Result<String, AgentError> {
        let node_id = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            doc.query_selector_all_composed(selector)
                .into_iter()
                .next()
                .ok_or_else(|| AgentError::NotFound(format!("selector '{}'", selector)))?
        };
        self.click_node(node_id)
    }

    /// Click the first interactive element (or matching node) whose visible text contains `text`.
    pub fn click_text(&mut self, text: &str) -> Result<String, AgentError> {
        let needle = text.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return Err(AgentError::InvalidInput("click text must not be empty".into()));
        }
        let node_id = {
            let snap = self.snapshot.as_ref().ok_or(AgentError::NoDocument)?;
            // Prefer exact match, then substring match.
            snap.elements
                .iter()
                .find(|e| e.text.trim().to_ascii_lowercase() == needle)
                .or_else(|| {
                    snap.elements
                        .iter()
                        .find(|e| e.text.to_ascii_lowercase().contains(&needle))
                })
                .map(|e| e.node_id)
                .ok_or_else(|| AgentError::NotFound(format!("element with text '{}'", text)))?
        };
        self.click_node(node_id)
    }

    /// Fill an input/textarea/select or checkbox/radio by snapshot reference id.
    pub fn fill_ref(&mut self, ref_id: usize, value: &str) -> Result<String, AgentError> {
        let node_id = {
            let snap = self.snapshot.as_ref().ok_or(AgentError::NoDocument)?;
            snap.elements
                .iter()
                .find(|e| e.ref_id == ref_id)
                .map(|e| e.node_id)
                .ok_or(AgentError::InvalidRef(ref_id))?
        };
        self.fill_node(node_id, value)
    }

    /// Fill the first element matching a CSS selector.
    pub fn fill_selector(&mut self, selector: &str, value: &str) -> Result<String, AgentError> {
        let node_id = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            doc.query_selector_all_composed(selector)
                .into_iter()
                .next()
                .ok_or_else(|| AgentError::NotFound(format!("selector '{}'", selector)))?
        };
        self.fill_node(node_id, value)
    }

    /// Submit the form associated with snapshot reference id `ref_id`.
    pub fn submit_ref(&mut self, ref_id: usize) -> Result<&PageSnapshot, AgentError> {
        let node_id = {
            let snap = self.snapshot.as_ref().ok_or(AgentError::NoDocument)?;
            snap.elements
                .iter()
                .find(|e| e.ref_id == ref_id)
                .map(|e| e.node_id)
                .ok_or(AgentError::InvalidRef(ref_id))?
        };
        self.submit_node(node_id)
    }

    /// Submit the form associated with the first element matching a CSS selector.
    pub fn submit_selector(&mut self, selector: &str) -> Result<&PageSnapshot, AgentError> {
        let node_id = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            doc.query_selector_all_composed(selector)
                .into_iter()
                .next()
                .ok_or_else(|| AgentError::NotFound(format!("selector '{}'", selector)))?
        };
        self.submit_node(node_id)
    }

    /// Update the viewport dimensions and recompute layout if a document is loaded.
    pub fn set_viewport(&mut self, width: u32, height: u32) -> Result<(), AgentError> {
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return Err(AgentError::InvalidInput(format!(
                "viewport {}x{} out of range (1..=16384)",
                width, height
            )));
        }
        self.viewport = (width, height);
        if let Some(doc) = self.doc.clone() {
            let base = self.effective_base_url();
            self.layout = Some(self.layout_with_images(&doc, width, height, &base));
        }
        Ok(())
    }

    /// Compute layout on demand. Extraction-only navigations skip this work.
    pub fn ensure_layout(&mut self) -> Result<&LayoutResult, AgentError> {
        if self.styles_skipped {
            let viewport_w = self.viewport.0 as f32;
            let css_refs: Vec<&CompiledStylesheet> = self
                .current_compiled_sheets
                .iter()
                .map(|s| s.as_ref())
                .collect();
            if let Some(doc) = self.doc.as_mut() {
                apply_styles_with_compiled(doc, &css_refs, viewport_w);
            }
            self.styles_skipped = false;
        }
        if self.layout.is_none() {
            let doc = self.doc.clone().ok_or(AgentError::NoDocument)?;
            let base = self.effective_base_url();
            self.layout = Some(self.layout_with_images(
                &doc,
                self.viewport.0,
                self.viewport.1,
                &base,
            ));
        }
        self.layout.as_ref().ok_or(AgentError::NoDocument)
    }

    /// Render the current page layout to a `.png` or `.ppm` file.
    pub fn render_screenshot(&mut self, path: &str) -> Result<usize, AgentError> {
        self.render_screenshot_with_chrome(path, false)
    }

    /// Render the current page layout to PNG or PPM bytes.
    pub fn render_screenshot_bytes(
        &mut self,
        format: &str,
        with_chrome: bool,
    ) -> Result<Vec<u8>, AgentError> {
        let (bytes, _is_blank) = self.render_screenshot_bytes_with_meta(format, with_chrome)?;
        Ok(bytes)
    }

    /// Render the current page layout to PNG or PPM bytes along with blank-page detection.
    pub fn render_screenshot_bytes_with_meta(
        &mut self,
        format: &str,
        with_chrome: bool,
    ) -> Result<(Vec<u8>, bool), AgentError> {
        self.ensure_layout()?;
        let layout = self.layout.as_ref().ok_or(AgentError::NoDocument)?;
        let bg = orvix_dom::Color {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        let mut fb = render_layout(layout, 0, bg);
        let is_blank = is_blank_framebuffer(&fb.pixels, fb.width, fb.height);
        if with_chrome {
            let status = if self.is_tls {
                format!("HTTPS {}", self.current_status)
            } else if self.current_url.starts_with("file://") {
                "FILE".to_string()
            } else if self.current_url.starts_with("data:") {
                "DATA".to_string()
            } else {
                format!("HTTP {}", self.current_status)
            };
            let blocked = self.client.stats.blocked_requests;
            draw_chrome_bar(&mut fb, &self.current_url, &status, blocked);
        }

        let bytes = match format.to_ascii_lowercase().as_str() {
            "png" => fb.to_png_with_scratch(&mut self.png_raw_buf, &mut self.png_zlib_buf),
            "ppm" => fb.to_ppm(),
            other => {
                return Err(AgentError::UnsupportedFormat(format!(
                    "'{}' (expected png or ppm)",
                    other
                )));
            }
        };
        Ok((bytes, is_blank))
    }

    /// Render the current page layout to a `.png` or `.ppm` file, optionally with a browser chrome bar.
    pub fn render_screenshot_with_chrome(
        &mut self,
        path: &str,
        with_chrome: bool,
    ) -> Result<usize, AgentError> {
        let ext = Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        let bytes = self.render_screenshot_bytes(&ext, with_chrome).map_err(|err| {
            if matches!(err, AgentError::UnsupportedFormat(_)) {
                AgentError::UnsupportedFormat(format!(
                    "'{}' (expected .png or .ppm)",
                    ext
                ))
            } else {
                err
            }
        })?;

        if let Some(parent) = Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, &bytes)?;
        Ok(bytes.len())
    }

    /// Clear all in-memory session cookies and (if JS enabled) Web Storage.
    pub fn clear_cookies(&mut self) {
        self.client.cookies.clear();
        if let Some(js) = self.js.as_mut() {
            js.clear_storage();
        }
        self.persist_cookies();
    }

    /// Evaluate a JavaScript expression/script in the current page realm (requires `enable_js`).
    pub fn eval_js(&mut self, code: &str) -> Result<String, AgentError> {
        let base_url = self.effective_base_url();
        let reset_pending = self.js_reset_pending;
        let sheets = self.current_compiled_sheets.clone();
        let viewport_w = self.viewport.0 as f32;
        if self.ensure_js().is_none() {
            return Err(AgentError::Js(JsError::Disabled));
        }
        let js = self.js.as_mut().ok_or(AgentError::Js(JsError::Disabled))?;
        if reset_pending {
            js.reset().map_err(AgentError::Js)?;
            self.js_reset_pending = false;
            js.set_compiled_stylesheets(sheets, viewport_w, false);
        }
        let doc = self.doc.as_mut().ok_or(AgentError::NoDocument)?;
        let res = js.eval(doc, &mut self.client, &base_url, code);
        self.refresh_view();
        res.map_err(AgentError::Js)
    }

    /// Return captured `console.*` messages from the current session (empty if JS disabled).
    pub fn console_logs(&self) -> Vec<String> {
        self.js
            .as_ref()
            .map(|js| js.console_logs().to_vec())
            .unwrap_or_default()
    }

    /// Clear captured `console.*` messages.
    pub fn clear_console(&mut self) {
        if let Some(js) = self.js.as_mut() {
            js.clear_console();
        }
    }

    /// Wait up to `max_wait_ms` (capped by configured `js_timeout_ms`, max 30s) for due JS timers and flush them.
    pub fn wait_timers(&mut self, max_wait_ms: u64) -> Result<usize, AgentError> {
        if self.js_reset_pending {
            return Ok(0);
        }
        let cap = self.js_timeout_ms.max(2000).min(30_000);
        let capped = max_wait_ms.min(cap);
        let base_url = self.effective_base_url();
        let js = self.js.as_mut().ok_or(AgentError::Js(JsError::Disabled))?;
        let doc = self.doc.as_mut().ok_or(AgentError::NoDocument)?;
        let fired = js.flush_timers(doc, &mut self.client, &base_url, capped);
        self.refresh_view();
        Ok(fired)
    }

    /// Configured base JS per-turn timeout in milliseconds.
    pub fn configured_js_timeout_ms(&self) -> u64 {
        self.js_timeout_ms
    }

    /// Return whether the current DOM contains at least one element matching `selector`.
    pub fn has_selector(&self, selector: &str) -> bool {
        self.doc
            .as_ref()
            .and_then(|d| d.query_selector(selector))
            .is_some()
    }

    /// Navigate with optional per-call JS memory/timeout overrides (restored afterward).
    pub fn navigate_with_overrides(
        &mut self,
        url: &str,
        js_mem_mb: Option<usize>,
        js_mem_max_mb: Option<usize>,
        js_timeout_ms: Option<u64>,
    ) -> Result<(), AgentError> {
        let orig_mem = self.js_memory_limit_mb;
        let orig_max = self.js_memory_max_mb;
        let orig_timeout = self.js_timeout_ms;
        let orig_cfg = self.js_config.clone();

        if let Some(mb) = js_mem_mb {
            let clamped = mb.max(1);
            self.js_memory_limit_mb = clamped;
            if self.js_memory_max_mb < clamped {
                self.js_memory_max_mb = clamped;
            }
        }
        if let Some(max_mb) = js_mem_max_mb {
            self.js_memory_max_mb = max_mb.max(self.js_memory_limit_mb);
        }
        if let Some(ms) = js_timeout_ms {
            self.js_timeout_ms = ms.max(1);
        }
        if self.js_enabled {
            self.js_config = Some(JsConfig {
                memory_limit_bytes: self.js_memory_limit_mb.saturating_mul(1024 * 1024),
                timeout_ms: self.js_timeout_ms,
                ..JsConfig::default()
            });
        }

        let res = self.navigate(url).map(|_| ());

        // Restore base config so subsequent unrelated navigations return to session defaults.
        // Keep `self.last_js_memory_limit_mb` at the runtime that actually ran so follow-up
        // `wait_timers()` / `eval_js()` operate on the live page realm.
        self.js_memory_limit_mb = orig_mem;
        self.js_memory_max_mb = orig_max;
        self.js_timeout_ms = orig_timeout;
        self.js_config = orig_cfg;

        res
    }

    /// Wait for a selector, text substring, `timers_idle`, or `content_ready` after navigation.
    /// Returns `(satisfied, elapsed_ms)`.
    pub fn wait_for_condition(
        &mut self,
        wait_until: &str,
        selector: Option<&str>,
        text: Option<&str>,
        timeout_ms: u64,
    ) -> (bool, u64) {
        let mode = wait_until.trim().to_ascii_lowercase();
        let has_explicit = selector.is_some() || text.is_some();
        if !has_explicit && mode != "timers_idle" && mode != "content_ready" {
            return (true, 0);
        }
        let max_wait = timeout_ms.max(1).min(30_000);
        let start = std::time::Instant::now();
        let check_explicit = |s: &Self| -> bool {
            let sel_ok = selector.map(|sel| s.has_selector(sel)).unwrap_or(true);
            let txt_ok = text
                .map(|needle| {
                    s.snapshot
                        .as_ref()
                        .map(|snap| snap.text.contains(needle))
                        .unwrap_or(false)
                })
                .unwrap_or(true);
            sel_ok && txt_ok
        };

        if has_explicit && check_explicit(self) {
            return (true, start.elapsed().as_millis() as u64);
        }
        if !self.js_enabled || self.js_reset_pending || self.js.is_none() {
            let ok = if has_explicit {
                check_explicit(self)
            } else {
                true
            };
            return (ok, start.elapsed().as_millis() as u64);
        }

        let mut last_sig: Option<(usize, usize)> = None;
        let mut stable_ticks = 0usize;
        let deadline = start + std::time::Duration::from_millis(max_wait);

        loop {
            let now = std::time::Instant::now();
            if now >= deadline {
                let ok = if has_explicit {
                    check_explicit(self)
                } else if mode == "timers_idle" {
                    !self.has_pending_timers()
                } else {
                    false
                };
                return (ok, start.elapsed().as_millis() as u64);
            }

            let remaining_ms = deadline
                .saturating_duration_since(now)
                .as_millis()
                .max(1) as u64;
            let step_ms = remaining_ms.min(100);
            let fired = self.wait_timers(step_ms).unwrap_or(0);

            if has_explicit {
                if check_explicit(self) {
                    return (true, start.elapsed().as_millis() as u64);
                }
                if !self.has_pending_timers() && fired == 0 {
                    return (false, start.elapsed().as_millis() as u64);
                }
            } else if mode == "timers_idle" {
                if !self.has_pending_timers() && fired == 0 {
                    return (true, start.elapsed().as_millis() as u64);
                }
            } else if mode == "content_ready" {
                let text_len = self
                    .snapshot
                    .as_ref()
                    .map(|s| s.text.trim().len())
                    .unwrap_or(0);
                let node_count = self.doc.as_ref().map(|d| d.nodes.len()).unwrap_or(0);
                let sig = (text_len, node_count);
                if text_len > 0 && last_sig == Some(sig) {
                    stable_ticks += 1;
                    if stable_ticks >= 2 || (!self.has_pending_timers() && fired == 0) {
                        return (true, start.elapsed().as_millis() as u64);
                    }
                } else {
                    stable_ticks = 0;
                    last_sig = Some(sig);
                }
                if !self.has_pending_timers() && fired == 0 && text_len > 0 {
                    return (true, start.elapsed().as_millis() as u64);
                }
            }
        }
    }

    /// Returns whether the JS runtime currently has pending timers.
    pub fn has_pending_timers(&self) -> bool {
        if self.js_reset_pending {
            return false;
        }
        self.js
            .as_ref()
            .map(|js| js.has_pending_timers())
            .unwrap_or(false)
    }

    /// Add a domain to the session's privacy blocklist.
    pub fn add_blocked_domain(&mut self, domain: &str) {
        self.client.policy.add_blocked_domain(domain);
    }

    /// Load extra blocked domains from a hosts-format file.
    pub fn load_hosts_file(&mut self, path: &str) -> Result<usize, AgentError> {
        let count = self.client.policy.load_hosts_file(path)?;
        Ok(count)
    }

    /// Collect current session, privacy, DOM, and process memory stats.
    pub fn stats(&self) -> SessionStats {
        let (node_count, element_count) = match self.doc.as_ref() {
            Some(doc) => {
                let nodes = doc.nodes.len();
                let elems = doc
                    .nodes
                    .iter()
                    .filter(|n| matches!(n.kind, NodeKind::Element { .. }))
                    .count();
                (nodes, elems)
            }
            None => (0, 0),
        };
        let js_stats: JsStats = self.js.as_ref().map(|j| j.stats()).unwrap_or_default();
        SessionStats {
            url: self.current_url.clone(),
            status: self.current_status,
            is_tls: self.is_tls,
            was_upgraded_https: self.was_upgraded_https,
            blocked_requests: self.client.stats.blocked_requests,
            blocked_urls: self.client.stats.blocked_urls.clone(),
            stripped_params: self.client.stats.stripped_params,
            stylesheets_loaded: self.stylesheets_loaded,
            stylesheets_skipped: self.stylesheets_skipped,
            node_count,
            element_count,
            history_len: self.history.len(),
            history_index: self.history_idx,
            viewport: self.viewport,
            rss_kb: read_rss_kb(),
            js_enabled: self.js_enabled,
            js_scripts_run: js_stats.scripts_run,
            js_scripts_blocked: js_stats.scripts_blocked,
            js_scripts_failed: js_stats.scripts_failed,
            js_events_dispatched: js_stats.events_dispatched,
            js_fetch_requests: js_stats.fetch_requests,
            js_fetch_blocked: js_stats.fetch_blocked,
            js_console_messages: js_stats.console_messages,
            js_memory_used_bytes: js_stats.memory_used_bytes,
            js_memory_limit_mb: self.last_js_memory_limit_mb,
            js_memory_max_mb: self.js_memory_max_mb,
            js_memory_escalated: self.js_memory_escalated,
            js_last_error: js_stats.last_error,
        }
    }

    /// Build diagnostic metadata (`rendered`, `js_error`, `warnings`, JS stats) for the current page.
    pub fn navigation_warnings(&self) -> (bool, Vec<String>, Option<String>) {
        let stats = self.stats();
        let has_text = self
            .snapshot
            .as_ref()
            .map(|s| !s.text.trim().is_empty())
            .unwrap_or(false);
        let mut warnings = Vec::new();
        if let Some(ref err) = stats.js_last_error {
            if is_js_oom_error(Some(err)) {
                warnings.push("js_memory_limit_exceeded".to_string());
            } else if stats.js_scripts_failed > 0 {
                let limit_bytes = stats.js_memory_limit_mb.saturating_mul(1024 * 1024);
                let near_limit = limit_bytes > 0
                    && stats.js_memory_used_bytes.saturating_mul(100)
                        >= limit_bytes.saturating_mul(85);
                if near_limit && err.to_ascii_lowercase().contains("null") {
                    warnings.push("js_memory_limit_exceeded".to_string());
                } else {
                    warnings.push("js_execution_failed".to_string());
                }
            }
        } else if stats.js_scripts_failed > 0 {
            warnings.push("js_execution_failed".to_string());
        }
        if !has_text {
            warnings.push("empty_body".to_string());
            if self.current_doc_is_spa_shell {
                warnings.push("spa_shell_unhydrated".to_string());
            }
        }
        if stats.js_memory_escalated {
            warnings.push(format!(
                "js_memory_escalated_to_{}mb",
                stats.js_memory_limit_mb
            ));
        }
        if self.last_captcha_result.is_some() {
            warnings.push("captcha_solved".to_string());
        } else if self.last_captcha_error.is_some() {
            warnings.push("captcha_solve_failed".to_string());
        } else if self.detect_captcha().is_some() {
            warnings.push("captcha_detected".to_string());
            if self.auto_captcha_enabled() {
                warnings.push("captcha_auto_solve_not_attempted".to_string());
            }
        }
        let rendered = has_text && stats.element_count > 0;
        (rendered, warnings, stats.js_last_error)
    }

    /// Format the current page snapshot as `"agent"`, `"text"`, `"markdown"`, or `"json"`.
    pub fn format_snapshot(&self, format: &str) -> Result<String, AgentError> {
        let snap = self.snapshot.as_ref().ok_or(AgentError::NoDocument)?;
        match format.to_ascii_lowercase().as_str() {
            "agent" => Ok(format_agent_snapshot(snap)),
            "text" => Ok(snap.text.clone()),
            "markdown" | "md" => Ok(snap.markdown.clone()),
            "json" => Ok(self.snapshot_json().to_json_string()),
            other => Err(AgentError::UnsupportedFormat(other.to_string())),
        }
    }

    /// Return the current snapshot encoded as `JsonValue`.
    pub fn snapshot_json(&self) -> JsonValue {
        let Some(snap) = self.snapshot.as_ref() else {
            return JsonValue::Null;
        };
        let elements = snap
            .elements
            .iter()
            .map(|e| {
                JsonValue::object(vec![
                    ("ref", JsonValue::Number(e.ref_id as f64)),
                    ("role", JsonValue::string(&e.role)),
                    ("tag", JsonValue::string(&e.tag)),
                    ("text", JsonValue::string(&e.text)),
                    (
                        "href",
                        e.href
                            .as_deref()
                            .map(JsonValue::string)
                            .unwrap_or(JsonValue::Null),
                    ),
                    (
                        "name",
                        e.name
                            .as_deref()
                            .map(JsonValue::string)
                            .unwrap_or(JsonValue::Null),
                    ),
                    (
                        "input_type",
                        e.input_type
                            .as_deref()
                            .map(JsonValue::string)
                            .unwrap_or(JsonValue::Null),
                    ),
                    (
                        "value",
                        e.value
                            .as_deref()
                            .map(JsonValue::string)
                            .unwrap_or(JsonValue::Null),
                    ),
                    (
                        "placeholder",
                        e.placeholder
                            .as_deref()
                            .map(JsonValue::string)
                            .unwrap_or(JsonValue::Null),
                    ),
                    ("checked", JsonValue::Bool(e.checked)),
                ])
            })
            .collect();

        let links = snap
            .links
            .iter()
            .map(|(text, href)| {
                JsonValue::object(vec![
                    ("text", JsonValue::string(text)),
                    ("href", JsonValue::string(href)),
                ])
            })
            .collect();

        let forms = snap
            .forms
            .iter()
            .map(|f| {
                let fields = f
                    .fields
                    .iter()
                    .map(|fld| {
                        JsonValue::object(vec![
                            ("name", JsonValue::string(&fld.name)),
                            ("value", JsonValue::string(&fld.value)),
                            ("input_type", JsonValue::string(&fld.input_type)),
                            ("checked", JsonValue::Bool(fld.checked)),
                        ])
                    })
                    .collect();
                JsonValue::object(vec![
                    ("action", JsonValue::string(&f.action)),
                    ("method", JsonValue::string(&f.method)),
                    ("fields", JsonValue::Array(fields)),
                ])
            })
            .collect();

        JsonValue::object(vec![
            ("url", JsonValue::string(&snap.url)),
            ("title", JsonValue::string(&snap.title)),
            ("status", JsonValue::Number(self.current_status as f64)),
            ("is_tls", JsonValue::Bool(self.is_tls)),
            ("js_enabled", JsonValue::Bool(self.js_enabled)),
            ("text", JsonValue::string(&snap.text)),
            ("markdown", JsonValue::string(&snap.markdown)),
            ("elements", JsonValue::Array(elements)),
            ("links", JsonValue::Array(links)),
            ("forms", JsonValue::Array(forms)),
        ])
    }

    /// Return extracted links as a JSON array.
    pub fn links_json(&self) -> JsonValue {
        let Some(snap) = self.snapshot.as_ref() else {
            return JsonValue::Array(Vec::new());
        };
        JsonValue::Array(
            snap.links
                .iter()
                .map(|(text, href)| {
                    JsonValue::object(vec![
                        ("text", JsonValue::string(text)),
                        ("href", JsonValue::string(href)),
                    ])
                })
                .collect(),
        )
    }

    /// Return current extracted plain text (empty string if no document loaded).
    pub fn text(&self) -> &str {
        self.snapshot
            .as_ref()
            .map(|s| s.text.as_str())
            .unwrap_or("")
    }

    fn effective_base_url(&self) -> String {
        if let Some(doc) = self.doc.as_ref() {
            if let Some(base) = doc.base_url() {
                return resolve_url(&self.current_url, &base);
            }
        }
        self.current_url.clone()
    }

    fn load_response(
        &mut self,
        resp: Response,
        push_history: bool,
    ) -> Result<&PageSnapshot, AgentError> {
        self.last_captcha_result = None;
        self.last_captcha_error = None;
        let html = decode_response_html(&resp);
        let doc = parse_html(&html);
        let base_url = doc
            .base_url()
            .map(|b| resolve_url(&resp.url, &b))
            .unwrap_or_else(|| resp.url.clone());

        let (raw_sheets, compiled_sheets, css_skipped_count) = if self.fetch_stylesheets {
            self.fetch_external_stylesheets(&doc, &base_url, self.keep_history)
        } else {
            (Vec::new(), Vec::new(), 0)
        };

        let url = resp.url;
        let status = resp.status;
        let is_tls = resp.is_tls;
        let was_upgraded_https = resp.was_upgraded_https;
        self.last_etag = resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("etag"))
            .map(|(_, v)| v.trim().to_string())
            .filter(|s| !s.is_empty());
        self.last_modified = resp
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("last-modified"))
            .map(|(_, v)| v.trim().to_string())
            .filter(|s| !s.is_empty());

        if self.keep_history {
            let entry = HistoryEntry {
                url: url.clone(),
                status,
                body: resp.body,
                content_type: resp.content_type,
                is_tls,
                was_upgraded_https,
                stylesheets: raw_sheets,
                css_skipped_count,
            };
            if push_history {
                if let Some(idx) = self.history_idx {
                    self.history.truncate(idx + 1);
                }
                self.history.push(entry);
                self.history_idx = Some(self.history.len() - 1);
            } else if let Some(idx) = self.history_idx {
                self.history[idx] = entry;
            } else {
                self.history.push(entry);
                self.history_idx = Some(0);
            }
        } else {
            self.history.clear();
            self.history_idx = None;
        }

        self.apply_parsed(
            doc,
            &url,
            Some(&base_url),
            status,
            is_tls,
            was_upgraded_https,
            compiled_sheets,
            css_skipped_count,
        );
        self.persist_cookies();
        self.auto_solve_captcha_if_needed(false);
        self.snapshot.as_ref().ok_or(AgentError::NoDocument)
    }

    fn apply_entry(&mut self, entry: &HistoryEntry) {
        let html = decode_entry_html(&entry.body, &entry.content_type);
        let doc = parse_html(&html);
        let viewport_w = self.viewport.0 as f32;
        let compiled_sheets: Vec<Arc<CompiledStylesheet>> = entry
            .stylesheets
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|s| Arc::new(compile_stylesheet(s, viewport_w)))
            .collect();
        self.apply_parsed(
            doc,
            &entry.url,
            None,
            entry.status,
            entry.is_tls,
            entry.was_upgraded_https,
            compiled_sheets,
            entry.css_skipped_count,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_parsed(
        &mut self,
        mut doc: Document,
        url: &str,
        initial_base_url: Option<&str>,
        status: u16,
        is_tls: bool,
        was_upgraded_https: bool,
        compiled_sheets: Vec<Arc<CompiledStylesheet>>,
        css_skipped_count: usize,
    ) {
        let css_refs: Vec<&CompiledStylesheet> =
            compiled_sheets.iter().map(|s| s.as_ref()).collect();
        let viewport_w = self.viewport.0 as f32;
        let base_url = match initial_base_url {
            Some(b) => b.to_string(),
            None => doc
                .base_url()
                .map(|b| resolve_url(url, &b))
                .unwrap_or_else(|| url.to_string()),
        };

        let has_scripts = doc.has_tag("script");
        let mut ran_js = false;
        let mut needs_style = true;
        let mut dirty_subtree: Option<NodeId> = None;
        let prev_limit_mb = self.last_js_memory_limit_mb;
        self.js_memory_escalated = false;
        self.last_js_memory_limit_mb = self.js_memory_limit_mb;
        if self.js_enabled {
            if has_scripts {
                let can_escalate = self.js_memory_max_mb > self.js_memory_limit_mb;
                // Skip upfront DOM clone on very large pages at >=64MB soft limit to keep peak RSS low.
                let orig_doc = if can_escalate
                    && (self.js_memory_limit_mb < 64 || doc.nodes.len() <= 2000)
                {
                    Some(doc.clone())
                } else {
                    None
                };
                if prev_limit_mb != self.js_memory_limit_mb {
                    self.js = None;
                }
                if self.ensure_js().is_some() {
                    if let Some(js) = self.js.as_mut() {
                        if js.reset().is_ok() {
                            ran_js = true;
                            self.js_reset_pending = false;
                            js.set_compiled_stylesheets(compiled_sheets.clone(), viewport_w, true);
                            js.execute_page_scripts(&mut doc, &mut self.client, &base_url);
                            js.flush_timers(&mut doc, &mut self.client, &base_url, 100);
                            needs_style = js.styles_dirty();
                            dirty_subtree = js.dirty_root();
                        }
                    }
                }
                // Auto-escalate QuickJS-ng memory limit on init/reset failure or runtime OOM
                // (e.g., 64 -> 128 -> 256 MB, or 2 -> 4 -> 8 MB).
                let mut attempt_mb = self.js_memory_limit_mb;
                let mut steps = 0usize;
                while steps < MAX_JS_OOM_ESCALATIONS && attempt_mb < self.js_memory_max_mb {
                    let hit_oom = !ran_js
                        || self
                            .js
                            .as_ref()
                            .map(|j| did_js_hit_oom(&j.stats(), attempt_mb))
                            .unwrap_or(false);
                    if !hit_oom {
                        break;
                    }
                    let Some(ref clean_doc) = orig_doc else {
                        break;
                    };
                    let next_mb = attempt_mb.saturating_mul(2).min(self.js_memory_max_mb);
                    if next_mb <= attempt_mb {
                        break;
                    }
                    let retry_cfg = JsConfig {
                        memory_limit_bytes: next_mb.saturating_mul(1024 * 1024),
                        timeout_ms: self.js_timeout_ms,
                        ..JsConfig::default()
                    };
                    if let Ok(mut retry_js) = JsRuntime::new(retry_cfg) {
                        let mut retry_doc = clean_doc.clone();
                        retry_js.set_compiled_stylesheets(
                            compiled_sheets.clone(),
                            viewport_w,
                            true,
                        );
                        retry_js.execute_page_scripts(
                            &mut retry_doc,
                            &mut self.client,
                            &base_url,
                        );
                        retry_js.flush_timers(
                            &mut retry_doc,
                            &mut self.client,
                            &base_url,
                            100,
                        );
                        doc = retry_doc;
                        ran_js = true;
                        self.js_reset_pending = false;
                        needs_style = retry_js.styles_dirty();
                        dirty_subtree = retry_js.dirty_root();
                        self.js = Some(retry_js);
                        self.last_js_memory_limit_mb = next_mb;
                        self.js_memory_escalated = true;
                    }
                    attempt_mb = next_mb;
                    steps += 1;
                }
            } else {
                self.js_reset_pending = true;
            }
        }

        let skip_cascade = self.skip_css_cascade && !ran_js && compiled_sheets.is_empty();
        if needs_style && !skip_cascade {
            if let Some(root) = dirty_subtree {
                apply_styles_subtree(&mut doc, root, &css_refs, viewport_w);
            } else {
                apply_styles_with_compiled(&mut doc, &css_refs, viewport_w);
            }
        }
        self.styles_skipped = skip_cascade;

        let effective_base = if ran_js {
            doc.base_url()
                .map(|b| resolve_url(url, &b))
                .unwrap_or_else(|| url.to_string())
        } else {
            base_url
        };
        let snapshot = if self.build_snapshot_on_nav {
            Some(build_snapshot_with_options(
                &doc,
                &effective_base,
                ExtractOptions {
                    main_only: self.main_only,
                    skip_interactive: self.skip_interactive,
                    mode: self.extract_mode,
                },
            ))
        } else {
            None
        };

        self.current_url = url.to_string();
        self.current_status = status;
        self.is_tls = is_tls;
        self.was_upgraded_https = was_upgraded_https;
        self.stylesheets_loaded = compiled_sheets.len();
        self.stylesheets_skipped = css_skipped_count;
        self.current_compiled_sheets = compiled_sheets;
        self.current_doc_is_spa_shell = is_spa_shell(&doc);
        self.doc = Some(doc);
        self.snapshot = snapshot;
        // Layout is deferred until a screenshot, hit-test, or viewport paint needs it.
        self.layout = None;
    }

    fn layout_with_images(
        &mut self,
        doc: &Document,
        width: u32,
        height: u32,
        base_url: &str,
    ) -> LayoutResult {
        #[cfg(feature = "visual")]
        {
            let images = self.load_document_images(doc, base_url);
            layout_document_with_images(doc, width, height, &images)
        }
        #[cfg(not(feature = "visual"))]
        {
            let _ = base_url;
            layout_document(doc, width, height)
        }
    }

    #[cfg(feature = "visual")]
    fn load_document_images(&mut self, doc: &Document, base_url: &str) -> ImageStore {
        const MAX_IMAGES: usize = 32;
        let mut store = ImageStore::new();
        for (loaded, img_id) in doc.find_all_by_tag("img").into_iter().enumerate() {
            if loaded >= MAX_IMAGES {
                break;
            }
            let Some(src) = doc.attr(img_id, "src") else {
                continue;
            };
            let src = src.trim();
            if src.is_empty() {
                continue;
            }
            let resolved = resolve_url(&base_url, src);
            match self.client.fetch_subresource_kind(
                &resolved,
                Some(&base_url),
                ResourceKind::Image,
            ) {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    if let Some(decoded) = decode_image_bytes(&resp.body) {
                        store.insert(
                            img_id,
                            orvix_layout::DecodedImage {
                                width: decoded.width,
                                height: decoded.height,
                                rgba: decoded.rgba,
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        store
    }

    fn fetch_external_stylesheets(
        &mut self,
        doc: &Document,
        base_url: &str,
        want_raw: bool,
    ) -> (Vec<String>, Vec<Arc<CompiledStylesheet>>, usize) {
        let mut raw_sheets = Vec::new();
        let mut compiled_sheets = Vec::new();
        let mut skipped = 0usize;
        let viewport_w = self.viewport.0;

        let mut slots: Vec<Option<(Option<String>, Arc<CompiledStylesheet>)>> = Vec::new();
        let mut to_fetch: Vec<(usize, String)> = Vec::new();

        for link_id in doc.find_all_by_tag("link") {
            if slots.len() >= MAX_EXTERNAL_STYLESHEETS {
                skipped += 1;
                continue;
            }
            let rel = doc.attr(link_id, "rel").unwrap_or("");
            let is_stylesheet = rel
                .split_whitespace()
                .any(|tok| tok.eq_ignore_ascii_case("stylesheet"));
            if !is_stylesheet {
                continue;
            }
            let Some(href) = doc.attr(link_id, "href") else {
                continue;
            };
            let href = href.trim();
            if href.is_empty() {
                continue;
            }
            let resolved = resolve_url(base_url, href);

            let cached = self
                .stylesheet_cache
                .lock()
                .ok()
                .and_then(|m| m.get(&resolved).cloned());
            if let Some(entry) = cached {
                let compiled = if entry.compiled_viewport == viewport_w {
                    Arc::clone(&entry.compiled)
                } else {
                    let recompiled = Arc::new(compile_stylesheet(&entry.raw, viewport_w as f32));
                    if let Ok(mut cache) = self.stylesheet_cache.lock() {
                        if let Some(slot) = cache.get_mut(&resolved) {
                            slot.compiled_viewport = viewport_w;
                            slot.compiled = Arc::clone(&recompiled);
                        }
                    }
                    recompiled
                };
                let raw_opt = if want_raw {
                    Some(entry.raw.to_string())
                } else {
                    None
                };
                slots.push(Some((raw_opt, compiled)));
            } else {
                let idx = slots.len();
                slots.push(None);
                to_fetch.push((idx, resolved));
            }
        }

        if to_fetch.len() == 1 {
            let (idx, resolved) = to_fetch.remove(0);
            match self.client.fetch_subresource_kind(
                &resolved,
                Some(base_url),
                ResourceKind::Style,
            ) {
                Ok(resp)
                    if (200..300).contains(&resp.status)
                        && resp.body.len() <= MAX_STYLESHEET_BYTES =>
                {
                    let text = resp.text();
                    let raw: Arc<str> = Arc::from(text.as_str());
                    let compiled = Arc::new(compile_stylesheet(&text, viewport_w as f32));
                    if let Ok(mut cache) = self.stylesheet_cache.lock() {
                        if cache.len() >= MAX_STYLESHEET_CACHE_ENTRIES {
                            cache.clear();
                        }
                        cache.insert(
                            resolved,
                            CachedStylesheet {
                                raw: Arc::clone(&raw),
                                compiled_viewport: viewport_w,
                                compiled: Arc::clone(&compiled),
                            },
                        );
                    }
                    slots[idx] = Some((if want_raw { Some(text) } else { None }, compiled));
                }
                _ => {
                    skipped += 1;
                }
            }
        } else if to_fetch.len() > 1 {
            let workers = to_fetch.len().min(4);
            let next_i = std::sync::atomic::AtomicUsize::new(0);
            let dns = self.client.dns_cache();
            let pool = self.client.conn_pool();
            let cookies = self.client.cookie_jar();
            let rate_limiter = self.client.rate_limiter();
            let policy = self.client.policy.clone();
            let fetched: Mutex<Vec<(usize, String, Option<String>)>> = Mutex::new(Vec::new());
            let worker_stats: Mutex<Vec<(orvix_net::PrivacyStats, usize)>> =
                Mutex::new(Vec::new());
            let fetched_ref = &fetched;
            let worker_stats_ref = &worker_stats;
            let to_fetch_ref = &to_fetch;
            let next_i_ref = &next_i;
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    let dns = Arc::clone(&dns);
                    let pool = pool.clone();
                    let cookies = cookies.clone();
                    let rate_limiter = Arc::clone(&rate_limiter);
                    let policy = policy.clone();
                    scope.spawn(move || {
                        let mut client = HttpClient::new(policy);
                        client.set_shared_dns_cache(dns);
                        client.set_shared_conn_pool(pool);
                        client.set_shared_cookie_jar(cookies);
                        client.set_shared_rate_limiter(rate_limiter);
                        loop {
                            let i = next_i_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if i >= to_fetch_ref.len() {
                                break;
                            }
                            let (idx, ref resolved) = to_fetch_ref[i];
                            let body = match client.fetch_subresource_kind(
                                resolved,
                                Some(base_url),
                                ResourceKind::Style,
                            ) {
                                Ok(resp)
                                    if (200..300).contains(&resp.status)
                                        && resp.body.len() <= MAX_STYLESHEET_BYTES =>
                                {
                                    Some(resp.text())
                                }
                                _ => None,
                            };
                            if let Ok(mut out) = fetched_ref.lock() {
                                out.push((idx, resolved.clone(), body));
                            }
                        }
                        if let Ok(mut ws) = worker_stats_ref.lock() {
                            ws.push((client.stats, client.connections_opened));
                        }
                    });
                }
            });
            if let Ok(stats_list) = worker_stats.into_inner() {
                for (st, conns) in stats_list {
                    self.client.stats.merge(st);
                    self.client.connections_opened += conns;
                }
            }
            if let Ok(results) = fetched.into_inner() {
                for (idx, resolved, body_opt) in results {
                    if let Some(text) = body_opt {
                        let raw: Arc<str> = Arc::from(text.as_str());
                        let compiled = Arc::new(compile_stylesheet(&text, viewport_w as f32));
                        if let Ok(mut cache) = self.stylesheet_cache.lock() {
                            if cache.len() >= MAX_STYLESHEET_CACHE_ENTRIES {
                                cache.clear();
                            }
                            cache.insert(
                                resolved,
                                CachedStylesheet {
                                    raw: Arc::clone(&raw),
                                    compiled_viewport: viewport_w,
                                    compiled: Arc::clone(&compiled),
                                },
                            );
                        }
                        slots[idx] = Some((if want_raw { Some(text) } else { None }, compiled));
                    } else {
                        skipped += 1;
                    }
                }
            }
        }

        for slot in slots.into_iter().flatten() {
            if let Some(raw) = slot.0 {
                raw_sheets.push(raw);
            }
            compiled_sheets.push(slot.1);
        }

        (raw_sheets, compiled_sheets, skipped)
    }

    fn refresh_view(&mut self) {
        let base_url = self.effective_base_url();
        let viewport_w = self.viewport.0 as f32;
        if let Some(doc) = self.doc.as_mut() {
            let css_refs: Vec<&CompiledStylesheet> = self
                .current_compiled_sheets
                .iter()
                .map(|s| s.as_ref())
                .collect();
            apply_styles_with_compiled(doc, &css_refs, viewport_w);
            self.snapshot = Some(build_snapshot_with_options(
                doc,
                &base_url,
                ExtractOptions {
                    main_only: self.main_only,
                    skip_interactive: self.skip_interactive,
                    mode: self.extract_mode,
                },
            ));
        }
        self.layout = None;
    }

    fn find_enclosing_form(doc: &Document, start: NodeId) -> Option<NodeId> {
        if let Some(explicit_id) = doc.attr(start, "form") {
            if let Some(fid) = doc
                .find_all_by_tag_composed("form")
                .into_iter()
                .find(|&f| doc.attr(f, "id") == Some(explicit_id))
            {
                return Some(fid);
            }
        }
        let mut cur = Some(start);
        while let Some(id) = cur {
            if doc.tag(id).map(|t| t.eq_ignore_ascii_case("form")).unwrap_or(false) {
                return Some(id);
            }
            cur = doc.parent(id);
        }
        None
    }

    fn click_node(&mut self, node_id: NodeId) -> Result<String, AgentError> {
        let mut js_prevented_default = false;
        let had_js = self.js.is_some();
        if let Some(js) = self.js.as_mut() {
            let base_url = self.doc.as_ref().and_then(|d| d.base_url())
                .map(|b| resolve_url(&self.current_url, &b))
                .unwrap_or_else(|| self.current_url.clone());
            if let Some(doc) = self.doc.as_mut() {
                js_prevented_default = js
                    .dispatch_click(doc, &mut self.client, &base_url, node_id)
                    .map_err(AgentError::Js)?;
            }
            self.refresh_view();
        }

        if js_prevented_default {
            return Ok("click handled by JS (default prevented)".into());
        }

        let (tag, href, input_type, node_form) = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            let tag = doc.tag(node_id).unwrap_or("").to_ascii_lowercase();
            let href = doc.attr(node_id, "href").map(|s| s.to_string());
            let input_type = doc
                .attr(node_id, "type")
                .map(|s| s.to_ascii_lowercase());
            let node_form = Self::find_enclosing_form(doc, node_id);
            (tag, href, input_type, node_form)
        };

        if tag == "a" {
            let raw_href = href
                .ok_or_else(|| AgentError::NotFound("<a> element has no href".into()))?;
            let resolved = resolve_url(&self.effective_base_url(), &raw_href);
            self.navigate(&resolved)?;
            return Ok(format!("navigated to {}", self.current_url));
        }

        if tag == "input" && input_type.as_deref() == Some("checkbox") {
            let checked = {
                let doc = self.doc.as_mut().ok_or(AgentError::NoDocument)?;
                toggle_checked_attr(doc, node_id, None)
            };
            self.refresh_view();
            return Ok(format!("checkbox set to {}", checked));
        }

        if tag == "input" && input_type.as_deref() == Some("radio") {
            let name = self
                .doc
                .as_ref()
                .and_then(|d| d.attr(node_id, "name"))
                .map(|s| s.to_string());
            if let Some(doc) = self.doc.as_mut() {
                uncheck_radio_group(doc, node_form, name.as_deref());
                set_checked_attr(doc, node_id, true);
            }
            self.refresh_view();
            return Ok("radio selected".into());
        }

        let is_submit = (tag == "button"
            && !matches!(input_type.as_deref(), Some("button") | Some("reset")))
            || (tag == "input"
                && matches!(input_type.as_deref(), Some("submit") | Some("image")));

        if is_submit {
            if let Some(form_id) = node_form {
                self.submit_form(form_id)?;
                if self.current_status >= 400 {
                    return Err(http_rejected(
                        self.current_status,
                        self.snapshot
                            .as_ref()
                            .map(|s| s.text.as_str())
                            .unwrap_or(""),
                    ));
                }
                return Ok(format!(
                    "submitted form -> {} (HTTP {})",
                    self.current_url, self.current_status
                ));
            }
            // Plain <button> outside any <form> (e.g. calculator.html buttons).
            if tag == "button" && input_type.as_deref() != Some("submit") {
                return Ok("clicked button".into());
            }
            return Err(AgentError::NoForm(
                "submit element is not inside a <form>".into(),
            ));
        }

        if tag == "button" {
            return Ok("clicked button".into());
        }

        // If a clickable wrapper lives inside an <a> tag, follow the ancestor link.
        let ancestor_href = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            let mut cur = doc.parent(node_id);
            let mut found = None;
            while let Some(id) = cur {
                if doc.tag(id).map(|t| t.eq_ignore_ascii_case("a")).unwrap_or(false) {
                    if let Some(h) = doc.attr(id, "href") {
                        found = Some(h.to_string());
                        break;
                    }
                }
                cur = doc.parent(id);
            }
            found
        };
        if let Some(raw_href) = ancestor_href {
            let resolved = resolve_url(&self.effective_base_url(), &raw_href);
            self.navigate(&resolved)?;
            return Ok(format!("navigated to {}", self.current_url));
        }

        if had_js {
            return Ok(format!("clicked <{}>", tag));
        }

        Err(AgentError::InvalidInput(format!(
            "element <{}> is not clickable",
            tag
        )))
    }

    fn fill_node(&mut self, node_id: NodeId, value: &str) -> Result<String, AgentError> {
        let (tag, input_type, node_form, name) = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            let tag = doc.tag(node_id).unwrap_or("").to_ascii_lowercase();
            let input_type = doc
                .attr(node_id, "type")
                .map(|s| s.to_ascii_lowercase());
            let node_form = Self::find_enclosing_form(doc, node_id);
            let name = doc.attr(node_id, "name").map(|s| s.to_string());
            (tag, input_type, node_form, name)
        };

        if !matches!(tag.as_str(), "input" | "textarea" | "select") {
            return Err(AgentError::InvalidInput(format!(
                "element <{}> is not fillable",
                tag
            )));
        }

        let result_msg = if tag == "input" && input_type.as_deref() == Some("checkbox") {
            let desired = parse_bool_toggle(value);
            let checked = {
                let doc = self.doc.as_mut().ok_or(AgentError::NoDocument)?;
                toggle_checked_attr(doc, node_id, desired)
            };
            format!("checkbox set to {}", checked)
        } else if tag == "input" && input_type.as_deref() == Some("radio") {
            let desired = parse_bool_toggle(value).unwrap_or(true);
            if let Some(doc) = self.doc.as_mut() {
                if desired {
                    uncheck_radio_group(doc, node_form, name.as_deref());
                }
                set_checked_attr(doc, node_id, desired);
            }
            format!("radio set to {}", desired)
        } else if let Some(doc) = self.doc.as_mut() {
            set_input_value(doc, node_id, value);
            format!("filled <{}>", tag)
        } else {
            return Err(AgentError::NoDocument);
        };

        if let Some(js) = self.js.as_mut() {
            let base_url = self
                .doc
                .as_ref()
                .and_then(|d| d.base_url())
                .map(|b| resolve_url(&self.current_url, &b))
                .unwrap_or_else(|| self.current_url.clone());
            if let Some(doc) = self.doc.as_mut() {
                js.dispatch_input(doc, &mut self.client, &base_url, node_id)
                    .map_err(AgentError::Js)?;
            }
        }
        self.refresh_view();
        Ok(result_msg)
    }

    fn submit_node(&mut self, node_id: NodeId) -> Result<&PageSnapshot, AgentError> {
        let form_id = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            Self::find_enclosing_form(doc, node_id)
                .ok_or_else(|| AgentError::NoForm("element is not inside a <form>".into()))?
        };
        self.submit_form(form_id)
    }

    fn submit_form(&mut self, form_id: NodeId) -> Result<&PageSnapshot, AgentError> {
        let base_url = self.effective_base_url();
        if let Some(js) = self.js.as_mut() {
            let prevented = if let Some(doc) = self.doc.as_mut() {
                js.dispatch_submit(doc, &mut self.client, &base_url, form_id)
                    .map_err(AgentError::Js)?
            } else {
                false
            };
            if prevented {
                self.refresh_view();
                return self.snapshot.as_ref().ok_or(AgentError::NoDocument);
            }
        }

        let (method, action_url, fields) = {
            let doc = self.doc.as_ref().ok_or(AgentError::NoDocument)?;
            build_form_submission(doc, form_id, &base_url)
                .ok_or_else(|| AgentError::NoForm("failed to build form submission".into()))?
        };

        let resp = if method.eq_ignore_ascii_case("POST") {
            self.client.post_form(&action_url, &fields)?
        } else {
            let query = encode_form(&fields);
            let url = append_query(&action_url, &query);
            self.client.get(&url)?
        };
        let status = resp.status;
        let snippet = body_snippet(&resp);
        self.load_response(resp, true)?;
        if status >= 400 {
            return Err(http_rejected(status, &snippet));
        }
        self.snapshot.as_ref().ok_or(AgentError::NoDocument)
    }
}

fn http_rejected(status: u16, snippet: &str) -> AgentError {
    AgentError::HttpRejected {
        status,
        status_text: reason_phrase(status).to_string(),
        snippet: snippet.chars().take(180).collect(),
    }
}

fn body_snippet(resp: &orvix_net::Response) -> String {
    let text = resp.text();
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(180).collect()
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}

fn decode_response_html(resp: &Response) -> String {
    decode_entry_html(&resp.body, &resp.content_type)
}

fn decode_entry_html(body: &[u8], content_type: &str) -> String {
    let raw = decode_text(body, content_type);
    let ct = content_type.to_ascii_lowercase();
    if ct.starts_with("text/plain") {
        format!("<pre>{}</pre>", escape_html(&raw))
    } else {
        raw
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

fn parse_bool_toggle(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" | "checked" => Some(true),
        "false" | "0" | "no" | "off" | "unchecked" => Some(false),
        "toggle" | "" => None,
        _ => Some(true),
    }
}

fn set_checked_attr(doc: &mut Document, node_id: NodeId, checked: bool) {
    if checked {
        doc.set_attr(node_id, "checked", "");
    } else {
        doc.remove_attr(node_id, "checked");
    }
}

fn toggle_checked_attr(doc: &mut Document, node_id: NodeId, desired: Option<bool>) -> bool {
    let currently_checked = doc.attr(node_id, "checked").is_some();
    let next = desired.unwrap_or(!currently_checked);
    set_checked_attr(doc, node_id, next);
    next
}

fn uncheck_radio_group(doc: &mut Document, form_id: Option<NodeId>, name: Option<&str>) {
    let Some(name) = name else { return };
    if name.is_empty() {
        return;
    }
    let inputs = doc.find_all_by_tag_composed("input");
    for id in inputs {
        let is_radio = doc
            .attr(id, "type")
            .map(|t| t.eq_ignore_ascii_case("radio"))
            .unwrap_or(false);
        if !is_radio {
            continue;
        }
        if doc.attr(id, "name") != Some(name) {
            continue;
        }
        if BrowserSession::find_enclosing_form(doc, id) == form_id {
            set_checked_attr(doc, id, false);
        }
    }
}

fn append_query(url: &str, query: &str) -> String {
    let (base, frag) = match url.find('#') {
        Some(pos) => (&url[..pos], &url[pos..]),
        None => (url, ""),
    };
    let base_no_q = match base.find('?') {
        Some(pos) => &base[..pos],
        None => base,
    };
    if query.is_empty() {
        format!("{}{}", base_no_q, frag)
    } else {
        format!("{}?{}{}", base_no_q, query, frag)
    }
}
