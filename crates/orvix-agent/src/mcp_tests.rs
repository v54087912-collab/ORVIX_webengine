use std::io::Cursor;

use orvix_net::RuntimeProfile;

use crate::json::{parse_json, JsonValue};
use crate::mcp::{base64_encode, run_mcp_loop, McpServer, MCP_PROTOCOL_VERSION};
use crate::session::{BrowserSession, SessionConfig};

fn data_page(title: &str, body: &str) -> String {
    format!(
        "data:text/html,<html><head><title>{}</title></head><body>{}</body></html>",
        title, body
    )
}

fn rpc(id: i64, method: &str, params: Option<JsonValue>) -> JsonValue {
    let mut entries = vec![
        ("jsonrpc", JsonValue::string("2.0")),
        ("id", JsonValue::Number(id as f64)),
        ("method", JsonValue::string(method)),
    ];
    if let Some(p) = params {
        entries.push(("params", p));
    }
    JsonValue::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn notify(method: &str) -> JsonValue {
    JsonValue::object(vec![
        ("jsonrpc", JsonValue::string("2.0")),
        ("method", JsonValue::string(method)),
    ])
}

fn initialize(server: &mut McpServer<'_>, version: &str) -> JsonValue {
    server
        .handle_message(&rpc(
            1,
            "initialize",
            Some(JsonValue::object(vec![
                ("protocolVersion", JsonValue::string(version)),
                (
                    "capabilities",
                    JsonValue::object(Vec::<(String, JsonValue)>::new()),
                ),
                (
                    "clientInfo",
                    JsonValue::object(vec![
                        ("name", JsonValue::string("orvix-test")),
                        ("version", JsonValue::string("0")),
                    ]),
                ),
            ])),
        ))
        .expect("initialize must return a response")
}

fn call_tool(server: &mut McpServer<'_>, id: i64, name: &str, arguments: JsonValue) -> JsonValue {
    server
        .handle_message(&rpc(
            id,
            "tools/call",
            Some(JsonValue::object(vec![
                ("name", JsonValue::string(name)),
                ("arguments", arguments),
            ])),
        ))
        .expect("tools/call must return a response")
}

fn result_text(resp: &JsonValue) -> String {
    resp.get("result")
        .and_then(|r| r.get("content"))
        .and_then(JsonValue::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get_str("text"))
        .unwrap_or("")
        .to_string()
}

fn decode_base64(input: &str) -> Vec<u8> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in bytes {
        let v = val(b).expect("valid base64");
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

#[test]
fn base64_encode_matches_known_vectors() {
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(b"f"), "Zg==");
    assert_eq!(base64_encode(b"fo"), "Zm8=");
    assert_eq!(base64_encode(b"foo"), "Zm9v");
    assert_eq!(base64_encode(b"Orvix"), "T3J2aXg=");
}

#[test]
fn mcp_initialize_ping_list_and_initialized_notification() {
    let mut session = BrowserSession::with_defaults();
    let mut server = McpServer::new(&mut session);

    let init = initialize(&mut server, "2024-11-05");
    assert_eq!(init.get_str("jsonrpc"), Some("2.0"));
    assert_eq!(init.get_u64("id"), Some(1));
    let result = init.get("result").unwrap();
    assert_eq!(result.get_str("protocolVersion"), Some("2024-11-05"));
    assert!(result.get("capabilities").unwrap().get("tools").is_some());
    assert_eq!(
        result.get("serverInfo").unwrap().get_str("name"),
        Some("orvix")
    );

    assert!(server
        .handle_message(&notify("notifications/initialized"))
        .is_none());

    let ping = server.handle_message(&rpc(2, "ping", None)).unwrap();
    assert_eq!(ping.get("result").unwrap().as_object().unwrap().len(), 0);

    let listed = server
        .handle_message(&rpc(
            3,
            "tools/list",
            Some(JsonValue::object(Vec::<(String, JsonValue)>::new())),
        ))
        .unwrap();
    let tools = listed
        .get("result")
        .unwrap()
        .get("tools")
        .unwrap()
        .as_array()
        .unwrap();
    let names: Vec<&str> = tools.iter().filter_map(|t| t.get_str("name")).collect();
    for expected in [
        "navigate",
        "snapshot",
        "click",
        "fill",
        "submit",
        "eval",
        "screenshot",
        "back",
        "forward",
        "extract_links",
        "extract_text",
        "extract_data",
    ] {
        assert!(names.contains(&expected), "missing tool {}", expected);
    }
    for tool in tools {
        let schema = tool.get("inputSchema").unwrap();
        assert_eq!(schema.get_str("type"), Some("object"));
        assert!(tool.get_str("description").unwrap().len() > 8);
    }
}

#[test]
fn mcp_unknown_protocol_version_falls_back_to_latest() {
    let mut session = BrowserSession::with_defaults();
    let mut server = McpServer::new(&mut session);
    let init = initialize(&mut server, "1999-01-01");
    assert_eq!(
        init.get("result").unwrap().get_str("protocolVersion"),
        Some(MCP_PROTOCOL_VERSION)
    );
}

#[test]
fn mcp_tools_require_initialize_and_reject_unknown_or_invalid_params() {
    let mut session = BrowserSession::with_defaults();
    let mut server = McpServer::new(&mut session);

    let early = server.handle_message(&rpc(1, "tools/list", None)).unwrap();
    assert_eq!(early.get("error").unwrap().get_i64("code"), Some(-32600));

    initialize(&mut server, MCP_PROTOCOL_VERSION);
    let _ = server.handle_message(&notify("notifications/initialized"));

    let unknown = call_tool(
        &mut server,
        2,
        "not_a_tool",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    assert_eq!(unknown.get("error").unwrap().get_i64("code"), Some(-32602));
    assert!(unknown
        .get("error")
        .unwrap()
        .get_str("message")
        .unwrap()
        .contains("unknown tool"));

    let missing_url = call_tool(
        &mut server,
        3,
        "navigate",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    assert_eq!(
        missing_url.get("error").unwrap().get_i64("code"),
        Some(-32602)
    );

    let bad_args = server
        .handle_message(&rpc(
            4,
            "tools/call",
            Some(JsonValue::object(vec![
                ("name", JsonValue::string("navigate")),
                ("arguments", JsonValue::string("nope")),
            ])),
        ))
        .unwrap();
    assert_eq!(bad_args.get("error").unwrap().get_i64("code"), Some(-32602));

    let missing_method = server.handle_message(&rpc(5, "no/such", None)).unwrap();
    assert_eq!(
        missing_method.get("error").unwrap().get_i64("code"),
        Some(-32601)
    );
}

#[test]
fn mcp_navigate_snapshot_interact_and_screenshot() {
    let mut session = BrowserSession::with_defaults();
    let mut server = McpServer::new(&mut session);
    initialize(&mut server, MCP_PROTOCOL_VERSION);
    let _ = server.handle_message(&notify("notifications/initialized"));

    let page = data_page(
        "Home",
        "<h1>Hello MCP</h1><a href='data:text/html,<title>Next</title><p>n</p>'>Go</a><form action='data:text/html,<title>Done</title><p>submitted</p>'><input name='q' value=''><button type='submit'>Send</button></form>",
    );
    let nav = call_tool(
        &mut server,
        10,
        "navigate",
        JsonValue::object(vec![("url", JsonValue::string(&page))]),
    );
    assert_eq!(nav.get("result").unwrap().get_bool("isError"), Some(false));
    assert!(result_text(&nav).contains("Home"));

    let snap = call_tool(
        &mut server,
        11,
        "snapshot",
        JsonValue::object(vec![("format", JsonValue::string("agent"))]),
    );
    assert_eq!(snap.get("result").unwrap().get_bool("isError"), Some(false));
    assert!(result_text(&snap).contains("Hello MCP"));

    let links = call_tool(
        &mut server,
        12,
        "extract_links",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    assert!(result_text(&links).contains("Go"));

    let text = call_tool(
        &mut server,
        13,
        "extract_text",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    assert!(result_text(&text).contains("Hello MCP"));

    let fill = call_tool(
        &mut server,
        14,
        "fill",
        JsonValue::object(vec![
            ("selector", JsonValue::string("input[name=q]")),
            ("value", JsonValue::string("mcp")),
        ]),
    );
    assert_eq!(fill.get("result").unwrap().get_bool("isError"), Some(false));

    let shot = call_tool(
        &mut server,
        15,
        "screenshot",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    let content = shot
        .get("result")
        .unwrap()
        .get("content")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(content[0].get_str("type"), Some("image"));
    assert_eq!(content[0].get_str("mimeType"), Some("image/png"));
    let png = decode_base64(content[0].get_str("data").unwrap());
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

    let shot_path = format!(
        "/tmp/orvix_mcp_shot_{}_{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let saved = call_tool(
        &mut server,
        150,
        "screenshot",
        JsonValue::object(vec![("path", JsonValue::string(&shot_path))]),
    );
    assert_eq!(
        saved.get("result").unwrap().get_bool("isError"),
        Some(false)
    );
    let saved_bytes = std::fs::read(&shot_path).unwrap();
    assert!(saved_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let _ = std::fs::remove_file(&shot_path);

    let click = call_tool(
        &mut server,
        16,
        "click",
        JsonValue::object(vec![("text", JsonValue::string("Go"))]),
    );
    assert_eq!(
        click.get("result").unwrap().get_bool("isError"),
        Some(false)
    );
    let after = call_tool(
        &mut server,
        17,
        "snapshot",
        JsonValue::object(vec![("format", JsonValue::string("json"))]),
    );
    assert!(result_text(&after).contains("Next"));

    let back = call_tool(
        &mut server,
        18,
        "back",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    assert_eq!(back.get("result").unwrap().get_bool("isError"), Some(false));

    let submit = call_tool(
        &mut server,
        19,
        "submit",
        JsonValue::object(vec![("selector", JsonValue::string("input[name=q]"))]),
    );
    assert_eq!(
        submit.get("result").unwrap().get_bool("isError"),
        Some(false)
    );
    assert!(result_text(&submit).contains("Done"));
}

#[test]
fn mcp_tool_execution_failure_sets_is_error() {
    let mut session = BrowserSession::with_defaults();
    let mut server = McpServer::new(&mut session);
    initialize(&mut server, MCP_PROTOCOL_VERSION);

    let snap = call_tool(
        &mut server,
        2,
        "snapshot",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    assert!(snap.get("error").is_none());
    assert_eq!(snap.get("result").unwrap().get_bool("isError"), Some(true));
    assert!(result_text(&snap).contains("no document"));
}

#[test]
fn mcp_privacy_and_compat_profiles_control_eval() {
    let html = data_page("JS", "<p id='out'>before</p>");

    let mut privacy = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Privacy));
    {
        let mut server = McpServer::new(&mut privacy);
        initialize(&mut server, MCP_PROTOCOL_VERSION);
        let nav = call_tool(
            &mut server,
            2,
            "navigate",
            JsonValue::object(vec![("url", JsonValue::string(&html))]),
        );
        assert_eq!(nav.get("result").unwrap().get_bool("isError"), Some(false));
        let eval = call_tool(
            &mut server,
            3,
            "eval",
            JsonValue::object(vec![("code", JsonValue::string("1+1"))]),
        );
        assert_eq!(eval.get("result").unwrap().get_bool("isError"), Some(true));
        assert!(
            result_text(&eval)
                .to_ascii_lowercase()
                .contains("javascript")
                || result_text(&eval).contains("disabled")
                || result_text(&eval).contains("JS")
        );
        let stats = call_tool(
            &mut server,
            4,
            "stats",
            JsonValue::object(Vec::<(String, JsonValue)>::new()),
        );
        assert!(result_text(&stats).contains("\"js_enabled\":false"));
    }

    let mut compat = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Compat));
    {
        let mut server = McpServer::new(&mut compat);
        initialize(&mut server, MCP_PROTOCOL_VERSION);
        let nav = call_tool(
            &mut server,
            2,
            "navigate",
            JsonValue::object(vec![("url", JsonValue::string(&html))]),
        );
        assert_eq!(nav.get("result").unwrap().get_bool("isError"), Some(false));
        let eval = call_tool(
            &mut server,
            3,
            "eval",
            JsonValue::object(vec![("code", JsonValue::string("1+1"))]),
        );
        assert_eq!(eval.get("result").unwrap().get_bool("isError"), Some(false));
        assert!(result_text(&eval).contains("2"));
        let stats = call_tool(
            &mut server,
            4,
            "stats",
            JsonValue::object(Vec::<(String, JsonValue)>::new()),
        );
        assert!(result_text(&stats).contains("\"js_enabled\":true"));
    }
}

#[test]
fn mcp_stdio_loop_newline_and_content_length_framing() {
    let mut session = BrowserSession::with_defaults();
    let init = stringify_line(&rpc(
        1,
        "initialize",
        Some(JsonValue::object(vec![(
            "protocolVersion",
            JsonValue::string(MCP_PROTOCOL_VERSION),
        )])),
    ));
    let initialized = stringify_line(&notify("notifications/initialized"));
    let ping = stringify_line(&rpc(2, "ping", None));
    let list = stringify_line(&rpc(
        3,
        "tools/list",
        Some(JsonValue::object(Vec::<(String, JsonValue)>::new())),
    ));
    let input = format!("{}{}{}{}", init, initialized, ping, list);
    let mut output = Vec::new();
    run_mcp_loop(&mut session, Cursor::new(input.into_bytes()), &mut output).unwrap();
    let stdout = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = stdout.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(
        lines.len(),
        3,
        "notification must not produce a response: {}",
        stdout
    );
    for line in &lines {
        let parsed = parse_json(line).unwrap();
        assert_eq!(parsed.get_str("jsonrpc"), Some("2.0"));
        assert!(parsed.get("result").is_some());
    }

    let mut session = BrowserSession::with_defaults();
    let body = stringify(&rpc(
        1,
        "initialize",
        Some(JsonValue::object(vec![(
            "protocolVersion",
            JsonValue::string("2025-03-26"),
        )])),
    ));
    let framed = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
    let mut output = Vec::new();
    run_mcp_loop(&mut session, Cursor::new(framed.into_bytes()), &mut output).unwrap();
    let stdout = String::from_utf8(output).unwrap();
    let parsed = parse_json(stdout.trim()).unwrap();
    assert_eq!(
        parsed.get("result").unwrap().get_str("protocolVersion"),
        Some("2025-03-26")
    );
}

#[test]
fn mcp_stdio_parse_error_is_jsonrpc() {
    let mut session = BrowserSession::with_defaults();
    let mut output = Vec::new();
    run_mcp_loop(
        &mut session,
        Cursor::new(b"{not json\n".to_vec()),
        &mut output,
    )
    .unwrap();
    let parsed = parse_json(String::from_utf8(output).unwrap().trim()).unwrap();
    assert_eq!(parsed.get("error").unwrap().get_i64("code"), Some(-32700));
}

#[test]
fn mcp_search_tool_uses_searxng_and_preserves_page() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        let body = r#"{"results":[{"title":"Alpha","url":"https://alpha.example/","content":"First hit"},{"title":"Beta","url":"https://beta.example/","content":"Second hit"}]}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).unwrap();
    });

    let mut session = BrowserSession::new(SessionConfig::for_profile(RuntimeProfile::Ai));
    let mut server = McpServer::new(&mut session);
    let _ = initialize(&mut server, MCP_PROTOCOL_VERSION);

    let list_resp = server
        .handle_message(&rpc(2, "tools/list", None))
        .expect("tools/list response");
    let tools = list_resp
        .get("result")
        .unwrap()
        .get("tools")
        .unwrap()
        .as_array()
        .unwrap();
    assert!(tools.len() >= 19, "expected >=19 tools, got {}", tools.len());
    assert!(tools.iter().any(|t| t.get_str("name") == Some("search")));

    let nav = call_tool(
        &mut server,
        3,
        "navigate",
        JsonValue::object(vec![("url", JsonValue::string(data_page("Keep", "<p>stay</p>")))]),
    );
    assert_eq!(nav.get("result").unwrap().get_bool("isError"), Some(false));

    let bad = call_tool(
        &mut server,
        4,
        "search",
        JsonValue::object(vec![("query", JsonValue::string("   "))]),
    );
    assert!(bad.get("error").is_some());

    let ok = call_tool(
        &mut server,
        5,
        "search",
        JsonValue::object(vec![
            ("query", JsonValue::string("rust")),
            ("limit", JsonValue::Number(1.0)),
            (
                "search_url",
                JsonValue::string(format!("http://127.0.0.1:{}/search", addr.port())),
            ),
        ]),
    );
    handle.join().unwrap();
    assert_eq!(ok.get("result").unwrap().get_bool("isError"), Some(false));
    let parsed = parse_json(&result_text(&ok)).unwrap();
    assert_eq!(parsed.get_str("engine"), Some("searxng"));
    assert_eq!(parsed.get_usize("count"), Some(1));
    assert_eq!(
        parsed
            .get("results")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .get_str("url"),
        Some("https://alpha.example/")
    );

    let ext = call_tool(
        &mut server,
        6,
        "extract_text",
        JsonValue::object(Vec::<(String, JsonValue)>::new()),
    );
    assert!(result_text(&ext).contains("stay"));
}

#[test]
fn mcp_smart_navigate_wait_fallback_and_extract_data() {
    let mut cfg = SessionConfig::for_profile(RuntimeProfile::Compat);
    cfg.keep_history = false;
    let mut session = BrowserSession::new(cfg);
    let mut server = McpServer::new(&mut session);
    initialize(&mut server, MCP_PROTOCOL_VERSION);

    // 1. wait_for_selector waits for timer-injected DOM content.
    let delayed_url = "data:text/html,<head><meta name='description' content='Delayed SPA'><meta property='og:title' content='OG Delayed'></head><body><div id='root'></div><script>setTimeout(()=>{const el=document.createElement('p');el.id='ready';el.textContent='LOADED_OK';document.getElementById('root').appendChild(el);},40);</script></body>";
    let nav = call_tool(
        &mut server,
        10,
        "navigate",
        JsonValue::object(vec![
            ("url", JsonValue::string(delayed_url)),
            ("wait_for_selector", JsonValue::string("#ready")),
            ("wait_timeout_ms", JsonValue::Number(1000.0)),
            ("js_mem_mb", JsonValue::Number(32.0)),
            ("js_timeout_ms", JsonValue::Number(4000.0)),
        ]),
    );
    let nav_res = parse_json(&result_text(&nav)).unwrap();
    assert_eq!(nav_res.get_bool("wait_satisfied"), Some(true));
    assert_eq!(nav_res.get_bool("rendered"), Some(true));

    // 2. extract_data returns structured metadata and RAG chunks.
    let data = call_tool(
        &mut server,
        11,
        "extract_data",
        JsonValue::object(vec![("chunk", JsonValue::Number(50.0))]),
    );
    let data_res = parse_json(&result_text(&data)).unwrap();
    assert_eq!(data_res.get_bool("rendered"), Some(true));
    assert_eq!(
        data_res
            .get("meta")
            .unwrap()
            .get_str("description"),
        Some("Delayed SPA")
    );
    assert!(data_res.get("chunks").unwrap().as_array().unwrap().len() >= 1);

    // 3. Failed/empty JS page includes fallback_data automatically.
    let broken_url = "data:text/html,<head><meta name='description' content='Fallback Meta'><meta property='og:title' content='OG Fallback'></head><body><script>throw new Error('spa_crash');</script></body>";
    let broken = call_tool(
        &mut server,
        12,
        "navigate",
        JsonValue::object(vec![("url", JsonValue::string(broken_url))]),
    );
    let broken_res = parse_json(&result_text(&broken)).unwrap();
    assert_eq!(broken_res.get_bool("rendered"), Some(false));
    assert!(broken_res
        .get_str("js_error")
        .unwrap_or("")
        .contains("spa_crash"));
    assert_eq!(
        broken_res
            .get("fallback_data")
            .unwrap()
            .get_str("description"),
        Some("Fallback Meta")
    );
}

fn stringify_line(value: &JsonValue) -> String {
    format!("{}\n", crate::json::stringify(value))
}

fn stringify(value: &JsonValue) -> String {
    crate::json::stringify(value)
}
