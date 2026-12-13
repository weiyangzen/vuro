#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# M-015 — Wave A Public Launch Closure Gate (vurolang.com Show HN Release).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
export RUSTUP_TOOLCHAIN="stable-aarch64-apple-darwin"

cd "$REPO_ROOT"

echo "=== [M-015] Wave A Public Launch Closure Gate ==="

# 1. Empirical LOC budget check (< 2200) & receipt schema integrity
python3 - <<'PY'
import json, pathlib
root = pathlib.Path(".")
owned = [
    root / "verify/waves/wave_a_v15_receipt.json",
    root / "verify/gates/M-015.sh",
]
total = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
non_empty = sum(sum(1 for l in p.read_text(encoding="utf-8").splitlines() if l.strip()) for p in owned)
assert total < 2200, f"M-015 LOC budget exceeded: {total} >= 2200"
rec = json.loads((root / "verify/waves/wave_a_v15_receipt.json").read_text(encoding="utf-8"))
assert rec["blueprint_item"] == "M-015"
assert rec["truth_reset"]["proprietary_firewall_hits"] == 0
assert rec["unified_compiler_and_formal"]["PLT-030"]["mutation_kill_killed"] == 20
assert rec["unified_compiler_and_formal"]["PLT-030"]["mutation_kill_total"] == 20
assert rec["unified_compiler_and_formal"]["PLT-032"]["browser_compiler_wasm_gzip9_bytes"] < 1572864
assert rec["wave_a_flagships"]["MIG-011_coverage_engine"]["programs_tested"] >= 10000
assert rec["wave_a_flagships"]["MIG-011_coverage_engine"]["mismatches"] == 0
assert rec["wave_a_flagships"]["MIG-011_coverage_engine"]["fuzz_executions"] >= 10000000
assert rec["wave_a_flagships"]["MIG-011_coverage_engine"]["llvm_cov_4_unified_crates_lines_pct"] >= 85.0
assert rec["wave_a_flagships"]["CIO-007_hero2_100_sandbox_race"]["redteam_escapes"] == 0
assert rec["wave_a_flagships"]["GPU-005_metal_webgpu_oracle"]["oracle_mismatches"] == 0
for gate in [
    "M-014", "PLT-027", "PLT-028", "PLT-029", "PLT-030", "PLT-031", "PLT-032", "PLT-033",
    "CIO-007", "GPU-005", "MIG-011", "MIG-012",
]:
    gp = root / "verify/gates" / f"{gate}.sh"
    assert gp.is_file(), f"Missing Wave A gate: {gp}"
assert (root / "verify/repro_all_v33.sh").is_file()
assert (root / "targets/migrate/hero1_vurolang_playground/WHERE_VURO_LOSES.md").is_file()
print(f"[PASS 1/4] M-015 receipt & inventory valid | owned LOC={total} total / {non_empty} non-empty (< 2200)")
PY

# 2. Truth reset, Ring-0/Ring-1 SPDX & zero-proprietary firewall
bash verify/gates/M-014.sh >/dev/null
echo "[PASS 2/4] M-014 Truth Reset, Ring-0/Ring-1 SPDX & zero-proprietary firewall green"

# 3. Live 20/20 Compiler Mutation-Kill & Lean 4 TV selftest + Browser Compiler size check
SELFTEST_JSON="$("$REPO_ROOT/platform/verify_ir_tv/target/release/vuro-verify-ir" --selftest)"
python3 - "$SELFTEST_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok" and d["mutants_killed"] == 20 and d["mutants_total"] == 20 and d["lean_axioms_clean"]
print(f"[PASS 3/4] PLT-030 live selftest verified: 20/20 mutants killed, Lean 4 clean axioms, {d['verified_fns']} verified / {d['skipped_fns']} honest SKIPPED")
PY

# 4. Live 1-command reproducibility harness + anti-gaming receipt linter
bash verify/repro_all_v33.sh >/dev/null
echo "[PASS 4/4] Live verify/repro_all_v33.sh (browser compiler <1.5MiB, Hero 1 ABBA/BAAB CRC32, anti-gaming linter 8/8) PASS"

echo "=== [M-015] WAVE A CLOSURE PASSED (EXIT 0) ==="
