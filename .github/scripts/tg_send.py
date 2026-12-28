#!/usr/bin/env python3
"""Zip build outputs / error logs and send them sequentially to Telegram Bot API.

Uses only the Python standard library so it works identically on Linux, Android
cross-build runners, and Windows runners with zero extra packages.
"""

from __future__ import annotations

import argparse
import json
import mimetypes
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import zipfile
from pathlib import Path

TELEGRAM_MAX_BYTES = 49 * 1024 * 1024  # Safe limit below 50 MiB Bot API cap.


def wait_for_jobs(wait_jobs: list[str], timeout_secs: int) -> None:
    """Wait until the specified sibling job names finish in the current workflow run.

    This guarantees sequential Telegram delivery (e.g. linux -> android -> windows)
    while allowing all platform builds to compile simultaneously in parallel,
    without using GitHub Artifacts.
    """
    if not wait_jobs:
        return
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    token = os.environ.get("GITHUB_TOKEN", "")
    if not (repo and run_id and token):
        print("wait_for_jobs: GitHub API context missing; proceeding immediately.", file=sys.stderr)
        return

    api_url = f"https://api.github.com/repos/{repo}/actions/runs/{run_id}/jobs?per_page=100"
    deadline = time.monotonic() + timeout_secs
    pending = set(wait_jobs)

    print(f"Waiting for prior jobs before Telegram upload: {sorted(pending)}", flush=True)
    while pending and time.monotonic() < deadline:
        req = urllib.request.Request(
            api_url,
            headers={
                "Authorization": f"Bearer {token}",
                "Accept": "application/vnd.github+json",
                "User-Agent": "bareweb-ci-telegram",
            },
        )
        try:
            with urllib.request.urlopen(req, timeout=20) as resp:
                payload = json.loads(resp.read().decode("utf-8"))
        except Exception as exc:
            print(f"wait_for_jobs: API poll warning ({exc}); retrying...", file=sys.stderr)
            time.sleep(5)
            continue

        jobs = {j.get("name", ""): j.get("status", "") for j in payload.get("jobs", [])}
        done_now = []
        for name in pending:
            if jobs.get(name) == "completed":
                done_now.append(name)
        for name in done_now:
            pending.remove(name)
            print(f"Prior job completed: {name}", flush=True)
        if pending:
            time.sleep(5)

    if pending:
        print(
            f"wait_for_jobs: timed out waiting for {sorted(pending)}; sending anyway.",
            file=sys.stderr,
        )
    else:
        # Small spacing gap so Telegram messages arrive in clean order.
        time.sleep(2)


def make_zip(zip_path: Path, files: list[Path], extra_text: dict[str, str] | None = None) -> Path:
    zip_path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for f in files:
            if f.exists() and f.is_file():
                zf.write(f, arcname=f.name)
        if extra_text:
            for name, content in extra_text.items():
                zf.writestr(name, content)
    return zip_path


def encode_multipart(fields: dict[str, str], file_field: str, file_path: Path) -> tuple[bytes, str]:
    boundary = f"----bareweb-{uuid.uuid4().hex}"
    chunks: list[bytes] = []
    for k, v in fields.items():
        chunks.append(
            (
                f"--{boundary}\r\n"
                f'Content-Disposition: form-data; name="{k}"\r\n\r\n'
                f"{v}\r\n"
            ).encode("utf-8")
        )
    mime = mimetypes.guess_type(file_path.name)[0] or "application/zip"
    chunks.append(
        (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="{file_field}"; filename="{file_path.name}"\r\n'
            f"Content-Type: {mime}\r\n\r\n"
        ).encode("utf-8")
    )
    chunks.append(file_path.read_bytes())
    chunks.append(f"\r\n--{boundary}--\r\n".encode("utf-8"))
    body = b"".join(chunks)
    content_type = f"multipart/form-data; boundary={boundary}"
    return body, content_type


def send_telegram_document(token: str, chat_id: str, zip_path: Path, caption: str) -> None:
    size = zip_path.stat().st_size
    if size > TELEGRAM_MAX_BYTES:
        raise RuntimeError(
            f"{zip_path.name} is {size / (1024 * 1024):.1f} MiB, exceeding Telegram Bot API 50 MiB limit."
        )
    url = f"https://api.telegram.org/bot{token}/sendDocument"
    # Telegram caption limit is 1024 characters.
    safe_caption = caption[:1020]
    body, content_type = encode_multipart(
        {"chat_id": chat_id, "caption": safe_caption},
        "document",
        zip_path,
    )

    for attempt in range(1, 5):
        req = urllib.request.Request(
            url,
            data=body,
            headers={"Content-Type": content_type},
            method="POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=120) as resp:
                data = json.loads(resp.read().decode("utf-8"))
                if data.get("ok"):
                    print(f"Sent {zip_path.name} ({size:,} bytes) to Telegram.", flush=True)
                    return
                raise RuntimeError(f"Telegram API returned ok=false: {data}")
        except urllib.error.HTTPError as exc:
            err_body = exc.read().decode("utf-8", errors="replace")
            if exc.code == 429:
                retry_after = 5
                try:
                    parsed = json.loads(err_body)
                    retry_after = int(parsed.get("parameters", {}).get("retry_after", 5))
                except Exception:
                    pass
                print(f"Telegram rate limit (429); sleeping {retry_after}s...", flush=True)
                time.sleep(retry_after + 1)
                continue
            if attempt == 4:
                raise RuntimeError(f"Telegram HTTP {exc.code}: {err_body}") from exc
            time.sleep(3 * attempt)
        except Exception as exc:
            if attempt == 4:
                raise RuntimeError(f"Telegram upload failed: {exc}") from exc
            time.sleep(3 * attempt)


def tail_lines(path: Path, count: int = 80) -> str:
    if not path.exists():
        return "(build log file not found)"
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    return "\n".join(lines[-count:])


def main() -> int:
    parser = argparse.ArgumentParser(description="Send build/error ZIPs sequentially to Telegram.")
    parser.add_argument("--platform", required=True, help="Platform label (e.g. linux, android, windows)")
    parser.add_argument("--status", choices=["success", "error"], required=True)
    parser.add_argument("--log", default="build.log", help="Path to build log file")
    parser.add_argument("--file", action="append", default=[], dest="files", help="Build output file to zip individually (repeatable)")
    parser.add_argument("--raw-file", action="append", default=[], dest="raw_files", help="File to send directly as-is without zipping (e.g. result.md)")
    parser.add_argument("--extra-log", action="append", default=[], dest="extra_logs", help="Additional log files to include inside error/build ZIPs")
    parser.add_argument("--extra-dir", action="append", default=[], dest="extra_dirs", help="Directory whose files are bundled inside each build ZIP (e.g. Windows DLLs)")
    parser.add_argument("--apk-dir", action="append", default=[], dest="apk_dirs", help="Directory to scan recursively for *.apk files")
    parser.add_argument("--wait-job", action="append", default=[], dest="wait_jobs", help="Prior job name to wait for completion")
    parser.add_argument("--wait-timeout", type=int, default=1200, help="Seconds to wait for prior jobs")
    parser.add_argument("--out-dir", default="tg_zips", help="Temp directory for generated ZIPs")
    parser.add_argument("--note", default="", help="Optional extra line in caption")
    args = parser.parse_args()

    token = os.environ.get("TELEGRAM_BOT_TOKEN", "").strip()
    chat_id = os.environ.get("TELEGRAM_CHANNEL_ID", "").strip()
    if not token or not chat_id:
        print(
            "ERROR: TELEGRAM_BOT_TOKEN and TELEGRAM_CHANNEL_ID secrets must be set.",
            file=sys.stderr,
        )
        return 1

    wait_for_jobs(args.wait_jobs, args.wait_timeout)

    sha = os.environ.get("GITHUB_SHA", "local")[:7]
    repo = os.environ.get("GITHUB_REPOSITORY", "bareweb")
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if run_id else "local"
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    log_path = Path(args.log)

    extra_logs = [Path(p) for p in args.extra_logs if Path(p).exists() and Path(p).is_file()]
    extra_dir_files: list[Path] = []
    for raw_dir in args.extra_dirs:
        d = Path(raw_dir)
        if d.exists() and d.is_dir():
            for child in sorted(d.iterdir()):
                if child.is_file():
                    extra_dir_files.append(child)

    def send_raw_files() -> None:
        for raw in args.raw_files:
            rp = Path(raw)
            if rp.exists() and rp.is_file():
                cap = f"TEST REPORT | {args.platform} | {sha}\nFile: {rp.name}\nRun: {run_url}"
                send_telegram_document(token, chat_id, rp, cap)
                time.sleep(2)
            else:
                print(f"Warning: raw file not found: {rp}", file=sys.stderr)

    if args.status == "error":
        log_files = [p for p in [log_path, *extra_logs] if p.exists() and p.is_file()]
        tail_sections = []
        for lf in log_files:
            tail_sections.append(f"--- Last 60 lines of {lf.name} ---\n{tail_lines(lf, 60)}")
        summary = (
            f"Platform: {args.platform}\n"
            f"Status: FAILED\n"
            f"Commit: {sha}\n"
            f"Run: {run_url}\n"
            f"Note: {args.note}\n\n"
            + ("\n\n".join(tail_sections) if tail_sections else "(no logs found)")
            + "\n"
        )
        zip_path = out_dir / f"bareweb-{args.platform}-error-{sha}.zip"
        make_zip(zip_path, log_files, extra_text={"error-summary.txt": summary})
        caption = (
            f"BUILD FAILED | {args.platform} | {sha}\n"
            f"{args.note}\n" if args.note else f"BUILD FAILED | {args.platform} | {sha}\n"
        )
        caption += f"Run: {run_url}"
        send_telegram_document(token, chat_id, zip_path, caption)
        time.sleep(2)
        send_raw_files()
        return 0

    # Collect explicit build files + any discovered APKs; each gets its OWN ZIP sent sequentially.
    items: list[tuple[Path, str]] = []
    for raw in args.files:
        p = Path(raw)
        if p.exists() and p.is_file():
            items.append((p, "BIN"))
        else:
            print(f"Warning: expected file not found: {p}", file=sys.stderr)

    for raw_dir in args.apk_dirs:
        d = Path(raw_dir)
        if d.exists():
            for apk in sorted(d.rglob("*.apk")):
                if apk.is_file():
                    items.append((apk, "APK"))

    if not items:
        summary = (
            f"Platform: {args.platform}\n"
            f"Status: FAILED (no build outputs produced)\n"
            f"Commit: {sha}\n"
            f"Run: {run_url}\n\n"
            f"--- Last 80 lines of {log_path.name} ---\n"
            f"{tail_lines(log_path, 80)}\n"
        )
        zip_path = out_dir / f"bareweb-{args.platform}-no-output-{sha}.zip"
        make_zip(zip_path, [log_path], extra_text={"error-summary.txt": summary})
        send_telegram_document(
            token,
            chat_id,
            zip_path,
            f"BUILD FAILED (no output) | {args.platform} | {sha}\nRun: {run_url}",
        )
        return 1

    total = len(items)
    for idx, (file_path, kind) in enumerate(items, start=1):
        stem = file_path.name
        zip_path = out_dir / f"{stem}-{sha}.zip"
        extra = {"build-info.txt": f"Platform: {args.platform}\nFile: {stem}\nKind: {kind}\nCommit: {sha}\nRun: {run_url}\n"}
        attach = [file_path]
        if log_path.exists():
            attach.append(log_path)
        attach.extend(extra_logs)
        attach.extend(extra_dir_files)
        make_zip(zip_path, attach, extra_text=extra)
        caption = (
            f"BUILD OK [{idx}/{total}] | {args.platform} ({kind}) | {sha}\n"
            f"File: {stem}\n"
        )
        if args.note:
            caption += f"{args.note}\n"
        caption += f"Run: {run_url}"
        send_telegram_document(token, chat_id, zip_path, caption)
        if idx < total:
            time.sleep(2)

    if args.raw_files:
        time.sleep(2)
        send_raw_files()

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
