#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-010: 16-Column 64B-Aligned VUROSOA2 & VUROPAT2 Signal<T> Delta Codec
# + Physical Smartphone OLED Cutout/Corner/AOD Header Metadata.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"

SUB_DIR="$REPO_ROOT/platform/vuroui_protocol/src/vurosoa2"
MANIFEST="$REPO_ROOT/platform/vuroui_protocol/Cargo.toml"

echo "================================================================"
echo " VUR-Z-010 Gate: 16-Column 64B VUROSOA2 & VUROPAT2 Delta Codec"
echo "================================================================"

echo "[1/3] Auditing Ring-0 local-only deps, SPDX headers, forbid(unsafe_code) & LOC (<3000)..."
python3 - "$REPO_ROOT/platform/vuroui_protocol" "$SUB_DIR" << 'PY'
import pathlib, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
sub_dir = pathlib.Path(sys.argv[2])
total_loc = 0
for fp in sorted(sub_dir.rglob("*.rs")):
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    assert lines and "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    assert "unsafe " not in txt, f"unsafe code forbidden in vuroui_protocol: {fp}"
    total_loc += len(lines)

m = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
for k, d in m.get("dependencies", {}).items():
    assert isinstance(d, dict) and "path" in d and "version" not in d, f"Ring-0 external dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(m.get(sec, {})) == 0, f"Ring-0 violation: [{sec}]={m.get(sec)}"
assert 0 < total_loc < 3000, f"LOC budget invalid: {total_loc}"
print(f"[OK] Ring-0 (0 external deps, 0 unsafe), SPDX & LOC passed: {total_loc} LOC (< 3000)")
PY

echo "[2/3] Running vurosoa2 16-column + VUROPAT2 Signal<T> unit tests..."
cargo test --manifest-path "$MANIFEST" --release --offline vurosoa2

echo "[3/3] Running full upstream vuro-vuroui-protocol regression suite..."
cargo test --manifest-path "$MANIFEST" --release --offline

echo "VUR-Z-010 GATE PASS: 16-col 64B VUROSOA2 + VUROPAT2 delta + OLED metadata + full regression GREEN."
