#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-PM-01 — Live vuro.pm Content-Addressed Registry Server & Cloudflare Workers/R2/D1 Edge Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/vuro_pm/registry_server"
GATE_PATH="$REPO_ROOT/verify/gates/V2-PM-01.sh"

export PATH="$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" && -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
  export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 with tomllib required" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
SERVER_PID=""
cleanup() {
  if [[ -n "$SERVER_PID" ]]; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

echo "=== [V2-PM-01] Live vuro.pm Content-Addressed Registry Server & Edge Adapter Gate ==="

# 1. File inventory, SPDX, zero host paths, permissive-only licenses & LOC < 4600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, subprocess, json, sys

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "src/crypto.rs",
    crate_dir / "src/merkle.rs",
    crate_dir / "src/typosquat.rs",
    crate_dir / "src/tarball.rs",
    crate_dir / "src/registry.rs",
    crate_dir / "src/http_server.rs",
    crate_dir / "tests/registry_server_tests.rs",
    crate_dir / "edge_worker/wrangler.jsonc",
    crate_dir / "edge_worker/schema.sql",
    crate_dir / "edge_worker/src/index.ts",
    crate_dir / "edge_worker/test_edge_worker.mjs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"

assert total_loc < 4600, f"V2-PM-01 LOC budget exceeded: {total_loc} >= 4600"

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--manifest-path", str(crate_dir / "Cargo.toml")],
    text=True,
))
for pkg in meta["packages"]:
    lic = (pkg.get("license") or "").upper()
    assert "GPL" not in lic and "AGPL" not in lic, f"forbidden license {lic} in {pkg['name']}"

print(f"[PASS 1/4] Inventory, SPDX, 0 GPL/AGPL deps, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4600)")
PY

# 2. Zero-warning release build & Rust integration tests
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-pm-server
echo "[PASS 2/4] Zero-warning release build & live HTTP integration tests passed"

# 3. Verify Cloudflare Workers / R2 / D1 edge adapter via Node 22 WebCrypto harness
EDGE_OUT="$(node "$CRATE_DIR/edge_worker/test_edge_worker.mjs")"
echo "[INFO] edge_worker: $EDGE_OUT"
"$PY3" - "$EDGE_OUT" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok" and d["webcrypto_ed25519_verified"] is True
assert d["rfc6962_proof_verified"] is True and d["typosquat_guard_verified"] is True
print("[PASS 3/4] Cloudflare Workers/R2/D1 edge adapter verified (WebCrypto Ed25519 + RFC 6962 + typosquat)")
PY

# 4. Boot real live vuro-pm-server binary on an ephemeral port & verify live HTTP E2E protocol
BIN="$CARGO_TARGET_DIR/release/vuro-pm-server"
[[ -x "$BIN" ]] || { echo "FAIL: missing release binary $BIN" >&2; exit 1; }

DATA_DIR="$TMP_DIR/registry_data"
PORT_FILE="$TMP_DIR/server_port.json"
"$BIN" --data-dir "$DATA_DIR" --bind 127.0.0.1:0 --origin vuro.pm --port-file "$PORT_FILE" > "$TMP_DIR/server.log" 2>&1 &
SERVER_PID=$!

for _ in $(seq 1 100); do
  [[ -s "$PORT_FILE" ]] && break
  sleep 0.05
done
[[ -s "$PORT_FILE" ]] || { echo "FAIL: server did not write port file" >&2; cat "$TMP_DIR/server.log" >&2; exit 1; }

ADDR="$("$PY3" -c "import json,sys; print(json.load(open(sys.argv[1]))['addr'])" "$PORT_FILE")"
REG_PK="$("$PY3" -c "import json,sys; print(json.load(open(sys.argv[1]))['registry_pubkey'])" "$PORT_FILE")"
PROBE_JSON="$("$BIN" --probe-live "$ADDR" --registry-pubkey "$REG_PK")"
echo "[INFO] live_probe: $PROBE_JSON"

"$PY3" - "$PORT_FILE" "$PROBE_JSON" <<'PY'
import json, sys, urllib.request, urllib.error

info = json.loads(open(sys.argv[1]).read())
probe = json.loads(sys.argv[2])
base = info["url"]

assert probe["status"] == "ok"
assert probe["blob_verified"] is True
assert probe["overwrite_status"] == 409
assert probe["typosquats_rejected"] == 3
assert probe["yanked"] is True
assert probe["merkle_inclusion_verified"] is True
assert probe["bypasses"] == 0

with urllib.request.urlopen(f"{base}/healthz") as resp:
    assert resp.status == 200
    assert "h3" in resp.headers.get("Alt-Svc", "")
    health = json.loads(resp.read().decode())
    assert health["status"] == "ok" and health["origin"] == "vuro.pm"
    assert health["tree_size"] == 2 and health["packages"] == 1

# Verify unsigned publish is rejected fail-closed
req = urllib.request.Request(f"{base}/api/v1/packages/unsigned-pkg/1.0.0", data=b"not-a-vpkg", method="PUT")
try:
    urllib.request.urlopen(req)
    raise AssertionError("unsigned publish should fail")
except urllib.error.HTTPError as e:
    assert e.code in (401, 422), f"unexpected status {e.code}"

print(f"[PASS 4/4] Live vuro-pm-server verified at {base} (publish/fetch/yank/Merkle proof/409 overwrite/422 typosquat, 0 bypasses)")
PY

echo "=== [V2-PM-01] GATE PASSED (EXIT 0) ==="
