//! `orvix` — minimal, zero-Google, privacy-first browser CLI & AI-agent engine.

mod args;
#[cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]
mod gui;
mod interactive;
mod render;
mod term;
mod updater;

use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use args::{parse_args, usage_text, Mode, Options};
use orvix_agent::{
    parse_json, read_rss_kb, run_http_server, run_mcp_stdio_loop, run_stdio_loop, stringify,
    BrowserSession, CaptchaConfig, JsonValue, SessionConfig,
};
use orvix_dom::{extract_sitemap_urls, strip_repeated_blocks, ExtractMode};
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
    build_session_full(opts, keep_history, enable_js, ExtractMode::Both)
}

fn build_session_for_format(
    opts: &Options,
    format: args::DumpFormat,
    enable_js: bool,
) -> Result<BrowserSession, String> {
    let mode = match format {
        args::DumpFormat::Markdown | args::DumpFormat::Data | args::DumpFormat::Jsonl => {
            ExtractMode::MarkdownOnly
        }
        args::DumpFormat::Text => ExtractMode::TextOnly,
        _ => ExtractMode::Both,
    };
    build_session_full(opts, false, enable_js, mode)
}

fn build_session_full(
    opts: &Options,
    keep_history: bool,
    enable_js: bool,
    extract_mode: ExtractMode,
) -> Result<BrowserSession, String> {
    let mut cfg = SessionConfig::for_profile(opts.profile);
    cfg.viewport = (opts.viewport_w, opts.viewport_h);
    cfg.fetch_stylesheets = opts.fetch_css;
    cfg.main_only = opts.main_only;
    cfg.extract_mode = extract_mode;
    cfg.keep_history = keep_history;
    cfg.allow_http = opts.allow_http;
    cfg.https_only = !opts.allow_http;
    cfg.allow_local_http = true;
    cfg.block_trackers = opts.block_trackers;
    cfg.timeout_secs = opts.timeout_secs;
    cfg.max_response_bytes = opts.max_bytes;
    // CAPTCHA token injection uses the page JS realm; auto-solve enables it outside privacy profile.
    cfg.enable_js = enable_js || (opts.auto_captcha && opts.profile != args::RuntimeProfile::Privacy);
    cfg.skip_css_cascade = opts.profile == args::RuntimeProfile::Ai && !opts.fetch_css && !enable_js;
    cfg.js_memory_limit_mb = opts.js_mem_mb;
    cfg.js_memory_max_mb = opts.js_mem_max_mb.max(opts.js_mem_mb);
    cfg.js_timeout_ms = opts.js_timeout_ms;
    cfg.cookie_jar_path = opts.cookie_jar.clone();
    cfg.rate_limit_ms = opts.rate_limit_ms;
    let proxy_raw = opts
        .proxy
        .clone()
        .filter(|p| !p.trim().is_empty())
        .or_else(|| env::var("ORVIX_PROXY").ok().filter(|p| !p.trim().is_empty()));
    if let Some(raw) = proxy_raw {
        let parsed = orvix_agent::ProxyConfig::parse(&raw)
            .map_err(|e| format!("invalid proxy configuration '{}': {}", raw, e))?;
        cfg.proxy = Some(parsed);
    }
    let captcha_key = opts
        .captcha_key
        .clone()
        .filter(|k| !k.trim().is_empty())
        .or_else(|| env::var("CAPSOLVER_API_KEY").ok().filter(|k| !k.trim().is_empty()))
        .or_else(|| env::var("ORVIX_CAPTCHA_KEY").ok().filter(|k| !k.trim().is_empty()));
    let captcha_provider = opts
        .captcha_provider
        .clone()
        .or_else(|| env::var("ORVIX_CAPTCHA_PROVIDER").ok().filter(|p| !p.trim().is_empty()))
        .unwrap_or_else(|| "capsolver".to_string());
    if captcha_key.is_some() || opts.auto_captcha || opts.captcha_provider.is_some() {
        cfg.captcha = Some(CaptchaConfig::new(
            captcha_provider,
            captcha_key.unwrap_or_default(),
            opts.auto_captcha,
        ));
    }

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
    updater::cleanup_old_binary();
    let cfg = parse_args(env::args().skip(1))?;

    match cfg.mode {
        Mode::Help => {
            print!("{}", usage_text());
            Ok(())
        }
        Mode::Version => {
            println!("orvix {}", VERSION);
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
                let mut session = build_session_for_format(&cfg.options, format, cfg.options.enable_js)?;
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
        Mode::Sitemap {
            sitemap_url,
            format,
        } => crawl_sitemap(&cfg.options, &sitemap_url, format),
        Mode::Search { query, format } => {
            let mut session = build_session_for_format(&cfg.options, format, false)?;
            let (engine, results) = session
                .search_web(&query, cfg.options.search_limit, cfg.options.search_url.as_deref())
                .map_err(|e| format!("search failed: {}", e))?;
            match format {
                args::DumpFormat::Markdown => {
                    for (idx, r) in results.iter().enumerate() {
                        println!("{}. [{}]({})", idx + 1, r.title, r.url);
                        if !r.snippet.is_empty() {
                            println!("   {}", r.snippet);
                        }
                    }
                }
                args::DumpFormat::Text => {
                    for (idx, r) in results.iter().enumerate() {
                        println!("{}. {} — {}", idx + 1, r.title, r.url);
                        if !r.snippet.is_empty() {
                            println!("   {}", r.snippet);
                        }
                    }
                }
                _ => {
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
                    let payload = JsonValue::object(vec![
                        ("query", JsonValue::string(query)),
                        ("engine", JsonValue::string(engine)),
                        ("count", JsonValue::Number(count as f64)),
                        ("results", JsonValue::Array(items)),
                    ]);
                    println!("{}", stringify(&payload));
                }
            }
            if cfg.options.show_stats {
                eprint!("{}", format_stats(&session));
            }
            Ok(())
        }
        Mode::Doctor => run_doctor(),
        Mode::Update {
            check_only,
            rollback,
        } => updater::run_update_command(check_only, rollback),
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
            updater::maybe_auto_update_on_startup(cfg.options.no_update);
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

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn url_to_md_filename(url: &str) -> String {
    let stripped = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let mut slug = String::with_capacity(64);
    let mut prev_us = false;
    for ch in stripped.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_us = false;
        } else if !prev_us && !slug.is_empty() {
            slug.push('_');
            prev_us = true;
        }
        if slug.len() >= 64 {
            break;
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.is_empty() {
        slug.push_str("page");
    }
    let h = fnv1a_64(url.as_bytes());
    format!("{}_{:016x}.md", slug, h)
}

fn save_page_to_out_dir(
    out_dir: &str,
    session: &BrowserSession,
    opts: &Options,
    jsonl_line: &str,
) {
    let dir = Path::new(out_dir);
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let url = &session.current_url;
    let title = session.document_title().replace('\n', " ").replace('"', "'");
    let raw_md = match opts.selector.as_deref() {
        Some(sel) => session.extract_selector(sel).1,
        None => session
            .snapshot
            .as_ref()
            .map(|s| s.markdown.clone())
            .unwrap_or_default(),
    };
    let md = match opts.max_chars {
        Some(n) => orvix_dom::truncate_to_chars(&raw_md, n),
        None => raw_md,
    };
    let fname = url_to_md_filename(url);
    let doc = format!(
        "---\nurl: \"{}\"\ntitle: \"{}\"\nstatus: {}\n---\n\n{}\n",
        url.replace('"', "'"),
        title,
        session.current_status,
        md.trim_end()
    );
    let _ = fs::write(dir.join(fname), doc);
    if !jsonl_line.is_empty() {
        static INDEX_LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
        let _guard = INDEX_LOCK.get_or_init(|| Mutex::new(())).lock();
        if let Ok(mut f) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("index.jsonl"))
        {
            let _ = f.write_all(jsonl_line.as_bytes());
        }
    }
}

fn run_doctor() -> Result<(), String> {
    println!("ORVIX Doctor v{}", VERSION);
    println!("  OS / Arch:   {}/{}", env::consts::OS, env::consts::ARCH);
    let rss = read_rss_kb();
    if rss > 0 {
        println!("  RSS memory:  {} KiB ({:.1} MiB) [PASS]", rss, rss as f64 / 1024.0);
    } else {
        println!("  RSS memory:  unavailable [WARN]");
    }

    // 1. Check DOM + AI extraction (skip_interactive + main_only)
    let mut ai_cfg = SessionConfig::for_profile(args::RuntimeProfile::Ai);
    ai_cfg.keep_history = false;
    let mut ai = BrowserSession::new(ai_cfg);
    ai.navigate("data:text/html,<main><h1>OK</h1><p>ORVIX doctor check</p></main>")
        .map_err(|e| format!("DOM/AI check failed: {}", e))?;
    let ai_ok = ai
        .snapshot
        .as_ref()
        .map(|s| s.markdown.contains("ORVIX doctor check") && s.elements.is_empty())
        .unwrap_or(false);
    println!(
        "  DOM + AI:    {}",
        if ai_ok { "[PASS]" } else { "[FAIL]" }
    );
    if !ai_ok {
        return Err("DOM/AI self-check failed".to_string());
    }

    // 2. Check sandboxed QuickJS-ng runtime + core SPA Web APIs
    let mut js_cfg = SessionConfig::for_profile(args::RuntimeProfile::Compat);
    js_cfg.keep_history = false;
    let default_mem = js_cfg.js_memory_limit_mb;
    let max_mem = js_cfg.js_memory_max_mb;
    let default_timeout = js_cfg.js_timeout_ms;
    let mut js = BrowserSession::new(js_cfg);
    js.navigate("data:text/html,<p id='x'></p><div id='host'></div><script>const p=document.getElementById('x');localStorage.setItem('ovx','1');const sr=document.getElementById('host').attachShadow({mode:'open'});let obs=false;new MutationObserver(()=>{obs=true;}).observe(p,{childList:true});Promise.resolve().then(()=>{p.textContent='JS_OK';});requestAnimationFrame(()=>{const ok=localStorage.getItem('ovx')==='1'&&!!sr&&obs;p.textContent=ok?'SPA_OK':'SPA_PARTIAL';});</script>")
        .map_err(|e| format!("QuickJS check failed: {}", e))?;
    let _ = js.wait_timers(100);
    let snap_text = js
        .snapshot
        .as_ref()
        .map(|s| s.text.clone())
        .unwrap_or_default();
    let js_ok = snap_text.contains("SPA_OK") || snap_text.contains("JS_OK");
    println!(
        "  QuickJS-ng:  {} (mem {}MB/{}MB auto, timeout {}ms)",
        if js_ok { "[PASS]" } else { "[FAIL]" },
        default_mem,
        max_mem,
        default_timeout
    );
    if !js_ok {
        return Err("QuickJS-ng self-check failed".to_string());
    }
    println!(
        "  SPA APIs:    {} (Promise/MutationObserver/rAF/localStorage/ShadowDOM)",
        if snap_text.contains("SPA_OK") {
            "[PASS]"
        } else {
            "[WARN]"
        }
    );

    // 3. Verify JS error surfacing (must not silently hide script failures)
    let mut err_cfg = SessionConfig::for_profile(args::RuntimeProfile::Compat);
    err_cfg.keep_history = false;
    let mut err_sess = BrowserSession::new(err_cfg);
    let _ = err_sess.navigate("data:text/html,<script>throw new Error('doctor_probe');</script>");
    let (rendered, warnings, js_err) = err_sess.navigation_warnings();
    let err_surfaced = !rendered
        && js_err
            .as_deref()
            .map(|e| e.contains("doctor_probe"))
            .unwrap_or(false)
        && warnings.iter().any(|w| w == "js_execution_failed");
    println!(
        "  Error diag:  {}",
        if err_surfaced { "[PASS]" } else { "[FAIL]" }
    );
    if !err_surfaced {
        return Err("JS error diagnostics self-check failed".to_string());
    }

    println!("  Visual feat: {}", if cfg!(feature = "visual") { "ON" } else { "OFF" });
    println!("  Result:      ALL CHECKS PASSED");
    Ok(())
}

fn cache_file_path(cache_dir: &str, opts: &Options, format: args::DumpFormat, url: &str) -> std::path::PathBuf {
    let key = format!(
        "{}|{}|{:?}|{:?}|{:?}|{}",
        format.as_str(),
        opts.profile.as_str(),
        opts.selector,
        opts.max_chars,
        opts.chunk_size,
        url
    );
    let h = fnv1a_64(key.as_bytes());
    Path::new(cache_dir).join(format!("{:016x}.cache", h))
}

fn cache_meta_path(cache_path: &Path) -> std::path::PathBuf {
    let mut os = cache_path.as_os_str().to_os_string();
    os.push(".meta");
    std::path::PathBuf::from(os)
}

struct CacheEntry {
    content: String,
    fresh: bool,
    etag: Option<String>,
    last_modified: Option<String>,
}

fn read_cached_entry(
    cache_dir: &str,
    opts: &Options,
    format: args::DumpFormat,
    url: &str,
) -> Option<CacheEntry> {
    let path = cache_file_path(cache_dir, opts, format, url);
    let meta = fs::metadata(&path).ok()?;
    let fresh = if opts.cache_ttl_secs > 0 {
        match meta.modified().ok().and_then(|m| m.elapsed().ok()) {
            Some(age) => age.as_secs() <= opts.cache_ttl_secs,
            None => false,
        }
    } else {
        true
    };
    let content = fs::read_to_string(&path).ok()?;
    let (etag, last_modified) = fs::read_to_string(cache_meta_path(&path))
        .ok()
        .and_then(|raw| parse_json(&raw).ok())
        .map(|v| {
            (
                v.get_str("etag").map(ToString::to_string),
                v.get_str("last_modified").map(ToString::to_string),
            )
        })
        .unwrap_or((None, None));
    Some(CacheEntry {
        content,
        fresh,
        etag,
        last_modified,
    })
}

fn write_cached_output(
    cache_dir: &str,
    opts: &Options,
    format: args::DumpFormat,
    url: &str,
    content: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) {
    let dir = Path::new(cache_dir);
    if fs::create_dir_all(dir).is_ok() {
        let path = cache_file_path(cache_dir, opts, format, url);
        let _ = fs::write(&path, content);
        if etag.is_some() || last_modified.is_some() {
            let meta = JsonValue::object(vec![
                (
                    "etag",
                    etag.map(JsonValue::string).unwrap_or(JsonValue::Null),
                ),
                (
                    "last_modified",
                    last_modified
                        .map(JsonValue::string)
                        .unwrap_or(JsonValue::Null),
                ),
            ]);
            let _ = fs::write(cache_meta_path(&path), stringify(&meta));
        }
    }
}

fn meets_min_words(session: &BrowserSession, opts: &Options, format: args::DumpFormat) -> bool {
    if opts.min_words == 0 || format == args::DumpFormat::Links {
        return true;
    }
    let text = match opts.selector.as_deref() {
        Some(sel) => session.extract_selector(sel).0,
        None => session
            .snapshot
            .as_ref()
            .map(|s| {
                if !s.text.is_empty() {
                    s.text.clone()
                } else {
                    s.markdown.clone()
                }
            })
            .unwrap_or_default(),
    };
    text.split_whitespace().count() >= opts.min_words
}

type SharedBlockCounts = Arc<Mutex<HashMap<u64, usize>>>;

fn apply_dedup_blocks_to_session(
    session: &mut BrowserSession,
    seen: Option<&SharedBlockCounts>,
) {
    let Some(seen_map) = seen else {
        return;
    };
    if let Some(snap) = session.snapshot.as_mut() {
        if !snap.markdown.is_empty() {
            if let Ok(mut guard) = seen_map.lock() {
                snap.markdown = strip_repeated_blocks(&snap.markdown, &mut guard, 24, 2);
            }
        }
    }
}

fn process_one_url(
    session: &mut BrowserSession,
    js_fallback: &mut Option<BrowserSession>,
    opts: &Options,
    format: args::DumpFormat,
    url: &str,
    keep_going: bool,
) -> Result<String, String> {
    process_one_url_with_dedup(session, js_fallback, opts, format, url, keep_going, None)
}

fn process_one_url_with_dedup(
    session: &mut BrowserSession,
    js_fallback: &mut Option<BrowserSession>,
    opts: &Options,
    format: args::DumpFormat,
    url: &str,
    keep_going: bool,
    block_counts: Option<&SharedBlockCounts>,
) -> Result<String, String> {
    let mut stale_entry: Option<CacheEntry> = None;
    if let Some(ref cache_dir) = opts.cache_dir {
        if let Some(entry) = read_cached_entry(cache_dir, opts, format, url) {
            if entry.fresh {
                return Ok(entry.content);
            }
            if entry.etag.is_some() || entry.last_modified.is_some() {
                stale_entry = Some(entry);
            }
        }
    }
    if opts.delay_ms > 0 || opts.delay_jitter_ms > 0 {
        let mut delay = opts.delay_ms;
        if opts.delay_jitter_ms > 0 {
            let mut hash: u64 = 1469598103934665603;
            for b in url.bytes() {
                hash ^= b as u64;
                hash = hash.wrapping_mul(1099511628211);
            }
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let jitter = (nanos ^ hash) % (opts.delay_jitter_ms.saturating_add(1));
            delay = delay.saturating_add(jitter);
        }
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
    let dom_only_fast =
        (opts.selector.is_some() || format == args::DumpFormat::Links) && !opts.js_auto;
    let t0 = Instant::now();
    let max_attempts = opts.retries + 1;
    let mut last_err = None;
    let mut not_modified = false;
    for attempt in 1..=max_attempts {
        let nav_res = if let Some(ref entry) = stale_entry {
            if !dom_only_fast {
                match session.navigate_conditional(
                    url,
                    entry.etag.as_deref(),
                    entry.last_modified.as_deref(),
                ) {
                    Ok(false) => {
                        not_modified = true;
                        Ok(())
                    }
                    Ok(true) => Ok(()),
                    Err(e) => Err(e),
                }
            } else {
                session.navigate_no_snapshot(url)
            }
        } else if dom_only_fast {
            session.navigate_no_snapshot(url)
        } else {
            session.navigate(url).map(|_| ())
        };
        match nav_res {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < max_attempts {
                    let backoff_ms = 150u64
                        .saturating_mul(1u64 << (attempt - 1).min(4))
                        .min(2000);
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                }
            }
        }
    }

    if not_modified {
        if let Some(entry) = stale_entry {
            if let Some(ref cache_dir) = opts.cache_dir {
                // Refresh cache file mtime for the next TTL window (0-byte HTTP 304 hit).
                write_cached_output(
                    cache_dir,
                    opts,
                    format,
                    url,
                    &entry.content,
                    entry.etag.as_deref(),
                    entry.last_modified.as_deref(),
                );
            }
            return Ok(entry.content);
        }
    }

    if let Some(e) = last_err {
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        if format == args::DumpFormat::Jsonl {
            return Ok(format_jsonl_error(url, &e.to_string(), elapsed_ms));
        } else if keep_going {
            eprintln!("orvix: warning: failed to load '{}': {}", url, e);
            return Ok(String::new());
        } else {
            return Err(format!("failed to load '{}': {}", url, e));
        }
    }

    let mut active_js = false;
    if opts.js_auto && session.is_spa_shell() {
        if js_fallback.is_none() {
            if let Ok(s) = build_session_for_format(opts, format, true) {
                *js_fallback = Some(s);
            }
        }
        if let Some(js_sess) = js_fallback.as_mut() {
            if js_sess.navigate(url).is_ok() {
                active_js = true;
            }
        }
    }

    let active_session = if active_js {
        js_fallback.as_mut().unwrap()
    } else {
        session
    };
    if opts.dedup_blocks {
        apply_dedup_blocks_to_session(active_session, block_counts);
    }
    if !meets_min_words(active_session, opts, format) {
        return Ok(String::new());
    }
    let elapsed_ms = t0.elapsed().as_millis() as u64;
    let dump_opts = DumpOptions {
        max_chars: opts.max_chars,
        elapsed_ms: Some(elapsed_ms),
        selector: opts.selector.as_deref(),
        chunk_size: opts.chunk_size,
        js_fallback_used: active_js,
    };
    let out = format_dump_with_options(active_session, format, &dump_opts)?;
    if let Some(ref cache_dir) = opts.cache_dir {
        write_cached_output(
            cache_dir,
            opts,
            format,
            url,
            &out,
            active_session.last_etag.as_deref(),
            active_session.last_modified.as_deref(),
        );
    }
    if let Some(ref out_dir) = opts.out_dir {
        let idx_line = if format == args::DumpFormat::Jsonl || format == args::DumpFormat::Data {
            out.as_str()
        } else {
            ""
        };
        save_page_to_out_dir(out_dir, active_session, opts, idx_line);
    }
    Ok(out)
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

fn url_matches_filters(url: &str, opts: &Options) -> bool {
    if opts.exclude_patterns.iter().any(|p| url.contains(p.as_str())) {
        return false;
    }
    if !opts.include_patterns.is_empty()
        && !opts.include_patterns.iter().any(|p| url.contains(p.as_str()))
    {
        return false;
    }
    true
}

fn print_progress(done: usize, total_hint: Option<usize>, ok: usize, err: usize, start: Instant) {
    let secs = start.elapsed().as_secs_f64().max(0.001);
    let rate = done as f64 / secs;
    let rss_mb = read_rss_kb() as f64 / 1024.0;
    match total_hint {
        Some(total) => eprintln!(
            "[{}/{}] {:.0} p/s | ok:{} err:{} | RSS:{:.1}MB",
            done, total, rate, ok, err, rss_mb
        ),
        None => eprintln!(
            "[{}] {:.0} p/s | ok:{} err:{} | RSS:{:.1}MB",
            done, rate, ok, err, rss_mb
        ),
    }
}

struct CrawlState {
    queue: VecDeque<(String, usize)>,
    visited: HashSet<String>,
    claimed: usize,
    active: usize,
    done: usize,
    ok: usize,
    err: usize,
}

fn crawl_site(opts: &Options, seed_url: &str, format: args::DumpFormat) -> Result<(), String> {
    let seed = normalize_crawl_url(seed_url)
        .ok_or_else(|| format!("invalid crawl seed URL '{}': expected http(s)://", seed_url))?;
    let seed_host = extract_host(&seed)
        .ok_or_else(|| format!("could not extract host from '{}'", seed))?;

    let jobs = opts.jobs.max(1).min(opts.max_pages.max(1));
    let start = Instant::now();

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(seed.clone());
    queue.push_back((seed, 0usize));

    let state = Arc::new((
        Mutex::new(CrawlState {
            queue,
            visited,
            claimed: 0,
            active: 0,
            done: 0,
            ok: 0,
            err: 0,
        }),
        Condvar::new(),
    ));
    let shared_dns = orvix_agent::SharedDnsCache::default();
    let shared_css = BrowserSession::new_shared_stylesheet_cache();
    let shared_pool = orvix_agent::SharedConnPool::default();
    let shared_cookies = orvix_agent::CookieJar::new();
    if let Some(ref path) = opts.cookie_jar {
        let _ = shared_cookies.load_file(path);
    }
    let shared_rate = Arc::new(orvix_agent::RateLimiter::new(opts.rate_limit_ms));
    let block_counts: Option<SharedBlockCounts> = opts
        .dedup_blocks
        .then(|| Arc::new(Mutex::new(HashMap::new())));
    let stdout = Mutex::new(io::stdout());

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(jobs);
        for _ in 0..jobs {
            let opts = opts.clone();
            let seed_host = seed_host.clone();
            let state = Arc::clone(&state);
            let dns = Arc::clone(&shared_dns);
            let css = Arc::clone(&shared_css);
            let pool = shared_pool.clone();
            let cookies = shared_cookies.clone();
            let rate = Arc::clone(&shared_rate);
            let blocks = block_counts.clone();
            let stdout = &stdout;
            handles.push(scope.spawn(move || {
                let mut session = build_session_for_format(&opts, format, opts.enable_js)?;
                let mut js_fallback: Option<BrowserSession> = None;
                session.set_shared_caches(dns, css);
                session.set_shared_conn_pool(pool);
                session.set_shared_cookie_jar(cookies);
                session.set_shared_rate_limiter(rate);
                loop {
                    let (url, depth) = {
                        let (lock, cvar) = &*state;
                        let mut st = lock
                            .lock()
                            .map_err(|_| "crawl state mutex poisoned".to_string())?;
                        loop {
                            if st.claimed >= opts.max_pages {
                                return Ok::<_, String>(());
                            }
                            if let Some(item) = st.queue.pop_front() {
                                st.claimed += 1;
                                st.active += 1;
                                break item;
                            }
                            if st.active == 0 {
                                return Ok::<_, String>(());
                            }
                            st = cvar
                                .wait(st)
                                .map_err(|_| "crawl condvar mutex poisoned".to_string())?;
                        }
                    };

                    let chunk = process_one_url_with_dedup(
                        &mut session,
                        &mut js_fallback,
                        &opts,
                        format,
                        &url,
                        true,
                        blocks.as_ref(),
                    )?;
                    let page_ok = !chunk.contains("\"ok\":false");
                    if !chunk.is_empty() {
                        emit_stream_output(stdout, &chunk)?;
                    }

                    let discovered: Vec<String> = if depth < opts.crawl_depth {
                        let raw_links: Vec<(String, String)> = match session.snapshot.as_ref() {
                            Some(snap) => snap.links.clone(),
                            None => session.links_only(),
                        };
                        raw_links
                            .into_iter()
                            .filter_map(|(_, href)| normalize_crawl_url(&href))
                            .filter(|next| {
                                extract_host(next)
                                    .map(|h| {
                                        host_allowed(&seed_host, &h, opts.allow_subdomains)
                                    })
                                    .unwrap_or(false)
                                    && url_matches_filters(next, &opts)
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };

                    let progress_snapshot = {
                        let (lock, cvar) = &*state;
                        let mut st = lock
                            .lock()
                            .map_err(|_| "crawl state mutex poisoned".to_string())?;
                        st.active = st.active.saturating_sub(1);
                        st.done += 1;
                        if page_ok {
                            st.ok += 1;
                        } else {
                            st.err += 1;
                        }
                        for next_url in discovered {
                            if st.visited.insert(next_url.clone()) {
                                st.queue.push_back((next_url, depth + 1));
                            }
                        }
                        cvar.notify_all();
                        if opts.show_progress && (st.done % 10 == 0 || (st.active == 0 && st.queue.is_empty()) || st.done == opts.max_pages) {
                            Some((st.done, st.ok, st.err))
                        } else {
                            None
                        }
                    };

                    if let Some((done, ok, err)) = progress_snapshot {
                        print_progress(done, Some(opts.max_pages), ok, err, start);
                    }
                }
            }));
        }
        for handle in handles {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(e),
                Err(_) => return Err("crawl worker panicked".to_string()),
            }
        }
        Ok(())
    })
}

fn crawl_sitemap(opts: &Options, sitemap_url: &str, format: args::DumpFormat) -> Result<(), String> {
    const MAX_CHILD_SITEMAPS: usize = 16;
    let mut session = build_session_with_history(opts, false)?;
    let resp = session
        .client
        .get(sitemap_url)
        .map_err(|e| format!("failed to fetch sitemap '{}': {}", sitemap_url, e))?;
    let xml = String::from_utf8_lossy(&resp.body);
    let initial_locs = extract_sitemap_urls(&xml);

    let mut page_urls: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut child_sitemaps: Vec<String> = Vec::new();

    for loc in initial_locs {
        let trimmed = loc.split_once('#').map(|(u, _)| u).unwrap_or(&loc).trim();
        let lower_path = trimmed
            .split_once('?')
            .map(|(u, _)| u)
            .unwrap_or(trimmed)
            .to_ascii_lowercase();
        if lower_path.ends_with(".xml") && child_sitemaps.len() < MAX_CHILD_SITEMAPS {
            child_sitemaps.push(trimmed.to_string());
        } else if let Some(norm) = normalize_crawl_url(trimmed) {
            if url_matches_filters(&norm, opts) && seen.insert(norm.clone()) {
                page_urls.push(norm);
                if page_urls.len() >= opts.max_pages {
                    break;
                }
            }
        }
    }

    if page_urls.len() < opts.max_pages {
        for child_url in child_sitemaps {
            if page_urls.len() >= opts.max_pages {
                break;
            }
            if let Ok(child_resp) = session.client.get(&child_url) {
                let child_xml = String::from_utf8_lossy(&child_resp.body);
                for loc in extract_sitemap_urls(&child_xml) {
                    if let Some(norm) = normalize_crawl_url(&loc) {
                        if url_matches_filters(&norm, opts) && seen.insert(norm.clone()) {
                            page_urls.push(norm);
                            if page_urls.len() >= opts.max_pages {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    if page_urls.is_empty() {
        return Ok(());
    }
    dump_batch(opts, format, &page_urls, true)
}

fn dump_batch(
    opts: &Options,
    format: args::DumpFormat,
    urls: &[String],
    keep_going: bool,
) -> Result<(), String> {
    let start = Instant::now();
    let jobs = opts.jobs.max(1).min(urls.len());
    let block_counts: Option<SharedBlockCounts> = opts
        .dedup_blocks
        .then(|| Arc::new(Mutex::new(HashMap::new())));
    if jobs == 1 {
        let mut session = build_session_for_format(opts, format, opts.enable_js)?;
        let mut js_fallback: Option<BrowserSession> = None;
        let stdout = io::stdout();
        let mut out_lock = stdout.lock();
        let mut ok_count = 0usize;
        let mut err_count = 0usize;
        for (i, url) in urls.iter().enumerate() {
            let chunk = process_one_url_with_dedup(
                &mut session,
                &mut js_fallback,
                opts,
                format,
                url,
                keep_going,
                block_counts.as_ref(),
            )?;
            if chunk.contains("\"ok\":false") || chunk.is_empty() {
                err_count += 1;
            } else {
                ok_count += 1;
            }
            if !chunk.is_empty() {
                out_lock
                    .write_all(chunk.as_bytes())
                    .map_err(|e| format!("failed to write stdout: {}", e))?;
                out_lock
                    .flush()
                    .map_err(|e| format!("failed to flush stdout: {}", e))?;
            }
            let done = i + 1;
            if opts.show_progress && (done % 10 == 0 || done == urls.len()) {
                print_progress(done, Some(urls.len()), ok_count, err_count, start);
            }
        }
        if opts.show_stats {
            eprint!("{}", format_stats(&session));
        }
        return Ok(());
    }

    let next_idx = AtomicUsize::new(0);
    let done_count = AtomicUsize::new(0);
    let ok_count = AtomicUsize::new(0);
    let err_count = AtomicUsize::new(0);
    let shared_dns = orvix_agent::SharedDnsCache::default();
    let shared_css = BrowserSession::new_shared_stylesheet_cache();
    let shared_pool = orvix_agent::SharedConnPool::default();
    let shared_cookies = orvix_agent::CookieJar::new();
    if let Some(ref path) = opts.cookie_jar {
        let _ = shared_cookies.load_file(path);
    }
    let shared_rate = Arc::new(orvix_agent::RateLimiter::new(opts.rate_limit_ms));
    let stdout = Mutex::new(io::stdout());

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(jobs);
        for _ in 0..jobs {
            let opts = opts.clone();
            let dns = Arc::clone(&shared_dns);
            let css = Arc::clone(&shared_css);
            let pool = shared_pool.clone();
            let cookies = shared_cookies.clone();
            let rate = Arc::clone(&shared_rate);
            let blocks = block_counts.clone();
            let next_idx = &next_idx;
            let done_count = &done_count;
            let ok_count = &ok_count;
            let err_count = &err_count;
            let stdout = &stdout;
            handles.push(scope.spawn(move || {
                let mut session = build_session_for_format(&opts, format, opts.enable_js)?;
                let mut js_fallback: Option<BrowserSession> = None;
                session.set_shared_caches(dns, css);
                session.set_shared_conn_pool(pool);
                session.set_shared_cookie_jar(cookies);
                session.set_shared_rate_limiter(rate);
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= urls.len() {
                        break;
                    }
                    let url = &urls[idx];
                    let chunk = process_one_url_with_dedup(
                        &mut session,
                        &mut js_fallback,
                        &opts,
                        format,
                        url,
                        keep_going,
                        blocks.as_ref(),
                    )?;
                    let is_err = chunk.contains("\"ok\":false") || chunk.is_empty();
                    if !chunk.is_empty() {
                        emit_stream_output(stdout, &chunk)?;
                    }
                    let done = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                    let ok = if is_err {
                        ok_count.load(Ordering::Relaxed)
                    } else {
                        ok_count.fetch_add(1, Ordering::Relaxed) + 1
                    };
                    let err = if is_err {
                        err_count.fetch_add(1, Ordering::Relaxed) + 1
                    } else {
                        err_count.load(Ordering::Relaxed)
                    };
                    if opts.show_progress && (done % 10 == 0 || done == urls.len()) {
                        print_progress(done, Some(urls.len()), ok, err, start);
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
        eprintln!("orvix: error: {}", msg);
        process::exit(1);
    }
}
