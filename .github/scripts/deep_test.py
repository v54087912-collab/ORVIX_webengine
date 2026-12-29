#!/usr/bin/env python3
"""Post-build deep test suite & Markdown result report generator for orvix CI.

Runs comprehensive functional, security, AI-scraping, streaming JSONL crawl,
screenshot, and MCP stdio checks against the actual built release binary,
combines them with the pre-build `cargo test` log summary, and writes a clean
`result.md` file ready to send directly to Telegram.

Uses only Python stdlib (works identically on Linux and Windows runners).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


class QuietHandler(SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        if self.path.startswith("/searx"):
            payload = json.dumps(
                {
                    "query": self.path,
                    "results": [
                        {
                            "title": "Rust Programming Language",
                            "url": "https://rust-lang.org/",
                            "content": "Fast and reliable systems language.",
                        },
                        {
                            "title": "The Rust Book",
                            "url": "https://doc.rust-lang.org/book/",
                            "content": "Official guide to learning Rust.",
                        },
                        {
                            "title": "Crates Registry",
                            "url": "https://crates.io/",
                            "content": "Community packages for Rust.",
                        },
                        {
                            "title": "Fourth Result",
                            "url": "https://example.org/four",
                            "content": "Extra item for limit testing.",
                        },
                    ],
                }
            ).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
            return
        super().do_GET()

    def log_message(self, format, *args):
        pass


def parse_cargo_test_log(log_path: Path) -> tuple[list[dict], int, int]:
    """Extract per-suite `test result:` summaries from a cargo test log."""
    if not log_path.exists():
        return [], 0, 0
    text = log_path.read_text(encoding="utf-8", errors="replace")
    suites: list[dict] = []
    current_suite = "unknown"
    total_pass = 0
    total_fail = 0
    suite_re = re.compile(r"Running(?: unittests)?\s+([^\s(]+)")
    res_re = re.compile(
        r"test result:\s+(ok|FAILED)\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored"
    )
    for line in text.splitlines():
        sm = suite_re.search(line)
        if sm:
            current_suite = sm.group(1)
        rm = res_re.search(line)
        if rm:
            status, passed, failed, ignored = rm.group(1), int(rm.group(2)), int(rm.group(3)), int(rm.group(4))
            suites.append(
                {
                    "suite": current_suite,
                    "status": status,
                    "passed": passed,
                    "failed": failed,
                    "ignored": ignored,
                }
            )
            total_pass += passed
            total_fail += failed
    return suites, total_pass, total_fail


def build_fixtures(root: Path) -> None:
    para = (
        "<p>orvix is a fast, minimal, privacy-first browser and AI scraping engine "
        "built in Rust with zero crates.io dependencies.</p>\n"
    )
    article = (
        "<!doctype html><html><head><title>Deep Test Article</title></head>"
        "<body><nav><a href='/nav'>NAV_NOISE</a></nav>"
        "<main><h1>Deep Test Heading</h1>"
        + (para * 80)
        + "<aside>ASIDE_NOISE</aside></main>"
        "<footer>FOOTER_NOISE</footer></body></html>\n"
    )
    (root / "article.html").write_text(article, encoding="utf-8")

    jsdom = """<!doctype html><html><head><title>JS DOM</title></head>
<body><ul id="list"></ul><p id="out"></p>
<script>
const ul = document.getElementById('list');
let sum = 0;
for (let i = 1; i <= 40; i++) {
  const li = document.createElement('li');
  li.textContent = 'Item ' + i;
  ul.appendChild(li);
  sum += i;
}
document.getElementById('out').textContent = 'sum=' + sum;
</script></body></html>
"""
    (root / "jsdom.html").write_text(jsdom, encoding="utf-8")

    structured = """<!doctype html><html><head>
<title>Structured Page</title>
<meta name="description" content="AI scraper test desc">
<meta property="og:title" content="OG orvix">
<link rel="canonical" href="/canonical-page">
<script type="application/ld+json">{"@type":"Article","headline":"Hello AI"}</script>
<script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"ok":true}}}</script>
</head><body><main><h1>Structured Heading</h1><p>This is clean main content text for the structured data extraction test with enough words to exceed minimum length.</p></main>
<nav>DROP_ME_NAV</nav><footer>DROP_ME_FOOTER</footer></body></html>
"""
    (root / "structured.html").write_text(structured, encoding="utf-8")

    spa = """<!doctype html><html><head><title>SPA Shell</title></head>
<body><div id="__next"></div><script src="/bundle.js"></script></body></html>
"""
    (root / "spa.html").write_text(spa, encoding="utf-8")

    shot = """<!doctype html><html><head><style>
body { margin: 0; background: #0f172a; color: #f8fafc; font-family: sans-serif; }
.wrap { display: flex; gap: 16px; padding: 24px; }
.card { width: 280px; background: #1e293b; padding: 16px; border: 1px solid #38bdf8; }
</style></head><body><div class="wrap">
<div class="card"><h1>Card A</h1><p>Visual render test</p></div>
<div class="card"><h1>Card B</h1><p>Flexbox layout test</p></div>
</div></body></html>
"""
    (root / "screenshot.html").write_text(shot, encoding="utf-8")

    crawl_dir = root / "crawl"
    crawl_dir.mkdir(exist_ok=True)
    block = "<div class='b'><p>Crawl test paragraph with realistic body text and <a href='/article.html'>link</a>.</p></div>\n" * 20
    for i in range(100):
        (crawl_dir / f"{i}.html").write_text(
            f"<!doctype html><html><head><title>Page {i}</title></head><body><h1>Page {i}</h1>{block}</body></html>\n",
            encoding="utf-8",
        )
    (root / "sitemap.xml").write_text(
        "<?xml version='1.0'?><urlset>"
        "<url><loc>__BASE__/article.html</loc></url>"
        "<url><loc><![CDATA[__BASE__/structured.html]]></loc></url>"
        "</urlset>\n",
        encoding="utf-8",
    )


def run_check(name: str, fn) -> dict:
    t0 = time.perf_counter()
    try:
        detail = fn()
        dt_ms = (time.perf_counter() - t0) * 1000.0
        return {"name": name, "ok": True, "ms": dt_ms, "detail": detail}
    except Exception as exc:
        dt_ms = (time.perf_counter() - t0) * 1000.0
        return {"name": name, "ok": False, "ms": dt_ms, "detail": str(exc)}


def test_binary(binary: Path, label: str) -> tuple[list[dict], bool]:
    results: list[dict] = []
    if not binary.exists():
        results.append({"name": f"{label}: exists", "ok": False, "ms": 0.0, "detail": f"missing {binary}"})
        return results, False

    size_bytes = binary.stat().st_size
    results.append(
        {
            "name": f"{label}: binary size",
            "ok": size_bytes > 100_000,
            "ms": 0.0,
            "detail": f"{size_bytes:,} bytes ({size_bytes / (1024 * 1024):.2f} MiB)",
        }
    )

    root = Path(tempfile.mkdtemp(prefix="orvix-deeptest-"))
    shot_path = root / "out.png"
    httpd = None
    try:
        build_fixtures(root)
        handler = lambda *args, **kwargs: QuietHandler(*args, directory=str(root), **kwargs)
        httpd = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        port = httpd.server_address[1]
        threading.Thread(target=httpd.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{port}"
        bin_str = str(binary)

        def chk_version():
            r = subprocess.run([bin_str, "--version"], capture_output=True, text=True, timeout=15)
            assert r.returncode == 0 and "orvix" in r.stdout.lower(), r.stderr or r.stdout
            return r.stdout.strip()

        def chk_help():
            r = subprocess.run([bin_str, "--help"], capture_output=True, text=True, timeout=15)
            assert r.returncode == 0
            for flag in ("--profile privacy|compat|ai", "--dump", "--stdin", "--dedup", "--only-main", "--max-tokens", "mcp"):
                assert flag in r.stdout, f"missing flag in help: {flag}"
            return "all AI/CLI flags present"

        def chk_article_md():
            times = []
            out = ""
            for _ in range(3):
                t0 = time.perf_counter()
                r = subprocess.run(
                    [bin_str, "--profile", "ai", "--headless", "--dump", "markdown", f"{base}/article.html"],
                    capture_output=True,
                    text=True,
                    timeout=20,
                )
                times.append((time.perf_counter() - t0) * 1000.0)
                assert r.returncode == 0, r.stderr
                out = r.stdout
            assert "# Deep Test Heading" in out
            assert "NAV_NOISE" not in out and "ASIDE_NOISE" not in out and "FOOTER_NOISE" not in out
            return f"median {statistics.median(times):.2f} ms, boilerplate stripped"

        def chk_js_dom():
            r = subprocess.run(
                [bin_str, "--profile", "compat", "--headless", "--dump", "text", f"{base}/jsdom.html"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r.returncode == 0, r.stderr
            assert "sum=820" in r.stdout and "Item 40" in r.stdout, r.stdout[:300]
            return "QuickJS-ng rendered 40 items + sum=820"

        def chk_structured_data():
            r = subprocess.run(
                [bin_str, "--profile", "ai", "--headless", "--dump", "data", f"{base}/structured.html"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r.returncode == 0, r.stderr
            obj = json.loads(r.stdout)
            meta = obj["meta"]
            assert meta["description"] == "AI scraper test desc"
            assert meta["canonical"] == f"{base}/canonical-page"
            assert meta["og"]["og:title"] == "OG orvix"
            assert meta["json_ld"][0]["headline"] == "Hello AI"
            assert meta["embedded_json"]["__NEXT_DATA__"]["props"]["pageProps"]["ok"] is True
            assert obj["spa_shell"] is False
            assert "DROP_ME_NAV" not in obj["markdown"] and "DROP_ME_FOOTER" not in obj["markdown"]
            return "meta + OG + JSON-LD + __NEXT_DATA__ + main-only verified"

        def chk_spa_and_budget():
            r1 = subprocess.run(
                [bin_str, "--profile", "ai", "--headless", "--dump", "data", f"{base}/spa.html"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r1.returncode == 0, r1.stderr
            assert json.loads(r1.stdout)["spa_shell"] is True

            r2 = subprocess.run(
                [bin_str, "--profile", "ai", "--headless", "--dump", "markdown", "--max-tokens", "40", f"{base}/article.html"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r2.returncode == 0, r2.stderr
            assert "truncated" in r2.stdout
            assert len(r2.stdout) <= 220, f"unexpected length {len(r2.stdout)}"
            return "SPA detected + --max-tokens truncated cleanly"

        def chk_crawl_jsonl():
            urls = [f"{base}/crawl/{i}.html" for i in range(100)]
            urls.append(urls[0])  # duplicate
            urls.append("https://invalid.orvix-deeptest.invalid")  # error isolation
            t0 = time.perf_counter()
            r = subprocess.run(
                [bin_str, "--profile", "ai", "--headless", "--dump", "jsonl", "--stdin", "--dedup", "-j", "4"],
                input="\n".join(urls) + "\n",
                capture_output=True,
                text=True,
                timeout=60,
            )
            dt_s = time.perf_counter() - t0
            assert r.returncode == 0, r.stderr
            lines = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
            ok_count = sum(1 for x in lines if x.get("ok"))
            err_count = sum(1 for x in lines if not x.get("ok"))
            assert len(lines) == 101, f"expected 101 deduped lines, got {len(lines)}"
            assert ok_count == 100 and err_count == 1, f"ok={ok_count}, err={err_count}"
            return f"100p OK + 1 err isolated + 1 deduped in {dt_s * 1000:.1f} ms ({100 / max(dt_s, 0.001):.0f} p/s)"

        def chk_privacy_block():
            r = subprocess.run(
                [bin_str, "--profile", "privacy", "--headless", "--dump", "text", "http://example.com"],
                capture_output=True,
                text=True,
                timeout=15,
            )
            assert r.returncode != 0, "privacy profile should block non-local plain HTTP"
            return "blocked non-local plain HTTP as expected"

        def chk_screenshot():
            r = subprocess.run(
                [bin_str, "--headless", "--screenshot", str(shot_path), "--viewport", "800x480", f"{base}/screenshot.html"],
                capture_output=True,
                text=True,
                timeout=25,
            )
            assert r.returncode == 0, r.stderr
            data = shot_path.read_bytes()
            assert data.startswith(b"\x89PNG\r\n\x1a\n") and len(data) > 500
            return f"valid PNG ({len(data):,} bytes)"

        def chk_mcp():
            msgs = [
                {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "ci", "version": "1.0"}}},
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
                {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "navigate", "arguments": {"url": f"{base}/article.html", "wait_until": "content_ready"}}},
                {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "extract_data", "arguments": {"chunk": 200}}},
                {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "screenshot", "arguments": {}}},
            ]
            payload = "\n".join(json.dumps(m) for m in msgs) + "\n"
            r = subprocess.run([bin_str, "mcp"], input=payload, capture_output=True, text=True, timeout=20)
            assert r.returncode == 0, r.stderr
            replies = [json.loads(line) for line in r.stdout.strip().splitlines() if line.strip()]
            tools = replies[1]["result"]["tools"]
            names = {t["name"] for t in tools}
            assert len(tools) >= 20, f"expected >=20 MCP tools, got {len(tools)}"
            assert "extract_data" in names, f"missing extract_data in {names}"
            nav_obj = json.loads(replies[2]["result"]["content"][0]["text"])
            assert "rendered" in nav_obj and "warnings" in nav_obj and nav_obj.get("wait_satisfied") is True, nav_obj
            data_obj = json.loads(replies[3]["result"]["content"][0]["text"])
            assert "meta" in data_obj and "chunks" in data_obj, data_obj
            shot_sc = replies[4]["result"].get("structuredContent", {})
            assert "is_blank" in shot_sc, replies[4]
            return f"{len(tools)} MCP tools + smart navigate + extract_data + blank check OK"

        def chk_search_cli_and_mcp():
            # 1. CLI JSON search with --search-url and --limit
            r_json = subprocess.run(
                [bin_str, "search", "rust", "web", "engine", "--search-url", f"{base}/searx", "--limit", "2"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_json.returncode == 0, r_json.stderr
            obj = json.loads(r_json.stdout)
            assert obj["engine"] == "searxng", obj
            assert obj["query"] == "rust web engine", obj
            assert obj["count"] == 2 and len(obj["results"]) == 2, obj
            assert obj["results"][0]["url"] == "https://rust-lang.org/", obj
            assert obj["results"][1]["title"] == "The Rust Book", obj

            # 2. CLI Markdown & Text formats
            r_md = subprocess.run(
                [bin_str, "search", "rust", "--search-url", f"{base}/searx", "--limit", "2", "--dump", "markdown"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_md.returncode == 0, r_md.stderr
            assert "1. [Rust Programming Language](https://rust-lang.org/)" in r_md.stdout, r_md.stdout

            r_txt = subprocess.run(
                [bin_str, "search", "rust", "--search-url", f"{base}/searx", "--limit", "2", "--dump", "text"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_txt.returncode == 0, r_txt.stderr
            assert "Rust Programming Language" in r_txt.stdout and "https://rust-lang.org/" in r_txt.stdout, r_txt.stdout

            # 3. Validation checks
            assert subprocess.run([bin_str, "search"], capture_output=True, timeout=10).returncode != 0
            assert subprocess.run([bin_str, "search", "rust", "--limit", "0"], capture_output=True, timeout=10).returncode != 0

            # 4. MCP tool #19 `search` (must preserve loaded page & history)
            msgs = [
                {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "ci", "version": "1.0"}}},
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "navigate", "arguments": {"url": f"{base}/article.html"}}},
                {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "search", "arguments": {"query": "rust", "limit": 3, "search_url": f"{base}/searx"}}},
                {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "extract_text", "arguments": {}}},
            ]
            payload = "\n".join(json.dumps(m) for m in msgs) + "\n"
            r_mcp = subprocess.run([bin_str, "mcp"], input=payload, capture_output=True, text=True, timeout=20)
            assert r_mcp.returncode == 0, r_mcp.stderr
            replies = [json.loads(line) for line in r_mcp.stdout.strip().splitlines() if line.strip()]
            search_rep = next(x for x in replies if x.get("id") == 3)["result"]
            assert search_rep["isError"] is False, search_rep
            s_obj = json.loads(search_rep["content"][0]["text"])
            assert s_obj["engine"] == "searxng" and s_obj["count"] == 3, s_obj
            ext_rep = next(x for x in replies if x.get("id") == 4)["result"]
            assert "Deep Test Heading" in ext_rep["content"][0]["text"], ext_rep
            return "CLI (json/md/text/validation) + MCP search tool OK"

        def chk_rss_stats():
            r = subprocess.run(
                [bin_str, "--profile", "ai", "--headless", "--dump", "text", "--stats", f"{base}/article.html"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r.returncode == 0, r.stderr
            m = re.search(r"RSS memory:\s+([^\n]+)", r.stderr)
            return f"RSS={m.group(1).strip() if m else 'n/a'}"

        def chk_short_subcommands_selector_chunk():
            r_get = subprocess.run(
                [bin_str, "get", f"{base}/structured.html", "--selector", "main h1"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_get.returncode == 0, r_get.stderr
            assert "Structured Heading" in r_get.stdout and "DROP_ME_NAV" not in r_get.stdout

            r_data = subprocess.run(
                [bin_str, "data", f"{base}/article.html", "--chunk", "600"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_data.returncode == 0, r_data.stderr
            obj = json.loads(r_data.stdout)
            assert len(obj.get("chunks", [])) >= 2, "expected RAG chunks"

            r_crawl = subprocess.run(
                [bin_str, "crawl", f"{base}/crawl/0.html", "--depth", "1", "--max-pages", "3"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_crawl.returncode == 0, r_crawl.stderr
            rows = [json.loads(line) for line in r_crawl.stdout.strip().splitlines() if line.strip()]
            assert len(rows) >= 2 and all(x.get("ok") for x in rows), f"crawl rows={len(rows)}"
            return f"get/--selector OK, data/--chunk ({len(obj['chunks'])} chunks), crawl ({len(rows)} pages)"

        def chk_js_auto():
            spa_js = (
                "<!doctype html><html><body><div id='__next'></div>"
                "<script>document.getElementById('__next').textContent='HYDRATED_OK';</script>"
                "</body></html>"
            )
            (root / "spa_js.html").write_text(spa_js, encoding="utf-8")
            r = subprocess.run(
                [bin_str, "data", f"{base}/spa_js.html", "--js-auto"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r.returncode == 0, r.stderr
            obj = json.loads(r.stdout)
            assert obj.get("js_used") is True and "HYDRATED_OK" in obj.get("markdown", ""), r.stdout[:300]
            return "SPA auto-detected and hydrated via QuickJS-ng"

        def chk_sitemap_and_parallel_crawl():
            sm_path = root / "sitemap.xml"
            sm_path.write_text(
                sm_path.read_text(encoding="utf-8").replace("__BASE__", base),
                encoding="utf-8",
            )
            r_sm = subprocess.run(
                [bin_str, "sitemap", f"{base}/sitemap.xml", "-j", "2", "--max-pages", "5", "--progress"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_sm.returncode == 0, r_sm.stderr
            sm_rows = [json.loads(line) for line in r_sm.stdout.strip().splitlines() if line.strip()]
            assert len(sm_rows) == 2 and all(x.get("ok") for x in sm_rows), f"sitemap rows={len(sm_rows)}"
            assert "p/s" in r_sm.stderr, f"missing progress output: {r_sm.stderr}"

            r_pc = subprocess.run(
                [
                    bin_str,
                    "crawl",
                    f"{base}/crawl/0.html",
                    "--depth",
                    "1",
                    "--max-pages",
                    "4",
                    "-j",
                    "2",
                    "--include",
                    "/article",
                    "--progress",
                ],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_pc.returncode == 0, r_pc.stderr
            pc_rows = [json.loads(line) for line in r_pc.stdout.strip().splitlines() if line.strip()]
            assert len(pc_rows) == 2 and all(x.get("ok") for x in pc_rows), f"crawl rows={len(pc_rows)}"
            return "sitemap (-j 2) + parallel crawl (--include/--progress) OK"

        def chk_out_dir_and_links():
            out_dir = root / "md_export"
            r_exp = subprocess.run(
                [
                    bin_str,
                    "crawl",
                    f"{base}/crawl/0.html",
                    "--depth",
                    "1",
                    "--max-pages",
                    "2",
                    "--retries",
                    "1",
                    "--out-dir",
                    str(out_dir),
                ],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_exp.returncode == 0, r_exp.stderr
            mds = list(out_dir.glob("*.md"))
            assert len(mds) >= 1 and (out_dir / "index.jsonl").exists(), f"md={len(mds)}"
            assert mds[0].read_text(encoding="utf-8").startswith("---\nurl: \"")

            r_links = subprocess.run(
                [bin_str, "--profile", "ai", "--headless", "--dump", "links", f"{base}/crawl/0.html"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_links.returncode == 0 and "/article.html" in r_links.stdout, r_links.stdout[:200]
            return f"--out-dir ({len(mds)} .md + index.jsonl) + links fast-path OK"

        def chk_doctor_cache_and_min_words():
            r_doc = subprocess.run([bin_str, "doctor"], capture_output=True, text=True, timeout=20)
            assert (
                r_doc.returncode == 0
                and "ALL CHECKS PASSED" in r_doc.stdout
                and "SPA APIs:" in r_doc.stdout
                and "Error diag:" in r_doc.stdout
            ), r_doc.stdout + r_doc.stderr

            cache_dir = root / "cache"
            r_warm = subprocess.run(
                [bin_str, "get", f"{base}/article.html", "--cache-dir", str(cache_dir), "--cache-ttl", "300"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_warm.returncode == 0 and "Deep Test Heading" in r_warm.stdout, r_warm.stderr
            assert len(list(cache_dir.glob("*.cache"))) == 1

            r_thin = subprocess.run(
                [bin_str, "get", f"{base}/spa.html", "--min-words", "100"],
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_thin.returncode == 0 and r_thin.stdout.strip() == ""

            r_dd = subprocess.run(
                [bin_str, "--profile", "ai", "--headless", "--dump", "jsonl", "--stdin", "--dedup-blocks", "-j", "1"],
                input=f"{base}/crawl/0.html\n{base}/crawl/1.html\n{base}/crawl/2.html\n",
                capture_output=True,
                text=True,
                timeout=20,
            )
            assert r_dd.returncode == 0, r_dd.stderr
            dd_rows = [json.loads(line) for line in r_dd.stdout.strip().splitlines() if line.strip()]
            assert len(dd_rows) == 3 and "Crawl test paragraph" not in dd_rows[2]["markdown"]
            return "doctor PASS + --cache-dir hit + --min-words + --dedup-blocks OK"

        for name, fn in [
            (f"{label}: version", chk_version),
            (f"{label}: help flags", chk_help),
            (f"{label}: doctor self-check + --cache-dir + --min-words", chk_doctor_cache_and_min_words),
            (f"{label}: article markdown + --only-main", chk_article_md),
            (f"{label}: QuickJS-ng DOM (40 li + sum=820)", chk_js_dom),
            (f"{label}: zero-JS structured data (JSON-LD/OG/NEXT)", chk_structured_data),
            (f"{label}: SPA shell + --max-tokens budget", chk_spa_and_budget),
            (f"{label}: short cmds (get/data/crawl) + --selector/--chunk", chk_short_subcommands_selector_chunk),
            (f"{label}: adaptive --js-auto SPA hydration", chk_js_auto),
            (f"{label}: sitemap + parallel crawl (-j 2, --include, --progress)", chk_sitemap_and_parallel_crawl),
            (f"{label}: --out-dir export + --retries + links fast-path", chk_out_dir_and_links),
            (f"{label}: 100-page streaming JSONL crawl (-j 4)", chk_crawl_jsonl),
            (f"{label}: privacy HTTPS-only guard", chk_privacy_block),
            (f"{label}: PNG screenshot 800x480", chk_screenshot),
            (f"{label}: MCP stdio (20 tools)", chk_mcp),
            (f"{label}: search CLI + MCP tool (SearXNG mock)", chk_search_cli_and_mcp),
            (f"{label}: RSS memory stats", chk_rss_stats),
        ]:
            results.append(run_check(name, fn))
    finally:
        if httpd is not None:
            httpd.shutdown()
            httpd.server_close()
        shutil.rmtree(root, ignore_errors=True)

    all_ok = all(r["ok"] for r in results)
    return results, all_ok


def format_markdown(
    platform: str,
    pre_suites: list[dict],
    pre_pass: int,
    pre_fail: int,
    pre_note: str,
    post_results: list[dict],
    post_note: str,
    overall_ok: bool,
) -> str:
    sha = os.environ.get("GITHUB_SHA", "local")[:7]
    repo = os.environ.get("GITHUB_REPOSITORY", "orvix")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if run_id else "local"
    verdict = "PASS" if overall_ok else "FAIL"

    lines = [
        f"# orvix Deep Test Report — `{platform}`",
        "",
        f"- **Verdict:** `{verdict}`",
        f"- **Commit:** `{sha}`",
        f"- **Run:** {run_url}",
        f"- **Timestamp (UTC):** {time.strftime('%Y-%m-%d %H:%M:%S', time.gmtime())}",
        "",
        "## 1. Pre-Build Deep Tests (`cargo test`)",
        "",
    ]
    if pre_note:
        lines.append(f"> {pre_note}\n")
    if pre_suites:
        lines.append(f"**Total:** `{pre_pass}` passed, `{pre_fail}` failed across `{len(pre_suites)}` test suites.\n")
        lines.append("| Suite | Status | Passed | Failed | Ignored |")
        lines.append("|---|---|---:|---:|---:|")
        for s in pre_suites:
            lines.append(
                f"| `{s['suite']}` | **{s['status'].upper()}** | {s['passed']} | {s['failed']} | {s['ignored']} |"
            )
    else:
        lines.append("_No executed `cargo test` suite summary found in pre-build log._")

    lines.extend(["", "## 2. Post-Build Deep Tests (Release Binary)", ""])
    if post_note:
        lines.append(f"> {post_note}\n")
    if post_results:
        pp = sum(1 for r in post_results if r["ok"])
        pf = len(post_results) - pp
        lines.append(f"**Total:** `{pp}` passed, `{pf}` failed.\n")
        lines.append("| Check | Status | Time (ms) | Detail |")
        lines.append("|---|---|---:|---|")
        for r in post_results:
            st = "PASS" if r["ok"] else "FAIL"
            detail = str(r["detail"]).replace("|", "\\|").replace("\n", " ")[:180]
            lines.append(f"| {r['name']} | **{st}** | {r['ms']:.1f} | {detail} |")
    else:
        lines.append("_Post-build runtime tests were skipped on this target._")

    lines.append("")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description="Run deep post-build tests and emit result.md")
    parser.add_argument("--platform", required=True)
    parser.add_argument("--binary", action="append", default=[], dest="binaries", help="label=path (or just path)")
    parser.add_argument("--pre-log", default="", help="Path to pre-build cargo test log")
    parser.add_argument("--pre-note", default="")
    parser.add_argument("--post-note", default="")
    parser.add_argument("--report-only", action="store_true", help="Skip execution (e.g. Android arm64 on x86_64 host)")
    parser.add_argument("--out", required=True, help="Output markdown report path")
    args = parser.parse_args()

    pre_suites, pre_pass, pre_fail = ([], 0, 0)
    if args.pre_log:
        pre_suites, pre_pass, pre_fail = parse_cargo_test_log(Path(args.pre_log))

    post_results: list[dict] = []
    post_ok = True
    if not args.report_only:
        for spec in args.binaries:
            if "=" in spec:
                label, path_str = spec.split("=", 1)
            else:
                path_str = spec
                label = Path(path_str).name
            res, ok = test_binary(Path(path_str), label)
            post_results.extend(res)
            post_ok = post_ok and ok
    else:
        for spec in args.binaries:
            path_str = spec.split("=", 1)[1] if "=" in spec else spec
            p = Path(path_str)
            exists = p.exists()
            size = p.stat().st_size if exists else 0
            post_results.append(
                {
                    "name": f"{p.name}: cross-compiled artifact",
                    "ok": exists and size > 100_000,
                    "ms": 0.0,
                    "detail": f"{size:,} bytes ({size / (1024 * 1024):.2f} MiB)" if exists else "missing",
                }
            )
            post_ok = post_ok and exists and size > 100_000

    overall_ok = (pre_fail == 0) and post_ok
    md = format_markdown(
        platform=args.platform,
        pre_suites=pre_suites,
        pre_pass=pre_pass,
        pre_fail=pre_fail,
        pre_note=args.pre_note,
        post_results=post_results,
        post_note=args.post_note,
        overall_ok=overall_ok,
    )
    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(md, encoding="utf-8")
    print(md)
    return 0 if overall_ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
