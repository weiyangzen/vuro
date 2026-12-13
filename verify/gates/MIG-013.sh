#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SUITE_DIR="$REPO_ROOT/targets/migrate/vuroeval_50"
LLMS_TXT="$REPO_ROOT/docs/llms.txt"
GATE_PATH="$REPO_ROOT/verify/gates/MIG-013.sh"
VURO_BIN="$REPO_ROOT/platform/vuro_cli_web_compiler/target/release/vuro"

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
[[ -n "$PY3" ]] || { echo "FAIL: python >=3.11 required" >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "FAIL: node required for Wasm32 & TypeScript verification" >&2; exit 1; }
command -v rustc >/dev/null 2>&1 || { echo "FAIL: rustc required for Rust reference verification" >&2; exit 1; }

if [[ ! -x "$VURO_BIN" ]]; then
  echo "[INFO] Building unified Ring-0 vuro CLI..."
  RUSTFLAGS="-D warnings" cargo build --manifest-path "$REPO_ROOT/platform/vuro_cli_web_compiler/Cargo.toml" --release --bin vuro
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [MIG-013] Hero 5 Split-Screen (<15 ms) + VuroEval-50 + Symmetric pass@3 Multi-LLM Harness + <4 KB docs/llms.txt Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $("$VURO_BIN" --version) | node $(node --version) | $(rustc --version)"

# 1. File inventory, SPDX headers, zero external/GPL deps (Python stdlib AST check), zero proprietary tokens, <4400 LOC & <4KB llms.txt
"$PY3" - "$SUITE_DIR" "$LLMS_TXT" "$GATE_PATH" <<'PY'
import ast, pathlib, re, sys

suite_dir = pathlib.Path(sys.argv[1])
llms_txt = pathlib.Path(sys.argv[2])
gate_path = pathlib.Path(sys.argv[3])

required = [
    llms_txt,
    gate_path,
    suite_dir / "README.md",
    suite_dir / "tasks_50.json",
    suite_dir / "eval_harness.py",
    suite_dir / "run_vuroeval50.py",
    suite_dir / "hero5/verify_hero5.py",
    suite_dir / "hero5/bug1_bounds_bad.vuro",
    suite_dir / "hero5/bug1_bounds_fixed.vuro",
    suite_dir / "hero5/bug1_bounds_ts.mts",
    suite_dir / "hero5/bug2_lease_bad.vuro",
    suite_dir / "hero5/bug2_lease_fixed.vuro",
    suite_dir / "hero5/bug2_lease_ts.mts",
    suite_dir / "hero5/bug3_shared_bad.vuro",
    suite_dir / "hero5/bug3_shared_fixed.vuro",
    suite_dir / "hero5/bug3_shared_ts.mts",
    suite_dir / "hero5/bug4_effect_bad.vuro",
    suite_dir / "hero5/bug4_effect_fixed.vuro",
    suite_dir / "hero5/bug4_effect_ts.mts",
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

llms_bytes = llms_txt.stat().st_size
assert llms_bytes <= 4096, f"docs/llms.txt exceeded 4096 bytes: {llms_bytes}"

forbidden_hex = (
    "7675726f6d6174", "7a656e6d61696c", "7a6d61696c",
    "636f6d70617470616e65", "6d61696c6465636b", "69666362726f6b6572",
    "7a656e6b69742d6c616273", "6c6963656e73657265662d7a656e6b6974", "6c6962636566",
)
prop_pat = re.compile(
    "|".join(re.escape(bytes.fromhex(h).decode()) for h in forbidden_hex)
    + r"|\b" + re.escape(bytes.fromhex("766d6174").decode()) + r"\b",
    re.IGNORECASE,
)

owned = [
    p for p in sorted(suite_dir.rglob("*"))
    if p.is_file() and "__pycache__" not in p.parts and "target" not in p.parts
] + [llms_txt, gate_path]

stdlib = set(sys.stdlib_module_names)
total_loc, non_empty_loc = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty_loc += sum(1 for l in lines if l.strip())
    if fp.suffix in (".py", ".vuro", ".mts", ".sh"):
        assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"
    if fp.suffix == ".py":
        tree = ast.parse(txt, filename=str(fp))
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                for alias in node.names:
                    top = alias.name.split(".")[0]
                    assert top in stdlib, f"non-stdlib Python dep `{top}` in {fp}"
            elif isinstance(node, ast.ImportFrom) and node.module:
                top = node.module.split(".")[0]
                assert top in stdlib, f"non-stdlib Python dep `{top}` in {fp}"

assert total_loc < 4400, f"total LOC budget exceeded: {total_loc} >= 4400"
assert non_empty_loc < 4400, f"non-empty LOC budget exceeded: {non_empty_loc} >= 4400"
print(f"[OK] Inventory, SPDX, 0 external/GPL deps, 0 proprietary tokens, docs/llms.txt={llms_bytes}B (<=4096B) & LOC={total_loc} total / {non_empty_loc} non-empty (<4400)")
PY

# 2. Hero 5 Split-Screen Proof (4/4 bugs caught statically by vuro check --json in <15 ms + 4/4 fixed + 4/4 live Node TS counterexamples)
"$PY3" "$SUITE_DIR/hero5/verify_hero5.py" --repo-root "$REPO_ROOT" --vuro "$VURO_BIN" --out "$TMP_DIR/hero5_receipt.json" > /dev/null
"$PY3" - "$TMP_DIR/hero5_receipt.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1], encoding="utf-8"))
assert r["status"] == "ok", f"Hero 5 failed: {r}"
assert r["bugs_caught_statically"] == 4
assert r["fixed_verified"] == 4
assert r["ts_counterexamples_verified"] == 4
assert r["max_vuro_check_ms"] < 15.0
print(f"[OK] Hero 5 live split-screen verified: 4/4 bugs caught statically (max {r['max_vuro_check_ms']:.3f} ms < 15 ms), 4/4 fixed (RefEval==Wasm32), 4/4 Node TS counterexamples reproduced")
for c in r["cases"]:
    vb = c["vuro_bad"]
    print(f"     - {c['id']}: {vb['caught_code']} in {vb['compiler_ms']:.3f} ms | fixed Ref==Wasm={c['vuro_fixed']['ref_output']} | TS static_err=false")
PY

# 3. VuroEval-50 Live 50-Task Multi-Language Oracle Gate (docs/llms.txt examples + 50/50 Vuro Ref==Wasm + 4/4 WGSL + 50/50 TS + 50/50 Rust)
"$PY3" "$SUITE_DIR/eval_harness.py" --repo-root "$REPO_ROOT" --vuro "$VURO_BIN" --out "$TMP_DIR/vuroeval50_receipt.json" > /dev/null
"$PY3" - "$TMP_DIR/vuroeval50_receipt.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1], encoding="utf-8"))
assert r["status"] == "ok", f"VuroEval-50 failed: {r}"
ll = r["llms_txt"]
assert ll["status"] == "ok" and ll["bytes"] <= 4096 and ll["keywords_present"] == 18 and ll["worked_examples_compiled"] == 3
vl = r["vuro_live"]
assert vl["passed"] == 50 and vl["total"] == 50 and vl["max_check_ms"] < 15.0
assert vl["wgsl_shaders_checked"] == 4 and vl["wgsl_shaders_passed"] == 4
assert r["typescript_live"]["passed"] == 50 and r["rust_live"]["passed"] == 50
assert r["zig_status"]["references_present"] == 50
print(f"[OK] docs/llms.txt verified: {ll['bytes']} B, 18/18 keywords, 3/3 live-compiled examples")
print(f"[OK] VuroEval-50 live oracle verified: Vuro 50/50 (Ref==Wasm32, max check {vl['max_check_ms']:.3f} ms < 15 ms, {vl['total_static_proven']} StaticProven, {vl['total_elided_bounds']} elided bounds, avg {vl['avg_wasm_bytes']}B .wasm, 4/4 WGSL) | TS 50/50 | Rust 50/50 | Zig 50/50 refs ({r['zig_status']['zig_runtime']})")
PY

# 4. Symmetric pass@3 Multi-LLM Harness --self-test & Honest Pending-API-Keys Check
"$PY3" "$SUITE_DIR/run_vuroeval50.py" --repo-root "$REPO_ROOT" --vuro "$VURO_BIN" --self-test --out-dir "$TMP_DIR/harness_st" > /dev/null
"$PY3" "$SUITE_DIR/run_vuroeval50.py" --repo-root "$REPO_ROOT" --vuro "$VURO_BIN" --live --allow-pending --limit 1 --out-dir "$TMP_DIR/harness_live" > /dev/null
"$PY3" - "$TMP_DIR/harness_st/selftest_summary.json" "$TMP_DIR/harness_st/selftest_transcript.jsonl" "$TMP_DIR/harness_live/live_summary.json" <<'PY'
import json, pathlib, sys
st = json.load(open(sys.argv[1], encoding="utf-8"))
lines = [json.loads(l) for l in pathlib.Path(sys.argv[2]).read_text(encoding="utf-8").splitlines() if l.strip()]
live = json.load(open(sys.argv[3], encoding="utf-8"))

assert st["status"] == "ok" and st["selftest_scenarios_passed"] == 7
assert st["selftest_jsonl_schema"]["schema_valid"] is True and len(lines) == st["selftest_total_attempts"]
seen_codes = {c for row in lines for c in row["compiler_diag_codes"]}
for expected_code in ("E_BOUNDS_PROVEN_OOB", "E_LEASE_MUTATION_OR_DETACH", "E_SHARED_NON_ATOMIC_WRITE", "E_TRANSITIVE_IMPURE_CALL", "E0384", "RUNTIME_NAN_OOB"):
    assert expected_code in seen_codes, f"missing expected feedback diagnostic `{expected_code}` in self-test JSONL: {seen_codes}"

any_key_set = any(v == "SET" for v in live["api_keys"].values())
if not any_key_set:
    assert live["live_frontier_llm_runs"] == "PENDING_API_KEYS", f"expected PENDING_API_KEYS: {live}"
    assert "results" not in live, "fabricated live LLM scores detected despite absent API keys!"
else:
    assert live["live_frontier_llm_runs"] == "EXECUTED"

print(f"[OK] Symmetric pass@3 harness verified: 7/7 deterministic compiler-feedback scenarios ({len(lines)} JSONL records, {st['total_fixture_tokens']} tokens) | live_frontier_llm_runs={live['live_frontier_llm_runs']}")
PY

echo "=== [MIG-013] PASS ==="
