#!/usr/bin/env sh
# SPDX-License-Identifier: Apache-2.0
# 1-Command Vuro v1.5 CLI installer:
#   curl -fsSL https://vurolang.com/install.sh | sh
# Supports offline/CI verification via:
#   sh install.sh --install-local <archive.tar.gz> <SHA256SUMS> [--dest <dir>]

set -eu

VURO_VERSION="${VURO_VERSION:-1.6.0}"
VURO_RELEASE_BASE="${VURO_RELEASE_BASE:-https://github.com/weiyangzen/vuro/releases/download/v${VURO_VERSION}}"
VURO_INSTALL_DIR="${VURO_INSTALL_DIR:-${HOME}/.vuro/bin}"
LOCAL_ARCHIVE=""
LOCAL_SUMS=""

while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      VURO_VERSION="$2"; shift 2 ;;
    --dest)
      VURO_INSTALL_DIR="$2"; shift 2 ;;
    --install-local)
      LOCAL_ARCHIVE="$2"; LOCAL_SUMS="$3"; shift 3 ;;
    -h|--help)
      echo "usage: install.sh [--version <ver>] [--dest <dir>] [--install-local <tar.gz> <SHA256SUMS>]"
      exit 0 ;;
    *)
      echo "error: unknown option '$1'" >&2; exit 2 ;;
  esac
done

detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "${os}:${arch}" in
    Darwin:arm64|Darwin:aarch64) echo "aarch64-apple-darwin" ;;
    Darwin:x86_64)               echo "x86_64-apple-darwin" ;;
    Linux:aarch64|Linux:arm64)   echo "aarch64-unknown-linux-gnu" ;;
    Linux:x86_64)                echo "x86_64-unknown-linux-gnu" ;;
    *)
      echo "error: unsupported platform ${os}/${arch}" >&2
      exit 1 ;;
  esac
}

compute_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    echo "error: neither sha256sum nor shasum is installed" >&2
    exit 1
  fi
}

verify_checksum() {
  archive_path="$1"
  sums_path="$2"
  archive_name="$(basename "$archive_path")"
  expected="$(awk -v f="$archive_name" '$2 == f || $2 == ("*" f) { print $1; exit }' "$sums_path")"
  if [ -z "$expected" ]; then
    echo "error: checksum entry for '${archive_name}' not found in '${sums_path}'" >&2
    exit 1
  fi
  actual="$(compute_sha256 "$archive_path")"
  if [ "$actual" != "$expected" ]; then
    echo "error: SHA-256 mismatch for ${archive_name}!" >&2
    echo "  expected: ${expected}" >&2
    echo "  actual:   ${actual}" >&2
    exit 1
  fi
  echo "[OK] SHA-256 verified (${archive_name}: ${actual})"
}

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

if [ -n "$LOCAL_ARCHIVE" ]; then
  ARCHIVE_PATH="$LOCAL_ARCHIVE"
  SUMS_PATH="$LOCAL_SUMS"
else
  TARGET="$(detect_target)"
  ARCHIVE_NAME="vuro-v${VURO_VERSION}-${TARGET}.tar.gz"
  ARCHIVE_PATH="${TMP_DIR}/${ARCHIVE_NAME}"
  SUMS_PATH="${TMP_DIR}/SHA256SUMS"
  echo "[INFO] Downloading ${ARCHIVE_NAME} from ${VURO_RELEASE_BASE}..."
  curl -fsSL "${VURO_RELEASE_BASE}/${ARCHIVE_NAME}" -o "$ARCHIVE_PATH"
  curl -fsSL "${VURO_RELEASE_BASE}/SHA256SUMS" -o "$SUMS_PATH"
fi

verify_checksum "$ARCHIVE_PATH" "$SUMS_PATH"

mkdir -p "${TMP_DIR}/extract" "$VURO_INSTALL_DIR"
tar -xzf "$ARCHIVE_PATH" -C "${TMP_DIR}/extract"
if [ ! -f "${TMP_DIR}/extract/vuro" ]; then
  echo "error: archive did not contain 'vuro' executable at root" >&2
  exit 1
fi

install -m 0755 "${TMP_DIR}/extract/vuro" "${VURO_INSTALL_DIR}/vuro"
echo "[OK] Installed vuro to ${VURO_INSTALL_DIR}/vuro"
"${VURO_INSTALL_DIR}/vuro" version
