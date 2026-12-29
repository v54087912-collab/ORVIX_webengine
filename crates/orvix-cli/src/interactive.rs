//! Interactive terminal browser mode (single-key TTY & piped line-command prompt).

use std::io::{self, BufRead, Write};

use crate::render::{
    format_header, format_interactive_text, format_links, format_stats, save_screenshot,
};
use crate::term::{read_command_line, read_key, Key, RawModeGuard};
use orvix_agent::BrowserSession;
use orvix_dom::format_agent_snapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Text,
    Markdown,
    Agent,
}

impl ViewMode {
    fn next(self) -> Self {
        match self {
            Self::Text => Self::Markdown,
            Self::Markdown => Self::Agent,
            Self::Agent => Self::Text,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Agent => "agent",
        }
    }
}

pub fn run_interactive(
    session: &mut BrowserSession,
    initial_url: Option<&str>,
    gui_requested: bool,
) -> Result<(), String> {
    if gui_requested {
        match crate::gui::run_gui(session, initial_url) {
            Ok(()) => return Ok(()),
            Err(_) => {
                eprintln!(
                    "orvix: --gui could not start a graphical window.\n\
                     Tip: use `orvix --headless --screenshot preview.png <url>` for a rendered PNG preview.\n\
                     Continuing in interactive terminal mode."
                );
            }
        }
    }

    let mut view = ViewMode::Text;
    let mut scroll: usize = 0;

    if let Some(url) = initial_url {
        match session.navigate(url) {
            Ok(_) => {
                print_page(session, view, scroll);
            }
            Err(e) => {
                eprintln!("error loading '{}': {}", url, e);
            }
        }
    } else {
        print_welcome();
    }

    let guard = RawModeGuard::enter();
    if guard.is_active() {
        run_tty_loop(session, &mut view, &mut scroll);
    } else {
        run_line_loop(session, &mut view, &mut scroll);
    }
    Ok(())
}

fn print_welcome() {
    println!("orvix {} — zero-Google, privacy-first minimal browser", env!("CARGO_PKG_VERSION"));
    println!("Defaults: compat profile | JS ON | HTTP allowed | tracker blocker OFF | no telemetry | in-memory cookies");
    println!("Privacy: pass --profile privacy for HTTPS-only, tracker blocking, and JS off.");
    println!("Commands: g <url> | <N>/c <ref> | f <ref> <val> | s <ref> | js <expr> | console | wait [ms] | b | fw | r | l | p <file.png> | t | info | clear | q");
}

fn print_command_help() {
    println!(
        "\
Commands:
  g <url>            Navigate to URL (supports https://, file://, data:, localhost http://)
  <N> or c <ref>     Click interactive element [N]
  f <ref> <value>    Fill input/textarea/checkbox [ref]
  s <ref>            Submit form containing element [ref]
  js <expr>          Evaluate JavaScript expression (requires --js)
  console [clear]    Print (or clear) captured JS console logs
  wait [ms]          Flush JS timers up to ms (default: 100, requires --js)
  b                  Back in session history
  fw                 Forward in session history
  r                  Reload current page
  l                  List numbered links
  p <file.png|.ppm>  Save a viewport screenshot (no chrome bar)
  t                  Toggle view mode (text / markdown / agent)
  info | stats       Show security, privacy, JS, DOM, and RSS memory stats
  clear              Clear in-memory cookies (and JS storage when --js)
  h | help | ?       Show this command list
  q | quit           Quit"
    );
}

fn render_view_content(session: &BrowserSession, view: ViewMode) -> String {
    let Some(ref snap) = session.snapshot else {
        return "(no page loaded — use `g <url>` to navigate)\n".to_string();
    };
    match view {
        ViewMode::Text => format_interactive_text(snap),
        ViewMode::Markdown => {
            let mut s = snap.markdown.clone();
            if !s.ends_with('\n') {
                s.push('\n');
            }
            s
        }
        ViewMode::Agent => {
            let mut s = format_agent_snapshot(snap);
            if !s.ends_with('\n') {
                s.push('\n');
            }
            s
        }
    }
}

fn print_page(session: &BrowserSession, view: ViewMode, scroll: usize) {
    let header = format_header(
        &session.current_url,
        session.current_status,
        session.is_tls,
        session.was_upgraded_https,
        session.client.stats.blocked_requests,
        session.js.is_some(),
    );
    let rule = "=".repeat(header.len().clamp(40, 80));
    println!("\n{}", rule);
    println!("{} | view: {}", header, view.as_str());
    println!("{}", rule);

    let body = render_view_content(session, view);
    let lines: Vec<&str> = body.lines().collect();
    if scroll == 0 {
        for line in &lines {
            println!("{}", line);
        }
    } else {
        let start = scroll.min(lines.len());
        for line in &lines[start..] {
            println!("{}", line);
        }
        if start > 0 {
            println!("-- scrolled from line {} of {} --", start + 1, lines.len());
        }
    }
    let _ = io::stdout().flush();
}

fn run_tty_loop(session: &mut BrowserSession, view: &mut ViewMode, scroll: &mut usize) {
    loop {
        print!("\n[{}] orvix (key or ':' cmd)> ", view.as_str());
        let _ = io::stdout().flush();

        let key = match read_key() {
            Ok(k) => k,
            Err(_) => break,
        };

        match key {
            Key::Eof | Key::Char('q') | Key::Char('Q') => {
                println!("q");
                break;
            }
            Key::Char('b') | Key::Char('B') => {
                println!("b");
                exec_command(session, "b", view, scroll);
            }
            Key::Char('r') | Key::Char('R') => {
                println!("r");
                exec_command(session, "r", view, scroll);
            }
            Key::Char('l') | Key::Char('L') => {
                println!("l");
                exec_command(session, "l", view, scroll);
            }
            Key::Char('t') | Key::Char('T') => {
                println!("t");
                exec_command(session, "t", view, scroll);
            }
            Key::Char('i') | Key::Char('I') => {
                println!("info");
                exec_command(session, "info", view, scroll);
            }
            Key::Char('h') | Key::Char('?') => {
                println!("help");
                print_command_help();
            }
            Key::Down | Key::Char('j') => {
                *scroll = scroll.saturating_add(5);
                print_page(session, *view, *scroll);
            }
            Key::Up | Key::Char('k') => {
                *scroll = scroll.saturating_sub(5);
                print_page(session, *view, *scroll);
            }
            Key::PageDown | Key::Char(' ') => {
                *scroll = scroll.saturating_add(20);
                print_page(session, *view, *scroll);
            }
            Key::PageUp | Key::Char('u') => {
                *scroll = scroll.saturating_sub(20);
                print_page(session, *view, *scroll);
            }
            Key::Char(':') | Key::Char('/') => {
                println!();
                if let Ok(Some(cmd)) = read_command_line(":", "") {
                    if !exec_command(session, &cmd, view, scroll) {
                        break;
                    }
                }
            }
            Key::Char(c) if c.is_ascii_digit() || matches!(c, 'g' | 'c' | 'f' | 's' | 'p') => {
                println!();
                let seed = c.to_string();
                if let Ok(Some(cmd)) = read_command_line(":", &seed) {
                    if !exec_command(session, &cmd, view, scroll) {
                        break;
                    }
                }
            }
            Key::Enter => {
                println!();
            }
            _ => {}
        }
    }
}

fn run_line_loop(session: &mut BrowserSession, view: &mut ViewMode, scroll: &mut usize) {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut line = String::new();

    loop {
        print!("orvix> ");
        let _ = io::stdout().flush();
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let cmd = line.trim();
                if cmd.is_empty() {
                    continue;
                }
                if !exec_command(session, cmd, view, scroll) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

/// Executes one interactive command. Returns `false` if the session should quit.
fn exec_command(
    session: &mut BrowserSession,
    raw: &str,
    view: &mut ViewMode,
    scroll: &mut usize,
) -> bool {
    let cmd = raw.trim();
    if cmd.is_empty() {
        return true;
    }

    if cmd == "q" || cmd == "quit" || cmd == "exit" {
        return false;
    }
    if cmd == "b" || cmd == "back" {
        match session.back() {
            Ok(_) => {
                *scroll = 0;
                print_page(session, *view, *scroll);
            }
            Err(e) => eprintln!("back: {}", e),
        }
        return true;
    }
    if cmd == "fw" || cmd == "forward" {
        match session.forward() {
            Ok(_) => {
                *scroll = 0;
                print_page(session, *view, *scroll);
            }
            Err(e) => eprintln!("forward: {}", e),
        }
        return true;
    }
    if cmd == "r" || cmd == "reload" {
        match session.reload() {
            Ok(_) => {
                *scroll = 0;
                print_page(session, *view, *scroll);
            }
            Err(e) => eprintln!("reload: {}", e),
        }
        return true;
    }
    if cmd == "l" || cmd == "links" {
        if let Some(ref snap) = session.snapshot {
            print!("{}", format_links(snap));
        } else {
            println!("(no page loaded)");
        }
        return true;
    }
    if cmd == "t" || cmd == "toggle" {
        *view = view.next();
        *scroll = 0;
        println!("view: {}", view.as_str());
        print_page(session, *view, *scroll);
        return true;
    }
    if cmd == "info" || cmd == "stats" {
        print!("{}", format_stats(session));
        return true;
    }
    if cmd == "clear" {
        session.clear_cookies();
        println!("in-memory cookies cleared.");
        return true;
    }
    if cmd == "h" || cmd == "help" || cmd == "?" {
        print_command_help();
        return true;
    }

    // Numeric shorthand: `1`, `2`, ..., `N` clicks ref N.
    if cmd.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(ref_id) = cmd.parse::<usize>() {
            match session.click_ref(ref_id) {
                Ok(msg) => {
                    println!("{}", msg);
                    *scroll = 0;
                    print_page(session, *view, *scroll);
                }
                Err(e) => eprintln!("click [{}]: {}", ref_id, e),
            }
        }
        return true;
    }

    let (verb, rest) = match cmd.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (cmd, ""),
    };

    match verb {
        "g" | "go" | "open" => {
            if rest.is_empty() {
                eprintln!("usage: g <url>");
            } else {
                match session.navigate(rest) {
                    Ok(_) => {
                        *scroll = 0;
                        print_page(session, *view, *scroll);
                    }
                    Err(e) => eprintln!("navigate '{}': {}", rest, e),
                }
            }
        }
        "c" | "click" => match rest.parse::<usize>() {
            Ok(ref_id) => match session.click_ref(ref_id) {
                Ok(msg) => {
                    println!("{}", msg);
                    *scroll = 0;
                    print_page(session, *view, *scroll);
                }
                Err(e) => eprintln!("click [{}]: {}", ref_id, e),
            },
            Err(_) => {
                if rest.is_empty() {
                    eprintln!("usage: c <ref>");
                } else {
                    match session.click_text(rest) {
                        Ok(msg) => {
                            println!("{}", msg);
                            *scroll = 0;
                            print_page(session, *view, *scroll);
                        }
                        Err(e) => eprintln!("click '{}': {}", rest, e),
                    }
                }
            }
        },
        "f" | "fill" => {
            let Some((ref_str, value)) = rest.split_once(char::is_whitespace) else {
                eprintln!("usage: f <ref> <value>");
                return true;
            };
            let value = value.trim_start();
            match ref_str.parse::<usize>() {
                Ok(ref_id) => match session.fill_ref(ref_id, value) {
                    Ok(msg) => println!("{}", msg),
                    Err(e) => eprintln!("fill [{}]: {}", ref_id, e),
                },
                Err(_) => match session.fill_selector(ref_str, value) {
                    Ok(msg) => println!("{}", msg),
                    Err(e) => eprintln!("fill '{}': {}", ref_str, e),
                },
            }
        }
        "s" | "submit" => match rest.parse::<usize>() {
            Ok(ref_id) => match session.submit_ref(ref_id) {
                Ok(_) => {
                    *scroll = 0;
                    print_page(session, *view, *scroll);
                }
                Err(e) => eprintln!("submit [{}]: {}", ref_id, e),
            },
            Err(_) => eprintln!("usage: s <ref>"),
        },
        "p" | "screenshot" => {
            if rest.is_empty() {
                eprintln!("usage: p <file.png|file.ppm>");
            } else {
                match save_screenshot(session, rest, false) {
                    Ok(()) => println!("saved screenshot to {}", rest),
                    Err(e) => eprintln!("screenshot '{}': {}", rest, e),
                }
            }
        }
        "js" | "eval" => {
            if rest.is_empty() {
                eprintln!("usage: js <expr>");
            } else {
                match session.eval_js(rest) {
                    Ok(res) => {
                        println!("{}", res);
                        print_page(session, *view, *scroll);
                    }
                    Err(e) => eprintln!("js: {}", e),
                }
            }
        }
        "console" => {
            let logs = session.console_logs();
            if logs.is_empty() {
                println!("(console empty)");
            } else {
                for line in &logs {
                    println!("{}", line);
                }
            }
            if rest == "clear" {
                session.clear_console();
                println!("console cleared.");
            }
        }
        "wait" => {
            let ms: u64 = if rest.is_empty() {
                100
            } else {
                match rest.parse::<u64>() {
                    Ok(v) => v,
                    Err(_) => {
                        eprintln!("usage: wait [ms]");
                        return true;
                    }
                }
            };
            match session.wait_timers(ms) {
                Ok(fired) => {
                    println!("timers fired: {}", fired);
                    *scroll = 0;
                    print_page(session, *view, *scroll);
                }
                Err(e) => eprintln!("wait: {}", e),
            }
        }
        _ => {
            eprintln!("unknown command '{}'. Type `help` for commands.", verb);
        }
    }
    true
}
