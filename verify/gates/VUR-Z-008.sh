#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-008: Direct Vulkan SPIR-V 1.6 Binary Shader Emitter
# (Vertex, Fragment, GLCompute, VUROSOA2 64B std430, Rounded-Rect UI SDF, GroupNonUniform Subgroups)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"

CRATE_DIR="$REPO_ROOT/platform/vuro_spirv16"
MANIFEST="$CRATE_DIR/Cargo.toml"

echo "================================================================"
echo " VUR-Z-008 Gate: Direct Vulkan SPIR-V 1.6 Binary Shader Emitter"
echo "================================================================"

echo "[1/5] Auditing Ring-0 zero-external-crate, SPDX headers & LOC budget (<4500)..."
python3 - "$CRATE_DIR" << 'PY'
import pathlib, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
total_loc = 0
non_empty = 0
for fp in sorted(crate_dir.rglob("*.rs")):
    if "target" in fp.parts:
        continue
    lines = fp.read_text(encoding="utf-8").splitlines()
    assert lines and "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())

m = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert m["package"]["name"] == "vuro_spirv16"
deps = m.get("dependencies", {})
expected = {
    "vuro_v15_unified": "../vuro_v15_unified",
    "linear_contract_checker": "../linear_contract_checker",
}
assert set(deps.keys()) == set(expected.keys()), f"Ring-0 violation: {deps}"
for k, ep in expected.items():
    d = deps[k]
    assert isinstance(d, dict) and d.get("path") == ep and "version" not in d, f"bad dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(m.get(sec, {})) == 0, f"Ring-0 violation: [{sec}] must be empty"
assert total_loc < 4500, f"LOC budget exceeded: {total_loc} >= 4500"
print(f"[OK] Ring-0 (0 external deps), SPDX & LOC passed: {total_loc} total / {non_empty} non-empty (< 4500)")
PY

echo "[2/5] Running vuro_spirv16 unit & Khronos spirv-val integration tests..."
cargo test --manifest-path "$MANIFEST" --release --offline

echo "[3/5] Building release CLI vuro-spirv16-emit & emitting full SPIR-V 1.6 suite..."
cargo build --manifest-path "$MANIFEST" --release --offline --bin vuro-spirv16-emit
BIN="$CRATE_DIR/target/release/vuro-spirv16-emit"
test -x "$BIN"

OUT_DIR="$(mktemp -d /tmp/vuro_spirv16_gate.XXXXXX)"
trap 'rm -rf "$OUT_DIR"' EXIT
"$BIN" --emit-suite "$OUT_DIR" --validate

echo "[4/5] Verifying every emitted .spv with unmodified /usr/bin/spirv-val --target-env vulkan1.3 & spirv-dis..."
SPIRV_VAL="/usr/bin/spirv-val"
SPIRV_DIS="/usr/bin/spirv-dis"
test -x "$SPIRV_VAL"
test -x "$SPIRV_DIS"

SPV_COUNT=0
for spv in "$OUT_DIR"/*.spv; do
    SPV_COUNT=$((SPV_COUNT + 1))
    "$SPIRV_VAL" --target-env vulkan1.3 "$spv"
    python3 - "$spv" << 'PY'
import struct, sys
data = open(sys.argv[1], "rb").read()
assert len(data) >= 20 and len(data) % 4 == 0
magic, ver, _gen, bound, schema = struct.unpack_from("<5I", data, 0)
assert magic == 0x07230203, f"bad magic {magic:#x}"
assert ver == 0x00010600, f"bad version {ver:#x} (expected SPIR-V 1.6)"
assert bound >= 2 and schema == 0
PY
done
test "$SPV_COUNT" -ge 8

# Disassembly semantic spot-checks (proving real instructions, zero empty stubs)
check_dis() {
    local spv="$1"
    local pat="$2"
    local dis
    dis="$("$SPIRV_DIS" "$spv")"
    grep -Fq "$pat" <<<"$dis" || { echo "FAIL: $spv missing $pat"; exit 1; }
}
check_dis "$OUT_DIR/vs_vurosoa2_ui.spv" "OpEntryPoint Vertex"
check_dis "$OUT_DIR/vs_vurosoa2_ui.spv" "ArrayStride 64"
check_dis "$OUT_DIR/vs_vurosoa2_ui.spv" "PushConstant"
check_dis "$OUT_DIR/fs_textured_alpha.spv" "OpImageSampleImplicitLod"
check_dis "$OUT_DIR/fs_rounded_rect_sdf.spv" "SmoothStep"
check_dis "$OUT_DIR/fs_rounded_rect_sdf.spv" "OpImageSampleImplicitLod"
check_dis "$OUT_DIR/cs_vurosoa2_cull.spv" "OpAtomicIAdd"
check_dis "$OUT_DIR/cs_vurosoa2_cull.spv" "ArrayStride 64"
check_dis "$OUT_DIR/cs_subgroup_reduce_sum_f32.spv" "OpGroupNonUniformFAdd"
check_dis "$OUT_DIR/cs_subgroup_reduce_max_f32.spv" "OpGroupNonUniformFMax"
check_dis "$OUT_DIR/cs_subgroup_reduce_sum_i32.spv" "OpGroupNonUniformIAdd"
check_dis "$OUT_DIR/vuro_hir_particles.spv" "OpEntryPoint GLCompute"
echo "[OK] $SPV_COUNT/$SPV_COUNT SPIR-V 1.6 binaries passed spirv-val (--target-env vulkan1.3) & spirv-dis instruction checks!"

echo "[5/5] Running Vuro upstream regression checks (vuro_v15_unified & wgsl_backend)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --release --offline
cargo test --manifest-path "$REPO_ROOT/platform/wgsl_backend/Cargo.toml" --release --offline

echo "VUR-Z-008 GATE PASS: direct SPIR-V 1.6 emitter + spirv-val vulkan1.3 + upstream non-regression 100% GREEN."
