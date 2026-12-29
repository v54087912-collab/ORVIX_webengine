"""Zero-dependency Python SDK wrapper for the ORVIX web engine.

Example:
    from sdk.orvix import Orvix

    ovx = Orvix()
    md = ovx.get("https://example.org", max_tokens=1000)
    page = ovx.data("https://example.org", js_auto=True, chunk=1200)
    pages = ovx.crawl("https://docs.example.org", depth=2, max_pages=50, jobs=4)
"""

from __future__ import annotations

import json
import subprocess
from typing import Iterable


class OrvixError(RuntimeError):
    """Raised when an ORVIX CLI invocation fails."""


class Orvix:
    def __init__(self, binary: str = "orvix", timeout: int = 120) -> None:
        self.binary = binary
        self.timeout = timeout

    def _run(self, args: list[str], stdin_text: str | None = None) -> str:
        proc = subprocess.run(
            [self.binary, *args],
            input=stdin_text,
            capture_output=True,
            text=True,
            timeout=self.timeout,
        )
        if proc.returncode != 0:
            raise OrvixError(proc.stderr.strip() or f"orvix exited with code {proc.returncode}")
        return proc.stdout

    def _common_flags(
        self,
        *,
        selector: str | None = None,
        max_tokens: int | None = None,
        max_chars: int | None = None,
        chunk: int | None = None,
        js: bool = False,
        js_auto: bool = False,
        cache_dir: str | None = None,
        cache_ttl: int | None = None,
        retries: int = 0,
        delay_ms: int = 0,
        min_words: int = 0,
        dedup_blocks: bool = False,
        full: bool = False,
    ) -> list[str]:
        flags: list[str] = []
        if selector:
            flags.extend(["--selector", selector])
        if max_tokens is not None:
            flags.extend(["--max-tokens", str(max_tokens)])
        if max_chars is not None:
            flags.extend(["--max-chars", str(max_chars)])
        if chunk is not None:
            flags.extend(["--chunk", str(chunk)])
        if js:
            flags.append("--js")
        elif js_auto:
            flags.append("--js-auto")
        if cache_dir:
            flags.extend(["--cache-dir", cache_dir])
        if cache_ttl is not None:
            flags.extend(["--cache-ttl", str(cache_ttl)])
        if retries > 0:
            flags.extend(["--retries", str(retries)])
        if delay_ms > 0:
            flags.extend(["--delay-ms", str(delay_ms)])
        if min_words > 0:
            flags.extend(["--min-words", str(min_words)])
        if dedup_blocks:
            flags.append("--dedup-blocks")
        if full:
            flags.append("--full")
        return flags

    def get(self, url: str, **opts) -> str:
        """Fetch a URL and return clean main-content Markdown."""
        return self._run(["get", url, *self._common_flags(**opts)])

    def data(self, url: str, **opts) -> dict:
        """Fetch a URL and return structured JSON (meta, OG, JSON-LD, markdown, chunks)."""
        out = self._run(["data", url, *self._common_flags(**opts)])
        return json.loads(out)

    def batch(self, urls: Iterable[str], *, jobs: int = 4, dedup: bool = True, **opts) -> list[dict]:
        """Scrape multiple URLs in parallel via streaming JSONL."""
        args = ["--profile", "ai", "--dump", "jsonl", "--stdin", "-j", str(jobs)]
        if dedup:
            args.append("--dedup")
        args.extend(self._common_flags(**opts))
        payload = "\n".join(urls) + "\n"
        out = self._run(args, stdin_text=payload)
        return [json.loads(line) for line in out.splitlines() if line.strip()]

    def crawl(
        self,
        seed_url: str,
        *,
        depth: int = 1,
        max_pages: int = 50,
        jobs: int = 4,
        include: Iterable[str] = (),
        exclude: Iterable[str] = (),
        allow_subdomains: bool = False,
        out_dir: str | None = None,
        **opts,
    ) -> list[dict]:
        """Run a parallel same-domain BFS crawl and return parsed JSONL records."""
        args = ["crawl", seed_url, "--depth", str(depth), "--max-pages", str(max_pages), "-j", str(jobs)]
        if allow_subdomains:
            args.append("--allow-subdomains")
        for pat in include:
            args.extend(["--include", pat])
        for pat in exclude:
            args.extend(["--exclude", pat])
        if out_dir:
            args.extend(["--out-dir", out_dir])
        args.extend(self._common_flags(**opts))
        out = self._run(args)
        return [json.loads(line) for line in out.splitlines() if line.strip()]

    def sitemap(self, sitemap_url: str, *, max_pages: int = 100, jobs: int = 4, **opts) -> list[dict]:
        """Parse an XML sitemap (and sitemap index) and scrape all pages in parallel."""
        args = ["sitemap", sitemap_url, "--max-pages", str(max_pages), "-j", str(jobs), *self._common_flags(**opts)]
        out = self._run(args)
        return [json.loads(line) for line in out.splitlines() if line.strip()]

    def shot(self, url: str, out_path: str, *, viewport: str = "1280x720", chrome: bool = False) -> None:
        """Render a clean viewport PNG/PPM screenshot."""
        args = ["shot", url, out_path, "--viewport", viewport]
        if chrome:
            args.append("--chrome")
        self._run(args)

    def doctor(self) -> str:
        """Run ORVIX self-diagnostics."""
        return self._run(["doctor"])


class OrvixHttp:
    """Warm HTTP client for `orvix --serve 127.0.0.1:PORT` (reuses DNS/TLS/keep-alive pool)."""

    def __init__(self, base_url: str = "http://127.0.0.1:8765", token: str | None = None, timeout: int = 30) -> None:
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.timeout = timeout

    def _post(self, path: str, payload: dict) -> dict:
        import urllib.request

        headers = {"Content-Type": "application/json"}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        req = urllib.request.Request(
            f"{self.base_url}{path}",
            data=json.dumps(payload).encode("utf-8"),
            headers=headers,
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=self.timeout) as resp:
            return json.loads(resp.read().decode("utf-8"))

    def scrape(self, url: str, **opts) -> dict:
        """Warm single-URL scrape via POST /scrape."""
        return self._post("/scrape", {"url": url, **opts})

    def batch(self, urls: Iterable[str], *, jobs: int = 4, **opts) -> dict:
        """Warm parallel batch scrape via POST /batch."""
        return self._post("/batch", {"urls": list(urls), "jobs": jobs, **opts})
