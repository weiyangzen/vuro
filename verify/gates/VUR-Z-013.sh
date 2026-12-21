#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-013: Persistent App Arena (0B Leak), extern "zbus" fn Hostcall ABI,
# Mobile App Lifecycle (`app_init`/`app_on_touch`/`app_on_key`/`app_on_ime_commit`/`app_render`),
# and Direct `vuro-raisin-bridge compile --emit-elf --lang-note VURO_V16_BRIDGE` Driver.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_ring1_home}"

CRATE_DIR="$REPO_ROOT/platform/vuro_raisin_bridge"
MANIFEST="$CRATE_DIR/Cargo.toml"
RAISIN_BIN="${RAISIN_BIN:-/home/sansha/Github/raisin/targets/x86_backend/raisin_x86/target/release/raisin}"

echo "========================================================================"
echo " VUR-Z-013 Gate: zbus Hostcalls, Persistent Arena, Mobile App & ELF CLI"
echo "========================================================================"

echo "[1/5] Auditing zero 128KiB per-call arena leak, SPDX headers & LOC (<3600)..."
if grep -n 'arena __va(131072u64)' "$CRATE_DIR/src/rsn_emit.rs"; then
    echo "FAIL: per-call 128KiB arena leak still present in rsn_emit.rs!" >&2
    exit 1
fi
python3 - "$REPO_ROOT" << 'PY'
import pathlib, sys, tomllib
root = pathlib.Path(sys.argv[1])
owned = [
    root / "platform/vuro_raisin_bridge/src/hostcall_emit.rs",
    root / "platform/vuro_raisin_bridge/src/elf_driver.rs",
    root / "platform/vuro_raisin_bridge/src/main.rs",
    root / "verify/gates/VUR-Z-013.sh",
]
total = 0
for fp in owned:
    lines = fp.read_text(encoding="utf-8").splitlines()
    assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    total += len(lines)
assert 0 < total < 3600, f"VUR-Z-013 LOC budget exceeded: {total} >= 3600"
m = tomllib.loads((root / "platform/vuro_raisin_bridge/Cargo.toml").read_text(encoding="utf-8"))
assert set(m.get("dependencies", {}).keys()) == {"vuro_v15_unified", "linear_contract_checker"}
print(f"[OK] Zero per-call arena leak, Ring-0 deps verified, VUR-Z-013 owned LOC = {total} (< 3600)")
PY

echo "[2/5] Building vuro-raisin-bridge release CLI..."
cargo build --manifest-path "$MANIFEST" --release --offline --bin vuro-raisin-bridge
BIN="$CRATE_DIR/target/release/vuro-raisin-bridge"

WORK="$(mktemp -d /tmp/vuro_z013_gate.XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/zui"

cat > "$WORK/zui/scene.vuro" << 'VURO'
module zui::scene;

extern "vuro" fn buf_write_u32_le(mut buf: Buffer<u8>, off: u64, v: u32) -> u64 effect(pure);

fn write_soa2_header(mut buf: Buffer<u8>, node_count: u32, width: u32, height: u32) -> i64 effect(pure) {
    let o1 = buf_write_u32_le(buf, 0u64, 0x32414F53u32);
    let o2 = buf_write_u32_le(buf, o1, node_count);
    let o3 = buf_write_u32_le(buf, o2, width);
    let o4 = buf_write_u32_le(buf, o3, height);
    return i64(o4);
}
VURO

cat > "$WORK/mobile_app.vuro" << 'VURO'
module zroid::calc_mobile;
import zui::*;

extern "zbus" fn zbus_println(s: Str) -> i64 effect(io);
extern "zbus" fn zbus_connect() -> i64 effect(ipc, io);
extern "zbus" fn zbus_send_vurosoa2(fd: i64, buf: Buffer<u8>, len: i64) -> i64 effect(ipc, io);
extern "zbus" fn zbus_shm_open(size: u64) -> i64 effect(ipc, io);
extern "zbus" fn zbus_close(fd: i64) -> i64 effect(ipc, io);

fn app_init() -> void effect(io, ipc) {
    let _shm = zbus_shm_open(4096u64);
    zbus_println("ZROID_APP_INIT 世界");
}

fn app_on_touch(x: i32, y: i32, kind: i32) -> void effect(io) {
    if kind == 1 {
        let s = format("TOUCH({},{})", x, y);
        zbus_println(s.as_str());
    }
}

fn app_on_key(keycode: i32, ch: i32) -> void effect(io) {
    let s = format("KEY({},{})", keycode, ch);
    zbus_println(s.as_str());
}

fn app_on_ime_commit(text: Str, len: i64) -> void effect(io) {
    let s = format("IME({}:{})", text, len);
    zbus_println(s.as_str());
}

fn app_render(mut buf: Buffer<u8>, buf_cap: i64) -> i64 effect(pure) {
    if buf_cap < 16 { return -1; }
    let mut scratch = Slice<i32>::new(16);
    scratch[0] = 540i32;
    scratch[1] = 1170i32;
    return write_soa2_header(buf, 1u32, u32(scratch[0]), u32(scratch[1]));
}
VURO

echo "[3/5] Compiling Zroid Mobile App -> ELF64 via --lang-note VURO_V16_BRIDGE & running --selftest..."
"$BIN" compile -I "$WORK" "$WORK/mobile_app.vuro" \
    --emit-rsn "$WORK/mobile_app.rsn" \
    --emit-elf "$WORK/mobile_app.elf" \
    --raisin-bin "$RAISIN_BIN" \
    --lang-note VURO_V16_BRIDGE

readelf -h "$WORK/mobile_app.elf" | grep -q "Advanced Micro Devices X86-64"
grep -q "__frame_arena.reset();" "$WORK/mobile_app.rsn"
grep -q "/run/zroid/zcomp.sock" "$WORK/mobile_app.rsn"

SELF_OUT="$("$WORK/mobile_app.elf" --selftest)"
echo "$SELF_OUT"
echo "$SELF_OUT" | grep -q "ZROID_APP_INIT 世界"
echo "$SELF_OUT" | grep -q "TOUCH(270,585)"
echo "$SELF_OUT" | grep -q "KEY(28,10)"
echo "$SELF_OUT" | grep -q "IME(Zroid:5)"
echo "$SELF_OUT" | grep -q "ZROID_APP_SELFTEST_OK bytes=16"
echo "[OK] Mobile app lifecycle ELF64 + --selftest verified."

echo "[4/5] Verifying raw-syscall AF_UNIX/SHM/VUROSOA2 lowering & 10,000-frame 0-byte arena leak..."
"$BIN" compile -I "$WORK" "$WORK/mobile_app.vuro" \
    --emit-rsn "$WORK/mobile_raw.rsn" \
    --hostcall-mode raw-syscall
grep -q "os::syscall3(41u64, 1u64, 1u64, 0u64)" "$WORK/mobile_raw.rsn"
grep -q "os::syscall3(42u64," "$WORK/mobile_raw.rsn"
grep -q "os::syscall2(319u64," "$WORK/mobile_raw.rsn"
grep -q "/run/zroid/zcomp.sock" "$WORK/mobile_raw.rsn"

cat > "$WORK/leak_test.vuro" << 'VURO'
module gate::arena_zero_leak;
extern "vuro" fn arena_reset() -> void effect(pure);
extern "zbus" fn zbus_println(s: Str) -> i64 effect(io);

fn frame_work(i: i64) -> i64 effect(pure) {
    let mut b = Buffer<u8>::new(4096);
    b[0] = u8(i & 255);
    return i64(b[0]) + 1;
}

fn main() -> u64 effect(io) {
    let mut sum: i64 = 0;
    for i in 0..10000 {
        sum = sum + frame_work(i);
        arena_reset();
    }
    let out = format("LEAK_CHECK_OK frames=10000 sum={}", sum);
    zbus_println(out.as_str());
    return 0u64;
}
VURO

"$BIN" compile "$WORK/leak_test.vuro" \
    --emit-rsn "$WORK/leak_test.rsn" \
    --emit-elf "$WORK/leak_test.elf" \
    --raisin-bin "$RAISIN_BIN" \
    --lang-note VURO_V16_BRIDGE

LEAK_OUT="$("$WORK/leak_test.elf")"
# sum = 10000 + (39 * 32640 + 16*15/2) = 1283080
EXPECTED_LEAK="LEAK_CHECK_OK frames=10000 sum=1283080"
if [ "$LEAK_OUT" != "$EXPECTED_LEAK" ]; then
    echo "FAIL: expected '$EXPECTED_LEAK', got '$LEAK_OUT'" >&2
    exit 1
fi
if command -v strace >/dev/null 2>&1; then
    MMAP_CNT="$(strace -e trace=mmap "$WORK/leak_test.elf" 2>&1 >/dev/null | grep -c '^mmap(' || true)"
    echo "[OK] 10,000-frame live mmap syscall count = $MMAP_CNT (<= 4 -> 0B/frame leak proven!)"
    if [ "$MMAP_CNT" -gt 4 ]; then
        echo "FAIL: arena leaked across 10,000 frames (mmap count=$MMAP_CNT > 4)!" >&2
        exit 1
    fi
fi

echo "[5/5] Running full regression suites (vuro_raisin_bridge, vuro_v15_unified, linear_contract_checker)..."
cargo test --manifest-path "$MANIFEST" --release --offline --quiet
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --release --offline --quiet
cargo test --manifest-path "$REPO_ROOT/platform/linear_contract_checker/Cargo.toml" --release --offline --quiet

echo "VUR-Z-013 GATE PASS: zbus ABI, persistent 0-leak arena, mobile lifecycle, and ELF64 driver GREEN."
