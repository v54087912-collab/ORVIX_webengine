//! Minimal zero-dependency forward proxy support (`http://` CONNECT and `socks5://`).
//!
//! HTTPS proxy URLs (`https://`) are intentionally rejected: nesting OpenSSL over an
//! existing TLS stream requires custom BIO plumbing that this minimal client does not expose.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::error::{NetError, Result};
use crate::url::percent_decode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks5,
}

impl ProxyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProxyKind::Http => "http",
            ProxyKind::Socks5 => "socks5",
        }
    }
}

/// Parsed proxy configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl ProxyConfig {
    /// Parse `http://[user:pass@]host[:port]`, `socks5://...`, or `socks5h://...`.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(NetError::InvalidUrl("empty proxy URL".into()));
        }
        if trimmed.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
            return Err(NetError::InvalidUrl(
                "control character in proxy URL".into(),
            ));
        }
        let Some((scheme_raw, rest)) = trimmed.split_once("://") else {
            return Err(NetError::InvalidUrl(format!(
                "proxy URL '{}' must start with http://, socks5://, or socks5h://",
                trimmed
            )));
        };
        let scheme = scheme_raw.to_ascii_lowercase();
        let (kind, default_port) = match scheme.as_str() {
            "http" => (ProxyKind::Http, 8080u16),
            "socks5" | "socks5h" => (ProxyKind::Socks5, 1080u16),
            "https" => {
                return Err(NetError::InvalidUrl(
                    "https:// proxy URLs are not supported; use http:// or socks5://".into(),
                ));
            }
            other => {
                return Err(NetError::InvalidUrl(format!(
                    "unsupported proxy scheme '{}' (expected http://, socks5://, or socks5h://)",
                    other
                )));
            }
        };

        // Ignore an optional trailing path/query (e.g. `http://host:8080/`).
        let authority_and_path = rest.split('/').next().unwrap_or("");
        let authority = authority_and_path
            .split('?')
            .next()
            .unwrap_or(authority_and_path);
        if authority.is_empty() {
            return Err(NetError::InvalidUrl(format!(
                "proxy URL '{}' is missing a host",
                trimmed
            )));
        }

        let (userinfo, host_port) = match authority.rfind('@') {
            Some(idx) => (Some(&authority[..idx]), &authority[idx + 1..]),
            None => (None, authority),
        };
        let (username, password) = match userinfo {
            Some(info) if !info.is_empty() => match info.split_once(':') {
                Some((u, p)) => (
                    Some(percent_decode(u)),
                    Some(percent_decode(p)),
                ),
                None => (Some(percent_decode(info)), None),
            },
            _ => (None, None),
        };

        if host_port.is_empty() {
            return Err(NetError::InvalidUrl(format!(
                "proxy URL '{}' is missing a host",
                trimmed
            )));
        }

        let (host, port) = if let Some(after_bracket) = host_port.strip_prefix('[') {
            let Some(close) = after_bracket.find(']') else {
                return Err(NetError::InvalidUrl(format!(
                    "unclosed IPv6 bracket in proxy URL '{}'",
                    trimmed
                )));
            };
            let ipv6 = &after_bracket[..close];
            if ipv6.parse::<Ipv6Addr>().is_err() {
                return Err(NetError::InvalidUrl(format!(
                    "invalid IPv6 proxy host '{}'",
                    ipv6
                )));
            }
            let remainder = &after_bracket[close + 1..];
            let port = if remainder.is_empty() {
                default_port
            } else if let Some(p) = remainder.strip_prefix(':') {
                parse_proxy_port(p, trimmed)?
            } else {
                return Err(NetError::InvalidUrl(format!(
                    "unexpected characters after IPv6 proxy host in '{}'",
                    trimmed
                )));
            };
            (ipv6.to_ascii_lowercase(), port)
        } else if let Some((h, p)) = host_port.rsplit_once(':') {
            if h.is_empty() || h.contains(':') {
                return Err(NetError::InvalidUrl(format!(
                    "invalid proxy host in '{}' (bracket IPv6 literals)",
                    trimmed
                )));
            }
            let port = if p.is_empty() {
                default_port
            } else {
                parse_proxy_port(p, trimmed)?
            };
            (h.to_ascii_lowercase(), port)
        } else {
            (host_port.to_ascii_lowercase(), default_port)
        };

        if host.is_empty()
            || host
                .bytes()
                .any(|b| b <= 0x20 || b == b'\\' || b == b'/' || b == b'?' || b == b'#')
        {
            return Err(NetError::InvalidUrl(format!(
                "invalid proxy host '{}'",
                host
            )));
        }

        Ok(Self {
            kind,
            host,
            port,
            username,
            password,
        })
    }

    /// `host:port` with IPv6 literals bracketed.
    pub fn host_port(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Proxy URL with credentials included (used for solver task payloads).
    pub fn proxy_url_with_auth(&self) -> String {
        let scheme = match self.kind {
            ProxyKind::Http => "http",
            ProxyKind::Socks5 => "socks5",
        };
        match &self.username {
            Some(user) => {
                let pass = self.password.as_deref().unwrap_or("");
                format!(
                    "{}://{}:{}@{}",
                    scheme,
                    percent_encode_proxy(user),
                    percent_encode_proxy(pass),
                    self.host_port()
                )
            }
            None => format!("{}://{}", scheme, self.host_port()),
        }
    }

    /// Stable key used to partition pooled proxy tunnels.
    pub fn pool_key(&self) -> String {
        format!(
            "{}://{}@{}",
            self.kind.as_str(),
            self.username.as_deref().unwrap_or(""),
            self.host_port()
        )
    }

    /// `user:pass@host:port` (or `host:port`) expected by 2Captcha's `proxy` field.
    pub fn host_port_with_auth(&self) -> String {
        match &self.username {
            Some(user) => {
                let pass = self.password.as_deref().unwrap_or("");
                format!("{}:{}@{}", user, pass, self.host_port())
            }
            None => self.host_port(),
        }
    }
}

impl fmt::Display for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print credentials in logs/errors.
        write!(f, "{}://{}", self.kind.as_str(), self.host_port())
    }
}

fn parse_proxy_port(raw: &str, full: &str) -> Result<u16> {
    let port: u16 = raw
        .trim()
        .parse()
        .map_err(|_| NetError::InvalidUrl(format!("invalid proxy port '{}' in '{}'", raw, full)))?;
    if port == 0 {
        return Err(NetError::InvalidUrl(format!(
            "proxy port must be between 1 and 65535 in '{}'",
            full
        )));
    }
    Ok(port)
}

fn percent_encode_proxy(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn resolve_and_connect(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let target = format!(
        "{}:{}",
        if host.contains(':') {
            format!("[{}]", host)
        } else {
            host.to_string()
        },
        port
    );
    let addrs: Vec<SocketAddr> = target
        .to_socket_addrs()
        .map_err(|e| {
            NetError::Io(io::Error::new(
                e.kind(),
                format!("proxy DNS resolve '{}': {}", target, e),
            ))
        })?
        .collect();
    if addrs.is_empty() {
        return Err(NetError::Proxy(format!(
            "no addresses resolved for proxy '{}'",
            target
        )));
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => {
                let _ = s.set_read_timeout(Some(timeout));
                let _ = s.set_write_timeout(Some(timeout));
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(NetError::Proxy(format!(
        "connect to proxy {}:{} failed: {}",
        host,
        port,
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "connection failed".to_string())
    )))
}

/// Establish a TCP tunnel through `proxy` to `target_host:target_port`.
/// The returned stream can then be wrapped with TLS for HTTPS destinations.
pub fn connect_tunnel(
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    let mut stream = resolve_and_connect(&proxy.host, proxy.port, timeout)?;
    match proxy.kind {
        ProxyKind::Http => http_connect_handshake(&mut stream, proxy, target_host, target_port)?,
        ProxyKind::Socks5 => socks5_handshake(&mut stream, proxy, target_host, target_port)?,
    }
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    Ok(stream)
}

fn format_authority(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{}]:{}", host, port)
    } else {
        format!("{}:{}", host, port)
    }
}

fn http_connect_handshake(
    stream: &mut TcpStream,
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<()> {
    let authority = format_authority(target_host, target_port);
    let mut req = format!(
        "CONNECT {} HTTP/1.1\r\nHost: {}\r\nProxy-Connection: keep-alive\r\n",
        authority, authority
    );
    if let Some(user) = &proxy.username {
        let pass = proxy.password.as_deref().unwrap_or("");
        let creds = base64_encode(format!("{}:{}", user, pass).as_bytes());
        req.push_str(&format!("Proxy-Authorization: Basic {}\r\n", creds));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    let mut buf = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(0) => {
                return Err(NetError::Proxy(
                    "HTTP proxy closed connection during CONNECT handshake".into(),
                ));
            }
            Ok(_) => {
                buf.push(byte[0]);
                if buf.len() > 64 * 1024 {
                    return Err(NetError::Proxy(
                        "HTTP proxy CONNECT response headers exceeded 64 KB".into(),
                    ));
                }
                if buf.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(NetError::Proxy(format!("HTTP proxy read failed: {}", e))),
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let status_line = text.lines().next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let _version = parts.next().unwrap_or("");
    let code = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            NetError::Proxy(format!(
                "HTTP proxy returned malformed CONNECT response: {}",
                status_line.trim()
            ))
        })?;
    if !(200..300).contains(&code) {
        return Err(NetError::Proxy(format!(
            "HTTP proxy CONNECT to {} failed with status {}",
            authority,
            code
        )));
    }
    Ok(())
}

fn socks5_handshake(
    stream: &mut TcpStream,
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<()> {
    let has_auth = proxy.username.is_some();
    let greeting: Vec<u8> = if has_auth {
        vec![0x05, 0x02, 0x00, 0x02]
    } else {
        vec![0x05, 0x01, 0x00]
    };
    stream.write_all(&greeting)?;
    stream.flush()?;
    let mut sel = [0u8; 2];
    stream.read_exact(&mut sel)?;
    if sel[0] != 0x05 {
        return Err(NetError::Proxy(format!(
            "SOCKS5 proxy returned invalid version {}",
            sel[0]
        )));
    }
    match sel[1] {
        0x00 => {}
        0x02 => {
            let Some(user) = &proxy.username else {
                return Err(NetError::Proxy(
                    "SOCKS5 proxy requested username/password auth but no credentials were configured"
                        .into(),
                ));
            };
            let pass = proxy.password.as_deref().unwrap_or("");
            if user.len() > 255 || pass.len() > 255 {
                return Err(NetError::Proxy(
                    "SOCKS5 username/password must be at most 255 bytes".into(),
                ));
            }
            let mut auth = Vec::with_capacity(3 + user.len() + pass.len());
            auth.push(0x01);
            auth.push(user.len() as u8);
            auth.extend_from_slice(user.as_bytes());
            auth.push(pass.len() as u8);
            auth.extend_from_slice(pass.as_bytes());
            stream.write_all(&auth)?;
            stream.flush()?;
            let mut resp = [0u8; 2];
            stream.read_exact(&mut resp)?;
            if resp[0] != 0x01 || resp[1] != 0x00 {
                return Err(NetError::Proxy(format!(
                    "SOCKS5 authentication failed (status {})",
                    resp[1]
                )));
            }
        }
        0xff => {
            return Err(NetError::Proxy(
                "SOCKS5 proxy rejected all offered authentication methods".into(),
            ));
        }
        other => {
            return Err(NetError::Proxy(format!(
                "SOCKS5 proxy selected unsupported authentication method {:#x}",
                other
            )));
        }
    }

    // CONNECT request. Both socks5:// and socks5h:// send the destination hostname to
    // the proxy when it is not an IP literal (remote DNS resolution).
    let mut req = Vec::with_capacity(32 + target_host.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00]);
    if let Ok(v4) = target_host.parse::<Ipv4Addr>() {
        req.push(0x01);
        req.extend_from_slice(&v4.octets());
    } else if let Ok(v6) = target_host.parse::<Ipv6Addr>() {
        req.push(0x04);
        req.extend_from_slice(&v6.octets());
    } else {
        if target_host.is_empty() || target_host.len() > 255 {
            return Err(NetError::Proxy(
                "SOCKS5 destination hostname must be 1..=255 bytes".into(),
            ));
        }
        req.push(0x03);
        req.push(target_host.len() as u8);
        req.extend_from_slice(target_host.as_bytes());
    }
    req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&req)?;
    stream.flush()?;

    let mut head = [0u8; 4];
    stream.read_exact(&mut head)?;
    if head[0] != 0x05 {
        return Err(NetError::Proxy(format!(
            "SOCKS5 proxy returned invalid reply version {}",
            head[0]
        )));
    }
    if head[1] != 0x00 {
        let reason = match head[1] {
            0x01 => "general failure",
            0x02 => "connection not allowed by ruleset",
            0x03 => "network unreachable",
            0x04 => "host unreachable",
            0x05 => "connection refused",
            0x06 => "TTL expired",
            0x07 => "command not supported",
            0x08 => "address type not supported",
            _ => "unknown error",
        };
        return Err(NetError::Proxy(format!(
            "SOCKS5 CONNECT to {} failed: {} ({:#x})",
            format_authority(target_host, target_port),
            reason,
            head[1]
        )));
    }
    match head[3] {
        0x01 => {
            let mut skip = [0u8; 4 + 2];
            stream.read_exact(&mut skip)?;
        }
        0x04 => {
            let mut skip = [0u8; 16 + 2];
            stream.read_exact(&mut skip)?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len)?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut skip)?;
        }
        other => {
            return Err(NetError::Proxy(format!(
                "SOCKS5 proxy returned unsupported address type {:#x}",
                other
            )));
        }
    }
    Ok(())
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}
