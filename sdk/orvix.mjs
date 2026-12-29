/**
 * Zero-dependency Node / Bun / Deno SDK wrapper for the ORVIX web engine.
 *
 * Example:
 *   import { Orvix } from "./sdk/orvix.mjs";
 *   const ovx = new Orvix();
 *   const md = ovx.get("https://example.org", { maxTokens: 1000 });
 *   const page = ovx.data("https://example.org", { jsAuto: true, chunk: 1200 });
 *   const pages = ovx.crawl("https://docs.example.org", { depth: 2, maxPages: 50, jobs: 4 });
 */

import { spawnSync } from "node:child_process";

export class OrvixError extends Error {
  constructor(message) {
    super(message);
    this.name = "OrvixError";
  }
}

export class Orvix {
  constructor({ binary = "orvix", timeoutMs = 120_000 } = {}) {
    this.binary = binary;
    this.timeoutMs = timeoutMs;
  }

  _run(args, input = undefined) {
    const res = spawnSync(this.binary, args, {
      input,
      encoding: "utf8",
      timeout: this.timeoutMs,
      maxBuffer: 64 * 1024 * 1024,
    });
    if (res.error) throw new OrvixError(res.error.message);
    if (res.status !== 0) {
      throw new OrvixError((res.stderr || "").trim() || `orvix exited with code ${res.status}`);
    }
    return res.stdout;
  }

  _commonFlags(opts = {}) {
    const f = [];
    if (opts.selector) f.push("--selector", opts.selector);
    if (opts.maxTokens) f.push("--max-tokens", String(opts.maxTokens));
    if (opts.maxChars) f.push("--max-chars", String(opts.maxChars));
    if (opts.chunk) f.push("--chunk", String(opts.chunk));
    if (opts.js) f.push("--js");
    else if (opts.jsAuto) f.push("--js-auto");
    if (opts.cacheDir) f.push("--cache-dir", opts.cacheDir);
    if (opts.cacheTtl !== undefined) f.push("--cache-ttl", String(opts.cacheTtl));
    if (opts.retries) f.push("--retries", String(opts.retries));
    if (opts.delayMs) f.push("--delay-ms", String(opts.delayMs));
    if (opts.minWords) f.push("--min-words", String(opts.minWords));
    if (opts.dedupBlocks) f.push("--dedup-blocks");
    if (opts.full) f.push("--full");
    return f;
  }

  get(url, opts = {}) {
    return this._run(["get", url, ...this._commonFlags(opts)]);
  }

  data(url, opts = {}) {
    return JSON.parse(this._run(["data", url, ...this._commonFlags(opts)]));
  }

  batch(urls, { jobs = 4, dedup = true, ...opts } = {}) {
    const args = ["--profile", "ai", "--dump", "jsonl", "--stdin", "-j", String(jobs)];
    if (dedup) args.push("--dedup");
    args.push(...this._commonFlags(opts));
    const out = this._run(args, `${urls.join("\n")}\n`);
    return out.split(/\r?\n/).filter((l) => l.trim()).map((l) => JSON.parse(l));
  }

  crawl(seedUrl, { depth = 1, maxPages = 50, jobs = 4, include = [], exclude = [], allowSubdomains = false, outDir, ...opts } = {}) {
    const args = ["crawl", seedUrl, "--depth", String(depth), "--max-pages", String(maxPages), "-j", String(jobs)];
    if (allowSubdomains) args.push("--allow-subdomains");
    for (const pat of include) args.push("--include", pat);
    for (const pat of exclude) args.push("--exclude", pat);
    if (outDir) args.push("--out-dir", outDir);
    args.push(...this._commonFlags(opts));
    const out = this._run(args);
    return out.split(/\r?\n/).filter((l) => l.trim()).map((l) => JSON.parse(l));
  }

  sitemap(sitemapUrl, { maxPages = 100, jobs = 4, ...opts } = {}) {
    const args = ["sitemap", sitemapUrl, "--max-pages", String(maxPages), "-j", String(jobs), ...this._commonFlags(opts)];
    const out = this._run(args);
    return out.split(/\r?\n/).filter((l) => l.trim()).map((l) => JSON.parse(l));
  }

  shot(url, outPath, { viewport = "1280x720", chrome = false } = {}) {
    const args = ["shot", url, outPath, "--viewport", viewport];
    if (chrome) args.push("--chrome");
    this._run(args);
  }

  doctor() {
    return this._run(["doctor"]);
  }
}

/**
 * Warm HTTP client for `orvix --serve 127.0.0.1:PORT` (reuses DNS/TLS/keep-alive pool).
 */
export class OrvixHttp {
  constructor({ baseUrl = "http://127.0.0.1:8765", token = null } = {}) {
    this.baseUrl = baseUrl.replace(/\/+$/, "");
    this.token = token;
  }

  async _post(path, payload) {
    const headers = { "Content-Type": "application/json" };
    if (this.token) headers.Authorization = `Bearer ${this.token}`;
    const res = await fetch(`${this.baseUrl}${path}`, {
      method: "POST",
      headers,
      body: JSON.stringify(payload),
    });
    return await res.json();
  }

  scrape(url, opts = {}) {
    return this._post("/scrape", { url, ...opts });
  }

  batch(urls, { jobs = 4, ...opts } = {}) {
    return this._post("/batch", { urls: Array.from(urls), jobs, ...opts });
  }
}
