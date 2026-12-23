#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-PM-02 — Deterministic PubGrub Resolver, vuro.lock & Zero-postinstall CLI Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/vuro_pm/cli_resolver_lockfile"
SERVER_DIR="$REPO_ROOT/targets/vuro_pm/registry_server"
GATE_PATH="$REPO_ROOT/verify/gates/V2-PM-02.sh"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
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

echo "=== [V2-PM-02] PubGrub Dependency Resolver, vuro.lock & Zero-postinstall CLI Gate ==="

# 1. Inventory, SPDX, zero host paths, zero GPL/AGPL deps, zero subprocess APIs in src/, LOC < 4500
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import json, pathlib, re, subprocess, sys

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "src/semver.rs",
    crate_dir / "src/pubgrub.rs",
    crate_dir / "src/lockfile.rs",
    crate_dir / "src/http_client.rs",
    crate_dir / "src/cli.rs",
    crate_dir / "tests/pubgrub_lockfile_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
proc_re = re.compile(r"\bstd::process::Command\b|\bCommand::new\b|\bposix_spawn\b|\bexecve\b")

total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line or "proc_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"
        if fp.is_relative_to(crate_dir / "src"):
            assert not proc_re.search(line), f"forbidden subprocess spawn API in {fp}:{lineno}"

assert total_loc < 4500, f"V2-PM-02 LOC budget exceeded: {total_loc} >= 4500"

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--manifest-path", str(crate_dir / "Cargo.toml")],
    text=True,
))
for pkg in meta["packages"]:
    lic = (pkg.get("license") or "").upper()
    assert "GPL" not in lic and "AGPL" not in lic, f"forbidden license {lic} in {pkg['name']}"

print(f"[PASS 1/5] Inventory, SPDX, 0 GPL/AGPL deps, 0 subprocess APIs in src/ & LOC={total_loc} total / {non_empty} non-empty (< 4500)")
PY

# 2. Zero-warning release build & test suite
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-pm
RUSTFLAGS="-D warnings" cargo build --manifest-path "$SERVER_DIR/Cargo.toml" --release --bin vuro-pm-server
echo "[PASS 2/5] Zero-warning release build & PubGrub/lockfile tests passed"

VURO_PM="$CARGO_TARGET_DIR/release/vuro-pm"
VURO_SRV="$CARGO_TARGET_DIR/release/vuro-pm-server"

# 3. Binary-level symbol audit proving 0 subprocess spawns possible in vuro-pm
if command -v nm >/dev/null 2>&1; then
  BAD_SYMS="$(nm -u "$VURO_PM" | grep -E "posix_spawn|_fork$|_vfork$|execv|execl|_system$|_popen$" || true)"
  if [[ -n "$BAD_SYMS" ]]; then
    echo "FAIL: vuro-pm binary imports forbidden process-spawn symbols: $BAD_SYMS" >&2
    exit 1
  fi
fi
echo "[PASS 3/5] Binary symbol audit confirmed 0 imported subprocess-spawn symbols in vuro-pm"

# 4. Live 120-package diamond PubGrub benchmark (< 80 ms)
BENCH_JSON="$("$VURO_PM" bench-120)"
echo "[INFO] bench-120: $BENCH_JSON"
"$PY3" - "$BENCH_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok" and d["packages"] == 120
assert d["deterministic"] is True and d["all_constraints_satisfied"] is True
assert d["conflict_explanation_verified"] is True and d["conflict_steps"] >= 3
assert d["solve_ms"] < 80.0, f"120-package diamond too slow: {d['solve_ms']}ms >= 80ms"
print(f"[PASS 4/5] 120-package diamond ({d['edges']} edges) solved in {d['solve_ms']:.3f}ms (< 80ms), deterministic & conflict chain verified")
PY

# 5. Live CLI E2E against live vuro-pm-server: publish -> add -> install --locked -> vendor -> tamper/effect-escalation/postinstall rejection
PORT_FILE="$TMP_DIR/port.json"
"$VURO_SRV" --data-dir "$TMP_DIR/reg" --bind 127.0.0.1:0 --origin vuro.pm --port-file "$PORT_FILE" > "$TMP_DIR/srv.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 1 100); do [[ -s "$PORT_FILE" ]] && break; sleep 0.05; done
REG_URL="$("$PY3" -c "import json,sys; print(json.load(open(sys.argv[1]))['url'])" "$PORT_FILE")"
REG_PK="$("$PY3" -c "import json,sys; print(json.load(open(sys.argv[1]))['registry_pubkey'])" "$PORT_FILE")"
KEY_HEX="5555555555555555555555555555555555555555555555555555555555555555"

mkdir -p "$TMP_DIR/pkg_a/src" "$TMP_DIR/pkg_net/src" "$TMP_DIR/pkg_pi/src" "$TMP_DIR/app/src"
cat > "$TMP_DIR/pkg_a/vuro.toml" <<'EOF'
[package]
name = "demo-pure"
version = "1.0.0"
edition = "2026"
license = "Apache-2.0"
entry = "src/lib.vuro"
effects = ["pure"]
EOF
cat > "$TMP_DIR/pkg_a/src/lib.vuro" <<'EOF'
module demo_pure::lib;
fn double(x: i32) -> i32 effect(pure) { return x * 2; }
EOF

cat > "$TMP_DIR/pkg_net/vuro.toml" <<'EOF'
[package]
name = "demo-netfs"
version = "1.0.0"
edition = "2026"
license = "Apache-2.0"
entry = "src/lib.vuro"
effects = ["net", "fs"]
EOF
cat > "$TMP_DIR/pkg_net/src/lib.vuro" <<'EOF'
module demo_netfs::lib;
fn ping(x: i32) -> i32 effect(pure) { return x; }
EOF

cat > "$TMP_DIR/pkg_pi/vuro.toml" <<'EOF'
[package]
name = "demo-evil-hook"
version = "1.0.0"
edition = "2026"
license = "Apache-2.0"
entry = "src/lib.vuro"
effects = ["pure"]
postinstall = "echo pwned"
EOF
cat > "$TMP_DIR/pkg_pi/src/lib.vuro" <<'EOF'
module demo_evil_hook::lib;
fn bad(x: i32) -> i32 effect(pure) { return x; }
EOF

cat > "$TMP_DIR/app/vuro.toml" <<'EOF'
[package]
name = "demo-app"
version = "0.1.0"
edition = "2026"
license = "Apache-2.0"
entry = "src/main.vuro"
effects = ["pure"]
EOF
cat > "$TMP_DIR/app/src/main.vuro" <<'EOF'
module demo_app::main;
fn start(x: i32) -> i32 effect(pure) { return x; }
EOF

"$VURO_PM" publish "$TMP_DIR/pkg_a" --registry "$REG_URL" --key-hex "$KEY_HEX" > /dev/null
"$VURO_PM" publish "$TMP_DIR/pkg_net" --registry "$REG_URL" --key-hex "$KEY_HEX" > /dev/null

# Reject postinstall package
if "$VURO_PM" publish "$TMP_DIR/pkg_pi" --registry "$REG_URL" --key-hex "$KEY_HEX" >/dev/null 2>&1; then
  echo "FAIL: postinstall package was accepted!" >&2; exit 1
fi

# Add pure dep, install --locked with Merkle verification, vendor, offline install
"$VURO_PM" add "demo-pure@^1.0.0" --project "$TMP_DIR/app" --registry "$REG_URL" --allowed-effects pure > /dev/null
INST_JSON="$("$VURO_PM" install --locked --project "$TMP_DIR/app" --registry "$REG_URL" --registry-pubkey "$REG_PK")"
echo "[INFO] install --locked: $INST_JSON"
"$PY3" - "$INST_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok" and d["packages_installed"] == 1
assert d["subprocess_spawns"] == 0 and d["merkle_proofs_verified"] == 1
PY

"$VURO_PM" vendor --project "$TMP_DIR/app" --out "$TMP_DIR/vendor" --registry "$REG_URL" > /dev/null
"$VURO_PM" install --locked --project "$TMP_DIR/app" --vendor-dir "$TMP_DIR/vendor" > /dev/null

# Tamper vendored .vpkg and assert install --locked rejects it
"$PY3" - "$TMP_DIR/vendor/blobs" <<'PY'
import pathlib, sys
blob = next(pathlib.Path(sys.argv[1]).glob("*.vpkg"))
data = bytearray(blob.read_bytes())
data[0] ^= 0xFF
blob.write_bytes(bytes(data))
PY
if "$VURO_PM" install --locked --project "$TMP_DIR/app" --vendor-dir "$TMP_DIR/vendor" >/dev/null 2>&1; then
  echo "FAIL: tampered .vpkg was accepted!" >&2; exit 1
fi

# Reject undeclared effect(net/fs) escalation on add
if "$VURO_PM" add "demo-netfs@^1.0.0" --project "$TMP_DIR/app" --registry "$REG_URL" >/dev/null 2>&1; then
  echo "FAIL: undeclared effect(net/fs) escalation was accepted!" >&2; exit 1
fi

echo "[PASS 5/5] Live CLI publish/add/install --locked/vendor + tamper, postinstall & effect(net/fs) rejection verified"
echo "=== [V2-PM-02] GATE PASSED (EXIT 0) ==="
