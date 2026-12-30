# Changelog

All notable changes documented for ORVIX are listed here.

## v1.3.0

### Commit `8c8f844`
- Fixed Tailwind v4 unitless `calc()` `line-height` handling.
- Fixed `flex-col` button/input width layout.
- Cleaned icon/dot buttons so placeholder text is not emitted.
- Resolved compiler warnings across Linux, Windows, and Android builds (444/444 tests PASS).

### Commit `cb9ad9a`
- Added same-origin `<script type="importmap">` resolution.
- Added parent-relative `<img>` `%` sizing.
- Skipped upfront DOM cloning on large pages (`>2,000` nodes at `>=64 MiB` soft cap).
- Improved TLS handshake timeout error diagnostics (`SSL_ERROR_WANT_READ` / `WANT_WRITE`) (440/440 tests PASS).

### Commits `12cb6d7`–`9d3c7c4`
- Added Tailwind v4 `@layer` block unwrapping (preserving cascade order).
- Added bounded `calc()` and `vw` / `vh` / `dvh` / `svh` / `lvh` CSS unit support.
- Added `Node.isEqualNode` / `isSameNode` and improved `Error` formatting in `console.*`.
- Verified full Next.js hydration on `react.dev`.

### Commits `40a2432`–`cc5195c`
- Added native `import.meta.url` / `resolve`, `BroadcastChannel`, `MessageChannel`, `EventTarget` + UI events.
- Added strictly in-memory `indexedDB` / `IDBKeyRange` / `IDB*` APIs, `createElementNS` / `*AttributeNS`.
- Added `TextEncoder` / `TextDecoder`, `AbortController` / `AbortSignal`, `Audio` / `Image` / `document.fonts`.

### Commits `bcfa81d`–`84647ac`
- Added 64 MiB soft QuickJS-ng heap cap with auto-escalation up to 256 MiB (128 MiB Android) and 8 s default timeout.
- Added smart MCP `navigate` (`wait_for_selector`, `wait_for_text`, `wait_until`, diagnostics, and zero-JS `fallback_data`).
- Added MCP `extract_data` tool and blank-page `is_blank` detection on `screenshot`.
- Upgraded `orvix doctor` health diagnostics across Linux and Windows.

### Open-Source & Search Updates
- Added zero-key web search (`orvix search` and MCP `search` tool; DuckDuckGo HTML default, optional `--search-url` SearXNG JSON, default limit 15, max 50).
- Adopted dual open-source license: `MIT OR Apache-2.0` (`LICENSE`, `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD_PARTY_LICENSES.md`).
- Added `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `SECURITY.md`, `CHANGELOG.md`, and GitHub issue/PR templates.
