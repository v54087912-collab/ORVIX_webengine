//! `bareweb` — minimal, zero-Google, privacy-first browser CLI & AI-agent engine.

mod args;
mod gui;
mod interactive;
mod render;
mod term;

use std::collections::{HashSet, VecDeque};
use std::env;
use std::io::{self, BufRead, Write};
use std::process;
use std::time::Instant;

use args::{parse_args, usage_text, Mode, Options};
use bareweb_agent::{
    run_http_server, run_mcp_stdio_loop, run_stdio_loop, BrowserSession, SessionConfig,
};
use interactive::run_interactive;
use render::{
    format_dump_with_options, format_jsonl_error, format_stats, save_screenshot, DumpOptions,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn build_session(opts: &Options) -> Result<BrowserSession, String> {
    build_session_with_options(opts, true, opts.enable_js)
}

fn build_session_with_history(opts: &Options, keep_history: bool) -> Result<BrowserSession, String> {
    build_session_with_options(opts, keep_history, opts.enable_js)
}

fn build_session_with_options(
    opts: &Options,
    keep_history: bool,
    enable_js: bool,
) -> Result<BrowserSession, String> {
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
    cfg.enable_js = enable_js;
    cfg.skip_css_cascade = opts.profile == args::RuntimeProfile::Ai && !opts.fetch_css && !enable_js;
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
                let mut js_fallback: Option<BrowserSession> = None;
                let url = &urls[0];
                let chunk = process_one_url(
                    &mut session,
                    &mut js_fallback,
                    &cfg.options,
                    format,
                    url,
                    keep_going,
                )?;
                if !chunk.is_empty() {
                    print!("{}", chunk);
                    let _ = io::stdout().flush();
                }
                if cfg.options.show_stats {
                    eprint!("{}", format_stats(&session));
                }
                Ok(())
            } else {
                dump_batch(&cfg.options, format, &urls, keep_going)
            }
        }
        Mode::Crawl { seed_url, format } => crawl_site(&cfg.options, &seed_url, format),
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
    js_fallback: &mut Option<BrowserSession>,
    opts: &Options,
    format: args::DumpFormat,
    url: &str,
    keep_going: bool,
) -> Result<String, String> {
    let t0 = Instant::now();
    match session.navigate(url) {
        Ok(_) => {
            if opts.js_auto && session.is_spa_shell() {
                if js_fallback.is_none() {
                    if let Ok(s) = build_session_with_options(opts, false, true) {
                        *js_fallback = Some(s);
                    }
                }
                if let Some(js_sess) = js_fallback.as_mut() {
                    if js_sess.navigate(url).is_ok() {
                        let elapsed_ms = t0.elapsed().as_millis() as u64;
                        let dump_opts = DumpOptions {
                            max_chars: opts.max_chars,
                            elapsed_ms: Some(elapsed_ms),
                            selector: opts.selector.as_deref(),
                            chunk_size: opts.chunk_size,
                            js_fallback_used: true,
                        };
                        return format_dump_with_options(js_sess, format, &dump_opts);
                    }
                }
            }
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            let dump_opts = DumpOptions {
                max_chars: opts.max_chars,
                elapsed_ms: Some(elapsed_ms),
                selector: opts.selector.as_deref(),
                chunk_size: opts.chunk_size,
                js_fallback_used: false,
            };
            format_dump_with_options(session, format, &dump_opts)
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

fn normalize_crawl_url(raw: &str) -> Option<String> {
    let no_frag = raw.split_once('#').map(|(u, _)| u).unwrap_or(raw).trim();
    if !(no_frag.starts_with("http://") || no_frag.starts_with("https://")) {
        return None;
    }
    let path_part = no_frag.split_once('?').map(|(u, _)| u).unwrap_or(no_frag);
    let lower = path_part.to_ascii_lowercase();
    for ext in [
        ".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp", ".ico", ".bmp", ".pdf", ".zip", ".tar",
        ".gz", ".bz2", ".xz", ".css", ".js", ".mjs", ".woff", ".woff2", ".ttf", ".eot", ".mp3",
        ".mp4", ".webm", ".avi", ".mov", ".exe", ".dmg", ".apk",
    ] {
        if lower.ends_with(ext) {
            return None;
        }
    }
    Some(no_frag.to_string())
}

fn extract_host(url: &str) -> Option<String> {
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()?
        .rsplit('@')
        .next()?;
    if authority.is_empty() {
        return None;
    }
    let host = if authority.starts_with('[') {
        authority.split_once(']').map(|(h, _)| format!("{}]", h))?
    } else {
        authority.split(':').next()?.to_string()
    };
    Some(host.to_ascii_lowercase())
}

fn host_allowed(seed_host: &str, cand_host: &str, allow_subdomains: bool) -> bool {
    if cand_host == seed_host {
        return true;
    }
    allow_subdomains
        && cand_host.len() > seed_host.len()
        && cand_host.ends_with(seed_host)
        && cand_host.as_bytes()[cand_host.len() - seed_host.len() - 1] == b'.'
}

fn crawl_site(opts: &Options, seed_url: &str, format: args::DumpFormat) -> Result<(), String> {
    let seed = normalize_crawl_url(seed_url)
        .ok_or_else(|| format!("invalid crawl seed URL '{}': expected http(s)://", seed_url))?;
    let seed_host = extract_host(&seed)
        .ok_or_else(|| format!("could not extract host from '{}'", seed))?;

    let mut session = build_session_with_history(opts, false)?;
    let mut js_fallback: Option<BrowserSession> = None;
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    visited.insert(seed.clone());
    queue.push_back((seed, 0));

    let stdout = io::stdout();
    let mut out_lock = stdout.lock();
    let mut crawled = 0usize;

    while let Some((url, depth)) = queue.pop_front() {
        if crawled >= opts.max_pages {
            break;
        }
        crawled += 1;
        let chunk =
            process_one_url(&mut session, &mut js_fallback, opts, format, &url, true)?;
        if !chunk.is_empty() {
            out_lock
                .write_all(chunk.as_bytes())
                .map_err(|e| format!("failed to write stdout: {}", e))?;
            out_lock
                .flush()
                .map_err(|e| format!("failed to flush stdout: {}", e))?;
        }
        if depth < opts.crawl_depth {
            if let Some(snap) = session.snapshot.as_ref() {
                for (_, href) in &snap.links {
                    if let Some(next_url) = normalize_crawl_url(href) {
                        if let Some(h) = extract_host(&next_url) {
                            if host_allowed(&seed_host, &h, opts.allow_subdomains)
                                && visited.insert(next_url.clone())
                            {
                                queue.push_back((next_url, depth + 1));
                            }
                        }
                    }
                }
            }
        }
    }

    if opts.show_stats {
        eprint!("{}", format_stats(&session));
    }
    Ok(())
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
        let mut js_fallback: Option<BrowserSession> = None;
        let stdout = io::stdout();
        let mut out_lock = stdout.lock();
        for url in urls {
            let chunk = process_one_url(
                &mut session,
                &mut js_fallback,
                opts,
                format,
                url,
                keep_going,
            )?;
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
                let mut js_fallback: Option<BrowserSession> = None;
                session.set_shared_caches(dns, css);
                loop {
                    let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if idx >= urls.len() {
                        break;
                    }
                    let url = &urls[idx];
                    let chunk = process_one_url(
                        &mut session,
                        &mut js_fallback,
                        &opts,
                        format,
                        url,
                        keep_going,
                    )?;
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
