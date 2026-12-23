#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-PLT-03 — Stackless async/await Lowering, Linear Handle Liveness & 500-Task Structured Cancel Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/vuro_v20_async"
GATE_PATH="$REPO_ROOT/verify/gates/V2-PLT-03.sh"

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 with tomllib required" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [V2-PLT-03] Stackless async/await, Linear Liveness & 500-Task Structured Concurrency Gate ==="

# 1. File inventory, SPDX, zero external crates, zero leaf refs, zero host paths & LOC < 4800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/ast_parser.rs",
    crate_dir / "src/linear_checker.rs",
    crate_dir / "src/fsm_lowering.rs",
    crate_dir / "src/executor.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/async_statemachine_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

leaf_pat = re.compile(bytes.fromhex("746172676574732f").decode())
host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    assert not leaf_pat.search(txt), f"DAG boundary violation in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_v20_async"
for k, v in manifest.get("dependencies", {}).items():
    assert isinstance(v, dict) and "path" in v and "version" not in v, f"non-local dep {k}: {v}"
assert total_loc < 4800, f"V2-PLT-03 LOC budget exceeded: {total_loc} >= 4800"
print(f"[PASS 1/3] Inventory, SPDX, 0 external deps, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4800)")
PY

# 2. Zero-warning release test suite (including 500 concurrent OS NetReactor TCP/timer/channel tasks & static rejections)
RUSTFLAGS="-D warnings" cargo test --manifest-path "$REPO_ROOT/Cargo.toml" -p vuro_v20_async --release -- --test-threads=1 --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p vuro_v20_async --release --bin vuro-v20-async
echo "[PASS 2/3] All stackless FSM, 500-task structured cancel, Wasm parity & static negative tests passed"

# 3. Live CLI --bench-500 & negative CLI rejection of lease-across-await and @shader-with-async
BIN="$REPO_ROOT/target/release/vuro-v20-async"
BENCH_JSON="$("$BIN" --bench-500)"
echo "[INFO] --bench-500: $BENCH_JSON"

"$PY3" - "$BENCH_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok"
assert d["tasks_spawned"] == 500
assert d["leaked_handles"] == 0
assert d["double_frees"] == 0
assert d["reactor_live_sockets_after"] == 0
assert d["heap_allocs_per_poll"] == 0
assert d["tasks_cancelled"] >= 200
print(f"[PASS 3/3] Live 500-task {d['backend']} structured cancellation verified: 0 leaks, 0 double-frees, 0 open sockets, 0 heap allocs/poll")
PY

cat <<'VURO' > "$TMP_DIR/bad_lease_await.vuro"
module gate::bad_law2;
async fn f(buf: i32) -> i32 effect(async) { lease(buf) { await wait(buf); } return 0; }
VURO
if "$BIN" --check "$TMP_DIR/bad_lease_await.vuro" >/dev/null 2>&1; then
  echo "FAIL: expected static rejection of lease-across-await" >&2; exit 1
fi

cat <<'VURO' > "$TMP_DIR/bad_shader_async.vuro"
module gate::bad_law3;
@shader(workgroup = 64)
async fn k(x: i32) -> i32 effect(async) { await wait(x); return x; }
VURO
if "$BIN" --check "$TMP_DIR/bad_shader_async.vuro" >/dev/null 2>&1; then
  echo "FAIL: expected static rejection of @shader-with-async" >&2; exit 1
fi

echo "=== [V2-PLT-03] GATE PASSED (EXIT 0) ==="
