#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Gate for VUR-Z-003: Zero-Heap Stackless async/await Coroutine State-Machine Lowering
# (<= 256 B/task) & Anti-Cartesian Law 2 E_LEASE_ACROSS_AWAIT Static Check.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
mkdir -p "$CARGO_HOME"

echo "================================================================"
echo " VUR-Z-003 Gate: Stackless async/await (<=256B) & Law-2 Lease"
echo "================================================================"

echo "[1/4] Checking SPDX headers & LOC < 4200 budget for owned paths..."
python3 - "$REPO_ROOT" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
owned = sorted((repo / "platform/vuro_v15_unified/src/stackless_async").glob("*.rs"))
owned.append(repo / "verify/gates/VUR-Z-003.sh")
total = 0
for p in owned:
    txt = p.read_text(encoding="utf-8")
    if "SPDX-License-Identifier: Apache-2.0" not in "\n".join(txt.splitlines()[:5]):
        raise SystemExit(f"MISSING SPDX in {p}")
    total += len(txt.splitlines())
print(f"VUR-Z-003 owned LOC = {total} (budget < 4200)")
if total >= 4200:
    raise SystemExit(f"BUDGET EXCEEDED: {total} >= 4200")
PY

echo "[2/4] Running full vuro_v15_unified test suite (VUR-Z-003 + 002 + 001 + existing 15 tests)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --release --offline

echo "[3/4] Running downstream zero-regression tests (linear_contract_checker + vuro_v15_codegen)..."
cargo test --manifest-path "$REPO_ROOT/platform/linear_contract_checker/Cargo.toml" --release --offline
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --release --offline

echo "[4/4] Building vuro-v15-check & running live --check-async + --emit-async-c11 + clang -Werror..."
cargo build --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --bin vuro-v15-check --release --offline
BIN="$REPO_ROOT/platform/vuro_v15_unified/target/release/vuro-v15-check"
TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

cat > "$TMPDIR/async_ok.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::async_ok;
async fn pipeline(seed: i32, ch: u32) -> i32 effect(async_io, ipc) {
    let base = seed * 3;
    let first: i32 = await ch;
    let second: i32 = await (ch + 1u32);
    return base + first + second;
}
VURO
OUT_JSON="$("$BIN" --check-async "$TMPDIR/async_ok.vuro")"
echo "$OUT_JSON"
echo "$OUT_JSON" | grep -q '"status":"ok"'
"$BIN" --emit-async-c11 "$TMPDIR/async_ok.vuro" > "$TMPDIR/async_ok.c"
cat >> "$TMPDIR/async_ok.c" <<'CMAIN'
#include <stdio.h>
int main(void) {
    VuroAsync_pipeline f = vuro_async_init_pipeline(10, 1u);
    VuroPollResult_pipeline p0 = vuro_async_poll_pipeline(&f, 0, false);
    if (p0.tag != VURO_POLL_PENDING || p0.wait_token != 1u) return 1;
    VuroPollResult_pipeline p1 = vuro_async_poll_pipeline(&f, 20, true);
    if (p1.tag != VURO_POLL_PENDING || p1.wait_token != 2u) return 2;
    VuroPollResult_pipeline p2 = vuro_async_poll_pipeline(&f, 5, true);
    if (p2.tag != VURO_POLL_READY || p2.value != 55) return 3;
    printf("VUR_Z003_C11_OK:%d:frame=%zuB\n", p2.value, sizeof(VuroAsync_pipeline));
    return 0;
}
CMAIN
clang -std=c11 -O2 -Wall -Wextra -Werror -o "$TMPDIR/async_ok.bin" "$TMPDIR/async_ok.c"
"$TMPDIR/async_ok.bin" | grep -q 'VUR_Z003_C11_OK:55:'

cat > "$TMPDIR/lease_bad.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::lease_bad;
async fn bad(b: Buffer<u8>, ch: u32) -> u32 effect(async_io) {
    let mut r = 0u32;
    lease(b) {
        let v: u32 = await ch;
        r = v + b.len();
    }
    return r;
}
VURO
if "$BIN" --check-async "$TMPDIR/lease_bad.vuro" > "$TMPDIR/lease_bad.out" 2>&1; then
    echo "ERROR: lease-across-await unexpectedly succeeded!" >&2
    exit 1
fi
grep -q 'E_LEASE_ACROSS_AWAIT' "$TMPDIR/lease_bad.out"

echo "VUR-Z-003 GATE PASS"
