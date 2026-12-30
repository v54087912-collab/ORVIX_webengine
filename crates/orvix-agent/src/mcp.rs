//! Model Context Protocol (MCP) stdio server built on `BrowserSession`.
//!
//! Speaks newline-delimited JSON-RPC 2.0 on stdin/stdout. Diagnostics belong on
//! stderr so stdout stays reserved for MCP messages.

use std::io::{self, BufRead, Write};

use crate::json::{parse_json, stringify, JsonValue};
use crate::protocol::handle_request;
use crate::session::BrowserSession;

/// Latest MCP protocol version this server implements.
pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";

/// Protocol versions accepted during `initialize` negotiation.
pub const MCP_SUPPORTED_VERSIONS: &[&str] =
    &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Maximum accepted stdin line / Content-Length body (16 MiB).
pub const MAX_MCP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

const JSONRPC_PARSE_ERROR: i64 = -32700;
const JSONRPC_INVALID_REQUEST: i64 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
const JSONRPC_INVALID_PARAMS: i64 = -32602;

/// MCP session wrapping a live `BrowserSession`.
pub struct McpServer<'a> {
    session: &'a mut BrowserSession,
    initialize_received: bool,
    protocol_version: String,
}

impl<'a> McpServer<'a> {
    pub fn new(session: &'a mut BrowserSession) -> Self {
        Self::new_borrowed(session)
    }

    fn new_borrowed(session: &'a mut BrowserSession) -> Self {
        Self {
            session,
            initialize_received: false,
            protocol_version: MCP_PROTOCOL_VERSION.to_string(),
        }
    }

    pub fn session(&self) -> &BrowserSession {
        self.session
    }

    pub fn session_mut(&mut self) -> &mut BrowserSession {
        self.session
    }

    pub fn protocol_version(&self) -> &str {
        &self.protocol_version
    }

    /// Handle one parsed JSON-RPC message. Notifications return `None`.
    pub fn handle_message(&mut self, msg: &JsonValue) -> Option<JsonValue> {
        if msg.as_array().is_some() {
            return Some(jsonrpc_error(
                None,
                JSONRPC_INVALID_REQUEST,
                "batch requests are not supported",
            ));
        }
        if msg.as_object().is_none() {
            return Some(jsonrpc_error(
                None,
                JSONRPC_INVALID_REQUEST,
                "JSON-RPC message must be an object",
            ));
        }

        if let Some(version) = msg.get_str("jsonrpc") {
            if version != "2.0" {
                return Some(jsonrpc_error(
                    msg.get("id").cloned(),
                    JSONRPC_INVALID_REQUEST,
                    "jsonrpc must be \"2.0\"",
                ));
            }
        }

        let id = msg.get("id").cloned();
        let is_notification = id.is_none();
        let Some(method) = msg.get_str("method") else {
            if is_notification {
                return None;
            }
            return Some(jsonrpc_error(id, JSONRPC_INVALID_REQUEST, "missing method"));
        };

        if is_notification {
            self.handle_notification(method);
            return None;
        }

        let params = msg.get("params");
        match method {
            "initialize" => Some(self.handle_initialize(id, params)),
            "ping" => Some(jsonrpc_result(
                id,
                JsonValue::object(Vec::<(String, JsonValue)>::new()),
            )),
            "tools/list" => Some(self.handle_tools_list(id)),
            "tools/call" => Some(self.handle_tools_call(id, params)),
            other => Some(jsonrpc_error(
                id,
                JSONRPC_METHOD_NOT_FOUND,
                format!("method not found: {}", other),
            )),
        }
    }

    fn handle_notification(&mut self, _method: &str) {
        // notifications/initialized and other notifications produce no response.
    }

    fn handle_initialize(
        &mut self,
        id: Option<JsonValue>,
        params: Option<&JsonValue>,
    ) -> JsonValue {
        let requested = params
            .and_then(|p| p.get_str("protocolVersion"))
            .unwrap_or(MCP_PROTOCOL_VERSION);
        let negotiated = if MCP_SUPPORTED_VERSIONS.iter().any(|v| *v == requested) {
            requested.to_string()
        } else {
            MCP_PROTOCOL_VERSION.to_string()
        };
        self.protocol_version = negotiated.clone();
        self.initialize_received = true;

        jsonrpc_result(
            id,
            JsonValue::object(vec![
                ("protocolVersion", JsonValue::string(negotiated)),
                (
                    "capabilities",
                    JsonValue::object(vec![(
                        "tools",
                        JsonValue::object(vec![("listChanged", JsonValue::Bool(false))]),
                    )]),
                ),
                (
                    "serverInfo",
                    JsonValue::object(vec![
                        ("name", JsonValue::string("orvix")),
                        ("title", JsonValue::string("orvix MCP browser")),
                        ("version", JsonValue::string(env!("CARGO_PKG_VERSION"))),
                    ]),
                ),
                (
                    "instructions",
                    JsonValue::string(
                        "Drive a headless orvix session. Call navigate first (supports wait_for_selector, wait_for_text, wait_until, auto_captcha, and per-call js_mem_mb/js_timeout_ms overrides), then snapshot/extract_data/click/fill/submit. solve_captcha solves or injects a manual CAPTCHA token; without a solver key, screenshots + fill/click remain available for manual solving. Default profile is compat (sandboxed JS on, 64MB soft / 256MB auto-escalate); pass --profile privacy for JS off. screenshot returns a clean viewport PNG with is_blank detection unless path is set; pass chrome=true to include the URL/status bar.",
                    ),
                ),
            ]),
        )
    }

    fn handle_tools_list(&self, id: Option<JsonValue>) -> JsonValue {
        if !self.initialize_received {
            return jsonrpc_error(id, JSONRPC_INVALID_REQUEST, "server not initialized");
        }
        jsonrpc_result(
            id,
            JsonValue::object(vec![("tools", JsonValue::Array(tool_definitions()))]),
        )
    }

    fn handle_tools_call(
        &mut self,
        id: Option<JsonValue>,
        params: Option<&JsonValue>,
    ) -> JsonValue {
        if !self.initialize_received {
            return jsonrpc_error(id, JSONRPC_INVALID_REQUEST, "server not initialized");
        }
        let Some(params) = params else {
            return jsonrpc_error(id, JSONRPC_INVALID_PARAMS, "tools/call requires params");
        };
        if params.as_object().is_none() {
            return jsonrpc_error(
                id,
                JSONRPC_INVALID_PARAMS,
                "tools/call params must be an object",
            );
        }
        let Some(name) = params.get_str("name") else {
            return jsonrpc_error(
                id,
                JSONRPC_INVALID_PARAMS,
                "tools/call requires string 'name'",
            );
        };
        if !is_known_tool(name) {
            return jsonrpc_error(
                id,
                JSONRPC_INVALID_PARAMS,
                format!("unknown tool: {}", name),
            );
        }

        let empty_args = JsonValue::object(Vec::<(String, JsonValue)>::new());
        let arguments = match params.get("arguments") {
            None | Some(JsonValue::Null) => &empty_args,
            Some(args) if args.as_object().is_some() => args,
            Some(_) => {
                return jsonrpc_error(
                    id,
                    JSONRPC_INVALID_PARAMS,
                    "tools/call 'arguments' must be an object",
                );
            }
        };

        if let Err(msg) = validate_tool_arguments(name, arguments) {
            return jsonrpc_error(id, JSONRPC_INVALID_PARAMS, msg);
        }

        jsonrpc_result(id, self.dispatch_tool(name, arguments))
    }

    fn dispatch_tool(&mut self, name: &str, arguments: &JsonValue) -> JsonValue {
        if name == "screenshot" {
            return self.dispatch_screenshot(arguments);
        }

        let req = JsonValue::object(vec![
            ("method", JsonValue::string(name)),
            ("params", arguments.clone()),
        ]);
        let resp = handle_request(&mut self.session, &req);
        if resp.get_bool("ok") == Some(true) {
            let result = resp.get("result").cloned().unwrap_or(JsonValue::Null);
            tool_success_json(&result)
        } else {
            let message = resp
                .get("error")
                .and_then(|e| e.get_str("message"))
                .unwrap_or("tool execution failed");
            let mut err = tool_error(message);
            if name == "submit" {
                if let Some(status) = resp.get_u64("status") {
                    if let JsonValue::Object(entries) = &mut err {
                        entries.push((
                            "structuredContent".to_string(),
                            JsonValue::object(vec![
                                ("ok", JsonValue::Bool(false)),
                                ("status", JsonValue::Number(status as f64)),
                                ("message", JsonValue::string(message)),
                            ]),
                        ));
                    }
                }
            }
            err
        }
    }

    fn dispatch_screenshot(&mut self, arguments: &JsonValue) -> JsonValue {
        let with_chrome = arguments.get_bool("chrome").unwrap_or(false);
        if let Some(path) = arguments.get_str("path") {
            if path.trim().is_empty() {
                return tool_error("screenshot path must not be empty");
            }
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            match self
                .session
                .render_screenshot_bytes_with_meta(&ext, with_chrome)
            {
                Ok((bytes, is_blank)) => {
                    if let Some(parent) = std::path::Path::new(path).parent() {
                        if !parent.as_os_str().is_empty() {
                            if let Err(err) = std::fs::create_dir_all(parent) {
                                return tool_error(err.to_string());
                            }
                        }
                    }
                    if let Err(err) = std::fs::write(path, &bytes) {
                        return tool_error(err.to_string());
                    }
                    let mut fields = vec![
                        ("path", JsonValue::string(path)),
                        ("bytes", JsonValue::Number(bytes.len() as f64)),
                        ("is_blank", JsonValue::Bool(is_blank)),
                    ];
                    if is_blank {
                        fields.push((
                            "warning",
                            JsonValue::string("screenshot appears blank (uniform color)"),
                        ));
                    }
                    tool_success_json(&JsonValue::object(fields))
                }
                Err(err) => tool_error(err.to_string()),
            }
        } else {
            match self
                .session
                .render_screenshot_bytes_with_meta("png", with_chrome)
            {
                Ok((png, is_blank)) => {
                    let encoded = base64_encode(&png);
                    let mut content = vec![JsonValue::object(vec![
                        ("type", JsonValue::string("image")),
                        ("data", JsonValue::string(encoded)),
                        ("mimeType", JsonValue::string("image/png")),
                    ])];
                    if is_blank {
                        content.push(JsonValue::object(vec![
                            ("type", JsonValue::string("text")),
                            (
                                "text",
                                JsonValue::string(
                                    "Warning: screenshot appears blank (uniform color; page may be empty or JS failed to render).",
                                ),
                            ),
                        ]));
                    }
                    JsonValue::object(vec![
                        ("content", JsonValue::Array(content)),
                        (
                            "structuredContent",
                            JsonValue::object(vec![("is_blank", JsonValue::Bool(is_blank))]),
                        ),
                        ("isError", JsonValue::Bool(false)),
                    ])
                }
                Err(err) => tool_error(err.to_string()),
            }
        }
    }
}

/// Run the MCP stdio loop until stdin closes.
pub fn run_mcp_stdio_loop(session: &mut BrowserSession) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_mcp_loop(session, stdin.lock(), stdout.lock())
}

/// Run the MCP loop over arbitrary buffered input/output streams.
pub fn run_mcp_loop<R: BufRead, W: Write>(
    session: &mut BrowserSession,
    mut reader: R,
    mut writer: W,
) -> io::Result<()> {
    let mut server = McpServer::new_borrowed(session);
    loop {
        match read_mcp_message(&mut reader)? {
            None => break,
            Some(McpIncoming::ParseError(message)) => {
                write_mcp_message(
                    &mut writer,
                    &jsonrpc_error(None, JSONRPC_PARSE_ERROR, message),
                )?;
            }
            Some(McpIncoming::Message(msg)) => {
                if let Some(resp) = server.handle_message(&msg) {
                    write_mcp_message(&mut writer, &resp)?;
                }
            }
        }
    }
    Ok(())
}

enum McpIncoming {
    Message(JsonValue),
    ParseError(String),
}

fn read_mcp_message<R: BufRead>(reader: &mut R) -> io::Result<Option<McpIncoming>> {
    loop {
        let mut first = String::new();
        let n = reader.read_line(&mut first)?;
        if n == 0 {
            return Ok(None);
        }
        if first.len() > MAX_MCP_MESSAGE_BYTES {
            return Ok(Some(McpIncoming::ParseError(
                "MCP message exceeds 16 MiB limit".into(),
            )));
        }
        let trimmed = first.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Optional LSP-style Content-Length framing used by some older MCP clients.
        if trimmed.to_ascii_lowercase().starts_with("content-length:") {
            return read_content_length_message(reader, trimmed);
        }

        return Ok(Some(parse_mcp_payload(trimmed)));
    }
}

fn read_content_length_message<R: BufRead>(
    reader: &mut R,
    first_header: &str,
) -> io::Result<Option<McpIncoming>> {
    let mut content_length = parse_content_length(first_header);
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(Some(McpIncoming::ParseError(
                "unexpected EOF in Content-Length headers".into(),
            )));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if trimmed.to_ascii_lowercase().starts_with("content-length:") {
            content_length = parse_content_length(trimmed);
        }
    }
    let Some(len) = content_length else {
        return Ok(Some(McpIncoming::ParseError(
            "missing or invalid Content-Length".into(),
        )));
    };
    if len > MAX_MCP_MESSAGE_BYTES {
        return Ok(Some(McpIncoming::ParseError(
            "MCP message exceeds 16 MiB limit".into(),
        )));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    match std::str::from_utf8(&buf) {
        Ok(text) => Ok(Some(parse_mcp_payload(text.trim()))),
        Err(_) => Ok(Some(McpIncoming::ParseError(
            "MCP message is not valid UTF-8".into(),
        ))),
    }
}

fn parse_content_length(header: &str) -> Option<usize> {
    header
        .split_once(':')
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
}

fn parse_mcp_payload(payload: &str) -> McpIncoming {
    match parse_json(payload) {
        Ok(msg) => McpIncoming::Message(msg),
        Err(err) => McpIncoming::ParseError(err.to_string()),
    }
}

fn write_mcp_message<W: Write>(writer: &mut W, msg: &JsonValue) -> io::Result<()> {
    let line = stringify(msg);
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn jsonrpc_result(id: Option<JsonValue>, result: JsonValue) -> JsonValue {
    JsonValue::object(vec![
        ("jsonrpc", JsonValue::string("2.0")),
        ("id", id.unwrap_or(JsonValue::Null)),
        ("result", result),
    ])
}

fn jsonrpc_error(id: Option<JsonValue>, code: i64, message: impl Into<String>) -> JsonValue {
    JsonValue::object(vec![
        ("jsonrpc", JsonValue::string("2.0")),
        ("id", id.unwrap_or(JsonValue::Null)),
        (
            "error",
            JsonValue::object(vec![
                ("code", JsonValue::Number(code as f64)),
                ("message", JsonValue::string(message)),
            ]),
        ),
    ])
}

fn tool_success_json(result: &JsonValue) -> JsonValue {
    let text = stringify(result);
    JsonValue::object(vec![
        (
            "content",
            JsonValue::Array(vec![JsonValue::object(vec![
                ("type", JsonValue::string("text")),
                ("text", JsonValue::string(text)),
            ])]),
        ),
        ("structuredContent", result.clone()),
        ("isError", JsonValue::Bool(false)),
    ])
}

fn tool_error(message: impl Into<String>) -> JsonValue {
    let message = message.into();
    JsonValue::object(vec![
        (
            "content",
            JsonValue::Array(vec![JsonValue::object(vec![
                ("type", JsonValue::string("text")),
                ("text", JsonValue::string(message)),
            ])]),
        ),
        ("isError", JsonValue::Bool(true)),
    ])
}

fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        "navigate"
            | "back"
            | "forward"
            | "reload"
            | "snapshot"
            | "click"
            | "fill"
            | "submit"
            | "extract_links"
            | "extract_text"
            | "extract_data"
            | "set_viewport"
            | "screenshot"
            | "eval"
            | "console"
            | "wait_timers"
            | "stats"
            | "cookies_clear"
            | "solve_captcha"
            | "block_domain"
            | "search"
    )
}

fn validate_tool_arguments(name: &str, args: &JsonValue) -> Result<(), String> {
    match name {
        "navigate" => {
            require_str(args, "url")?;
            if let Some(wu) = args.get_str("wait_until") {
                match wu.trim().to_ascii_lowercase().as_str() {
                    "load" | "timers_idle" | "content_ready" => {}
                    other => {
                        return Err(format!(
                            "invalid wait_until '{}': expected load, timers_idle, or content_ready",
                            other
                        ));
                    }
                }
            }
        }
        "click" => {
            if args.get_usize("ref").is_none()
                && args.get_str("selector").is_none()
                && args.get_str("text").is_none()
            {
                return Err("click requires 'ref', 'selector', or 'text'".into());
            }
        }
        "fill" => {
            require_str(args, "value")?;
            if args.get_usize("ref").is_none() && args.get_str("selector").is_none() {
                return Err("fill requires 'ref' or 'selector'".into());
            }
        }
        "submit" => {
            if args.get_usize("ref").is_none() && args.get_str("selector").is_none() {
                return Err("submit requires 'ref' or 'selector'".into());
            }
        }
        "set_viewport" => {
            if args.get_u64("width").is_none() || args.get_u64("height").is_none() {
                return Err("set_viewport requires positive integer 'width' and 'height'".into());
            }
        }
        "eval" => {
            if args.get_str("code").is_none() && args.get_str("expression").is_none() {
                return Err("eval requires 'code' or 'expression'".into());
            }
        }
        "solve_captcha" => {
            if let Some(kind) = args.get_str("kind") {
                if !kind.trim().is_empty() && crate::captcha::CaptchaKind::parse(kind).is_none() {
                    return Err(format!(
                        "unsupported captcha kind '{}' (expected recaptcha_v2, recaptcha_v3, hcaptcha, turnstile, or cloudflare_challenge)",
                        kind
                    ));
                }
            }
        }
        "block_domain" => {
            let domain = require_str(args, "domain")?;
            if domain.trim().is_empty() {
                return Err("block_domain requires non-empty 'domain'".into());
            }
        }
        "search" => {
            let query = require_str(args, "query")?;
            if query.trim().is_empty() {
                return Err("search requires non-empty 'query'".into());
            }
        }
        "snapshot" => {
            if let Some(format) = args.get_str("format") {
                match format.to_ascii_lowercase().as_str() {
                    "json" | "agent" | "text" | "markdown" | "md" => {}
                    other => {
                        return Err(format!(
                            "unsupported snapshot format '{}' (expected json|agent|text|markdown)",
                            other
                        ));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn require_str<'a>(args: &'a JsonValue, key: &str) -> Result<&'a str, String> {
    args.get_str(key)
        .ok_or_else(|| format!("missing required string '{}'", key))
}

fn schema_object(properties: Vec<(&str, JsonValue)>, required: &[&str]) -> JsonValue {
    let mut entries = vec![
        ("type".to_string(), JsonValue::string("object")),
        (
            "properties".to_string(),
            JsonValue::Object(
                properties
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
        ),
    ];
    if !required.is_empty() {
        entries.push((
            "required".to_string(),
            JsonValue::Array(required.iter().map(|s| JsonValue::string(*s)).collect()),
        ));
    }
    JsonValue::Object(entries)
}

fn schema_string(description: &str) -> JsonValue {
    JsonValue::object(vec![
        ("type", JsonValue::string("string")),
        ("description", JsonValue::string(description)),
    ])
}

fn schema_integer(description: &str) -> JsonValue {
    JsonValue::object(vec![
        ("type", JsonValue::string("integer")),
        ("description", JsonValue::string(description)),
    ])
}

fn schema_boolean(description: &str) -> JsonValue {
    JsonValue::object(vec![
        ("type", JsonValue::string("boolean")),
        ("description", JsonValue::string(description)),
    ])
}

fn empty_schema() -> JsonValue {
    JsonValue::object(vec![
        ("type", JsonValue::string("object")),
        ("additionalProperties", JsonValue::Bool(false)),
    ])
}

fn tool(name: &str, description: &str, input_schema: JsonValue) -> JsonValue {
    JsonValue::object(vec![
        ("name", JsonValue::string(name)),
        ("description", JsonValue::string(description)),
        ("inputSchema", input_schema),
    ])
}

fn tool_definitions() -> Vec<JsonValue> {
    vec![
        tool(
            "navigate",
            "Navigate the current session to a URL (https, file://, data:, or http when allowed). Returns page title/status, rendered flag, JS error/warnings, fallback_data when blank/failed, and optional smart wait status.",
            schema_object(
                vec![
                    ("url", schema_string("Absolute or relative URL to open")),
                    ("wait_for_selector", schema_string("Optional CSS selector to wait for after load")),
                    ("wait_for_text", schema_string("Optional text substring to wait for after load")),
                    ("wait_until", schema_string("Optional wait mode: load (default), timers_idle, or content_ready")),
                    ("wait_timeout_ms", schema_integer("Optional wait condition timeout in ms (max 30000)")),
                    ("js_mem_mb", schema_integer("Optional per-call QuickJS soft memory limit override in MB")),
                    ("js_mem_max_mb", schema_integer("Optional per-call QuickJS OOM auto-escalate ceiling override in MB")),
                    (
                        "js_timeout_ms",
                        schema_integer("Optional per-call QuickJS execution timeout override in ms"),
                    ),
                    (
                        "auto_captcha",
                        schema_boolean(
                            "If true and a solver key is configured, auto-solve CAPTCHA after load",
                        ),
                    ),
                ],
                &["url"],
            ),
        ),
        tool(
            "back",
            "Go back one step in session history.",
            empty_schema(),
        ),
        tool(
            "forward",
            "Go forward one step in session history.",
            empty_schema(),
        ),
        tool(
            "reload",
            "Reload the current URL.",
            empty_schema(),
        ),
        tool(
            "snapshot",
            "Return the current page snapshot. format=json (default) returns structured page data; agent|text|markdown return formatted content.",
            schema_object(
                vec![(
                    "format",
                    schema_string("Snapshot format: json, agent, text, or markdown (default json)"),
                )],
                &[],
            ),
        ),
        tool(
            "click",
            "Click an interactive element by snapshot ref, CSS selector, or visible text.",
            schema_object(
                vec![
                    ("ref", schema_integer("Snapshot element reference id")),
                    ("selector", schema_string("CSS selector of the element to click")),
                    ("text", schema_string("Visible text of the element to click")),
                ],
                &[],
            ),
        ),
        tool(
            "fill",
            "Fill an input, textarea, select, checkbox, or radio by snapshot ref or CSS selector.",
            schema_object(
                vec![
                    ("ref", schema_integer("Snapshot element reference id")),
                    ("selector", schema_string("CSS selector of the field to fill")),
                    ("value", schema_string("Value to enter, or true/false/toggle for checkboxes")),
                ],
                &["value"],
            ),
        ),
        tool(
            "submit",
            "Submit the form associated with a snapshot ref or CSS selector.",
            schema_object(
                vec![
                    ("ref", schema_integer("Snapshot element reference id inside the form")),
                    ("selector", schema_string("CSS selector of an element inside the form")),
                ],
                &[],
            ),
        ),
        tool(
            "extract_links",
            "Extract hyperlinks from the current page.",
            empty_schema(),
        ),
        tool(
            "extract_text",
            "Extract visible plain text from the current page.",
            empty_schema(),
        ),
        tool(
            "extract_data",
            "Extract zero-JS structured metadata (description, canonical, OG tags, JSON-LD, embedded JSON), markdown, links, warnings, and optional RAG chunks.",
            schema_object(
                vec![
                    ("chunk", schema_integer("Optional target chunk size in characters to split markdown into RAG chunks")),
                    ("max_chars", schema_integer("Optional max characters to keep in markdown")),
                ],
                &[],
            ),
        ),
        tool(
            "set_viewport",
            "Set the layout viewport used for screenshots.",
            schema_object(
                vec![
                    ("width", schema_integer("Viewport width in CSS pixels")),
                    ("height", schema_integer("Viewport height in CSS pixels")),
                ],
                &["width", "height"],
            ),
        ),
        tool(
            "screenshot",
            "Capture a PNG screenshot of the current page. Returns MCP image content by default, or writes a .png/.ppm file when path is set.",
            schema_object(
                vec![
                    (
                        "path",
                        schema_string("Optional output path (.png or .ppm). When omitted, returns a base64 PNG image."),
                    ),
                    (
                        "chrome",
                        schema_boolean("If true, draw the browser chrome bar (default false)"),
                    ),
                ],
                &[],
            ),
        ),
        tool(
            "eval",
            "Evaluate JavaScript in the current page. Requires JS (--js or --profile compat).",
            schema_object(
                vec![
                    ("code", schema_string("JavaScript source to evaluate")),
                    ("expression", schema_string("Alias for code")),
                ],
                &[],
            ),
        ),
        tool(
            "console",
            "Return captured console messages from the current JS session.",
            schema_object(
                vec![("clear", schema_boolean("If true, clear the console buffer after reading"))],
                &[],
            ),
        ),
        tool(
            "wait_timers",
            "Wait for due JavaScript timers and flush them. Requires JS.",
            schema_object(
                vec![("ms", schema_integer("Maximum wait in milliseconds (capped at 2000)"))],
                &[],
            ),
        ),
        tool(
            "stats",
            "Return session, privacy, DOM, JS, and memory statistics.",
            empty_schema(),
        ),
        tool(
            "cookies_clear",
            "Clear in-memory cookies and JS storage for this session.",
            empty_schema(),
        ),
        tool(
            "solve_captcha",
            "Detect and solve the CAPTCHA on the current page using the configured provider (CapSolver/2Captcha), or inject a manually supplied 'token'. Returns detection and injection details.",
            schema_object(
                vec![
                    (
                        "kind",
                        schema_string(
                            "Optional override: recaptcha_v2, recaptcha_v3, hcaptcha, turnstile, or cloudflare_challenge",
                        ),
                    ),
                    ("sitekey", schema_string("Optional sitekey override")),
                    (
                        "token",
                        schema_string("Optional manually solved response token to inject"),
                    ),
                ],
                &[],
            ),
        ),
        tool(
            "block_domain",
            "Add a domain to this session's privacy blocklist.",
            schema_object(
                vec![("domain", schema_string("Domain name to block"))],
                &["domain"],
            ),
        ),
        tool(
            "search",
            "Search the web with zero API keys via DuckDuckGo HTML (default) or a custom SearXNG JSON endpoint.",
            schema_object(
                vec![
                    ("query", schema_string("Search query string")),
                    ("limit", schema_integer("Maximum number of results to return (1..=50, default 15)")),
                    ("search_url", schema_string("Optional SearXNG /search endpoint URL returning JSON")),
                ],
                &["query"],
            ),
        ),
    ]
}

/// Encode bytes as standard Base64 with padding.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    match input.len() - i {
        1 => {
            let n = (input[i] as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}
