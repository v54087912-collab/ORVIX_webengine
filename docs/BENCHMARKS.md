# Head-to-head benchmarks: bareweb vs Blood Browser v0.1.7

This document records a reproducible local comparison between `bareweb` and
Blood Browser 0.1.7. Numbers below were measured on the same VM after the
optimizations in this change. Every timed case uses 1 warmup run plus 5 timed
runs; the reported value is the median.

## Hardware and software

| Item | Value |
|---|---|
| OS | Ubuntu 24.04, Linux 6.12.120+, glibc 2.39 |
| CPU | 4× Intel Xeon (KVM), x86_64, AVX2 |
| Rust | `rustc 1.83.0`, `cargo 1.83.0` |
| `bareweb` default | `cargo build --release` → `target/release/bareweb` |
| `bareweb` visual | `cargo build --release --features visual` |
| Blood Browser | v0.1.7 `blood-browser-linux-x64` from the GitHub release |
| HTTP server | Python `ThreadingHTTPServer` + `SimpleHTTPRequestHandler` with `protocol_version = "HTTP/1.1"` on `127.0.0.1:8767` |

Release profile: `opt-level = 3`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`. Both `bareweb` builds keep **zero crates.io dependencies**.

## Fixtures

Served from a local document root:

| Fixture | Description |
|---|---|
| `/article.html` | Static article, 20,690 bytes |
| `/jsdom.html` | Inline script that creates 40 `<li>` items and writes `sum=820` |
| `/screenshot.html` | Flexbox + text page intended for a 1280×720 PNG |
| `/crawl/{0..99}.html` + `/site.css` | 100 pages, ~13.0 KB HTML + 1.2 KB CSS each |

## Commands

```bash
# Blood Browser v0.1.7
blood-browser markdown --no-js http://127.0.0.1:8767/article.html
blood-browser html http://127.0.0.1:8767/jsdom.html
blood-browser screenshot --viewport 1280x720 http://127.0.0.1:8767/screenshot.html -o blood.png
blood-browser html --no-js -j 1 http://127.0.0.1:8767/crawl/0.html ... http://127.0.0.1:8767/crawl/99.html
blood-browser html --no-js -j 4 http://127.0.0.1:8767/crawl/0.html ... http://127.0.0.1:8767/crawl/99.html

# bareweb default (privacy unless noted)
bareweb --headless --dump markdown --allow-http http://127.0.0.1:8767/article.html
bareweb --profile compat --headless --dump text --allow-http http://127.0.0.1:8767/jsdom.html
bareweb --headless --screenshot bw.png --viewport 1280x720 --allow-http http://127.0.0.1:8767/screenshot.html
bareweb --headless --dump markdown --allow-http -j 1 http://127.0.0.1:8767/crawl/0.html ... 
bareweb --headless --dump markdown --allow-http -j 4 http://127.0.0.1:8767/crawl/0.html ...

# bareweb --features visual uses the same commands with the visual binary
```

`bareweb` privacy mode already allows loopback HTTP (`allow_local_http: true`); `--allow-http` is kept above only for explicit clarity and isn't required for `127.0.0.1`.
Compat mode enables sandboxed QuickJS, matching the JS DOM page.

## Results

### Binary size

| Binary | Size |
|---|---:|
| `bareweb` default | 2,480,680 bytes (2.48 MB) |
| `bareweb` visual | 2,505,256 bytes (2.51 MB) |
| Blood Browser 0.1.7 | 27,459,184 bytes (27.46 MB) |

### Static 20 KB article → markdown

| Engine | Median time |
|---|---:|
| Blood Browser `--no-js` | 5.18 ms |
| `bareweb` privacy | 2.92 ms |
| `bareweb` visual privacy | 3.20 ms |

### JS DOM page (40 items + sum)

| Engine | Median time |
|---|---:|
| Blood Browser `html` | 5.90 ms |
| `bareweb` compat `--dump text` | 4.19 ms |
| `bareweb` visual compat `--dump text` | 4.37 ms |

`bareweb` output ends with `sum=820`. Blood Browser `html` includes the same generated list after scripts run.

### 1280×720 screenshot (flexbox + text + PNG)

| Engine | Median time | PNG size |
|---|---:|---:|
| Blood Browser | 18.98 ms | 40,833 bytes |
| `bareweb` default | 13.59 ms | 32,969 bytes |
| `bareweb` visual | 15.14 ms | 52,917 bytes |

All three PNGs decode as 1280×720. `bareweb` now writes zlib-compressed PNGs instead of stored/uncompressed IDAT streams.

### 100-page local crawl

| Engine | `-j 1` | `-j 4` |
|---|---:|---:|
| Blood Browser `html --no-js` | 0.080 s (1,250 pages/s) | 0.076 s (1,316 pages/s) |
| `bareweb` privacy `--dump markdown` | 0.051 s (1,961 pages/s) | 0.044 s (2,273 pages/s) |
| `bareweb` visual privacy `--dump markdown` | 0.063 s (1,587 pages/s) | 0.046 s (2,174 pages/s) |

Sequential `--agent` crawl of the same 100 URLs (privacy): **0.056 s**.
Compat `--agent` (JS runtime on): **0.127 s**.

## What changed

These are general engine improvements, not fixture-specific shortcuts:

1. **PNG output** uses system `libz` (`compress2`, fast level) with Sub scanline filtering and zlib CRC-32. Screenshots stay standards-compliant and shrink from multi-megabyte stored streams to tens of kilobytes.
2. **Rasterizer**: opaque rectangle fills copy packed pixels; glyph coverage blits clip once per mask. Visual builds cache FreeType faces/glyphs, prefer well-known DejaVu font files before Fontconfig, and reuse text-width measurements.
3. **JavaScript startup**: `bootstrap.js` is compiled to QuickJS bytecode at build time and loaded with `JS_ReadObject` / `JS_EvalFunction` on each realm reset.
4. **Networking**: HTTP/1.1 keep-alive pooling, DNS cache, and Linux `TCP_QUICKACK` so sequential requests to one host do not pay a handshake or delayed-ACK stall on every page.
5. **Session work avoidance**: HTML is parsed once per navigation; layout is deferred until a screenshot or paint needs it; shared stylesheets are cached in memory for the session.
6. **CLI batch crawl**: `--dump` accepts multiple URLs and `-j` / `--jobs` worker concurrency.

## Notes

- Timings include process startup, matching a cold CLI invocation.
- The local server speaks HTTP/1.1 and honors keep-alive, which is the normal mode for both engines.
- Blood Browser crawl numbers above use `html --no-js` so the comparison is extraction throughput on static pages. `markdown` on this Blood Browser build was much slower on the same fixture set and is not the crawl baseline used here.
- Re-run on quieter hardware if you need publication-grade variance; medians on this 4-vCPU VM were stable across the 5 timed runs.

## Latest Optimization Pass (PRs #15–#18)

After adding CSS Grid, tables, positioning, inline SVG, ES modules, Shadow DOM, and modern Web APIs, the following optimizations were applied (all keeping zero crates.io dependencies):

- **Networking & TLS**: shared OpenSSL `SSL_CTX` + client TLS session resumption (`SSL_SESSION` cache, 32 hosts), bounded multi-host HTTP/1.1 keep-alive pool (`MAX_POOLED_CONNS = 16`), shared DNS cache, reusable `req_buf` with `std::fmt::Write`, stack-buffered gzip/deflate/brotli decompression, parallel external stylesheet fetching (up to 4 workers), and `OnceLock<HashSet>` suffix-walking tracker blocking.
- **DOM & CSS**: boxed `ComputedStyle` inside `NodeKind::Element`, `Document::with_capacity` pre-allocation, tag-presence `u64` bitmask, O(1) `id_index` fast path, `CompiledStylesheet` indexed by rightmost selector with `u32` buckets, reusable traversal buffers, `Cow<str>` comment stripping, zero-alloc `eq_ignore_ascii_case` matching, incremental dirty-subtree restyle (`apply_styles_subtree`), and zero-clone `build_snapshot`.
- **JS & Session**: lazy `JsRuntime::new()` and lazy realm reset on script-free pages, lazy on-demand CSS cascade on `getComputedStyle()`, `navigate_no_snapshot()` for `--screenshot`, zero-clone `history`, bounded `SharedStylesheetCache` storing `Arc<CompiledStylesheet>`, and `AtomicUsize` work-stealing in `dump_batch`.
- **Rendering & JSON**: `Arc<[u8]>` image bitmaps (copy-on-write only for non-1.0 opacity), aligned `u32` slice fills in `fill_rect`, branchless PNG Sub filter peel, zero-fill-free reusable PNG/zlib scratch buffers, and `std::fmt::Write` in `json.rs`.

### Measured on local HTTP/1.1 (1 warmup + 5-run median, stripped release build)

| Workload | Baseline (`bbc7a44`) | After PRs #16–#18 | Speedup |
|---|---:|---:|---:|
| `heavy css+dom (compat)` (200 rules, 400+ nodes) | 9.71 ms | **5.00 ms** (min 4.75 ms) | **1.94×** |
| `heavy css+dom (privacy)` | 6.03 ms | **5.36 ms** (min 4.96 ms) | **1.13×** |
| `screenshot 1280x720` | 16.88 ms | **14.50 ms** (min 13.82 ms) | **1.16×** |
| `jsdom 40 li (compat)` | 7.07 ms | **6.92 ms** (min 6.36 ms) | **1.02×** |
| `article 20KB md (compat)` | — | **4.20 ms** (min 4.04 ms) | lazy JS |
| `crawl 100p -j 1 (compat)` | — | **23.61 ms** (4,235 p/s) | matches privacy |
| `crawl 100p -j 4 (compat)` | 98.73 ms | **51.15 ms** | **1.93×** |
| `warm 100p md (compat)` (`--agent`) | — | **23.60 ms** (**4,237 p/s**) | — |
| `warm 100p md (privacy)` (`--agent`) | — | **25.28 ms** (**3,955 p/s**) | — |

### Binary size audit (`target/release/bareweb`)

- Total stripped size: **2,961,224 bytes (2.96 MB)** (`text`: 2,900,015 B, `data`: 57,800 B, `bss`: 1,968 B).
  - `.rodata`: ~757 KB (QuickJS Unicode tables, `bootstrap.bc`, tracker list, bitmap font)
  - `.text`: ~2.06 MB (QuickJS VM + Rust crates compiled at `opt-level = 3`, LTO)

