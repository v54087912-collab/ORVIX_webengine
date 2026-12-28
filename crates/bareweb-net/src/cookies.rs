use std::time::{SystemTime, UNIX_EPOCH};

use crate::url::{same_site, Url};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
    None,
}

#[derive(Debug, Clone)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub expires_unix: Option<i64>,
    pub same_site: SameSite,
}

/// Strictly in-memory, per-session cookie jar. Never writes to disk.
#[derive(Debug, Default, Clone)]
pub struct CookieJar {
    cookies: Vec<Cookie>,
}

impl CookieJar {
    pub fn new() -> Self {
        Self {
            cookies: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.cookies.clear();
    }

    pub fn len(&self) -> usize {
        self.cookies.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    /// Process a single `Set-Cookie` header value.
    /// Returns `true` if accepted (or deleted), `false` if rejected (e.g. third-party or invalid domain).
    pub fn set_cookie(
        &mut self,
        header_value: &str,
        request_url: &Url,
        top_level_host: &str,
        block_third_party: bool,
    ) -> bool {
        let now = current_unix_secs();
        self.set_cookie_at(
            header_value,
            request_url,
            top_level_host,
            block_third_party,
            now,
        )
    }

    pub fn set_cookie_at(
        &mut self,
        header_value: &str,
        request_url: &Url,
        top_level_host: &str,
        block_third_party: bool,
        now_unix: i64,
    ) -> bool {
        if block_third_party && !top_level_host.is_empty() && !same_site(&request_url.host, top_level_host) {
            return false;
        }

        let mut parts = header_value.split(';');
        let Some(name_value) = parts.next() else {
            return false;
        };
        let Some(eq_pos) = name_value.find('=') else {
            return false;
        };
        let name = name_value[..eq_pos].trim().to_string();
        let value = name_value[eq_pos + 1..].trim().to_string();
        if name.is_empty() {
            return false;
        }

        let req_host = request_url.host.to_ascii_lowercase();
        let mut domain = req_host.clone();
        let mut host_only = true;
        let mut path = default_path(&request_url.path);
        let mut secure = false;
        let mut http_only = false;
        let mut expires_unix: Option<i64> = None;
        let mut max_age: Option<i64> = None;
        let mut same_site_attr = SameSite::Lax;

        for raw_attr in parts {
            let attr = raw_attr.trim();
            if attr.is_empty() {
                continue;
            }
            let (k, v) = match attr.find('=') {
                Some(idx) => (attr[..idx].trim(), Some(attr[idx + 1..].trim())),
                None => (attr, None),
            };
            match k.to_ascii_lowercase().as_str() {
                "domain" => {
                    if let Some(d) = v {
                        let norm = d.trim_start_matches('.').to_ascii_lowercase();
                        if !norm.is_empty() {
                            if !domain_matches_host(&req_host, &norm) {
                                return false;
                            }
                            domain = norm;
                            host_only = false;
                        }
                    }
                }
                "path" => {
                    if let Some(p) = v {
                        if p.starts_with('/') {
                            path = p.to_string();
                        }
                    }
                }
                "secure" => secure = true,
                "httponly" => http_only = true,
                "max-age" => {
                    if let Some(m) = v {
                        if let Ok(secs) = m.parse::<i64>() {
                            max_age = Some(secs);
                        }
                    }
                }
                "expires" => {
                    if let Some(e) = v {
                        expires_unix = parse_http_date(e);
                    }
                }
                "samesite" => {
                    if let Some(s) = v {
                        same_site_attr = match s.to_ascii_lowercase().as_str() {
                            "strict" => SameSite::Strict,
                            "none" => SameSite::None,
                            _ => SameSite::Lax,
                        };
                    }
                }
                _ => {}
            }
        }

        // `Max-Age` takes precedence over `Expires` per RFC 6265.
        let final_expires = match max_age {
            Some(secs) if secs <= 0 => Some(now_unix - 1),
            Some(secs) => Some(now_unix.saturating_add(secs)),
            None => expires_unix,
        };

        // Remove any matching existing cookie.
        self.cookies
            .retain(|c| !(c.name == name && c.domain == domain && c.path == path));

        if let Some(exp) = final_expires {
            if exp <= now_unix {
                return true;
            }
        }

        // Bound total cookies to keep memory footprint tiny.
        if self.cookies.len() >= 1024 {
            self.cookies.remove(0);
        }

        self.cookies.push(Cookie {
            name,
            value,
            domain,
            host_only,
            path,
            secure,
            http_only,
            expires_unix: final_expires,
            same_site: same_site_attr,
        });
        true
    }

    /// Build the `Cookie` request header for `url`, or `None` if no cookies match.
    pub fn cookie_header_for(
        &mut self,
        url: &Url,
        top_level_host: &str,
        is_top_level_nav: bool,
        block_third_party: bool,
    ) -> Option<String> {
        let now = current_unix_secs();
        self.cookie_header_for_at(url, top_level_host, is_top_level_nav, block_third_party, now)
    }

    pub fn cookie_header_for_at(
        &mut self,
        url: &Url,
        top_level_host: &str,
        is_top_level_nav: bool,
        block_third_party: bool,
        now_unix: i64,
    ) -> Option<String> {
        self.cookies
            .retain(|c| c.expires_unix.map(|e| e > now_unix).unwrap_or(true));

        let is_same_site =
            top_level_host.is_empty() || same_site(&url.host, top_level_host);
        if block_third_party && !is_same_site {
            return None;
        }

        let is_https = url.scheme == "https";
        let host = url.host.to_ascii_lowercase();
        let req_path = &url.path;

        let mut matching: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| {
                if c.secure && !is_https {
                    return false;
                }
                if c.host_only {
                    if c.domain != host {
                        return false;
                    }
                } else if !domain_matches_host(&host, &c.domain) {
                    return false;
                }
                if !path_matches(req_path, &c.path) {
                    return false;
                }
                if !is_same_site {
                    match c.same_site {
                        SameSite::Strict => return false,
                        SameSite::Lax if !is_top_level_nav => return false,
                        _ => {}
                    }
                }
                true
            })
            .collect();

        if matching.is_empty() {
            return None;
        }

        // Longer path first per RFC 6265.
        matching.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        let header = matching
            .into_iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ");
        Some(header)
    }

    pub fn cookies(&self) -> &[Cookie] {
        &self.cookies
    }
}

fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn default_path(request_path: &str) -> String {
    if request_path.is_empty() || !request_path.starts_with('/') {
        return "/".to_string();
    }
    match request_path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => request_path[..idx].to_string(),
    }
}

fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path {
        return true;
    }
    if request_path.starts_with(cookie_path) {
        if cookie_path.ends_with('/') {
            return true;
        }
        return request_path.as_bytes().get(cookie_path.len()) == Some(&b'/');
    }
    false
}

fn domain_matches_host(host: &str, domain: &str) -> bool {
    if host == domain {
        return true;
    }
    if host.len() > domain.len() && host.ends_with(domain) {
        return host.as_bytes()[host.len() - domain.len() - 1] == b'.';
    }
    false
}

/// Minimal HTTP-date parser supporting IMF-fixdate (`Wed, 21 Oct 2015 07:28:00 GMT`)
/// and RFC 850 / asctime variants.
fn parse_http_date(s: &str) -> Option<i64> {
    let cleaned = s.trim();
    let tokens: Vec<&str> = cleaned
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '-')
        .filter(|t| !t.is_empty())
        .collect();
    // IMF-fixdate: [Weekday, day, Mon, year, HH:MM:SS, GMT]
    if tokens.len() >= 5 {
        let day = tokens.iter().find_map(|t| {
            let v = t.parse::<u32>().ok()?;
            if (1..=31).contains(&v) && t.len() <= 2 {
                Some(v)
            } else {
                None
            }
        })?;
        let month = tokens.iter().find_map(|t| parse_month(t))?;
        let year = tokens.iter().find_map(|t| {
            let v = t.parse::<i64>().ok()?;
            if (1970..=9999).contains(&v) && t.len() == 4 {
                Some(v)
            } else {
                None
            }
        })?;
        let time_tok = tokens.iter().find(|t| t.contains(':'))?;
        let hms: Vec<&str> = time_tok.split(':').collect();
        if hms.len() != 3 {
            return None;
        }
        let hour = hms[0].parse::<i64>().ok()?;
        let min = hms[1].parse::<i64>().ok()?;
        let sec = hms[2].parse::<i64>().ok()?;
        if hour > 23 || min > 59 || sec > 60 {
            return None;
        }
        let days = days_from_civil(year, month, day as i64);
        return Some(days * 86400 + hour * 3600 + min * 60 + sec);
    }
    None
}

fn parse_month(s: &str) -> Option<i64> {
    match s.to_ascii_lowercase().as_str() {
        "jan" | "january" => Some(1),
        "feb" | "february" => Some(2),
        "mar" | "march" => Some(3),
        "apr" | "april" => Some(4),
        "may" => Some(5),
        "jun" | "june" => Some(6),
        "jul" | "july" => Some(7),
        "aug" | "august" => Some(8),
        "sep" | "september" => Some(9),
        "oct" | "october" => Some(10),
        "nov" | "november" => Some(11),
        "dec" | "december" => Some(12),
        _ => None,
    }
}

/// Howard Hinnant's civil-from-days inverse: days since 1970-01-01.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m_adj = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * m_adj + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
