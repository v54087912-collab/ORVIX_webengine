use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::json::parse_json;
use crate::protocol::{
    handle_request, is_loopback_addr, run_http_server, MAX_HTTP_BODY_BYTES,
};
use crate::session::{read_rss_kb, BrowserSession, SessionConfig};
use orvix_net::RuntimeProfile;
use crate::JsonValue;

fn calculator_fixture_url() -> String {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/calculator.html");
    let canonical = path
        .canonicalize()
        .unwrap_or_else(|_| panic!("missing calculator fixture at {}", path.display()));
    format!("file://{}", canonical.display())
}

fn unique_tmp_path(name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("/tmp/orvix_agent_test_{}_{}_{}", std::process::id(), nanos, name)
}

fn spawn_mock_site() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        for stream_res in listener.incoming().take(12) {
            let Ok(mut stream) = stream_res else { break };
            let mut req_bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = req_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break usize::MAX,
                    Ok(n) => req_bytes.extend_from_slice(&chunk[..n]),
                }
            };
            if header_end == usize::MAX {
                continue;
            }
            let header_str = String::from_utf8_lossy(&req_bytes[..header_end]).into_owned();
            let content_length = header_str
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        v.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            while req_bytes.len() < header_end + 4 + content_length {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req_bytes.extend_from_slice(&chunk[..n]),
                }
            }
            let first_line = header_str.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("GET");
            let path = parts.next().unwrap_or("/");
            let body_end = (header_end + 4 + content_length).min(req_bytes.len());
            let body_part = String::from_utf8_lossy(&req_bytes[header_end + 4..body_end]);

            let (status, content_type, body) = match (method, path) {
                ("GET", "/") => (
                    "200 OK",
                    "text/html; charset=utf-8",
                    r#"<!doctype html>
<html>
<head>
  <title>Home Page</title>
  <link rel="stylesheet" href="/style.css">
  <link rel="stylesheet" href="https://google-analytics.com/ga.css">
</head>
<body>
  <h1>Welcome</h1>
  <p>Hello Orvix</p>
  <a id="next" href="/page2">Go Next</a>
  <form action="/submit" method="POST">
    <input type="text" name="user" placeholder="User">
    <input type="checkbox" name="agree" value="yes">
    <button type="submit">Send</button>
  </form>
  <form action="/search" method="GET">
    <input type="text" name="q">
    <input type="submit" value="Search">
  </form>
  <script>alert('should not run')</script>
</body>
</html>"#
                        .to_string(),
                ),
                ("GET", "/style.css") => (
                    "200 OK",
                    "text/css",
                    "h1 { color: #003366; } p { font-size: 16px; }".to_string(),
                ),
                ("GET", "/page2") => (
                    "200 OK",
                    "text/html",
                    "<html><head><title>Page Two</title></head><body><h1>Second</h1><a href=\"/\">Back Home</a></body></html>"
                        .to_string(),
                ),
                ("POST", "/submit") => (
                    "200 OK",
                    "text/html",
                    format!(
                        "<html><head><title>Submitted</title></head><body><p>POST:{}</p></body></html>",
                        body_part
                    ),
                ),
                ("GET", p) if p.starts_with("/search?") => (
                    "200 OK",
                    "text/html",
                    format!(
                        "<html><head><title>Results</title></head><body><p>GET:{}</p></body></html>",
                        p
                    ),
                ),
                _ => ("404 Not Found", "text/plain", "not found".to_string()),
            };

            let resp = format!(
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                status,
                content_type,
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (base_url, handle)
}

#[test]
fn session_navigate_click_fill_submit_history_and_screenshot() {
    let (base, _handle) = spawn_mock_site();
    let mut session = BrowserSession::new(SessionConfig::default());

    let snap = session.navigate(&format!("{}/", base)).expect("navigate");
    assert_eq!(snap.title, "Home Page");
    assert_eq!(session.current_status, 200);
    assert_eq!(session.stylesheets_loaded, 1);
    assert_eq!(session.stylesheets_skipped, 1); // tracker stylesheet blocked & skipped
    assert!(!session.text().contains("should not run"));

    let stats = session.stats();
    assert!(stats.blocked_requests >= 1);
    assert!(stats.node_count > 0);
    assert!(stats.element_count > 0);
    if cfg!(target_os = "linux") {
        assert!(read_rss_kb() > 0);
    }

    // Fill text input + toggle checkbox via selector/ref.
    session.fill_selector("input[name=user]", "alice").unwrap();
    let cb_ref = session
        .snapshot
        .as_ref()
        .unwrap()
        .elements
        .iter()
        .find(|e| e.input_type.as_deref() == Some("checkbox"))
        .unwrap()
        .ref_id;
    let msg = session.fill_ref(cb_ref, "true").unwrap();
    assert!(msg.contains("true"));
    let msg2 = session.click_ref(cb_ref).unwrap();
    assert!(msg2.contains("false"));
    session.fill_ref(cb_ref, "true").unwrap();

    // Screenshot PNG & PPM.
    let png_path = unique_tmp_path("out.png");
    let ppm_path = unique_tmp_path("out.ppm");
    let png_len = session.render_screenshot(&png_path).unwrap();
    let ppm_len = session.render_screenshot(&ppm_path).unwrap();
    assert!(png_len > 33);
    assert!(ppm_len > 15);
    let png_bytes = fs::read(&png_path).unwrap();
    assert_eq!(&png_bytes[..8], b"\x89PNG\r\n\x1a\n");
    let ppm_bytes = fs::read(&ppm_path).unwrap();
    assert!(ppm_bytes.starts_with(b"P6\n"));
    let _ = fs::remove_file(&png_path);
    let _ = fs::remove_file(&ppm_path);

    // Click link via text.
    session.click_text("Go Next").unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "Page Two");

    // Back & forward.
    session.back().unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "Home Page");
    session.forward().unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "Page Two");
    session.back().unwrap();

    // Submit POST form via submit button click.
    session.fill_selector("input[name=user]", "alice").unwrap();
    let cb_ref2 = session
        .snapshot
        .as_ref()
        .unwrap()
        .elements
        .iter()
        .find(|e| e.input_type.as_deref() == Some("checkbox"))
        .unwrap()
        .ref_id;
    session.fill_ref(cb_ref2, "true").unwrap();
    let submit_btn_ref = session
        .snapshot
        .as_ref()
        .unwrap()
        .elements
        .iter()
        .find(|e| e.tag == "button")
        .unwrap()
        .ref_id;
    session.click_ref(submit_btn_ref).unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "Submitted");
    assert!(session.text().contains("user=alice"));
    assert!(session.text().contains("agree=yes"));

    // Go back and test GET form submission.
    session.back().unwrap();
    session.fill_selector("input[name=q]", "rust privacy").unwrap();
    let q_ref = session
        .snapshot
        .as_ref()
        .unwrap()
        .elements
        .iter()
        .find(|e| e.name.as_deref() == Some("q"))
        .unwrap()
        .ref_id;
    session.submit_ref(q_ref).unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "Results");
    assert!(session.text().contains("q=rust"));
}

#[test]
fn protocol_handles_jsonrpc_and_cmd_styles() {
    let mut session = BrowserSession::with_defaults();

    let nav_req = parse_json(
        r#"{"id":1,"method":"navigate","params":{"url":"data:text/html,<html><head><title>Data</title></head><body><h1>Hi</h1><a href='data:text/html,bye'>Link</a></body></html>"}}"#,
    )
    .unwrap();
    let nav_resp = handle_request(&mut session, &nav_req);
    assert_eq!(nav_resp.get_bool("ok"), Some(true));
    assert_eq!(nav_resp.get_u64("id"), Some(1));
    assert_eq!(
        nav_resp.get("result").unwrap().get_str("title"),
        Some("Data")
    );

    let snap_cmd = parse_json(r#"{"cmd":"snapshot","format":"agent"}"#).unwrap();
    let snap_resp = handle_request(&mut session, &snap_cmd);
    assert_eq!(snap_resp.get_bool("ok"), Some(true));
    let content = snap_resp
        .get("result")
        .unwrap()
        .get_str("content")
        .unwrap();
    assert!(content.contains("Hi"));

    let links_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"extract_links"}"#).unwrap());
    assert_eq!(
        links_resp
            .get("result")
            .unwrap()
            .get("links")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let text_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"extract_text"}"#).unwrap());
    assert!(text_resp
        .get("result")
        .unwrap()
        .get_str("text")
        .unwrap()
        .contains("Hi"));

    let vp_resp = handle_request(
        &mut session,
        &parse_json(r#"{"cmd":"set_viewport","width":800,"height":600}"#).unwrap(),
    );
    assert_eq!(vp_resp.get_bool("ok"), Some(true));

    let block_resp = handle_request(
        &mut session,
        &parse_json(r#"{"cmd":"block_domain","domain":"tracker.example"}"#).unwrap(),
    );
    assert_eq!(block_resp.get_bool("ok"), Some(true));

    let clear_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"cookies_clear"}"#).unwrap());
    assert_eq!(clear_resp.get_bool("ok"), Some(true));

    let stats_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"stats"}"#).unwrap());
    assert_eq!(stats_resp.get_bool("ok"), Some(true));

    let bad_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"does_not_exist"}"#).unwrap());
    assert_eq!(bad_resp.get_bool("ok"), Some(false));

    let help_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"help"}"#).unwrap());
    assert_eq!(help_resp.get_bool("ok"), Some(true));

    let quit_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"quit"}"#).unwrap());
    assert_eq!(quit_resp.get_bool("ok"), Some(true));
    assert_eq!(
        quit_resp.get("result").unwrap().get_bool("bye"),
        Some(true)
    );

    // Ensure malformed snapshot format returns error JSON, not panic.
    let err_fmt = handle_request(
        &mut session,
        &JsonValue::object(vec![
            ("cmd", JsonValue::string("snapshot")),
            ("format", JsonValue::string("xml")),
        ]),
    );
    assert_eq!(err_fmt.get_bool("ok"), Some(false));
}

#[test]
fn http_server_enforces_loopback_and_auth() {
    assert!(is_loopback_addr("127.0.0.1:8080"));
    assert!(is_loopback_addr("[::1]:8080"));
    assert!(is_loopback_addr("localhost:8080"));
    assert!(!is_loopback_addr("0.0.0.0:8080"));
    assert!(!is_loopback_addr("192.168.1.10:8080"));

    let mut session = BrowserSession::with_defaults();
    let refused = run_http_server(&mut session, "0.0.0.0:9999", None);
    assert!(refused.is_err());

    // Reserve an ephemeral port by binding then immediately dropping.
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let addr = format!("127.0.0.1:{}", port);
    let addr_srv = addr.clone();

    let server_thread = thread::spawn(move || {
        let mut s = BrowserSession::with_defaults();
        run_http_server(&mut s, &addr_srv, Some("secret123".to_string())).unwrap();
    });

    // Wait briefly until server binds.
    let mut connected = false;
    for _ in 0..50 {
        if TcpStream::connect(&addr).is_ok() {
            connected = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(connected, "server did not start listening");

    fn raw_req(addr: &str, req: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    // Health check works.
    let health = raw_req(
        &addr,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(health.starts_with("HTTP/1.1 200"));

    // Unauthenticated RPC is rejected with 401.
    let body = r#"{"cmd":"stats"}"#;
    let unauth = raw_req(
        &addr,
        &format!(
            "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        ),
    );
    assert!(unauth.starts_with("HTTP/1.1 401"));

    // Wrong token is rejected with 401.
    let wrong = raw_req(
        &addr,
        &format!(
            "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer wrong\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        ),
    );
    assert!(wrong.starts_with("HTTP/1.1 401"));

    // Oversized Content-Length is rejected with 413.
    let too_big = raw_req(
        &addr,
        &format!(
            "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_HTTP_BODY_BYTES + 10
        ),
    );
    assert!(too_big.starts_with("HTTP/1.1 413"));

    // Authenticated navigate works.
    let nav_body = r#"{"id":7,"method":"navigate","params":{"url":"data:text/html,<title>Srv</title><p>ok</p>"}}"#;
    let nav_resp = raw_req(
        &addr,
        &format!(
            "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            nav_body.len(),
            nav_body
        ),
    );
    assert!(nav_resp.starts_with("HTTP/1.1 200"));
    assert!(nav_resp.contains(r#""title":"Srv""#));

    // Non-loopback Host header rejected (DNS rebinding guard).
    let bad_host = raw_req(
        &addr,
        "GET /health HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n",
    );
    assert!(bad_host.starts_with("HTTP/1.1 403"), "got {bad_host}");

    // Non-loopback Origin header rejected (CSRF guard).
    let bad_origin = raw_req(
        &addr,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.example\r\nConnection: close\r\n\r\n",
    );
    assert!(bad_origin.starts_with("HTTP/1.1 403"), "got {bad_origin}");

    // Loopback IPv6 Host and loopback Origin allowed.
    let good_ipv6 = raw_req(
        &addr,
        "GET /health HTTP/1.1\r\nHost: [::1]:8765\r\nOrigin: http://127.0.0.1:8765\r\nConnection: close\r\n\r\n",
    );
    assert!(good_ipv6.starts_with("HTTP/1.1 200"), "got {good_ipv6}");

    // Authenticated GET /snapshot works.
    let snap = raw_req(
        &addr,
        "GET /snapshot?format=text HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret123\r\nConnection: close\r\n\r\n",
    );
    assert!(snap.starts_with("HTTP/1.1 200"));
    assert!(snap.contains("ok"));

    // Shutdown cleanly via quit.
    let quit_body = r#"{"cmd":"quit"}"#;
    let quit_resp = raw_req(
        &addr,
        &format!(
            "POST /cmd HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret123\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            quit_body.len(),
            quit_body
        ),
    );
    assert!(quit_resp.starts_with("HTTP/1.1 200"));
    server_thread.join().unwrap();
}

#[test]
fn js_disabled_by_default() {
    let mut session = BrowserSession::with_defaults();
    let html = r#"<html><head><title>Static</title></head><body><p id="out">before</p><script>document.getElementById('out').textContent='after';</script></body></html>"#;
    session
        .navigate(&format!("data:text/html,{}", html))
        .unwrap();
    assert!(session.text().contains("before"));
    assert!(!session.text().contains("after"));

    let eval_resp = handle_request(
        &mut session,
        &parse_json(r#"{"cmd":"eval","code":"1+1"}"#).unwrap(),
    );
    assert_eq!(eval_resp.get_bool("ok"), Some(false));
    assert_eq!(
        eval_resp.get("error").unwrap().get_str("code"),
        Some("js_disabled")
    );
    assert!(!session.stats().js_enabled);
}

#[test]
fn privacy_and_compat_session_profiles() {
    let privacy_cfg = SessionConfig::for_profile(RuntimeProfile::Privacy);
    assert_eq!(privacy_cfg.profile, RuntimeProfile::Privacy);
    assert!(!privacy_cfg.enable_js);
    assert!(privacy_cfg.https_only);
    assert!(privacy_cfg.block_trackers);
    assert!(privacy_cfg.send_dnt_gpc);

    let compat_cfg = SessionConfig::for_profile(RuntimeProfile::Compat);
    assert_eq!(compat_cfg.profile, RuntimeProfile::Compat);
    assert!(compat_cfg.enable_js);
    assert!(!compat_cfg.https_only);
    assert!(compat_cfg.allow_http);
    assert!(!compat_cfg.block_trackers);
    assert!(!compat_cfg.send_dnt_gpc);
    assert_eq!(compat_cfg.js_memory_limit_mb, 64);
    assert_eq!(compat_cfg.js_timeout_ms, 8000);

    let html = r#"<html><head><title>Compat</title></head><body><p id="out">before</p><script>document.getElementById('out').textContent='after';</script></body></html>"#;
    let mut compat = BrowserSession::new(compat_cfg);
    compat
        .navigate(&format!("data:text/html,{}", html))
        .unwrap();
    assert!(compat.stats().js_enabled);
    assert!(compat.text().contains("after"));
    assert!(!compat.text().contains("before"));

    // Verify blank framebuffer detection, navigate diagnostics, and OOM auto-escalation.
    let blank_pixels = vec![255u8; 64 * 64 * 4];
    assert!(crate::is_blank_framebuffer(&blank_pixels, 64, 64));
    let mut non_blank = blank_pixels.clone();
    for px in non_blank.chunks_exact_mut(4).take(100) {
        px[0] = 0;
        px[1] = 0;
        px[2] = 0;
    }
    assert!(!crate::is_blank_framebuffer(&non_blank, 64, 64));

    let mut err_sess = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Compat));
    let nav_resp = handle_request(
        &mut err_sess,
        &parse_json(
            r#"{"method":"navigate","params":{"url":"data:text/html,<script>throw new Error('boom');</script>"}}"#,
        )
        .unwrap(),
    );
    let nav_res = nav_resp.get("result").unwrap();
    assert_eq!(nav_res.get_bool("rendered"), Some(false));
    assert!(nav_res
        .get_str("js_error")
        .unwrap_or("")
        .contains("boom"));
    let warnings = nav_res.get("warnings").unwrap().as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str() == Some("js_execution_failed")));
    assert!(warnings.iter().any(|w| w.as_str() == Some("empty_body")));

    let mut oom_cfg = SessionConfig::for_profile(RuntimeProfile::Compat);
    oom_cfg.js_memory_limit_mb = 2;
    oom_cfg.js_memory_max_mb = 16;
    let mut oom_sess = BrowserSession::new(oom_cfg);
    // Allocates ~3 MiB of strings: fails at 2 MiB, auto-escalates to 4 MiB and renders.
    oom_sess
        .navigate("data:text/html,<p id='r'></p><script>const arr=[];for(let i=0;i<3000;i++){arr.push('x'.repeat(1024));}document.getElementById('r').textContent='ESC_'+arr.length;</script>")
        .unwrap();
    let oom_stats = oom_sess.stats();
    assert!(
        oom_stats.js_memory_escalated,
        "expected OOM auto-escalation, stats={oom_stats:?}, text={:?}",
        oom_sess.text()
    );
    assert!(oom_stats.js_memory_limit_mb >= 4, "stats={oom_stats:?}");
    assert!(oom_sess.text().contains("ESC_3000"), "text={:?}", oom_sess.text());

    let mut privacy = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Privacy));
    privacy
        .navigate(&format!("data:text/html,{}", html))
        .unwrap();
    assert!(!privacy.stats().js_enabled);
    assert!(privacy.text().contains("before"));
    assert!(!privacy.text().contains("after"));
}

#[test]
fn js_enabled_calculator_and_timers() {
    let cfg = SessionConfig {
        enable_js: true,
        ..SessionConfig::default()
    };
    let mut session = BrowserSession::new(cfg);
    session
        .navigate(&calculator_fixture_url())
        .unwrap();
    assert!(session.stats().js_enabled);
    assert!(session.stats().js_scripts_run >= 1);

    session.click_text("7").unwrap();
    session.click_text("+").unwrap();
    session.click_text("5").unwrap();
    session.click_text("=").unwrap();

    let display_val = |s: &BrowserSession| -> String {
        s.snapshot
            .as_ref()
            .unwrap()
            .elements
            .iter()
            .find(|e| e.tag == "input")
            .and_then(|e| e.value.clone())
            .unwrap_or_default()
    };
    assert_eq!(display_val(&session), "12");

    // Clear and trigger invalid expression -> "Error" -> wait_timers clears it.
    session.click_text("C").unwrap();
    assert_eq!(display_val(&session), "");
    session.click_text("+").unwrap();
    session.click_text("=").unwrap();
    assert_eq!(display_val(&session), "Error");
    assert!(session.has_pending_timers());

    let wait_resp = handle_request(
        &mut session,
        &parse_json(r#"{"cmd":"wait_timers","ms":1700}"#).unwrap(),
    );
    assert_eq!(wait_resp.get_bool("ok"), Some(true));
    assert!(wait_resp.get("result").unwrap().get_u64("fired").unwrap() >= 1);
    assert_eq!(display_val(&session), "");
}

#[test]
fn js_eval_console_prevent_default_and_tracker_fetch() {
    let cfg = SessionConfig {
        enable_js: true,
        ..SessionConfig::default()
    };
    let mut session = BrowserSession::new(cfg);
    let html = concat!(
        "<!doctype html><html><head><title>JS Test</title></head><body>",
        r#"<a id="lnk" href="data:text/html,<title>Wrong</title>">Stay</a>"#,
        r#"<form id="frm" action="data:text/html,<title>Submitted</title>" method="GET">"#,
        r#"<input id="inp" name="msg" value="hi">"#,
        r#"<button id="sub" type="submit">Go</button>"#,
        "</form>",
        r#"<p id="status">init</p>"#,
        "<script>",
        r#"console.log("booted");"#,
        r#"document.getElementById('lnk').addEventListener('click', function(e) { e.preventDefault(); document.getElementById('status').textContent = 'link-blocked'; });"#,
        r#"document.getElementById('frm').addEventListener('submit', function(e) { e.preventDefault(); document.getElementById('status').textContent = 'submit-blocked'; });"#,
        r#"document.getElementById('inp').addEventListener('input', function(e) { document.getElementById('status').textContent = 'input:' + e.target.value; });"#,
        r#"fetch('https://google-analytics.com/collect').catch(function() { console.warn('tracker-blocked'); });"#,
        "</script></body></html>",
    );
    session
        .navigate(&format!("data:text/html,{}", html))
        .unwrap();

    // Eval works & reflects DOM state.
    let eval_resp = handle_request(
        &mut session,
        &parse_json(r#"{"id":1,"method":"eval","params":{"code":"21 * 2"}}"#).unwrap(),
    );
    assert_eq!(eval_resp.get_bool("ok"), Some(true));
    assert_eq!(
        eval_resp.get("result").unwrap().get_str("result"),
        Some("42")
    );

    // Console captured both boot message and blocked fetch warning.
    let cons = handle_request(&mut session, &parse_json(r#"{"cmd":"console"}"#).unwrap());
    let logs = cons
        .get("result")
        .unwrap()
        .get("logs")
        .unwrap()
        .as_array()
        .unwrap();
    assert!(logs.iter().any(|l| l.as_str().unwrap_or("").contains("booted")));
    assert!(logs
        .iter()
        .any(|l| l.as_str().unwrap_or("").contains("tracker-blocked")));

    // Clear console.
    let _ = handle_request(
        &mut session,
        &parse_json(r#"{"cmd":"console","clear":true}"#).unwrap(),
    );
    assert!(session.console_logs().is_empty());

    // Link click preventDefault keeps us on the same page and updates DOM.
    session.click_selector("#lnk").unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "JS Test");
    assert!(session.text().contains("link-blocked"));

    // Fill dispatches input event.
    session.fill_selector("#inp", "hello").unwrap();
    assert!(session.text().contains("input:hello"));

    // Form submit preventDefault keeps us on the same page and updates DOM.
    session.submit_selector("#frm").unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "JS Test");
    assert!(session.text().contains("submit-blocked"));

    // Stats report JS counters accurately.
    let stats_resp = handle_request(&mut session, &parse_json(r#"{"cmd":"stats"}"#).unwrap());
    let st = stats_resp.get("result").unwrap();
    assert_eq!(st.get_bool("js_enabled"), Some(true));
    assert!(st.get_u64("js_scripts_run").unwrap() >= 1);
    assert!(st.get_u64("js_events_dispatched").unwrap() >= 3);
    assert!(st.get_u64("js_fetch_blocked").unwrap() >= 1);
    assert!(st.get_u64("js_memory_used_bytes").unwrap() > 0);
}

#[cfg(feature = "visual")]
#[test]
fn visual_session_fetches_and_renders_local_png() {
    let png_path = unique_tmp_path("dot.png");
    let html_path = unique_tmp_path("img.html");
    let mut fb = orvix_layout::Framebuffer::new(6, 4);
    fb.clear(orvix_dom::Color { r: 220, g: 20, b: 20, a: 255 });
    fs::write(&png_path, fb.to_png()).unwrap();
    let html = format!(
        "<html><body><img src=\"{}\" alt=\"dot\" width=\"12\" height=\"8\"></body></html>",
        std::path::Path::new(&png_path)
            .file_name()
            .unwrap()
            .to_string_lossy()
    );
    fs::write(&html_path, html).unwrap();

    let mut session = BrowserSession::with_defaults();
    session
        .navigate(&format!("file://{}", html_path))
        .unwrap();
    session.ensure_layout().unwrap();
    let layout = session.layout.clone().unwrap();
    assert!(layout.commands.iter().any(|c| matches!(
        c,
        orvix_layout::RenderCommand::BlitImage { w, h, .. } if *w == 12 && *h == 8
    )));
    let bytes = session.render_screenshot_bytes("png", false).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let fb = orvix_layout::render_layout(
        &layout,
        0,
        orvix_dom::Color { r: 255, g: 255, b: 255, a: 255 },
    );
    assert!(fb.pixels.chunks_exact(4).any(|p| p[0] > 180 && p[1] < 60 && p[2] < 60));

    let _ = fs::remove_file(&png_path);
    let _ = fs::remove_file(&html_path);
}

fn spawn_reliability_site() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind reliability server");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        for stream_res in listener.incoming().take(40) {
            let Ok(mut stream) = stream_res else { break };
            let mut req_bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = req_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break usize::MAX,
                    Ok(n) => req_bytes.extend_from_slice(&chunk[..n]),
                }
            };
            if header_end == usize::MAX {
                continue;
            }
            let header_str = String::from_utf8_lossy(&req_bytes[..header_end]).into_owned();
            let content_length = header_str
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        v.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            while req_bytes.len() < header_end + 4 + content_length {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req_bytes.extend_from_slice(&chunk[..n]),
                }
            }
            let first_line = header_str.lines().next().unwrap_or("");
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("GET");
            let path = parts.next().unwrap_or("/");

            let (status, content_type, body) = match (method, path) {
                ("GET", "/module") => (
                    "200 OK",
                    "text/html; charset=utf-8",
                    r##"<!doctype html><html><head><title>Module</title></head><body>
<button id="inc" type="button">Increment</button>
<span id="count">0</span>
<script type="module">
  import { wire } from "./counter.js";
  wire();
</script>
</body></html>"##
                        .to_string(),
                ),
                ("GET", "/counter.js") => (
                    "200 OK",
                    "application/javascript",
                    r##"export function wire() {
  const btn = document.querySelector("#inc");
  const out = document.querySelector("#count");
  btn.addEventListener("click", () => {
    out.textContent = String(Number(out.textContent || "0") + 1);
  });
}"##
                    .to_string(),
                ),
                ("GET", "/shadow") => (
                    "200 OK",
                    "text/html; charset=utf-8",
                    r##"<!doctype html><html><head><title>Shadow Form</title></head><body>
<div id="host"></div>
<script>
  const host = document.getElementById("host");
  const root = host.attachShadow({ mode: "open" });
  root.innerHTML = '<form action="/shadow-ok" method="POST"><input name="user" placeholder="User"><button type="submit">Send</button></form>';
</script>
</body></html>"##
                        .to_string(),
                ),
                ("POST", "/shadow-ok") => (
                    "200 OK",
                    "text/html",
                    "<html><head><title>Shadow Submitted</title></head><body>shadow-ok</body></html>"
                        .to_string(),
                ),
                ("GET", "/conflict-form") => (
                    "200 OK",
                    "text/html; charset=utf-8",
                    r##"<!doctype html><html><head><title>Conflict Form</title></head><body>
<form action="/reject" method="POST">
  <input name="user" value="alice">
  <button type="submit">Send</button>
</form>
</body></html>"##
                        .to_string(),
                ),
                ("POST", "/reject") => (
                    "409 Conflict",
                    "text/html",
                    "<html><head><title>Rejected</title></head><body>already exists</body></html>"
                        .to_string(),
                ),
                ("GET", "/throw") => (
                    "200 OK",
                    "text/html; charset=utf-8",
                    r##"<!doctype html><html><body>
<button id="boom" type="button">Boom</button>
<script>
  document.getElementById("boom").addEventListener("click", () => { throw new Error("click exploded"); });
</script>
</body></html>"##
                        .to_string(),
                ),
                _ => (
                    "404 Not Found",
                    "text/plain",
                    "missing".to_string(),
                ),
            };
            let resp = format!(
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                status,
                content_type,
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (base_url, handle)
}

fn js_session() -> BrowserSession {
    BrowserSession::new(SessionConfig {
        enable_js: true,
        allow_http: true,
        https_only: false,
        ..SessionConfig::default()
    })
}

#[test]
fn module_script_click_increments_counter() {
    let (base, _handle) = spawn_reliability_site();
    let mut session = js_session();
    session.navigate(&format!("{}/module", base)).unwrap();
    assert!(
        session.stats().js_scripts_failed == 0,
        "module scripts should run: {:?}",
        session.stats().js_last_error
    );
    assert!(session.text().contains("0"));
    session.click_selector("#inc").unwrap();
    let count = session
        .eval_js("document.querySelector('#count').textContent")
        .unwrap();
    assert_eq!(count, "1");
    assert!(session.text().contains("1"));
}

#[test]
fn open_shadow_form_is_visible_and_submittable() {
    let (base, _handle) = spawn_reliability_site();
    let mut session = js_session();
    session.navigate(&format!("{}/shadow", base)).unwrap();
    let snap = session.snapshot.as_ref().unwrap();
    assert!(
        snap.forms.iter().any(|f| f.action.contains("/shadow-ok")),
        "snapshot should see the shadow form, forms={:?}",
        snap.forms
    );
    assert!(
        snap.elements.iter().any(|e| e.name.as_deref() == Some("user")),
        "snapshot should index the shadow input"
    );
    session.fill_selector("input[name=user]", "dana").unwrap();
    let submit_ref = session
        .snapshot
        .as_ref()
        .unwrap()
        .elements
        .iter()
        .find(|e| e.tag == "button")
        .unwrap()
        .ref_id;
    session.submit_ref(submit_ref).unwrap();
    assert_eq!(session.snapshot.as_ref().unwrap().title, "Shadow Submitted");
    assert_eq!(session.current_status, 200);
}

#[test]
fn form_submit_http_409_is_reported_as_rejection() {
    let (base, _handle) = spawn_reliability_site();
    let mut session = BrowserSession::new(SessionConfig {
        allow_http: true,
        https_only: false,
        ..SessionConfig::default()
    });
    session
        .navigate(&format!("{}/conflict-form", base))
        .unwrap();
    let submit_ref = session
        .snapshot
        .as_ref()
        .unwrap()
        .elements
        .iter()
        .find(|e| e.tag == "button")
        .unwrap()
        .ref_id;
    let err = session.submit_ref(submit_ref).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("form submission rejected: HTTP 409"),
        "unexpected submit error: {msg}"
    );
    assert_eq!(session.current_status, 409);
    assert!(!msg.contains("submitted form"));

    let req = parse_json(&format!(
        r#"{{"id":1,"method":"submit","params":{{"ref":{}}}}}"#,
        submit_ref
    ))
    .unwrap();
    // Page is now the 409 body; go back to the form and submit through JSON-RPC.
    session.back().unwrap();
    let resp = handle_request(&mut session, &req);
    assert_eq!(resp.get_bool("ok"), Some(false));
    assert_eq!(resp.get_u64("status"), Some(409));
    let err_msg = resp
        .get("error")
        .and_then(|e| e.get_str("message"))
        .unwrap_or("");
    assert!(err_msg.contains("HTTP 409"), "rpc error: {err_msg}");
}

#[test]
fn click_js_exception_is_surfaced() {
    let (base, _handle) = spawn_reliability_site();
    let mut session = js_session();
    session.navigate(&format!("{}/throw", base)).unwrap();
    let err = session.click_selector("#boom").unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("click exploded"),
        "click should surface JS exception, got: {msg}"
    );
}

fn spawn_feed_site() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind feed mock");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        for stream_res in listener.incoming().take(8) {
            let Ok(mut stream) = stream_res else { break };
            let mut req_bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = req_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break usize::MAX,
                    Ok(n) => req_bytes.extend_from_slice(&chunk[..n]),
                }
            };
            if header_end == usize::MAX {
                continue;
            }
            let header_str = String::from_utf8_lossy(&req_bytes[..header_end]).into_owned();
            let first_line = header_str.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("/");
            let (status, content_type, body) = if path.starts_with("/api/?f=latest") {
                (
                    "200 OK",
                    "application/json",
                    r#"{"Show A - 01":{"show":"Show A","episode":"01","time":"New"}}"#.to_string(),
                )
            } else if path.starts_with("/api/?f=schedule") {
                (
                    "200 OK",
                    "application/json",
                    r#"{"tz":"UTC","schedule":[{"title":"PSYREN","time":"14:30"}]}"#.to_string(),
                )
            } else {
                (
                    "200 OK",
                    "text/html; charset=utf-8",
                    r#"<!doctype html>
<html><body>
  <h2>Airtime today</h2>
  <table id="schedule-table"></table>
  <h2>New and hot</h2>
  <table id="releases-table"></table>
  <script>
    document.addEventListener("DOMContentLoaded", function () {
      var timezone = Intl.DateTimeFormat().resolvedOptions().timeZone;
      function fill(tableId, rowsHtml) {
        document.getElementById(tableId).innerHTML = rowsHtml;
      }
      var xhr1 = new XMLHttpRequest();
      xhr1.open("GET", "/api/?f=schedule&tz=" + timezone);
      xhr1.onreadystatechange = function () {
        if (xhr1.readyState === 4 && xhr1.status === 200) {
          var data = JSON.parse(xhr1.responseText);
          var html = "";
          for (var i = 0; i < data.schedule.length; i++) {
            html += "<tr><td>" + data.schedule[i].title + "</td><td>" + data.schedule[i].time + "</td></tr>";
          }
          fill("schedule-table", html);
        }
      };
      xhr1.send();
      fetch("/api/?f=latest&tz=" + timezone)
        .then(function (r) { return r.json(); })
        .then(function (data) {
          var html = "";
          Object.keys(data).forEach(function (key) {
            html += "<tr><td>" + data[key].show + " — " + data[key].episode + "</td><td>" + data[key].time + "</td></tr>";
          });
          fill("releases-table", html);
        });
    });
  </script>
</body></html>"#
                        .to_string(),
                )
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (base_url, handle)
}

#[test]
fn compat_js_populates_xhr_and_fetch_feed_tables() {
    let (base, _handle) = spawn_feed_site();
    let mut cfg = SessionConfig::for_profile(RuntimeProfile::Compat);
    cfg.viewport = (1280, 720);
    cfg.js_timeout_ms = 2000;
    let mut session = BrowserSession::new(cfg);
    session.navigate(&base).unwrap();
    let text = session.text().to_string();
    assert!(
        text.contains("PSYREN") && text.contains("14:30"),
        "XHR schedule feed should populate Airtime today, text={text}"
    );
    assert!(
        text.contains("Show A") && text.contains("01"),
        "fetch latest feed should populate New and hot, text={text}"
    );
    let stats = session.stats();
    assert!(stats.js_enabled);
    assert_eq!(stats.js_scripts_failed, 0, "feed scripts should run: {:?}", stats.js_last_error);
}

#[test]
fn stateless_session_skips_history_and_shares_compiled_css_cache() {
    let shared_dns = crate::SharedDnsCache::default();
    let shared_css = BrowserSession::new_shared_stylesheet_cache();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind css cache test server");
    let addr = listener.local_addr().unwrap();
    let base = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (ct, body) = if req.starts_with("GET /style.css ") {
                    ("text/css", "h1 { color: #123456; }")
                } else {
                    (
                        "text/html",
                        r#"<!doctype html><html><head><link rel="stylesheet" href="/style.css"></head><body><h1>Hi</h1></body></html>"#,
                    )
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let mut cfg = SessionConfig::for_profile(RuntimeProfile::Privacy);
    cfg.keep_history = false;
    let mut s1 = BrowserSession::new(cfg);
    s1.set_shared_caches(shared_dns.clone(), shared_css.clone());
    s1.navigate(&format!("{base}/p1")).unwrap();
    assert!(s1.history.is_empty(), "keep_history=false must not retain history");
    assert_eq!(shared_css.lock().unwrap().len(), 1, "compiled stylesheet should be cached");
    assert_eq!(shared_dns.lock().unwrap().len(), 1, "DNS should be cached");
    handle.join().unwrap();
}

#[test]
fn ai_profile_skips_css_cascade_and_restyles_lazily_on_layout() {
    let cfg = SessionConfig::for_profile(RuntimeProfile::Ai);
    assert!(!cfg.fetch_stylesheets);
    assert!(cfg.skip_css_cascade);
    assert!(cfg.main_only);
    assert!(!cfg.enable_js);

    let mut session = BrowserSession::new(cfg);
    assert!(session.skip_css_cascade);

    let html = "data:text/html,<style>.x{color:red}</style><main><p class='price'>$19</p><div style='display:none'>SECRET</div><p>Main body copy long enough for extraction.</p></main><nav>NAV_SKIP</nav>";
    let snap = session.navigate(html).unwrap();
    assert!(snap.text.contains("$19"));
    assert!(!snap.text.contains("SECRET"), "inline display:none should stay hidden");
    assert!(!snap.text.contains("NAV_SKIP"), "main_only should strip nav boilerplate");
    assert!(
        session.styles_skipped,
        "AI profile should skip full CSS cascade when no external CSS or JS runs"
    );

    let (sel_text, sel_md) = session.extract_selector(".price");
    assert!(sel_text.contains("$19"));
    assert!(sel_md.contains("$19"));
    assert!(!sel_text.contains("Main body"));

    session.ensure_layout().unwrap();
    assert!(
        !session.styles_skipped,
        "ensure_layout must lazily apply styles when layout/screenshot is requested"
    );

    session
        .navigate("data:text/html,<div id='__next'></div><script src='/app.js'></script>")
        .unwrap();
    assert!(session.is_spa_shell());
}

#[test]
fn dom_only_fast_path_works_without_snapshot() {
    let mut cfg = SessionConfig::for_profile(RuntimeProfile::Ai);
    cfg.keep_history = false;
    let mut session = BrowserSession::new(cfg);
    session
        .navigate_no_snapshot(
            "data:text/html,<head><title>Fast Title</title></head><body><main><p>Body text long enough for main content extraction to succeed cleanly.</p><p class='price'>$77</p><a href='https://example.org/next'>Next Link</a></main><nav><a href='https://example.org/skip'>Skip</a></nav></body>",
        )
        .unwrap();
    assert!(session.snapshot.is_none(), "navigate_no_snapshot must not build snapshot");
    assert_eq!(session.document_title(), "Fast Title");
    let links = session.links_only();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].1, "https://example.org/next");
    let (sel_text, _) = session.extract_selector(".price");
    assert!(sel_text.contains("$77"));
}

#[test]
fn http_scrape_endpoint_returns_structured_json_and_chunks() {
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let addr = format!("127.0.0.1:{}", port);
    let addr_srv = addr.clone();

    let server_thread = thread::spawn(move || {
        let mut s = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Ai));
        run_http_server(&mut s, &addr_srv, None).unwrap();
    });

    let mut connected = false;
    for _ in 0..50 {
        if TcpStream::connect(&addr).is_ok() {
            connected = true;
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(connected, "server did not start listening");

    fn raw_req(addr: &str, req: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    fn split_http_body(resp: &str) -> &str {
        resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
    }

    // Missing 'url' returns 400.
    let bad_body = r#"{"selector":".price"}"#;
    let bad_resp = raw_req(
        &addr,
        &format!(
            "POST /scrape HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            bad_body.len(),
            bad_body
        ),
    );
    assert!(bad_resp.starts_with("HTTP/1.1 400"), "got {bad_resp}");

    // Valid scrape with selector, max_chars, and chunking.
    let ok_body = r#"{"url":"data:text/html,<head><title>Scrape</title><meta name='description' content='Demo'></head><body><main><p class='price'>$49.99</p><p>Extra paragraph that should be excluded by selector.</p></main></body>","selector":".price","chunk":4}"#;
    let ok_resp = raw_req(
        &addr,
        &format!(
            "POST /scrape HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            ok_body.len(),
            ok_body
        ),
    );
    assert!(ok_resp.starts_with("HTTP/1.1 200"), "got {ok_resp}");
    let json = parse_json(split_http_body(&ok_resp)).unwrap();
    assert_eq!(json.get_bool("ok"), Some(true));
    assert_eq!(json.get_str("title"), Some("Scrape"));
    assert_eq!(json.get_bool("spa_shell"), Some(false));
    let md = json.get_str("markdown").unwrap();
    assert!(md.contains("$49.99"), "md={md}");
    assert!(!md.contains("Extra paragraph"), "selector should filter output: {md}");
    assert_eq!(
        json.get("meta").unwrap().get_str("description"),
        Some("Demo")
    );
    assert!(json.get("chunks").unwrap().as_array().unwrap().len() >= 1);
    assert!(json.get_u64("elapsed_ms").is_some());
    assert!(json.get_u64("rss_kb").is_some());

    // max_tokens truncation works without selector.
    let trunc_body = r#"{"url":"data:text/html,<main><p>ABCDEFGHIJKLMNOPQRSTUVWXYZ</p></main>","max_tokens":2}"#;
    let trunc_resp = raw_req(
        &addr,
        &format!(
            "POST /scrape HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            trunc_body.len(),
            trunc_body
        ),
    );
    assert!(trunc_resp.starts_with("HTTP/1.1 200"), "got {trunc_resp}");
    let trunc_json = parse_json(split_http_body(&trunc_resp)).unwrap();
    let trunc_md = trunc_json.get_str("markdown").unwrap();
    assert!(
        trunc_md.trim_start().starts_with("ABCDEFGH"),
        "max_tokens=2 => first 8 chars kept, got {trunc_md:?}"
    );
    assert!(
        !trunc_md.contains("IJKLMN") && trunc_md.contains("[truncated]"),
        "expected truncation marker after 8 chars, got {trunc_md:?}"
    );

    // Stop server cleanly.
    let quit_body = r#"{"cmd":"quit"}"#;
    let quit_resp = raw_req(
        &addr,
        &format!(
            "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            quit_body.len(),
            quit_body
        ),
    );
    assert!(quit_resp.starts_with("HTTP/1.1 200"), "got {quit_resp}");
    server_thread.join().unwrap();
}

#[test]
fn http_batch_endpoint_and_conditional_navigate_304() {
    // 1. Conditional navigate skips re-parsing on HTTP 304 and captures ETag / Last-Modified.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_srv = listener.local_addr().unwrap();
    let srv_handle = thread::spawn(move || {
        for i in 0..2 {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let resp = if i == 0 {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nETag: \"abc\"\r\nLast-Modified: Wed, 01 Jan 2025 00:00:00 GMT\r\nContent-Length: 44\r\nConnection: close\r\n\r\n<html><head><title>C</title></head>hi</html>"
                } else {
                    assert!(req.contains("if-none-match: \"abc\""), "missing etag: {req}");
                    "HTTP/1.1 304 Not Modified\r\nETag: \"abc\"\r\nConnection: close\r\n\r\n"
                };
                let _ = s.write_all(resp.as_bytes());
            }
        }
    });
    let mut sess = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Ai));
    let url = format!("http://127.0.0.1:{}/doc", addr_srv.port());
    sess.navigate(&url).unwrap();
    assert_eq!(sess.last_etag.as_deref(), Some("\"abc\""));
    assert_eq!(
        sess.last_modified.as_deref(),
        Some("Wed, 01 Jan 2025 00:00:00 GMT")
    );
    let updated = sess
        .navigate_conditional(&url, sess.last_etag.clone().as_deref(), sess.last_modified.clone().as_deref())
        .unwrap();
    srv_handle.join().unwrap();
    assert!(!updated, "HTTP 304 must return Ok(false)");

    // 2. Warm POST /batch endpoint scrapes multiple URLs in parallel and preserves order.
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let addr = format!("127.0.0.1:{}", port);
    let addr_srv2 = addr.clone();
    let server_thread = thread::spawn(move || {
        let mut s = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Ai));
        run_http_server(&mut s, &addr_srv2, None).unwrap();
    });
    for _ in 0..50 {
        if TcpStream::connect(&addr).is_ok() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    fn raw_req(addr: &str, req: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }
    let body = r#"{"urls":["data:text/html,<title>One</title><p>first</p>","data:text/html,<title>Two</title><p>second</p>"],"jobs":2}"#;
    let resp = raw_req(
        &addr,
        &format!(
            "POST /batch HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        ),
    );
    assert!(resp.starts_with("HTTP/1.1 200"), "got {resp}");
    let json = parse_json(resp.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(json.get_bool("ok"), Some(true));
    assert_eq!(json.get_u64("count"), Some(2));
    let arr = json.get("results").unwrap().as_array().unwrap();
    assert_eq!(arr[0].get_str("title"), Some("One"));
    assert_eq!(arr[1].get_str("title"), Some("Two"));

    let quit = r#"{"cmd":"quit"}"#;
    let _ = raw_req(
        &addr,
        &format!(
            "POST /rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            quit.len(),
            quit
        ),
    );
    server_thread.join().unwrap();
}

#[test]
fn captcha_detection_and_manual_token_injection() {
    let html = r#"<html><head><title>Verify</title></head><body><div class="g-recaptcha" data-sitekey="SITE_KEY_1" data-callback="onCaptcha"></div><textarea name="g-recaptcha-response"></textarea><script>function onCaptcha(t){window.__cap = t;}</script></body></html>"#;
    let cfg = SessionConfig {
        enable_js: true,
        ..SessionConfig::for_profile(RuntimeProfile::Compat)
    };
    let mut session = BrowserSession::new(cfg);
    session
        .navigate(&format!("data:text/html,{}", html))
        .unwrap();
    let det = session.detect_captcha().expect("captcha detected");
    assert_eq!(det.kind.as_str(), "recaptcha_v2");
    assert_eq!(det.sitekey.as_deref(), Some("SITE_KEY_1"));
    let (_, warnings, _) = session.navigation_warnings();
    assert!(warnings.iter().any(|w| w == "captcha_detected"), "warnings={warnings:?}");

    let res = session
        .solve_captcha(None, None, Some("MANUAL_TOKEN"))
        .expect("manual token injected");
    assert_eq!(res.get_str("provider"), Some("manual"));
    assert_eq!(res.get_bool("injected"), Some(true));
    assert!(session.last_captcha_result.is_some());
    let (_, warnings, _) = session.navigation_warnings();
    assert!(warnings.iter().any(|w| w == "captcha_solved"), "warnings={warnings:?}");
    let cap = session.eval_js("window.__cap").unwrap();
    assert_eq!(cap, "MANUAL_TOKEN");
}

#[test]
fn cookie_jar_persistence_through_session_config() {
    let path = unique_tmp_path("cookies.txt");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    {
        let cfg = SessionConfig {
            cookie_jar_path: Some(path.clone()),
            ..SessionConfig::for_profile(RuntimeProfile::Compat)
        };
        let mut session = BrowserSession::new(cfg);
        let url = orvix_net::Url::parse("https://example.org/").unwrap();
        session.client.cookies.set_cookie_at(
            "session=persisted",
            &url,
            "example.org",
            true,
            now,
        );
        session.navigate("data:text/html,<p>save</p>").unwrap();
    }
    let cfg = SessionConfig {
        cookie_jar_path: Some(path.clone()),
        ..SessionConfig::for_profile(RuntimeProfile::Compat)
    };
    let session = BrowserSession::new(cfg);
    let url = orvix_net::Url::parse("https://example.org/").unwrap();
    let header = session
        .client
        .cookies
        .cookie_header_for_at(&url, "example.org", true, true, now)
        .unwrap_or_default();
    assert!(header.contains("session=persisted"), "header={header}");
    let _ = fs::remove_file(&path);
}

#[test]
fn session_propagates_proxy_rate_limit_and_shared_jar() {
    let proxy = orvix_net::ProxyConfig::parse("http://127.0.0.1:3128").unwrap();
    let cfg = SessionConfig {
        proxy: Some(proxy.clone()),
        rate_limit_ms: 150,
        ..SessionConfig::for_profile(RuntimeProfile::Compat)
    };
    let mut a = BrowserSession::new(cfg.clone());
    let mut b = BrowserSession::new(cfg);

    assert_eq!(a.client.policy.proxy.as_ref(), Some(&proxy));
    assert_eq!(a.client.policy.rate_limit_ms, 150);
    assert_eq!(a.client.proxy(), Some(&proxy));

    // Cookie jars are shared explicitly across sessions, and rate limiter clones alias the same instance.
    let jar = orvix_net::CookieJar::new();
    let url = orvix_net::Url::parse("https://example.org/").unwrap();
    jar.set_cookie_at("shared=yes", &url, "example.org", true, 1_700_000_000);
    a.set_shared_cookie_jar(jar.clone());
    b.set_shared_cookie_jar(jar);
    let header = b
        .client
        .cookies
        .cookie_header_for_at(&url, "example.org", true, true, 1_700_000_000)
        .unwrap();
    assert!(header.contains("shared=yes"), "header={header}");

    let shared_rate = a.rate_limiter();
    b.set_shared_rate_limiter(shared_rate.clone());
    assert!(std::sync::Arc::ptr_eq(&shared_rate, &b.rate_limiter()));
    assert_eq!(shared_rate.min_interval().as_millis(), 150);
}
