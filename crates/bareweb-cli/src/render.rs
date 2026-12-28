//! Formatting, chrome screenshot rendering, and RSS/security stats helpers.

use std::fs;
use std::path::Path;

use crate::args::DumpFormat;
use bareweb_agent::{read_rss_kb, stringify, BrowserSession, JsonValue};
use bareweb_dom::{chunk_markdown, format_agent_snapshot, truncate_to_chars, Color, PageSnapshot};
use bareweb_layout::{draw_chrome_bar, render_layout, CHROME_BAR_HEIGHT};

/// Reads resident set size (VmRSS) in KB from `/proc/self/statm` / `/proc/self/status` on Linux.
pub fn rss_kb() -> Option<u64> {
    let kb = read_rss_kb();
    if kb > 0 { Some(kb) } else { None }
}

/// Returns a concise protocol/TLS security indicator for the current URL.
pub fn tls_indicator(url: &str, is_tls: bool, was_upgraded: bool) -> &'static str {
    if is_tls {
        if was_upgraded {
            "TLS+"
        } else {
            "TLS"
        }
    } else if url.starts_with("file://") {
        "FILE"
    } else if url.starts_with("data:") {
        "DATA"
    } else if url.starts_with("http://") {
        "HTTP!"
    } else {
        "NONE"
    }
}

/// Renders a single-line minimal header bar for the interactive browser.
pub fn format_header(
    url: &str,
    status: u16,
    is_tls: bool,
    was_upgraded: bool,
    blocked_count: usize,
    js_enabled: bool,
) -> String {
    let badge = tls_indicator(url, is_tls, was_upgraded);
    let js_badge = if js_enabled { "JS" } else { "NO-JS" };
    let rss = rss_kb()
        .map(|k| format!("{} KB", k))
        .unwrap_or_else(|| "n/a".to_string());
    let display_url = if url.is_empty() { "about:blank" } else { url };
    format!(
        "[{}][{}] {} ({}) | blocked: {} | RSS: {}",
        badge, js_badge, display_url, status, blocked_count, rss
    )
}

/// Formats extracted links with 1-based numbering.
pub fn format_links(snapshot: &PageSnapshot) -> String {
    if snapshot.links.is_empty() {
        return "(no links)\n".to_string();
    }
    let mut out = String::new();
    for (idx, (text, href)) in snapshot.links.iter().enumerate() {
        let label = text.trim();
        if label.is_empty() {
            out.push_str(&format!("[{}] {}\n", idx + 1, href));
        } else {
            out.push_str(&format!("[{}] {} -> {}\n", idx + 1, label, href));
        }
    }
    out
}

/// Formats the interactive text view with body text and numbered interactive refs.
pub fn format_interactive_text(snapshot: &PageSnapshot) -> String {
    let mut out = String::new();
    if !snapshot.title.is_empty() {
        out.push_str(&format!("Title: {}\n", snapshot.title));
        out.push_str(&"-".repeat(snapshot.title.len().min(60) + 7));
        out.push('\n');
    }
    if !snapshot.text.trim().is_empty() {
        out.push_str(snapshot.text.trim_end());
        out.push('\n');
    }
    if !snapshot.elements.is_empty() {
        out.push_str("\nInteractive elements:\n");
        for el in &snapshot.elements {
            let label = el.text.trim();
            match el.role.as_str() {
                "link" => {
                    let target = el.href.as_deref().unwrap_or("");
                    if label.is_empty() {
                        out.push_str(&format!("  [{}] (link) {}\n", el.ref_id, target));
                    } else {
                        out.push_str(&format!(
                            "  [{}] (link) {} -> {}\n",
                            el.ref_id, label, target
                        ));
                    }
                }
                "input" | "textarea" | "select" => {
                    let kind = el.input_type.as_deref().unwrap_or(el.tag.as_str());
                    let val = el
                        .value
                        .as_deref()
                        .filter(|v| !v.is_empty())
                        .or(el.placeholder.as_deref())
                        .unwrap_or("");
                    let name = el.name.as_deref().unwrap_or("");
                    out.push_str(&format!(
                        "  [{}] ({}{}{}) {}\n",
                        el.ref_id,
                        kind,
                        if name.is_empty() { "" } else { " name=" },
                        name,
                        if val.is_empty() {
                            String::new()
                        } else {
                            format!("\"{}\"", val)
                        }
                    ));
                }
                "button" => {
                    out.push_str(&format!(
                        "  [{}] (button) {}\n",
                        el.ref_id,
                        if label.is_empty() { "submit" } else { label }
                    ));
                }
                _ => {
                    out.push_str(&format!("  [{}] ({}) {}\n", el.ref_id, el.role, label));
                }
            }
        }
    }
    out
}

/// Extra formatting options for AI dump modes.
#[derive(Copy, Clone, Debug, Default)]
pub struct DumpOptions<'a> {
    pub max_chars: Option<usize>,
    pub elapsed_ms: Option<u64>,
    pub selector: Option<&'a str>,
    pub chunk_size: Option<usize>,
    pub js_fallback_used: bool,
}

/// Formats a page snapshot with optional selector filtering, chunking, and character budget.
pub fn format_dump_with_options(
    session: &mut BrowserSession,
    format: DumpFormat,
    opts: &DumpOptions<'_>,
) -> Result<String, String> {
    let apply_budget = |s: String| match opts.max_chars {
        Some(n) => truncate_to_chars(&s, n),
        None => s,
    };
    let selected = opts.selector.map(|sel| session.extract_selector(sel));
    match format {
        DumpFormat::Text => {
            let base_text = match selected {
                Some((t, _)) => t,
                None => session
                    .snapshot
                    .as_ref()
                    .ok_or_else(|| "no page loaded".to_string())?
                    .text
                    .clone(),
            };
            let mut s = apply_budget(base_text);
            if !s.ends_with('\n') {
                s.push('\n');
            }
            Ok(s)
        }
        DumpFormat::Markdown => {
            let base_md = match selected {
                Some((_, m)) => m,
                None => session
                    .snapshot
                    .as_ref()
                    .ok_or_else(|| "no page loaded".to_string())?
                    .markdown
                    .clone(),
            };
            let budgeted = apply_budget(base_md);
            let mut s = match opts.chunk_size {
                Some(n) => {
                    let chunks = chunk_markdown(&budgeted, n);
                    if chunks.is_empty() {
                        String::new()
                    } else {
                        chunks.join("\n\n---\n\n")
                    }
                }
                None => budgeted,
            };
            if !s.ends_with('\n') {
                s.push('\n');
            }
            Ok(s)
        }
        DumpFormat::Agent => {
            let snap = session
                .snapshot
                .as_ref()
                .ok_or_else(|| "no page loaded".to_string())?;
            let mut s = apply_budget(format_agent_snapshot(snap));
            if !s.ends_with('\n') {
                s.push('\n');
            }
            Ok(s)
        }
        DumpFormat::Links => {
            if session.doc.is_none() {
                return Err("no page loaded".to_string());
            }
            let links = session.links_only();
            if links.is_empty() {
                return Ok("(no links)\n".to_string());
            }
            let mut out = String::new();
            for (idx, (text, href)) in links.iter().enumerate() {
                let label = text.trim();
                if label.is_empty() {
                    out.push_str(&format!("[{}] {}\n", idx + 1, href));
                } else {
                    out.push_str(&format!("[{}] {} -> {}\n", idx + 1, label, href));
                }
            }
            Ok(out)
        }
        DumpFormat::Json => {
            if session.snapshot.is_none() {
                return Err("no page loaded".to_string());
            }
            Ok(format!("{}\n", stringify(&session.snapshot_json())))
        }
        DumpFormat::Data | DumpFormat::Jsonl => {
            if session.snapshot.is_none() && (opts.selector.is_none() || session.doc.is_none()) {
                return Err("no page loaded".to_string());
            }
            let obj = build_ai_record(session, opts);
            Ok(format!("{}\n", stringify(&obj)))
        }
    }
}

/// Builds a compact, AI-ready JSON record combining zero-JS structured metadata
/// with extracted markdown, optional selector filtering, and RAG chunks.
pub fn build_ai_record(session: &BrowserSession, opts: &DumpOptions<'_>) -> JsonValue {
    let meta = session.structured_data_json();
    let (title, raw_md, links_count) = match opts.selector {
        Some(sel) => {
            let md = session.extract_selector(sel).1;
            let lc = session
                .snapshot
                .as_ref()
                .map(|s| s.links.len())
                .unwrap_or_else(|| session.links_only().len());
            (session.document_title(), md, lc)
        }
        None => match session.snapshot.as_ref() {
            Some(snap) => (snap.title.clone(), snap.markdown.clone(), snap.links.len()),
            None => (session.document_title(), String::new(), 0),
        },
    };
    let markdown = match opts.max_chars {
        Some(n) => truncate_to_chars(&raw_md, n),
        None => raw_md,
    };
    let mut fields = vec![
        ("url", JsonValue::string(&session.current_url)),
        ("ok", JsonValue::Bool(true)),
        ("status", JsonValue::Number(session.current_status as f64)),
        ("title", JsonValue::string(&title)),
        ("spa_shell", JsonValue::Bool(session.is_spa_shell())),
        ("js_used", JsonValue::Bool(opts.js_fallback_used || session.stats().js_enabled)),
        ("markdown", JsonValue::string(&markdown)),
        ("links_count", JsonValue::Number(links_count as f64)),
        ("meta", meta),
    ];
    if let Some(chunk_sz) = opts.chunk_size {
        let chunks = chunk_markdown(&markdown, chunk_sz)
            .into_iter()
            .map(JsonValue::string)
            .collect();
        fields.push(("chunks", JsonValue::Array(chunks)));
    }
    if let Some(ms) = opts.elapsed_ms {
        fields.push(("elapsed_ms", JsonValue::Number(ms as f64)));
    }
    if let Some(rss) = rss_kb() {
        fields.push(("rss_kb", JsonValue::Number(rss as f64)));
    }
    JsonValue::object(fields)
}

/// Builds a compact JSONL error record so batch crawls never abort on one failed URL.
pub fn format_jsonl_error(url: &str, err: &str, elapsed_ms: u64) -> String {
    let obj = JsonValue::object(vec![
        ("url", JsonValue::string(url)),
        ("ok", JsonValue::Bool(false)),
        ("error", JsonValue::string(err)),
        ("elapsed_ms", JsonValue::Number(elapsed_ms as f64)),
    ]);
    format!("{}\n", stringify(&obj))
}

/// Renders the current page into a PNG or PPM file.
///
/// By default the image is a clean viewport starting at `y = 0`. Pass
/// `with_chrome` to shift the page down and draw the URL/TLS/blk chrome bar.
pub fn save_screenshot(
    session: &mut BrowserSession,
    path: &str,
    with_chrome: bool,
) -> Result<(), String> {
    session
        .ensure_layout()
        .map_err(|e| format!("layout failed: {}", e))?;
    let layout = session
        .layout
        .as_ref()
        .ok_or_else(|| "no layout available to render".to_string())?;

    let chrome_height = if with_chrome {
        CHROME_BAR_HEIGHT as i32
    } else {
        0
    };
    let white = Color {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    let mut fb = render_layout(layout, -chrome_height, white);
    if with_chrome {
        let badge = tls_indicator(
            &session.current_url,
            session.is_tls,
            session.was_upgraded_https,
        );
        let blocked = session.client.stats.blocked_requests;
        draw_chrome_bar(&mut fb, &session.current_url, badge, blocked);
    }

    let lower = path.to_ascii_lowercase();
    let bytes = if lower.ends_with(".ppm") {
        fb.to_ppm()
    } else if lower.ends_with(".png") {
        fb.to_png()
    } else {
        return Err(format!(
            "unsupported screenshot extension in '{}': use .png or .ppm",
            path
        ));
    };

    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory '{}': {}", parent.display(), e))?;
        }
    }
    fs::write(path, bytes).map_err(|e| format!("failed to write '{}': {}", path, e))
}

/// Formats security, privacy, DOM, and RAM statistics.
pub fn format_stats(session: &BrowserSession) -> String {
    let policy = &session.client.policy;
    let stats = &session.client.stats;
    let badge = tls_indicator(
        &session.current_url,
        session.is_tls,
        session.was_upgraded_https,
    );
    let rss = rss_kb()
        .map(|k| format!("{} KB", k))
        .unwrap_or_else(|| "unavailable".to_string());
    let nodes = session.doc.as_ref().map(|d| d.nodes.len()).unwrap_or(0);
    let elems = session
        .snapshot
        .as_ref()
        .map(|s| s.elements.len())
        .unwrap_or(0);
    let links = session.snapshot.as_ref().map(|s| s.links.len()).unwrap_or(0);

    let mut out = String::new();
    out.push_str(&format!(
        "URL:              {}\n",
        if session.current_url.is_empty() {
            "about:blank"
        } else {
            &session.current_url
        }
    ));
    out.push_str(&format!(
        "Status:           {} ({})\n",
        session.current_status, badge
    ));
    out.push_str(&format!(
        "HTTPS-only:       {}\n",
        if policy.https_only && !policy.allow_http {
            "ON"
        } else {
            "relaxed (--allow-http)"
        }
    ));
    out.push_str(&format!(
        "Tracker blocker:  {}\n",
        if policy.block_trackers { "ON" } else { "OFF" }
    ));
    out.push_str(&format!("Blocked requests: {}\n", stats.blocked_requests));
    out.push_str(&format!("Stripped params:  {}\n", stats.stripped_params));
    let s = session.stats();
    if s.js_enabled {
        out.push_str("JavaScript:       ON (QuickJS-ng sandboxed)\n");
        out.push_str(&format!(
            "  scripts_run:    {} (blocked: {}, failed: {})\n",
            s.js_scripts_run, s.js_scripts_blocked, s.js_scripts_failed
        ));
        out.push_str(&format!(
            "  fetch_blocked:  {} (total: {})\n",
            s.js_fetch_blocked, s.js_fetch_requests
        ));
        out.push_str(&format!("  events:         {}\n", s.js_events_dispatched));
        out.push_str(&format!("  js_mem:         {} bytes\n", s.js_memory_used_bytes));
        out.push_str(&format!("  console:        {}\n", s.js_console_messages));
        if let Some(ref err) = s.js_last_error {
            out.push_str(&format!("  last_error:     {}\n", err));
        }
    } else {
        out.push_str("JavaScript:       OFF (pass --js or --profile compat to enable)\n");
    }
    out.push_str("Telemetry:        NONE\n");
    out.push_str("Disk storage:     NONE (in-memory cookies only)\n");
    out.push_str(&format!(
        "DOM nodes:        {} (interactive: {}, links: {})\n",
        nodes, elems, links
    ));
    out.push_str(&format!(
        "Stylesheets:      {} loaded, {} skipped\n",
        session.stylesheets_loaded, session.stylesheets_skipped
    ));
    out.push_str(&format!(
        "Viewport:         {}x{}\n",
        session.viewport.0, session.viewport.1
    ));
    out.push_str(&format!("RSS memory:       {}\n", rss));
    if !stats.blocked_urls.is_empty() {
        out.push_str("Blocked URLs:\n");
        for u in &stats.blocked_urls {
            out.push_str(&format!("  - {}\n", u));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_badge_variants() {
        assert_eq!(tls_indicator("https://a.com", true, false), "TLS");
        assert_eq!(tls_indicator("https://a.com", true, true), "TLS+");
        assert_eq!(tls_indicator("file:///x.html", false, false), "FILE");
        assert_eq!(tls_indicator("data:text/html,hi", false, false), "DATA");
        assert_eq!(tls_indicator("http://a.com", false, false), "HTTP!");
        assert_eq!(tls_indicator("", false, false), "NONE");
    }

    #[test]
    fn header_includes_key_fields() {
        let h_off = format_header("https://example.org", 200, true, false, 3, false);
        assert!(h_off.contains("[TLS]"));
        assert!(h_off.contains("[NO-JS]"));
        assert!(h_off.contains("https://example.org"));
        assert!(h_off.contains("200"));
        assert!(h_off.contains("blocked: 3"));
        assert!(h_off.contains("RSS:"));

        let h_on = format_header("https://example.org", 200, true, false, 0, true);
        assert!(h_on.contains("[JS]"));
    }

    fn unique_tmp_path(name: &str) -> String {
        format!(
            "/tmp/bareweb_cli_{}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            name
        )
    }

    fn ppm_pixel(bytes: &[u8], x: u32, y: u32) -> (u8, u8, u8) {
        assert!(bytes.starts_with(b"P6\n"), "expected PPM P6 screenshot");
        let mut idx = 3usize;
        let parse_u32 = |bytes: &[u8], idx: &mut usize| -> u32 {
            while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
                *idx += 1;
            }
            let start = *idx;
            while *idx < bytes.len() && bytes[*idx].is_ascii_digit() {
                *idx += 1;
            }
            std::str::from_utf8(&bytes[start..*idx])
                .unwrap()
                .parse()
                .unwrap()
        };
        let width = parse_u32(bytes, &mut idx);
        let height = parse_u32(bytes, &mut idx);
        let maxval = parse_u32(bytes, &mut idx);
        assert_eq!(maxval, 255);
        assert!(idx < bytes.len() && bytes[idx].is_ascii_whitespace());
        idx += 1;
        assert!(x < width && y < height);
        let offset = idx + ((y * width + x) as usize) * 3;
        (bytes[offset], bytes[offset + 1], bytes[offset + 2])
    }

    fn red_page_session() -> BrowserSession {
        let mut cfg =
            bareweb_agent::SessionConfig::for_profile(crate::args::RuntimeProfile::Compat);
        cfg.viewport = (160, 100);
        let mut session = BrowserSession::new(cfg);
        session
            .navigate(
                "data:text/html,<html style='background:red'><body style='margin:0;background:red'><div style='width:160px;height:80px;background:red'></div></body></html>",
            )
            .expect("navigate red fixture");
        session
    }

    #[test]
    fn screenshot_defaults_to_viewport_and_chrome_flag_draws_bar() {
        let mut session = red_page_session();
        let clean_path = unique_tmp_path("clean.ppm");
        let chrome_path = unique_tmp_path("chrome.ppm");

        save_screenshot(&mut session, &clean_path, false).unwrap();
        let clean = std::fs::read(&clean_path).unwrap();
        assert_ne!(
            ppm_pixel(&clean, 0, 0),
            (240, 242, 245),
            "default screenshot should start with the page, not the chrome bar"
        );
        assert_eq!(
            ppm_pixel(&clean, 80, 20),
            (255, 0, 0),
            "page content should paint near y=0 in a viewport-only screenshot"
        );

        save_screenshot(&mut session, &chrome_path, true).unwrap();
        let chrome = std::fs::read(&chrome_path).unwrap();
        assert_eq!(ppm_pixel(&chrome, 0, 0), (240, 242, 245));
        assert_eq!(
            ppm_pixel(&chrome, 80, 20 + CHROME_BAR_HEIGHT),
            (255, 0, 0),
            "page content should start below the chrome bar"
        );

        let _ = std::fs::remove_file(&clean_path);
        let _ = std::fs::remove_file(&chrome_path);
    }
}
