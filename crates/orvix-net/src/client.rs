use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(windows)]
use std::os::windows::io::AsRawSocket;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_POOLED_CONNS: usize = 16;
const MAX_DNS_CACHE_ENTRIES: usize = 512;

/// Thread-safe DNS cache shared across parallel HTTP clients.
pub type SharedDnsCache = Arc<Mutex<HashMap<String, Vec<SocketAddr>>>>;

use crate::charset::decode_text;
use crate::cookies::CookieJar;
use crate::decompress::{decode_content_encoding, ACCEPT_ENCODING};
use crate::error::{NetError, Result};
use crate::privacy::{PrivacyPolicy, PrivacyStats};
use crate::profile::{
    ResourceKind, RuntimeProfile, COMPAT_ACCEPT_LANGUAGE, COMPAT_SEC_CH_UA,
    COMPAT_SEC_CH_UA_PLATFORM,
};
use crate::proxy::{self, ProxyConfig};
use crate::rate_limit::{RateLimiter, SharedRateLimiter};
use crate::tls;
use crate::url::{encode_form, percent_decode_bytes, same_site, Url};

#[derive(Debug, Clone)]
pub struct Response {
    pub url: String,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub content_type: String,
    pub is_tls: bool,
    pub was_upgraded_https: bool,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        let lower = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == lower)
            .map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        decode_text(&self.body, &self.content_type)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ConnKey {
    tls: bool,
    host: String,
    port: u16,
    proxy_key: String,
}

struct PooledConn {
    key: ConnKey,
    reader: BufReader<Box<dyn ReadWrite>>,
}

/// Thread-safe HTTP/1.1 keep-alive connection pool shared across parallel crawl workers.
#[derive(Clone, Default)]
pub struct SharedConnPool(Arc<Mutex<Vec<PooledConn>>>);

pub struct HttpClient {
    pub policy: PrivacyPolicy,
    pub cookies: CookieJar,
    pub stats: PrivacyStats,
    pool: SharedConnPool,
    dns_cache: SharedDnsCache,
    rate_limiter: SharedRateLimiter,
    req_buf: String,
    /// Number of TCP/TLS handshakes performed by this client (for tests and diagnostics).
    pub connections_opened: usize,
}

impl HttpClient {
    pub fn new(policy: PrivacyPolicy) -> Self {
        let rate_limit_ms = policy.rate_limit_ms;
        Self {
            policy,
            cookies: CookieJar::new(),
            stats: PrivacyStats::default(),
            pool: SharedConnPool::default(),
            dns_cache: Arc::new(Mutex::new(HashMap::new())),
            rate_limiter: Arc::new(RateLimiter::new(rate_limit_ms)),
            req_buf: String::with_capacity(512),
            connections_opened: 0,
        }
    }

    /// Create an empty thread-safe keep-alive connection pool to share across workers.
    pub fn new_shared_conn_pool() -> SharedConnPool {
        SharedConnPool::default()
    }

    /// Replace this client's connection pool with a shared pool across workers.
    pub fn set_shared_conn_pool(&mut self, pool: SharedConnPool) {
        self.pool = pool;
    }

    /// Clone a handle to this client's shared connection pool.
    pub fn conn_pool(&self) -> SharedConnPool {
        self.pool.clone()
    }

    /// Create an empty thread-safe DNS cache to share across crawl workers.
    pub fn new_shared_dns_cache() -> SharedDnsCache {
        Arc::new(Mutex::new(HashMap::new()))
    }

    /// Replace this client's DNS cache with a shared cache.
    pub fn set_shared_dns_cache(&mut self, cache: SharedDnsCache) {
        self.dns_cache = cache;
    }

    /// Clone a handle to this client's shared DNS cache.
    pub fn dns_cache(&self) -> SharedDnsCache {
        Arc::clone(&self.dns_cache)
    }

    /// Replace this client's per-host rate limiter with a shared limiter across workers.
    pub fn set_shared_rate_limiter(&mut self, limiter: SharedRateLimiter) {
        self.rate_limiter = limiter;
    }

    /// Clone a handle to this client's shared rate limiter.
    pub fn rate_limiter(&self) -> SharedRateLimiter {
        Arc::clone(&self.rate_limiter)
    }

    /// Share a cookie jar (clones of `CookieJar` already alias the same synchronized store).
    pub fn set_shared_cookie_jar(&mut self, jar: CookieJar) {
        self.cookies = jar;
    }

    /// Clone a handle to this client's cookie jar.
    pub fn cookie_jar(&self) -> CookieJar {
        self.cookies.clone()
    }

    /// Configured forward proxy, if any.
    pub fn proxy(&self) -> Option<&ProxyConfig> {
        self.policy.proxy.as_ref()
    }

    /// Set or clear the forward proxy (takes effect on new connections).
    pub fn set_proxy(&mut self, proxy: Option<ProxyConfig>) {
        self.policy.proxy = proxy;
    }

    pub fn get(&mut self, url: &str) -> Result<Response> {
        self.fetch("GET", url, &[], None)
    }

    /// Perform a conditional GET using cached `ETag` and/or `Last-Modified` validators.
    /// Servers with unchanged content respond with HTTP `304` and an empty body.
    pub fn get_conditional(
        &mut self,
        url: &str,
        etag: Option<&str>,
        last_modified: Option<&str>,
    ) -> Result<Response> {
        let mut headers = Vec::with_capacity(2);
        if let Some(tag) = etag.map(str::trim).filter(|s| !s.is_empty()) {
            headers.push(("If-None-Match".to_string(), tag.to_string()));
        }
        if let Some(lm) = last_modified.map(str::trim).filter(|s| !s.is_empty()) {
            headers.push(("If-Modified-Since".to_string(), lm.to_string()));
        }
        self.fetch("GET", url, &headers, None)
    }

    pub fn post_form(&mut self, url: &str, fields: &[(String, String)]) -> Result<Response> {
        let body = encode_form(fields).into_bytes();
        let headers = vec![(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        )];
        self.fetch("POST", url, &headers, Some(&body))
    }

    pub fn fetch(
        &mut self,
        method: &str,
        url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<Response> {
        self.fetch_with_referer(method, url, extra_headers, body, None, true)
    }

    pub fn fetch_subresource(
        &mut self,
        url: &str,
        referer: Option<&str>,
    ) -> Result<Response> {
        self.fetch_subresource_kind(url, referer, ResourceKind::Other)
    }

    /// Fetch a subresource with resource-specific Accept / Sec-Fetch headers.
    pub fn fetch_subresource_kind(
        &mut self,
        url: &str,
        referer: Option<&str>,
        kind: ResourceKind,
    ) -> Result<Response> {
        self.fetch_with_referer_kind("GET", url, &[], None, referer, false, kind)
    }

    pub fn fetch_with_referer(
        &mut self,
        method: &str,
        raw_url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        initial_referer: Option<&str>,
        is_top_level_nav: bool,
    ) -> Result<Response> {
        let kind = if is_top_level_nav {
            ResourceKind::Document
        } else {
            ResourceKind::Other
        };
        self.fetch_with_referer_kind(
            method,
            raw_url,
            extra_headers,
            body,
            initial_referer,
            is_top_level_nav,
            kind,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn fetch_with_referer_kind(
        &mut self,
        method: &str,
        raw_url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        initial_referer: Option<&str>,
        is_top_level_nav: bool,
        resource_kind: ResourceKind,
    ) -> Result<Response> {
        let mut current_method = method.to_ascii_uppercase();
        let mut current_body: Option<Vec<u8>> = body.map(|b| b.to_vec());
        let mut current_headers: Vec<(String, String)> = extra_headers.to_vec();
        let mut current_url = Url::parse(raw_url)?;
        let mut was_upgraded_https = false;
        let mut referer_url: Option<Url> = initial_referer.and_then(|r| Url::parse(r).ok());

        let top_level_host = if is_top_level_nav {
            String::new()
        } else {
            referer_url
                .as_ref()
                .map(|u| u.host.clone())
                .unwrap_or_default()
        };

        for hop in 0..=self.policy.max_redirects {
            match current_url.scheme.as_str() {
                "file" => return self.handle_file(&current_url),
                "data" => return self.handle_data(&current_url),
                "http" | "https" => {}
                other => return Err(NetError::DisallowedScheme(other.to_string())),
            }

            // Tracker / telemetry / ad blocklist check on every hop.
            if self.policy.is_blocked_domain(&current_url.host) {
                let blocked_s = current_url.to_string();
                self.stats.record_blocked(&blocked_s);
                return Err(NetError::Blocked(format!(
                    "tracker/telemetry domain '{}' ({})",
                    current_url.host, blocked_s
                )));
            }

            // Strip tracking query parameters on every hop.
            let (cleaned, stripped) = self.policy.strip_tracking_params(&current_url);
            if stripped > 0 {
                self.stats.stripped_params += stripped;
                current_url = cleaned;
            }

            // Enforce HTTPS-only (allowing localhost when configured).
            if current_url.scheme == "http" && !self.policy.allows_plain_http(&current_url) {
                return Err(NetError::DisallowedScheme(format!(
                    "plain HTTP disabled for '{}' (HTTPS-only mode; pass --allow-http to override)",
                    current_url.host
                )));
            }

            let is_tls = current_url.scheme == "https";
            let nav_host = if is_top_level_nav {
                current_url.host.clone()
            } else {
                top_level_host.clone()
            };

            let cookie_header = self.cookies.cookie_header_for(
                &current_url,
                &nav_host,
                is_top_level_nav,
                self.policy.block_third_party_cookies,
            );

            // Suppress cross-origin Referer to prevent leaking browsing history.
            let referer_header = referer_url.as_ref().and_then(|r| {
                if r.same_origin(&current_url) {
                    Some(r.without_fragment())
                } else {
                    None
                }
            });

            // Pace requests per host and share Retry-After / adaptive throttling across workers.
            self.rate_limiter.acquire(&current_url.host);

            let resp = self.send_http_once(
                &current_method,
                &current_url,
                is_tls,
                &current_headers,
                current_body.as_deref(),
                cookie_header.as_deref(),
                referer_header.as_deref(),
                is_top_level_nav,
                resource_kind,
                referer_url.as_ref().map(|r| r.host.as_str()),
            )?;
            self.rate_limiter.observe_response(
                &current_url.host,
                resp.status,
                resp.header("retry-after"),
            );

            // Store cookies respecting third-party blocking.
            for (k, v) in &resp.headers {
                if k.eq_ignore_ascii_case("set-cookie") {
                    let accepted = self.cookies.set_cookie(
                        v,
                        &current_url,
                        &nav_host,
                        self.policy.block_third_party_cookies,
                    );
                    if !accepted && self.policy.block_third_party_cookies {
                        self.stats.blocked_third_party_cookies += 1;
                    }
                }
            }

            // Respect Referrer-Policy: if no-referrer, drop referer for any redirect.
            let drop_referer = resp
                .header("referrer-policy")
                .map(|p| {
                    let lower = p.to_ascii_lowercase();
                    lower.contains("no-referrer")
                })
                .unwrap_or(false);

            // Redirect handling (301, 302, 303, 307, 308).
            if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
                if let Some(loc) = resp.header("location") {
                    if hop == self.policy.max_redirects {
                        return Err(NetError::TooManyRedirects(self.policy.max_redirects));
                    }
                    let next_url = current_url.join(loc)?;
                    if !matches!(next_url.scheme.as_str(), "http" | "https") {
                        return Err(NetError::DisallowedScheme(format!(
                            "redirect from '{}' to '{}' is not allowed",
                            current_url.scheme, next_url.scheme
                        )));
                    }
                    if current_url.scheme == "http"
                        && next_url.scheme == "https"
                        && current_url.host == next_url.host
                    {
                        was_upgraded_https = true;
                        self.stats.upgraded_https += 1;
                    }

                    // RFC 7231/9110 method semantics on redirect.
                    match resp.status {
                        303 => {
                            if current_method != "GET" && current_method != "HEAD" {
                                current_method = "GET".to_string();
                                current_body = None;
                                current_headers.retain(|(k, _)| {
                                    !k.eq_ignore_ascii_case("content-type")
                                        && !k.eq_ignore_ascii_case("content-length")
                                });
                            }
                        }
                        301 | 302 if current_method == "POST" => {
                            current_method = "GET".to_string();
                            current_body = None;
                            current_headers.retain(|(k, _)| {
                                !k.eq_ignore_ascii_case("content-type")
                                    && !k.eq_ignore_ascii_case("content-length")
                            });
                        }
                        _ => {}
                    }

                    let same_origin = current_url.same_origin(&next_url);
                    if !same_origin {
                        current_headers.retain(|(k, _)| {
                            !k.eq_ignore_ascii_case("authorization")
                                && !k.eq_ignore_ascii_case("proxy-authorization")
                                && !k.eq_ignore_ascii_case("cookie")
                        });
                    }
                    if drop_referer || !same_origin {
                        referer_url = None;
                    } else {
                        referer_url = Some(current_url);
                    }
                    current_url = next_url;
                    continue;
                }
            }

            let content_type = resp
                .header("content-type")
                .unwrap_or("application/octet-stream")
                .to_string();
            let body = decode_response_body(&resp, self.policy.max_response_bytes)?;

            return Ok(Response {
                url: current_url.to_string(),
                status: resp.status,
                headers: resp.headers,
                body,
                content_type,
                is_tls,
                was_upgraded_https,
            });
        }

        Err(NetError::TooManyRedirects(self.policy.max_redirects))
    }

    fn handle_file(&self, url: &Url) -> Result<Response> {
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut decoded_path =
            String::from_utf8_lossy(&percent_decode_bytes(&url.path)).into_owned();
        // On Windows, strip leading `/` from `/C:/path` file URLs and strip `\\?\` when formatting.
        #[cfg(windows)]
        {
            let b = decoded_path.as_bytes();
            if b.len() >= 4
                && b[0] == b'/'
                && b[1].is_ascii_alphabetic()
                && b[2] == b':'
                && (b[3] == b'/' || b[3] == b'\\')
            {
                decoded_path.remove(0);
            }
        }
        let path = Path::new(&decoded_path);
        let canonical = path.canonicalize().map_err(|e| {
            NetError::Io(io::Error::new(
                e.kind(),
                format!("cannot open local file '{}': {}", decoded_path, e),
            ))
        })?;
        let meta = fs::metadata(&canonical)?;
        if !meta.is_file() {
            return Err(NetError::InvalidUrl(format!(
                "file:// path is not a regular file: '{}'",
                canonical.display()
            )));
        }
        if meta.len() as usize > self.policy.max_response_bytes {
            return Err(NetError::ResponseTooLarge(self.policy.max_response_bytes));
        }
        let body = fs::read(&canonical)?;
        if body.len() > self.policy.max_response_bytes {
            return Err(NetError::ResponseTooLarge(self.policy.max_response_bytes));
        }
        let content_type = guess_content_type(&canonical);
        let canonical_str = canonical.display().to_string();
        let clean_canonical = canonical_str
            .strip_prefix(r"\\?\")
            .unwrap_or(&canonical_str)
            .replace('\\', "/");
        Ok(Response {
            url: format!("file://{}", clean_canonical),
            status: 200,
            headers: vec![
                ("Content-Type".to_string(), content_type.to_string()),
                ("Content-Length".to_string(), body.len().to_string()),
            ],
            body,
            content_type: content_type.to_string(),
            is_tls: false,
            was_upgraded_https: false,
        })
    }

    fn handle_data(&self, url: &Url) -> Result<Response> {
        let raw = &url.path;
        let Some(comma_idx) = raw.find(',') else {
            return Err(NetError::InvalidUrl("data: URL missing ',' separator".into()));
        };
        let meta = &raw[..comma_idx];
        let payload = &raw[comma_idx + 1..];

        let mut is_base64 = false;
        let mut mime_parts = Vec::new();
        for (i, part) in meta.split(';').enumerate() {
            let trimmed = part.trim();
            if i > 0 && trimmed.eq_ignore_ascii_case("base64") {
                is_base64 = true;
            } else if !trimmed.is_empty() {
                mime_parts.push(trimmed);
            }
        }
        let content_type = if mime_parts.is_empty() {
            "text/plain;charset=utf-8".to_string()
        } else {
            mime_parts.join(";")
        };

        let body = if is_base64 {
            base64_decode(payload)?
        } else {
            percent_decode_bytes(payload)
        };
        if body.len() > self.policy.max_response_bytes {
            return Err(NetError::ResponseTooLarge(self.policy.max_response_bytes));
        }

        Ok(Response {
            url: url.to_string(),
            status: 200,
            headers: vec![
                ("Content-Type".to_string(), content_type.clone()),
                ("Content-Length".to_string(), body.len().to_string()),
            ],
            body,
            content_type,
            is_tls: false,
            was_upgraded_https: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn send_http_once(
        &mut self,
        method: &str,
        url: &Url,
        is_tls: bool,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        cookie_header: Option<&str>,
        referer_header: Option<&str>,
        is_top_level_nav: bool,
        resource_kind: ResourceKind,
        referer_host: Option<&str>,
    ) -> Result<RawResponse> {
        let timeout = Duration::from_secs(self.policy.timeout_secs.max(1));
        let key = ConnKey {
            tls: is_tls,
            host: url.host.clone(),
            port: url.effective_port(),
            proxy_key: self
                .policy
                .proxy
                .as_ref()
                .map(|p| p.pool_key())
                .unwrap_or_default(),
        };

        use std::fmt::Write as _;
        let mut req = std::mem::take(&mut self.req_buf);
        req.clear();
        let browser_headers = !matches!(self.policy.profile, RuntimeProfile::Privacy);
        let extra_accept = extra_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("accept"))
            .map(|(_, v)| v.as_str());
        let accept = extra_accept.unwrap_or_else(|| resource_kind.accept_for(self.policy.profile));
        let sec_fetch_site = match referer_host {
            None => "none",
            Some(rh) if rh.eq_ignore_ascii_case(&url.host) => "same-origin",
            Some(rh) if same_site(&url.host, rh) => "same-site",
            Some(_) => "cross-site",
        };
        if browser_headers {
            let _ = write!(
                req,
                "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nAccept: {}\r\nAccept-Language: {}\r\nAccept-Encoding: {}\r\nConnection: keep-alive\r\nsec-ch-ua: {}\r\nsec-ch-ua-mobile: ?0\r\nsec-ch-ua-platform: {}\r\n",
                method,
                url.request_target(),
                url.host_header(),
                sanitize_header_value(&self.policy.user_agent),
                accept,
                COMPAT_ACCEPT_LANGUAGE,
                ACCEPT_ENCODING,
                COMPAT_SEC_CH_UA,
                COMPAT_SEC_CH_UA_PLATFORM,
            );
            if is_top_level_nav && resource_kind == ResourceKind::Document {
                req.push_str("Upgrade-Insecure-Requests: 1\r\nSec-Fetch-Site: none\r\nSec-Fetch-Mode: navigate\r\nSec-Fetch-User: ?1\r\nSec-Fetch-Dest: document\r\n");
            } else {
                let _ = write!(
                    req,
                    "Sec-Fetch-Site: {}\r\nSec-Fetch-Mode: {}\r\nSec-Fetch-Dest: {}\r\n",
                    sec_fetch_site,
                    resource_kind.sec_fetch_mode(),
                    resource_kind.sec_fetch_dest(),
                );
            }
        } else {
            let _ = write!(
                req,
                "{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nAccept: {}\r\nAccept-Encoding: {}\r\nConnection: keep-alive\r\n",
                method,
                url.request_target(),
                url.host_header(),
                sanitize_header_value(&self.policy.user_agent),
                accept,
                ACCEPT_ENCODING,
            );
        }
        if self.policy.send_dnt_gpc {
            req.push_str("DNT: 1\r\nSec-GPC: 1\r\n");
        }
        if let Some(ref_val) = referer_header {
            let _ = write!(req, "Referer: {}\r\n", sanitize_header_value(ref_val));
        }
        if let Some(ck) = cookie_header {
            let _ = write!(req, "Cookie: {}\r\n", sanitize_header_value(ck));
        }
        let mut has_content_length = false;
        for (k, v) in extra_headers {
            let lk = k.to_ascii_lowercase();
            if matches!(
                lk.as_str(),
                "host" | "connection" | "accept-encoding" | "accept" | "user-agent" | "cookie" | "referer"
            ) {
                continue;
            }
            if lk == "content-length" {
                has_content_length = true;
            }
            let _ = write!(
                req,
                "{}: {}\r\n",
                sanitize_header_value(k),
                sanitize_header_value(v)
            );
        }
        if let Some(b) = body {
            if !has_content_length {
                let _ = write!(req, "Content-Length: {}\r\n", b.len());
            }
        }
        req.push_str("\r\n");

        let mut last_err: Option<NetError> = None;
        for attempt in 0..2 {
            let popped = self
                .pool
                .0
                .lock()
                .ok()
                .and_then(|mut p| p.iter().rposition(|c| c.key == key).map(|pos| p.remove(pos)));
            let (mut conn, reused) = if let Some(c) = popped {
                (c, true)
            } else {
                match self.open_connection(url, is_tls, timeout, &key) {
                    Ok(c) => (c, false),
                    Err(e) => {
                        self.req_buf = req;
                        return Err(e);
                    }
                }
            };

            let write_result = {
                let stream = conn.reader.get_mut();
                stream
                    .write_all(req.as_bytes())
                    .and_then(|_| {
                        if let Some(b) = body {
                            stream.write_all(b)
                        } else {
                            Ok(())
                        }
                    })
                    .and_then(|_| stream.flush())
            };

            if let Err(e) = write_result {
                last_err = Some(e.into());
                if attempt == 0 {
                    continue;
                }
                break;
            }

            let read_result =
                read_http_response(&mut conn.reader, method == "HEAD", self.policy.max_response_bytes);

            match read_result {
                Ok(resp) => {
                    if response_keeps_alive(&resp) {
                        if let Ok(mut p) = self.pool.0.lock() {
                            if p.len() >= MAX_POOLED_CONNS {
                                p.remove(0);
                            }
                            p.push(conn);
                        }
                    }
                    self.req_buf = req;
                    return Ok(resp);
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt == 0 && reused {
                        continue;
                    }
                    break;
                }
            }
        }

        self.req_buf = req;
        Err(last_err.unwrap_or_else(|| NetError::Http("HTTP request failed".into())))
    }

    fn open_connection(
        &mut self,
        url: &Url,
        is_tls: bool,
        timeout: Duration,
        key: &ConnKey,
    ) -> Result<PooledConn> {
        let stream = if let Some(proxy_cfg) = self.policy.proxy.as_ref() {
            proxy::connect_tunnel(proxy_cfg, &url.host, url.effective_port(), timeout)?
        } else {
            let addr_str = url.connect_addr();
            let cached = self
                .dns_cache
                .lock()
                .ok()
                .and_then(|m| m.get(&addr_str).cloned());
            let addrs = if let Some(cached) = cached {
                cached
            } else {
                let resolved: Vec<SocketAddr> = addr_str
                    .to_socket_addrs()
                    .map_err(|e| {
                        NetError::Io(io::Error::new(
                            e.kind(),
                            format!("DNS resolve '{}': {}", addr_str, e),
                        ))
                    })?
                    .collect();
                if resolved.is_empty() {
                    return Err(NetError::Io(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("no addresses resolved for '{}'", addr_str),
                    )));
                }
                if let Ok(mut cache) = self.dns_cache.lock() {
                    if cache.len() >= MAX_DNS_CACHE_ENTRIES {
                        cache.clear();
                    }
                    cache.insert(addr_str.clone(), resolved.clone());
                }
                resolved
            };

            let mut last_err = None;
            let mut connected = None;
            for addr in addrs {
                match TcpStream::connect_timeout(&addr, timeout) {
                    Ok(s) => {
                        connected = Some(s);
                        break;
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            connected.ok_or_else(|| {
                NetError::Io(last_err.unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::ConnectionRefused, "connection failed")
                }))
            })?
        };
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let _ = stream.set_nodelay(true);
        #[cfg(unix)]
        let fd = stream.as_raw_fd();
        #[cfg(windows)]
        let fd = stream.as_raw_socket() as i32;
        set_tcp_quickack(fd);

        let raw: Box<dyn ReadWrite> = if is_tls {
            Box::new(tls::connect(stream, &url.host)?)
        } else {
            Box::new(stream)
        };
        let io_stream: Box<dyn ReadWrite> = Box::new(QuickAckStream { inner: raw, fd });
        self.connections_opened += 1;
        Ok(PooledConn {
            key: key.clone(),
            reader: BufReader::with_capacity(16 * 1024, io_stream),
        })
    }
}

fn response_keeps_alive(resp: &RawResponse) -> bool {
    if let Some(conn) = resp.header("connection") {
        let lower = conn.to_ascii_lowercase();
        if lower.split(',').any(|t| t.trim() == "close") {
            return false;
        }
        if lower.split(',').any(|t| t.trim() == "keep-alive") {
            return true;
        }
    }
    // HTTP/1.1 defaults to keep-alive; HTTP/1.0 defaults to close.
    resp.http11
}

pub(crate) trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

/// Linux delayed-ACK can stall HTTP/1.1 keep-alive by ~40 ms per request.
/// Re-arm TCP_QUICKACK after every read so the peer is acknowledged immediately.
struct QuickAckStream {
    inner: Box<dyn ReadWrite>,
    fd: i32,
}

impl Read for QuickAckStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        set_tcp_quickack(self.fd);
        Ok(n)
    }
}

impl Write for QuickAckStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn set_tcp_quickack(fd: i32) {
    #[cfg(target_os = "linux")]
    {
        const IPPROTO_TCP: i32 = 6;
        const TCP_QUICKACK: i32 = 12;
        let one: i32 = 1;
        unsafe {
            let _ = libc_setsockopt(
                fd,
                IPPROTO_TCP,
                TCP_QUICKACK,
                &one as *const i32 as *const std::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fd;
    }
}

#[cfg(target_os = "linux")]
extern "C" {
    #[link_name = "setsockopt"]
    fn libc_setsockopt(
        fd: i32,
        level: i32,
        optname: i32,
        optval: *const std::ffi::c_void,
        optlen: u32,
    ) -> i32;
}

struct RawResponse {
    status: u16,
    http11: bool,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RawResponse {
    fn header(&self, name: &str) -> Option<&str> {
        let lower = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == lower)
            .map(|(_, v)| v.as_str())
    }
}

fn read_http_response<R: Read>(
    reader: &mut BufReader<R>,
    is_head: bool,
    max_bytes: usize,
) -> Result<RawResponse> {
    // Status line
    let status_line = read_line_limited(reader, 8192)?;
    let trimmed = status_line.trim_end_matches(&['\r', '\n'][..]);
    if !trimmed.starts_with("HTTP/") {
        return Err(NetError::Http(format!("malformed status line: '{}'", trimmed)));
    }
    let mut parts = trimmed.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    let http11 = version.starts_with("HTTP/1.1");
    let status_str = parts
        .next()
        .ok_or_else(|| NetError::Http("missing HTTP status code".into()))?;
    let status = status_str
        .parse::<u16>()
        .map_err(|_| NetError::Http(format!("invalid status code '{}'", status_str)))?;

    // Headers (capped at 64 KB total to prevent header bombs)
    let mut headers = Vec::new();
    let mut header_bytes = 0usize;
    loop {
        let line = read_line_limited(reader, 16 * 1024)?;
        header_bytes += line.len();
        if header_bytes > 64 * 1024 {
            return Err(NetError::Http("response headers exceeded 64 KB".into()));
        }
        let line_trim = line.trim_end_matches(&['\r', '\n'][..]);
        if line_trim.is_empty() {
            break;
        }
        if let Some(colon) = line_trim.find(':') {
            let name = line_trim[..colon].trim().to_string();
            let value = line_trim[colon + 1..].trim().to_string();
            if !name.is_empty() {
                headers.push((name, value));
            }
        }
    }

    let no_body = is_head || matches!(status, 100..=199 | 204 | 304);
    if no_body {
        return Ok(RawResponse {
            status,
            http11,
            headers,
            body: Vec::new(),
        });
    }

    let is_chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding")
            && v.to_ascii_lowercase().contains("chunked")
    });

    let body = if is_chunked {
        read_chunked_body(reader, max_bytes)?
    } else if let Some(cl_val) = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .map(|(_, v)| v.as_str())
    {
        let content_len = cl_val
            .trim()
            .parse::<usize>()
            .map_err(|_| NetError::Http(format!("invalid Content-Length '{}'", cl_val)))?;
        if content_len > max_bytes {
            return Err(NetError::ResponseTooLarge(max_bytes));
        }
        let mut buf = vec![0u8; content_len];
        read_exact_or_err(reader, &mut buf)?;
        buf
    } else {
        read_to_eof_limited(reader, max_bytes)?
    };

    Ok(RawResponse {
        status,
        http11,
        headers,
        body,
    })
}

fn read_line_limited<R: BufRead>(reader: &mut R, limit: usize) -> Result<String> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + pos + 1 > limit {
                return Err(NetError::Http("header/chunk line exceeded limit".into()));
            }
            buf.extend_from_slice(&available[..=pos]);
            reader.consume(pos + 1);
            break;
        } else {
            let n = available.len();
            if buf.len() + n > limit {
                return Err(NetError::Http("header/chunk line exceeded limit".into()));
            }
            buf.extend_from_slice(available);
            reader.consume(n);
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn read_chunked_body<R: BufRead>(reader: &mut R, max_bytes: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let size_line = read_line_limited(reader, 4096)?;
        let size_str = size_line
            .trim_end_matches(&['\r', '\n'][..])
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        if size_str.is_empty() {
            return Err(NetError::Http("empty chunk size line".into()));
        }
        let chunk_size = usize::from_str_radix(size_str, 16)
            .map_err(|_| NetError::Http(format!("invalid chunk size '{}'", size_str)))?;
        if chunk_size == 0 {
            // Drain optional trailing headers until blank line.
            loop {
                let trailer = read_line_limited(reader, 8192)?;
                if trailer.trim_end_matches(&['\r', '\n'][..]).is_empty() {
                    break;
                }
            }
            break;
        }
        if out.len().saturating_add(chunk_size) > max_bytes {
            return Err(NetError::ResponseTooLarge(max_bytes));
        }
        let start = out.len();
        out.resize(start + chunk_size, 0);
        read_exact_or_err(reader, &mut out[start..])?;
        // Consume trailing CRLF after chunk payload.
        let mut crlf = [0u8; 2];
        let mut read_n = 0;
        while read_n < 2 {
            match reader.read(&mut crlf[read_n..read_n + 1]) {
                Ok(0) => break,
                Ok(_) => {
                    if crlf[read_n] == b'\n' {
                        break;
                    }
                    read_n += 1;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(out)
}

fn read_exact_or_err<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<()> {
    let mut offset = 0;
    while offset < buf.len() {
        match reader.read(&mut buf[offset..]) {
            Ok(0) => {
                return Err(NetError::Http(
                    "unexpected EOF before Content-Length bytes received".into(),
                ));
            }
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn read_to_eof_limited<R: Read>(reader: &mut R, max_bytes: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        match reader.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                if out.len().saturating_add(n) > max_bytes {
                    return Err(NetError::ResponseTooLarge(max_bytes));
                }
                out.extend_from_slice(&tmp[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(out)
}

fn decode_response_body(resp: &RawResponse, max_bytes: usize) -> Result<Vec<u8>> {
    let encoding = resp.header("content-encoding").unwrap_or("").trim();
    // HEAD/204/304 responses have no payload even when Content-Encoding is set.
    if encoding.is_empty() || resp.body.is_empty() {
        if resp.body.len() > max_bytes {
            return Err(NetError::ResponseTooLarge(max_bytes));
        }
        return Ok(resp.body.clone());
    }
    decode_content_encoding(encoding, &resp.body, max_bytes)
}

fn sanitize_header_value(s: &str) -> String {
    s.chars().filter(|&c| c != '\r' && c != '\n' && c != '\0').collect()
}

fn guess_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html",
        Some("css") => "text/css",
        Some("txt") | Some("md") => "text/plain",
        Some("json") => "application/json; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        _ => "application/octet-stream",
    }
}

fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return Err(NetError::InvalidUrl("invalid base64 in data: URL".into())),
        };
        buf = (buf << 6) | val as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}
