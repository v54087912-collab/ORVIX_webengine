#!/usr/bin/env sh
# ORVIX one-line installer (Linux x86_64 & Android Termux AArch64)
# Usage: curl -fsSL https://orvixweb.pages.dev/install.sh | sh
set -eu

MANIFEST_URL="${ORVIX_UPDATE_URL:-https://orvixweb.pages.dev/releases/latest.json}"
VARIANT="${ORVIX_VARIANT:-visual}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "${OS}/${ARCH}" in
  Linux/x86_64|Linux/amd64)
    if [ "${VARIANT}" = "default" ]; then
      KEY="linux-x86_64"
    else
      KEY="linux-x86_64-visual"
    fi
    INSTALL_DIR="${ORVIX_INSTALL_DIR:-$HOME/.local/bin}"
    ;;
  Linux/aarch64|Linux/arm64)
    KEY="android-aarch64"
    if [ -n "${PREFIX:-}" ] && [ -d "${PREFIX}/bin" ]; then
      INSTALL_DIR="${ORVIX_INSTALL_DIR:-$PREFIX/bin}"
    else
      INSTALL_DIR="${ORVIX_INSTALL_DIR:-$HOME/.local/bin}"
    fi
    ;;
  *)
    echo "orvix installer: unsupported platform ${OS}/${ARCH}" >&2
    exit 1
    ;;
esac

mkdir -p "$INSTALL_DIR"
TMP="$(mktemp "${INSTALL_DIR}/.orvix-install.XXXXXX")"
cleanup() { rm -f "$TMP"; }
trap cleanup EXIT

echo "Fetching manifest: ${MANIFEST_URL}"
MANIFEST="$(curl -fsSL "$MANIFEST_URL")"

META="$(printf '%s' "$MANIFEST" | python3 -c '
import json, sys
key = sys.argv[1]
data = json.load(sys.stdin)
asset = data["assets"][key]
print(asset["url"])
print(asset["sha256"])
' "$KEY")"
BIN_URL="$(echo "$META" | sed -n '1p')"
EXPECTED_SHA="$(echo "$META" | sed -n '2p')"

echo "Downloading ${KEY} from ${BIN_URL}"
curl -fsSL "$BIN_URL" -o "$TMP"

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_SHA="$(sha256sum "$TMP" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_SHA="$(shasum -a 256 "$TMP" | awk '{print $1}')"
else
  echo "orvix installer: sha256sum/shasum not found" >&2
  exit 1
fi

if [ "$ACTUAL_SHA" != "$EXPECTED_SHA" ]; then
  echo "orvix installer: SHA-256 mismatch (expected $EXPECTED_SHA, got $ACTUAL_SHA)" >&2
  exit 1
fi

chmod 0755 "$TMP"
mv "$TMP" "${INSTALL_DIR}/orvix"
trap - EXIT

echo "Installed orvix to ${INSTALL_DIR}/orvix"
"${INSTALL_DIR}/orvix" --version || true
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *) echo "Add to PATH: export PATH=\"${INSTALL_DIR}:\$PATH\"" ;;
esac
