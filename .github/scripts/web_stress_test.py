#!/usr/bin/env python3
"""Ultra-fast streaming real-website stress tester for ORVIX.

Uses persistent chunked `orvix --profile ai --dump jsonl --stdin --dedup -j N`
processes (shared DNS cache, TLS session cache, keep-alive pool, single CA store
load) instead of spawning one subprocess per URL.

Pure Python stdlib. Supports deterministic sharding (`--shard 1/4`) and
automatic panic/crash isolation so 100% of URLs are accounted for.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import re
import subprocess
import sys
import tempfile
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


def parse_int(value: str) -> int:
    cleaned = value.strip().replace(",", "").replace("_", "").replace(" ", "")
    if not cleaned:
        return 0
    return int(cleaned)


def parse_shard(spec: str) -> tuple[int, int]:
    spec = spec.strip()
    if not spec:
        return (1, 1)
    if "/" not in spec:
        raise argparse.ArgumentTypeError(f"invalid --shard '{spec}', expected e.g. 1/4")
    a, b = spec.split("/", 1)
    idx, total = int(a.strip()), int(b.strip())
    if total < 1 or idx < 1 or idx > total:
        raise argparse.ArgumentTypeError(f"invalid --shard '{spec}', need 1 <= idx <= total")
    return (idx, total)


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


def select_urls(
    urls: list[str],
    limit: int,
    offset: int,
    sample: bool,
    shard: tuple[int, int],
) -> list[str]:
    if offset > 0:
        urls = urls[offset:]
    if limit > 0 and limit < len(urls):
        if sample:
            n = len(urls)
            step = n / limit
            urls = [urls[int(i * step)] for i in range(limit)]
        else:
            urls = urls[:limit]
    idx, total = shard
    if total > 1:
        urls = urls[idx - 1 :: total]
    return urls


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


def classify_jsonl_obj(obj: dict) -> dict:
    url = obj.get("url", "")
    ms = float(obj.get("elapsed_ms") or 0.0)
    if not obj.get("ok"):
        err = str(obj.get("error") or "unknown error")
        cat, sig = classify_error(err)
        return {
            "url": url,
            "cat": cat,
            "status": obj.get("status"),
            "ms": round(ms, 1),
            "words": 0,
            "title": "",
            "sig": sig,
            "err": " ".join(err.splitlines())[:220],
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
        "ms": round(ms, 1),
        "words": words,
        "title": title,
        "sig": "" if cat == "OK" else f"{cat}:{status}",
        "err": "",
    }


def norm_url_key(url: str) -> str:
    return url.strip().rstrip("/")


def run_batch_chunk(
    binary: str,
    chunk_urls: list[str],
    jobs: int,
    timeout_s: int,
) -> tuple[list[dict], list[str], int, str]:
    """Run one persistent `orvix --stdin --dump jsonl` process for a URL chunk.

    Returns (parsed_records, missing_urls, returncode, stderr_text).
    """
    payload = ("\n".join(chunk_urls) + "\n").encode("utf-8")
    # Safe generous wall-clock timeout per chunk
    per_wave = max(1, (len(chunk_urls) + jobs - 1) // max(1, jobs))
    chunk_timeout = max(30, min(120, per_wave * max(2, timeout_s) + 30))

    cmd = [
        binary,
        "--profile",
        "ai",
        "--dump",
        "jsonl",
        "--stdin",
        "--dedup",
        "-j",
        str(max(1, min(64, jobs))),
        "--timeout",
        str(max(1, timeout_s)),
    ]

    with tempfile.TemporaryFile() as stderr_file:
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=stderr_file,
            bufsize=1024 * 1024,
        )
        assert proc.stdin is not None and proc.stdout is not None

        def _feed() -> None:
            try:
                proc.stdin.write(payload)
            except BrokenPipeError:
                pass
            finally:
                try:
                    proc.stdin.close()
                except Exception:
                    pass

        feeder = threading.Thread(target=_feed, daemon=True)
        feeder.start()

        killed_by_timer = threading.Event()

        def _kill_hung() -> None:
            killed_by_timer.set()
            try:
                proc.kill()
            except Exception:
                pass

        watchdog = threading.Timer(chunk_timeout, _kill_hung)
        watchdog.daemon = True
        watchdog.start()

        records: list[dict] = []
        seen_urls: set[str] = set()
        deadline = time.monotonic() + chunk_timeout
        try:
            for raw_line in proc.stdout:
                line = raw_line.decode("utf-8", errors="replace").strip()
                if not line:
                    continue
                if line.startswith("{"):
                    try:
                        obj = json.loads(line)
                    except Exception as exc:
                        records.append(
                            {
                                "url": "",
                                "cat": "PARSE_ERR",
                                "status": None,
                                "ms": 0.0,
                                "words": 0,
                                "title": "",
                                "sig": f"json: {exc}"[:120],
                                "err": line[:180],
                            }
                        )
                        continue
                    rec = classify_jsonl_obj(obj)
                    if rec["url"]:
                        seen_urls.add(norm_url_key(rec["url"]))
                    records.append(rec)
                if time.monotonic() > deadline:
                    _kill_hung()
                    break
            proc.wait(timeout=max(5, int(deadline - time.monotonic()) + 5))
        except subprocess.TimeoutExpired:
            _kill_hung()
            proc.wait(timeout=5)
        finally:
            watchdog.cancel()
            feeder.join(timeout=5)

        stderr_file.seek(0)
        stderr_txt = stderr_file.read().decode("utf-8", errors="replace").strip()
        missing = [u for u in chunk_urls if norm_url_key(u) not in seen_urls]
        return records, missing, proc.returncode or 0, stderr_txt


def test_single_url_fallback(binary: str, url: str, timeout_s: int) -> dict:
    t0 = time.perf_counter()
    try:
        proc = subprocess.run(
            [binary, "--profile", "ai", "--dump", "jsonl", "--timeout", str(max(1, timeout_s)), url],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=max(5, timeout_s + 5),
        )
        ms = round((time.perf_counter() - t0) * 1000, 1)
        if proc.returncode != 0:
            raw_err = (proc.stderr or proc.stdout or f"exit {proc.returncode}").strip()
            cat, sig = classify_error(raw_err)
            return {
                "url": url,
                "cat": cat,
                "status": None,
                "ms": ms,
                "words": 0,
                "title": "",
                "sig": sig,
                "err": " ".join(raw_err.splitlines())[:220],
            }
        for line in proc.stdout.splitlines():
            line = line.strip()
            if line.startswith("{"):
                return classify_jsonl_obj(json.loads(line))
        return {
            "url": url,
            "cat": "PARSE_ERR",
            "status": None,
            "ms": ms,
            "words": 0,
            "title": "",
            "sig": "empty jsonl output",
            "err": (proc.stderr or proc.stdout)[:180],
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
            "sig": f"timeout>{timeout_s}s",
            "err": f"timeout>{timeout_s}s",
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


def run_chunk_with_isolation(
    binary: str,
    urls: list[str],
    jobs: int,
    timeout_s: int,
) -> list[dict]:
    """Run a chunk via persistent `--stdin`; bisect on crash/panic so 100% URLs finish."""
    if not urls:
        return []
    if len(urls) == 1:
        return [test_single_url_fallback(binary, urls[0], timeout_s)]

    records, missing, rc, stderr_txt = run_batch_chunk(binary, urls, jobs, timeout_s)
    # Redirects rewrite `rec["url"]` to the final destination URL, so on clean exit
    # with full output count every URL in the chunk already finished.
    if rc == 0 and "panicked at" not in stderr_txt.lower() and len(records) >= len(urls):
        return records
    if not missing:
        return records

    # If the process crashed (e.g. Rust panic), bisect only the missing URLs to pinpoint it.
    if rc != 0 or "panicked at" in stderr_txt.lower():
        if len(missing) <= 16:
            for u in missing:
                records.append(test_single_url_fallback(binary, u, timeout_s))
            return records
        mid = len(missing) // 2
        records.extend(run_chunk_with_isolation(binary, missing[:mid], max(1, jobs // 2), timeout_s))
        records.extend(run_chunk_with_isolation(binary, missing[mid:], max(1, jobs // 2), timeout_s))
        return records

    # Clean exit but some URLs dropped (e.g. wall-clock chunk kill): retry once via fallback.
    if len(missing) <= 8:
        for u in missing:
            records.append(test_single_url_fallback(binary, u, timeout_s))
    else:
        records2, missing2, _, _ = run_batch_chunk(binary, missing, jobs, timeout_s)
        records.extend(records2)
        for u in missing2:
            records.append(
                {
                    "url": u,
                    "cat": "TIMEOUT",
                    "status": None,
                    "ms": round(timeout_s * 1000.0, 1),
                    "words": 0,
                    "title": "",
                    "sig": f"chunk_timeout>{timeout_s}s",
                    "err": f"dropped after retry (chunk_timeout>{timeout_s}s)",
                }
            )
    return records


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


def main() -> int:
    parser = argparse.ArgumentParser(description="Ultra-fast ORVIX real-web stress tester.")
    parser.add_argument("--binary", default="orvix", help="Path to orvix binary")
    parser.add_argument("--input", default="tests/55000websites.txt", help="Path to URL list file")
    parser.add_argument("--mode", choices=["data", "get"], default="data")
    parser.add_argument("--limit", type=parse_int, default=0, help="Max URLs to test (0 = all)")
    parser.add_argument("--offset", type=parse_int, default=0, help="Skip first N unique URLs")
    parser.add_argument("--sample", action="store_true", help="Evenly sample across entire file")
    parser.add_argument("--shard", type=parse_shard, default=(1, 1), help="Shard spec like 1/4")
    parser.add_argument("--https-only", action="store_true", help="Filter to https:// URLs only")
    parser.add_argument("-j", "--concurrency", type=parse_int, default=64, help="In-process workers (1..=64)")
    parser.add_argument("--chunk-size", type=parse_int, default=250, help="URLs per persistent orvix process")
    parser.add_argument("--timeout", type=parse_int, default=6, help="Per-URL timeout in seconds")
    parser.add_argument("--out-dir", default="out-web-stress", help="Output directory")
    parser.add_argument("--zip-out", default="", help="Optional ZIP path to bundle results")
    parser.add_argument("--send-telegram", action="store_true", help="Send ZIP to Telegram")
    parser.add_argument("--progress-every", type=parse_int, default=500, help="Log progress every N URLs")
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
    selected = select_urls(
        all_urls,
        limit=args.limit,
        offset=args.offset,
        sample=args.sample,
        shard=args.shard,
    )
    total = len(selected)
    jobs = max(1, min(64, args.concurrency))
    chunk_size = max(1, args.chunk_size)
    chunks = [selected[i : i + chunk_size] for i in range(0, total, chunk_size)]

    print(
        f"Loaded {len(all_urls):,} unique URLs -> shard {args.shard[0]}/{args.shard[1]} testing "
        f"{total:,} in {len(chunks)} persistent chunk(s) "
        f"(engine=stdin-jsonl, j={jobs}, chunk={chunk_size}, timeout={args.timeout}s, bin={ver_str})",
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
    ok_words = 0
    done = 0
    t_start = time.perf_counter()

    with (
        results_path.open("w", encoding="utf-8") as f_all,
        panics_path.open("w", encoding="utf-8") as f_panics,
        errors_path.open("w", encoding="utf-8") as f_errs,
    ):
        for chunk in chunks:
            recs = run_chunk_with_isolation(args.binary, chunk, jobs, args.timeout)
            for rec in recs:
                done += 1
                cat = rec["cat"]
                counts[cat] += 1
                line = json.dumps(rec, ensure_ascii=False) + "\n"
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

            elapsed = time.perf_counter() - t_start
            rate = done / elapsed if elapsed > 0 else 0.0
            print(
                f"[{done:>{len(str(total))}}/{total}] {rate:5.1f} p/s | "
                f"OK={counts['OK']} PANIC={counts['PANIC']} "
                f"THIN={counts['THIN']} CHAL={counts['CHALLENGE']} "
                f"TLS={counts['TLS_ERR']} TIMEOUT={counts['TIMEOUT']}",
                flush=True,
            )

    wall_s = time.perf_counter() - t_start
    ok_ms.sort()
    rate = total / wall_s if wall_s > 0 else 0.0
    sha = os.environ.get("GITHUB_SHA", "local")[:7]
    repo = os.environ.get("GITHUB_REPOSITORY", "local")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if run_id else "local"
    verdict = "FAIL (PANICS)" if counts["PANIC"] > 0 else "PASS"

    stats = {
        "verdict": verdict,
        "engine": "stdin-jsonl",
        "binary_version": ver_str,
        "commit": sha,
        "run_url": run_url,
        "shard": f"{args.shard[0]}/{args.shard[1]}",
        "input_file": str(input_path),
        "total_unique_in_file": len(all_urls),
        "tested": total,
        "sampled": args.sample,
        "https_only": args.https_only,
        "mode": args.mode,
        "concurrency": jobs,
        "chunk_size": chunk_size,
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

    md_lines = [
        f"# ORVIX Real-Web Stress Test — `{ver_str}` (`{sha}`, shard `{args.shard[0]}/{args.shard[1]}`)",
        "",
        f"- **Verdict:** `{verdict}`",
        f"- **Engine:** `stdin-jsonl` (persistent processes, chunk=`{chunk_size}`, j=`{jobs}`, timeout=`{args.timeout}s`)",
        f"- **Input:** `{input_path}` ({len(all_urls):,} unique URLs, tested **{total:,}**)",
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

    gh_summary = os.environ.get("GITHUB_STEP_SUMMARY", "")
    if gh_summary:
        try:
            with open(gh_summary, "a", encoding="utf-8") as sf:
                sf.write(summary_text + "\n")
        except Exception:
            pass

    print("\n" + summary_text, flush=True)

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
