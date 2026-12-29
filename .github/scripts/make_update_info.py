#!/usr/bin/env python3
"""Generate SHA-256 and a `latest.json` fragment for a built ORVIX binary.

Designed for Option B (zero GitHub Artifacts, zero extra secrets): the fragment
is sent directly to Telegram alongside the platform build ZIP so the owner can
copy/merge it into `site/releases/latest.json` when publishing a release to
https://orvixweb.pages.dev/releases/latest.json.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
from pathlib import Path

BASE_URL = "https://orvixweb.pages.dev/releases"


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


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--asset", action="append", required=True, help="key=path")
    ap.add_argument("--out", required=True, help="output JSON fragment path")
    ap.add_argument("--sha-out", default="", help="optional .sha256 checksum text output")
    ap.add_argument("--base-url", default=BASE_URL)
    args = ap.parse_args()

    commit = os.environ.get("GITHUB_SHA", "")[:7]
    version = read_cargo_version()
    assets: dict[str, dict[str, object]] = {}
    sha_lines: list[str] = []

    for item in args.asset:
        if "=" not in item:
            raise SystemExit(f"invalid --asset '{item}', expected key=path")
        key, raw_path = item.split("=", 1)
        p = Path(raw_path)
        if not p.is_file():
            raise SystemExit(f"asset file not found: {p}")
        digest = sha256_file(p)
        size = p.stat().st_size
        assets[key] = {
            "url": f"{args.base_url.rstrip('/')}/{p.name}",
            "sha256": digest,
            "size": size,
        }
        sha_lines.append(f"{digest}  {p.name}")

    payload = {
        "version": version,
        "commit": commit,
        "notes": "",
        "assets": assets,
    }
    Path(args.out).write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    if args.sha_out:
        Path(args.sha_out).write_text("\n".join(sha_lines) + "\n", encoding="utf-8")
    print(f"Wrote update manifest fragment: {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
