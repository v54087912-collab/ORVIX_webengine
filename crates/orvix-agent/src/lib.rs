pub mod captcha;
pub mod json;
pub mod mcp;
pub mod protocol;
pub mod session;

pub use captcha::{CaptchaConfig, CaptchaDetection, CaptchaKind};
pub use json::{parse_json, stringify, stringify_pretty, JsonError, JsonValue};
pub use mcp::{
    base64_encode, run_mcp_loop, run_mcp_stdio_loop, McpServer, MAX_MCP_MESSAGE_BYTES,
    MCP_PROTOCOL_VERSION, MCP_SUPPORTED_VERSIONS,
};
pub use protocol::{
    handle_request, is_loopback_addr, is_quit_request, run_http_server,
    run_http_server_with_options, run_stdio_loop, MAX_HTTP_BODY_BYTES,
};
pub use session::{
    is_blank_framebuffer, read_rss_kb, AgentError, BrowserSession, CachedStylesheet, HistoryEntry,
    SessionConfig, SessionStats, SharedStylesheetCache, DEFAULT_JS_MEM_MAX_MB, DEFAULT_JS_MEM_MB,
    DEFAULT_JS_TIMEOUT_MS,
};
pub use orvix_dom::SearchResult;
pub use orvix_net::{
    CookieJar, ProxyConfig, ProxyKind, RateLimiter, ResourceKind, RuntimeProfile, SharedConnPool,
    SharedDnsCache, SharedRateLimiter,
};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod mcp_tests;
