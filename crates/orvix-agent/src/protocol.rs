//! AI-agent automation protocol: JSON-RPC/cmd dispatcher, stdio loop, and loopback HTTP server.

use std::io::{self, BufRead, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
use std::time::{Duration, Instant};

use orvix_dom::{chunk_markdown, truncate_to_chars};
use orvix_js::JsError;

use crate::json::{parse_json, stringify, JsonValue};
use crate::session::{read_rss_kb, AgentError, BrowserSession, SessionConfig};

/// Maximum HTTP request body size accepted by the control server (1 MiB).
pub const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
/// Maximum HTTP header size accepted by the control server (64 KiB).
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;

/// Returns true if the request represents a `quit` command.
pub fn is_quit_request(req: &JsonValue) -> bool {
    extract_method(req)
        .map(|m| m.eq_ignore_ascii_case("quit"))
        .unwrap_or(false)
}

fn extract_method(req: &JsonValue) -> Option<&str> {
    req.get_str("method").or_else(|| req.get_str("cmd"))
}

fn make_ok(id: Option<JsonValue>, result: JsonValue) -> JsonValue {
    let mut entries = Vec::with_capacity(3);
    if let Some(id_val) = id {
        entries.push(("id".to_string(), id_val));
    }
    entries.push(("ok".to_string(), JsonValue::Bool(true)));
    entries.push(("result".to_string(), result));
    JsonValue::Object(entries)
}

fn make_err(id: Option<JsonValue>, code: &str, message: impl Into<String>) -> JsonValue {
    let mut entries = Vec::with_capacity(3);
    if let Some(id_val) = id {
        entries.push(("id".to_string(), id_val));
    }
    entries.push(("ok".to_string(), JsonValue::Bool(false)));
    entries.push((
        "error".to_string(),
        JsonValue::object(vec![
            ("code", JsonValue::string(code)),
            ("message", JsonValue::string(message)),
        ]),
    ));
    JsonValue::Object(entries)
}

fn error_code(err: &AgentError) -> &'static str {
    match err {
        AgentError::Net(_) => "network_error",
        AgentError::Js(JsError::Disabled) => "js_disabled",
        AgentError::Js(JsError::Timeout) => "js_timeout",
        AgentError::Js(JsError::MemoryLimit) => "js_memory_limit",
        AgentError::Js(JsError::ScriptBlocked(_)) => "js_script_blocked",
        AgentError::Js(_) => "js_error",
        AgentError::Io(_) => "io_error",
        AgentError::NoDocument => "no_document",
        AgentError::InvalidRef(_) => "invalid_ref",
        AgentError::NotFound(_) => "not_found",
        AgentError::NoForm(_) => "no_form",
        AgentError::InvalidHistory(_) => "invalid_history",
        AgentError::InvalidInput(_) => "invalid_input",
        AgentError::UnsupportedFormat(_) => "unsupported_format",
        AgentError::RefusedBind(_) => "refused_bind",
        AgentError::HttpRejected { .. } => "http_rejected",
    }
}

/// Dispatch a single JSON-RPC (`method` + `params`) or simple (`cmd` + inline args) request.
pub fn handle_request(session: &mut BrowserSession, req: &JsonValue) -> JsonValue {
    let id = req.get("id").cloned();
    let Some(method) = extract_method(req) else {
        return make_err(id, "invalid_request", "missing 'method' or 'cmd' string");
    };
    let params = match req.get("params") {
        Some(p) if matches!(p, JsonValue::Object(_)) => p,
        _ => req,
    };

    let outcome: Result<JsonValue, AgentError> = match method {
        "navigate" => match params.get_str("url") {
            Some(url) => {
                let js_mem_mb = params.get_usize("js_mem_mb").filter(|&v| v > 0);
                let js_mem_max_mb = params.get_usize("js_mem_max_mb").filter(|&v| v > 0);
                let js_timeout_ms = params.get_u64("js_timeout_ms").filter(|&v| v > 0);
                let wait_for_selector = params
                    .get_str("wait_for_selector")
                    .filter(|s| !s.trim().is_empty());
                let wait_for_text = params
                    .get_str("wait_for_text")
                    .filter(|s| !s.is_empty());
                let wait_until = params.get_str("wait_until").unwrap_or("load");
                let wait_timeout_ms = params
                    .get_u64("wait_timeout_ms")
                    .filter(|&v| v > 0)
                    .unwrap_or_else(|| js_timeout_ms.unwrap_or_else(|| session.configured_js_timeout_ms()));

                let has_override =
                    js_mem_mb.is_some() || js_mem_max_mb.is_some() || js_timeout_ms.is_some();
                let nav_res = if has_override {
                    session.navigate_with_overrides(url, js_mem_mb, js_mem_max_mb, js_timeout_ms)
                } else {
                    session.navigate(url).map(|_| ())
                };

                match nav_res {
                    Ok(_) => {
                        let (wait_satisfied, waited_ms) = session.wait_for_condition(
                            wait_until,
                            wait_for_selector,
                            wait_for_text,
                            wait_timeout_ms,
                        );
                        let auto_captcha = params.get_bool("auto_captcha") == Some(true)
                            || session.auto_captcha_enabled();
                        if auto_captcha {
                            session.auto_solve_captcha_if_needed(true);
                        }
                        let (url_s, title, elem_count) = match session.snapshot.as_ref() {
                            Some(snap) => (
                                snap.url.clone(),
                                snap.title.clone(),
                                snap.elements.len(),
                            ),
                            None => (session.current_url.clone(), String::new(), 0),
                        };
                        let (rendered, mut warnings, js_error) = session.navigation_warnings();
                        if !wait_satisfied {
                            warnings.push("wait_condition_timeout".to_string());
                        }
                        let stats = session.stats();
                        let mut fields = vec![
                            ("url", JsonValue::string(url_s)),
                            ("title", JsonValue::string(title)),
                            ("status", JsonValue::Number(session.current_status as f64)),
                            ("is_tls", JsonValue::Bool(session.is_tls)),
                            ("elements_count", JsonValue::Number(elem_count as f64)),
                            ("rendered", JsonValue::Bool(rendered)),
                            ("wait_satisfied", JsonValue::Bool(wait_satisfied)),
                            ("waited_ms", JsonValue::Number(waited_ms as f64)),
                            (
                                "js_scripts_run",
                                JsonValue::Number(stats.js_scripts_run as f64),
                            ),
                            (
                                "js_scripts_failed",
                                JsonValue::Number(stats.js_scripts_failed as f64),
                            ),
                            (
                                "js_memory_used_bytes",
                                JsonValue::Number(stats.js_memory_used_bytes as f64),
                            ),
                            (
                                "js_memory_limit_mb",
                                JsonValue::Number(stats.js_memory_limit_mb as f64),
                            ),
                            (
                                "js_memory_escalated",
                                JsonValue::Bool(stats.js_memory_escalated),
                            ),
                            (
                                "js_error",
                                js_error
                                    .as_deref()
                                    .map(JsonValue::string)
                                    .unwrap_or(JsonValue::Null),
                            ),
                            (
                                "warnings",
                                JsonValue::Array(
                                    warnings.into_iter().map(JsonValue::string).collect(),
                                ),
                            ),
                        ];
                        let captcha_detected = session.detect_captcha();
                        fields.push((
                            "captcha_detected",
                            JsonValue::Bool(captcha_detected.is_some()),
                        ));
                        fields.push((
                            "captcha",
                            captcha_detected
                                .map(|d| d.to_json())
                                .unwrap_or(JsonValue::Null),
                        ));
                        fields.push((
                            "captcha_result",
                            session
                                .last_captcha_result
                                .clone()
                                .unwrap_or(JsonValue::Null),
                        ));
                        fields.push((
                            "captcha_error",
                            session
                                .last_captcha_error
                                .as_deref()
                                .map(JsonValue::string)
                                .unwrap_or(JsonValue::Null),
                        ));
                        if !rendered {
                            fields.push(("fallback_data", session.structured_data_json()));
                        }
                        Ok(JsonValue::object(fields))
                    }
                    Err(e) => Err(e),
                }
            }
            None => Err(AgentError::InvalidInput("missing 'url' parameter".into())),
        },
        "back" => match session.back() {
            Ok(snap) => {
                let url_s = snap.url.clone();
                let title = snap.title.clone();
                Ok(JsonValue::object(vec![
                    ("url", JsonValue::string(url_s)),
                    ("title", JsonValue::string(title)),
                    ("status", JsonValue::Number(session.current_status as f64)),
                ]))
            }
            Err(e) => Err(e),
        },
        "forward" => match session.forward() {
            Ok(snap) => {
                let url_s = snap.url.clone();
                let title = snap.title.clone();
                Ok(JsonValue::object(vec![
                    ("url", JsonValue::string(url_s)),
                    ("title", JsonValue::string(title)),
                    ("status", JsonValue::Number(session.current_status as f64)),
                ]))
            }
            Err(e) => Err(e),
        },
        "reload" => match session.reload() {
            Ok(snap) => {
                let url_s = snap.url.clone();
                let title = snap.title.clone();
                Ok(JsonValue::object(vec![
                    ("url", JsonValue::string(url_s)),
                    ("title", JsonValue::string(title)),
                    ("status", JsonValue::Number(session.current_status as f64)),
                ]))
            }
            Err(e) => Err(e),
        },
        "snapshot" => {
            let format = params.get_str("format").unwrap_or("json");
            match format.to_ascii_lowercase().as_str() {
                "json" => {
                    if session.snapshot.is_none() {
                        Err(AgentError::NoDocument)
                    } else {
                        Ok(session.snapshot_json())
                    }
                }
                other => session.format_snapshot(other).map(|content| {
                    JsonValue::object(vec![
                        ("format", JsonValue::string(other)),
                        ("url", JsonValue::string(&session.current_url)),
                        ("content", JsonValue::string(content)),
                    ])
                }),
            }
        }
        "click" => {
            let action = if let Some(ref_id) = params.get_usize("ref") {
                session.click_ref(ref_id)
            } else if let Some(sel) = params.get_str("selector") {
                session.click_selector(sel)
            } else if let Some(text) = params.get_str("text") {
                session.click_text(text)
            } else {
                Err(AgentError::InvalidInput(
                    "click requires 'ref', 'selector', or 'text'".into(),
                ))
            };
            action.map(|msg| {
                JsonValue::object(vec![
                    ("message", JsonValue::string(msg)),
                    ("url", JsonValue::string(&session.current_url)),
                    ("status", JsonValue::Number(session.current_status as f64)),
                ])
            })
        }
        "fill" => {
            let Some(value) = params.get_str("value") else {
                return make_err(id, "invalid_input", "fill requires 'value' string");
            };
            let action = if let Some(ref_id) = params.get_usize("ref") {
                session.fill_ref(ref_id, value)
            } else if let Some(sel) = params.get_str("selector") {
                session.fill_selector(sel, value)
            } else {
                Err(AgentError::InvalidInput(
                    "fill requires 'ref' or 'selector'".into(),
                ))
            };
            action.map(|msg| {
                JsonValue::object(vec![
                    ("message", JsonValue::string(msg)),
                    ("url", JsonValue::string(&session.current_url)),
                ])
            })
        }
        "submit" => {
            let action = if let Some(ref_id) = params.get_usize("ref") {
                session.submit_ref(ref_id)
            } else if let Some(sel) = params.get_str("selector") {
                session.submit_selector(sel)
            } else {
                Err(AgentError::InvalidInput(
                    "submit requires 'ref' or 'selector'".into(),
                ))
            };
            match action {
                Ok(snap) => {
                    let url_s = snap.url.clone();
                    let title = snap.title.clone();
                    Ok(JsonValue::object(vec![
                        ("url", JsonValue::string(url_s)),
                        ("title", JsonValue::string(title)),
                        ("status", JsonValue::Number(session.current_status as f64)),
                        ("ok", JsonValue::Bool(session.current_status < 400)),
                    ]))
                }
                Err(e) => Err(e),
            }
        }
        "extract_links" => {
            if session.snapshot.is_none() {
                Err(AgentError::NoDocument)
            } else {
                Ok(JsonValue::object(vec![
                    ("url", JsonValue::string(&session.current_url)),
                    ("links", session.links_json()),
                ]))
            }
        }
        "extract_text" => {
            if session.snapshot.is_none() {
                Err(AgentError::NoDocument)
            } else {
                Ok(JsonValue::object(vec![
                    ("url", JsonValue::string(&session.current_url)),
                    ("text", JsonValue::string(session.text())),
                ]))
            }
        }
        "extract_data" => {
            let Some(snap) = session.snapshot.as_ref() else {
                return make_err(id, "no_document", "no document loaded");
            };
            let mut markdown = snap.markdown.clone();
            if let Some(max_chars) = params.get_usize("max_chars").filter(|&n| n > 0) {
                markdown = truncate_to_chars(&markdown, max_chars);
            }
            let (rendered, warnings, js_error) = session.navigation_warnings();
            let mut fields = vec![
                ("url", JsonValue::string(&session.current_url)),
                ("title", JsonValue::string(&snap.title)),
                ("status", JsonValue::Number(session.current_status as f64)),
                ("rendered", JsonValue::Bool(rendered)),
                ("meta", session.structured_data_json()),
                ("markdown", JsonValue::string(&markdown)),
                ("links", session.links_json()),
                (
                    "js_error",
                    js_error
                        .as_deref()
                        .map(JsonValue::string)
                        .unwrap_or(JsonValue::Null),
                ),
                (
                    "warnings",
                    JsonValue::Array(warnings.into_iter().map(JsonValue::string).collect()),
                ),
            ];
            if let Some(chunk_size) = params.get_usize("chunk").filter(|&n| n > 0) {
                let chunks = chunk_markdown(&markdown, chunk_size)
                    .into_iter()
                    .map(JsonValue::string)
                    .collect();
                fields.push(("chunks", JsonValue::Array(chunks)));
            }
            Ok(JsonValue::object(fields))
        }
        "set_viewport" => {
            let width = params.get_u64("width").and_then(|v| u32::try_from(v).ok());
            let height = params.get_u64("height").and_then(|v| u32::try_from(v).ok());
            match (width, height) {
                (Some(w), Some(h)) => session.set_viewport(w, h).map(|_| {
                    JsonValue::object(vec![
                        ("width", JsonValue::Number(w as f64)),
                        ("height", JsonValue::Number(h as f64)),
                    ])
                }),
                _ => Err(AgentError::InvalidInput(
                    "set_viewport requires positive integer 'width' and 'height'".into(),
                )),
            }
        }
        "screenshot" => match params.get_str("path") {
            Some(path) => {
                let with_chrome = params.get_bool("chrome").unwrap_or(false);
                session
                    .render_screenshot_with_chrome(path, with_chrome)
                    .map(|bytes| {
                        JsonValue::object(vec![
                            ("path", JsonValue::string(path)),
                            ("bytes", JsonValue::Number(bytes as f64)),
                        ])
                    })
            }
            None => Err(AgentError::InvalidInput(
                "screenshot requires 'path' string".into(),
            )),
        },
        "eval" => match params.get_str("code").or_else(|| params.get_str("expression")) {
            Some(code) => session.eval_js(code).map(|val| {
                JsonValue::object(vec![("result", JsonValue::string(val))])
            }),
            None => Err(AgentError::InvalidInput(
                "eval requires 'code' or 'expression' string".into(),
            )),
        },
        "console" => {
            let clear = params.get_bool("clear").unwrap_or(false);
            let logs = session.console_logs();
            if clear {
                session.clear_console();
            }
            Ok(JsonValue::object(vec![(
                "logs",
                JsonValue::Array(logs.iter().map(JsonValue::string).collect()),
            )]))
        }
        "wait_timers" => {
            let ms = params.get_u64("ms").unwrap_or(100).min(2000);
            session.wait_timers(ms).map(|fired| {
                JsonValue::object(vec![
                    ("fired", JsonValue::Number(fired as f64)),
                    ("pending", JsonValue::Bool(session.has_pending_timers())),
                ])
            })
        }
        "stats" => Ok(session.stats().to_json()),
        "cookies_clear" => {
            session.clear_cookies();
            Ok(JsonValue::object(vec![(
                "cleared",
                JsonValue::Bool(true),
            )]))
        }
        "solve_captcha" => {
            let kind = params.get_str("kind");
            let sitekey = params.get_str("sitekey");
            let token = params
                .get_str("token")
                .or_else(|| params.get_str("response"));
            session.solve_captcha(kind, sitekey, token)
        }
        "block_domain" => match params.get_str("domain") {
            Some(domain) if !domain.trim().is_empty() => {
                session.add_blocked_domain(domain.trim());
                Ok(JsonValue::object(vec![
                    ("blocked", JsonValue::string(domain.trim())),
                ]))
            }
            _ => Err(AgentError::InvalidInput(
                "block_domain requires non-empty 'domain'".into(),
            )),
        },
        "search" => {
            let query = params
                .get_str("query")
                .map(str::trim)
                .filter(|q| !q.is_empty());
            match query {
                Some(query) => {
                    let limit = params.get_usize("limit").unwrap_or(15).clamp(1, 50);
                    let search_url = params
                        .get_str("search_url")
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    session.search_web(query, limit, search_url).map(|(engine, results)| {
                        let items: Vec<JsonValue> = results
                            .into_iter()
                            .map(|r| {
                                JsonValue::object(vec![
                                    ("title", JsonValue::string(r.title)),
                                    ("url", JsonValue::string(r.url)),
                                    ("snippet", JsonValue::string(r.snippet)),
                                ])
                            })
                            .collect();
                        let count = items.len();
                        JsonValue::object(vec![
                            ("query", JsonValue::string(query)),
                            ("engine", JsonValue::string(engine)),
                            ("count", JsonValue::Number(count as f64)),
                            ("results", JsonValue::Array(items)),
                        ])
                    })
                }
                None => Err(AgentError::InvalidInput(
                    "search requires non-empty 'query'".into(),
                )),
            }
        }
        "help" => Ok(JsonValue::object(vec![(
            "methods",
            JsonValue::Array(
                [
                    "navigate",
                    "back",
                    "forward",
                    "reload",
                    "snapshot",
                    "click",
                    "fill",
                    "submit",
                    "extract_links",
                    "extract_text",
                    "set_viewport",
                    "screenshot",
                    "stats",
                    "eval",
                    "console",
                    "wait_timers",
                    "cookies_clear",
                    "solve_captcha",
                    "block_domain",
                    "search",
                    "help",
                    "quit",
                ]
                .iter()
                .map(|m| JsonValue::string(*m))
                .collect(),
            ),
        )])),
        "quit" => Ok(JsonValue::object(vec![("bye", JsonValue::Bool(true))])),
        other => Err(AgentError::InvalidInput(format!(
            "unknown method '{}'",
            other
        ))),
    };

    match outcome {
        Ok(result) => make_ok(id, result),
        Err(err) => {
            let mut resp = make_err(id, error_code(&err), err.to_string());
            if let AgentError::HttpRejected { status, .. } = err {
                if let Some(JsonValue::Object(entries)) = Some(&mut resp) {
                    entries.push(("status".to_string(), JsonValue::Number(status as f64)));
                    entries.push(("http_ok".to_string(), JsonValue::Bool(false)));
                }
            }
            resp
        }
    }
}

/// Run the JSON-lines automation loop over stdin/stdout.
/// Exits cleanly on EOF or a `quit` command.
pub fn run_stdio_loop(session: &mut BrowserSession) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = io::BufReader::new(stdin.lock());
    let mut writer = io::BufWriter::new(stdout.lock());
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match parse_json(trimmed) {
            Ok(req) => {
                let quit = is_quit_request(&req);
                let resp = handle_request(session, &req);
                writeln!(writer, "{}", stringify(&resp))?;
                writer.flush()?;
                if quit {
                    break;
                }
            }
            Err(err) => {
                let resp = make_err(None, "parse_error", err.to_string());
                writeln!(writer, "{}", stringify(&resp))?;
                writer.flush()?;
            }
        }
    }
    Ok(())
}

/// Returns true if `bind_addr` refers strictly to a loopback interface.
pub fn is_loopback_addr(bind_addr: &str) -> bool {
    if let Ok(sock) = bind_addr.parse::<SocketAddr>() {
        return sock.ip().is_loopback();
    }
    if let Some((host, port_str)) = bind_addr.rsplit_once(':') {
        if port_str.parse::<u16>().is_err() {
            return false;
        }
        let host_clean = host.trim_matches(['[', ']']);
        if host_clean.eq_ignore_ascii_case("localhost") {
            return true;
        }
        if let Ok(ip) = host_clean.parse::<IpAddr>() {
            return ip.is_loopback();
        }
    }
    false
}

/// Run a loopback-only HTTP/1.1 JSON control server for AI agents.
/// Refuses non-loopback bind addresses by default.
pub fn run_http_server(
    session: &mut BrowserSession,
    bind_addr: &str,
    auth_token: Option<String>,
) -> Result<(), AgentError> {
    run_http_server_with_options(session, bind_addr, auth_token, false)
}

/// Run the HTTP/1.1 JSON control server with optional explicit override for non-loopback binding.
pub fn run_http_server_with_options(
    session: &mut BrowserSession,
    bind_addr: &str,
    auth_token: Option<String>,
    allow_non_loopback: bool,
) -> Result<(), AgentError> {
    if !allow_non_loopback && !is_loopback_addr(bind_addr) {
        return Err(AgentError::RefusedBind(format!(
            "'{}' is not a loopback address (only 127.0.0.1, ::1, localhost allowed by default)",
            bind_addr
        )));
    }

    let listener = TcpListener::bind(bind_addr)?;
    for stream_res in listener.incoming() {
        let mut stream = match stream_res {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let should_quit = handle_http_connection(
            session,
            &mut stream,
            auth_token.as_deref(),
            allow_non_loopback,
        );
        if should_quit {
            break;
        }
    }
    Ok(())
}

/// Returns true if a `Host` header value points to a loopback address (`localhost`, `127.0.0.1`, `::1`).
fn is_loopback_host_header(val: &str) -> bool {
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    let host = if trimmed.starts_with('[') {
        match trimmed.find(']') {
            Some(end) => &trimmed[1..end],
            None => return false,
        }
    } else if let Some((h, _port)) = trimmed.rsplit_once(':') {
        h
    } else {
        trimmed
    };
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return true;
    }
    host.parse::<IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

/// Returns true if an `Origin` header value is a loopback HTTP(S) origin.
fn is_loopback_origin_header(val: &str) -> bool {
    let trimmed = val.trim();
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"));
    match rest {
        Some(after_scheme) => {
            let authority = after_scheme
                .split(['/', '?', '#'])
                .next()
                .unwrap_or(after_scheme);
            is_loopback_host_header(authority)
        }
        None => false,
    }
}

/// Handle a single HTTP/1.1 request on `stream`. Returns `true` if the server should shut down.
fn handle_http_connection(
    session: &mut BrowserSession,
    stream: &mut TcpStream,
    auth_token: Option<&str>,
    allow_non_loopback: bool,
) -> bool {
    let parsed = match read_http_request(stream) {
        Ok(r) => r,
        Err((status, reason, msg)) => {
            let body = stringify(&make_err(None, "http_error", msg));
            let _ = write_http_response(stream, status, reason, &body);
            return false;
        }
    };

    if !allow_non_loopback {
        if let Some((_, host_val)) = parsed
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("host"))
        {
            if !is_loopback_host_header(host_val) {
                let body = stringify(&make_err(
                    None,
                    "forbidden_host",
                    "non-loopback Host header rejected",
                ));
                let _ = write_http_response(stream, 403, "Forbidden", &body);
                return false;
            }
        }
        if let Some((_, origin_val)) = parsed
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("origin"))
        {
            if !is_loopback_origin_header(origin_val) {
                let body = stringify(&make_err(
                    None,
                    "forbidden_origin",
                    "non-loopback Origin header rejected",
                ));
                let _ = write_http_response(stream, 403, "Forbidden", &body);
                return false;
            }
        }
    }

    let (path, query) = match parsed.target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (parsed.target.as_str(), ""),
    };

    // Unauthenticated health probe (leaks no browsing state).
    if parsed.method == "GET" && path == "/health" {
        let body = stringify(&JsonValue::object(vec![
            ("ok", JsonValue::Bool(true)),
            ("status", JsonValue::string("ok")),
        ]));
        let _ = write_http_response(stream, 200, "OK", &body);
        return false;
    }

    // Enforce Bearer token auth on all control/data endpoints when configured.
    if let Some(expected_token) = auth_token {
        if !expected_token.is_empty() {
            let auth_hdr = parsed
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .map(|(_, v)| v.as_str());
            let valid = match auth_hdr {
                Some(v) => {
                    let prefix = "Bearer ";
                    if v.len() >= prefix.len() && v[..prefix.len()].eq_ignore_ascii_case(prefix) {
                        constant_time_eq(v[prefix.len()..].trim().as_bytes(), expected_token.as_bytes())
                    } else {
                        false
                    }
                }
                None => false,
            };
            if !valid {
                let body = stringify(&make_err(
                    None,
                    "unauthorized",
                    "missing or invalid Authorization Bearer token",
                ));
                let _ = write_http_response(stream, 401, "Unauthorized", &body);
                return false;
            }
        }
    }

    match (parsed.method.as_str(), path) {
        ("GET", "/snapshot") => {
            let format = query_param(query, "format").unwrap_or("json");
            let req = JsonValue::object(vec![
                ("method", JsonValue::string("snapshot")),
                (
                    "params",
                    JsonValue::object(vec![("format", JsonValue::string(format))]),
                ),
            ]);
            let resp = handle_request(session, &req);
            let _ = write_http_response(stream, 200, "OK", &stringify(&resp));
            false
        }
        ("POST", "/scrape") => {
            let body_str = match std::str::from_utf8(&parsed.body) {
                Ok(s) => s,
                Err(_) => {
                    let body = stringify(&make_err(None, "parse_error", "request body is not valid UTF-8"));
                    let _ = write_http_response(stream, 400, "Bad Request", &body);
                    return false;
                }
            };
            let req = match parse_json(body_str) {
                Ok(v) => v,
                Err(e) => {
                    let body = stringify(&make_err(None, "parse_error", e.to_string()));
                    let _ = write_http_response(stream, 400, "Bad Request", &body);
                    return false;
                }
            };
            let Some(url) = req.get_str("url") else {
                let body = stringify(&make_err(None, "invalid_params", "missing required string field 'url'"));
                let _ = write_http_response(stream, 400, "Bad Request", &body);
                return false;
            };
            let t0 = Instant::now();
            if let Err(e) = session.navigate(url) {
                let err_obj = JsonValue::object(vec![
                    ("url", JsonValue::string(url)),
                    ("ok", JsonValue::Bool(false)),
                    ("error", JsonValue::string(e.to_string())),
                    ("elapsed_ms", JsonValue::Number(t0.elapsed().as_millis() as f64)),
                ]);
                let _ = write_http_response(stream, 502, "Bad Gateway", &stringify(&err_obj));
                return false;
            }
            let selector = req.get_str("selector");
            let max_chars = req
                .get_usize("max_chars")
                .or_else(|| req.get_usize("max_tokens").map(|t| t.saturating_mul(4)));
            let chunk_size = req.get_usize("chunk");

            let raw_md = match selector {
                Some(sel) => session.extract_selector(sel).1,
                None => session
                    .snapshot
                    .as_ref()
                    .map(|s| s.markdown.clone())
                    .unwrap_or_default(),
            };
            let markdown = match max_chars {
                Some(n) => truncate_to_chars(&raw_md, n),
                None => raw_md,
            };
            let mut fields = vec![
                ("url", JsonValue::string(&session.current_url)),
                ("ok", JsonValue::Bool(true)),
                ("status", JsonValue::Number(session.current_status as f64)),
                ("title", JsonValue::string(&session.document_title())),
                ("spa_shell", JsonValue::Bool(session.is_spa_shell())),
                ("markdown", JsonValue::string(&markdown)),
                ("meta", session.structured_data_json()),
                ("elapsed_ms", JsonValue::Number(t0.elapsed().as_millis() as f64)),
                ("rss_kb", JsonValue::Number(read_rss_kb() as f64)),
            ];
            if let Some(cs) = chunk_size {
                if cs > 0 {
                    let chunks = chunk_markdown(&markdown, cs)
                        .into_iter()
                        .map(JsonValue::string)
                        .collect();
                    fields.push(("chunks", JsonValue::Array(chunks)));
                }
            }
            let resp = JsonValue::object(fields);
            let _ = write_http_response(stream, 200, "OK", &stringify(&resp));
            false
        }
        ("POST", "/batch") => {
            let body_str = match std::str::from_utf8(&parsed.body) {
                Ok(s) => s,
                Err(_) => {
                    let body = stringify(&make_err(None, "parse_error", "request body is not valid UTF-8"));
                    let _ = write_http_response(stream, 400, "Bad Request", &body);
                    return false;
                }
            };
            let req = match parse_json(body_str) {
                Ok(v) => v,
                Err(e) => {
                    let body = stringify(&make_err(None, "parse_error", e.to_string()));
                    let _ = write_http_response(stream, 400, "Bad Request", &body);
                    return false;
                }
            };
            let Some(urls_arr) = req.get("urls").and_then(JsonValue::as_array) else {
                let body = stringify(&make_err(None, "invalid_params", "missing required array field 'urls'"));
                let _ = write_http_response(stream, 400, "Bad Request", &body);
                return false;
            };
            let urls: Vec<String> = urls_arr
                .iter()
                .filter_map(JsonValue::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .take(256)
                .collect();
            let jobs = req.get_usize("jobs").unwrap_or(4).clamp(1, 16).min(urls.len().max(1));
            let selector = req.get_str("selector").map(ToString::to_string);
            let max_chars = req
                .get_usize("max_chars")
                .or_else(|| req.get_usize("max_tokens").map(|t| t.saturating_mul(4)));
            let chunk_size = req.get_usize("chunk");

            let t_all = Instant::now();
            let mut results: Vec<JsonValue> = vec![JsonValue::Null; urls.len()];
            if !urls.is_empty() {
                let policy = session.client.policy.clone();
                let base_dns = session.client.dns_cache();
                let base_pool = session.client.conn_pool();
                let base_cookies = session.cookie_jar();
                let base_rate = session.rate_limiter();
                let base_cookie_jar_path = session.cookie_jar_path().map(ToString::to_string);
                let shared_css = BrowserSession::new_shared_stylesheet_cache();
                let base_cfg = SessionConfig {
                    profile: policy.profile,
                    allow_http: policy.allow_http,
                    https_only: policy.https_only,
                    allow_local_http: policy.allow_local_http,
                    block_trackers: policy.block_trackers,
                    max_response_bytes: policy.max_response_bytes,
                    timeout_secs: policy.timeout_secs,
                    viewport: session.viewport,
                    fetch_stylesheets: session.fetch_stylesheets,
                    skip_css_cascade: session.skip_css_cascade,
                    main_only: session.main_only,
                    skip_interactive: session.skip_interactive,
                    extract_mode: session.extract_mode,
                    keep_history: false,
                    build_snapshot_on_nav: true,
                    enable_js: false,
                    proxy: policy.proxy.clone(),
                    rate_limit_ms: policy.rate_limit_ms,
                    cookie_jar_path: base_cookie_jar_path,
                    ..SessionConfig::for_profile(policy.profile)
                };
                let next_idx = AtomicUsize::new(0);
                let out_slots = Mutex::new(&mut results);
                let urls_ref = &urls;
                let selector_ref = selector.as_deref();
                std::thread::scope(|scope| {
                    for _ in 0..jobs {
                        let cfg = base_cfg.clone();
                        let dns = std::sync::Arc::clone(&base_dns);
                        let pool = base_pool.clone();
                        let cookies = base_cookies.clone();
                        let rate = std::sync::Arc::clone(&base_rate);
                        let css = std::sync::Arc::clone(&shared_css);
                        let next_idx = &next_idx;
                        let out_slots = &out_slots;
                        scope.spawn(move || {
                            let mut w = BrowserSession::new(cfg);
                            w.set_shared_caches(dns, css);
                            w.set_shared_conn_pool(pool);
                            w.set_shared_cookie_jar(cookies);
                            w.set_shared_rate_limiter(rate);
                            loop {
                                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                                if idx >= urls_ref.len() {
                                    break;
                                }
                                let u = &urls_ref[idx];
                                let t0 = Instant::now();
                                let item = match w.navigate(u) {
                                    Err(e) => JsonValue::object(vec![
                                        ("url", JsonValue::string(u)),
                                        ("ok", JsonValue::Bool(false)),
                                        ("error", JsonValue::string(e.to_string())),
                                        ("elapsed_ms", JsonValue::Number(t0.elapsed().as_millis() as f64)),
                                    ]),
                                    Ok(_) => {
                                        let raw_md = match selector_ref {
                                            Some(sel) => w.extract_selector(sel).1,
                                            None => w
                                                .snapshot
                                                .as_ref()
                                                .map(|s| s.markdown.clone())
                                                .unwrap_or_default(),
                                        };
                                        let markdown = match max_chars {
                                            Some(n) => truncate_to_chars(&raw_md, n),
                                            None => raw_md,
                                        };
                                        let mut fields = vec![
                                            ("url", JsonValue::string(&w.current_url)),
                                            ("ok", JsonValue::Bool(true)),
                                            ("status", JsonValue::Number(w.current_status as f64)),
                                            ("title", JsonValue::string(&w.document_title())),
                                            ("spa_shell", JsonValue::Bool(w.is_spa_shell())),
                                            ("markdown", JsonValue::string(&markdown)),
                                            ("meta", w.structured_data_json()),
                                            ("elapsed_ms", JsonValue::Number(t0.elapsed().as_millis() as f64)),
                                        ];
                                        if let Some(cs) = chunk_size {
                                            if cs > 0 {
                                                let chunks = chunk_markdown(&markdown, cs)
                                                    .into_iter()
                                                    .map(JsonValue::string)
                                                    .collect();
                                                fields.push(("chunks", JsonValue::Array(chunks)));
                                            }
                                        }
                                        JsonValue::object(fields)
                                    }
                                };
                                if let Ok(mut guard) = out_slots.lock() {
                                    guard[idx] = item;
                                }
                            }
                        });
                    }
                });
            }
            let resp = JsonValue::object(vec![
                ("ok", JsonValue::Bool(true)),
                ("count", JsonValue::Number(results.len() as f64)),
                ("elapsed_ms", JsonValue::Number(t_all.elapsed().as_millis() as f64)),
                ("rss_kb", JsonValue::Number(read_rss_kb() as f64)),
                ("results", JsonValue::Array(results)),
            ]);
            let _ = write_http_response(stream, 200, "OK", &stringify(&resp));
            false
        }
        ("POST", "/rpc") | ("POST", "/cmd") => {
            let body_str = match std::str::from_utf8(&parsed.body) {
                Ok(s) => s,
                Err(_) => {
                    let body = stringify(&make_err(None, "parse_error", "request body is not valid UTF-8"));
                    let _ = write_http_response(stream, 400, "Bad Request", &body);
                    return false;
                }
            };
            let req = match parse_json(body_str) {
                Ok(v) => v,
                Err(e) => {
                    let body = stringify(&make_err(None, "parse_error", e.to_string()));
                    let _ = write_http_response(stream, 400, "Bad Request", &body);
                    return false;
                }
            };
            let quit = is_quit_request(&req);
            let resp = handle_request(session, &req);
            let _ = write_http_response(stream, 200, "OK", &stringify(&resp));
            quit
        }
        _ => {
            let body = stringify(&make_err(
                None,
                "not_found",
                format!("unknown endpoint {} {}", parsed.method, path),
            ));
            let _ = write_http_response(stream, 404, "Not Found", &body);
            false
        }
    }
}

struct ParsedHttpRequest {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_http_request(stream: &mut TcpStream) -> Result<ParsedHttpRequest, (u16, &'static str, &'static str)> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    let header_end = loop {
        if let Some(pos) = find_double_crlf(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Err((431, "Request Header Fields Too Large", "headers exceed 64 KiB limit"));
        }
        let n = stream
            .read(&mut chunk)
            .map_err(|_| (400, "Bad Request", "failed reading request"))?;
        if n == 0 {
            return Err((400, "Bad Request", "unexpected EOF reading headers"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let header_bytes = &buf[..header_end];
    let body_prefix = &buf[header_end + 4..];

    let header_str = std::str::from_utf8(header_bytes)
        .map_err(|_| (400, "Bad Request", "invalid UTF-8 in HTTP headers"))?;
    let mut lines = header_str.split("\r\n");
    let req_line = lines
        .next()
        .ok_or((400, "Bad Request", "missing request line"))?;
    let mut parts = req_line.split_whitespace();
    let method = parts
        .next()
        .ok_or((400, "Bad Request", "missing HTTP method"))?
        .to_string();
    let target = parts
        .next()
        .ok_or((400, "Bad Request", "missing request target"))?
        .to_string();
    let _version = parts
        .next()
        .ok_or((400, "Bad Request", "missing HTTP version"))?;

    let mut headers = Vec::new();
    let mut content_length: usize = 0;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("content-length") {
                content_length = val
                    .parse::<usize>()
                    .map_err(|_| (400, "Bad Request", "invalid Content-Length"))?;
            }
            headers.push((key, val));
        }
    }

    if content_length > MAX_HTTP_BODY_BYTES {
        return Err((413, "Payload Too Large", "request body exceeds 1 MiB limit"));
    }

    let mut body = Vec::with_capacity(content_length);
    let initial = body_prefix.len().min(content_length);
    body.extend_from_slice(&body_prefix[..initial]);

    while body.len() < content_length {
        let remaining = content_length - body.len();
        let to_read = remaining.min(chunk.len());
        let n = stream
            .read(&mut chunk[..to_read])
            .map_err(|_| (400, "Bad Request", "failed reading request body"))?;
        if n == 0 {
            return Err((400, "Bad Request", "unexpected EOF reading body"));
        }
        body.extend_from_slice(&chunk[..n]);
    }

    Ok(ParsedHttpRequest {
        method,
        target,
        headers,
        body,
    })
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    json_body: &str,
) -> io::Result<()> {
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        status,
        reason,
        json_body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(json_body.as_bytes())?;
    stream.flush()
}
