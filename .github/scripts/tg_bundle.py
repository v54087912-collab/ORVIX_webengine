#!/usr/bin/env python3
"""Bundle Linux, Android, and Windows ORVIX builds into ONE single ZIP
(+ auto-merged `latest.json`, `SHA256SUMS.txt`, and `result.md`) and send it
directly to Telegram Bot API.

Zero GitHub Artifacts, zero external Python dependencies (stdlib only).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import mimetypes
import os
import re
import sys
import urllib.error
import urllib.request
import uuid
import zipfile
from pathlib import Path

BASE_URL = "https://orvixweb.pages.dev/releases"
TELEGRAM_MAX_BYTES = 49 * 1024 * 1024


def read_cargo_version() -> str:
    cargo = Path("Cargo.toml")
    if cargo.exists():
        m = re.search(r'^\s*version\s*=\s*"([^"]+)"', cargo.read_text(encoding="utf-8"), re.M)
        if m:
            return m.group(1)
    return "0.1.0"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def encode_multipart(fields: dict[str, str], file_field: str, file_path: Path) -> tuple[bytes, str]:
    boundary = f"----orvix-{uuid.uuid4().hex}"
    chunks: list[bytes] = []
    for k, v in fields.items():
        chunks.append(
            (
                f"--{boundary}\r\n"
                f'Content-Disposition: form-data; name="{k}"\r\n\r\n'
                f"{v}\r\n"
            ).encode("utf-8")
        )
    mime = mimetypes.guess_type(file_path.name)[0] or "application/octet-stream"
    chunks.append(
        (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="{file_field}"; filename="{file_path.name}"\r\n'
            f"Content-Type: {mime}\r\n\r\n"
        ).encode("utf-8")
    )
    chunks.append(file_path.read_bytes())
    chunks.append(f"\r\n--{boundary}--\r\n".encode("utf-8"))
    return b"".join(chunks), f"multipart/form-data; boundary={boundary}"


def tg_send_document(token: str, chat_id: str, file_path: Path, caption: str) -> None:
    size = file_path.stat().st_size
    if size > TELEGRAM_MAX_BYTES:
        raise RuntimeError(f"{file_path.name} is {size:,} bytes, exceeding Telegram 49 MiB cap")
    url = f"https://api.telegram.org/bot{token}/sendDocument"
    fields = {"chat_id": chat_id, "caption": caption[:1024]}
    body, content_type = encode_multipart(fields, "document", file_path)
    req = urllib.request.Request(
        url,
        data=body,
        headers={"Content-Type": content_type, "User-Agent": "orvix-ci-telegram"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            payload = json.loads(resp.read().decode("utf-8"))
            if not payload.get("ok"):
                raise RuntimeError(f"Telegram API error: {payload}")
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"Telegram HTTP {exc.code}: {detail}") from exc
    print(f"Sent {file_path.name} ({size:,} bytes) to Telegram.", flush=True)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--status", choices=["success", "error"], required=True)
    ap.add_argument("--asset", action="append", default=[], help="key=folder/path")
    ap.add_argument("--log", action="append", default=[], help="log file path")
    ap.add_argument("--report", action="append", default=[], help="markdown report path")
    ap.add_argument("--base-url", default=BASE_URL)
    ap.add_argument("--out-dir", default="bundle_out")
    args = ap.parse_args()

    token = os.environ.get("TELEGRAM_BOT_TOKEN", "").strip()
    chat_id = os.environ.get("TELEGRAM_CHANNEL_ID", "").strip()
    if not token or not chat_id:
        print("Missing TELEGRAM_BOT_TOKEN or TELEGRAM_CHANNEL_ID", file=sys.stderr)
        return 1

    commit = (os.environ.get("GITHUB_SHA", "") or "local")[:7]
    run_id = os.environ.get("GITHUB_RUN_ID", "")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    run_url = f"https://github.com/{repo}/actions/runs/{run_id}" if (repo and run_id) else ""
    version = read_cargo_version()
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    # Combine markdown reports if present.
    combined_md_path = out_dir / "result.md"
    report_parts: list[str] = [
        f"# ORVIX All-Platforms Release Report — `v{version}` (`{commit}`)",
        "",
        f"- **Status:** `{args.status.upper()}`",
        f"- **Run:** {run_url}" if run_url else "- **Run:** local",
        "",
    ]
    for rp in args.report:
        p = Path(rp)
        if p.is_file():
            report_parts.append(p.read_text(encoding="utf-8", errors="replace").strip())
            report_parts.append("")
    combined_md_path.write_text("\n".join(report_parts) + "\n", encoding="utf-8")

    # Build auto-merged latest.json & SHA256SUMS.txt for all present binaries.
    assets_meta: dict[str, dict[str, object]] = {}
    sha_lines: list[str] = []
    arc_assets: list[tuple[str, Path]] = []
    for item in args.asset:
        if "=" not in item:
            continue
        key, raw_path = item.split("=", 1)
        p = Path(raw_path)
        if not p.is_file():
            continue
        digest = sha256_file(p)
        size = p.stat().st_size
        assets_meta[key] = {
            "url": f"{args.base_url.rstrip('/')}/{p.name}",
            "sha256": digest,
            "size": size,
        }
        sha_lines.append(f"{digest}  {p.name}")
        arc_assets.append((key, p))

    manifest_path = out_dir / "latest.json"
    sums_path = out_dir / "SHA256SUMS.txt"
    if assets_meta:
        manifest = {
            "version": version,
            "commit": commit,
            "notes": f"ORVIX v{version} ({commit}) — Linux, Android, Windows",
            "assets": assets_meta,
        }
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        sums_path.write_text("\n".join(sha_lines) + "\n", encoding="utf-8")

    zip_name = (
        f"orvix-all-platforms-v{version}-{commit}.zip"
        if args.status == "success"
        else f"orvix-errors-{commit}.zip"
    )
    zip_path = out_dir / zip_name

    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
        for key, p in arc_assets:
            zf.write(p, arcname=f"{key}/{p.name}")
        if manifest_path.is_file():
            zf.write(manifest_path, arcname="latest.json")
        if sums_path.is_file():
            zf.write(sums_path, arcname="SHA256SUMS.txt")
        if combined_md_path.is_file():
            zf.write(combined_md_path, arcname="result.md")
        for lp in args.log:
            p = Path(lp)
            if p.is_file():
                zf.write(p, arcname=f"logs/{p.name}")
        info_txt = (
            f"ORVIX v{version}\n"
            f"Commit: {commit}\n"
            f"Status: {args.status}\n"
            f"Assets: {', '.join(assets_meta.keys())}\n"
            f"Run: {run_url}\n"
        )
        zf.writestr("build-info.txt", info_txt)

    zip_mb = zip_path.stat().st_size / (1024 * 1024)
    if args.status == "success":
        caption = (
            f"✅ ORVIX v{version} All-in-One Build ({commit})\n"
            f"Linux + Android + Windows + latest.json + SHA256SUMS.txt\n"
            f"Size: {zip_mb:.2f} MiB"
        )
    else:
        caption = (
            f"❌ ORVIX Build FAILED ({commit})\n"
            f"Error logs & partial reports attached.\n"
            f"Size: {zip_mb:.2f} MiB"
        )
    if run_url:
        caption += f"\n{run_url}"

    tg_send_document(token, chat_id, zip_path, caption)
    if combined_md_path.is_file():
        tg_send_document(token, chat_id, combined_md_path, f"ORVIX Test Report ({commit})")
    if args.status == "success" and manifest_path.is_file():
        tg_send_document(token, chat_id, manifest_path, f"ORVIX latest.json ({commit}) — ready for orvixweb.pages.dev/releases/")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
