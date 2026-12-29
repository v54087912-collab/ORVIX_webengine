#!/usr/bin/env python3
"""Merge sharded Linux/Windows + Android verification results into one Telegram ZIP."""

from __future__ import annotations

import argparse
import json
import os
import sys
import zipfile
from collections import Counter, defaultdict
from pathlib import Path


def merge_platform(shard_dirs: list[Path], out_dir: Path, label: str) -> dict | None:
    existing = [d for d in shard_dirs if d.exists() and (d / "stats.json").exists()]
    if not existing:
        return None
    out_dir.mkdir(parents=True, exist_ok=True)
    counts: Counter[str] = Counter()
    panic_groups: dict[str, dict] = defaultdict(lambda: {"count": 0, "examples": []})
    err_groups: Counter[str] = Counter()
    tested = 0
    ok_words = 0
    max_wall = 0.0
    ver_str = "unknown"
    p50s: list[float] = []
    p95s: list[float] = []

    res_out = out_dir / "results.jsonl"
    pan_out = out_dir / "panics.jsonl"
    err_out = out_dir / "errors.jsonl"

    with (
        res_out.open("w", encoding="utf-8") as fr,
        pan_out.open("w", encoding="utf-8") as fp,
        err_out.open("w", encoding="utf-8") as fe,
    ):
        for d in sorted(existing):
            st = json.loads((d / "stats.json").read_text(encoding="utf-8"))
            ver_str = st.get("binary_version", ver_str)
            tested += int(st.get("tested", 0))
            ok_words += int(st.get("ok_words_total", 0))
            max_wall = max(max_wall, float(st.get("wall_s", 0.0)))
            lat = st.get("ok_latency_ms", {})
            if lat.get("p50"):
                p50s.append(float(lat["p50"]))
            if lat.get("p95"):
                p95s.append(float(lat["p95"]))
            for k, v in (st.get("counts") or {}).items():
                counts[k] += int(v)
            for p in st.get("panics") or []:
                g = panic_groups[p["signature"]]
                g["count"] += int(p["count"])
                for ex in p.get("examples") or []:
                    if len(g["examples"]) < 5 and ex not in g["examples"]:
                        g["examples"].append(ex)

            for src_name, dst_f in (("results.jsonl", fr), ("panics.jsonl", fp), ("errors.jsonl", fe)):
                src = d / src_name
                if src.exists():
                    with src.open("r", encoding="utf-8", errors="replace") as sf:
                        for line in sf:
                            dst_f.write(line)
                            if src_name == "errors.jsonl" and line.strip():
                                try:
                                    rec = json.loads(line)
                                    if rec.get("sig"):
                                        err_groups[f"{rec.get('cat')} | {str(rec['sig'])[:80]}"] += 1
                                except Exception:
                                    pass

    ok_n = counts["OK"]
    ok_pct = round((ok_n / tested * 100.0) if tested else 0.0, 2)
    eff_pps = round((tested / max_wall) if max_wall > 0 else 0.0, 2)
    avg_p50 = round(sum(p50s) / len(p50s), 1) if p50s else 0.0
    avg_p95 = round(sum(p95s) / len(p95s), 1) if p95s else 0.0
    verdict = "FAIL (PANICS)" if counts["PANIC"] > 0 else "PASS"

    stats = {
        "verdict": verdict,
        "platform": label,
        "binary_version": ver_str,
        "shards": len(existing),
        "tested": tested,
        "wall_s": round(max_wall, 2),
        "throughput_pps": eff_pps,
        "ok_pct": ok_pct,
        "ok_words_total": ok_words,
        "ok_latency_ms": {"p50": avg_p50, "p95": avg_p95},
        "counts": dict(counts.most_common()),
        "unique_panics": len(panic_groups),
        "panics": [
            {"signature": sig, "count": info["count"], "examples": info["examples"]}
            for sig, info in sorted(panic_groups.items(), key=lambda kv: -kv[1]["count"])
        ],
    }
    (out_dir / "stats.json").write_text(json.dumps(stats, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    md = [
        f"### `{label}` — `{ver_str}` ({len(existing)} shard(s))",
        f"- **Verdict:** `{verdict}` | **Tested:** `{tested:,}` | **Wall:** `{max_wall:.1f}s` (`{eff_pps:.1f}` effective p/s)",
        f"- **OK:** `{ok_n:,}` (`{ok_pct}%`) | **Words:** `{ok_words:,}` | **p50 / p95:** `{avg_p50} / {avg_p95} ms`",
        "",
        "| Category | Count | Share |",
        "|---|---:|---:|",
    ]
    for cat, n in counts.most_common():
        pct = (n / tested * 100.0) if tested else 0.0
        md.append(f"| `{cat}` | {n:,} | {pct:.1f}% |")
    md.extend(["", f"**Rust Panics:** `{counts['PANIC']}` total (`{len(panic_groups)}` unique)"])
    for sig, info in sorted(panic_groups.items(), key=lambda kv: -kv[1]["count"]):
        md.append(f"- `{info['count']}x` `{sig}` — {', '.join(info['examples'][:3])}")
    if err_groups:
        md.extend(["", "**Top Non-Panic Errors:**"])
        for sig, n in err_groups.most_common(12):
            md.append(f"- `{n}x` — `{sig}`")
    (out_dir / "summary.md").write_text("\n".join(md) + "\n", encoding="utf-8")
    return stats


def add_dir_to_zip(zf: zipfile.ZipFile, src_dir: Path, prefix: str) -> None:
    if not src_dir.exists() or not src_dir.is_dir():
        return
    for path in sorted(src_dir.rglob("*")):
        if path.is_file():
            zf.write(path, arcname=f"{prefix}/{path.relative_to(src_dir).as_posix()}")


def main() -> int:
    parser = argparse.ArgumentParser(description="Merge sharded multi-platform stress test outputs.")
    parser.add_argument("--linux-glob", default="out-stress-linux-*")
    parser.add_argument("--windows-glob", default="out-stress-windows-*")
    parser.add_argument("--android-dir", default="out-stress-android")
    parser.add_argument("--linux-status", default="unknown")
    parser.add_argument("--windows-status", default="unknown")
    parser.add_argument("--android-status", default="unknown")
    parser.add_argument("--limit", default="0")
    parser.add_argument("--zip-out", required=True)
    parser.add_argument("--send-telegram", action="store_true")
    args = parser.parse_args()

    sha = os.environ.get("GITHUB_SHA", "local")[:7]
    repo = os.environ.get("GITHUB_REPOSITORY", "local")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if run_id else "local"

    linux_dirs = sorted(Path(".").glob(args.linux_glob))
    windows_dirs = sorted(Path(".").glob(args.windows_glob))
    android_dir = Path(args.android_dir)

    linux_merged = Path("merged-stress/linux")
    windows_merged = Path("merged-stress/windows")
    linux_stats = merge_platform(linux_dirs, linux_merged, "linux-x86_64")
    windows_stats = merge_platform(windows_dirs, windows_merged, "windows-x86_64")

    def row(label: str, job_status: str, st: dict | None, fallback: str) -> str:
        if st:
            c = st.get("counts", {})
            lat = st.get("ok_latency_ms", {})
            return (
                f"| `{label}` | **{st['verdict']}** | {st['shards']} | {st['tested']:,} | "
                f"{c.get('OK', 0):,} ({st['ok_pct']}%) | {c.get('PANIC', 0)} | "
                f"{st['wall_s']:.1f}s ({st['throughput_pps']} p/s) | {lat.get('p50', 0)} / {lat.get('p95', 0)} ms |"
            )
        return f"| `{label}` | **{job_status.upper()}** | — | — | {fallback} | — | — | — |"

    lines = [
        f"# ORVIX Turbo All-Platforms Stress Test (`{sha}`)",
        "",
        f"- **Run:** {run_url}",
        f"- **Requested limit:** `{args.limit}` (`0` = all)",
        "",
        "| Platform | Verdict | Shards | Tested | OK | Panics | Time (Effective Speed) | p50 / p95 |",
        "|---|---|---:|---:|---:|---:|---:|---:|",
        row("linux-x86_64", args.linux_status, linux_stats, "no stats"),
        row("windows-x86_64", args.windows_status, windows_stats, "no stats"),
        row("android-aarch64", args.android_status, None, "Build + test-compile + ELF verified"),
        "",
    ]
    for d in (linux_merged, windows_merged, android_dir):
        s = d / "summary.md"
        if s.exists():
            lines.extend(["---", "", s.read_text(encoding="utf-8").strip(), ""])

    summary_text = "\n".join(lines) + "\n"
    zip_path = Path(args.zip_out)
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        zf.writestr("summary-all-platforms.md", summary_text)
        add_dir_to_zip(zf, linux_merged, "linux")
        add_dir_to_zip(zf, windows_merged, "windows")
        add_dir_to_zip(zf, android_dir, "android")

    gh_summary = os.environ.get("GITHUB_STEP_SUMMARY", "")
    if gh_summary:
        try:
            with open(gh_summary, "a", encoding="utf-8") as sf:
                sf.write(summary_text + "\n")
        except Exception:
            pass

    size_mb = zip_path.stat().st_size / (1024 * 1024)
    print(f"Created combined ZIP: {zip_path} ({size_mb:.2f} MiB)", flush=True)

    if args.send_telegram:
        token = os.environ.get("TELEGRAM_BOT_TOKEN", "").strip()
        chat_id = os.environ.get("TELEGRAM_CHANNEL_ID", "").strip()
        if not token or not chat_id:
            print("ERROR: TELEGRAM_BOT_TOKEN and TELEGRAM_CHANNEL_ID must be set.", file=sys.stderr)
            return 1
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import tg_send  # noqa: E402

        def short(label: str, st: dict | None, status: str) -> str:
            if not st:
                return f"{label}: {status.upper()}"
            c = st.get("counts", {})
            return (
                f"{label}: {st['verdict']} | OK={c.get('OK', 0):,}/{st['tested']:,} "
                f"({st['ok_pct']}%) | PANIC={c.get('PANIC', 0)} | {st['wall_s']:.0f}s ({st['throughput_pps']} p/s)"
            )

        caption = (
            f"ORVIX TURBO STRESS TEST | {sha}\n"
            f"{short('Linux', linux_stats, args.linux_status)}\n"
            f"{short('Windows', windows_stats, args.windows_status)}\n"
            f"Android: {args.android_status.upper()} (build+ELF verified)\n"
            f"Run: {run_url}"
        )
        tg_send.send_telegram_document(token, chat_id, zip_path, caption)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
