use std::fmt;
use std::net::{IpAddr, Ipv6Addr};

use crate::error::{NetError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
    /// True if host is an IPv6 literal (stored without brackets in `host`).
    pub is_ipv6: bool,
}

impl Url {
    pub fn parse(input: &str) -> Result<Self> {
        let s = input.trim();
        if s.is_empty() {
            return Err(NetError::InvalidUrl("empty URL".into()));
        }
        if s.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
            return Err(NetError::InvalidUrl("control character in URL".into()));
        }

        let Some(colon_pos) = s.find(':') else {
            return Err(NetError::InvalidUrl(format!("missing scheme in '{}'", s)));
        };

        let scheme = s[..colon_pos].to_ascii_lowercase();
        if scheme.is_empty()
            || !scheme
                .bytes()
                .next()
                .map(|b| b.is_ascii_alphabetic())
                .unwrap_or(false)
            || !scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return Err(NetError::InvalidUrl(format!("invalid scheme '{}'", scheme)));
        }

        let rest = &s[colon_pos + 1..];

        // Special-case data: URLs (no authority).
        if scheme == "data" {
            let (path, fragment) = split_fragment(rest);
            return Ok(Url {
                scheme,
                host: String::new(),
                port: None,
                path: path.to_string(),
                query: None,
                fragment: fragment.map(|f| f.to_string()),
                is_ipv6: false,
            });
        }

        // Special-case file:// URLs (POSIX paths plus Windows drive / \\?\ verbatim paths).
        if scheme == "file" {
            let after_slashes = rest.strip_prefix("//").unwrap_or(rest);
            let (before_frag, fragment) = split_fragment(after_slashes);
            // Strip Windows verbatim prefix BEFORE split_query, because `\\?\` contains `?`.
            let cleaned_after = before_frag
                .strip_prefix(r"\\?\")
                .or_else(|| before_frag.strip_prefix("//?/"))
                .unwrap_or(before_frag);
            let (before_query, query) = split_query(cleaned_after);
            let is_win_drive = |p: &str| {
                let b = p.as_bytes();
                b.len() >= 3
                    && b[0].is_ascii_alphabetic()
                    && b[1] == b':'
                    && (b[2] == b'\\' || b[2] == b'/')
            };
            let (host, path) = if is_win_drive(before_query) {
                (String::new(), before_query.replace('\\', "/"))
            } else if before_query.starts_with('/') {
                (String::new(), before_query.to_string())
            } else if let Some(slash) = before_query.find('/') {
                let h = before_query[..slash].to_ascii_lowercase();
                let h = if h == "localhost" { String::new() } else { h };
                (h, before_query[slash..].to_string())
            } else {
                return Err(NetError::InvalidUrl(format!("invalid file URL '{}'", s)));
            };
            return Ok(Url {
                scheme,
                host,
                port: None,
                path,
                query: query.map(|q| q.to_string()),
                fragment: fragment.map(|f| f.to_string()),
                is_ipv6: false,
            });
        }

        let Some(after_slashes) = rest.strip_prefix("//") else {
            return Err(NetError::InvalidUrl(format!(
                "missing '//' after scheme in '{}'",
                s
            )));
        };

        let (before_frag, fragment) = split_fragment(after_slashes);
        let (authority_and_path, query) = split_query(before_frag);

        let (authority, path) = match authority_and_path.find('/') {
            Some(idx) => (&authority_and_path[..idx], &authority_and_path[idx..]),
            None => (authority_and_path, "/"),
        };

        // Strip optional userinfo (`user:pass@`) — we do not send embedded credentials.
        let host_port = match authority.rfind('@') {
            Some(idx) => &authority[idx + 1..],
            None => authority,
        };

        if host_port.is_empty() {
            return Err(NetError::InvalidUrl(format!("empty host in '{}'", s)));
        }

        let (host, port, is_ipv6) = if let Some(after_bracket) = host_port.strip_prefix('[') {
            let Some(close) = after_bracket.find(']') else {
                return Err(NetError::InvalidUrl(format!(
                    "unclosed IPv6 bracket in '{}'",
                    s
                )));
            };
            let ipv6_str = &after_bracket[..close];
            if ipv6_str.parse::<Ipv6Addr>().is_err() {
                return Err(NetError::InvalidUrl(format!(
                    "invalid IPv6 address '{}' in '{}'",
                    ipv6_str, s
                )));
            }
            let remainder = &after_bracket[close + 1..];
            let port = if remainder.is_empty() {
                None
            } else if let Some(p_str) = remainder.strip_prefix(':') {
                Some(parse_port(p_str, s)?)
            } else {
                return Err(NetError::InvalidUrl(format!(
                    "unexpected characters after IPv6 literal in '{}'",
                    s
                )));
            };
            (ipv6_str.to_ascii_lowercase(), port, true)
        } else if let Some(colon) = host_port.rfind(':') {
            let h = &host_port[..colon];
            let p_str = &host_port[colon + 1..];
            let port = if p_str.is_empty() {
                None
            } else {
                Some(parse_port(p_str, s)?)
            };
            (h.to_ascii_lowercase(), port, false)
        } else {
            (host_port.to_ascii_lowercase(), None, false)
        };

        if host.is_empty() {
            return Err(NetError::InvalidUrl(format!("empty host in '{}'", s)));
        }
        if host.bytes().any(|b| b <= 0x20 || b == b'\\' || b == b'?') {
            return Err(NetError::InvalidUrl(format!("invalid host '{}'", host)));
        }

        let normalized_path = if path.is_empty() { "/" } else { path };

        Ok(Url {
            scheme,
            host,
            port,
            path: normalized_path.to_string(),
            query: query.map(|q| q.to_string()),
            fragment: fragment.map(|f| f.to_string()),
            is_ipv6,
        })
    }

    pub fn effective_port(&self) -> u16 {
        if let Some(p) = self.port {
            return p;
        }
        match self.scheme.as_str() {
            "https" => 443,
            "http" => 80,
            _ => 0,
        }
    }

    /// Host formatted for the HTTP `Host` header (IPv6 bracketed, non-default port appended).
    pub fn host_header(&self) -> String {
        let host_fmt = if self.is_ipv6 {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let default_port = match self.scheme.as_str() {
            "http" => Some(80),
            "https" => Some(443),
            _ => None,
        };
        match self.port {
            Some(p) if Some(p) != default_port => format!("{}:{}", host_fmt, p),
            _ => host_fmt,
        }
    }

    /// Request target for HTTP/1.1 start line (`/path?query`, no fragment).
    pub fn request_target(&self) -> String {
        let mut target = if self.path.is_empty() {
            "/".to_string()
        } else {
            self.path.clone()
        };
        if let Some(ref q) = self.query {
            target.push('?');
            target.push_str(q);
        }
        target
    }

    /// Socket connect address string (`host:port` or `[ipv6]:port`).
    pub fn connect_addr(&self) -> String {
        if self.is_ipv6 {
            format!("[{}]:{}", self.host, self.effective_port())
        } else {
            format!("{}:{}", self.host, self.effective_port())
        }
    }

    pub fn origin(&self) -> String {
        format!("{}://{}", self.scheme, self.host_header())
    }

    pub fn same_origin(&self, other: &Url) -> bool {
        self.scheme == other.scheme
            && self.host == other.host
            && self.effective_port() == other.effective_port()
    }

    pub fn is_local_host(&self) -> bool {
        let h = self.host.as_str();
        if h == "localhost" || h.ends_with(".localhost") || h == "::1" {
            return true;
        }
        if let Ok(ip) = h.parse::<IpAddr>() {
            return ip.is_loopback();
        }
        false
    }

    /// Convert `http://` URL to `https://` preserving everything else (dropping explicit `:80`).
    pub fn to_https(&self) -> Url {
        let mut u = self.clone();
        u.scheme = "https".to_string();
        if u.port == Some(80) {
            u.port = None;
        }
        u
    }

    /// Resolve a potentially relative reference against `self`.
    pub fn join(&self, reference: &str) -> Result<Url> {
        let r = reference.trim();
        if r.is_empty() {
            return Ok(self.clone());
        }

        // Fragment-only
        if let Some(frag) = r.strip_prefix('#') {
            let mut u = self.clone();
            u.fragment = Some(frag.to_string());
            return Ok(u);
        }

        // Query-only
        if let Some(q) = r.strip_prefix('?') {
            let (q_part, frag) = split_fragment(q);
            let mut u = self.clone();
            u.query = Some(q_part.to_string());
            u.fragment = frag.map(|f| f.to_string());
            return Ok(u);
        }

        // Protocol-relative
        if r.starts_with("//") {
            return Url::parse(&format!("{}:{}", self.scheme, r));
        }

        // Absolute URL with scheme
        if has_scheme(r) {
            return Url::parse(r);
        }

        let (before_frag, fragment) = split_fragment(r);
        let (path_part, query) = split_query(before_frag);

        let new_path = if path_part.starts_with('/') {
            remove_dot_segments(path_part)
        } else {
            let base_dir = match self.path.rfind('/') {
                Some(idx) => &self.path[..=idx],
                None => "/",
            };
            remove_dot_segments(&format!("{}{}", base_dir, path_part))
        };

        Ok(Url {
            scheme: self.scheme.clone(),
            host: self.host.clone(),
            port: self.port,
            path: new_path,
            query: query.map(|q| q.to_string()),
            fragment: fragment.map(|f| f.to_string()),
            is_ipv6: self.is_ipv6,
        })
    }

    /// Approximate registrable site (eTLD+1) for same-site / third-party checks.
    /// Zero external PSL bloat: handles IP literals, localhost, and common multi-part ccTLDs.
    pub fn site_key(&self) -> String {
        site_key_for_host(&self.host)
    }

    /// Serialize without fragment (for `Referer` or HTTP logs).
    pub fn without_fragment(&self) -> String {
        let mut u = self.clone();
        u.fragment = None;
        u.to_string()
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.scheme == "data" {
            write!(f, "data:{}", self.path)?;
            if let Some(ref frag) = self.fragment {
                write!(f, "#{}", frag)?;
            }
            return Ok(());
        }
        if self.scheme == "file" {
            write!(f, "file://{}{}", self.host, self.path)?;
            if let Some(ref q) = self.query {
                write!(f, "?{}", q)?;
            }
            if let Some(ref frag) = self.fragment {
                write!(f, "#{}", frag)?;
            }
            return Ok(());
        }
        write!(f, "{}://{}{}", self.scheme, self.host_header(), self.path)?;
        if let Some(ref q) = self.query {
            write!(f, "?{}", q)?;
        }
        if let Some(ref frag) = self.fragment {
            write!(f, "#{}", frag)?;
        }
        Ok(())
    }
}

pub fn site_key_for_host(host: &str) -> String {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || h == "localhost" || h.parse::<IpAddr>().is_ok() {
        return h;
    }
    let parts: Vec<&str> = h.split('.').collect();
    if parts.len() <= 2 {
        return h;
    }
    let last2 = format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    let multi_part = matches!(
        last2.as_str(),
        "co.uk"
            | "org.uk"
            | "gov.uk"
            | "ac.uk"
            | "com.au"
            | "net.au"
            | "org.au"
            | "co.jp"
            | "ne.jp"
            | "or.jp"
            | "co.in"
            | "net.in"
            | "org.in"
            | "com.br"
            | "co.nz"
            | "co.za"
            | "com.cn"
            | "com.mx"
            | "com.sg"
            | "co.kr"
    );
    if multi_part && parts.len() >= 3 {
        parts[parts.len() - 3..].join(".")
    } else {
        last2
    }
}

pub fn same_site(host_a: &str, host_b: &str) -> bool {
    let a = site_key_for_host(host_a);
    let b = site_key_for_host(host_b);
    !a.is_empty() && a == b
}

fn parse_port(p_str: &str, full: &str) -> Result<u16> {
    if p_str.is_empty() || !p_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(NetError::InvalidUrl(format!(
            "invalid port '{}' in '{}'",
            p_str, full
        )));
    }
    p_str
        .parse::<u16>()
        .map_err(|_| NetError::InvalidUrl(format!("port out of range '{}' in '{}'", p_str, full)))
}

fn split_fragment(s: &str) -> (&str, Option<&str>) {
    match s.find('#') {
        Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
        None => (s, None),
    }
}

fn split_query(s: &str) -> (&str, Option<&str>) {
    match s.find('?') {
        Some(idx) => (&s[..idx], Some(&s[idx + 1..])),
        None => (s, None),
    }
}

fn has_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    if colon == 0 {
        return false;
    }
    let before = &s[..colon];
    if before.contains('/') || before.contains('?') || before.contains('#') {
        return false;
    }
    before
        .bytes()
        .next()
        .map(|b| b.is_ascii_alphabetic())
        .unwrap_or(false)
        && before
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn remove_dot_segments(path: &str) -> String {
    let leading_slash = path.starts_with('/');
    let trailing_slash = path.ends_with('/') && path.len() > 1;
    let mut stack: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            s => stack.push(s),
        }
    }
    let mut out = String::new();
    if leading_slash {
        out.push('/');
    }
    out.push_str(&stack.join("/"));
    if trailing_slash && !out.ends_with('/') {
        out.push('/');
    }
    if out.is_empty() && leading_slash {
        "/".to_string()
    } else {
        out
    }
}

/// Percent-encode a string for `application/x-www-form-urlencoded` or query values.
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex_upper(b >> 4));
            out.push(hex_upper(b & 0x0f));
        }
    }
    out
}

/// Encode key-value pairs as `application/x-www-form-urlencoded`.
pub fn encode_form(fields: &[(String, String)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Percent-decode bytes (leaves invalid `%XX` sequences intact).
pub fn percent_decode_bytes(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub fn percent_decode(input: &str) -> String {
    String::from_utf8_lossy(&percent_decode_bytes(input)).into_owned()
}

fn hex_upper(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(10 + b - b'a'),
        b'A'..=b'F' => Some(10 + b - b'A'),
        _ => None,
    }
}
