//! Hand-written zero-dependency CLI argument parser for `orvix`.

use std::fmt;

pub use orvix_net::RuntimeProfile;

pub const DEFAULT_VIEWPORT_W: u32 = 1024;
pub const DEFAULT_VIEWPORT_H: u32 = 768;
pub const DEFAULT_TIMEOUT_SECS: u64 = 15;
pub const DEFAULT_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_JS_MEM_MB: usize = 64;
pub const DEFAULT_JS_MEM_MAX_MB: usize = if cfg!(target_os = "android") { 128 } else { 256 };
pub const DEFAULT_JS_TIMEOUT_MS: u64 = 8000;
pub const MAX_VIEWPORT_DIM: u32 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpFormat {
    Text,
    Markdown,
    Json,
    Agent,
    Links,
    Data,
    Jsonl,
}

impl DumpFormat {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "text" | "txt" => Some(Self::Text),
            "markdown" | "md" => Some(Self::Markdown),
            "json" => Some(Self::Json),
            "agent" => Some(Self::Agent),
            "links" => Some(Self::Links),
            "data" | "structured" => Some(Self::Data),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Json => "json",
            Self::Agent => "agent",
            Self::Links => "links",
            Self::Data => "data",
            Self::Jsonl => "jsonl",
        }
    }
}

impl fmt::Display for DumpFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Help,
    Version,
    Interactive { url: Option<String>, gui: bool },
    Dump { format: DumpFormat, urls: Vec<String> },
    Screenshot { out_path: String, url: String },
    Agent,
    Serve { addr: String, token: Option<String> },
    Mcp,
    Crawl { seed_url: String, format: DumpFormat },
    Sitemap { sitemap_url: String, format: DumpFormat },
    Search { query: String, format: DumpFormat },
    Doctor,
    Update { check_only: bool, rollback: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub profile: RuntimeProfile,
    pub allow_http: bool,
    pub block_trackers: bool,
    pub blocklist_file: Option<String>,
    pub fetch_css: bool,
    pub main_only: bool,
    pub max_chars: Option<usize>,
    pub selector: Option<String>,
    pub chunk_size: Option<usize>,
    pub crawl_depth: usize,
    pub max_pages: usize,
    pub search_limit: usize,
    pub search_url: Option<String>,
    pub allow_subdomains: bool,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub show_progress: bool,
    pub retries: usize,
    pub delay_ms: u64,
    pub delay_jitter_ms: u64,
    /// Optional persistent Netscape cookie-jar path.
    pub cookie_jar: Option<String>,
    /// Optional forward proxy URL (`http://` CONNECT or `socks5://`).
    pub proxy: Option<String>,
    /// Minimum per-host delay between requests in milliseconds (0 = off; Retry-After still honored).
    pub rate_limit_ms: u64,
    /// CAPTCHA solver provider ("capsolver" or "2captcha").
    pub captcha_provider: Option<String>,
    /// CAPTCHA solver API key (or env CAPSOLVER_API_KEY / ORVIX_CAPTCHA_KEY).
    pub captcha_key: Option<String>,
    /// Automatically solve CAPTCHAs encountered during navigation.
    pub auto_captcha: bool,
    pub out_dir: Option<String>,
    pub cache_dir: Option<String>,
    pub cache_ttl_secs: u64,
    pub min_words: usize,
    pub read_stdin: bool,
    pub dedup: bool,
    pub dedup_blocks: bool,
    pub keep_going: bool,
    pub viewport_w: u32,
    pub viewport_h: u32,
    pub timeout_secs: u64,
    pub max_bytes: usize,
    pub show_stats: bool,
    pub headless: bool,
    pub gui: bool,
    pub enable_js: bool,
    pub js_auto: bool,
    pub js_mem_mb: usize,
    pub js_mem_max_mb: usize,
    pub js_timeout_ms: u64,
    pub jobs: usize,
    pub screenshot_chrome: bool,
    pub no_update: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self::for_profile(RuntimeProfile::Compat)
    }
}

impl Options {
    pub fn for_profile(profile: RuntimeProfile) -> Self {
        let compat = profile == RuntimeProfile::Compat;
        let ai = profile == RuntimeProfile::Ai;
        Self {
            profile,
            allow_http: compat || ai,
            block_trackers: !compat,
            blocklist_file: None,
            fetch_css: profile.default_fetch_css(),
            main_only: ai,
            max_chars: None,
            selector: None,
            chunk_size: None,
            crawl_depth: 1,
            max_pages: 50,
            search_limit: 15,
            search_url: None,
            allow_subdomains: false,
            include_patterns: Vec::new(),
            exclude_patterns: Vec::new(),
            show_progress: false,
            retries: 0,
            delay_ms: 0,
            delay_jitter_ms: 0,
            cookie_jar: None,
            proxy: None,
            rate_limit_ms: 0,
            captcha_provider: None,
            captcha_key: None,
            auto_captcha: false,
            out_dir: None,
            cache_dir: None,
            cache_ttl_secs: 3600,
            min_words: 0,
            read_stdin: false,
            dedup: false,
            dedup_blocks: false,
            keep_going: false,
            viewport_w: DEFAULT_VIEWPORT_W,
            viewport_h: DEFAULT_VIEWPORT_H,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            max_bytes: DEFAULT_MAX_BYTES,
            show_stats: false,
            headless: false,
            gui: false,
            enable_js: profile.default_enable_js(),
            js_auto: false,
            js_mem_mb: DEFAULT_JS_MEM_MB,
            js_mem_max_mb: DEFAULT_JS_MEM_MAX_MB,
            js_timeout_ms: DEFAULT_JS_TIMEOUT_MS,
            jobs: 1,
            screenshot_chrome: false,
            no_update: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliConfig {
    pub mode: Mode,
    pub options: Options,
}

fn looks_like_url(s: &str) -> bool {
    s.contains("://")
        || s.starts_with('/')
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with("data:")
        || s.contains('.')
}

pub fn parse_viewport(spec: &str) -> Result<(u32, u32), String> {
    let lower = spec.to_ascii_lowercase();
    let (w_str, h_str) = lower
        .split_once('x')
        .ok_or_else(|| format!("invalid viewport '{}': expected WxH (e.g. 1024x768)", spec))?;
    let w: u32 = w_str
        .trim()
        .parse()
        .map_err(|_| format!("invalid viewport width '{}' in '{}'", w_str, spec))?;
    let h: u32 = h_str
        .trim()
        .parse()
        .map_err(|_| format!("invalid viewport height '{}' in '{}'", h_str, spec))?;
    if w == 0 || h == 0 || w > MAX_VIEWPORT_DIM || h > MAX_VIEWPORT_DIM {
        return Err(format!(
            "viewport {}x{} out of range (1..={} per axis)",
            w, h, MAX_VIEWPORT_DIM
        ));
    }
    Ok((w, h))
}

pub fn parse_args<I, S>(iter: I) -> Result<CliConfig, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = iter.into_iter().map(Into::into).collect();
    let mut opts = Options::default();
    let mut profile = RuntimeProfile::Compat;
    let mut profile_explicit = false;
    let mut js_override: Option<bool> = None;
    let mut js_auto = false;
    let mut block_override: Option<bool> = None;
    let mut allow_http_override: Option<bool> = None;
    let mut css_override: Option<bool> = None;
    let mut main_only_override: Option<bool> = None;
    let mut dump_format: Option<DumpFormat> = None;
    let mut screenshot_path: Option<String> = None;
    let mut agent_mode = false;
    let mut serve_addr: Option<String> = None;
    let mut serve_token: Option<String> = None;
    let mut update_flag = false;
    let mut update_check_flag = false;
    let mut update_rollback_flag = false;
    let mut positional: Vec<String> = Vec::new();
    let mut end_of_flags = false;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if end_of_flags {
            positional.push(arg.clone());
            i += 1;
            continue;
        }

        match arg.as_str() {
            "--" => end_of_flags = true,
            "-h" | "--help" => {
                return Ok(CliConfig {
                    mode: Mode::Help,
                    options: opts,
                });
            }
            "-V" | "--version" => {
                return Ok(CliConfig {
                    mode: Mode::Version,
                    options: opts,
                });
            }
            "--headless" => opts.headless = true,
            "--gui" => opts.gui = true,
            "--chrome" => opts.screenshot_chrome = true,
            "--no-update" => opts.no_update = true,
            "--update" => update_flag = true,
            "--check-update" => update_check_flag = true,
            "--check" => update_check_flag = true,
            "--rollback" => update_rollback_flag = true,
            "--allow-http" => allow_http_override = Some(true),
            "--https-only" => allow_http_override = Some(false),
            "--no-block" => block_override = Some(false),
            "--block" => block_override = Some(true),
            "--no-css" => css_override = Some(false),
            "--css" => css_override = Some(true),
            "--only-main" => main_only_override = Some(true),
            "--full" => main_only_override = Some(false),
            "--stdin" => opts.read_stdin = true,
            "--dedup" => opts.dedup = true,
            "--dedup-blocks" => opts.dedup_blocks = true,
            "--keep-going" => opts.keep_going = true,
            "--max-chars" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--max-chars requires a character count".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --max-chars value '{}'", val))?;
                if n == 0 {
                    return Err("--max-chars must be greater than 0".to_string());
                }
                opts.max_chars = Some(n);
                i += 1;
            }
            "--max-tokens" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--max-tokens requires a token budget".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --max-tokens value '{}'", val))?;
                if n == 0 {
                    return Err("--max-tokens must be greater than 0".to_string());
                }
                opts.max_chars = Some(n.saturating_mul(4));
                i += 1;
            }
            "--allow-subdomains" => opts.allow_subdomains = true,
            "--progress" => opts.show_progress = true,
            "--retries" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--retries requires a retry count (0..=10)".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --retries value '{}'", val))?;
                if n > 10 {
                    return Err("--retries must be between 0 and 10".to_string());
                }
                opts.retries = n;
                i += 1;
            }
            "--delay-ms" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--delay-ms requires milliseconds".to_string())?;
                let ms: u64 = val
                    .parse()
                    .map_err(|_| format!("invalid --delay-ms value '{}'", val))?;
                opts.delay_ms = ms;
                i += 1;
            }
            "--delay-jitter-ms" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--delay-jitter-ms requires milliseconds".to_string())?;
                let ms: u64 = val
                    .parse()
                    .map_err(|_| format!("invalid --delay-jitter-ms value '{}'", val))?;
                opts.delay_jitter_ms = ms;
                i += 1;
            }
            "--cookie-jar" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--cookie-jar requires a file path".to_string())?;
                if val.is_empty() {
                    return Err("--cookie-jar path must not be empty".to_string());
                }
                opts.cookie_jar = Some(val.clone());
                i += 1;
            }
            "--proxy" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--proxy requires a proxy URL".to_string())?;
                orvix_net::ProxyConfig::parse(val)
                    .map_err(|e| format!("invalid --proxy '{}': {}", val, e))?;
                opts.proxy = Some(val.trim().to_string());
                i += 1;
            }
            "--rate-limit-ms" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--rate-limit-ms requires milliseconds".to_string())?;
                let ms: u64 = val
                    .parse()
                    .map_err(|_| format!("invalid --rate-limit-ms value '{}'", val))?;
                opts.rate_limit_ms = ms;
                i += 1;
            }
            "--auto-captcha" => opts.auto_captcha = true,
            "--captcha-provider" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--captcha-provider requires capsolver|2captcha".to_string())?;
                match val.to_ascii_lowercase().as_str() {
                    "capsolver" | "2captcha" | "twocaptcha" => {
                        opts.captcha_provider = Some(val.to_ascii_lowercase());
                    }
                    _ => {
                        return Err(format!(
                            "invalid --captcha-provider '{}': expected capsolver|2captcha",
                            val
                        ));
                    }
                }
                i += 1;
            }
            "--captcha-key" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--captcha-key requires an API key".to_string())?;
                if val.trim().is_empty() {
                    return Err("--captcha-key must not be empty".to_string());
                }
                opts.captcha_key = Some(val.clone());
                i += 1;
            }
            "--out-dir" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--out-dir requires a directory path".to_string())?;
                if val.is_empty() {
                    return Err("--out-dir path must not be empty".to_string());
                }
                opts.out_dir = Some(val.clone());
                i += 1;
            }
            "--cache-dir" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--cache-dir requires a directory path".to_string())?;
                if val.is_empty() {
                    return Err("--cache-dir path must not be empty".to_string());
                }
                opts.cache_dir = Some(val.clone());
                i += 1;
            }
            "--cache-ttl" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--cache-ttl requires seconds".to_string())?;
                let secs: u64 = val
                    .parse()
                    .map_err(|_| format!("invalid --cache-ttl value '{}'", val))?;
                opts.cache_ttl_secs = secs;
                i += 1;
            }
            "--min-words" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--min-words requires a word count".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --min-words value '{}'", val))?;
                opts.min_words = n;
                i += 1;
            }
            "--include" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--include requires a URL substring pattern".to_string())?;
                if val.is_empty() {
                    return Err("--include pattern must not be empty".to_string());
                }
                opts.include_patterns.push(val.clone());
                i += 1;
            }
            "--exclude" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--exclude requires a URL substring pattern".to_string())?;
                if val.is_empty() {
                    return Err("--exclude pattern must not be empty".to_string());
                }
                opts.exclude_patterns.push(val.clone());
                i += 1;
            }
            "--selector" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--selector requires a CSS selector".to_string())?;
                opts.selector = Some(val.clone());
                i += 1;
            }
            "--chunk" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--chunk requires a character size".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --chunk value '{}'", val))?;
                if n == 0 {
                    return Err("--chunk must be greater than 0".to_string());
                }
                opts.chunk_size = Some(n);
                i += 1;
            }
            "--depth" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--depth requires a non-negative integer".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --depth value '{}'", val))?;
                if n > 16 {
                    return Err("--depth must be between 0 and 16".to_string());
                }
                opts.crawl_depth = n;
                i += 1;
            }
            "--max-pages" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--max-pages requires a page limit".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --max-pages value '{}'", val))?;
                if n == 0 {
                    return Err("--max-pages must be greater than 0".to_string());
                }
                opts.max_pages = n;
                i += 1;
            }
            "--limit" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--limit requires a positive integer".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --limit value '{}'", val))?;
                if n == 0 || n > 50 {
                    return Err("--limit must be between 1 and 50".to_string());
                }
                opts.search_limit = n;
                i += 1;
            }
            "--search-url" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--search-url requires a URL".to_string())?;
                if val.trim().is_empty() {
                    return Err("--search-url must not be empty".to_string());
                }
                opts.search_url = Some(val.trim().to_string());
                i += 1;
            }
            "--js-auto" => {
                js_auto = true;
                js_override = Some(false);
            }
            "--js" => {
                js_auto = false;
                js_override = Some(true);
            }
            "--no-js" => {
                js_auto = false;
                js_override = Some(false);
            }
            "-j" | "--jobs" | "--concurrency" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "-j/--jobs requires a concurrency count".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid -j/--jobs value '{}'", val))?;
                if n == 0 || n > 64 {
                    return Err("-j/--jobs must be between 1 and 64".to_string());
                }
                opts.jobs = n;
                i += 1;
            }
            "--profile" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--profile requires privacy|compat|ai".to_string())?;
                profile = RuntimeProfile::parse(val).ok_or_else(|| {
                    format!("invalid --profile '{}': expected privacy|compat|ai", val)
                })?;
                profile_explicit = true;
                i += 1;
            }
            "--stats" => opts.show_stats = true,
            "--agent" => agent_mode = true,
            "--dump" => {
                if let Some(next) = args.get(i + 1) {
                    if let Some(fmt) = DumpFormat::parse(next) {
                        dump_format = Some(fmt);
                        i += 1;
                    } else if next.starts_with('-') {
                        return Err(format!(
                            "invalid --dump format '{}': expected text|markdown|json|agent|links",
                            next
                        ));
                    } else if looks_like_url(next) {
                        // Treat `--dump <url>` as `--dump text <url>`
                        dump_format = Some(DumpFormat::Text);
                    } else {
                        return Err(format!(
                            "invalid --dump format '{}': expected text|markdown|json|agent|links",
                            next
                        ));
                    }
                } else {
                    dump_format = Some(DumpFormat::Text);
                }
            }
            "--screenshot" => {
                let path = args.get(i + 1).ok_or_else(|| {
                    "--screenshot requires an output path (.png or .ppm)".to_string()
                })?;
                screenshot_path = Some(path.clone());
                i += 1;
            }
            "--serve" => {
                let addr = args.get(i + 1).ok_or_else(|| {
                    "--serve requires a bind address (e.g. 127.0.0.1:8765)".to_string()
                })?;
                serve_addr = Some(addr.clone());
                i += 1;
            }
            "--token" => {
                let tok = args
                    .get(i + 1)
                    .ok_or_else(|| "--token requires a value".to_string())?;
                serve_token = Some(tok.clone());
                i += 1;
            }
            "--blocklist" => {
                let file = args
                    .get(i + 1)
                    .ok_or_else(|| "--blocklist requires a hosts file path".to_string())?;
                opts.blocklist_file = Some(file.clone());
                i += 1;
            }
            "--viewport" => {
                let spec = args
                    .get(i + 1)
                    .ok_or_else(|| "--viewport requires WxH (e.g. 1024x768)".to_string())?;
                let (w, h) = parse_viewport(spec)?;
                opts.viewport_w = w;
                opts.viewport_h = h;
                i += 1;
            }
            "--timeout" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--timeout requires seconds".to_string())?;
                let secs: u64 = val
                    .parse()
                    .map_err(|_| format!("invalid --timeout value '{}'", val))?;
                if secs == 0 {
                    return Err("--timeout must be at least 1 second".to_string());
                }
                opts.timeout_secs = secs;
                i += 1;
            }
            "--max-bytes" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--max-bytes requires a byte count".to_string())?;
                let n: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --max-bytes value '{}'", val))?;
                if n == 0 {
                    return Err("--max-bytes must be greater than 0".to_string());
                }
                opts.max_bytes = n;
                i += 1;
            }
            "--js-mem" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--js-mem requires a memory limit in MB".to_string())?;
                let mb: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --js-mem value '{}'", val))?;
                if mb == 0 {
                    return Err("--js-mem must be at least 1 MB".to_string());
                }
                opts.js_mem_mb = mb;
                i += 1;
            }
            "--js-mem-max" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--js-mem-max requires a memory ceiling in MB".to_string())?;
                let mb: usize = val
                    .parse()
                    .map_err(|_| format!("invalid --js-mem-max value '{}'", val))?;
                if mb == 0 {
                    return Err("--js-mem-max must be at least 1 MB".to_string());
                }
                opts.js_mem_max_mb = mb;
                i += 1;
            }
            "--js-timeout" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| "--js-timeout requires a timeout in milliseconds".to_string())?;
                let ms: u64 = val
                    .parse()
                    .map_err(|_| format!("invalid --js-timeout value '{}'", val))?;
                if ms == 0 {
                    return Err("--js-timeout must be at least 1 ms".to_string());
                }
                opts.js_timeout_ms = ms;
                i += 1;
            }
            s if s.starts_with("--") => {
                if let Some((k, v)) = s.split_once('=') {
                    match k {
                        "--dump" => {
                            let fmt = DumpFormat::parse(v).ok_or_else(|| {
                                format!(
                                    "invalid --dump format '{}': expected text|markdown|json|agent|links|data|jsonl",
                                    v
                                )
                            })?;
                            dump_format = Some(fmt);
                        }
                        "--screenshot" => screenshot_path = Some(v.to_string()),
                        "--serve" => serve_addr = Some(v.to_string()),
                        "--token" => serve_token = Some(v.to_string()),
                        "--blocklist" => opts.blocklist_file = Some(v.to_string()),
                        "--viewport" => {
                            let (w, h) = parse_viewport(v)?;
                            opts.viewport_w = w;
                            opts.viewport_h = h;
                        }
                        "--timeout" => {
                            let secs: u64 = v
                                .parse()
                                .map_err(|_| format!("invalid --timeout value '{}'", v))?;
                            if secs == 0 {
                                return Err("--timeout must be at least 1 second".to_string());
                            }
                            opts.timeout_secs = secs;
                        }
                        "--max-bytes" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --max-bytes value '{}'", v))?;
                            if n == 0 {
                                return Err("--max-bytes must be greater than 0".to_string());
                            }
                            opts.max_bytes = n;
                        }
                        "--js-mem" => {
                            let mb: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --js-mem value '{}'", v))?;
                            if mb == 0 {
                                return Err("--js-mem must be at least 1 MB".to_string());
                            }
                            opts.js_mem_mb = mb;
                        }
                        "--js-mem-max" => {
                            let mb: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --js-mem-max value '{}'", v))?;
                            if mb == 0 {
                                return Err("--js-mem-max must be at least 1 MB".to_string());
                            }
                            opts.js_mem_max_mb = mb;
                        }
                        "--js-timeout" => {
                            let ms: u64 = v
                                .parse()
                                .map_err(|_| format!("invalid --js-timeout value '{}'", v))?;
                            if ms == 0 {
                                return Err("--js-timeout must be at least 1 ms".to_string());
                            }
                            opts.js_timeout_ms = ms;
                        }
                        "--profile" => {
                            profile = RuntimeProfile::parse(v).ok_or_else(|| {
                                format!("invalid --profile '{}': expected privacy|compat|ai", v)
                            })?;
                            profile_explicit = true;
                        }
                        "--js" if v.eq_ignore_ascii_case("auto") => {
                            js_auto = true;
                            js_override = Some(false);
                        }
                        "--selector" => opts.selector = Some(v.to_string()),
                        "--retries" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --retries value '{}'", v))?;
                            if n > 10 {
                                return Err("--retries must be between 0 and 10".to_string());
                            }
                            opts.retries = n;
                        }
                        "--delay-ms" => {
                            let ms: u64 = v
                                .parse()
                                .map_err(|_| format!("invalid --delay-ms value '{}'", v))?;
                            opts.delay_ms = ms;
                        }
                        "--delay-jitter-ms" => {
                            let ms: u64 = v.parse().map_err(|_| {
                                format!("invalid --delay-jitter-ms value '{}'", v)
                            })?;
                            opts.delay_jitter_ms = ms;
                        }
                        "--cookie-jar" => {
                            if v.is_empty() {
                                return Err("--cookie-jar path must not be empty".to_string());
                            }
                            opts.cookie_jar = Some(v.to_string());
                        }
                        "--proxy" => {
                            orvix_net::ProxyConfig::parse(v)
                                .map_err(|e| format!("invalid --proxy '{}': {}", v, e))?;
                            opts.proxy = Some(v.trim().to_string());
                        }
                        "--rate-limit-ms" => {
                            let ms: u64 = v.parse().map_err(|_| {
                                format!("invalid --rate-limit-ms value '{}'", v)
                            })?;
                            opts.rate_limit_ms = ms;
                        }
                        "--auto-captcha" if v.eq_ignore_ascii_case("true") => {
                            opts.auto_captcha = true;
                        }
                        "--auto-captcha" if v.eq_ignore_ascii_case("false") => {
                            opts.auto_captcha = false;
                        }
                        "--captcha-provider" => match v.to_ascii_lowercase().as_str() {
                            "capsolver" | "2captcha" | "twocaptcha" => {
                                opts.captcha_provider = Some(v.to_ascii_lowercase());
                            }
                            _ => {
                                return Err(format!(
                                    "invalid --captcha-provider '{}': expected capsolver|2captcha",
                                    v
                                ));
                            }
                        },
                        "--captcha-key" => {
                            if v.trim().is_empty() {
                                return Err("--captcha-key must not be empty".to_string());
                            }
                            opts.captcha_key = Some(v.to_string());
                        }
                        "--out-dir" => {
                            if v.is_empty() {
                                return Err("--out-dir path must not be empty".to_string());
                            }
                            opts.out_dir = Some(v.to_string());
                        }
                        "--cache-dir" => {
                            if v.is_empty() {
                                return Err("--cache-dir path must not be empty".to_string());
                            }
                            opts.cache_dir = Some(v.to_string());
                        }
                        "--cache-ttl" => {
                            let secs: u64 = v
                                .parse()
                                .map_err(|_| format!("invalid --cache-ttl value '{}'", v))?;
                            opts.cache_ttl_secs = secs;
                        }
                        "--min-words" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --min-words value '{}'", v))?;
                            opts.min_words = n;
                        }
                        "--include" => {
                            if v.is_empty() {
                                return Err("--include pattern must not be empty".to_string());
                            }
                            opts.include_patterns.push(v.to_string());
                        }
                        "--exclude" => {
                            if v.is_empty() {
                                return Err("--exclude pattern must not be empty".to_string());
                            }
                            opts.exclude_patterns.push(v.to_string());
                        }
                        "--chunk" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --chunk value '{}'", v))?;
                            if n == 0 {
                                return Err("--chunk must be greater than 0".to_string());
                            }
                            opts.chunk_size = Some(n);
                        }
                        "--depth" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --depth value '{}'", v))?;
                            if n > 16 {
                                return Err("--depth must be between 0 and 16".to_string());
                            }
                            opts.crawl_depth = n;
                        }
                        "--max-pages" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --max-pages value '{}'", v))?;
                            if n == 0 {
                                return Err("--max-pages must be greater than 0".to_string());
                            }
                            opts.max_pages = n;
                        }
                        "--limit" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --limit value '{}'", v))?;
                            if n == 0 || n > 50 {
                                return Err("--limit must be between 1 and 50".to_string());
                            }
                            opts.search_limit = n;
                        }
                        "--search-url" => {
                            if v.trim().is_empty() {
                                return Err("--search-url must not be empty".to_string());
                            }
                            opts.search_url = Some(v.trim().to_string());
                        }
                        "--max-chars" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --max-chars value '{}'", v))?;
                            if n == 0 {
                                return Err("--max-chars must be greater than 0".to_string());
                            }
                            opts.max_chars = Some(n);
                        }
                        "--max-tokens" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid --max-tokens value '{}'", v))?;
                            if n == 0 {
                                return Err("--max-tokens must be greater than 0".to_string());
                            }
                            opts.max_chars = Some(n.saturating_mul(4));
                        }
                        "-j" | "--jobs" | "--concurrency" => {
                            let n: usize = v
                                .parse()
                                .map_err(|_| format!("invalid -j/--jobs value '{}'", v))?;
                            if n == 0 || n > 64 {
                                return Err("-j/--jobs must be between 1 and 64".to_string());
                            }
                            opts.jobs = n;
                        }
                        _ => return Err(format!("unknown flag '{}'", k)),
                    }
                } else {
                    return Err(format!("unknown flag '{}'", s));
                }
            }
            s if s.starts_with('-') && s != "-" => {
                return Err(format!("unknown flag '{}'", s));
            }
            _ => positional.push(arg.clone()),
        }

        i += 1;
    }

    let subcmd = positional.first().map(|s| s.as_str());
    let allow_search_format = subcmd == Some("search")
        && screenshot_path.is_none()
        && !agent_mode
        && serve_addr.is_none();
    let has_explicit_mode = (!allow_search_format && dump_format.is_some())
        || screenshot_path.is_some()
        || agent_mode
        || serve_addr.is_some();

    let (mcp_mode, short_subcmd) = if !has_explicit_mode {
        match subcmd {
            Some("mcp") => {
                positional.remove(0);
                (true, None)
            }
            Some("get") => {
                positional.remove(0);
                (false, Some("get"))
            }
            Some("data") => {
                positional.remove(0);
                (false, Some("data"))
            }
            Some("crawl") => {
                positional.remove(0);
                (false, Some("crawl"))
            }
            Some("sitemap") => {
                positional.remove(0);
                (false, Some("sitemap"))
            }
            Some("search") => {
                positional.remove(0);
                (false, Some("search"))
            }
            Some("shot") => {
                positional.remove(0);
                (false, Some("shot"))
            }
            Some("doctor") => {
                positional.remove(0);
                (false, Some("doctor"))
            }
            Some("update") => {
                positional.remove(0);
                (false, Some("update"))
            }
            _ => (false, None),
        }
    } else if subcmd == Some("mcp") {
        positional.remove(0);
        (true, None)
    } else {
        (false, None)
    };

    if matches!(
        short_subcmd,
        Some("get") | Some("data") | Some("crawl") | Some("sitemap") | Some("search")
    ) && !profile_explicit
    {
        profile = RuntimeProfile::Ai;
    }

    opts.profile = profile;
    let profile_defaults = Options::for_profile(profile);
    opts.allow_http = allow_http_override.unwrap_or(profile_defaults.allow_http);
    opts.block_trackers = block_override.unwrap_or(profile_defaults.block_trackers);
    opts.enable_js = js_override.unwrap_or(profile_defaults.enable_js);
    opts.js_auto = js_auto;
    opts.fetch_css = css_override.unwrap_or(profile_defaults.fetch_css);
    opts.main_only = main_only_override.unwrap_or(profile_defaults.main_only);

    let is_update_mode =
        update_flag || update_check_flag || update_rollback_flag || short_subcmd == Some("update");
    if (update_check_flag || update_rollback_flag) && short_subcmd.is_some() && short_subcmd != Some("update") {
        return Err("--check/--rollback can only be used with `orvix update`".to_string());
    }

    let mode_count = usize::from(dump_format.is_some())
        + usize::from(screenshot_path.is_some())
        + usize::from(agent_mode)
        + usize::from(serve_addr.is_some())
        + usize::from(mcp_mode)
        + usize::from(update_flag || update_rollback_flag || update_check_flag);

    if mode_count > 1 {
        return Err(
            "conflicting modes: choose only one of --dump, --screenshot, --agent, --serve, or mcp"
                .to_string(),
        );
    }

    if serve_token.is_some() && serve_addr.is_none() {
        return Err("--token can only be used with --serve <addr>".to_string());
    }

    let mode = if mcp_mode {
        if !positional.is_empty() {
            return Err("mcp does not accept positional URL arguments".to_string());
        }
        opts.headless = true;
        Mode::Mcp
    } else if let Some(cmd) = short_subcmd {
        opts.headless = true;
        match cmd {
            "get" => {
                if positional.is_empty() && !opts.read_stdin {
                    return Err("get requires at least one <url> or --stdin".to_string());
                }
                Mode::Dump {
                    format: DumpFormat::Markdown,
                    urls: positional,
                }
            }
            "data" => {
                if positional.is_empty() && !opts.read_stdin {
                    return Err("data requires at least one <url> or --stdin".to_string());
                }
                Mode::Dump {
                    format: DumpFormat::Data,
                    urls: positional,
                }
            }
            "crawl" => {
                if positional.len() != 1 {
                    return Err("crawl requires exactly one seed <url>".to_string());
                }
                Mode::Crawl {
                    seed_url: positional.remove(0),
                    format: DumpFormat::Jsonl,
                }
            }
            "sitemap" => {
                if positional.len() != 1 {
                    return Err("sitemap requires exactly one sitemap XML <url>".to_string());
                }
                Mode::Sitemap {
                    sitemap_url: positional.remove(0),
                    format: DumpFormat::Jsonl,
                }
            }
            "search" => {
                if positional.is_empty() {
                    return Err("search requires a <query>".to_string());
                }
                Mode::Search {
                    query: positional.join(" "),
                    format: dump_format.unwrap_or(DumpFormat::Json),
                }
            }
            "shot" => {
                if positional.len() != 2 {
                    return Err("shot requires <url> <out.png|out.ppm>".to_string());
                }
                let url = positional.remove(0);
                let out_path = positional.remove(0);
                Mode::Screenshot { out_path, url }
            }
            "doctor" => {
                if !positional.is_empty() {
                    return Err("doctor does not accept positional arguments".to_string());
                }
                Mode::Doctor
            }
            "update" => {
                if !positional.is_empty() {
                    return Err("update does not accept positional arguments".to_string());
                }
                if update_check_flag && update_rollback_flag {
                    return Err("choose only one of --check or --rollback".to_string());
                }
                Mode::Update {
                    check_only: update_check_flag,
                    rollback: update_rollback_flag,
                }
            }
            _ => unreachable!(),
        }
    } else if is_update_mode {
        if !positional.is_empty() {
            return Err("update does not accept positional arguments".to_string());
        }
        if update_check_flag && update_rollback_flag {
            return Err("choose only one of --check-update or --rollback".to_string());
        }
        opts.headless = true;
        Mode::Update {
            check_only: update_check_flag && !update_flag,
            rollback: update_rollback_flag,
        }
    } else if let Some(format) = dump_format {
        if positional.is_empty() && !opts.read_stdin {
            return Err("--dump requires at least one <url> argument or --stdin".to_string());
        }
        opts.headless = true;
        Mode::Dump {
            format,
            urls: positional,
        }
    } else if let Some(out_path) = screenshot_path {
        if positional.len() != 1 {
            return Err("--screenshot requires exactly one <url> argument".to_string());
        }
        opts.headless = true;
        Mode::Screenshot {
            out_path,
            url: positional.remove(0),
        }
    } else if agent_mode {
        if !positional.is_empty() {
            return Err("--agent does not accept positional URL arguments".to_string());
        }
        opts.headless = true;
        Mode::Agent
    } else if let Some(addr) = serve_addr {
        if !positional.is_empty() {
            return Err("--serve does not accept positional URL arguments".to_string());
        }
        opts.headless = true;
        Mode::Serve {
            addr,
            token: serve_token,
        }
    } else {
        if opts.headless {
            return Err(
                "--headless requires one of: --dump [format] <url>, --screenshot <path> <url>, --agent, --serve <addr>, or mcp"
                    .to_string(),
            );
        }
        if positional.len() > 1 {
            return Err(format!(
                "expected at most one <url>, got {} positional arguments",
                positional.len()
            ));
        }
        Mode::Interactive {
            url: positional.into_iter().next(),
            gui: opts.gui,
        }
    };

    Ok(CliConfig {
        mode,
        options: opts,
    })
}

pub fn usage_text() -> &'static str {
    "\
orvix - minimal, zero-Google, privacy-first browser & AI-agent engine

USAGE:
  orvix [OPTIONS] [url]
  orvix get <url> [OPTIONS]
  orvix data <url> [OPTIONS]
  orvix crawl <url> [--depth N] [--max-pages N] [-j N] [OPTIONS]
  orvix sitemap <sitemap.xml-url> [--max-pages N] [-j N] [OPTIONS]
  orvix search <query> [--limit N] [--search-url <url>] [OPTIONS]
  orvix shot <url> <out.png|out.ppm> [OPTIONS]
  orvix doctor
  orvix update [--check|--rollback]
  orvix --headless --dump [text|markdown|json|agent|links|data|jsonl] <url> [url...] [OPTIONS]
  orvix --headless --dump markdown -j 4 <url> [url...] [OPTIONS]
  orvix --headless --screenshot <out.png|out.ppm> <url> [OPTIONS]
  orvix --headless --agent [OPTIONS]
  orvix --headless --serve <addr> [--token <tok>] [OPTIONS]
  orvix mcp [OPTIONS]

SHORT COMMANDS (AI-ready defaults):
  get <url>...             Clean main-content Markdown (--profile ai)
  data <url>...            Structured zero-JS JSON (meta, OG, JSON-LD, __NEXT_DATA__, md)
  crawl <url>              Same-domain parallel BFS crawler streaming JSONL
  sitemap <url>            Parse XML sitemap (+ index) and stream-scrape URLs as JSONL
  search <query>           Free zero-key web search (DuckDuckGo HTML / optional SearXNG)
  shot <url> <out.png>     Clean viewport screenshot
  doctor                   Run self-diagnostics (DOM, QuickJS-ng, RSS, TLS client)
  update [--check|--rollback] Self-update via HTTPS + SHA-256 (or roll back 1 version)

MODES:
  <url>                    Interactive terminal browser (single-key TTY or line prompt)
  --gui                    Open a graphical window with Back/Forward, URL bar, and scrolling
  --headless               Run without interactive UI (implied by headless modes below)
  --dump [FORMAT] <url>... Fetch one or more URLs and print
                           text|markdown|json|agent|links|data|jsonl
  --stdin                  Read additional URLs line-by-line from stdin (streaming crawl)
  --dedup                  Skip duplicate URLs during multi-URL / --stdin crawls
  --dedup-blocks           Strip repeated markdown blocks seen on 3+ crawled pages
  --keep-going             Continue crawling remaining URLs if one fails (default in jsonl)
  --only-main              Strip nav/footer/aside boilerplate; prefer <main>/<article>
  --full                   Disable boilerplate stripping (overrides --profile ai default)
  --max-chars <N>          Truncate extracted text/markdown to N characters
  --max-tokens <N>         Approximate token budget (~4 chars/token) for extracted output
  --selector <css>         Extract content exclusively from elements matching CSS selector
  --chunk <N>              Split markdown into RAG-ready chunks (~N chars each)
  --depth <N>              Max BFS link depth for `crawl` (0..=16, default: 1)
  --max-pages <N>          Max pages fetched by `crawl` (default: 50)
  --limit <N>              Max results returned by `search` (1..=50, default: 15)
  --search-url <url>       Custom SearXNG /search endpoint URL for `search` (JSON)
  --allow-subdomains       Allow `crawl` to follow subdomains of the seed host
  --include <substr>       Only crawl/sitemap URLs containing <substr> (repeatable)
  --exclude <substr>       Skip crawl/sitemap URLs containing <substr> (repeatable)
  --progress               Print live crawl progress (pages/s, ok/err, RSS) to stderr
  --retries <N>            Retry failed fetches with exponential backoff (0..=10, default 0)
  --delay-ms <ms>          Polite per-worker delay between page fetches (default: 0)
  --delay-jitter-ms <ms>   Add random 0..ms jitter on top of --delay-ms (default: 0)
  --cookie-jar <path>      Persist cookies between runs (Netscape cookies.txt format, chmod 0600)
  --proxy <url>            Route traffic through http:// (CONNECT) or socks5://[user:pass@]host:port
  --rate-limit-ms <ms>     Minimum delay per host; shared across workers (429/Retry-After adaptive)
  --auto-captcha           Automatically solve detected CAPTCHAs when a solver key is set
  --captcha-provider <p>   CAPTCHA provider: capsolver (default) or 2captcha
  --captcha-key <key>      Solver API key (or env CAPSOLVER_API_KEY / ORVIX_CAPTCHA_KEY)
  --out-dir <dir>          Save each scraped page as a clean .md file (+ index.jsonl)
  --cache-dir <dir>        Cache scraped outputs on disk (skip unchanged/recent URLs)
  --cache-ttl <secs>       Disk cache TTL in seconds (default: 3600)
  --min-words <N>          Skip thin pages containing fewer than N words
  -j, --jobs <N>           Parallel page workers for multi-URL --dump (1..=64, default 1)
  --screenshot <path> <url> Render the page viewport to .png or .ppm (no chrome bar)
                           Default build: 8x16 bitmap font and [img: alt] placeholders
                           --features visual build: system fonts + decoded PNG/JPEG images
  --chrome                 Include the top URL/TLS/blk chrome bar in --screenshot output
  --agent                  Run JSON-RPC AI-agent loop over stdin/stdout
  --serve <addr>           Run loopback-only HTTP JSON control server for AI agents
  --token <tok>            Require Authorization: Bearer <tok> for --serve
  mcp                      Run a stdio MCP (Model Context Protocol) server for Cursor/Claude Code/Codex
                           stdout is reserved for JSON-RPC; diagnostics go to stderr

PROFILE & PRIVACY OPTIONS:
  --profile privacy|compat|ai Runtime profile (default: compat)
                           compat: JS on, compatible UA/headers, relaxed privacy blocks
                           privacy: HTTPS-only, tracker blocking, DNT/GPC, JS off
                           ai (scrape): low-RAM fast scraper (no CSS, JS off, trackers blocked,
                                        main-content only)
  --allow-http             Allow plain HTTP for non-localhost hosts (compat/ai default: on)
  --https-only             Force HTTPS-only even in --profile compat
  --no-block               Disable built-in tracker/ad/telemetry blocking
  --block                  Enable tracker/ad/telemetry blocking (privacy/ai default: ON)
  --blocklist <file>       Load additional hosts/domains to block
  --no-css                 Skip fetching external <link rel=\"stylesheet\"> files
  --css                    Re-enable fetching external stylesheets (overrides --profile ai)
  --js                     Enable sandboxed QuickJS-ng engine (compat default: ON)
  --js-auto                Zero-JS first; retry with QuickJS only on detected SPA shells
  --no-js                  Disable JavaScript even in --profile compat
  --js-mem <mb>            QuickJS-ng soft memory limit in MB (default: 64)
  --js-mem-max <mb>        Auto-escalate ceiling on JS OOM in MB (default: 256, Android: 128)
  --js-timeout <ms>        QuickJS-ng per-turn timeout in ms (default: 8000)
  --viewport <WxH>         Layout viewport dimensions (default: 1024x768)
  --timeout <secs>         Network timeout in seconds (default: 15)
  --max-bytes <n>          Max response body size in bytes (default: 8388608)
  --stats                  Print security/privacy & RSS memory stats to stderr

OTHER:
  --no-update              Disable automatic startup update check (or ORVIX_DISABLE_AUTO_UPDATE=1)
  --update                 Force download & install latest release
  --check-update           Check local vs remote SHA-256 without installing
  --rollback               Restore previous backup and block the broken hash
  -h, --help               Show this help message
  -V, --version            Show version information

BUILD FEATURES:
  (default)                Zero crates.io deps, ~2 MB binary, bitmap font, image placeholders
  --features visual        Real TrueType/OpenType fonts (FreeType+Fontconfig) and PNG/JPEG
                           image decoding via system libraries. Flexbox layout is always on.
"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_dump_with_format_and_flags() {
        let cfg = parse_args([
            "--headless",
            "--dump",
            "markdown",
            "https://example.com",
            "--stats",
            "--no-css",
            "--viewport",
            "800x600",
        ])
        .unwrap();
        assert_eq!(
            cfg.mode,
            Mode::Dump {
                format: DumpFormat::Markdown,
                urls: vec!["https://example.com".to_string()]
            }
        );
        assert!(cfg.options.headless);
        assert!(cfg.options.show_stats);
        assert!(!cfg.options.fetch_css);
        assert_eq!((cfg.options.viewport_w, cfg.options.viewport_h), (800, 600));
    }

    #[test]
    fn parse_dump_defaults_to_text() {
        let cfg = parse_args(["--headless", "--dump", "https://example.com"]).unwrap();
        assert_eq!(
            cfg.mode,
            Mode::Dump {
                format: DumpFormat::Text,
                urls: vec!["https://example.com".to_string()]
            }
        );
    }

    #[test]
    fn parse_screenshot_and_equals_syntax() {
        let cfg = parse_args([
            "--screenshot=/tmp/out.png",
            "--allow-http",
            "--no-block",
            "--timeout=5",
            "--max-bytes=1024",
            "http://example.com",
        ])
        .unwrap();
        assert_eq!(
            cfg.mode,
            Mode::Screenshot {
                out_path: "/tmp/out.png".to_string(),
                url: "http://example.com".to_string()
            }
        );
        assert!(cfg.options.allow_http);
        assert!(!cfg.options.block_trackers);
        assert_eq!(cfg.options.profile, RuntimeProfile::Compat);
        assert!(!cfg.options.screenshot_chrome);
        assert_eq!(cfg.options.timeout_secs, 5);
        assert_eq!(cfg.options.max_bytes, 1024);
    }

    #[test]
    fn parse_agent_and_serve() {
        let agent = parse_args(["--headless", "--agent"]).unwrap();
        assert_eq!(agent.mode, Mode::Agent);

        let serve = parse_args([
            "--headless",
            "--serve",
            "127.0.0.1:9000",
            "--token",
            "secret",
        ])
        .unwrap();
        assert_eq!(
            serve.mode,
            Mode::Serve {
                addr: "127.0.0.1:9000".to_string(),
                token: Some("secret".to_string())
            }
        );
    }

    #[test]
    fn reject_invalid_combinations() {
        assert!(parse_args(["--agent", "--dump", "text", "https://x"]).is_err());
        assert!(parse_args(["--token", "abc"]).is_err());
        assert!(parse_args(["--headless"]).is_err());
        assert!(parse_args(["--viewport", "0x100"]).is_err());
        assert!(parse_args(["--viewport", "bad"]).is_err());
        assert!(parse_args(["--timeout", "0"]).is_err());
        assert!(parse_args(["--unknown-flag"]).is_err());
        assert!(parse_args(["--dump", "bogus", "https://x"]).is_err());
    }

    #[test]
    fn parse_interactive_and_gui() {
        let cfg = parse_args(["file:///tmp/test.html"]).unwrap();
        assert_eq!(
            cfg.mode,
            Mode::Interactive {
                url: Some("file:///tmp/test.html".to_string()),
                gui: false
            }
        );
        let cfg2 = parse_args(["--gui"]).unwrap();
        assert_eq!(
            cfg2.mode,
            Mode::Interactive {
                url: None,
                gui: true
            }
        );
    }

    #[test]
    fn parse_help_and_version() {
        assert_eq!(parse_args(["--help"]).unwrap().mode, Mode::Help);
        assert_eq!(parse_args(["-V"]).unwrap().mode, Mode::Version);
    }

    #[test]
    fn parse_js_flags_and_defaults() {
        let default_cfg =
            parse_args(["--headless", "--dump", "text", "https://example.com"]).unwrap();
        assert!(default_cfg.options.enable_js);
        assert_eq!(default_cfg.options.js_mem_mb, DEFAULT_JS_MEM_MB);
        assert_eq!(default_cfg.options.js_mem_max_mb, DEFAULT_JS_MEM_MAX_MB);
        assert_eq!(default_cfg.options.js_timeout_ms, DEFAULT_JS_TIMEOUT_MS);

        let cfg = parse_args([
            "--js",
            "--js-mem",
            "32",
            "--js-mem-max",
            "128",
            "--js-timeout",
            "500",
            "--headless",
            "--agent",
        ])
        .unwrap();
        assert!(cfg.options.enable_js);
        assert_eq!(cfg.options.js_mem_mb, 32);
        assert_eq!(cfg.options.js_mem_max_mb, 128);
        assert_eq!(cfg.options.js_timeout_ms, 500);

        let eq_cfg = parse_args([
            "--js",
            "--js-mem=8",
            "--js-mem-max=64",
            "--js-timeout=150",
            "file:///tmp/x.html",
        ])
        .unwrap();
        assert!(eq_cfg.options.enable_js);
        assert_eq!(eq_cfg.options.js_mem_mb, 8);
        assert_eq!(eq_cfg.options.js_mem_max_mb, 64);
        assert_eq!(eq_cfg.options.js_timeout_ms, 150);
    }

    #[test]
    fn reject_invalid_js_flags() {
        assert!(parse_args(["--js-mem", "0"]).is_err());
        assert!(parse_args(["--js-mem", "abc"]).is_err());
        assert!(parse_args(["--js-mem"]).is_err());
        assert!(parse_args(["--js-mem=0"]).is_err());
        assert!(parse_args(["--js-mem-max", "0"]).is_err());
        assert!(parse_args(["--js-mem-max", "abc"]).is_err());
        assert!(parse_args(["--js-mem-max"]).is_err());
        assert!(parse_args(["--js-mem-max=0"]).is_err());
        assert!(parse_args(["--js-timeout", "0"]).is_err());
        assert!(parse_args(["--js-timeout", "nope"]).is_err());
        assert!(parse_args(["--js-timeout"]).is_err());
        assert!(parse_args(["--js-timeout=0"]).is_err());
    }

    #[test]
    fn parse_profile_privacy_and_compat_with_overrides() {
        let default_cfg =
            parse_args(["--headless", "--dump", "text", "https://example.com"]).unwrap();
        assert_eq!(default_cfg.options.profile, RuntimeProfile::Compat);
        assert!(default_cfg.options.enable_js);
        assert!(default_cfg.options.allow_http);
        assert!(!default_cfg.options.block_trackers);

        let privacy = parse_args(["--profile", "privacy", "--headless", "--agent"]).unwrap();
        assert_eq!(privacy.options.profile, RuntimeProfile::Privacy);
        assert!(!privacy.options.enable_js);
        assert!(!privacy.options.allow_http);
        assert!(privacy.options.block_trackers);

        let compat = parse_args(["--profile", "compat", "--headless", "--agent"]).unwrap();
        assert_eq!(compat.options.profile, RuntimeProfile::Compat);
        assert!(compat.options.enable_js);
        assert!(compat.options.allow_http);
        assert!(!compat.options.block_trackers);

        let compat_eq = parse_args([
            "--profile=compat",
            "--no-js",
            "--block",
            "--https-only",
            "--headless",
            "--serve",
            "127.0.0.1:9",
        ])
        .unwrap();
        assert_eq!(compat_eq.options.profile, RuntimeProfile::Compat);
        assert!(!compat_eq.options.enable_js);
        assert!(compat_eq.options.block_trackers);
        assert!(!compat_eq.options.allow_http);

        let privacy_js =
            parse_args(["--profile", "privacy", "--js", "file:///tmp/x.html"]).unwrap();
        assert_eq!(privacy_js.options.profile, RuntimeProfile::Privacy);
        assert!(privacy_js.options.enable_js);
        assert!(!privacy_js.options.allow_http);

        assert!(parse_args(["--profile", "stealth"]).is_err());
        assert!(parse_args(["--profile"]).is_err());
        assert!(usage_text().contains("--profile privacy|compat"));
        assert!(usage_text().contains("--no-js"));
        assert!(usage_text().contains("orvix mcp"));
        assert!(usage_text().contains("--features visual"));
    }

    #[test]
    fn parse_mcp_subcommand_with_profile_and_js_overrides() {
        let cfg = parse_args(["mcp"]).unwrap();
        assert_eq!(cfg.mode, Mode::Mcp);
        assert!(cfg.options.headless);
        assert_eq!(cfg.options.profile, RuntimeProfile::Compat);
        assert!(cfg.options.enable_js);

        let privacy = parse_args(["mcp", "--profile", "privacy"]).unwrap();
        assert_eq!(privacy.mode, Mode::Mcp);
        assert_eq!(privacy.options.profile, RuntimeProfile::Privacy);
        assert!(!privacy.options.enable_js);

        let compat = parse_args(["mcp", "--profile", "compat"]).unwrap();
        assert_eq!(compat.mode, Mode::Mcp);
        assert_eq!(compat.options.profile, RuntimeProfile::Compat);
        assert!(compat.options.enable_js);

        let flags_first = parse_args(["--profile=compat", "--no-js", "mcp"]).unwrap();
        assert_eq!(flags_first.mode, Mode::Mcp);
        assert_eq!(flags_first.options.profile, RuntimeProfile::Compat);
        assert!(!flags_first.options.enable_js);

        let privacy_js = parse_args([
            "mcp",
            "--profile",
            "privacy",
            "--js",
            "--viewport",
            "800x600",
        ])
        .unwrap();
        assert_eq!(privacy_js.mode, Mode::Mcp);
        assert_eq!(privacy_js.options.profile, RuntimeProfile::Privacy);
        assert!(privacy_js.options.enable_js);
        assert_eq!(
            (privacy_js.options.viewport_w, privacy_js.options.viewport_h),
            (800, 600)
        );

        assert!(parse_args(["mcp", "https://example.com"]).is_err());
        assert!(parse_args(["mcp", "--agent"]).is_err());
        assert!(parse_args(["--headless", "mcp", "--dump", "text", "https://x"]).is_err());
    }

    #[test]
    fn parse_batch_dump_jobs_and_multiple_urls() {
        let cfg = parse_args([
            "--headless",
            "--dump",
            "markdown",
            "-j",
            "4",
            "http://127.0.0.1/a",
            "http://127.0.0.1/b",
        ])
        .unwrap();
        assert_eq!(
            cfg.mode,
            Mode::Dump {
                format: DumpFormat::Markdown,
                urls: vec![
                    "http://127.0.0.1/a".to_string(),
                    "http://127.0.0.1/b".to_string()
                ]
            }
        );
        assert_eq!(cfg.options.jobs, 4);
        assert!(parse_args(["--dump", "text", "-j", "0", "https://x"]).is_err());
        assert!(parse_args(["--dump", "markdown"]).is_err());
        assert!(usage_text().contains("-j, --jobs"));
    }

    #[test]
    fn default_cli_args_use_compat_and_privacy_profile_disables_js() {
        let default_cfg = parse_args(["https://example.com"]).unwrap();
        assert_eq!(default_cfg.options.profile, RuntimeProfile::Compat);
        assert!(default_cfg.options.enable_js);
        assert!(default_cfg.options.allow_http);
        assert!(!default_cfg.options.block_trackers);

        let screenshot = parse_args(["--screenshot", "out.png", "https://example.com"]).unwrap();
        assert_eq!(screenshot.options.profile, RuntimeProfile::Compat);
        assert!(screenshot.options.enable_js);
        assert!(!screenshot.options.screenshot_chrome);

        let privacy = parse_args(["--profile", "privacy", "https://example.com"]).unwrap();
        assert_eq!(privacy.options.profile, RuntimeProfile::Privacy);
        assert!(!privacy.options.enable_js);
        assert!(privacy.options.block_trackers);
        assert!(!privacy.options.allow_http);

        let privacy_overrides = parse_args([
            "--profile",
            "privacy",
            "--js",
            "--no-block",
            "--allow-http",
            "http://example.com",
        ])
        .unwrap();
        assert_eq!(privacy_overrides.options.profile, RuntimeProfile::Privacy);
        assert!(privacy_overrides.options.enable_js);
        assert!(!privacy_overrides.options.block_trackers);
        assert!(privacy_overrides.options.allow_http);

        let compat_overrides =
            parse_args(["--no-js", "--block", "--https-only", "https://example.com"]).unwrap();
        assert_eq!(compat_overrides.options.profile, RuntimeProfile::Compat);
        assert!(!compat_overrides.options.enable_js);
        assert!(compat_overrides.options.block_trackers);
        assert!(!compat_overrides.options.allow_http);

        assert!(usage_text().contains("default: compat"));
        assert!(usage_text().contains("--chrome"));
        assert!(usage_text().contains("--no-js"));
        assert!(usage_text().contains("--block"));
    }

    #[test]
    fn parse_screenshot_chrome_flag() {
        let clean = parse_args(["--screenshot", "out.png", "https://example.com"]).unwrap();
        assert!(!clean.options.screenshot_chrome);

        let with_chrome =
            parse_args(["--chrome", "--screenshot", "out.png", "https://example.com"]).unwrap();
        assert!(with_chrome.options.screenshot_chrome);
        assert_eq!(
            with_chrome.mode,
            Mode::Screenshot {
                out_path: "out.png".to_string(),
                url: "https://example.com".to_string()
            }
        );
    }

    #[test]
    fn parse_ai_profile_and_streaming_flags() {
        let cfg = parse_args([
            "--profile",
            "ai",
            "--dump",
            "jsonl",
            "--stdin",
            "--dedup",
            "--max-tokens",
            "500",
        ])
        .unwrap();
        assert_eq!(cfg.options.profile, RuntimeProfile::Ai);
        assert!(!cfg.options.fetch_css);
        assert!(!cfg.options.enable_js);
        assert!(cfg.options.block_trackers);
        assert!(cfg.options.allow_http);
        assert!(cfg.options.main_only);
        assert!(cfg.options.read_stdin);
        assert!(cfg.options.dedup);
        assert_eq!(cfg.options.max_chars, Some(2000));
        assert_eq!(
            cfg.mode,
            Mode::Dump {
                format: DumpFormat::Jsonl,
                urls: Vec::new()
            }
        );

        let override_cfg = parse_args([
            "--profile=scrape",
            "--css",
            "--full",
            "--max-chars=1200",
            "--keep-going",
            "--dump=data",
            "https://example.org",
        ])
        .unwrap();
        assert_eq!(override_cfg.options.profile, RuntimeProfile::Ai);
        assert!(override_cfg.options.fetch_css);
        assert!(!override_cfg.options.main_only);
        assert!(override_cfg.options.keep_going);
        assert_eq!(override_cfg.options.max_chars, Some(1200));
        assert_eq!(
            override_cfg.mode,
            Mode::Dump {
                format: DumpFormat::Data,
                urls: vec!["https://example.org".to_string()]
            }
        );

        assert!(parse_args(["--max-chars", "0", "--dump", "text", "https://x"]).is_err());
        assert!(parse_args(["--max-tokens", "0", "--dump", "text", "https://x"]).is_err());
    }

    #[test]
    fn parse_short_subcommands_selector_chunk_and_js_auto() {
        let g = parse_args(["get", "https://example.org", "--selector", "main p", "--chunk", "500", "--js-auto"]).unwrap();
        assert_eq!(g.options.profile, RuntimeProfile::Ai);
        assert_eq!(g.options.selector.as_deref(), Some("main p"));
        assert_eq!(g.options.chunk_size, Some(500));
        assert!(g.options.js_auto);
        assert!(!g.options.enable_js);
        assert_eq!(
            g.mode,
            Mode::Dump {
                format: DumpFormat::Markdown,
                urls: vec!["https://example.org".to_string()]
            }
        );

        let d = parse_args(["data", "https://example.org"]).unwrap();
        assert_eq!(d.options.profile, RuntimeProfile::Ai);
        assert_eq!(
            d.mode,
            Mode::Dump {
                format: DumpFormat::Data,
                urls: vec!["https://example.org".to_string()]
            }
        );

        let c = parse_args(["crawl", "https://docs.example.org", "--depth", "2", "--max-pages", "25", "--allow-subdomains"]).unwrap();
        assert_eq!(c.options.profile, RuntimeProfile::Ai);
        assert_eq!(c.options.crawl_depth, 2);
        assert_eq!(c.options.max_pages, 25);
        assert!(c.options.allow_subdomains);
        assert_eq!(
            c.mode,
            Mode::Crawl {
                seed_url: "https://docs.example.org".to_string(),
                format: DumpFormat::Jsonl
            }
        );

        let s = parse_args(["shot", "https://example.org", "out.png"]).unwrap();
        assert_eq!(
            s.mode,
            Mode::Screenshot {
                out_path: "out.png".to_string(),
                url: "https://example.org".to_string()
            }
        );
    }

    #[test]
    fn parse_new_ai_edge_cases_and_validation() {
        let eq = parse_args([
            "get",
            "--profile",
            "compat",
            "--js=auto",
            "--selector=article h1",
            "--chunk=240",
            "--depth=0",
            "--max-pages=10",
            "https://example.org",
        ])
        .unwrap();
        assert_eq!(eq.options.profile, RuntimeProfile::Compat);
        assert!(eq.options.js_auto);
        assert!(!eq.options.enable_js);
        assert_eq!(eq.options.selector.as_deref(), Some("article h1"));
        assert_eq!(eq.options.chunk_size, Some(240));
        assert_eq!(eq.options.crawl_depth, 0);
        assert_eq!(eq.options.max_pages, 10);

        assert!(parse_args(["get", "https://x", "--chunk", "0"]).is_err());
        assert!(parse_args(["crawl", "https://x", "--depth", "17"]).is_err());
        assert!(parse_args(["crawl", "https://x", "--max-pages", "0"]).is_err());
        assert!(parse_args(["crawl"]).is_err());
        assert!(parse_args(["crawl", "https://a", "https://b"]).is_err());
        assert!(parse_args(["shot", "https://x"]).is_err());
        assert!(parse_args(["get"]).is_err());
    }

    #[test]
    fn parse_sitemap_filters_and_progress_flags() {
        let cfg = parse_args([
            "sitemap",
            "https://example.org/sitemap.xml",
            "--include",
            "/docs/",
            "--exclude=/login",
            "--progress",
            "-j",
            "4",
            "--max-pages",
            "20",
        ])
        .unwrap();
        assert_eq!(cfg.options.profile, RuntimeProfile::Ai);
        assert_eq!(cfg.options.include_patterns, vec!["/docs/"]);
        assert_eq!(cfg.options.exclude_patterns, vec!["/login"]);
        assert!(cfg.options.show_progress);
        assert_eq!(cfg.options.jobs, 4);
        assert_eq!(cfg.options.max_pages, 20);
        assert_eq!(
            cfg.mode,
            Mode::Sitemap {
                sitemap_url: "https://example.org/sitemap.xml".to_string(),
                format: DumpFormat::Jsonl
            }
        );

        assert!(parse_args(["sitemap"]).is_err());
        assert!(parse_args(["sitemap", "https://a", "https://b"]).is_err());
        assert!(parse_args(["crawl", "https://a", "--include", ""]).is_err());
        assert!(parse_args(["crawl", "https://a", "--exclude="]).is_err());
    }

    #[test]
    fn parse_retries_delay_and_out_dir_flags() {
        let cfg = parse_args([
            "crawl",
            "https://example.org",
            "--retries",
            "3",
            "--delay-ms",
            "50",
            "--out-dir",
            "./scraped",
        ])
        .unwrap();
        assert_eq!(cfg.options.retries, 3);
        assert_eq!(cfg.options.delay_ms, 50);
        assert_eq!(cfg.options.out_dir.as_deref(), Some("./scraped"));

        let eq = parse_args([
            "get",
            "https://example.org",
            "--retries=2",
            "--delay-ms=25",
            "--out-dir=/tmp/out",
        ])
        .unwrap();
        assert_eq!(eq.options.retries, 2);
        assert_eq!(eq.options.delay_ms, 25);
        assert_eq!(eq.options.out_dir.as_deref(), Some("/tmp/out"));

        assert!(parse_args(["get", "https://x", "--retries", "11"]).is_err());
        assert!(parse_args(["get", "https://x", "--delay-ms", "bad"]).is_err());
        assert!(parse_args(["get", "https://x", "--out-dir", ""]).is_err());
    }

    #[test]
    fn parse_cache_dir_min_words_and_doctor() {
        let cfg = parse_args([
            "crawl",
            "https://example.org",
            "--cache-dir",
            "/tmp/orvix-cache",
            "--cache-ttl",
            "120",
            "--min-words",
            "25",
        ])
        .unwrap();
        assert_eq!(cfg.options.cache_dir.as_deref(), Some("/tmp/orvix-cache"));
        assert_eq!(cfg.options.cache_ttl_secs, 120);
        assert_eq!(cfg.options.min_words, 25);

        let eq = parse_args([
            "get",
            "https://example.org",
            "--cache-dir=/tmp/c2",
            "--cache-ttl=0",
            "--min-words=10",
        ])
        .unwrap();
        assert_eq!(eq.options.cache_dir.as_deref(), Some("/tmp/c2"));
        assert_eq!(eq.options.cache_ttl_secs, 0);
        assert_eq!(eq.options.min_words, 10);

        let doc = parse_args(["doctor"]).unwrap();
        assert_eq!(doc.mode, Mode::Doctor);
        assert!(parse_args(["doctor", "extra"]).is_err());
        assert!(parse_args(["get", "https://x", "--cache-dir", ""]).is_err());
        assert!(parse_args(["get", "https://x", "--min-words", "abc"]).is_err());
    }

    #[test]
    fn parse_dedup_blocks_flag() {
        let cfg = parse_args(["crawl", "https://example.org", "--dedup-blocks"]).unwrap();
        assert!(cfg.options.dedup_blocks);
    }

    #[test]
    fn parse_update_subcommands_and_flags() {
        assert_eq!(
            parse_args(["update"]).unwrap().mode,
            Mode::Update {
                check_only: false,
                rollback: false,
            }
        );
        assert_eq!(
            parse_args(["update", "--check"]).unwrap().mode,
            Mode::Update {
                check_only: true,
                rollback: false,
            }
        );
        assert_eq!(
            parse_args(["update", "--rollback"]).unwrap().mode,
            Mode::Update {
                check_only: false,
                rollback: true,
            }
        );
        assert_eq!(
            parse_args(["--update"]).unwrap().mode,
            Mode::Update {
                check_only: false,
                rollback: false,
            }
        );
        assert_eq!(
            parse_args(["--check-update"]).unwrap().mode,
            Mode::Update {
                check_only: true,
                rollback: false,
            }
        );
        assert_eq!(
            parse_args(["--rollback"]).unwrap().mode,
            Mode::Update {
                check_only: false,
                rollback: true,
            }
        );
        assert!(parse_args(["get", "https://example.org", "--no-update"])
            .unwrap()
            .options
            .no_update);
        assert!(parse_args(["update", "--check", "--rollback"]).is_err());
        assert!(parse_args(["update", "extra"]).is_err());
    }

    #[test]
    fn parses_search_subcommand_and_flags() {
        let s = parse_args(["search", "rust", "web", "engine"]).unwrap();
        assert_eq!(s.options.profile, RuntimeProfile::Ai);
        assert_eq!(s.options.search_limit, 15);
        assert_eq!(
            s.mode,
            Mode::Search {
                query: "rust web engine".to_string(),
                format: DumpFormat::Json,
            }
        );

        let s2 = parse_args([
            "search",
            "rust",
            "--limit",
            "25",
            "--search-url",
            "https://searx.example/search",
            "--dump",
            "markdown",
        ])
        .unwrap();
        assert_eq!(s2.options.search_limit, 25);
        assert_eq!(
            s2.options.search_url.as_deref(),
            Some("https://searx.example/search")
        );
        assert_eq!(
            s2.mode,
            Mode::Search {
                query: "rust".to_string(),
                format: DumpFormat::Markdown,
            }
        );

        assert!(parse_args(["search"]).is_err());
        assert!(parse_args(["search", "rust", "--limit", "0"]).is_err());
        assert!(parse_args(["search", "rust", "--limit", "51"]).is_err());
    }

    #[test]
    fn parse_captcha_cookie_jar_and_jitter_flags() {
        let cfg = parse_args([
            "get",
            "--cookie-jar",
            "/tmp/cookies.txt",
            "--auto-captcha",
            "--captcha-provider",
            "2captcha",
            "--captcha-key",
            "secret",
            "--delay-ms",
            "100",
            "--delay-jitter-ms",
            "50",
            "https://example.org",
        ])
        .unwrap();
        assert_eq!(cfg.options.cookie_jar.as_deref(), Some("/tmp/cookies.txt"));
        assert!(cfg.options.auto_captcha);
        assert_eq!(cfg.options.captcha_provider.as_deref(), Some("2captcha"));
        assert_eq!(cfg.options.captcha_key.as_deref(), Some("secret"));
        assert_eq!(cfg.options.delay_ms, 100);
        assert_eq!(cfg.options.delay_jitter_ms, 50);

        let eq = parse_args([
            "get",
            "https://example.org",
            "--cookie-jar=/tmp/c2.txt",
            "--auto-captcha=true",
            "--captcha-provider=capsolver",
            "--captcha-key=k",
            "--delay-jitter-ms=25",
        ])
        .unwrap();
        assert_eq!(eq.options.cookie_jar.as_deref(), Some("/tmp/c2.txt"));
        assert!(eq.options.auto_captcha);
        assert_eq!(eq.options.captcha_provider.as_deref(), Some("capsolver"));
        assert_eq!(eq.options.captcha_key.as_deref(), Some("k"));
        assert_eq!(eq.options.delay_jitter_ms, 25);

        assert!(parse_args(["get", "https://x", "--captcha-provider", "bogus"]).is_err());
        assert!(parse_args(["get", "https://x", "--captcha-provider=bogus"]).is_err());
        assert!(parse_args(["get", "https://x", "--cookie-jar"]).is_err());
        assert!(parse_args(["get", "https://x", "--captcha-key"]).is_err());
        assert!(parse_args(["get", "https://x", "--delay-jitter-ms", "bad"]).is_err());
    }

    #[test]
    fn parse_proxy_and_rate_limit_flags() {
        let cfg = parse_args([
            "get",
            "--proxy",
            "http://user:pass@proxy.example:8080",
            "--rate-limit-ms",
            "250",
            "https://example.org",
        ])
        .unwrap();
        assert_eq!(
            cfg.options.proxy.as_deref(),
            Some("http://user:pass@proxy.example:8080")
        );
        assert_eq!(cfg.options.rate_limit_ms, 250);

        let eq = parse_args([
            "crawl",
            "https://example.org",
            "--proxy=socks5://proxy.example:1080",
            "--rate-limit-ms=1000",
        ])
        .unwrap();
        assert_eq!(
            eq.options.proxy.as_deref(),
            Some("socks5://proxy.example:1080")
        );
        assert_eq!(eq.options.rate_limit_ms, 1000);

        assert!(parse_args(["get", "https://x", "--proxy", "https://proxy.example:443"]).is_err());
        assert!(parse_args(["get", "https://x", "--proxy=https://proxy.example:443"]).is_err());
        assert!(parse_args(["get", "https://x", "--proxy", "ftp://proxy.example:21"]).is_err());
        assert!(parse_args(["get", "https://x", "--proxy"]).is_err());
        assert!(parse_args(["get", "https://x", "--rate-limit-ms", "bad"]).is_err());
        assert!(parse_args(["get", "https://x", "--rate-limit-ms=-5"]).is_err());
        assert!(parse_args(["get", "https://x", "--rate-limit-ms"]).is_err());
    }
}
