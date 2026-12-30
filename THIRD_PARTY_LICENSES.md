# Third-Party Licenses

ORVIX has **zero crates.io dependencies**. Below is the complete inventory of vendored third-party source code and linked system libraries, all compatible with ORVIX's dual license (`MIT OR Apache-2.0`).

## Vendored Source Code

| Component | Version | License | Source / Path | Notes |
|---|---|---|---|---|
| QuickJS-ng | `v0.18.0` | MIT License | `vendor/quickjs-ng/` (upstream: https://github.com/quickjs-ng/quickjs) | Embedded C JavaScript core only (no `quickjs-libc`, no filesystem/process access). Original copyright notices and license preserved in [`vendor/quickjs-ng/LICENSE`](vendor/quickjs-ng/LICENSE). |

## Linked System Libraries (Not Vendored)

| Library | Link Name | License | Usage |
|---|---|---|---|
| OpenSSL | `ssl`, `crypto` | Apache-2.0 | Strict TLS verification, HTTPS transport, SNI/hostname checks |
| zlib | `z` | zlib License | `gzip` / `deflate` HTTP decompression and PNG CRC32 |
| Brotli | `brotlidec`, `brotlienc` | MIT License | `br` HTTP decompression (and encoding in tests) |
| FreeType *(optional `visual` feature)* | `freetype` | FTL (FreeType License) / GPL-2.0-or-later (used under FTL) | Font rasterization for screenshot rendering |
| Fontconfig *(optional `visual` feature)* | `fontconfig` | MIT-like (Fontconfig License) | System font discovery |
| libpng *(optional `visual` feature)* | `png` | libpng License | PNG image decoding |
| libjpeg / libjpeg-turbo *(optional `visual` feature)* | `jpeg` | IJG / BSD-3-Clause / zlib | JPEG image decoding |
| libwebp *(optional `visual` feature)* | `webp` | BSD-3-Clause | Optional WebP image decoding |
| Platform OS libraries | `pthread`, `m`, `dl` (Linux/Android); `kernel32`, `crypt32` (Windows) | OS system libraries | Threading, math, dynamic loading, Windows memory telemetry & ROOT CA store |

All licenses listed above are permissive and compatible with distributing ORVIX under `MIT OR Apache-2.0`. Note that `cargo-license` and `cargo-deny` were not installed in the release-prep environment; since `Cargo.toml` defines zero crates.io dependencies across all 6 workspace crates, this inventory covers the complete dependency surface.
