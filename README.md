<p align="center">
  <img src="docs/assets/orvix-logo.png" alt="ORVIX Logo" width="160" height="160" />
</p>

<h1 align="center">ORVIX</h1>

<p align="center">
  <b>3.32 MiB AI-native web browser &amp; high-speed headless scraping engine in pure Rust.</b><br/>
  No Chromium. No Blink. No V8. No telemetry. <b>Zero crates.io dependencies.</b>
</p>

<p align="center">
  <a href="https://github.com/v54087912-collab/ORVIX_webengine/actions/workflows/ci.yml"><img src="https://github.com/v54087912-collab/ORVIX_webengine/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/license-Proprietary-blue.svg" alt="License: Proprietary" />
  <img src="https://img.shields.io/badge/Rust-2021-orange.svg?logo=rust" alt="Rust edition 2021" />
  <img src="https://img.shields.io/badge/crates.io%20deps-0-22d3ee.svg" alt="crates.io dependencies: 0" />
  <img src="https://img.shields.io/badge/binary-3.32%20MiB-22d3ee.svg" alt="Binary: 3.32 MiB" />
</p>

<p align="center">
  <a href="https://orvixweb.pages.dev/"><b>Website</b></a> &bull;
  <a href="https://orvixweb.pages.dev/docs/"><b>Docs</b></a> &bull;
  <a href="https://orvixweb.pages.dev/llms.txt"><b>llms.txt</b></a> &bull;
  <a href="https://orvixweb.pages.dev/llms-full.txt"><b>llms-full.txt</b></a>
</p>

---

## Why ORVIX?

- **3.32 MiB binary (~1.5 MB zipped).** Links only system libraries (`OpenSSL`, `zlib`, `brotli`). Zero crates.io dependencies.
- **5.6 MiB RSS &amp; 3,888 pages/sec (CI).** AI mode (`--profile ai`) skips external CSS and full CSS cascade while respecting inline `display: none` — cutting Wikipedia/GitHub RAM by **10–14&times;**.
- **Modern SPA &amp; Tailwind v4 ready.** Sandboxed QuickJS-ng (`64 MB` soft cap with auto-escalation to `256 MB` / `128 MB` Android, `8 s` timeout), `import.meta.url`/`resolve`, `<script type="importmap">`, `TextEncoder`/`TextDecoder`, `AbortController`, in-memory `indexedDB`/`IDBKeyRange`, `BroadcastChannel`, `MessageChannel`, `createElementNS`, `isEqualNode`, `Audio`/`Image`/`document.fonts`, and CSS `@layer` + `calc()` + `vw`/`vh`/`dvh` + parent-relative `<img>` sizing.
- **Built-in 20-tool MCP server.** Smart `navigate` (`wait_for_selector`, `content_ready`, JS error diagnostics & `fallback_data`), `extract_data`, blank-page screenshot detection, and per-call JS limits — ready for Claude Code, Cursor, OpenCode, and Antigravity (`orvix mcp`).
- **Prebuilt for 3 platforms.** Linux `x86_64` (default + visual), Windows `x86_64` (standalone static EXE), and Android `AArch64` (`ELF64 PIE`, slim static OpenSSL 3.4).

## Verified CI Performance

| Platform | Binary (ZIP) | Pre-Build Tests | Post-Build Deep Tests | 100-page Crawl (`-j 4`) | RSS (AI mode) |
|---|---:|---:|---:|---:|---:|
| **Linux x86_64 (default)** | `3.32 MiB` (`3,478,504 B`) | **444 / 444 PASS** *(incl. visual)* | **18 / 18 PASS** | **25.7 ms (3,888 p/s)** | **5.6 MiB** |
| **Linux x86_64 (visual)** | `3.35 MiB` (`3,508,328 B`) | *(above)* | **18 / 18 PASS** | **25.7 ms (3,894 p/s)** | **6.4 MiB** |
| **Windows x86_64** | `9.26 MiB` (`9,704,960 B`) | *(fast push)* | **18 / 18 PASS** | **96.6 ms (1,035 p/s)** | **7.0 MiB** |
| **Android AArch64** | `7.19 MiB` (`7,535,368 B`) | *(fast push)* | ELF verified | Termux / ADB ready | static OpenSSL 3.4 |

Full historical benchmark methodology: [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md).

## Quick Start (AI Scraping)

```bash
# Clean main-content Markdown (zero CSS cascade, boilerplate stripped)
orvix get https://example.org

# DOM-only fast path with CSS selector & token budget
orvix get https://example.org --selector "main article" --max-tokens 1500

# Zero-JS structured JSON (meta, OG, JSON-LD, __NEXT_DATA__, markdown, RAG chunks)
orvix data https://en.wikipedia.org/wiki/Rust_(programming_language) --chunk 1200

# Adaptive JS: zero-JS first, boots QuickJS-ng only on detected SPA shells
orvix data https://example.org --js-auto

# Parallel same-domain BFS crawl streaming JSONL + clean .md export
orvix crawl https://docs.example.org --depth 2 --max-pages 100 -j 4 \
  --include /docs/ --exclude /login --retries 2 --delay-ms 50 \
  --progress --out-dir ./docs

# XML sitemap / sitemap index crawler streaming JSONL
orvix sitemap https://example.org/sitemap.xml -j 4 --max-pages 200 --progress

# Streaming JSONL batch crawl from stdin (dedup + error isolation, flat RAM)
cat urls.txt | orvix --profile ai --dump jsonl --stdin --dedup -j 8 --progress

# Clean viewport screenshot shorthand
orvix shot https://example.org out.png --viewport 1280x720
```

## MCP Server (20 Tools)

```bash
claude mcp add orvix -- /absolute/path/to/orvix mcp
```

```json
{
  "mcpServers": {
    "orvix": {
      "command": "/absolute/path/to/orvix",
      "args": ["mcp"]
    }
  }
}
```

Tools: `navigate`, `back`, `forward`, `reload`, `snapshot`, `extract_links`, `extract_text`, `extract_data`, `click`, `fill`, `submit`, `set_viewport`, `screenshot`, `eval`, `console`, `wait_timers`, `stats`, `cookies_clear`, `block_domain`, `search`.

`navigate` supports `wait_for_selector`, `wait_for_text`, `wait_until` (`load` | `timers_idle` | `content_ready`), `wait_timeout_ms`, and per-call `js_mem_mb` / `js_mem_max_mb` / `js_timeout_ms` overrides (default `64 MB` soft cap with auto-escalation to `256 MB` on desktop / `128 MB` on Android, `8000 ms` timeout). Failed or blank navigations return `rendered: false`, `js_error`, `warnings`, and zero-JS `fallback_data`. `screenshot` reports `is_blank` when the rendered page is nearly uniform.

## Build from Source

Requires Rust stable (edition 2021) plus OpenSSL, zlib, and brotli dev headers (`libssl-dev`, `zlib1g-dev`, `libbrotli-dev` on Debian/Ubuntu):

```bash
git clone https://github.com/v54087912-collab/ORVIX_webengine.git
cd webengine

cargo build --release                    # default build
cargo build --release --features visual  # FreeType/Fontconfig + PNG/JPEG/optional WebP
cargo test --workspace
```

## Architecture

| Crate | Purpose | External deps |
|---|---|---|
| `orvix-cli` | `orvix` binary: CLI, short commands, parallel crawler, sitemap, TUI, X11 `--gui`, `orvix mcp` | `std` only |
| `orvix-agent` | JSON parser/serializer, `BrowserSession`, JSON-RPC loop, loopback HTTP API, 20-tool MCP server | `std` only |
| `orvix-net` | HTTP/1.1 keep-alive + strict OpenSSL TLS, gzip/deflate/brotli, cookies, tracker blocking, `file://` (POSIX + Windows) | `std` + OpenSSL/zlib/brotli |
| `orvix-dom` | Arena DOM, HTML parser, CSS cascade, selectors, XML sitemap, zero-JS structured extraction, RAG chunking | `std` only |
| `orvix-layout` | Block/inline/flex/grid/table layout, inline SVG, bitmap font, PNG encoder, optional FreeType visual mode | `std` (+ FreeType in visual) |
| `orvix-js` | Sandboxed QuickJS-ng `v0.18.0` with DOM/Web API bridge, timers, and routed `fetch()` | `std` + vendored MIT C core |

## Website &amp; AI Docs

Static zero-dependency website lives in [`site/`](site/):
- `/` — Landing page, benchmarks, CLI showcase, downloads &amp; FAQs
- `/docs/` — Full CLI, AI scraping, schema, MCP &amp; troubleshooting documentation
- `/llms.txt` &amp; `/llms-full.txt` — AI-ingestible docs
- `/sitemap.xml` &amp; `/robots.txt` — Crawler-ready index

## License

Proprietary — All Rights Reserved. (`vendor/quickjs-ng` is MIT-licensed; see `vendor/quickjs-ng/LICENSE`.)
