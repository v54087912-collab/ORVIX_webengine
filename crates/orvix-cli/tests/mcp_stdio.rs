use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn spawn_mcp(args: &[&str]) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_orvix"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn orvix mcp")
}

fn write_rpc(stdin: &mut impl Write, line: &str) {
    stdin.write_all(line.as_bytes()).unwrap();
    stdin.write_all(b"\n").unwrap();
    stdin.flush().unwrap();
}

fn read_json_line(stdout: &mut impl BufRead) -> String {
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    line
}

#[test]
fn mcp_cli_stdio_privacy_and_compat_handshake() {
    for (args, expect_js) in [
        (&["mcp"][..], true),
        (&["mcp", "--profile", "compat"][..], true),
        (&["mcp", "--profile", "privacy"][..], false),
        (&["--profile", "privacy", "mcp", "--no-js"][..], false),
        (&["mcp", "--no-js"][..], false),
    ] {
        let mut child = spawn_mcp(args);
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());

        write_rpc(
            &mut stdin,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"cli-test","version":"0"}}}"#,
        );
        let init = read_json_line(&mut stdout);
        assert!(init.contains(r#""jsonrpc":"2.0""#), "{}", init);
        assert!(
            init.contains(r#""protocolVersion":"2025-11-25""#),
            "{}",
            init
        );
        assert!(init.contains(r#""tools""#), "{}", init);
        assert!(
            !init.contains("orvix:"),
            "stdout must stay MCP-only: {}",
            init
        );

        write_rpc(
            &mut stdin,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        write_rpc(
            &mut stdin,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        );
        let listed = read_json_line(&mut stdout);
        assert!(listed.contains(r#""name":"navigate""#), "{}", listed);
        assert!(listed.contains(r#""name":"extract_data""#), "{}", listed);
        assert!(listed.contains(r#""name":"screenshot""#), "{}", listed);

        write_rpc(
            &mut stdin,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"navigate","arguments":{"url":"data:text/html,<html><head><title>Cli</title></head><body><p>ok</p></body></html>"}}}"#,
        );
        let nav = read_json_line(&mut stdout);
        assert!(nav.contains(r#""isError":false"#), "{}", nav);
        assert!(nav.contains("Cli"), "{}", nav);
        assert!(nav.contains("rendered"), "{}", nav);
        assert!(nav.contains("warnings"), "{}", nav);

        write_rpc(
            &mut stdin,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"eval","arguments":{"code":"1+1"}}}"#,
        );
        let eval = read_json_line(&mut stdout);
        if expect_js {
            assert!(eval.contains(r#""isError":false"#), "{}", eval);
            assert!(eval.contains('2'), "{}", eval);
        } else {
            assert!(eval.contains(r#""isError":true"#), "{}", eval);
        }

        write_rpc(
            &mut stdin,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"screenshot","arguments":{}}}"#,
        );
        let shot = read_json_line(&mut stdout);
        assert!(shot.contains(r#""type":"image""#), "{}", shot);
        assert!(shot.contains(r#""mimeType":"image/png""#), "{}", shot);
        assert!(shot.contains(r#""is_blank""#), "{}", shot);

        drop(stdin);
        let status = child.wait().unwrap();
        assert!(status.success());
    }
}

#[test]
fn mcp_cli_help_mentions_subcommand() {
    let output = Command::new(env!("CARGO_BIN_EXE_orvix"))
        .arg("--help")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("orvix mcp"));
    assert!(stdout.contains("stdio MCP"));
}
