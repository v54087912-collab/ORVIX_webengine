//! `bareweb` — minimal, zero-Google, privacy-first browser CLI & AI-agent engine.

mod args;
mod gui;
mod interactive;
mod render;
mod term;

use std::collections::HashSet;
use std::env;
use std::io::{self, BufRead, Write};
use std::process;
use std::time::Instant;

use args::{parse_args, usage_text, Mode, Options};
use bareweb_agent::{
    run_http_server, run_mcp_stdio_loop, run_stdio_loop, BrowserSession, SessionConfig,
};
use interactive::run_interactive;
use render::{format_dump_with_budget, format_jsonl_error, format_stats, save_screenshot};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn build_session(opts: &Options) -> Result<BrowserSession, String> {
    build_session_with_history(opts, true)
}

fn build_session_with_history(opts: &Options, keep_history: bool) -> Result<BrowserSession, String> {
    let mut cfg = SessionConfig::for_profile(opts.profile);
    cfg.viewport = (opts.viewport_w, opts.viewport_h);
    cfg.fetch_stylesheets = opts.fetch_css;
    cfg.main_only = opts.main_only;
    cfg.keep_history = keep_history;
    cfg.allow_http = opts.allow_http;
    cfg.https_only = !opts.allow_http;
    cfg.allow_local_http = true;
    cfg.block_trackers = opts.block_trackers;
    cfg.timeout_secs = opts.timeout_secs;
    cfg.max_response_bytes = opts.max_bytes;
    cfg.enable_js = opts.enable_js;
    cfg.js_memory_limit_mb = opts.js_mem_mb;
    cfg.js_timeout_ms = opts.js_timeout_ms;

    let mut session = BrowserSession::new(cfg);

    if let Some(ref blocklist_path) = opts.blocklist_file {
        let count = session
            .load_hosts_file(blocklist_path)
            .map_err(|e| format!("failed to load blocklist '{}': {}", blocklist_path, e))?;
        if opts.show_stats {
            eprintln!("loaded {} blocked domains from {}", count, blocklist_path);
        }
    }

    Ok(session)
}

fn run() -> Result<(), String> {
    let cfg = parse_args(env::args().skip(1))?;

    match cfg.mode {
        Mode::Help => {
            print!("{}", usage_text());
            Ok(())
        }
        Mode::Version => {
            println!("bareweb {}", VERSION);
            Ok(())
        }
        Mode::Dump { format, mut urls } => {
            if cfg.options.read_stdin {
                let stdin = io::stdin();
                for line in stdin.lock().lines() {
                    let line = line.map_err(|e| format!("failed to read stdin: {}", e))?;
                    let trimmed = line.trim();
                    if !trimmed.is_empty() && !trimmed.starts_with('#') {
                        urls.push(trimmed.to_string());
                    }
                }
            }
            if cfg.options.dedup {
                let mut seen = HashSet::with_capacity(urls.len());
                urls.retain(|u| seen.insert(u.clone()));
            }
            if urls.is_empty() {
                return Ok(());
            }
            let keep_going = cfg.options.keep_going || format == args::DumpFormat::Jsonl;
            if urls.len() == 1 && !cfg.options.read_stdin {
                let mut session = build_session_with_history(&cfg.options, false)?;
                let url = &urls[0];
                let t0 = Instant::now();
                let nav_res = session.navigate(url);
                let elapsed_ms = t0.elapsed().as_millis() as u64;
                if let Err(e) = nav_res {
                    if format == args::DumpFormat::Jsonl {
                        print!("{}", format_jsonl_error(url, &e.to_string(), elapsed_ms));
                        let _ = io::stdout().flush();
                        return Ok(());
                    }
                    if cfg.options.show_stats {
                        eprint!("{}", format_stats(&session));
                    }
                    return Err(format!("failed to load '{}': {}", url, e));
                }
                let out = format_dump_with_budget(
                    &mut session,
                    format,
                    cfg.options.max_chars,
                    Some(elapsed_ms),
                )?;
                print!("{}", out);
                if cfg.options.show_stats {
                    eprint!("{}", format_stats(&session));
                }
                Ok(())
            } else {
                dump_batch(&cfg.options, format, &urls, keep_going)
            }
        }
        Mode::Screenshot { out_path, url } => {
            let mut session = build_session_with_history(&cfg.options, false)?;
            let nav_res = session.navigate_no_snapshot(&url);
            if let Err(e) = nav_res {
                if cfg.options.show_stats {
                    eprint!("{}", format_stats(&session));
                }
                return Err(format!("failed to load '{}': {}", url, e));
            }
            save_screenshot(&mut session, &out_path, cfg.options.screenshot_chrome)?;
            if cfg.options.show_stats {
                eprint!("{}", format_stats(&session));
            }
            Ok(())
        }
        Mode::Agent => {
            let mut session = build_session(&cfg.options)?;
            run_stdio_loop(&mut session).map_err(|e| format!("agent stdio error: {}", e))?;
            if cfg.options.show_stats {
                eprint!("{}", format_stats(&session));
            }
            Ok(())
        }
        Mode::Serve { addr, token } => {
            let mut session = build_session(&cfg.options)?;
            run_http_server(&mut session, &addr, token).map_err(|e| e.to_string())
        }
        Mode::Mcp => {
            let mut session = build_session(&cfg.options)?;
            run_mcp_stdio_loop(&mut session).map_err(|e| format!("mcp stdio error: {}", e))?;
            if cfg.options.show_stats {
                eprint!("{}", format_stats(&session));
            }
            Ok(())
        }
        Mode::Interactive { url, gui } => {
            let mut session = build_session(&cfg.options)?;
            run_interactive(&mut session, url.as_deref(), gui)
        }
    }
}

fn emit_stream_output(writer: &std::sync::Mutex<io::Stdout>, chunk: &str) -> Result<(), String> {
    let mut guard = writer
        .lock()
        .map_err(|_| "stdout mutex poisoned".to_string())?;
    guard
        .write_all(chunk.as_bytes())
        .map_err(|e| format!("failed to write stdout: {}", e))?;
    guard
        .flush()
        .map_err(|e| format!("failed to flush stdout: {}", e))
}

fn process_one_url(
    session: &mut BrowserSession,
    format: args::DumpFormat,
    max_chars: Option<usize>,
    url: &str,
    keep_going: bool,
) -> Result<String, String> {
    let t0 = Instant::now();
    match session.navigate(url) {
        Ok(_) => {
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            format_dump_with_budget(session, format, max_chars, Some(elapsed_ms))
        }
        Err(e) => {
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            if format == args::DumpFormat::Jsonl {
                Ok(format_jsonl_error(url, &e.to_string(), elapsed_ms))
            } else if keep_going {
                eprintln!("bareweb: warning: failed to load '{}': {}", url, e);
                Ok(String::new())
            } else {
                Err(format!("failed to load '{}': {}", url, e))
            }
        }
    }
}

fn dump_batch(
    opts: &Options,
    format: args::DumpFormat,
    urls: &[String],
    keep_going: bool,
) -> Result<(), String> {
    let jobs = opts.jobs.max(1).min(urls.len());
    if jobs == 1 {
        let mut session = build_session_with_history(opts, false)?;
        let stdout = io::stdout();
        let mut out_lock = stdout.lock();
        for url in urls {
            let chunk = process_one_url(&mut session, format, opts.max_chars, url, keep_going)?;
            if !chunk.is_empty() {
                out_lock
                    .write_all(chunk.as_bytes())
                    .map_err(|e| format!("failed to write stdout: {}", e))?;
                out_lock
                    .flush()
                    .map_err(|e| format!("failed to flush stdout: {}", e))?;
            }
        }
        if opts.show_stats {
            eprint!("{}", format_stats(&session));
        }
        return Ok(());
    }

    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let shared_dns = bareweb_agent::SharedDnsCache::default();
    let shared_css = BrowserSession::new_shared_stylesheet_cache();
    let stdout = std::sync::Mutex::new(io::stdout());

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(jobs);
        for _ in 0..jobs {
            let opts = opts.clone();
            let dns = std::sync::Arc::clone(&shared_dns);
            let css = std::sync::Arc::clone(&shared_css);
            let next_idx = &next_idx;
            let stdout = &stdout;
            handles.push(scope.spawn(move || {
                let mut session = build_session_with_history(&opts, false)?;
                session.set_shared_caches(dns, css);
                loop {
                    let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if idx >= urls.len() {
                        break;
                    }
                    let url = &urls[idx];
                    let chunk =
                        process_one_url(&mut session, format, opts.max_chars, url, keep_going)?;
                    if !chunk.is_empty() {
                        emit_stream_output(stdout, &chunk)?;
                    }
                }
                Ok::<_, String>(())
            }));
        }
        for handle in handles {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(e),
                Err(_) => return Err("batch worker panicked".to_string()),
            }
        }
        Ok(())
    })
}

fn main() {
    if let Err(msg) = run() {
        eprintln!("bareweb: error: {}", msg);
        process::exit(1);
    }
}
