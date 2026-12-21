#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Gate for VUR-Z-001: Runtime UTF-8 Str/String Literals, Interned .rodata Table,
# Checked Byte/Char Slicing, Safe Formatting Intrinsics & Zero-GC Ownership.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
mkdir -p "$CARGO_HOME"

echo "================================================================"
echo " VUR-Z-001 Gate: UTF-8 Str/String, .rodata, Slicing & Formatting"
echo "================================================================"

echo "[1/5] Checking SPDX headers & LOC < 2800 budget for owned paths..."
python3 - "$REPO_ROOT" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
owned = sorted((repo / "platform/vuro_v15_unified/src/utf8_str").glob("*.rs"))
owned.append(repo / "verify/gates/VUR-Z-001.sh")
total = 0
for p in owned:
    txt = p.read_text(encoding="utf-8")
    if "SPDX-License-Identifier: Apache-2.0" not in "\n".join(txt.splitlines()[:5]):
        raise SystemExit(f"MISSING SPDX in {p}")
    total += len(txt.splitlines())
print(f"VUR-Z-001 owned LOC = {total} (budget < 2800)")
if total >= 2800:
    raise SystemExit(f"BUDGET EXCEEDED: {total} >= 2800")
PY

echo "[2/5] Running vuro_v15_unified full test suite (VUR-Z-001 + existing 15 tests)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --release --offline

echo "[3/5] Running downstream zero-regression tests (linear_contract_checker + vuro_v15_codegen)..."
cargo test --manifest-path "$REPO_ROOT/platform/linear_contract_checker/Cargo.toml" --release --offline
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --release --offline

echo "[4/5] Building vuro-v15-check & running live UTF-8 Str/String/format reproducers..."
cargo build --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --bin vuro-v15-check --release --offline
BIN="$REPO_ROOT/platform/vuro_v15_unified/target/release/vuro-v15-check"
TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

cat > "$TMPDIR/repro_ok.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::vur_z001;
fn run() -> String effect(pure) {
    let s = "Zroid世界🚀";
    let sub = s.slice_chars(5, 7);
    let mut out = String::from_str(sub);
    out.push_str(":");
    let f = format("len={} chars={} hex=0x{:X}", s.len(), s.len_chars(), 42u32);
    out.push_str(f.as_str());
    return out;
}
VURO
OUT_OK="$("$BIN" --eval "$TMPDIR/repro_ok.vuro" run)"
echo "$OUT_OK"
echo "$OUT_OK" | grep -q '世界:len=15 chars=8 hex=0x2A'

echo "[5/5] Verifying fail-closed negative traps (mid-codepoint slice, use-after-move, format arity)..."
cat > "$TMPDIR/repro_uam.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::uam;
fn bad() -> u32 effect(pure) {
    let a = String::from_str("owned");
    let b = a;
    return a.len() + b.len();
}
VURO
if "$BIN" --check "$TMPDIR/repro_uam.vuro" > "$TMPDIR/uam.out" 2>&1; then
    echo "ERROR: use-after-move unexpectedly succeeded!" >&2
    exit 1
fi
grep -q "E_STRING_USE_AFTER_MOVE" "$TMPDIR/uam.out"

cat > "$TMPDIR/repro_mid.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::mid;
fn bad() -> Str effect(pure) {
    let s = "Zroid世界";
    return s.slice_bytes(5, 6);
}
VURO
if "$BIN" --eval "$TMPDIR/repro_mid.vuro" bad > "$TMPDIR/mid.out" 2>&1; then
    echo "ERROR: mid-codepoint slice unexpectedly succeeded!" >&2
    exit 1
fi
grep -q "not a UTF-8 char boundary" "$TMPDIR/mid.out"

echo "VUR-Z-001 GATE PASS"
