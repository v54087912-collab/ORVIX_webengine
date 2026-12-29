use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;
use std::time::Duration;

fn start_test_server() -> (String, Arc<AtomicBool>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    listener
        .set_nonblocking(true)
        .expect("set nonblocking listener");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);

    let handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");

                    let (status, ct, body) = match path {
                        "/" | "/index.html" => (
                            "200 OK",
                            "text/html",
                            concat!(
                                "<!doctype html><html><head>",
                                "<title>Home</title>",
                                "<meta name=\"description\" content=\"Home desc\">",
                                "<meta property=\"og:title\" content=\"OG Home\">",
                                "<script type=\"application/ld+json\">{\"@type\":\"WebPage\",\"name\":\"Home\"}</script>",
                                "<script id=\"__NEXT_DATA__\" type=\"application/json\">{\"ok\":true}</script>",
                                "</head><body>",
                                "<nav><a href=\"/nav-noise\">NAV_NOISE</a></nav>",
                                "<main><h1>Main Title</h1>",
                                "<p class=\"price\">$42</p>",
                                "<p>Primary body content paragraph one with useful details for AI extraction.</p>",
                                "<p>Primary body content paragraph two with additional details for chunk splitting.</p>",
                                "<p>Primary body content paragraph three with closing remarks for the test suite.</p>",
                                "<a href=\"/page2.html\">Next Page</a> ",
                                "<a href=\"/skip-me.html\">Skip Page</a> ",
                                "<a href=\"/logo.png\">Logo Asset</a> ",
                                "<a href=\"https://external.invalid/out\">External</a>",
                                "</main><footer>FOOTER_NOISE</footer></body></html>"
                            ),
                        ),
                        "/page2.html" => (
                            "200 OK",
                            "text/html",
                            "<!doctype html><html><head><title>Page 2</title></head><body><main><h1>Second Page</h1><p>Content reached via BFS crawl link.</p><p>Repeated promo banner across all crawled documentation pages here.</p></main></body></html>",
                        ),
                        "/page3.html" => (
                            "200 OK",
                            "text/html",
                            "<!doctype html><html><head><title>Page 3</title></head><body><main><h1>Third Page</h1><p>Unique third page body content.</p><p>Repeated promo banner across all crawled documentation pages here.</p></main></body></html>",
                        ),
                        "/page4.html" => (
                            "200 OK",
                            "text/html",
                            "<!doctype html><html><head><title>Page 4</title></head><body><main><h1>Fourth Page</h1><p>Unique fourth page body content.</p><p>Repeated promo banner across all crawled documentation pages here.</p></main></body></html>",
                        ),
                        "/skip-me.html" => (
                            "200 OK",
                            "text/html",
                            "<!doctype html><html><head><title>Skip</title></head><body><main><h1>SKIPPED_PAGE</h1></main></body></html>",
                        ),
                        "/sitemap.xml" => (
                            "200 OK",
                            "application/xml",
                            "<?xml version=\"1.0\"?><sitemapindex><sitemap><loc>__BASE__/sitemap-pages.xml</loc></sitemap></sitemapindex>",
                        ),
                        "/sitemap-pages.xml" => (
                            "200 OK",
                            "application/xml",
                            "<?xml version=\"1.0\"?><urlset><!-- <url><loc>__BASE__/skip-me.html</loc></url> --><url><loc>__BASE__/index.html</loc></url><url><loc><![CDATA[__BASE__/page2.html]]></loc></url></urlset>",
                        ),
                        "/spa.html" => (
                            "200 OK",
                            "text/html",
                            "<!doctype html><html><head><title>SPA</title></head><body><div id=\"__next\"></div><script>document.getElementById('__next').textContent='HYDRATED_OK';</script></body></html>",
                        ),
                        _ => (
                            "404 Not Found",
                            "text/html",
                            "<!doctype html><html><body><p>Not found</p></body></html>",
                        ),
                    };

                    let rendered_body = body.replace("__BASE__", &format!("http://{addr}"));
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{rendered_body}",
                        rendered_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    (format!("http://{addr}"), stop, handle)
}

#[test]
fn short_subcommands_selector_chunk_js_auto_and_crawl() {
    let (base, stop, handle) = start_test_server();
    let bin = env!("CARGO_BIN_EXE_orvix");

    // 1. `get --selector`: strips noise and extracts matching element only.
    let get_out = Command::new(bin)
        .args(["get", &format!("{base}/"), "--selector", ".price"])
        .output()
        .expect("run orvix get");
    assert!(
        get_out.status.success(),
        "get failed: {}",
        String::from_utf8_lossy(&get_out.stderr)
    );
    let get_stdout = String::from_utf8_lossy(&get_out.stdout);
    assert!(get_stdout.contains("$42"));
    assert!(!get_stdout.contains("NAV_NOISE"));
    assert!(!get_stdout.contains("FOOTER_NOISE"));

    // 2. `data --chunk`: zero-JS structured metadata + RAG chunks.
    let data_out = Command::new(bin)
        .args(["data", &format!("{base}/"), "--chunk", "90"])
        .output()
        .expect("run orvix data");
    assert!(
        data_out.status.success(),
        "data failed: {}",
        String::from_utf8_lossy(&data_out.stderr)
    );
    let data_stdout = String::from_utf8_lossy(&data_out.stdout);
    assert!(data_stdout.contains("\"og:title\":\"OG Home\""));
    assert!(data_stdout.contains("\"json_ld\""));
    assert!(data_stdout.contains("\"__NEXT_DATA__\""));
    assert!(data_stdout.contains("\"chunks\":["));
    assert!(data_stdout.contains("\"js_used\":false"));

    // 3. `data --js-auto`: detects SPA shell and hydrates via QuickJS-ng.
    let spa_out = Command::new(bin)
        .args(["data", &format!("{base}/spa.html"), "--js-auto"])
        .output()
        .expect("run orvix data --js-auto");
    assert!(
        spa_out.status.success(),
        "spa --js-auto failed: {}",
        String::from_utf8_lossy(&spa_out.stderr)
    );
    let spa_stdout = String::from_utf8_lossy(&spa_out.stdout);
    assert!(spa_stdout.contains("\"js_used\":true"));
    assert!(spa_stdout.contains("HYDRATED_OK"));

    // 4. Parallel `crawl -j 2 --include /page --exclude /skip --progress`.
    let crawl_out = Command::new(bin)
        .args([
            "crawl",
            &format!("{base}/index.html"),
            "--depth",
            "1",
            "--max-pages",
            "5",
            "-j",
            "2",
            "--include",
            "/page",
            "--exclude",
            "/skip",
            "--progress",
        ])
        .output()
        .expect("run orvix crawl");
    assert!(
        crawl_out.status.success(),
        "crawl failed: {}",
        String::from_utf8_lossy(&crawl_out.stderr)
    );
    let crawl_stderr = String::from_utf8_lossy(&crawl_out.stderr);
    assert!(crawl_stderr.contains("p/s"), "expected progress output on stderr, got: {crawl_stderr}");
    let crawl_lines: Vec<&str> = std::str::from_utf8(&crawl_out.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(crawl_lines.len(), 2, "expected index + page2 only, got {:?}", crawl_lines);
    assert!(crawl_lines.iter().any(|l| l.contains("Main Title")));
    assert!(crawl_lines.iter().any(|l| l.contains("Second Page")));
    assert!(!crawl_lines.iter().any(|l| l.contains("SKIPPED_PAGE")));

    // 4b. `sitemap` with sitemap index + CDATA + comment skip.
    let sm_out = Command::new(bin)
        .args([
            "sitemap",
            &format!("{base}/sitemap.xml"),
            "-j",
            "2",
            "--max-pages",
            "5",
            "--progress",
        ])
        .output()
        .expect("run orvix sitemap");
    assert!(
        sm_out.status.success(),
        "sitemap failed: {}",
        String::from_utf8_lossy(&sm_out.stderr)
    );
    let sm_lines: Vec<&str> = std::str::from_utf8(&sm_out.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(sm_lines.len(), 2, "expected 2 sitemap pages, got {:?}", sm_lines);
    assert!(sm_lines.iter().any(|l| l.contains("Main Title")));
    assert!(sm_lines.iter().any(|l| l.contains("Second Page")));

    // 5. Streaming JSONL `--stdin --dedup -j 2` with error isolation.
    let mut child = Command::new(bin)
        .args([
            "--profile",
            "ai",
            "--dump",
            "jsonl",
            "--stdin",
            "--dedup",
            "-j",
            "2",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn jsonl crawl");
    {
        let stdin = child.stdin.as_mut().expect("stdin pipe");
        writeln!(stdin, "{base}/index.html").unwrap();
        writeln!(stdin, "{base}/index.html").unwrap();
        writeln!(stdin, "https://nonexistent.orvix-test.invalid").unwrap();
    }
    let batch_out = child.wait_with_output().expect("wait jsonl crawl");
    assert!(batch_out.status.success());
    let batch_lines: Vec<&str> = std::str::from_utf8(&batch_out.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(batch_lines.len(), 2, "expected 1 deduped ok + 1 error line");
    assert!(batch_lines.iter().any(|l| l.contains("\"ok\":true")));
    assert!(batch_lines.iter().any(|l| l.contains("\"ok\":false")));

    // 6. `--out-dir` writes .md files with frontmatter + index.jsonl; `--dump links` fast path.
    let out_dir = std::env::temp_dir().join(format!(
        "orvix_outdir_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let out_dir_str = out_dir.to_string_lossy().into_owned();
    let export_out = Command::new(bin)
        .args([
            "crawl",
            &format!("{base}/index.html"),
            "--depth",
            "1",
            "--max-pages",
            "2",
            "--retries",
            "1",
            "--delay-ms",
            "1",
            "--out-dir",
            &out_dir_str,
        ])
        .output()
        .expect("run crawl --out-dir");
    assert!(
        export_out.status.success(),
        "crawl --out-dir failed: {}",
        String::from_utf8_lossy(&export_out.stderr)
    );
    let md_files: Vec<_> = std::fs::read_dir(&out_dir)
        .expect("read out_dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    assert!(!md_files.is_empty(), "expected exported .md files");
    let first_md = std::fs::read_to_string(md_files[0].path()).unwrap();
    assert!(first_md.starts_with("---\nurl: \""));
    assert!(out_dir.join("index.jsonl").exists());
    let _ = std::fs::remove_dir_all(&out_dir);

    let links_out = Command::new(bin)
        .args(["--profile", "ai", "--dump", "links", &format!("{base}/index.html")])
        .output()
        .expect("run --dump links");
    assert!(links_out.status.success());
    let links_stdout = String::from_utf8_lossy(&links_out.stdout);
    assert!(links_stdout.contains("/page2.html"));

    // 7. `orvix doctor` self-diagnostic check.
    let doc_out = Command::new(bin)
        .args(["doctor"])
        .output()
        .expect("run orvix doctor");
    assert!(
        doc_out.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&doc_out.stderr)
    );
    let doc_stdout = String::from_utf8_lossy(&doc_out.stdout);
    assert!(doc_stdout.contains("ALL CHECKS PASSED"));
    assert!(doc_stdout.contains("SPA APIs:"), "{}", doc_stdout);
    assert!(doc_stdout.contains("Error diag:"), "{}", doc_stdout);

    // 8. `--min-words` skips thin stub pages cleanly.
    let thin_out = Command::new(bin)
        .args(["get", &format!("{base}/page2.html"), "--min-words", "500"])
        .output()
        .expect("run get --min-words");
    assert!(thin_out.status.success());
    assert!(thin_out.stdout.is_empty(), "expected thin page to be filtered out");

    // 8b. `--dedup-blocks`: repeated banner kept on first 2 pages, stripped on 3rd.
    let mut dd_child = Command::new(bin)
        .args([
            "--profile",
            "ai",
            "--dump",
            "jsonl",
            "--stdin",
            "--dedup-blocks",
            "-j",
            "1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn dedup-blocks");
    {
        let stdin = dd_child.stdin.as_mut().expect("stdin");
        writeln!(stdin, "{base}/page2.html").unwrap();
        writeln!(stdin, "{base}/page3.html").unwrap();
        writeln!(stdin, "{base}/page4.html").unwrap();
    }
    let dd_out = dd_child.wait_with_output().expect("wait dedup-blocks");
    assert!(dd_out.status.success());
    let dd_lines: Vec<&str> = std::str::from_utf8(&dd_out.stdout)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(dd_lines.len(), 3);
    let banner = "Repeated promo banner across all crawled documentation pages here.";
    assert!(dd_lines[0].contains(banner));
    assert!(dd_lines[1].contains(banner));
    assert!(!dd_lines[2].contains(banner), "3rd page should strip repeated block");

    // 9. `--cache-dir` caches output and serves even after server stops.
    let cache_dir = std::env::temp_dir().join(format!(
        "orvix_cache_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let cache_str = cache_dir.to_string_lossy().into_owned();
    let warm = Command::new(bin)
        .args([
            "get",
            &format!("{base}/page2.html"),
            "--cache-dir",
            &cache_str,
            "--cache-ttl",
            "300",
        ])
        .output()
        .expect("warm cache");
    assert!(warm.status.success());
    assert!(String::from_utf8_lossy(&warm.stdout).contains("Second Page"));

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();

    let hit = Command::new(bin)
        .args([
            "get",
            &format!("{base}/page2.html"),
            "--cache-dir",
            &cache_str,
            "--cache-ttl",
            "300",
        ])
        .output()
        .expect("cache hit after server stop");
    assert!(hit.status.success(), "expected cache hit without live server");
    assert!(String::from_utf8_lossy(&hit.stdout).contains("Second Page"));
    let _ = std::fs::remove_dir_all(&cache_dir);
}
