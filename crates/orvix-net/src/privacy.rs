use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use crate::error::{NetError, Result};
use crate::profile::{RuntimeProfile, COMPAT_USER_AGENT, PRIVACY_USER_AGENT};
use crate::proxy::ProxyConfig;
use crate::url::Url;

fn builtin_tracker_set() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| BUILTIN_TRACKER_DOMAINS.iter().copied().collect())
}

/// Built-in tracker, telemetry, analytics, ad-network, and fingerprinting domains.
/// Matched by exact hostname or subdomain suffix (e.g. `foo.doubleclick.net`).
pub const BUILTIN_TRACKER_DOMAINS: &[&str] = &[
    // Google tracking, ads, telemetry
    "google-analytics.com",
    "googletagmanager.com",
    "googletagservices.com",
    "analytics.google.com",
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "pagead2.googlesyndication.com",
    "adservice.google.com",
    "stats.g.doubleclick.net",
    "fundingchoicesmessages.google.com",
    "firebase.googleapis.com",
    "firebaselogging.googleapis.com",
    "firebaselogging-pa.googleapis.com",
    "crashlytics.com",
    "app-measurement.com",
    "optimizationguide-pa.googleapis.com",
    "safebrowsing.googleapis.com",
    "telemetry.google.com",
    // Meta / Facebook
    "connect.facebook.net",
    "pixel.facebook.com",
    "graph.facebook.com",
    "an.facebook.com",
    "tr.facebook.com",
    // Social trackers
    "ads.twitter.com",
    "analytics.twitter.com",
    "t.co",
    "analytics.tiktok.com",
    "ads.tiktok.com",
    "ads.linkedin.com",
    "px.ads.linkedin.com",
    "snap.licdn.com",
    "sc-static.net",
    "tr.snapchat.com",
    "ct.pinterest.com",
    "ads.pinterest.com",
    "alb.reddit.com",
    "events.redditmedia.com",
    // Microsoft / Bing
    "bat.bing.com",
    "clarity.ms",
    "vortex.data.microsoft.com",
    "telemetry.microsoft.com",
    "browser.events.data.msn.com",
    // Analytics / session replay / telemetry
    "scorecardresearch.com",
    "hotjar.com",
    "mixpanel.com",
    "segment.io",
    "segment.com",
    "amplitude.com",
    "sentry.io",
    "bugsnag.com",
    "fullstory.com",
    "newrelic.com",
    "nr-data.net",
    "datadoghq.com",
    "browser-intake-datadoghq.com",
    "logrocket.com",
    "mouseflow.com",
    "crazyegg.com",
    "inspectlet.com",
    "smartlook.com",
    "luckyorange.com",
    "chartbeat.com",
    "chartbeat.net",
    "optimizely.com",
    "heapanalytics.com",
    "heap.io",
    "posthog.com",
    "quantserve.com",
    "quantcount.com",
    "omtrdc.net",
    "demdex.net",
    "everesttech.net",
    "2o7.net",
    "kissmetrics.com",
    "woopra.com",
    "pendo.io",
    "intercom.io",
    "intercomcdn.com",
    // Attribution / mobile trackers
    "branch.io",
    "app.link",
    "appsflyer.com",
    "adjust.com",
    "kochava.com",
    "singular.net",
    "onesignal.com",
    // Ad networks & exchanges
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "pubmatic.com",
    "rubiconproject.com",
    "adnxs.com",
    "advertising.com",
    "moatads.com",
    "doubleverify.com",
    "adsafeprotected.com",
    "openx.net",
    "casalemedia.com",
    "indexexchange.com",
    "media.net",
    "amazon-adsystem.com",
    "aaxads.com",
    "adroll.com",
    "bidswitch.net",
    "sharethrough.com",
    "smartadserver.com",
    "triplelift.com",
    "teads.tv",
    "yieldmo.com",
    "mgid.com",
    "revcontent.com",
    "zemanta.com",
    "adsrvr.org",
    "bluekai.com",
    "krxd.net",
    "lotame.com",
    "tapad.com",
    "exelator.com",
    "rlcdn.com",
    "mathtag.com",
    "turn.com",
    "serving-sys.com",
    "flashtalking.com",
    "innovid.com",
    "eyeota.net",
    "liadm.com",
    "id5-sync.com",
    "permutive.com",
    // Fingerprinting / consent popups / beacons
    "fpjs.io",
    "fingerprintjs.com",
    "onetrust.com",
    "cookielaw.org",
    "consensu.org",
];

/// Exact query parameter names known to be tracking identifiers.
pub const TRACKING_QUERY_PARAMS: &[&str] = &[
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "gbraid",
    "wbraid",
    "yclid",
    "ysclid",
    "mc_cid",
    "mc_eid",
    "msclkid",
    "twclid",
    "ttclid",
    "li_fat_id",
    "igshid",
    "igsh",
    "si",
    "s_kwcid",
    "_hsenc",
    "_hsmi",
    "hsa_acc",
    "hsa_cam",
    "hsa_grp",
    "hsa_ad",
    "hsa_src",
    "hsa_tgt",
    "hsa_kw",
    "hsa_mt",
    "hsa_net",
    "hsa_ver",
    "mkt_tok",
    "ref_src",
    "ref_url",
    "spm",
    "oly_anon_id",
    "oly_enc_id",
    "_openstat",
    "vero_id",
    "vero_conv",
    "wickedid",
    "rb_clickid",
    "srsltid",
];

/// Privacy configuration for `HttpClient`.
#[derive(Debug, Clone)]
pub struct PrivacyPolicy {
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
    /// Optional forward proxy (`http://` CONNECT or `socks5://`).
    pub proxy: Option<ProxyConfig>,
    /// Minimum delay between requests to the same host (0 disables fixed pacing;
    /// Retry-After / 429 adaptive penalties still apply).
    pub rate_limit_ms: u64,
}

impl Default for PrivacyPolicy {
    fn default() -> Self {
        Self::for_profile(RuntimeProfile::Privacy)
    }
}

impl PrivacyPolicy {
    /// Build a policy for the given runtime profile.
    pub fn for_profile(profile: RuntimeProfile) -> Self {
        match profile {
            RuntimeProfile::Privacy => Self {
                profile,
                block_trackers: true,
                strip_tracking_params: true,
                https_only: true,
                allow_local_http: true,
                allow_http: false,
                block_third_party_cookies: true,
                send_dnt_gpc: true,
                max_redirects: 10,
                max_response_bytes: 8 * 1024 * 1024,
                timeout_secs: 15,
                user_agent: PRIVACY_USER_AGENT.to_string(),
                custom_blocked_domains: Vec::new(),
                proxy: None,
                rate_limit_ms: 0,
            },
            RuntimeProfile::Compat => Self {
                profile,
                block_trackers: false,
                strip_tracking_params: false,
                https_only: false,
                allow_local_http: true,
                allow_http: true,
                block_third_party_cookies: false,
                send_dnt_gpc: false,
                max_redirects: 10,
                max_response_bytes: 8 * 1024 * 1024,
                timeout_secs: 15,
                user_agent: COMPAT_USER_AGENT.to_string(),
                custom_blocked_domains: Vec::new(),
                proxy: None,
                rate_limit_ms: 0,
            },
            RuntimeProfile::Ai => Self {
                profile,
                block_trackers: true,
                strip_tracking_params: true,
                https_only: false,
                allow_local_http: true,
                allow_http: true,
                block_third_party_cookies: true,
                send_dnt_gpc: true,
                max_redirects: 10,
                max_response_bytes: 8 * 1024 * 1024,
                timeout_secs: 15,
                user_agent: COMPAT_USER_AGENT.to_string(),
                custom_blocked_domains: Vec::new(),
                proxy: None,
                rate_limit_ms: 0,
            },
        }
    }

    pub fn add_blocked_domain(&mut self, domain: &str) {
        let normalized = normalize_domain(domain);
        if !normalized.is_empty() && !self.custom_blocked_domains.contains(&normalized) {
            self.custom_blocked_domains.push(normalized);
        }
    }

    /// Load blocked domains from a `/etc/hosts`-style or plain domain-per-line file.
    /// Returns the number of newly added domains.
    pub fn load_hosts_file(&mut self, path: impl AsRef<Path>) -> Result<usize> {
        let content = fs::read_to_string(path).map_err(NetError::Io)?;
        let before = self.custom_blocked_domains.len();
        for line in content.lines() {
            let line = match line.find('#') {
                Some(idx) => &line[..idx],
                None => line,
            }
            .trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            let candidate = if parts.len() >= 2
                && (parts[0] == "0.0.0.0"
                    || parts[0] == "127.0.0.1"
                    || parts[0] == "::"
                    || parts[0] == "::1")
            {
                parts[1]
            } else if parts.len() == 1 {
                parts[0]
            } else {
                continue;
            };
            let norm = normalize_domain(candidate);
            if norm.is_empty()
                || norm == "localhost"
                || norm == "localhost.localdomain"
                || norm == "local"
                || norm == "broadcasthost"
            {
                continue;
            }
            self.add_blocked_domain(&norm);
        }
        Ok(self.custom_blocked_domains.len() - before)
    }

    /// Check whether a host matches the built-in or custom blocklist (exact or subdomain suffix).
    pub fn is_blocked_domain(&self, host: &str) -> bool {
        if !self.block_trackers {
            return false;
        }
        let h = normalize_domain(host);
        if h.is_empty() {
            return false;
        }
        let builtin = builtin_tracker_set();
        let mut suffix = h.as_str();
        loop {
            if builtin.contains(suffix) {
                return true;
            }
            match suffix.find('.') {
                Some(dot) => suffix = &suffix[dot + 1..],
                None => break,
            }
        }
        if self.custom_blocked_domains.is_empty() {
            return false;
        }
        if self.custom_blocked_domains.len() <= 16 {
            return self
                .custom_blocked_domains
                .iter()
                .any(|d| domain_matches(&h, d));
        }
        let custom: std::collections::HashSet<&str> = self
            .custom_blocked_domains
            .iter()
            .map(String::as_str)
            .collect();
        let mut suffix = h.as_str();
        loop {
            if custom.contains(suffix) {
                return true;
            }
            match suffix.find('.') {
                Some(dot) => suffix = &suffix[dot + 1..],
                None => break,
            }
        }
        false
    }

    /// Strip known tracking query parameters from `url`, returning `(clean_url, removed_count)`.
    pub fn strip_tracking_params(&self, url: &Url) -> (Url, usize) {
        if !self.strip_tracking_params {
            return (url.clone(), 0);
        }
        let Some(ref query) = url.query else {
            return (url.clone(), 0);
        };
        if query.is_empty() {
            return (url.clone(), 0);
        }

        let mut kept = Vec::new();
        let mut removed = 0usize;
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let key = match pair.find('=') {
                Some(idx) => &pair[..idx],
                None => pair,
            };
            if is_tracking_param(key) {
                removed += 1;
            } else {
                kept.push(pair);
            }
        }

        if removed == 0 {
            return (url.clone(), 0);
        }
        let mut cleaned = url.clone();
        cleaned.query = if kept.is_empty() {
            None
        } else {
            Some(kept.join("&"))
        };
        (cleaned, removed)
    }

    /// Determine whether plain HTTP is permitted for the given URL.
    pub fn allows_plain_http(&self, url: &Url) -> bool {
        if self.allow_http || !self.https_only {
            return true;
        }
        self.allow_local_http && url.is_local_host()
    }
}

/// Telemetry-free local counters showing what Orvix blocked/stripped this session.
#[derive(Debug, Clone, Default)]
pub struct PrivacyStats {
    pub blocked_requests: usize,
    pub blocked_urls: Vec<String>,
    pub stripped_params: usize,
    pub upgraded_https: usize,
    pub blocked_third_party_cookies: usize,
}

impl PrivacyStats {
    pub fn record_blocked(&mut self, url: &str) {
        self.blocked_requests += 1;
        // Keep bounded memory even during very long sessions.
        if self.blocked_urls.len() < 1024 {
            self.blocked_urls.push(url.to_string());
        }
    }

    /// Merge privacy counters from a worker client back into the main session client.
    pub fn merge(&mut self, other: PrivacyStats) {
        self.blocked_requests += other.blocked_requests;
        for u in other.blocked_urls {
            if self.blocked_urls.len() >= 1024 {
                break;
            }
            self.blocked_urls.push(u);
        }
        self.stripped_params += other.stripped_params;
        self.upgraded_https += other.upgraded_https;
        self.blocked_third_party_cookies += other.blocked_third_party_cookies;
    }
}

pub fn is_tracking_param(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if lower.starts_with("utm_") {
        return true;
    }
    TRACKING_QUERY_PARAMS.iter().any(|&p| p == lower)
}

fn normalize_domain(domain: &str) -> String {
    domain
        .trim()
        .trim_start_matches("*.")
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn domain_matches(host: &str, rule: &str) -> bool {
    if host == rule {
        return true;
    }
    if host.len() > rule.len() && host.ends_with(rule) {
        return host.as_bytes()[host.len() - rule.len() - 1] == b'.';
    }
    false
}
