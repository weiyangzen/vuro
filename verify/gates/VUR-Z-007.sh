#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-007: Reconciled Multi-ISA 112B VRB2 + 148B 32-Cap VEAT Packer
# & Pooled 4..256 MiB zbus Hostcall ABI.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"

SUB_DIR="$REPO_ROOT/platform/vuro_v15_codegen/src/vrb2_veat"
MANIFEST="$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml"

echo "================================================================"
echo " VUR-Z-007 Gate: 112B VRB2 + 148B 32-Cap VEAT & Pooled zbus ABI"
echo "================================================================"

echo "[1/3] Auditing Ring-0 local-only deps, SPDX headers & LOC budget (<3000)..."
python3 - "$REPO_ROOT/platform/vuro_v15_codegen" "$SUB_DIR" << 'PY'
import pathlib, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
sub_dir = pathlib.Path(sys.argv[2])
total_loc = 0
for fp in sorted(sub_dir.rglob("*.rs")):
    lines = fp.read_text(encoding="utf-8").splitlines()
    assert lines and "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    total_loc += len(lines)

m = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
for k, d in m.get("dependencies", {}).items():
    assert isinstance(d, dict) and "path" in d and "version" not in d, f"Ring-0 external dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(m.get(sec, {})) == 0, f"Ring-0 violation: [{sec}]={m.get(sec)}"
assert 0 < total_loc < 3000, f"LOC budget invalid: {total_loc}"
print(f"[OK] Ring-0 (0 external deps), SPDX & LOC budget passed: {total_loc} LOC (< 3000)")
PY

echo "[2/3] Running vrb2_veat unit tests (112B VRB2, 148B 32-cap VEAT, Ed25519, 4..256MiB zbus)..."
cargo test --manifest-path "$MANIFEST" --release --offline vrb2_veat

echo "[3/3] Running full upstream vuro_v15_codegen regression suite..."
cargo test --manifest-path "$MANIFEST" --release --offline

echo "VUR-Z-007 GATE PASS: 112B VRB2 + 148B 32-cap VEAT + pooled zbus ABI + full regression GREEN."
