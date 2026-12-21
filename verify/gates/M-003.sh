#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_EXEC="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"
export PATH="$HOME/.elan/bin:$PATH"

OUT_RECEIPT="$REPO_ROOT/verify/waves/wave2_receipt.json"
CERT_OUT="$REPO_ROOT/formal/StackCert.lean"
mkdir -p "$(dirname "$OUT_RECEIPT")" "$(dirname "$CERT_OUT")"

echo "=== [M-003] Wave 2 Full-Spectrum Closure Gate ==="

# 1. Refresh Gantt and verify all b3ehive stack invariants + boundaries + lessons + b3elean
python3 "$B3_EXEC/render_stack_gantt.py" "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT"
"$REPO_ROOT/verify/scripts/check_stack.sh"

# 2. Emit persistent Lean 4 kernel certificate formal/StackCert.lean and audit axioms directly
B3ELEAN_CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/b3ehive/b3elean"
B3ELEAN_EXE="$B3ELEAN_CACHE/.lake/build/bin/b3elean"
TMP_IR="$(mktemp /tmp/vuro_stack_ir_XXXXXX.json)"
trap 'rm -f "$TMP_IR"' EXIT
python3 "$B3_EXEC/validate_blueprint_stack.py" export-ir "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT" -o "$TMP_IR"
"$B3ELEAN_EXE" check "$TMP_IR"
"$B3ELEAN_EXE" cert "$TMP_IR" -o "$CERT_OUT"
(cd "$B3ELEAN_CACHE" && lake env lean -DwarningAsError=true "$CERT_OUT") | tee /tmp/vuro_stack_cert_audit.txt
grep -q "cert_stack_certified" /tmp/vuro_stack_cert_audit.txt
rm -f /tmp/vuro_stack_cert_audit.txt
echo "[OK] Persistent Lean 4 StackCert.lean emitted & kernel-verified ($CERT_OUT)"

# 3. Re-run canon gate (M-001), Wave 1 gate (M-002), and VURO Lean 4 formal soundness oracle (PLT-002)
"$REPO_ROOT/verify/gates/M-001.sh"
"$REPO_ROOT/verify/gates/M-002.sh"
"$REPO_ROOT/verify/gates/PLT-002.sh"

# 4. Audit 20/20 [x] closure, frozen oracle_contract_sha256, and all 8 full-spectrum workload receipts (W1-W8 + diff fuzz)
python3 - "$REPO_ROOT" "$TMP_IR" "$OUT_RECEIPT" "$CERT_OUT" <<'PY'
import hashlib, json, math, pathlib, sys
from datetime import datetime, timezone

root = pathlib.Path(sys.argv[1])
ir = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))
out_path = pathlib.Path(sys.argv[3])
cert_path = pathlib.Path(sys.argv[4])

nodes = ir["nodes"]
assert len(nodes) == 20, f"Expected 20 stack items, got {len(nodes)}"
not_accepted = [f"{n['blueprint_id']}#{n['item_id']}({n['state']})" for n in nodes if n["state"] != "accepted"]
assert not not_accepted, f"Unaccepted items remain: {not_accepted}"

contract_path = root / "docs/oracle_contract.md"
contract_sha = hashlib.sha256(contract_path.read_bytes()).hexdigest()

receipt_paths = {
    "W1_W2_W4": root / "targets/cpu_io/edge_pack/w1_w2_w4_receipt_sansha249.json",
    "W3_W5": root / "targets/cpu_io/codecs/w3_w5_receipt_sansha249.json",
    "W6": root / "targets/parallel_gpu/multicore/w6_receipt_sansha249.json",
    "W7": root / "targets/parallel_gpu/gpu_offload/w7_receipt_sansha249.json",
    "W8": root / "targets/migrate/cross_dist/w8_cross_receipt_sansha249.json",
    "DIFF_FUZZ": root / "targets/migrate/diff_fuzz/diff_fuzz_receipt_sansha249.json",
}
for k, p in receipt_paths.items():
    assert p.is_file(), f"Missing {k} receipt: {p}"

r_edge = json.loads(receipt_paths["W1_W2_W4"].read_text(encoding="utf-8"))
r_codecs = json.loads(receipt_paths["W3_W5"].read_text(encoding="utf-8"))
r_w6 = json.loads(receipt_paths["W6"].read_text(encoding="utf-8"))
r_w7 = json.loads(receipt_paths["W7"].read_text(encoding="utf-8"))
r_w8 = json.loads(receipt_paths["W8"].read_text(encoding="utf-8"))
r_fuzz = json.loads(receipt_paths["DIFF_FUZZ"].read_text(encoding="utf-8"))

for name, rec in (("W1_W2_W4", r_edge), ("W3_W5", r_codecs), ("W6", r_w6), ("W7", r_w7)):
    assert rec["aggregate"]["all_correctness_passed"] is True, f"{name}: correctness failed"
    assert rec["identity"]["oracle_contract_sha256"] == contract_sha, f"{name}: contract SHA mismatch"

arm_specs = [
    ("W1", r_edge, 20.0),
    ("W2", r_edge, 15.0),
    ("W3", r_codecs, 8.0),
    ("W4", r_edge, 20.0),
    ("W5", r_codecs, 12.0),
    ("W6", r_w6, 18.0),
    ("W6_pool", r_w6, 6.0),
    ("W7", r_w7, 150.0),
]

workloads_out = {}
gms = []
for wid, rec, req in arm_specs:
    st = rec["workloads"][wid]["stats"]
    ci_lo, ci_hi = st["speedup"]["ci95"]
    gm = st["speedup"]["geomean"]
    assert st["correctness_passed"] is True, f"{wid}: parity failed"
    assert st["n_valid_pairs"] >= 7, f"{wid}: n_valid_pairs < 7"
    assert st["paired_diff"]["excludes_zero"] is True, f"{wid}: CI includes 0"
    assert ci_lo >= req, f"{wid}: CI lower {ci_lo:.3f}x < {req:.1f}x"
    gms.append(gm)
    workloads_out[wid] = {
        "metric": rec["workloads"][wid]["primary_metric"],
        "v8_mean": round(st["baseline_stats"]["mean"], 4),
        "vuro_mean": round(st["candidate_stats"]["mean"], 4),
        "geomean_speedup": round(gm, 3),
        "ci95": [round(ci_lo, 3), round(ci_hi, 3)],
        "target_min": req,
        "pairs_n": st["n_valid_pairs"],
        "verdict": st["verdict"],
        "correctness_passed": True,
    }

dev = r_w8["dev_stats"]
rel = r_w8["release_stats"]
assert dev["trials_n"] >= 7 and dev["ci95_upper_s"] < 1.5
assert rel["trials_n"] >= 7 and rel["ci95_upper_s"] < 6.0
workloads_out["W8"] = {
    "loc": r_w8["loc"],
    "modules": r_w8["modules"],
    "functions": r_w8["fns"],
    "threads": r_w8["cpu_threads"],
    "dev_mean_s": round(dev["mean_s"], 4),
    "dev_ci95_upper_s": round(dev["ci95_upper_s"], 4),
    "dev_budget_s": 1.5,
    "release_mean_s": round(rel["mean_s"], 4),
    "release_ci95_upper_s": round(rel["ci95_upper_s"], 4),
    "release_budget_s": 6.0,
    "verdict": "VALID_GAIN",
}

assert r_fuzz["passed_cases"] == r_fuzz["total_cases"] and r_fuzz["total_cases"] >= 60 and r_fuzz["mismatch_count"] == 0

overall_gm = math.exp(sum(math.log(x) for x in gms) / len(gms))
wave2 = {
    "schema_version": "vuro-wave-receipt/v1",
    "wave": "Wave2_M-003_FullSpectrum",
    "generated_at_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "stack_closure": {"accepted": 20, "submitted": 0, "open": 0, "edges": len(ir["edges"])},
    "formal_certification": {
        "b3elean_stack_cert": "formal/StackCert.lean",
        "b3elean_stack_cert_sha256": hashlib.sha256(cert_path.read_bytes()).hexdigest(),
        "vuro_formal_oracle": "lean:VuroFormal.core_soundness",
        "axioms_allowlist": ["propext", "Classical.choice", "Quot.sound"],
    },
    "oracle_contract_sha256": contract_sha,
    "host": r_edge["identity"]["hostname"],
    "cpu_model": r_edge["identity"]["cpu_model"],
    "gpu_model": r_w7["identity"]["gpu_model"],
    "node_v8_version": r_edge["identity"]["node_ver"],
    "overall_8arm_geomean_vs_v8": round(overall_gm, 3),
    "workloads": workloads_out,
    "differential_fuzz": {
        "cases": r_fuzz["total_cases"],
        "passed": r_fuzz["passed_cases"],
        "mismatches": r_fuzz["mismatch_count"],
        "median_speedup": r_fuzz["speedup_summary"]["median_speedup"],
        "soa_pipeline_geomean": r_fuzz["family_geomean_speedup"]["soa_pipeline"],
    },
    "source_receipts": {
        k: {
            "path": str(p.relative_to(root)),
            "sha256": hashlib.sha256(p.read_bytes()).hexdigest(),
        }
        for k, p in receipt_paths.items()
    },
}
tmp = out_path.with_suffix(".json.tmp")
tmp.write_text(json.dumps(wave2, indent=2) + "\n", encoding="utf-8")
tmp.replace(out_path)

print("==========================================================================")
print(f"M-003 WAVE 2 FULL-SPECTRUM CLOSURE PASSED — 20/20 [x] | OVERALL 8-ARM GEOMEAN: {overall_gm:.2f}x vs Node V8")
for wid in ("W1", "W2", "W3", "W4", "W5", "W6", "W6_pool", "W7"):
    w = workloads_out[wid]
    print(f"  {wid:8s}: {w['geomean_speedup']:7.2f}x  95%CI=[{w['ci95'][0]:.2f}x, {w['ci95'][1]:.2f}x]  (target >= {w['target_min']:.1f}x)  PASS")
print(f"  {'W8':8s}: Dev={workloads_out['W8']['dev_mean_s']:.3f}s (<1.5s), Release={workloads_out['W8']['release_mean_s']:.3f}s (<6.0s)  PASS")
print(f"  DiffFuzz: {r_fuzz['passed_cases']}/{r_fuzz['total_cases']} parity PASS (0 mismatches), SoA geomean={r_fuzz['family_geomean_speedup']['soa_pipeline']:.2f}x")
print("==========================================================================")
PY
