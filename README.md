<p align="center">
  <img src="docs/assets/banner.png" alt="bareweb — a 2.48 MB browser built from scratch in Rust" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/chetanchet/bareweb/actions/workflows/ci.yml"><img src="https://github.com/chetanchet/bareweb/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue.svg" alt="License: MIT / Apache-2.0" />
  <img src="https://img.shields.io/badge/Rust-2021-orange.svg?logo=rust" alt="Rust edition 2021" />
  <img src="https://img.shields.io/badge/crates.io%20deps-0-38BDF8.svg" alt="crates.io dependencies: 0" />
  <img src="https://img.shields.io/badge/binary-2.48%20MB-38BDF8.svg" alt="Binary: 2.48 MB" />
</p>

<p align="center">
  <b>bareweb</b> is a bare-minimum, privacy-first web browser and headless AI-agent engine written in Rust.<br/>
  No Chromium. No Blink. No V8. No telemetry. <b>Zero crates.io dependencies.</b>
</p>

---

## Why bareweb?

- **~2.96 MB binary.** A stripped release build is currently 2,961,224 bytes (2.96 MB; originally 2.48 MB before CSS Grid, tables, inline SVG, ES modules, and Web API expansions — still ~9× smaller than Blood Browser). It links only system libraries (OpenSSL, zlib, brotli).
- **Zero crates.io dependencies.** All six workspace crates are pure Rust `std`, plus a vendored core build of MIT-licensed QuickJS-ng `v0.18.0` for JavaScript.
- **Privacy-first terminal browser and AI-agent engine.** An interactive TUI, headless dump/screenshot modes, a JSON-RPC agent loop, a loopback-only HTTP control API, and a built-in 18-tool MCP server (`bareweb mcp`).
- **Real layout and rendering.** CSS Flexbox, CSS Grid, tables, positioning, and inline SVG are always on. `--features visual` adds system FreeType/Fontconfig fonts, PNG/JPEG decoding, and optional WebP when `libwebp` is present at build time.

## Benchmarks vs Blood Browser v0.1.7

<p align="center">
  <img src="docs/assets/benchmarks.png" alt="bareweb vs Blood Browser v0.1.7 benchmarks" width="100%" />
</p>

| Benchmark | Blood Browser v0.1.7 | bareweb default | bareweb visual | bareweb advantage |
|---|---:|---:|---:|---:|
| Binary size | 27.46 MB | **2.48 MB** | 2.51 MB | **11× smaller** |
| 20 KB article → markdown | 5.18 ms | **2.92 ms** | 3.20 ms | **1.77× faster** |
| JS DOM page | 5.90 ms | **4.19 ms** | 4.37 ms | **1.41× faster** |
| 1280×720 screenshot | 18.98 ms | **13.59 ms** | 15.14 ms | **1.40× faster** |
| 100-page crawl, `-j 1` | 0.080 s | **0.051 s** | 0.063 s | **1.57× faster** |
| 100-page crawl, `-j 4` | 0.076 s | **0.044 s** | 0.046 s | **1.73× faster** |

bareweb is faster in **6/6** benchmarks. Measured on Ubuntu 24.04 x86_64 (4× Intel Xeon) against a local HTTP/1.1 server, 1 warmup + 5-run median; timings include process startup. Full methodology, fixtures, and commands: [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md).

## Quick Start

Requires Rust stable (edition 2021) and system OpenSSL, zlib, and brotli development packages (`libssl-dev`, `zlib1g-dev`, `libbrotli-dev` on Debian/Ubuntu).

```bash
git clone https://github.com/chetanchet/bareweb.git
cd bareweb

# Default build (2.48 MB, bitmap font, image placeholders)
cargo build --release
cargo test --workspace

# Opt-in visual build (2.51 MB): needs libfreetype-dev libfontconfig1-dev libpng-dev libjpeg-dev
cargo build --release --features visual
```

The binary is `target/release/bareweb`.

### Interactive terminal browser

```bash
bareweb https://example.org
bareweb file:///path/to/page.html
```

In a TTY, single-key navigation is active (`b` back, `r` reload, `l` list links, `t` toggle text/markdown/agent view, `i` info/stats, `j`/`k`/arrows/space/`u` scroll, `q` quit). Type `g`, `c`, `f`, `s`, `p`, or a digit to enter a command line (`g <url>`, `c <ref>` click, `f <ref> <value>` fill, `s <ref>` submit, `p <file.png>` screenshot).

### AI Scraping Quick Start (`--profile ai`)

Ultra-fast, low-RAM mode designed for AI pipelines and RAG ingestion (skips external CSS and full CSS cascade, strips boilerplate `<nav>`/`<footer>`/`<aside>`, blocks trackers, extracts zero-JS metadata/JSON-LD/`__NEXT_DATA__`):

```bash
# Clean main-content Markdown (optional CSS selector, token budget, RAG chunks)
bareweb get https://example.org
bareweb get https://example.org --selector "main article" --max-tokens 1500
bareweb data https://en.wikipedia.org/wiki/Rust_(programming_language) --chunk 1200

# Adaptive JS: zero-JS first, boots QuickJS-ng only on detected SPA shells
bareweb data https://example.org --js-auto

# Parallel same-domain BFS crawl streaming JSONL (+ filters & live stderr progress)
bareweb crawl https://docs.example.org --depth 2 --max-pages 100 -j 4 --include /docs/ --exclude /login --progress

# XML sitemap / sitemap index crawler streaming JSONL
bareweb sitemap https://example.org/sitemap.xml -j 4 --max-pages 200 --progress

# Streaming JSONL batch crawl from stdin (dedup + per-URL error isolation, flat RAM)
cat urls.txt | bareweb --profile ai --dump jsonl --stdin --dedup -j 8 --progress

# Clean viewport screenshot shorthand
bareweb shot https://example.org out.png --viewport 1280x720
```

### Profiles

```bash
# compat (default): sandboxed QuickJS-ng on, compatible User-Agent, relaxed privacy blocks
bareweb https://example.org
bareweb --profile compat https://example.org

# privacy: HTTPS-only, tracker blocking, DNT/GPC, JavaScript off
bareweb --profile privacy https://example.org

# ai (scrape): zero-CSS fast mode, JS off, tracker blocking, main-content only
bareweb --profile ai https://example.org
```

Explicit flags (`--js`, `--no-js`, `--allow-http`, `--https-only`, `--block`, `--no-block`) override the selected profile.

### Headless dump, crawl, and screenshots

```bash
bareweb --headless --dump markdown https://example.org
bareweb --headless --dump text https://example.org
bareweb --headless --dump json https://example.org
bareweb --headless --dump agent https://example.org --stats
bareweb --headless --dump links https://example.org

# Multi-URL crawl with parallel workers (-j / --jobs, 1..=64)
bareweb --headless --dump markdown -j 4 https://example.org/a https://example.org/b

# Clean viewport screenshot (no URL/status chrome bar)
bareweb --headless --screenshot out.png --viewport 1280x720 https://example.org

# Include the top URL/TLS/blk chrome bar
bareweb --headless --chrome --screenshot out.png --viewport 1280x720 https://example.org
```

### MCP server for Claude Code and Cursor

```bash
bareweb mcp
bareweb mcp --profile privacy
```

Claude Code:

```bash
claude mcp add bareweb -- /absolute/path/to/bareweb mcp
```

Cursor (`.cursor/mcp.json`) or a project `.mcp.json`:

```json
{
  "mcpServers": {
    "bareweb": {
      "command": "/absolute/path/to/bareweb",
      "args": ["mcp"]
    }
  }
}
```

The default `compat` profile enables sandboxed JavaScript. Pass `--profile privacy` for JS off, HTTPS-only, and tracker blocking. MCP `screenshot` returns a clean viewport image; pass `"chrome": true` to include the URL/status bar. stdout is reserved for MCP JSON-RPC; diagnostics go to stderr.

### Agent interfaces

```bash
bareweb --headless --agent                                   # JSON-RPC over stdio
bareweb --headless --serve 127.0.0.1:8765 --token secret123    # loopback-only HTTP control API
```

## MCP Server (18 Tools)

`bareweb mcp` speaks newline-delimited JSON-RPC 2.0 (protocol version `2025-11-25`, also negotiating `2025-06-18`, `2025-03-26`, and `2024-11-05`).

| Category | Tools |
|---|---|
| Navigation | `navigate`, `back`, `forward`, `reload` |
| Page content | `snapshot` (`json`, `agent`, `text`, `markdown`), `extract_links`, `extract_text` |
| Interaction | `click`, `fill`, `submit` |
| Rendering | `set_viewport`, `screenshot` (clean viewport MCP image by default, or a `.png`/`.ppm` file when `path` is set; `chrome: true` draws the URL/status bar) |
| JavaScript | `eval`, `console`, `wait_timers` (on by default in `compat`; require `--js` when using `--profile privacy`) |
| Session & privacy | `stats`, `cookies_clear`, `block_domain` |

## Privacy & Security

- **JavaScript on by default** in the `compat` profile. Pass `--profile privacy` or `--no-js` to turn it off. When enabled, QuickJS-ng runs sandboxed: vendored core only (no `quickjs-libc`, filesystem, or process access), a fresh realm per navigation, a 16 MiB heap limit (`--js-mem`), and a 2000 ms per-turn timeout (`--js-timeout`).
- **HTTPS-only in `privacy`.** The default `compat` profile allows plain HTTP; pass `--https-only` or `--profile privacy` to refuse non-localhost HTTP. TLS verifies certificates, hostname, and SNI.
- **Tracker/ad blocking and tracking-parameter stripping** on in `privacy`; extend with `--blocklist <file>`. Re-enable blocking in `compat` with `--block`.
- **In-memory only.** Cookies, storage, and history are never written to disk. Third-party cookies are blocked and cross-origin `Referer` is suppressed.
- **Hard limits.** Response cap `--max-bytes` (default 8 MiB, applied after decompression), network timeout `--timeout` (default 15 s), and a 10-hop redirect cap.

| Flag | Default | Description |
|---|---|---|
| `--profile privacy\|compat` | `compat` | Select compatibility/automation or privacy-first defaults |
| `--allow-http` | on in `compat` | Allow plain HTTP for non-localhost hosts |
| `--https-only` | on in `privacy` | Force HTTPS-only even in `--profile compat` |
| `--no-block` / `--block` | blocking on in `privacy` | Disable / re-enable tracker blocking |
| `--blocklist <file>` | none | Load additional hosts/domains to block |
| `--no-css` | off | Skip fetching external stylesheets |
| `--js` / `--no-js` | JS on in `compat` | Enable / disable sandboxed QuickJS-ng |
| `--chrome` | off | Include the URL/TLS/blk chrome bar in `--screenshot` output |
| `--js-mem <mb>` | `16` | QuickJS-ng heap limit in MB |
| `--js-timeout <ms>` | `2000` | QuickJS-ng per-turn timeout in ms |
| `--viewport <WxH>` | `1024x768` | Layout viewport dimensions |
| `-j, --jobs <N>` | `1` | Parallel workers for multi-URL `--dump` (1..=64) |
| `--timeout <secs>` | `15` | Network timeout in seconds |
| `--max-bytes <n>` | `8388608` | Maximum response body size in bytes |
| `--stats` | off | Print security/privacy and RSS memory stats to stderr |
| `-h, --help` / `-V, --version` | — | Show help or version |

## Architecture

<p align="center">
  <img src="docs/assets/architecture.png" alt="bareweb six-crate architecture" width="100%" />
</p>

| Crate | Purpose | External deps |
|---|---|---|
| `bareweb-cli` | `bareweb` binary: arg parser, interactive TUI, headless dump/screenshot/agent/serve modes, `bareweb mcp` | None (`std` only) |
| `bareweb-agent` | JSON parser/serializer, stateful `BrowserSession`, JSON-RPC stdio loop, loopback HTTP control API, 18-tool MCP server | None (`std` only) |
| `bareweb-net` | HTTP/1.1 keep-alive + HTTPS client with strict TLS verification, gzip/deflate/brotli decoding, charset detection, tracker blocklist, tracking-parameter stripping, in-memory cookies, `file://` and `data:` | None (`std` + system `libssl`/`libcrypto`/`libz`/`libbrotlidec`) |
| `bareweb-dom` | Arena DOM, HTML parser, CSS parser/cascade, selector engine, snapshot/Markdown/agent extraction, form submission | None (`std` only) |
| `bareweb-layout` | Block/inline/flex/grid/table layout, positioning, bitmap font, software framebuffer, PNG encoder, inline SVG; optional `--features visual` FreeType/Fontconfig fonts and PNG/JPEG/WebP decoding | None (`std` only; visual links system libs) |
| `bareweb-js` | Sandboxed QuickJS-ng `v0.18.0` with DOM/Web API bridge, timers, in-memory storage, and `bareweb-net`-routed `fetch()` | None (`std` + vendored MIT C core) |

## Rendering Limitations

bareweb uses a small software renderer. Screenshots are useful for layout debugging and agent inspection; they are not a Chrome/WPT-complete paint.

**Supported today**
- Block, inline, list-item, CSS Flexbox, CSS Grid (`fr`, `repeat`, `minmax`, `gap`, `grid-column`), and CSS table layout (`table`, `inline-table`, row groups, rows, cells, captions), including nested tables, `colspan`/`rowspan`, and common HTML table attributes (`width`, `cellpadding`, `cellspacing`, `border`, `bgcolor`, `align`, `valign`).
- `position: relative/absolute/fixed/sticky`, `z-index` paint order, and `box-sizing: content-box | border-box`.
- `border-radius`, `opacity`, and basic inline `<svg>` rasterization (`viewBox`, `rect`, `circle`, `ellipse`, `line`, `polygon`, `polyline`, and `M/L/H/V/Z` paths).
- Basic `float: left/right` so a sidebar can sit beside in-flow content.
- `display: none`, the HTML `hidden` attribute, `visibility: hidden`, and collapsed `width:0; height:0; overflow:hidden` boxes are omitted from layout and paint.
- Default build: 8×16 bitmap font and compact image placeholders. Tiny UI images and SVGs use a small box instead of a large `[img: …]` label.
- `--screenshot` writes a clean page viewport by default; `--chrome` adds the top URL/TLS/blk bar.
- `--gui`: X11 window (loaded at runtime) with Back/Forward, URL bar, loading indicator, wheel scrolling, and text-input editing.
- `--features visual`: system FreeType/Fontconfig fonts and PNG/JPEG decoding. WebP decoding is enabled only when system `libwebp` is available at build time.

**Not implemented yet**
- Complete float/clear wrapping and scrolling containers.
- `<canvas>`, WebGL, and WebGPU.
- Full Web Platform Tests / Chrome parity (advanced selectors, stacking, web fonts as a separate download, and many CSS properties).

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).
