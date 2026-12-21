#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/vuro_cli_web_compiler"
GATE_PATH="$REPO_ROOT/verify/gates/PLT-032.sh"

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >=3.11 with tomllib required" >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "FAIL: node required for live Wasm32 + N-API verification" >&2; exit 1; }
command -v gzip >/dev/null 2>&1 || { echo "FAIL: gzip required for <1.5 MiB browser wasm size gate" >&2; exit 1; }
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required for Tier C2 C11/native/N-API verification" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [PLT-032] Unified Ring-0 vuro CLI (<8 MiB) & Real <1.5 MiB Gzipped wasm32-unknown-unknown Browser Compiler Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | node $(node --version)"

# 1. File inventory, SPDX, zero proprietary/leaf refs, Ring-0 0-external-dep check & LOC < 3600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import json, pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/fmt.rs",
    crate_dir / "src/pipeline.rs",
    crate_dir / "src/wasm_abi.rs",
    crate_dir / "src/main.rs",
    crate_dir / "js/vuro_web_compiler.mjs",
    crate_dir / "js/verify_web_compiler.mjs",
    crate_dir / "dist/install.sh",
    crate_dir / "dist/vuro.rb",
    crate_dir / "dist/npm/package.json",
    crate_dir / "dist/npm/bin/vuro.mjs",
    crate_dir / "tests/cli_web_compiler_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

leaf_pat = re.compile(bytes.fromhex("746172676574732f").decode())
forbidden_hex = (
    "7675726f6d6174", "766d6174", "7a656e6d61696c", "7a6d61696c",
    "636f6d70617470616e65", "6d61696c6465636b", "69666362726f6b6572",
    "7a656e6b69742d6c616273", "6c6963656e73657265662d7a656e6b6974", "6c6962636566",
)
prop_pat = re.compile("|".join(re.escape(bytes.fromhex(h).decode()) for h in forbidden_hex), re.IGNORECASE)

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

total_loc, non_empty_loc = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty_loc += sum(1 for l in lines if l.strip())
    if fp.suffix in (".rs", ".mjs", ".rb"):
        assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    assert not leaf_pat.search(txt), f"DAG boundary violation in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_cli_web_compiler"
assert manifest["package"].get("license-file") == "../../LICENSE" or manifest["package"].get("license") == "Apache-2.0"
deps = manifest.get("dependencies", {})
expected_deps = {
    "vuro_v15_unified": "../vuro_v15_unified",
    "linear_contract_checker": "../linear_contract_checker",
    "vuro_v15_codegen": "../vuro_v15_codegen",
    "wgsl_backend": "../wgsl_backend",
    "vuro_web_ir": "../vuro_web_ir",
    "vuro_wasm_simd_opt": "../vuro_wasm_simd_opt",
    "glsl300_backend": "../glsl300_backend",
}
assert set(deps.keys()) == set(expected_deps.keys()), f"Ring-0 violation: found {deps}"
for k, expected_path in expected_deps.items():
    d = deps[k]
    assert isinstance(d, dict) and d.get("path") == expected_path and "version" not in d, f"invalid local dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(manifest.get(sec, {})) == 0, f"Ring-0 violation: [{sec}] must be empty"

pkg_json = json.loads((crate_dir / "dist/npm/package.json").read_text(encoding="utf-8"))
assert pkg_json["name"] == "@vurolang/cli" and pkg_json["license"] in ("Apache-2.0", "SEE LICENSE IN LICENSE")
assert len(pkg_json.get("dependencies", {})) == 0, "npm launcher must have 0 runtime deps"

assert total_loc < 3600, f"total LOC budget exceeded: {total_loc} >= 3600"
assert non_empty_loc < 3600, f"non-empty LOC budget exceeded: {non_empty_loc} >= 3600"
print(f"[OK] Ring-0 (0 external deps), SPDX, zero proprietary refs & LOC budget passed: {total_loc} total / {non_empty_loc} non-empty (< 3600)")
PY

# 2. Zero-warning Rust integration test suite + stripped release CLI + real wasm32-unknown-unknown browser compiler
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --target wasm32-unknown-unknown --lib
echo "[OK] Zero-warning tests, stripped release vuro CLI, and wasm32-unknown-unknown browser compiler built"

# 3. Verify native CLI binary size (< 8 MiB) & real browser compiler Wasm size (> 20 KiB raw, < 1.5 MiB gzipped)
VURO_BIN="$CRATE_DIR/target/release/vuro"
WEB_WASM="$CRATE_DIR/target/wasm32-unknown-unknown/release/vuro_web_compiler.wasm"
[[ -x "$VURO_BIN" ]] || { echo "FAIL: missing $VURO_BIN" >&2; exit 1; }
[[ -f "$WEB_WASM" ]] || { echo "FAIL: missing $WEB_WASM" >&2; exit 1; }

CLI_BYTES="$(wc -c < "$VURO_BIN" | tr -d ' ')"
WASM_RAW_BYTES="$(wc -c < "$WEB_WASM" | tr -d ' ')"
gzip -9 -c "$WEB_WASM" > "$TMP_DIR/vuro_web_compiler.wasm.gz"
WASM_GZ_BYTES="$(wc -c < "$TMP_DIR/vuro_web_compiler.wasm.gz" | tr -d ' ')"

"$PY3" - "$CLI_BYTES" "$WASM_RAW_BYTES" "$WASM_GZ_BYTES" <<'PY'
import sys
cli_b, raw_b, gz_b = map(int, sys.argv[1:4])
assert cli_b < 8 * 1024 * 1024, f"native vuro CLI exceeded 8 MiB: {cli_b}"
assert raw_b > 20 * 1024, f"vuro_web_compiler.wasm looks like a stub ({raw_b} bytes <= 20 KiB)"
assert gz_b < 1536 * 1024, f"vuro_web_compiler.wasm.gz exceeded 1.5 MiB: {gz_b}"
print(f"[OK] Size budgets crushed: native CLI = {cli_b:,} B ({cli_b/1024:.1f} KiB / {cli_b/1048576:.2f} MiB < 8 MiB) | "
      f"vuro_web_compiler.wasm = {raw_b:,} B raw ({raw_b/1024:.1f} KiB) / {gz_b:,} B gzip-9 ({gz_b/1024:.1f} KiB < 1536 KiB)")
PY

# 4. Live Native `vuro` CLI end-to-end verification (check, verify-ir, run ref/c11/wasm, build all targets, fmt)
"$VURO_BIN" version
"$VURO_BIN" --help >/dev/null

cat <<'VURO' > "$TMP_DIR/particles_shader.vuro"
module gate::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
@shader(workgroup = 64)
fn integrate_particles(inout ps: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {
    for i in 0..ps.len() {
        ps.pos.x[i] = ps.pos.x[i] + ps.vel.x[i] * dt;
        ps[i].pos.y += ps[i].vel.y * dt;
        ps.pos.z[i] = ps.pos.z[i] + ps.vel.z[i] * dt;
        ps.vel.z[i] = ps.vel.z[i] * damping;
    }
}
fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.5 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: -1.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.25 }, mass: 12.5 });
    integrate_particles(ps, 0.5, 0.9);
    let p0 = ps[0];
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass) + p0.pos.y + ps[1].vel.z;
}
VURO

cat <<'VURO' > "$TMP_DIR/hero5_oob.vuro"
module gate::hero5_oob;
fn bad(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..len { acc += s[i + 1]; }
    return acc;
}
VURO

cat <<'VURO' > "$TMP_DIR/scanner_napi.vuro"
module gate::scanner;
@export(napi)
fn fnv1a_u32(buf: Buffer<u8>) -> u32 effect(pure) {
    let mut h = 2166136261u32;
    for i in 0..buf.len() { h = (h ^ u32(buf[i])) * 16777619u32; }
    return h;
}
VURO

# 4a. vuro check + vuro verify-ir (positive & Hero 5 negative)
"$VURO_BIN" check "$TMP_DIR/particles_shader.vuro"
"$VURO_BIN" check --json "$TMP_DIR/particles_shader.vuro" | grep -q '"status":"ok"'
"$VURO_BIN" verify-ir --json "$TMP_DIR/particles_shader.vuro" | grep -q '"anti_cartesian_verified":true'

set +e
BAD_JSON="$("$VURO_BIN" check --json "$TMP_DIR/hero5_oob.vuro")"
BAD_RC=$?
set -e
[[ "$BAD_RC" -ne 0 ]] || { echo "FAIL: hero5_oob should fail vuro check" >&2; exit 1; }
echo "$BAD_JSON" | grep -q 'E_BOUNDS_PROVEN_OOB'
echo "$BAD_JSON" | grep -q 'fix_hint'

# 4b. vuro run parity across RefEval == C11 == Wasm32
RUN_REF="$("$VURO_BIN" run "$TMP_DIR/particles_shader.vuro" --fn run_sim --backend ref)"
RUN_C11="$("$VURO_BIN" run "$TMP_DIR/particles_shader.vuro" --fn run_sim --backend c11)"
RUN_WASM="$("$VURO_BIN" run "$TMP_DIR/particles_shader.vuro" --fn run_sim --backend wasm)"
REF_BITS="$(echo "$RUN_REF" | awk '{print $NF}')"
C11_BITS="$(echo "$RUN_C11" | awk '{print $NF}')"
WASM_BITS="$(echo "$RUN_WASM" | awk '{print $NF}')"
[[ "$REF_BITS" == "$C11_BITS" && "$REF_BITS" == "$WASM_BITS" ]] || {
  echo "FAIL: bit mismatch RefEval($RUN_REF) vs C11($RUN_C11) vs Wasm($RUN_WASM)" >&2; exit 1;
}
echo "[OK] vuro run bit-exact 3-way parity: RefEval == C11 == Wasm32 ($REF_BITS)"

# 4c. vuro build across all 6 targets (wasm, c11, native, napi, wgsl, vrb) + VRB2 tamper rejection
"$VURO_BIN" build "$TMP_DIR/particles_shader.vuro" --target wasm --verify-ir -o "$TMP_DIR/out.wasm" --dts "$TMP_DIR/out.d.ts" --vrb "$TMP_DIR/out.vrb"
"$VURO_BIN" build "$TMP_DIR/particles_shader.vuro" --target c11 -o "$TMP_DIR/out.c"
"$VURO_BIN" build "$TMP_DIR/particles_shader.vuro" --target native --opt O3 --fn run_sim -o "$TMP_DIR/out_native"
"$VURO_BIN" build "$TMP_DIR/particles_shader.vuro" --target wgsl -o "$TMP_DIR/out.wgsl" --manifest "$TMP_DIR/out_wgsl.json"
"$VURO_BIN" build "$TMP_DIR/particles_shader.vuro" --target vrb -o "$TMP_DIR/out_direct.vrb"
"$VURO_BIN" build "$TMP_DIR/scanner_napi.vuro" --target napi -o "$TMP_DIR/scanner.node" --dts "$TMP_DIR/scanner.d.ts"

NAT_OUT="$("$TMP_DIR/out_native")"
[[ "$(echo "$NAT_OUT" | awk '{print $NF}')" == "$REF_BITS" ]] || { echo "FAIL: native bin mismatch: $NAT_OUT" >&2; exit 1; }
"$VURO_BIN" verify-vrb "$TMP_DIR/out_direct.vrb" --extract-wasm "$TMP_DIR/extracted.wasm"
cmp -s "$TMP_DIR/out.wasm" "$TMP_DIR/extracted.wasm"

cp "$TMP_DIR/out_direct.vrb" "$TMP_DIR/tampered.vrb"
"$PY3" - "$TMP_DIR/tampered.vrb" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1]); b = bytearray(p.read_bytes()); b[-1] ^= 0x01; p.write_bytes(b)
PY
set +e
"$VURO_BIN" verify-vrb "$TMP_DIR/tampered.vrb" >/dev/null 2>&1
VRB_TAMPER_RC=$?
set -e
[[ "$VRB_TAMPER_RC" -ne 0 ]] || { echo "FAIL: tampered VRB2 was not rejected" >&2; exit 1; }

# Verify N-API .node addon loads and executes live in Node.js
node -e 'const a = require(process.argv[1]); const h = a.fnv1a_u32(Buffer.from("vuro")); if (typeof h !== "number" || h === 0) process.exit(1); console.log("[OK] Live N-API .node execution: fnv1a_u32(\"vuro\") =", h >>> 0);' "$TMP_DIR/scanner.node"

# 4d. vuro fmt --check (fail -> format -> pass -> identical execution)
cp "$TMP_DIR/particles_shader.vuro" "$TMP_DIR/unfmt.vuro"
set +e
"$VURO_BIN" fmt --check "$TMP_DIR/unfmt.vuro" >/dev/null 2>&1
FMT_PRE_RC=$?
set -e
[[ "$FMT_PRE_RC" -ne 0 ]] || { echo "FAIL: unformatted file should fail vuro fmt --check" >&2; exit 1; }
"$VURO_BIN" fmt "$TMP_DIR/unfmt.vuro"
"$VURO_BIN" fmt --check "$TMP_DIR/unfmt.vuro"
FMT_RUN="$("$VURO_BIN" run "$TMP_DIR/unfmt.vuro" --fn run_sim --backend ref)"
[[ "$(echo "$FMT_RUN" | awk '{print $NF}')" == "$REF_BITS" ]] || { echo "FAIL: formatted output changed semantics" >&2; exit 1; }
echo "[OK] vuro fmt canonical formatting & semantic preservation verified"

# 5. Live Node.js self-hosting verification of REAL vuro_web_compiler.wasm
WEB_RECEIPT="$(node "$CRATE_DIR/js/verify_web_compiler.mjs" "$WEB_WASM" "$REF_BITS")"
echo "[OK] Live vuro_web_compiler.wasm receipt: $WEB_RECEIPT"

# 6. Live 1-Command Distribution template checks (install.sh SHA-256 + tamper rejection, vuro.rb, npx launcher)
sh -n "$CRATE_DIR/dist/install.sh"
mkdir -p "$TMP_DIR/pkg" "$TMP_DIR/installed_bin"
cp "$VURO_BIN" "$TMP_DIR/pkg/vuro"
tar -czf "$TMP_DIR/vuro-v1.5.0-local.tar.gz" -C "$TMP_DIR/pkg" vuro
(cd "$TMP_DIR" && shasum -a 256 vuro-v1.5.0-local.tar.gz > SHA256SUMS)
sh "$CRATE_DIR/dist/install.sh" --install-local "$TMP_DIR/vuro-v1.5.0-local.tar.gz" "$TMP_DIR/SHA256SUMS" --dest "$TMP_DIR/installed_bin"

echo "0000000000000000000000000000000000000000000000000000000000000000  vuro-v1.5.0-local.tar.gz" > "$TMP_DIR/BAD_SUMS"
set +e
sh "$CRATE_DIR/dist/install.sh" --install-local "$TMP_DIR/vuro-v1.5.0-local.tar.gz" "$TMP_DIR/BAD_SUMS" --dest "$TMP_DIR/installed_bad" >/dev/null 2>&1
INST_TAMPER_RC=$?
set -e
[[ "$INST_TAMPER_RC" -ne 0 ]] || { echo "FAIL: install.sh accepted tampered SHA256SUMS" >&2; exit 1; }

if command -v ruby >/dev/null 2>&1; then
  ruby -c "$CRATE_DIR/dist/vuro.rb" >/dev/null
fi
VURO_BIN="$VURO_BIN" node "$CRATE_DIR/dist/npm/bin/vuro.mjs" version | grep -q "vuro 1.6.0"
echo "[OK] Distribution templates (install.sh SHA-256 + tamper, vuro.rb, npx @vurolang/cli launcher) verified"

echo "=== [PLT-032] ALL CHECKS PASSED ==="
