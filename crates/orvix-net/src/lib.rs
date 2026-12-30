pub mod charset;
pub mod client;
pub mod cookies;
pub mod decompress;
pub mod error;
pub mod privacy;
pub mod profile;
pub mod proxy;
pub mod rate_limit;
pub mod tls;
pub mod url;

pub use charset::{charset_from_content_type, decode_text};
pub use client::{HttpClient, Response, SharedConnPool, SharedDnsCache};
pub use cookies::{Cookie, CookieJar, SameSite};
pub use decompress::{decode_content_encoding, ACCEPT_ENCODING};
pub use error::{NetError, Result};
pub use proxy::{ProxyConfig, ProxyKind};
pub use rate_limit::{parse_retry_after, RateLimiter, SharedRateLimiter};
pub use privacy::{
    is_tracking_param, PrivacyPolicy, PrivacyStats, BUILTIN_TRACKER_DOMAINS, TRACKING_QUERY_PARAMS,
};
pub use profile::{
    ResourceKind, RuntimeProfile, COMPAT_ACCEPT, COMPAT_ACCEPT_LANGUAGE, COMPAT_SEC_CH_UA,
    COMPAT_SEC_CH_UA_PLATFORM, COMPAT_USER_AGENT, PRIVACY_USER_AGENT,
};
pub use url::{encode_form, percent_decode, percent_decode_bytes, percent_encode, same_site, Url};

#[cfg(test)]
mod tests;
