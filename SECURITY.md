# Security Policy

## Supported Versions

Security fixes are provided for the latest released version on `main`:

| Version | Supported |
|---|---|
| `1.3.x` | Yes |
| `< 1.3.0` | No |

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues.**

Instead, report vulnerabilities privately using **GitHub Security Advisories**:

1. Open the repository on GitHub: `https://github.com/v54087912-collab/ORVIX_webengine`
2. Go to the **Security** tab -> **Advisories** -> **Report a vulnerability**.
3. Include:
   - A clear description of the issue and potential impact (e.g., TLS bypass, sandbox escape in QuickJS-ng, memory safety/panic, SSRF, HTTP parser flaw).
   - Steps or a minimal proof-of-concept to reproduce the issue.
   - Affected platform, version (`orvix --version`), and build variant (`default` or `visual`).

## What to Expect

- Maintainers will acknowledge your report as soon as possible and work with you to verify and reproduce the issue.
- Once a fix is prepared and tested, a patched release will be published with updated `SHA256SUMS.txt` checksums and coordinated disclosure notes.

## Security Design Notes

- Sandboxed QuickJS-ng core runs with no filesystem or process access, a fresh realm per navigation, memory cap (64 MiB soft, escalating up to 256 MiB / 128 MiB Android), and execution timeout (8 s default).
- Strict OpenSSL TLS certificate, hostname, and SNI verification is enforced.
- Cookies, storage, and browsing history remain strictly in memory.
- Response bodies are capped at 8 MiB post-decompression with a 10-hop redirect limit.
