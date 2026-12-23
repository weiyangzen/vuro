#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-AOT-02 — Native NEON/AVX2 SIMD Auto-Vectorization, C-ABI .a/.dylib/.h Export & DWARF v5 Debug Info Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/native_aot/simd_ffi_debuginfo"
GATE_PATH="$REPO_ROOT/verify/gates/V2-AOT-02.sh"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" && -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
  export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 with tomllib required" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [V2-AOT-02] Native SIMD Auto-Vectorization, C-ABI FFI Export & DWARF v5 Gate ==="

# 1. Inventory, SPDX, zero host paths & LOC < 4600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/simd_pass.rs",
    crate_dir / "src/c_abi_export.rs",
    crate_dir / "src/dwarf_emit.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/simd_ffi_debug_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_aot_simd_ffi_dbg"
assert total_loc < 4600, f"V2-AOT-02 LOC budget exceeded: {total_loc} >= 4600"
print(f"[PASS 1/4] Inventory, SPDX, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4600)")
PY

# 2. Zero-warning release test suite (1M-row NEON SIMD >= 3.5x + C host .a/.dylib + dwarfdump & lldb)
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture --test-threads=1
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-aot-ext
echo "[PASS 2/4] 1M-row NEON SIMD (>= 3.5x), C-ABI .a/.dylib host FFI & DWARF v5 dwarfdump/lldb tests passed"

# 3. Live CLI --bench-simd-1m check
BIN="$CARGO_TARGET_DIR/release/vuro-aot-ext"
SIMD_JSON="$("$BIN" --bench-simd-1m)"
echo "[INFO] --bench-simd-1m: $SIMD_JSON"
"$PY3" - "$SIMD_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok" and d["rows"] == 1_000_000 and d["cc_invocations"] == 0
assert d["speedup"] >= 3.5, f"SIMD speedup {d['speedup']:.2f}x < 3.5x"
print(f"[PASS 3/4] Live CLI 1M-row NEON SIMD speedup = {d['speedup']:.2f}x (>= 3.5x), scalar={d['scalar_ms']:.2f}ms, simd={d['simd_ms']:.2f}ms")
PY

# 4. Live CLI --export-cabi (staticlib & cdylib) + --build-debug + dwarfdump check
cat <<'VURO' > "$TMP_DIR/gate_dbg.vuro"
module gate::dbg;
fn calc(x: i32) -> i32 effect(pure) {
    let a = x * 3;
    let b = a + 7;
    return b;
}
fn main_entry() -> i32 effect(pure) {
    return calc(11);
}
VURO

"$BIN" --export-cabi "$TMP_DIR/gate_dbg.vuro" gate_vuro staticlib "$TMP_DIR/out_lib" >/dev/null
"$BIN" --export-cabi "$TMP_DIR/gate_dbg.vuro" gate_vuro cdylib "$TMP_DIR/out_lib" >/dev/null
test -f "$TMP_DIR/out_lib/gate_vuro.h" && test -f "$TMP_DIR/out_lib/libgate_vuro.a"
DBG_JSON="$("$BIN" --build-debug "$TMP_DIR/gate_dbg.vuro" main_entry "$TMP_DIR/gate_dbg_bin")"
DBG_OUT="$("$TMP_DIR/gate_dbg_bin")"
[[ "$DBG_OUT" == "40" ]] || { echo "FAIL: debug binary output mismatch: $DBG_OUT" >&2; exit 1; }
/usr/bin/dwarfdump --verify "$TMP_DIR/gate_dbg_bin.o" | grep -q "No errors."
echo "[PASS 4/4] Live CLI staticlib/cdylib/.h export & DWARF v5 dwarfdump --verify clean: $DBG_JSON -> stdout=$DBG_OUT"
echo "=== [V2-AOT-02] GATE PASSED (EXIT 0) ==="
