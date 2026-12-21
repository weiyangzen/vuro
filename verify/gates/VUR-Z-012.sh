#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-012: Exhaustive HirExprKind, UTF-8 StrLit & Primitives,
# Mutable Buffer/MutSlice, Multi-File import DAG Linker, and Real Stackless Async State Machines.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_ring1_home}"

CRATE_DIR="$REPO_ROOT/platform/vuro_raisin_bridge"
MANIFEST="$CRATE_DIR/Cargo.toml"
RAISIN_BIN="${RAISIN_BIN:-/home/sansha/Github/raisin/targets/x86_backend/raisin_x86/target/release/raisin}"

echo "========================================================================"
echo " VUR-Z-012 Gate: Exhaustive Bridge, UTF-8, MutSlice, Import DAG & Async"
echo "========================================================================"

echo '[1/5] Anti-cheat grep (zero `_ => "0i64"` & zero `__poll_` stub), SPDX & LOC (<3800)...'
if grep -n '_ => "0i64"' "$CRATE_DIR/src/rsn_emit.rs" "$CRATE_DIR/src/lower.rs"; then
    echo "FAIL: forbidden catch-all `_ => \"0i64\"` found!" >&2
    exit 1
fi
if grep -n '__poll_' "$CRATE_DIR/src/rsn_emit.rs"; then
    echo "FAIL: forbidden stub `__poll_` found in rsn_emit.rs!" >&2
    exit 1
fi
python3 - "$REPO_ROOT" << 'PY'
import pathlib, sys, tomllib
root = pathlib.Path(sys.argv[1])
owned = [
    root / "platform/vuro_raisin_bridge/src/rsn_emit.rs",
    root / "platform/vuro_raisin_bridge/src/mod_linker.rs",
    root / "verify/gates/VUR-Z-012.sh",
]
total = 0
for fp in owned:
    lines = fp.read_text(encoding="utf-8").splitlines()
    assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    total += len(lines)
assert 0 < total < 3800, f"VUR-Z-012 LOC budget exceeded: {total} >= 3800"
m = tomllib.loads((root / "platform/vuro_raisin_bridge/Cargo.toml").read_text(encoding="utf-8"))
assert set(m.get("dependencies", {}).keys()) == {"vuro_v15_unified", "linear_contract_checker"}
print(f"[OK] Anti-cheat grep clean, Ring-0 deps verified, VUR-Z-012 owned LOC = {total} (< 3800)")
PY

echo "[2/5] Building vuro-raisin-bridge release CLI..."
cargo build --manifest-path "$MANIFEST" --release --offline --bin vuro-raisin-bridge
BIN="$CRATE_DIR/target/release/vuro-raisin-bridge"

echo "[3/5] Live multi-file import + UTF-8 + MutSlice + Async + extern zbus -> ELF64 execution..."
WORK="$(mktemp -d /tmp/vuro_z012_gate.XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/zui"

cat > "$WORK/zui/vurosoa2.vuro" << 'VURO'
module zui::vurosoa2;

fn write_u32_le(mut buf: Buffer<u8>, off: i64, v: u32) -> i64 effect(pure) {
    buf[off] = u8(v & 255u32);
    buf[off + 1] = u8((v >> 8u32) & 255u32);
    buf[off + 2] = u8((v >> 16u32) & 255u32);
    buf[off + 3] = u8((v >> 24u32) & 255u32);
    return off + 4;
}

fn read_u32_le(buf: Buffer<u8>, off: i64) -> u32 effect(pure) {
    let b0 = u32(buf[off]);
    let b1 = u32(buf[off + 1]);
    let b2 = u32(buf[off + 2]);
    let b3 = u32(buf[off + 3]);
    return b0 | (b1 << 8u32) | (b2 << 16u32) | (b3 << 24u32);
}
VURO

cat > "$WORK/zui/layout.vuro" << 'VURO'
module zui::layout;

fn mutate_cols(mut xs: Slice<i32>, mut ys: Slice<i64>) -> i64 effect(pure) {
    xs[0] = 40i32;
    xs[1] = 60i32;
    ys[0] = 500i64;
    ys[1] = 700i64;
    return i64(xs[0] + xs[1]) + ys[0] + ys[1];
}
VURO

cat > "$WORK/app.vuro" << 'VURO'
module gate::v12_live;
import zui::*;

extern "vuro" fn str_len(s: Str) -> u32 effect(pure);
extern "vuro" fn str_eq(a: Str, b: Str) -> bool effect(pure);
extern "vuro" fn str_byte_at(s: Str, idx: u32) -> u8 effect(pure);
extern "vuro" fn str_concat(a: Str, b: Str) -> String effect(pure);
extern "vuro" fn i64_to_str(v: i64) -> Str effect(pure);
extern "zbus" fn zbus_println(s: Str) -> i64 effect(io);

fn triple(v: i32) -> i32 effect(pure) { return v * 3; }

async fn fetch_sum(seed: i32, tok: u32) -> i32 effect(async_io, ipc) {
    let base = triple(seed);
    let a: i32 = await tok;
    let b: i32 = await (tok + 5u32);
    return base + a + b;
}

fn main() -> u64 effect(io, async_io, ipc) {
    let mut fb = Buffer<u8>::new(64);
    let n = write_u32_le(fb, 0, 0x32414F53u32);
    let magic = read_u32_le(fb, 0);
    let mut xs = Slice<i32>::new(2);
    let mut ys = Slice<i64>::new(2);
    let col_total = mutate_cols(xs, ys);
    let async_val = fetch_sum(10, 20u32);
    let prefix = "Zroid 世界🚀 ";
    let ok = magic == 0x32414F53u32
        && str_eq(prefix, "Zroid 世界🚀 ")
        && str_byte_at(prefix, 0u32) == 90u8
        && str_len(prefix) == 17u32;
    let total = if ok { col_total + i64(async_val) + n } else { -1 };
    let msg = str_concat(prefix, i64_to_str(total));
    let full = format("{} [hex=0x{:X}]", msg, magic);
    zbus_println(full.as_str());
    return 0u64;
}
VURO

"$BIN" compile -I "$WORK" "$WORK/app.vuro" \
    --emit-rsn "$WORK/app.rsn" \
    --emit-elf "$WORK/app.elf" \
    --raisin-bin "$RAISIN_BIN" \
    --lang-note VURO_V16_BRIDGE

readelf -h "$WORK/app.elf" | grep -q "Advanced Micro Devices X86-64"
grep -q "struct AsyncState_fetch_sum" "$WORK/app.rsn"
grep -q "fn fetch_sum_step(" "$WORK/app.rsn"
grep -q "__VURO_STR_0" "$WORK/app.rsn"
if grep -q "__poll_" "$WORK/app.rsn"; then
    echo "FAIL: generated .rsn still contains stub __poll_!" >&2
    exit 1
fi

ACTUAL="$("$WORK/app.elf")"
# col_total = 40+60+500+700 = 1300; async_val = 30 + 20 + 25 = 75; n = 4 -> 1379
EXPECTED="Zroid 世界🚀 1379 [hex=0x32414F53]"
if [ "$ACTUAL" != "$EXPECTED" ]; then
    echo "FAIL: expected '$EXPECTED', got '$ACTUAL'" >&2
    exit 1
fi
echo "[OK] Live x86-64 ELF output exact match: $ACTUAL"

echo "[4/5] Negative test: cyclic multi-file import MUST fail closed..."
cat > "$WORK/cyc_a.vuro" << 'VURO'
module cyc_a;
import cyc_b;
fn fa() -> i32 effect(pure) { return 1; }
VURO
cat > "$WORK/cyc_b.vuro" << 'VURO'
module cyc_b;
import cyc_a;
fn fb() -> i32 effect(pure) { return 2; }
VURO
if "$BIN" compile -I "$WORK" "$WORK/cyc_a.vuro" --emit-rsn "$WORK/cyc.rsn" 2>"$WORK/cyc.err"; then
    echo "FAIL: cyclic import unexpectedly succeeded!" >&2
    exit 1
fi
grep -q "E_IMPORT_CYCLE" "$WORK/cyc.err"
echo "[OK] Cyclic import rejected with E_IMPORT_CYCLE."

echo "[5/5] Running regression suites (vuro_raisin_bridge, vuro_v15_unified, linear_contract_checker)..."
cargo test --manifest-path "$MANIFEST" --release --offline --quiet
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --release --offline --quiet
cargo test --manifest-path "$REPO_ROOT/platform/linear_contract_checker/Cargo.toml" --release --offline --quiet

echo "VUR-Z-012 GATE PASS: exhaustive HIR, UTF-8 StrLit, MutSlice, import DAG, and real stackless async GREEN."
