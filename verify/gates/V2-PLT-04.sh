#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-PLT-04 — Multi-File Module Graph, vuro.toml, Visibility, Cycle Rejection & BLAKE3 Incremental Cache Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/vuro_v20_modules_incr"
GATE_PATH="$REPO_ROOT/verify/gates/V2-PLT-04.sh"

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

echo "=== [V2-PLT-04] Multi-File Module Graph & BLAKE3 Incremental Compiler Cache Gate ==="

# 1. File inventory, SPDX, zero external crates, zero leaf refs, zero host paths & LOC < 4600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/blake3.rs",
    crate_dir / "src/manifest.rs",
    crate_dir / "src/graph.rs",
    crate_dir / "src/cache.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/modules_incremental_tests.rs",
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
assert manifest["package"]["name"] == "vuro_v20_modules_incr"
for k, v in manifest.get("dependencies", {}).items():
    assert isinstance(v, dict) and "path" in v and "version" not in v, f"non-local dep {k}: {v}"
assert total_loc < 4600, f"V2-PLT-04 LOC budget exceeded: {total_loc} >= 4600"
print(f"[PASS 1/3] Inventory, SPDX, 0 external deps, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4600)")
PY

# 2. Zero-warning release tests (BLAKE3 official vectors, cycle rejection, visibility, 50-module benchmark)
RUSTFLAGS="-D warnings" cargo test --manifest-path "$REPO_ROOT/Cargo.toml" -p vuro_v20_modules_incr --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p vuro_v20_modules_incr --release --bin vuro-v20-modules
echo "[PASS 2/3] BLAKE3 vectors, cycle rejection, visibility & 50-module incremental tests passed"

# 3. Live CLI --bench-50 verifying cold < 150ms, incremental single-file P95 < 20ms & byte-identical vs clean
BIN="$REPO_ROOT/target/release/vuro-v20-modules"
BENCH_JSON="$("$BIN" --bench-50)"
echo "[INFO] --bench-50: $BENCH_JSON"

"$PY3" - "$BENCH_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok"
assert d["modules"] == 50
assert d["cold_ms"] < 150.0, f"cold_ms too slow: {d['cold_ms']}"
assert d["incr_p95_ms"] < 20.0, f"incr_p95_ms too slow: {d['incr_p95_ms']}"
assert d["incr_recompiled"] == 1 and d["incr_cache_hits"] == 49
assert d["byte_identical_vs_clean"] is True
print(f"[PASS 3/3] 50-module benchmark verified: cold={d['cold_ms']:.3f}ms (<150ms), incr_p50={d['incr_p50_ms']:.3f}ms, incr_p95={d['incr_p95_ms']:.3f}ms (<20ms), byte-identical={d['byte_identical_vs_clean']}")
PY
echo "=== [V2-PLT-04] GATE PASSED (EXIT 0) ==="
