#!/usr/bin/env python3
"""Massive real-website stress tester for ORVIX using tests/55000websites.txt.

Pure Python stdlib. Streams results to JSONL, groups Rust panics and errors,
writes summary.md + stats.json, bundles a ZIP report, and optionally uploads
the ZIP to Telegram using the repo's TELEGRAM_BOT_TOKEN / TELEGRAM_CHANNEL_ID.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import re
import subprocess
import sys
import threading
import time
import zipfile
from collections import Counter, defaultdict
from pathlib import Path

URL_RE = re.compile(r'https?://[^\s<>"\')]+')
PANIC_LOC_RE = re.compile(r"panicked at ([^:\n]+:\d+:\d+):?\s*(.*)")

CHALLENGE_HINTS = (
    "just a moment...",
    "attention required",
    "verify you are human",
    "checking your browser",
    "cf-browser-verification",
    "enable javascript and cookies",
    "human verification",
)


def extract_urls(path: Path, https_only: bool = False) -> list[str]:
    text = path.read_text(encoding="utf-8", errors="ignore")
    urls: list[str] = []
    seen: set[str] = set()
    for line in text.splitlines():
        m = URL_RE.search(line)
        if not m:
            continue
        u = m.group(0).rstrip(".,;:)]}")
        if https_only and not u.startswith("https://"):
            continue
        if u not in seen:
            seen.add(u)
            urls.append(u)
    return urls


def select_urls(urls: list[str], limit: int, offset: int, sample: bool) -> list[str]:
    if offset > 0:
        urls = urls[offset:]
    if limit <= 0 or limit >= len(urls):
        return urls
    if not sample:
        return urls[:limit]
    # Even deterministic stride sampling across the full list
    n = len(urls)
    step = n / limit
    return [urls[int(i * step)] for i in range(limit)]


def percentile(sorted_vals: list[float], pct: float) -> float:
    if not sorted_vals:
        return 0.0
    idx = int(round((pct / 100.0) * (len(sorted_vals) - 1)))
    idx = max(0, min(idx, len(sorted_vals) - 1))
    return sorted_vals[idx]


def classify_error(err: str) -> tuple[str, str]:
    low = err.lower()
    if "panicked at" in low:
        m = PANIC_LOC_RE.search(err)
        if m:
            loc = m.group(1)
            msg = m.group(2).strip()[:140]
            return "PANIC", f"{loc}: {msg}" if msg else loc
        return "PANIC", err.strip()[:160]
    if "dns" in low or "failed to lookup" in low or "no address" in low or "resolve" in low:
        return "DNS_ERR", err.strip()[:120]
    if "tls" in low or "ssl" in low or "certificate" in low or "handshake" in low:
        return "TLS_ERR", err.strip()[:120]
    if "connection refused" in low:
        return "CONN_REFUSED", err.strip()[:120]
    if "timed out" in low or "timeout" in low:
        return "TIMEOUT", err.strip()[:120]
    if "reset" in low or "eof" in low or "broken pipe" in low:
        return "CONN_RESET", err.strip()[:120]
    if "redirect" in low:
        return "REDIRECT_ERR", err.strip()[:120]
    return "NET_ERR", err.strip()[:120]


def test_one(binary: str, url: str, timeout: int, mode: str) -> dict:
    t0 = time.perf_counter()
    try:
        cmd = [binary, mode, url]
        if mode == "get":
            cmd.extend(["--max-tokens", "500"])
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout,
        )
        ms = round((time.perf_counter() - t0) * 1000, 1)
        if proc.returncode != 0:
            raw_err = (proc.stderr or proc.stdout or f"exit {proc.returncode}").strip()
            raw_err_one = " ".join(raw_err.splitlines())
            cat, sig = classify_error(raw_err)
            return {
                "url": url,
                "cat": cat,
                "status": None,
                "ms": ms,
                "words": 0,
                "title": "",
                "sig": sig,
                "err": raw_err_one[:220],
            }

        if mode == "data":
            try:
                obj = json.loads(proc.stdout)
            except Exception as exc:
                return {
                    "url": url,
                    "cat": "PARSE_ERR",
                    "status": None,
                    "ms": ms,
                    "words": 0,
                    "title": "",
                    "sig": f"json: {exc}"[:120],
                    "err": proc.stdout[:180],
                }
            status = obj.get("status")
            title = (obj.get("title") or "").strip().replace("\n", " ")[:80]
            md = obj.get("markdown") or ""
            words = len(md.split())
            low_t = title.lower()
            low_md = md[:600].lower()
            if any(h in low_t or h in low_md for h in CHALLENGE_HINTS) and words < 120:
                cat = "CHALLENGE"
            elif isinstance(status, int) and 200 <= status < 300 and words >= 20:
                cat = "OK"
            elif isinstance(status, int) and 200 <= status < 300:
                cat = "THIN"
            elif status in (401, 403, 429):
                cat = "BLOCKED"
            elif isinstance(status, int) and 400 <= status < 500:
                cat = "HTTP_4XX"
            elif isinstance(status, int) and status >= 500:
                cat = "HTTP_5XX"
            else:
                cat = f"HTTP_{status}"
            return {
                "url": url,
                "cat": cat,
                "status": status,
                "ms": ms,
                "words": words,
                "title": title,
                "sig": "" if cat == "OK" else f"{cat}:{status}",
                "err": "",
            }
        else:
            words = len(proc.stdout.split())
            cat = "OK" if words >= 20 else "THIN"
            return {
                "url": url,
                "cat": cat,
                "status": 200,
                "ms": ms,
                "words": words,
                "title": "",
                "sig": "" if cat == "OK" else "THIN",
                "err": "",
            }
    except subprocess.TimeoutExpired:
        ms = round((time.perf_counter() - t0) * 1000, 1)
        return {
            "url": url,
            "cat": "TIMEOUT",
            "status": None,
            "ms": ms,
            "words": 0,
            "title": "",
            "sig": f"timeout>{timeout}s",
            "err": f"timeout>{timeout}s",
        }
    except Exception as exc:
        ms = round((time.perf_counter() - t0) * 1000, 1)
        return {
            "url": url,
            "cat": "RUNNER_ERR",
            "status": None,
            "ms": ms,
            "words": 0,
            "title": "",
            "sig": str(exc)[:120],
            "err": str(exc)[:180],
        }


def make_report_zip(zip_path: Path, files: list[Path]) -> Path:
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for f in files:
            if f.exists() and f.is_file():
                zf.write(f, arcname=f.name)
    return zip_path


def send_telegram(zip_path: Path, caption: str) -> None:
    token = os.environ.get("TELEGRAM_BOT_TOKEN", "").strip()
    chat_id = os.environ.get("TELEGRAM_CHANNEL_ID", "").strip()
    if not token or not chat_id:
        print("ERROR: TELEGRAM_BOT_TOKEN and TELEGRAM_CHANNEL_ID must be set.", file=sys.stderr)
        sys.exit(1)
    script_dir = Path(__file__).resolve().parent
    sys.path.insert(0, str(script_dir))
    import tg_send  # noqa: E402

    tg_send.send_telegram_document(token, chat_id, zip_path, caption)


def parse_int(value: str) -> int:
    cleaned = value.strip().replace(",", "").replace("_", "").replace(" ", "")
    if not cleaned:
        return 0
    return int(cleaned)


def main() -> int:
    parser = argparse.ArgumentParser(description="Stress test ORVIX against a large URL list.")
    parser.add_argument("--binary", default="orvix", help="Path to orvix binary")
    parser.add_argument("--input", default="tests/55000websites.txt", help="Path to URL list file")
    parser.add_argument("--mode", choices=["data", "get"], default="data")
    parser.add_argument("--limit", type=parse_int, default=1000, help="Max URLs to test (0 = all)")
    parser.add_argument("--offset", type=parse_int, default=0, help="Skip first N unique URLs")
    parser.add_argument("--sample", action="store_true", help="Evenly sample across entire file")
    parser.add_argument("--https-only", action="store_true", help="Filter to https:// URLs only")
    parser.add_argument("-j", "--concurrency", type=parse_int, default=16, help="Worker threads")
    parser.add_argument("--timeout", type=parse_int, default=10, help="Per-URL timeout in seconds")
    parser.add_argument("--out-dir", default="out-web-stress", help="Output directory")
    parser.add_argument("--zip-out", default="", help="Optional ZIP path to bundle results")
    parser.add_argument("--send-telegram", action="store_true", help="Send ZIP to Telegram")
    parser.add_argument("--progress-every", type=int, default=100, help="Log progress every N URLs")
    args = parser.parse_args()

    input_path = Path(args.input)
    if not input_path.exists():
        print(f"ERROR: input file not found: {input_path}", file=sys.stderr)
        return 1

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    # Detect binary version and fail fast if binary crashes on startup (e.g. 0xC0000005)
    ver_str = "unknown"
    try:
        v = subprocess.run([args.binary, "--version"], capture_output=True, text=True, timeout=10)
        if v.returncode != 0:
            print(
                f"ERROR: binary startup check failed (`{args.binary} --version` exited {v.returncode}): "
                f"{(v.stderr or v.stdout).strip()}",
                file=sys.stderr,
            )
            return 1
        ver_str = (v.stdout or v.stderr).strip() or "unknown"
    except Exception as exc:
        print(f"ERROR: failed to execute `{args.binary} --version`: {exc}", file=sys.stderr)
        return 1

    all_urls = extract_urls(input_path, https_only=args.https_only)
    selected = select_urls(all_urls, limit=args.limit, offset=args.offset, sample=args.sample)
    total = len(selected)
    print(
        f"Loaded {len(all_urls):,} unique URLs from {input_path} "
        f"-> testing {total:,} ({'sampled' if args.sample else 'head'}, "
        f"j={args.concurrency}, timeout={args.timeout}s, mode={args.mode}, bin={ver_str})",
        flush=True,
    )

    results_path = out_dir / "results.jsonl"
    panics_path = out_dir / "panics.jsonl"
    errors_path = out_dir / "errors.jsonl"
    summary_path = out_dir / "summary.md"
    stats_path = out_dir / "stats.json"

    counts: Counter[str] = Counter()
    panic_groups: dict[str, dict] = defaultdict(lambda: {"count": 0, "examples": []})
    err_groups: Counter[str] = Counter()
    ok_ms: list[float] = []
    all_ms: list[float] = []
    ok_words = 0
    done = 0
    lock = threading.Lock()
    t_start = time.perf_counter()

    with (
        results_path.open("w", encoding="utf-8") as f_all,
        panics_path.open("w", encoding="utf-8") as f_panics,
        errors_path.open("w", encoding="utf-8") as f_errs,
        concurrent.futures.ThreadPoolExecutor(max_workers=max(1, args.concurrency)) as ex,
    ):
        futures = [ex.submit(test_one, args.binary, u, args.timeout, args.mode) for u in selected]
        for fut in concurrent.futures.as_completed(futures):
            rec = fut.result()
            line = json.dumps(rec, ensure_ascii=False) + "\n"
            with lock:
                done += 1
                cat = rec["cat"]
                counts[cat] += 1
                all_ms.append(rec["ms"])
                f_all.write(line)
                if cat == "OK":
                    ok_ms.append(rec["ms"])
                    ok_words += rec["words"]
                elif cat == "PANIC":
                    f_panics.write(line)
                    sig = rec["sig"] or "unknown panic"
                    g = panic_groups[sig]
                    g["count"] += 1
                    if len(g["examples"]) < 5:
                        g["examples"].append(rec["url"])
                else:
                    f_errs.write(line)
                    if rec["sig"]:
                        err_groups[f"{cat} | {rec['sig'][:80]}"] += 1

                if args.progress_every > 0 and (done % args.progress_every == 0 or done == total):
                    elapsed = time.perf_counter() - t_start
                    rate = done / elapsed if elapsed > 0 else 0.0
                    print(
                        f"[{done:>{len(str(total))}}/{total}] {rate:5.1f} p/s | "
                        f"OK={counts['OK']} PANIC={counts['PANIC']} "
                        f"THIN={counts['THIN']} CHAL={counts['CHALLENGE']} "
                        f"TIMEOUT={counts['TIMEOUT']}",
                        flush=True,
                    )

    wall_s = time.perf_counter() - t_start
    ok_ms.sort()
    all_ms.sort()
    rate = total / wall_s if wall_s > 0 else 0.0
    sha = os.environ.get("GITHUB_SHA", "local")[:7]
    repo = os.environ.get("GITHUB_REPOSITORY", "local")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if run_id else "local"
    verdict = "FAIL (PANICS)" if counts["PANIC"] > 0 else "PASS"

    stats = {
        "verdict": verdict,
        "binary_version": ver_str,
        "commit": sha,
        "run_url": run_url,
        "input_file": str(input_path),
        "total_unique_in_file": len(all_urls),
        "tested": total,
        "sampled": args.sample,
        "https_only": args.https_only,
        "mode": args.mode,
        "concurrency": args.concurrency,
        "timeout_s": args.timeout,
        "wall_s": round(wall_s, 2),
        "throughput_pps": round(rate, 2),
        "ok_pct": round((counts["OK"] / total * 100.0) if total else 0.0, 2),
        "ok_words_total": ok_words,
        "ok_latency_ms": {
            "p50": round(percentile(ok_ms, 50), 1),
            "p95": round(percentile(ok_ms, 95), 1),
            "p99": round(percentile(ok_ms, 99), 1),
        },
        "counts": dict(counts.most_common()),
        "unique_panics": len(panic_groups),
        "panics": [
            {"signature": sig, "count": info["count"], "examples": info["examples"]}
            for sig, info in sorted(panic_groups.items(), key=lambda kv: -kv[1]["count"])
        ],
    }
    stats_path.write_text(json.dumps(stats, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    # Build Markdown summary
    md_lines = [
        f"# ORVIX Real-Web Stress Test — `{ver_str}` (`{sha}`)",
        "",
        f"- **Verdict:** `{verdict}`",
        f"- **Input:** `{input_path}` ({len(all_urls):,} unique URLs, tested **{total:,}** {'sampled' if args.sample else 'sequential'})",
        f"- **Settings:** mode=`{args.mode}`, concurrency=`{args.concurrency}`, timeout=`{args.timeout}s`, https_only=`{args.https_only}`",
        f"- **Elapsed:** `{wall_s:.2f}s` (`{rate:.1f}` sites/sec)",
        f"- **OK Latency:** p50=`{stats['ok_latency_ms']['p50']} ms`, p95=`{stats['ok_latency_ms']['p95']} ms`, p99=`{stats['ok_latency_ms']['p99']} ms`",
        f"- **Total Extracted Words (OK):** `{ok_words:,}`",
        f"- **Run:** {run_url}",
        "",
        "## Category Breakdown",
        "",
        "| Category | Count | Share |",
        "|---|---:|---:|",
    ]
    for cat, n in counts.most_common():
        pct = (n / total * 100.0) if total else 0.0
        md_lines.append(f"| `{cat}` | {n:,} | {pct:.1f}% |")

    md_lines.extend(["", f"## Rust Panics (`{len(panic_groups)}` unique signatures, `{counts['PANIC']}` total)", ""])
    if not panic_groups:
        md_lines.append("Zero Rust panics detected!")
    else:
        for sig, info in sorted(panic_groups.items(), key=lambda kv: -kv[1]["count"]):
            ex_str = ", ".join(f"`{u}`" for u in info["examples"][:3])
            md_lines.append(f"- **`{info['count']}x`** `{sig}` — {ex_str}")

    if err_groups:
        md_lines.extend(["", "## Top Non-Panic Errors", ""])
        for sig, n in err_groups.most_common(15):
            md_lines.append(f"- `{n}x` — `{sig}`")

    summary_text = "\n".join(md_lines) + "\n"
    summary_path.write_text(summary_text, encoding="utf-8")

    # Append to GitHub Actions Step Summary when available
    gh_summary = os.environ.get("GITHUB_STEP_SUMMARY", "")
    if gh_summary:
        try:
            with open(gh_summary, "a", encoding="utf-8") as sf:
                sf.write(summary_text + "\n")
        except Exception:
            pass

    print("\n" + summary_text, flush=True)

    # Create ZIP if requested or if sending to Telegram
    zip_path: Path | None = None
    if args.zip_out:
        zip_path = Path(args.zip_out)
    elif args.send_telegram:
        zip_path = out_dir / f"orvix-web-stress-{sha}-{total}sites.zip"

    if zip_path is not None:
        files_to_zip = [summary_path, stats_path, panics_path, errors_path, results_path]
        make_report_zip(zip_path, files_to_zip)
        size_mb = zip_path.stat().st_size / (1024 * 1024)
        print(f"Created ZIP: {zip_path} ({size_mb:.2f} MiB)", flush=True)

        if args.send_telegram:
            caption = (
                f"ORVIX WEB STRESS TEST | {verdict}\n"
                f"Version: {ver_str} ({sha})\n"
                f"Tested: {total:,} sites in {wall_s:.1f}s ({rate:.1f} p/s)\n"
                f"OK: {counts['OK']:,} ({stats['ok_pct']}%) | PANIC: {counts['PANIC']} ({len(panic_groups)} uniq)\n"
                f"THIN: {counts['THIN']} | CHAL: {counts['CHALLENGE']} | TIMEOUT: {counts['TIMEOUT']}\n"
                f"p50={stats['ok_latency_ms']['p50']}ms p95={stats['ok_latency_ms']['p95']}ms\n"
                f"Run: {run_url}"
            )
            send_telegram(zip_path, caption)

    return 2 if counts["PANIC"] > 0 else 0


if __name__ == "__main__":
    raise SystemExit(main())
