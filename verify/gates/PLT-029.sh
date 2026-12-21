#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/vuro_v15_codegen"
GATE_PATH="$REPO_ROOT/verify/gates/PLT-029.sh"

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
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required for Tier C2 C11 + N-API verification" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [PLT-029] Ring-0 Unified Two-Tier Codegen (Tier C1 Wasm32 + Tier C2 ISO C11/N-API v8 + Executable VRB2) Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | node $(node --version)"

# 1. File inventory, SPDX, zero proprietary/leaf refs, Ring-0 0-external-dep check & LOC < 4800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/layout.rs",
    crate_dir / "src/wasm32_emit.rs",
    crate_dir / "src/dts_emit.rs",
    crate_dir / "src/c11_emit.rs",
    crate_dir / "src/napi_link.rs",
    crate_dir / "src/vrb2.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/codegen_parity_tests.rs",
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
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    assert not leaf_pat.search(txt), f"DAG boundary violation in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_v15_codegen"
assert manifest["package"].get("license-file") == "../../LICENSE" or manifest["package"].get("license") == "Apache-2.0"
deps = manifest.get("dependencies", {})
expected_deps = {"vuro_v15_unified": "../vuro_v15_unified", "linear_contract_checker": "../linear_contract_checker"}
assert set(deps.keys()) == set(expected_deps.keys()), f"Ring-0 violation: found {deps}"
for k, expected_path in expected_deps.items():
    d = deps[k]
    assert isinstance(d, dict) and d.get("path") == expected_path and "version" not in d, f"invalid local path dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(manifest.get(sec, {})) == 0, f"Ring-0 violation: [{sec}] must be empty"

assert total_loc < 4800, f"total LOC budget exceeded: {total_loc} >= 4800"
assert non_empty_loc < 4800, f"non-empty LOC budget exceeded: {non_empty_loc} >= 4800"
print(f"[OK] Ring-0 (0 external deps), SPDX, zero proprietary refs & LOC budget passed: {total_loc} total / {non_empty_loc} non-empty (< 4800)")
PY

# 2. Zero-warning native ARM64 release test suite + CLI build + wasm32-unknown-unknown portability check
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-codegen
RUSTFLAGS="-D warnings" cargo check --manifest-path "$CRATE_DIR/Cargo.toml" --target wasm32-unknown-unknown --lib
echo "[OK] Native ARM64 release tests + CLI build + wasm32-unknown-unknown --lib check passed"

# 3. Live CLI end-to-end verification: Wasm32 (<=10KB, <50ms), VRB2 (\0asm + tamper), C11 (-O0/-O3), & Zero-node-gyp N-API v8
BIN="$CRATE_DIR/target/release/vuro-codegen"
SELFTEST_JSON="$("$BIN" --selftest)"
echo "[INFO] --selftest: $SELFTEST_JSON"

cat <<'VURO' > "$TMP_DIR/particles.vuro"
module gate::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
fn step_particles(inout ps: Table<Particle>, dt: f32) -> f32 effect(pure) {
    for i in 0..ps.len() {
        ps[i].pos.x += ps[i].vel.x * dt;
        ps.pos.y[i] = ps.pos.y[i] + ps.vel.y[i] * dt;
        ps[i].pos.z += ps[i].vel.z * dt;
    }
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass);
}
fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.0 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: 0.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.5 }, mass: 12.5 });
    let s = step_particles(ps, 0.5);
    let p0 = ps[0];
    return s + p0.pos.y;
}
VURO

cat <<'VURO' > "$TMP_DIR/scanner.vuro"
module gate::scanner;
struct ScanSummary { header_count: u32, body_offset: u32 }
@export(napi)
fn scan_headers(buf: Buffer<u8>) -> ScanSummary effect(pure) pre(buf.len() > 0u32) {
    let mut headers = 0u32;
    let mut body_off = buf.len();
    let mut i = 0u32;
    let mut has_colon = false;
    let mut line_len = 0u32;
    lease(buf) {
        while i < buf.len() {
            let b = buf[i];
            if b == b':' { has_colon = true; }
            if b == b'\r' && i + 1u32 < buf.len() && buf[i + 1u32] == b'\n' {
                if line_len == 0u32 { body_off = i + 2u32; return ScanSummary { header_count: headers, body_offset: body_off }; }
                if has_colon { headers += 1u32; }
                has_colon = false; line_len = 0u32; i += 2u32;
            } else { line_len += 1u32; i += 1u32; }
        }
    }
    return ScanSummary { header_count: headers, body_offset: body_off };
}
@export(napi)
fn fnv1a_u32(buf: Buffer<u8>) -> u32 effect(pure) {
    let mut h = 2166136261u32;
    for i in 0..buf.len() { h = (h ^ u32(buf[i])) * 16777619u32; }
    return h;
}
VURO

WASM_JSON="$("$BIN" --emit-wasm "$TMP_DIR/particles.vuro" "$TMP_DIR/particles.wasm" --dts "$TMP_DIR/particles.d.ts" --vrb "$TMP_DIR/particles.vrb")"
VRB_JSON="$("$BIN" --verify-vrb "$TMP_DIR/particles.vrb" --extract-wasm "$TMP_DIR/particles_vrb.wasm")"
O0_JSON="$("$BIN" --build-native "$TMP_DIR/particles.vuro" "$TMP_DIR/particles_o0" --opt O0 --entry run_sim)"
O3_JSON="$("$BIN" --build-native "$TMP_DIR/particles.vuro" "$TMP_DIR/particles_o3" --opt O3 --entry run_sim)"
NAPI_WASM_JSON="$("$BIN" --emit-wasm "$TMP_DIR/scanner.vuro" "$TMP_DIR/scanner.wasm")"
NAPI_JSON="$("$BIN" --build-napi "$TMP_DIR/scanner.vuro" "$TMP_DIR/scanner.node" --dts "$TMP_DIR/scanner.d.ts")"

# Verify tampered VRB2 is rejected
cp "$TMP_DIR/particles.vrb" "$TMP_DIR/tampered.vrb"
"$PY3" - "$TMP_DIR/tampered.vrb" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
b = bytearray(p.read_bytes())
b[-1] ^= 0x01
p.write_bytes(b)
PY
set +e
"$BIN" --verify-vrb "$TMP_DIR/tampered.vrb" >/dev/null 2>&1
TAMPER_RC=$?
set -e
[[ "$TAMPER_RC" -ne 0 ]] || { echo "FAIL: tampered VRB2 was not rejected" >&2; exit 1; }

# Execute native C11 -O0 & -O3, Wasm32 + VRB2 unpacked Wasm in Node.js, and N-API .node LIVE in Node.js!
NAT_O0="$("$TMP_DIR/particles_o0")"
NAT_O3="$("$TMP_DIR/particles_o3")"
cat <<'JS' > "$TMP_DIR/verify.js"
const fs = require("fs");
(async () => {
  const runF32 = async (p) => {
    const { instance } = await WebAssembly.instantiate(fs.readFileSync(p));
    const f = instance.exports.run_sim();
    const dv = new DataView(new ArrayBuffer(4)); dv.setFloat32(0, f, true);
    return f + " 0x" + dv.getUint32(0, true).toString(16).padStart(8, "0");
  };
  const wasmOut = await runF32(process.argv[2]);
  const vrbOut = await runF32(process.argv[3]);
  const msg = Buffer.from("From: a@b.c\r\nSubject: Hi\r\n\r\nBody!");
  const { instance: sc } = await WebAssembly.instantiate(fs.readFileSync(process.argv[4]));
  const ptr = sc.exports.vuro_alloc(msg.length);
  new Uint8Array(sc.exports.memory.buffer, ptr, msg.length).set(msg);
  const bhdr = sc.exports.vuro_buf_wrap(ptr, msg.length);
  const sptr = sc.exports.scan_headers(bhdr);
  const sdv = new DataView(sc.exports.memory.buffer);
  const wasmScan = { header_count: sdv.getUint32(sptr, true), body_offset: sdv.getUint32(sptr + 4, true), hash: sc.exports.fnv1a_u32(bhdr) >>> 0 };
  const addon = require(process.argv[5]);
  const napiScan = { ...addon.scan_headers(msg), hash: addon.fnv1a_u32(new Uint8Array(msg)) >>> 0 };
  console.log(JSON.stringify({ wasmOut, vrbOut, wasmScan, napiScan }));
})().catch((e) => { console.error(e); process.exit(1); });
JS
NODE_LIVE="$(node "$TMP_DIR/verify.js" "$TMP_DIR/particles.wasm" "$TMP_DIR/particles_vrb.wasm" "$TMP_DIR/scanner.wasm" "$TMP_DIR/scanner.node")"

"$PY3" - "$SELFTEST_JSON" "$WASM_JSON" "$VRB_JSON" "$O0_JSON" "$O3_JSON" "$NAPI_WASM_JSON" "$NAPI_JSON" "$NAT_O0" "$NAT_O3" "$NODE_LIVE" <<'PY'
import json, sys

st, wj, vj, o0j, o3j, nwj, nj = [json.loads(a) for a in sys.argv[1:8]]
nat_o0, nat_o3, live = sys.argv[8], sys.argv[9], json.loads(sys.argv[10])

assert st["status"] == "ok" and st["particle_wasm_bytes"] <= 10240 and st["wasm_emit_ms"] < 50.0
assert wj["wasm_bytes"] <= 10240 and wj["emit_ms"] < 50.0 and wj["elided_bounds"] >= 8
assert nwj["wasm_bytes"] <= 10240 and nwj["emit_ms"] < 50.0
assert vj["status"] == "ok" and vj["version"] == 2 and vj["wasm_bytes"] == wj["wasm_bytes"]
assert o0j["profile"] == "dev-O0" and o3j["profile"] == "release-O3"
assert nj["zero_node_gyp"] is True and nj["exports"] == 2

expected = "26.5 0x41d40000"
assert nat_o0 == expected and nat_o3 == expected, f"C11 mismatch: {nat_o0} / {nat_o3}"
assert live["wasmOut"] == expected and live["vrbOut"] == expected, f"Wasm/VRB2 mismatch: {live}"
assert live["wasmScan"] == live["napiScan"], f"Wasm vs N-API mismatch: {live}"
assert live["napiScan"]["header_count"] == 2 and live["napiScan"]["body_offset"] == 28

print(f"[OK] Live 5-way parity verified: particles.wasm={wj['wasm_bytes']}B ({wj['emit_ms']:.3f}ms), scanner.wasm={nwj['wasm_bytes']}B ({nwj['emit_ms']:.3f}ms), C11 -O0/-O3 == Wasm32 == VRB2 == N-API .node ({live['napiScan']})")
PY

echo "=== [PLT-029] PASS ==="
