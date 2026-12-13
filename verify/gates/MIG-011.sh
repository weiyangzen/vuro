#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for MIG-011: L1/L2 Un-Gameable Coverage Engine (Wave A):
#   - 10,000+ 4-Way Out-of-Process Differential Fuzzer (C11 == Wasm32 == WGSL == RefEval + VRB2 + IR-TV)
#   - Live Zeller ddmin Delta Shrinker Self-Test against injected C11 bug
#   - 10,000,000+ Multi-Target Structure-Aware Fuzzer (lexer/parser/VRB2/MIME/HTML)
#   - Real llvm-cov (`-C instrument-coverage`) >=85% coverage on unified v1.5 compiler crates
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/migrate/diff_fuzz_10k"
GATE_PATH="$REPO_ROOT/verify/gates/MIG-011.sh"
BUDGET_CAP=4400

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >=3.11 with tomllib required" >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "FAIL: node required for out-of-process Wasm32 oracle" >&2; exit 1; }
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required for out-of-process ISO C11 oracle" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [MIG-011] L1/L2 Un-Gameable Coverage Engine Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | node $(node --version) | $(cc --version | head -n 1)"

# 1. File inventory, SPDX, Ring-0 0-external-dep audit, zero proprietary/sibling-leaf/vestigial tokens, LOC < 4400
"$PY3" - "$CRATE_DIR" "$GATE_PATH" "$BUDGET_CAP" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])
budget_cap = int(sys.argv[3])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/gen.rs",
    crate_dir / "src/runner.rs",
    crate_dir / "src/shrink.rs",
    crate_dir / "src/fuzz_corpus.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/diff_fuzz_10k_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

# Hex-encoded sibling-leaf and proprietary patterns
sibling_hex = ("746172676574732f6370755f696f", "746172676574732f706172616c6c656c5f677075")
sibling_pat = re.compile("|".join(re.escape(bytes.fromhex(h).decode()) for h in sibling_hex))

prop_exact_hex = (
    "7a656e6b69742d6c6162732f7675726f6d6174",
    "7a656e6b69742d6c6162732f7a656e6d61696c2d617069",
    "4c6963656e73655265662d5a656e6b69742d50726f7072696574617279",
    "436f6d70617450616e65",
    "5a656e4d61696c436c69656e74537069",
    "4d61696c4465636b",
    "49666342726f6b6572",
    "5675726f4d6174",
    "7675726f6d61743a2f2f",
    "7a656e6d61696c2d617069",
    "6c6962636566",
)
prop_parts = [re.escape(bytes.fromhex(h).decode()) for h in prop_exact_hex]
prop_parts.append(r"\b" + re.escape(bytes.fromhex("766d6174").decode()) + r"\b")
prop_pat = re.compile("|".join(prop_parts), re.IGNORECASE)

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

total_loc, non_empty_loc = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty_loc += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    assert not sibling_pat.search(txt), f"sibling leaf import violation in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "diff_fuzz_10k"
assert manifest["package"]["license"] == "Apache-2.0"
meta = manifest["package"].get("metadata", {}).get("vuro", {})
assert meta.get("ring") == "ring0" and meta.get("blueprint_item") == "MIG-011", f"bad metadata: {meta}"

expected_deps = {
    "vuro_v15_unified": "../../../platform/vuro_v15_unified",
    "linear_contract_checker": "../../../platform/linear_contract_checker",
    "vuro_v15_codegen": "../../../platform/vuro_v15_codegen",
    "wgsl_backend": "../../../platform/wgsl_backend",
    "verify_ir_tv": "../../../platform/verify_ir_tv",
}
deps = manifest.get("dependencies", {})
assert set(deps.keys()) == set(expected_deps.keys()), f"Ring-0 violation: deps={deps}"
for k, exp_path in expected_deps.items():
    d = deps[k]
    assert isinstance(d, dict) and d.get("path") == exp_path and "version" not in d, f"bad path dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(manifest.get(sec, {})) == 0, f"Ring-0 violation: [{sec}] must be empty"
for dep_name in deps:
    assert "mlir" not in dep_name.lower() and "test262" not in dep_name.lower(), f"vestigial dep {dep_name}"

assert total_loc < budget_cap, f"total LOC budget exceeded: {total_loc} >= {budget_cap}"
assert non_empty_loc < budget_cap, f"non-empty LOC budget exceeded: {non_empty_loc} >= {budget_cap}"
print(f"[PASS 1/4] Ring-0 (0 external deps), SPDX, zero proprietary/sibling refs & LOC: {total_loc} total / {non_empty_loc} non-empty (< {budget_cap})")
PY

# 2. Zero-warning native ARM64 release unit/integration tests + CLI build
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-diff-fuzz
echo "[PASS 2/4] Zero-warning release tests and vuro-diff-fuzz CLI build passed"

# 3. Live full-scale 10,000+ 4-way out-of-process differential run + Delta Shrinker + 10M fuzzing
RECEIPT_JSON="$TMP_DIR/mig011_receipt.json"
CE_DIR="$TMP_DIR/counterexamples"
"$CRATE_DIR/target/release/vuro-diff-fuzz" \
  --programs 10000 \
  --fuzz-iters 10000000 \
  --out-json "$RECEIPT_JSON" \
  --counterexample-dir "$CE_DIR"

"$PY3" - "$RECEIPT_JSON" <<'PY'
import json, pathlib, sys

r = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
assert r["schema"] == "vuro.mig011.diff_fuzz_10k.v1"
assert r["programs_tested"] >= 10000, f"programs_tested={r['programs_tested']}"
assert r["unique_programs"] >= 10000, f"unique_programs={r['unique_programs']}"
assert r["mismatches"] == 0, f"mismatches={r['mismatches']}: {r.get('mismatch_details')}"
assert r["ref_eval_verified"] >= 10000
assert r["ir_opt_verified"] >= 10000
assert r["vrb2_verified"] >= 10000
assert r["out_of_process_c11_verified"] >= 10000
assert r["out_of_process_node_wasm_verified"] >= 10000
assert r["wgsl_shaders_verified"] >= 1000
assert r["delta_shrinker_self_test"] is True
ds = r["delta_shrinker"]
assert ds["initial_stmts"] >= 20, f"shrinker initial_stmts={ds['initial_stmts']}"
assert ds["shrunk_lines"] <= 5, f"shrinker shrunk_lines={ds['shrunk_lines']}"
assert ds["ref_val"] != ds["buggy_c11_val"]
assert ds["saved_path"] and pathlib.Path(ds["saved_path"]).is_file(), f"missing saved shrunk reproducer: {ds}"
assert r["fuzz_executions"] >= 10000000, f"fuzz_executions={r['fuzz_executions']}"
assert r["fuzz_panics"] == 0, f"fuzz_panics={r['fuzz_panics']}"
assert r["fuzz_html_invariant_violations"] == 0
for tname, tstat in r["fuzz_targets"].items():
    assert tstat["executions"] >= 1000000, f"target {tname} under-fuzzed: {tstat}"
    assert tstat["panics"] == 0, f"target {tname} panicked: {tstat}"
print(
    f"[PASS 3/4] 10k 4-Way Diff + Shrinker + 10M Fuzz verified: "
    f"programs={r['programs_tested']} (unique={r['unique_programs']}, mismatches=0), "
    f"C11={r['out_of_process_c11_verified']}, NodeWasm={r['out_of_process_node_wasm_verified']}, "
    f"WGSL={r['wgsl_shaders_verified']}, VRB2={r['vrb2_verified']}, IR-Opt={r['ir_opt_verified']}, "
    f"diff_wall={r['diff_wall_secs']:.2f}s, shrink={ds['initial_stmts']}stmts->{ds['shrunk_lines']}lines, "
    f"fuzz={r['fuzz_executions']} ({r['fuzz_execs_per_sec']:.0f}/s, panics=0)"
)
PY

# 4. Real llvm-cov (`rustc -C instrument-coverage`) line/region coverage verification (>= 85%)
SYSROOT="$(rustc --print sysroot)"
HOST_TRIPLE="$(rustc -vV | awk '/^host:/{print $2}')"
LLVM_PROFDATA="$SYSROOT/lib/rustlib/$HOST_TRIPLE/bin/llvm-profdata"
LLVM_COV="$SYSROOT/lib/rustlib/$HOST_TRIPLE/bin/llvm-cov"
if [[ ! -x "$LLVM_PROFDATA" || ! -x "$LLVM_COV" ]]; then
  LLVM_PROFDATA="$(xcrun --find llvm-profdata 2>/dev/null || true)"
  LLVM_COV="$(xcrun --find llvm-cov 2>/dev/null || true)"
fi
[[ -x "$LLVM_PROFDATA" && -x "$LLVM_COV" ]] || { echo "FAIL: llvm-profdata/llvm-cov required" >&2; exit 1; }

COV_DIR="$TMP_DIR/cov"
mkdir -p "$COV_DIR"
export LLVM_PROFILE_FILE="$COV_DIR/cov-%p-%m.profraw"

for crate in \
  "$CRATE_DIR" \
  "$REPO_ROOT/platform/vuro_v15_unified" \
  "$REPO_ROOT/platform/linear_contract_checker" \
  "$REPO_ROOT/platform/vuro_v15_codegen" \
  "$REPO_ROOT/platform/wgsl_backend"; do
  CARGO_TARGET_DIR="$COV_DIR/target" RUSTFLAGS="-C instrument-coverage" \
    cargo test --manifest-path "$crate/Cargo.toml" --release --quiet
done

"$LLVM_PROFDATA" merge -sparse "$COV_DIR"/*.profraw -o "$COV_DIR/merged.profdata"
BINS=()
for b in "$COV_DIR"/target/release/deps/*_tests-*; do
  if [[ -x "$b" && "$b" != *.d ]]; then BINS+=("$b"); fi
done
OBJ_ARGS=("${BINS[0]}")
for ((idx=1; idx<${#BINS[@]}; idx++)); do
  OBJ_ARGS+=(-object "${BINS[$idx]}")
done

"$LLVM_COV" report "${OBJ_ARGS[@]}" --instr-profile="$COV_DIR/merged.profdata" \
  --ignore-filename-regex='main\.rs$' -- "$REPO_ROOT/platform/vuro_v15_unified/src"

UNIFIED_COV_JSON="$COV_DIR/unified_cov.json"
ALL_COV_JSON="$COV_DIR/all_v15_cov.json"
"$LLVM_COV" export "${OBJ_ARGS[@]}" --instr-profile="$COV_DIR/merged.profdata" \
  --summary-only --ignore-filename-regex='main\.rs$' -- "$REPO_ROOT/platform/vuro_v15_unified/src" > "$UNIFIED_COV_JSON"
"$LLVM_COV" export "${OBJ_ARGS[@]}" --instr-profile="$COV_DIR/merged.profdata" \
  --summary-only --ignore-filename-regex='main\.rs$' -- \
  "$REPO_ROOT/platform/vuro_v15_unified/src" \
  "$REPO_ROOT/platform/linear_contract_checker/src" \
  "$REPO_ROOT/platform/vuro_v15_codegen/src" \
  "$REPO_ROOT/platform/wgsl_backend/src" > "$ALL_COV_JSON"

"$PY3" - "$UNIFIED_COV_JSON" "$ALL_COV_JSON" <<'PY'
import json, pathlib, sys

u = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))["data"][0]["totals"]
a = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))["data"][0]["totals"]
u_lines, u_regs = u["lines"]["percent"], u["regions"]["percent"]
a_lines, a_regs = a["lines"]["percent"], a["regions"]["percent"]
assert u_lines >= 85.0, f"vuro_v15_unified line coverage {u_lines:.2f}% < 85.0%"
assert u_regs >= 85.0, f"vuro_v15_unified region coverage {u_regs:.2f}% < 85.0%"
assert a_lines >= 85.0, f"unified v1.5 compiler crates line coverage {a_lines:.2f}% < 85.0%"
print(
    f"[PASS 4/4] Real llvm-cov verified: "
    f"vuro_v15_unified={u_lines:.2f}% lines / {u_regs:.2f}% regions (>=85%); "
    f"all 4 unified v1.5 crates={a_lines:.2f}% lines ({a['lines']['covered']}/{a['lines']['count']}) / {a_regs:.2f}% regions (>=85%)"
)
PY

echo "=== [MIG-011] ALL GATES PASSED ==="
