#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-005: Zero-LLVM VuroHIR -> RaisinMIR Direct Multi-Arch (x86-64/AArch64/RV64) Bridge.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"

CRATE_DIR="$REPO_ROOT/platform/vuro_raisin_bridge"
MANIFEST="$CRATE_DIR/Cargo.toml"

echo "================================================================"
echo " VUR-Z-005 Gate: Zero-LLVM VuroHIR -> RaisinMIR 3-ISA Bridge"
echo "================================================================"

echo "[1/4] Auditing Ring-0 local-only deps, SPDX headers & LOC budget (<4400)..."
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
assert m["package"]["name"] == "vuro_raisin_bridge"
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
    assert len(m.get(sec, {})) == 0, f"Ring-0 violation: [{sec}]={m.get(sec)}"
assert 0 < total_loc < 4400, f"LOC budget invalid: {total_loc}"
print(f"[OK] Ring-0 (0 external deps), SPDX & LOC passed: {total_loc} total / {non_empty} non-empty (< 4400)")
PY

echo "[2/4] Running vuro_raisin_bridge 3-ISA native & RefEval parity tests..."
cargo test --manifest-path "$MANIFEST" --release --offline

echo "[3/4] Building CLI vuro-raisin-bridge & running live 3-ISA ELF + readelf/objdump check..."
cargo build --manifest-path "$MANIFEST" --release --offline --bin vuro-raisin-bridge
BIN="$CRATE_DIR/target/release/vuro-raisin-bridge"
WORK="$(mktemp -d /tmp/vuro_z005_gate.XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

cat > "$WORK/demo.vuro" << 'VURO'
module gate::demo;
struct Item { a: i64, b: i64 }
fn run_demo() -> i64 effect(pure) {
    let mut tbl = Table<Item>::new(8);
    for i in 0..6 {
        tbl.push(Item { a: i * 2, b: i + 3 });
    }
    let mut total: i64 = 0;
    for i in 0..tbl.len() {
        total = total + tbl.a[i] + tbl.b[i];
    }
    return total;
}
VURO

"$BIN" --verify-3isa "$WORK/demo.vuro" run_demo "$WORK/out"
readelf -h "$WORK/out/run_demo_arm64.pie" | grep -q "AArch64"
readelf -l "$WORK/out/run_demo_arm64.pie" | grep -q "0x4000"
readelf -h "$WORK/out/run_demo_rv64.pie" | grep -q "RISC-V"
readelf -l "$WORK/out/run_demo_rv64.pie" | grep -q "0x4000"
echo "[OK] 3-ISA native ELFs verified (x86-64 EXEC == RefEval, AArch64 16KiB PIE, RV64 16KiB PIE)."

echo "[4/4] Running upstream Vuro regression tests (vuro_v15_unified & linear_contract_checker)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --release --offline
cargo test --manifest-path "$REPO_ROOT/platform/linear_contract_checker/Cargo.toml" --release --offline

echo "VUR-Z-005 GATE PASS: zero-LLVM VuroHIR->RaisinMIR 3-ISA native bridge + RefEval parity + <12ms GREEN."
