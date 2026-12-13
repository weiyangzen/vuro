#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# 1-Command Reproducibility Entrypoint for Vuro v1.5 Wave A / Hero 1 (MIG-012).
# Runs the real Ring-0 `vuro` CLI, real `vuro_web_compiler.wasm` self-host test,
# fair peer ABBA/BAAB benchmark (Vuro Wasm / Vuro Native C11 / no_std Rust Wasm /
# TypedArray Node / TypedArray Bun), live playground E2E verifier, and anti-gaming
# receipt linter, staging a self-contained static `vurolang.com` bundle in `dist/`.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CLI_CRATE="$REPO_ROOT/platform/vuro_cli_web_compiler"
HERO_DIR="$REPO_ROOT/targets/migrate/hero1_vurolang_playground"
DIST_DIR="$HERO_DIR/dist"

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]]; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python3 required" >&2; exit 1; }
for tool in rustc cargo node cc gzip; do
  command -v "$tool" >/dev/null 2>&1 || { echo "FAIL: required tool \`$tool\` not found" >&2; exit 1; }
done

echo "================================================================================"
echo " Vuro v1.5 Wave A — 1-Command Reproducibility Harness (verify/repro_all_v33.sh)"
echo "================================================================================"
echo "[INFO] Host : $(uname -s) $(uname -m) | $(rustc --version) | node $(node --version) | bun $(bun --version 2>/dev/null || echo absent)"

# 1. Build real Ring-0 `vuro` CLI + `<1.5 MiB` gzipped `vuro_web_compiler.wasm`
echo "[STEP 1/5] Ensuring Ring-0 vuro CLI + wasm32-unknown-unknown vuro_web_compiler.wasm are built..."
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CLI_CRATE/Cargo.toml" --release --bin vuro --quiet
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CLI_CRATE/Cargo.toml" --release --target wasm32-unknown-unknown --lib --quiet

VURO_BIN="$CLI_CRATE/target/release/vuro"
WEB_WASM="$CLI_CRATE/target/wasm32-unknown-unknown/release/vuro_web_compiler.wasm"
[[ -x "$VURO_BIN" ]] || { echo "FAIL: missing $VURO_BIN" >&2; exit 1; }
[[ -f "$WEB_WASM" ]] || { echo "FAIL: missing $WEB_WASM" >&2; exit 1; }

# 2. Verify real `vuro` CLI & `vuro_web_compiler.wasm` self-hosting
echo "[STEP 2/5] Running vuro CLI + vuro_web_compiler.wasm browser self-host verification..."
"$VURO_BIN" version
"$VURO_BIN" check --json "$HERO_DIR/particles_10k.vuro" | grep -q '"status":"ok"'
"$VURO_BIN" verify-ir --json "$HERO_DIR/particles_10k.vuro" | grep -q '"anti_cartesian_verified":true'
SELF_HOST_JSON="$(node "$CLI_CRATE/js/verify_web_compiler.mjs" "$WEB_WASM")"
echo "[OK] Browser compiler self-host receipt: $SELF_HOST_JSON"

# 3. Run fair Hero 1 peer ABBA/BAAB benchmark (`N >= 15`, bit-exact CRC32 across all available peers)
echo "[STEP 3/5] Running Hero 1 fair ABBA/BAAB peer benchmark (N >= 15)..."
mkdir -p "$DIST_DIR"
node "$HERO_DIR/bench/run_peer_bench.mjs" "$DIST_DIR"

# 4. Stage self-contained static `vurolang.com` playground bundle & verify live in Node.js
echo "[STEP 4/5] Staging vurolang.com static playground bundle & running headless E2E verification..."
cp "$HERO_DIR/web/index.html" "$DIST_DIR/index.html"
cp "$HERO_DIR/web/styles.css" "$DIST_DIR/styles.css"
cp "$HERO_DIR/web/playground.mjs" "$DIST_DIR/playground.mjs"
cp "$HERO_DIR/web/vuro_web_compiler.mjs" "$DIST_DIR/vuro_web_compiler.mjs"
cp "$HERO_DIR/bench/typedarray_peer.mjs" "$DIST_DIR/typedarray_peer.mjs"
cp "$HERO_DIR/particles_10k.vuro" "$DIST_DIR/particles_10k.vuro"
cp "$HERO_DIR/WHERE_VURO_LOSES.md" "$DIST_DIR/WHERE_VURO_LOSES.md"

PG_RECEIPT="$(node "$HERO_DIR/web/verify_playground.mjs" "$DIST_DIR")"
echo "[OK] Live playground bundle E2E receipt: $PG_RECEIPT"

# 5. Run Automated Anti-Gaming Receipt Linter (positive + 8/8 negative adversarial self-tests)
echo "[STEP 5/5] Running Automated Anti-Gaming Receipt Linter (+ adversarial self-tests)..."
"$PY3" "$HERO_DIR/bench/lint_receipt.py" --self-test "$DIST_DIR/hero1_receipt.json"

echo "================================================================================"
echo "[DONE] Hero 1 reproducible bundle staged at: $DIST_DIR"
echo "       Serve locally: python3 -m http.server -d \"$DIST_DIR\" 8080"
echo "       Upfront honesty table: $HERO_DIR/WHERE_VURO_LOSES.md"
echo "================================================================================"
