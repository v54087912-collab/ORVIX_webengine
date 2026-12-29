#!/usr/bin/env python3
"""Bundle multi-platform web stress test outputs into one ZIP and send to Telegram."""

from __future__ import annotations

import argparse
import json
import os
import sys
import zipfile
from pathlib import Path


def add_dir_to_zip(zf: zipfile.ZipFile, src_dir: Path, prefix: str) -> list[str]:
    added: list[str] = []
    if not src_dir.exists() or not src_dir.is_dir():
        return added
    for path in sorted(src_dir.rglob("*")):
        if path.is_file():
            arc = f"{prefix}/{path.relative_to(src_dir).as_posix()}"
            zf.write(path, arcname=arc)
            added.append(arc)
    return added


def read_stats(stats_path: Path) -> dict | None:
    if not stats_path.exists():
        return None
    try:
        return json.loads(stats_path.read_text(encoding="utf-8"))
    except Exception:
        return None


def main() -> int:
    parser = argparse.ArgumentParser(description="Bundle Linux/Windows/Android stress test results.")
    parser.add_argument("--linux-dir", default="out-stress-linux")
    parser.add_argument("--windows-dir", default="out-stress-windows")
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

    linux_dir = Path(args.linux_dir)
    windows_dir = Path(args.windows_dir)
    android_dir = Path(args.android_dir)

    linux_stats = read_stats(linux_dir / "stats.json")
    windows_stats = read_stats(windows_dir / "stats.json")
    android_stats = read_stats(android_dir / "stats.json")

    def row(label: str, job_status: str, st: dict | None, fallback_note: str) -> str:
        if st:
            lat = st.get("ok_latency_ms", {})
            counts = st.get("counts", {})
            return (
                f"| `{label}` | **{st.get('verdict', job_status)}** | "
                f"{st.get('tested', 0):,} | {counts.get('OK', 0):,} ({st.get('ok_pct', 0)}%) | "
                f"{counts.get('PANIC', 0)} | {st.get('throughput_pps', 0)} p/s | "
                f"{lat.get('p50', 0)} / {lat.get('p95', 0)} ms |"
            )
        return f"| `{label}` | **{job_status.upper()}** | — | {fallback_note} | — | — | — |"

    lines = [
        f"# ORVIX All-Platforms Real-Web Stress Test (`{sha}`)",
        "",
        f"- **Run:** {run_url}",
        f"- **Requested limit:** `{args.limit}` (`0` = all)",
        "",
        "| Platform | Verdict | Tested | OK | Panics | Speed | p50 / p95 |",
        "|---|---|---:|---:|---:|---:|---:|",
        row("linux-x86_64", args.linux_status, linux_stats, "no stats.json"),
        row("windows-x86_64", args.windows_status, windows_stats, "no stats.json"),
        row(
            "android-aarch64",
            args.android_status,
            android_stats,
            "Build + test-compile + ELF verified (ARM64 runtime requires Android/Termux device)",
        ),
        "",
    ]

    for title, d in [
        ("Linux (`linux-x86_64`)", linux_dir),
        ("Windows (`windows-x86_64`)", windows_dir),
        ("Android (`android-aarch64`)", android_dir),
    ]:
        s = d / "summary.md"
        if s.exists():
            lines.extend([f"---", "", f"## {title}", "", s.read_text(encoding="utf-8").strip(), ""])

    summary_text = "\n".join(lines) + "\n"
    zip_path = Path(args.zip_out)
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        zf.writestr("summary-all-platforms.md", summary_text)
        add_dir_to_zip(zf, linux_dir, "linux")
        add_dir_to_zip(zf, windows_dir, "windows")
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

        def short_stat(label: str, st: dict | None, status: str) -> str:
            if not st:
                return f"{label}: {status.upper()}"
            c = st.get("counts", {})
            return f"{label}: {st.get('verdict')} | OK={c.get('OK', 0):,}/{st.get('tested', 0):,} | PANIC={c.get('PANIC', 0)} | {st.get('throughput_pps', 0)} p/s"

        caption = (
            f"ORVIX ALL-PLATFORMS WEB STRESS TEST | {sha}\n"
            f"{short_stat('Linux', linux_stats, args.linux_status)}\n"
            f"{short_stat('Windows', windows_stats, args.windows_status)}\n"
            f"Android: {args.android_status.upper()} (build+ELF verified)\n"
            f"Run: {run_url}"
        )
        tg_send.send_telegram_document(token, chat_id, zip_path, caption)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
