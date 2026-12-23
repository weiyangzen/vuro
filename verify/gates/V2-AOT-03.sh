#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-AOT-03 — 10,000-Trace Cross-Backend Differential Conformance (RefEval/Wasm32/C11/Native AOT) & ASan/UBSan Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/native_aot/diff_fuzz_conformance"
GATE_PATH="$REPO_ROOT/verify/gates/V2-AOT-03.sh"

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
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required for C11/ASan/UBSan parity" >&2; exit 1; }

echo "=== [V2-AOT-03] 10,000-Trace Cross-Backend Differential Conformance & ASan/UBSan Gate ==="

# 1. Inventory, SPDX, zero host paths & LOC < 4000
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/generator.rs",
    crate_dir / "src/runner.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/diff_fuzz_10k_tests.rs",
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
assert manifest["package"]["name"] == "vuro_aot_diff_fuzz"
assert total_loc < 4000, f"V2-AOT-03 LOC budget exceeded: {total_loc} >= 4000"
print(f"[PASS 1/3] Inventory, SPDX, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4000)")
PY

# 2. Zero-warning release build & 10,000-trace 4-backend differential conformance test
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-diff-fuzz
echo "[PASS 2/3] 10,000-trace RefEval==Wasm32==C11==NativeAOT + ASan/UBSan + --verify-ir suite passed"

# 3. Live CLI smoke verification with independent seed
BIN="$CARGO_TARGET_DIR/release/vuro-diff-fuzz"
CLI_JSON="$("$BIN" --traces 500 --seed 99887766)"
echo "[INFO] vuro-diff-fuzz CLI: $CLI_JSON"
"$PY3" - "$CLI_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok" and d["total_traces"] == 500
assert d["divergences"] == 0 and d["ub_errors"] == 0 and d["native_aot_cc_invocations"] == 0
print(f"[PASS 3/3] Live CLI independent-seed run verified: {d['total_traces']} traces, 0 divergences, 0 UB in {d['elapsed_ms']:.1f}ms")
PY

echo "=== [V2-AOT-03] GATE PASSED (EXIT 0) ==="
