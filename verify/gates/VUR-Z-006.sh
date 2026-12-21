#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-006: Sub-Page Coalescing VirtualCage (<= 12 KiB/app marginal footprint)
# with Generation-Tag Temporal Isolation, MTE Coloring & PAC/BTI Verification.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"

SUB_DIR="$REPO_ROOT/platform/hardening/src/subpage_cage"
MANIFEST="$REPO_ROOT/platform/hardening/Cargo.toml"

echo "================================================================"
echo " VUR-Z-006 Gate: Sub-Page Coalescing VirtualCage (<=12 KiB/app)"
echo "================================================================"

echo "[1/3] Auditing Ring-0 zero-external-crate, SPDX headers & LOC budget (<3000)..."
python3 - "$REPO_ROOT/platform/hardening" "$SUB_DIR" << 'PY'
import pathlib, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
sub_dir = pathlib.Path(sys.argv[2])
total_loc = 0
for fp in sorted(sub_dir.rglob("*.rs")):
    lines = fp.read_text(encoding="utf-8").splitlines()
    assert lines and "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    total_loc += len(lines)

m = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
    assert len(m.get(sec, {})) == 0, f"Ring-0 violation: [{sec}]={m.get(sec)}"
assert 0 < total_loc < 3000, f"LOC budget exceeded: {total_loc} >= 3000"
print(f"[OK] Ring-0 (0 deps), SPDX & LOC budget passed: {total_loc} LOC (< 3000)")
PY

echo "[2/3] Running subpage_cage unit & 100-tenant <=12KiB density tests..."
cargo test --manifest-path "$MANIFEST" --release --offline subpage_cage

echo "[3/3] Running full upstream vuro-hardening regression suite..."
cargo test --manifest-path "$MANIFEST" --release --offline

echo "VUR-Z-006 GATE PASS: subpage VirtualCage <=12 KiB/app + gen-tag/PAC/MTE + full regression GREEN."
