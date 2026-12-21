#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-011 (Wave-3 Harvest #2): Perceus Escape/Dead-Column Elision,
# VirtualCage CoW Sub-Page Bucket Density (<=12KiB/app), and VUROSOA2 -> SPIR-V 1.6 Subgroup Batch Coalescer.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_rsn_types}"
mkdir -p "$CARGO_HOME"

echo "================================================================"
echo " VUR-Z-011 Gate: Wave-3 Vuro Compiler/Runtime Harvest Passes"
echo "================================================================"

echo "[1/5] Auditing SPDX headers, Ring-0 deps & LOC budget (<3400)..."
python3 - "$REPO_ROOT" << 'PY'
import pathlib, sys, tomllib

root = pathlib.Path(sys.argv[1])
owned = [
    root / "platform/vuro_v15_codegen/src/perceus_drop/escape_elision.rs",
    root / "platform/hardening/src/subpage_cage/density_opt.rs",
    root / "platform/vuro_spirv16/src/subgroup_coalesce.rs",
    root / "platform/vuroui_protocol/src/vurosoa2/batch_coalesce.rs",
    root / "verify/gates/VUR-Z-011.sh",
]
total_loc = 0
for fp in owned:
    lines = fp.read_text(encoding="utf-8").splitlines()
    assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    total_loc += len(lines)

for crate in ["platform/vuro_v15_codegen", "platform/hardening", "platform/vuro_spirv16", "platform/vuroui_protocol"]:
    m = tomllib.loads((root / crate / "Cargo.toml").read_text(encoding="utf-8"))
    for k, d in m.get("dependencies", {}).items():
        assert isinstance(d, dict) and "path" in d and "version" not in d, f"Ring-0 external dep {k} in {crate}: {d}"

assert 0 < total_loc < 3400, f"LOC budget invalid: {total_loc}"
print(f"[OK] Ring-0 (0 external deps), SPDX & LOC budget passed: {total_loc} LOC (< 3400)")
PY

echo "[2/5] Running VUR-Z-011 + regression tests in vuro_v15_codegen (Perceus escape elision + VUR-Z-004)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --release --offline perceus_drop

echo "[3/5] Running VUR-Z-011 + regression tests in hardening (CoW sub-page <=12KiB density + VUR-Z-006)..."
cargo test --manifest-path "$REPO_ROOT/platform/hardening/Cargo.toml" --release --offline subpage_cage

echo "[4/5] Running VUR-Z-011 + regression tests in vuro_spirv16 (live Khronos spirv-val subgroup coalescer + VUR-Z-008) & vuroui_protocol (VUR-Z-010)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_spirv16/Cargo.toml" --release --offline
cargo test --manifest-path "$REPO_ROOT/platform/vuroui_protocol/Cargo.toml" --release --offline vurosoa2

echo "[5/5] Validating Vuro blueprint stack & Gantt strict-budget via b3ehive..."
B3EHIVE="$HOME/Github/b3ehive/bin/b3ehive"
if [ -x "$B3EHIVE" ]; then
  (cd "$REPO_ROOT" && "$B3EHIVE" validate stack --repo-root . docs/blueprints/zroid_patch_stack.json --strict-budget)
  (cd "$REPO_ROOT" && "$B3EHIVE" gantt docs/blueprints/zroid_patch_stack.json --repo-root . --check)
fi

echo "VUR-Z-011 GATE PASS: Perceus escape elision + VirtualCage <=12KiB CoW buckets + SPIR-V 1.6 subgroup coalescer + VUROSOA2 batching GREEN."
