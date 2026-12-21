#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Gate for VUR-Z-004: Deterministic Perceus Reuse/Region Drop Lowering (0 Heap Leaks, 0 UAF/Double-Free).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
mkdir -p "$CARGO_HOME"

echo "================================================================"
echo " VUR-Z-004 Gate: Deterministic Perceus Drop & Reuse Lowering"
echo "================================================================"

echo "[1/3] Checking SPDX headers & LOC < 3400 budget..."
python3 - "$REPO_ROOT" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
owned = sorted((repo / "platform/vuro_v15_codegen/src/perceus_drop").glob("*.rs"))
owned.append(repo / "verify/gates/VUR-Z-004.sh")
total = 0
for p in owned:
    txt = p.read_text(encoding="utf-8")
    if "SPDX-License-Identifier: Apache-2.0" not in "\n".join(txt.splitlines()[:5]):
        raise SystemExit(f"MISSING SPDX in {p}")
    total += len(txt.splitlines())
print(f"VUR-Z-004 owned LOC = {total} (budget < 3400)")
if total >= 3400:
    raise SystemExit(f"BUDGET EXCEEDED: {total} >= 3400")
PY

echo "[2/3] Running full vuro_v15_codegen test suite (VUR-Z-004 + existing 9 parity tests)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --release --offline

echo "[3/3] Running CLI --emit-perceus-c11 + live clang -Werror 72,000-frame zero-leak soak..."
cargo build --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --bin vuro-codegen --release --offline
BIN="$REPO_ROOT/platform/vuro_v15_codegen/target/release/vuro-codegen"
TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

cat > "$TMPDIR/soak.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::perceus_72k;
struct Item { x: f32, y: f32 }
fn run_frame(seed: u32) -> f32 effect(pure) {
    let mut t = Table::<Item>::with_capacity(4);
    t.push(Item { x: f32(seed), y: 2.0 });
    let mut b1 = Buffer::<u8>::with_capacity(16);
    b1.push(10u8);
    let s1 = reduce_sum(b1);
    let mut b2 = Buffer::<u8>::with_capacity(16);
    b2.push(20u8);
    let s2 = reduce_sum(b2);
    return reduce_sum(t.x) + f32(s1 + s2);
}
VURO
"$BIN" --emit-perceus-c11 "$TMPDIR/soak.vuro" "$TMPDIR/soak.c"
cat >> "$TMPDIR/soak.c" <<'CMAIN'
int main(void) {
    for (uint32_t f = 0u; f < 72000u; f++) {
        volatile float v = vf_run_frame(f & 63u);
        (void)v;
    }
    if (vuro_mem_live_allocs != 0ULL || vuro_mem_live_bytes != 0ULL) return 1;
    if (vuro_mem_total_allocs != vuro_mem_total_frees || vuro_mem_total_allocs == 0ULL) return 2;
    if (vuro_mem_reuse_hits < 72000ULL) return 3;
    printf("VUR_Z004_72K_SOAK_OK:allocs=%llu:frees=%llu:live=0:reuses=%llu\n",
           (unsigned long long)vuro_mem_total_allocs,
           (unsigned long long)vuro_mem_total_frees,
           (unsigned long long)vuro_mem_reuse_hits);
    return 0;
}
CMAIN
clang -std=c11 -O2 -Wall -Wextra -Werror -lm -o "$TMPDIR/soak.bin" "$TMPDIR/soak.c"
"$TMPDIR/soak.bin" | grep -q 'VUR_Z004_72K_SOAK_OK:'

echo "VUR-Z-004 GATE PASS"
