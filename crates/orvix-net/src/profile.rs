//! Runtime profile: privacy-first defaults versus compatibility mode.

/// Browser runtime profile selected by `--profile privacy|compat|ai`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    /// Strict privacy-first behavior (HTTPS-only, tracker blocking, JS off).
    #[default]
    Privacy,
    /// Real-web / automation compatibility (JS on, relaxed privacy blocks).
    Compat,
    /// High-speed, low-RAM AI scraping profile (no external CSS, JS off, trackers blocked).
    Ai,
}

impl RuntimeProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "privacy" => Some(Self::Privacy),
            "compat" | "compatibility" => Some(Self::Compat),
            "ai" | "scrape" => Some(Self::Ai),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Privacy => "privacy",
            Self::Compat => "compat",
            Self::Ai => "ai",
        }
    }

    pub fn default_enable_js(self) -> bool {
        matches!(self, Self::Compat)
    }

    pub fn default_fetch_css(self) -> bool {
        !matches!(self, Self::Ai)
    }
}

/// Privacy-profile HTTP User-Agent.
pub const PRIVACY_USER_AGENT: &str = "Orvix/0.1 (Minimal Privacy Browser)";

/// Compatibility-profile HTTP User-Agent for sites that reject unknown clients.
/// Matches a mainstream desktop Chrome UA so compatibility/anti-bot flows behave normally.
pub const COMPAT_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Browser-like headers sent in compatibility and AI profiles.
pub const COMPAT_ACCEPT: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8";
pub const COMPAT_ACCEPT_LANGUAGE: &str = "en-US,en;q=0.9";
pub const COMPAT_SEC_CH_UA: &str = "\"Chromium\";v=\"131\", \"Not_A Brand\";v=\"24\"";
pub const COMPAT_SEC_CH_UA_PLATFORM: &str = "\"Linux\"";
