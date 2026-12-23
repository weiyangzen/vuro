#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-AOT-01 — Direct Cranelift Native Machine-Code Codegen & Zero-clang Linker Driver Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/native_aot/cranelift_codegen"
GATE_PATH="$REPO_ROOT/verify/gates/V2-AOT-01.sh"

export PATH="$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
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
command -v node >/dev/null 2>&1 || { echo "FAIL: node required for Wasm32 parity" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [V2-AOT-01] Direct Cranelift Native AOT & Zero-clang Linker Gate ==="

# 1. Inventory, SPDX, zero host paths, license check (0 GPL/AGPL) & LOC < 4800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/target.rs",
    crate_dir / "src/runtime.rs",
    crate_dir / "src/lower_hir.rs",
    crate_dir / "src/lower_async.rs",
    crate_dir / "src/linker.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/aot_codegen_tests.rs",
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
assert manifest["package"]["name"] == "vuro_native_aot"
assert total_loc < 4800, f"V2-AOT-01 LOC budget exceeded: {total_loc} >= 4800"
print(f"[PASS 1/5] Inventory, SPDX, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4800)")
PY

cargo metadata --manifest-path "$CRATE_DIR/Cargo.toml" --format-version 1 | "$PY3" -c '
import json, sys
meta = json.load(sys.stdin)
bad = [(p["name"], p.get("license")) for p in meta["packages"] if p.get("license") and ("GPL" in p["license"].upper() and "LGPL" not in p["license"].upper())]
assert not bad, f"GPL/AGPL crates forbidden: {bad}"
n = len(meta["packages"])
print(f"[PASS 2/5] License audit clean: {n} crates, 0 GPL/AGPL dependencies")
'

# 2. Build release binary & run full 64-benchmark + 4-target + async FSM + 50-module test suite
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-aot
echo "[PASS 3/5] 64 native-vs-Wasm benchmarks, 4-target headers, async FSM & 50-module SLO tests passed"

# 3. OS-level poison-cc test: verify vuro-aot builds & runs native binary with poisoned cc/clang in PATH!
POISON_BIN="$TMP_DIR/poison_bin"
mkdir -p "$POISON_BIN"
for tool in cc clang gcc c99; do
  cat <<'SH' > "$POISON_BIN/$tool"
#!/usr/bin/env bash
echo "FATAL: forbidden C compiler invoked during native AOT compile!" >&2
exit 99
SH
  chmod +x "$POISON_BIN/$tool"
done

BIN="$CARGO_TARGET_DIR/release/vuro-aot"
cat <<'VURO' > "$TMP_DIR/cli_demo.vuro"
module gate::aot_cli;
struct Pair<A, B> { a: A, b: B }
fn main_entry() -> i32 effect(pure) {
    let p = Pair::<i32, i32> { a: 19, b: 23 };
    return p.a + p.b;
}
VURO

BUILD_JSON="$(PATH="$POISON_BIN:$PATH" "$BIN" --build "$TMP_DIR/cli_demo.vuro" "$TMP_DIR/cli_demo_bin" --entry main_entry)"
CLI_OUT="$("$TMP_DIR/cli_demo_bin")"
[[ "$CLI_OUT" == "42" ]] || { echo "FAIL: native CLI binary output mismatch: $CLI_OUT" >&2; exit 1; }
echo "[PASS 4/5] Poison-cc OS check passed (0 cc/clang calls): $BUILD_JSON -> stdout=$CLI_OUT"

# 4. Live --selftest, --bench-50 (< 200 ms), and 4-target --emit-obj raw header check
SELFTEST_JSON="$(PATH="$POISON_BIN:$PATH" "$BIN" --selftest)"
BENCH50_JSON="$(PATH="$POISON_BIN:$PATH" "$BIN" --bench-50)"
for tgt in aarch64-apple-darwin x86_64-pc-windows-msvc x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
  PATH="$POISON_BIN:$PATH" "$BIN" --emit-obj "$TMP_DIR/cli_demo.vuro" "$TMP_DIR/${tgt}.o" --target "$tgt" >/dev/null
done

"$PY3" - "$SELFTEST_JSON" "$BENCH50_JSON" "$TMP_DIR" <<'PY'
import json, pathlib, struct, sys

st = json.loads(sys.argv[1])
b50 = json.loads(sys.argv[2])
d = pathlib.Path(sys.argv[3])
assert st["status"] == "ok" and st["targets_verified"] == 4 and st["cc_invocations"] == 0
assert b50["status"] == "ok" and b50["modules"] == 50 and b50["cc_invocations"] == 0
assert b50["total_ms"] < 200.0, f"50-module bench exceeded 200ms: {b50}"

darwin = (d / "aarch64-apple-darwin.o").read_bytes()
assert struct.unpack_from("<I", darwin, 0)[0] == 0xfeedfacf
win = (d / "x86_64-pc-windows-msvc.o").read_bytes()
assert struct.unpack_from("<H", win, 0)[0] == 0x8664
lx64 = (d / "x86_64-unknown-linux-gnu.o").read_bytes()
assert lx64[:5] == b"\x7fELF\x02" and struct.unpack_from("<H", lx64, 18)[0] == 62
la64 = (d / "aarch64-unknown-linux-gnu.o").read_bytes()
assert la64[:5] == b"\x7fELF\x02" and struct.unpack_from("<H", la64, 18)[0] == 183

print(f"[PASS 5/5] 4-target Mach-O/PE/ELF headers verified | 50-module compile={b50['total_ms']:.2f} ms (< 200 ms)")
PY

echo "=== [V2-AOT-01] GATE PASSED (EXIT 0) ==="
