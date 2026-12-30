# Contributing to ORVIX

Thank you for your interest in contributing to ORVIX! Please follow the guidelines below so changes stay small, fast, dependency-free, and easy to review.

## Code of Conduct

All participants are expected to follow our [Code of Conduct](CODE_OF_CONDUCT.md).

## Core Principles

- **Zero crates.io dependencies:** ORVIX intentionally uses Rust `std` plus standard system libraries (`OpenSSL`, `zlib`, `brotli`, optional `visual` rendering libs) and vendored `vendor/quickjs-ng`.
- **Privacy by design:** No telemetry, no disk cookies/history, strict TLS verification, and sandboxed JS with no filesystem or process access.
- **Minimal RAM & fast startup:** Avoid unnecessary allocations or upfront DOM clones on large pages.

## Development Setup

Install Rust stable (edition 2021) and system development headers:

- Debian / Ubuntu (default):
  ```bash
  sudo apt-get install -y libssl-dev zlib1g-dev libbrotli-dev
  ```
- Debian / Ubuntu (with `visual` feature):
  ```bash
  sudo apt-get install -y libssl-dev zlib1g-dev libbrotli-dev \
    libfreetype-dev libfontconfig1-dev libpng-dev libjpeg-dev fonts-dejavu-core
  ```

## Build & Run Tests

Run the workspace build and full test suite (444 tests in CI):

```bash
cargo build --workspace
cargo test --workspace

# Optional visual rendering feature
cargo build --workspace --features visual
cargo test --workspace --features visual

# Release binary
cargo build --release
```

## Code Style & Quality Checks

Before opening a pull request, make sure your code is formatted and compiles cleanly with zero warnings:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

Keep diffs focused and match existing module conventions across `crates/orvix-*`.

## Commit & Pull Request Process

1. Fork the repository and create a branch from `main`.
2. Write clear, scoped commit messages (for example: `fix(dom): handle malformed entity escapes`, `docs: clarify --js-auto flag`, `site: update install command`).
3. Add or update unit/integration tests for behavior changes.
4. Confirm `cargo fmt --check`, `cargo clippy`, and `cargo test --workspace` pass.
5. Open a pull request using the PR template describing what changed, why, and how you tested it.

## Security Issues

Do **not** open a public GitHub issue for security vulnerabilities. Please follow [SECURITY.md](SECURITY.md) to report vulnerabilities privately.

## License

By contributing to ORVIX, you agree that your contributions will be licensed under the same dual license (`MIT OR Apache-2.0`) as described in [LICENSE](LICENSE).
