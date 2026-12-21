#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_EXEC="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$PATH"

if ! rustc --version >/dev/null 2>&1 || ! cargo --version >/dev/null 2>&1; then
  if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
     RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
    export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
  fi
fi

OUT_RECEIPT="$REPO_ROOT/verify/waves/wave4_receipt.json"
CERT_OUT="$REPO_ROOT/formal/StackCert.lean"
mkdir -p "$(dirname "$OUT_RECEIPT")" "$(dirname "$CERT_OUT")"

echo "=== [M-006] Wave 4 Dogfood & Translation-Validation Closure (34/34 Formal Certification) ==="

# 1. Refresh all 5 read-only Gantt projections and verify full stack + boundaries + ledger + b3elean
python3 "$B3_EXEC/render_stack_gantt.py" "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT"
"$REPO_ROOT/verify/scripts/check_stack.sh"

# 2. Emit persistent Lean 4 kernel certificate formal/StackCert.lean (34 nodes, 83 edges) and audit axioms
B3ELEAN_CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/b3ehive/b3elean"
B3ELEAN_EXE="$B3ELEAN_CACHE/.lake/build/bin/b3elean"
TMP_DIR="$(mktemp -d /tmp/vuro_wave4_closure_XXXXXX)"
trap 'rm -rf "$TMP_DIR"' EXIT
TMP_IR="$TMP_DIR/ir.json"
TMP_CERT_AUDIT="$TMP_DIR/cert_audit.txt"

python3 "$B3_EXEC/validate_blueprint_stack.py" export-ir "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT" -o "$TMP_IR"
"$B3ELEAN_EXE" check "$TMP_IR"
"$B3ELEAN_EXE" cert "$TMP_IR" -o "$CERT_OUT"
(cd "$B3ELEAN_CACHE" && lake env lean -DwarningAsError=true -DmaxRecDepth=8192 "$CERT_OUT") | tee "$TMP_CERT_AUDIT"
grep -Eq "'cert_stack_certified' (does not depend on any axioms|depends on axioms: \[(propext|Classical\.choice|Quot\.sound|, )*\])" "$TMP_CERT_AUDIT"
echo "[OK] Persistent Lean 4 StackCert.lean emitted & kernel-verified for 34/34 stack ($CERT_OUT)"

# 3. Re-run ALL THREE Lean 4 soundness oracles (VuroFormal + VuroModel + VuroHirTV = 102 public theorems, 0 sorry)
"$REPO_ROOT/verify/gates/PLT-002.sh"
"$REPO_ROOT/verify/gates/PLT-008.sh"
"$REPO_ROOT/verify/gates/PLT-013.sh"

# 4. Run live end-to-end vuro-v12 -> Lean 4 vuro_hir_tv witness validation across ALL 7 Wave 4 dogfooded .vuro programs
VURO_V12_BIN="$REPO_ROOT/platform/vuro_v12/target/release/vuro-v12"
TV_BIN="$REPO_ROOT/formal/.lake/build/bin/vuro_hir_tv"
if [[ ! -x "$VURO_V12_BIN" ]]; then
  cargo build --manifest-path "$REPO_ROOT/platform/vuro_v12/Cargo.toml" --release --bin vuro-v12
fi
DOGFOOD_VX=(
  "platform/c11_backend/examples/hello_physics.vuro"
  "targets/cpu_io/napi_plug/vuro_src/w4_bodies.vuro"
  "targets/cpu_io/napi_plug/vuro_src/w5_scan_hash.vuro"
  "targets/cpu_io/napi_plug/vuro_src/w3_json_edge.vuro"
  "targets/parallel_gpu/shader_dogfood/vuro_src/w7_stencil_vsearch.vuro"
  "targets/parallel_gpu/shader_dogfood/vuro_src/body_step_gpu.vuro"
  "targets/migrate/web_demo/scene_grid.vuro"
)
TV_TOTAL=0
for rel in "${DOGFOOD_VX[@]}"; do
  stem="$(basename "$rel" .vuro)"
  wdir="$TMP_DIR/w_$stem"
  mkdir -p "$wdir"
  "$VURO_V12_BIN" emit-witness "$REPO_ROOT/$rel" --out-dir "$wdir" >/dev/null
  for wfile in "$wdir"/*.json; do
    out="$("$TV_BIN" --check "$wfile")"
    echo "  $rel -> $(basename "$wfile"): $out"
    echo "$out" | grep -q '^TV_PASS:'
    TV_TOTAL=$((TV_TOTAL + 1))
  done
done
echo "[OK] Live Lean 4 vuro_hir_tv verified $TV_TOTAL/$TV_TOTAL witnesses across ${#DOGFOOD_VX[@]} dogfooded .vuro programs"

# 5. Audit 34/34 [x] closure, frozen oracle_contract_sha256, zero external crates, Wave 4 receipts, and emit wave4_receipt.json
python3 - "$REPO_ROOT" "$TMP_IR" "$OUT_RECEIPT" "$CERT_OUT" "$TV_TOTAL" <<'PY'
import hashlib, json, pathlib, re, sys
from datetime import datetime, timezone

root = pathlib.Path(sys.argv[1])
ir = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))
out_path = pathlib.Path(sys.argv[3])
cert_path = pathlib.Path(sys.argv[4])
live_tv_total = int(sys.argv[5])

nodes = ir["nodes"]
edges = ir["edges"]
assert len(nodes) == 34, f"Expected 34 stack items, got {len(nodes)}"
assert len(edges) == 83, f"Expected 83 stack edges, got {len(edges)}"
not_accepted = [f"{n['blueprint_id']}#{n['item_id']}({n['state']})" for n in nodes if n["state"] != "accepted"]
assert not not_accepted, f"Unaccepted items remain: {not_accepted}"

# Frozen oracle contract SHA-256 guard
EXPECTED_CONTRACT_SHA = "88a7e854e087623a219ffddb4e1ca0496955de3d297a83291deb7b2925d2a0b5"
contract_sha = hashlib.sha256((root / "docs/oracle_contract.md").read_bytes()).hexdigest()
assert contract_sha == EXPECTED_CONTRACT_SHA, f"oracle_contract.md SHA drift: {contract_sha}"

# Constitution ratified doc
constitution = root / "vurolang/ARCHITECTURE_CONSTITUTION.md"
assert constitution.is_file() and constitution.stat().st_size > 1000, "Missing vurolang/ARCHITECTURE_CONSTITUTION.md"

# Audit ZERO external crates.io dependencies across every Cargo.toml in the repo
cargo_files = sorted(
    p for p in root.rglob("Cargo.toml")
    if "target" not in p.parts and ".git" not in p.parts
)
for cf in cargo_files:
    txt = cf.read_text(encoding="utf-8")
    for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        m = re.search(rf"^\[{sec}\]\s*$([\s\S]*?)(?=^\[|\Z)", txt, re.M)
        if not m:
            continue
        for raw in m.group(1).splitlines():
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            assert 'path =' in line or 'path=' in line, f"External crates.io dep found in {cf}: {line}"

# Audit exact Lean 4 public theorem count across formal/Proofs (must be 102, 0 sorry, 0 axiom, 0 native_decide)
proof_files = sorted((root / "formal/Proofs").rglob("*.lean"))
theorem_counts = {"VuroFormal": 0, "VuroModel": 0, "VuroHirTV": 0}
for pf in proof_files:
    rel = pf.relative_to(root / "formal/Proofs").as_posix()
    txt = pf.read_text(encoding="utf-8")
    assert not re.search(r"\bsorry\b", txt), f"Forbidden sorry in {rel}"
    assert not re.search(r"^\s*axiom\b", txt, re.M), f"Forbidden axiom in {rel}"
    assert not re.search(r"\bnative_decide\b", txt), f"Forbidden native_decide in {rel}"
    cnt = len(re.findall(r"^(?:theorem|lemma)\s+", txt, re.M))
    if rel.startswith("VuroHirTV"):
        theorem_counts["VuroHirTV"] += cnt
    elif rel.startswith("VuroModel"):
        theorem_counts["VuroModel"] += cnt
    else:
        theorem_counts["VuroFormal"] += cnt
total_theorems = sum(theorem_counts.values())
assert theorem_counts["VuroFormal"] == 18, f"Expected 18 VuroFormal theorems, got {theorem_counts}"
assert theorem_counts["VuroModel"] == 47, f"Expected 47 VuroModel theorems, got {theorem_counts}"
assert theorem_counts["VuroHirTV"] == 37, f"Expected 37 VuroHirTV theorems, got {theorem_counts}"
assert total_theorems == 102, f"Expected 102 total Lean 4 theorems, got {total_theorems}"

# Required Wave 2, 3, and 4 receipts
paths = {
    "wave2": root / "verify/waves/wave2_receipt.json",
    "wave3": root / "verify/waves/wave3_receipt.json",
    "cio006": root / "targets/cpu_io/edge_runner/cio006_receipt_sansha249.json",
    "gpu004": root / "targets/parallel_gpu/shader_dogfood/gpu004_receipt_sansha249.json",
    "mig005": root / "targets/migrate/web_demo/mig005_receipt_sansha249.json",
}
for k, p in paths.items():
    assert p.is_file(), f"Missing required receipt '{k}': {p}"

r_w2 = json.loads(paths["wave2"].read_text(encoding="utf-8"))
r_w3 = json.loads(paths["wave3"].read_text(encoding="utf-8"))
r_cio = json.loads(paths["cio006"].read_text(encoding="utf-8"))
r_gpu = json.loads(paths["gpu004"].read_text(encoding="utf-8"))
r_mig = json.loads(paths["mig005"].read_text(encoding="utf-8"))

# Strict Wave 4 receipt assertions
assert r_cio["retired_handwritten_kernels_c"] is True
assert r_cio["lean_tv_passed"] is True and r_cio["lean_tv_count"] >= 7
assert r_cio["parity_safety_passed"] is True and r_cio["node_parity_checks"] == 9 and r_cio["bun_parity_checks"] == 9
assert r_cio["edge_hostile_isolation"] == "3/3"
assert r_cio["density_100_pss_mib"] < 25.0
assert r_cio["w4_speedup_geomean"] >= 2.0 and r_cio["w5_node_speedup_geomean"] >= 5.0
assert r_cio["w5_bun_speedup_geomean"] >= 5.0 and r_cio["w3_speedup_geomean"] >= 1.5

assert r_gpu["retired_handwritten_cu"] is True
assert r_gpu["lean_tv_passed"] is True and r_gpu["lean_tv_witnesses_passed"] >= 6
assert r_gpu["parity_passed"] is True and r_gpu["argmax_exact_match"] is True
assert r_gpu["max_rel_err"] < 1e-5 and r_gpu["kernel_speedup_geomean"] >= 150.0

assert r_mig["retired_hand_assembled_wasm"] is True
assert r_mig["lean_tv_passed"] is True
assert r_mig["bit_exact_crc32_parity"] is True
assert r_mig["wasm_crc32"] == r_mig["c11_native_crc32"] == r_mig["js_ref_crc32"]
assert r_mig["memory_grow_epoch_guard_passed"] is True
assert r_mig["nodes"] == 10000 and r_mig["speedup_geomean"] >= 3.0

# Count core LOC across platform/ + formal/ + targets/ + verify/ (excluding target/, .lake/, dist/, Cargo.lock, *.json)
exts = {".rs", ".c", ".h", ".lean", ".vuro", ".mjs", ".ts", ".html", ".sh", ".py", ".toml"}
skip_dirs = {"target", ".lake", "dist", "node_modules", ".git"}
loc_by_area = {}
for area in ("platform", "formal", "targets", "verify"):
    total = 0
    for p in (root / area).rglob("*"):
        if not p.is_file() or any(d in p.parts for d in skip_dirs):
            continue
        if p.name == "Cargo.lock" or p.suffix not in exts:
            continue
        if p.name == "StackCert.lean":
            continue
        total += len(p.read_text(encoding="utf-8", errors="ignore").splitlines())
    loc_by_area[area] = total
total_core_loc = sum(loc_by_area.values())

# Check M-006 gate LOC budget (< 1500)
m006_gate_loc = len((root / "verify/gates/M-006.sh").read_text(encoding="utf-8").splitlines())
assert m006_gate_loc < 1500, f"M-006.sh LOC exceeded budget: {m006_gate_loc}"

wave4 = {
    "schema_version": "vuro-wave-receipt/v1",
    "wave": "Wave4_M-006_SingleSourceDogfoodAndTranslationValidation",
    "generated_at_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "stack_closure": {"accepted": 34, "submitted": 0, "open": 0, "edges": 83},
    "zero_external_crates_verified": True,
    "cargo_manifests_audited": len(cargo_files),
    "core_loc_by_area": loc_by_area,
    "total_core_loc": total_core_loc,
    "formal_certification": {
        "b3elean_stack_cert": "formal/StackCert.lean",
        "b3elean_stack_cert_sha256": hashlib.sha256(cert_path.read_bytes()).hexdigest(),
        "vuro_formal_oracles": [
            "lean:VuroFormal.core_soundness",
            "lean:VuroModel.model_soundness",
            "lean:VuroHirTV.hir_passes_sound",
        ],
        "theorem_counts": theorem_counts,
        "total_public_theorems": total_theorems,
        "sorry_count": 0,
        "custom_axiom_count": 0,
        "native_decide_count": 0,
        "axioms_allowlist": ["propext", "Classical.choice", "Quot.sound"],
        "live_dogfood_tv_witnesses_passed": live_tv_total,
    },
    "oracle_contract_sha256": contract_sha,
    "wave2_preserved_6arm_cpu_geomean": 22.70,
    "wave2_preserved_8arm_composite_geomean": r_w2["overall_8arm_geomean_vs_v8"],
    "wave3_preserved_mbt_reachable_coverage_pct": r_w3["lean4_guided_mbt"]["reachable_coverage_pct"],
    "wave4_dogfood_cio006": {
        "retired_handwritten_kernels_c": r_cio["retired_handwritten_kernels_c"],
        "lean_tv_count": r_cio["lean_tv_count"],
        "node_parity_checks": r_cio["node_parity_checks"],
        "bun_parity_checks": r_cio["bun_parity_checks"],
        "W4_vx_node_geomean": r_cio["w4_speedup_geomean"],
        "W4_vx_node_ci95": r_cio["w4_speedup_ci95"],
        "W5_vx_node_geomean": r_cio["w5_node_speedup_geomean"],
        "W5_vx_node_ci95": r_cio["w5_node_speedup_ci95"],
        "W5_vx_bun_geomean": r_cio["w5_bun_speedup_geomean"],
        "W5_vx_bun_ci95": r_cio["w5_bun_speedup_ci95"],
        "W3_vx_node_geomean": r_cio["w3_speedup_geomean"],
        "W3_vx_node_ci95": r_cio["w3_speedup_ci95"],
        "edge_hostile_isolation": r_cio["edge_hostile_isolation"],
        "density_100_pss_mib": r_cio["density_100_pss_mib"],
        "density_100_pss_kib": r_cio["density_100_pss_kib"],
    },
    "wave4_dogfood_gpu004": {
        "retired_handwritten_cu": r_gpu["retired_handwritten_cu"],
        "gpu": r_gpu["gpu"],
        "lean_tv_witnesses_passed": r_gpu["lean_tv_witnesses_passed"],
        "argmax_exact_match": r_gpu["argmax_exact_match"],
        "max_rel_err": r_gpu["max_rel_err"],
        "kernel_speedup_geomean": r_gpu["kernel_speedup_geomean"],
        "kernel_speedup_ci95": r_gpu["kernel_speedup_ci95"],
        "elapsed_speedup_geomean": r_gpu["elapsed_speedup_geomean"],
        "v8_elapsed_ms_mean": r_gpu["v8_elapsed_ms"]["mean"],
        "vuro_kernel_ms_mean": r_gpu["vuro_kernel_ms"]["mean"],
        "vuro_wall_ms_mean": r_gpu["vuro_wall_ms"]["mean"],
        "v8_wall_ms_mean": r_gpu["v8_wall_ms"]["mean"],
    },
    "wave4_dogfood_mig005": {
        "retired_hand_assembled_wasm": r_mig["retired_hand_assembled_wasm"],
        "nodes": r_mig["nodes"],
        "frames": r_mig["frames"],
        "wasm_bytes": r_mig["bundle"]["wasm_bytes"],
        "wasm_sha256": r_mig["bundle"]["wasm_sha256"],
        "name_section_bytes": r_mig["bundle"]["name_section_bytes"],
        "dead_stripped_funcs": r_mig["bundle"]["dead_stripped_funcs"],
        "bit_exact_crc32": r_mig["wasm_crc32"],
        "memory_grow_epoch_guard_passed": r_mig["memory_grow_epoch_guard_passed"],
        "speedup_geomean": r_mig["speedup_geomean"],
        "speedup_ci95": r_mig["speedup_ci95"],
        "wasm_mean_ms": r_mig["wasm_mean_ms"],
        "js_mean_ms": r_mig["js_mean_ms"],
    },
}

out_path.write_text(json.dumps(wave4, indent=2) + "\n", encoding="utf-8")
print(f"[OK] Wrote Wave 4 closure receipt: {out_path}")
print(f"     Stack: 34/34 accepted, 83 edges | Cargo manifests audited (0 external crates): {len(cargo_files)}")
print(f"     Core LOC: {total_core_loc:,} ({loc_by_area})")
print(f"     Lean 4 Theorems: {total_theorems} ({theorem_counts}), 0 sorry, live TV: {live_tv_total}/{live_tv_total} PASS")
print(f"     CIO-006 (.vuro->.node): W4={r_cio['w4_speedup_geomean']:.2f}x W5(Node)={r_cio['w5_node_speedup_geomean']:.2f}x W5(Bun)={r_cio['w5_bun_speedup_geomean']:.2f}x W3={r_cio['w3_speedup_geomean']:.2f}x | Edge 100-tenant PSS={r_cio['density_100_pss_mib']:.2f} MiB")
print(f"     GPU-004 (.vuro->PTX):   kernel={r_gpu['kernel_speedup_geomean']:.2f}x elapsed={r_gpu['elapsed_speedup_geomean']:.2f}x max_rel_err={r_gpu['max_rel_err']:.2e} argmax=exact")
print(f"     MIG-005 (.vuro->Wasm):  10k nodes={r_mig['speedup_geomean']:.2f}x wasm={r_mig['bundle']['wasm_bytes']}B CRC32={r_mig['wasm_crc32']}")
PY

echo "=== [M-006] Wave 4 34/34 Closure PASS ==="
