#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/wgsl_backend"
GATE_PATH="$REPO_ROOT/verify/gates/PLT-033.sh"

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

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [PLT-033] Ring-0 Pure-Rust General VuroHIR -> WebGPU WGSL Backend Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version)"

# 1. File inventory, SPDX, Ring-0 deps, zero proprietary/leaf/template refs, LOC < 3600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/emit_wgsl.rs",
    crate_dir / "src/validator.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/wgsl_backend_tests.rs",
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

template_hex = (
    "46757365645374656e63696c56536561726368",
    "426c6f636b5061727469616c526564756365",
    "5737526573756c74",
    "5737506172616d73",
    "77375f706172616d73",
    "656d69745f66757365645f7374656e63696c",
    "656d69745f626c6f636b5f726564756365",
)
tmpl_pat = re.compile("|".join(re.escape(bytes.fromhex(h).decode()) for h in template_hex))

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
    tm = tmpl_pat.search(txt)
    assert not tm, f"hardcoded benchmark template violation in {fp}: {tm.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "wgsl_backend"
assert manifest["package"].get("license-file") == "../../LICENSE" or manifest["package"].get("license") == "Apache-2.0"
deps = manifest.get("dependencies", {})
expected_deps = {
    "vuro_v15_unified": "../vuro_v15_unified",
    "linear_contract_checker": "../linear_contract_checker",
}
assert set(deps.keys()) == set(expected_deps.keys()), f"Ring-0 violation: unexpected deps {deps}"
for k, exp_path in expected_deps.items():
    d = deps[k]
    assert isinstance(d, dict) and d.get("path") == exp_path and "version" not in d, f"invalid local dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(manifest.get(sec, {})) == 0, f"Ring-0 violation: [{sec}] must be empty, found {manifest.get(sec)}"

assert total_loc < 3600, f"total LOC budget exceeded: {total_loc} >= 3600"
assert non_empty_loc < 3600, f"non-empty LOC budget exceeded: {non_empty_loc} >= 3600"
print(f"[OK] Ring-0 (0 external deps), SPDX, zero proprietary/template tokens & LOC passed: {total_loc} total / {non_empty_loc} non-empty (< 3600)")
PY

# 2. Zero-warning native ARM64 release test suite + CLI build + wasm32-unknown-unknown portability check
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-wgsl-emit
RUSTFLAGS="-D warnings" cargo check --manifest-path "$CRATE_DIR/Cargo.toml" --target wasm32-unknown-unknown --lib
echo "[OK] Native ARM64 release tests + CLI build + wasm32-unknown-unknown lib check passed"

# 3. Live CLI selftest, sample WGSL emission (< 50 ms), and negative diagnostics verification
BIN="$CRATE_DIR/target/release/vuro-wgsl-emit"
SELFTEST_JSON="$("$BIN" --selftest)"
echo "[INFO] --selftest: $SELFTEST_JSON"

cat <<'VURO' > "$TMP_DIR/particles.vuro"
module gate::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
@shader(workgroup = 64)
fn step_particles(inout ps: Table<Particle>, dt: f32) -> void effect(pure) {
    for i in 0..ps.len() {
        ps.pos.x[i] = ps.pos.x[i] + ps.vel.x[i] * dt;
        ps.pos.y[i] = ps.pos.y[i] + ps.vel.y[i] * dt;
        ps.pos.z[i] = ps.pos.z[i] + ps.vel.z[i] * dt;
    }
}
VURO

cat <<'VURO' > "$TMP_DIR/reduce_max.vuro"
module gate::reduce;
@shader(workgroup = 64)
fn max_signal(xs: Slice<i32>) -> i32 effect(pure) {
    return reduce_max(xs);
}
VURO

cat <<'VURO' > "$TMP_DIR/bad_f64.vuro"
module gate::bad_f64;
@shader(workgroup = 64)
fn k(inout xs: Slice<f64>) -> void effect(pure) {
    for i in 0..xs.len() { xs[i] = xs[i] + 1.0; }
}
VURO

cat <<'VURO' > "$TMP_DIR/bad_io.vuro"
module gate::bad_io;
@shader(workgroup = 64)
fn k(inout xs: Slice<f32>) -> void effect(io) {
    for i in 0..xs.len() { xs[i] = 0.0f32; }
}
VURO

PART_WGSL="$("$BIN" --emit "$TMP_DIR/particles.vuro")"
PART_JSON="$("$BIN" --manifest "$TMP_DIR/particles.vuro")"
RED_WGSL="$("$BIN" --emit "$TMP_DIR/reduce_max.vuro")"
RED_JSON="$("$BIN" --manifest "$TMP_DIR/reduce_max.vuro")"

set +e
F64_JSON="$("$BIN" --manifest "$TMP_DIR/bad_f64.vuro")"; F64_RC=$?
IO_JSON="$("$BIN" --manifest "$TMP_DIR/bad_io.vuro")"; IO_RC=$?
set -e
[[ "$F64_RC" -eq 1 && "$IO_RC" -eq 1 ]] || {
  echo "FAIL: expected exit code 1 on f64/io shader violations, got ($F64_RC, $IO_RC)" >&2
  exit 1
}

"$PY3" - "$SELFTEST_JSON" "$PART_JSON" "$RED_JSON" "$F64_JSON" "$IO_JSON" <<'PY'
import json, sys

st, part, red, f64, io = [json.loads(a) for a in sys.argv[1:6]]
assert st["status"] == "ok" and st["emit_us"] < 50_000 and st["abs_diff"] < 1e-3 and st["barriers_executed"] == 28
assert part["emit_us"] < 50_000 and part["workgroup_size"] == 64 and len(part["bindings"]) == 8
assert red["emit_us"] < 50_000 and red["entry_points"][0]["uses_workgroup_barrier"] is True
assert f64["status"] == "error" and any(e["code"] == "E_WGSL_UNSUPPORTED_F64" and "Use f32 inside @shader kernels for universal WebGPU compatibility" in e["fix_hint"] for e in f64["errors"])
assert io["status"] == "error" and any(e["code"] == "E_SHADER_FORBIDDEN_EFFECT" and e["fix_hint"] for e in io["errors"])
print(f"[OK] Live CLI verified: emit latency particles={part['emit_us']} us, reduce_max={red['emit_us']} us, selftest={st['emit_us']} us (all << 50,000 us)")
PY

echo "--- Sample Emitted WGSL (Auto-SoA 7-column Particle Integrator) ---"
printf '%s\n' "$PART_WGSL"
echo "--- Sample Emitted WGSL (Workgroup Tree Reduction: reduce_max<i32>) ---"
printf '%s\n' "$RED_WGSL"
echo "=== [PLT-033] PASS ==="
