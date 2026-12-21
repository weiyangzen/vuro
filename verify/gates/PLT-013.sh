#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_EXEC_SCRIPTS="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"

export PATH="$HOME/.elan/bin:$PATH"

# 1. Verify required PLT-013 artifacts exist and are non-empty.
for req in \
  "$REPO_ROOT/formal/lakefile.toml" \
  "$REPO_ROOT/formal/Specs/HirTV/DeforestationSpec.lean" \
  "$REPO_ROOT/formal/Specs/HirTV/AutoSoaSpec.lean" \
  "$REPO_ROOT/formal/Specs/HirTV/Perceus30BitSpec.lean" \
  "$REPO_ROOT/formal/Proofs/VuroHirTV.lean" \
  "$REPO_ROOT/formal/Proofs/VuroHirTV/DeforestationProof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroHirTV/AutoSoaProof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroHirTV/Perceus30BitProof.lean" \
  "$REPO_ROOT/formal/Proofs/VuroHirTV/ValidatorCli.lean"
do
  if [[ ! -s "$req" ]]; then
    echo "ERROR: missing or empty PLT-013 artifact: $req" >&2
    exit 1
  fi
done

# 2. Enforce zero forbidden tokens and strict total LOC < 4500 budget across PLT-013 owned files.
python3 - "$REPO_ROOT" <<'PY'
import pathlib, re, sys

repo = pathlib.Path(sys.argv[1])
forbidden = re.compile(r"\b(sorry|axiom|native_decide|unsafe)\b")
for sub in ("formal/Specs", "formal/Proofs"):
    for fp in sorted((repo / sub).rglob("*.lean")):
        in_block = False
        for lineno, line in enumerate(fp.read_text(encoding="utf-8").splitlines(), 1):
            if "/-" in line:
                in_block = True
            if in_block:
                if "-/" in line:
                    in_block = False
                continue
            code = line.split("--", 1)[0]
            m = forbidden.search(code)
            if m:
                raise SystemExit(f"ERROR: forbidden Lean token '{m.group(1)}' in {fp}:{lineno}")

owned = [
    repo / "formal/lakefile.toml",
    *sorted((repo / "formal/Specs/HirTV").glob("*.lean")),
    repo / "formal/Proofs/VuroHirTV.lean",
    *sorted((repo / "formal/Proofs/VuroHirTV").glob("*.lean")),
    repo / "verify/gates/PLT-013.sh",
]
total_loc = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
if total_loc >= 4500:
    raise SystemExit(f"ERROR: PLT-013 total LOC {total_loc} >= 4500 budget")

pub_thms = []
for fp in [repo / "formal/Proofs/VuroHirTV.lean", *sorted((repo / "formal/Proofs/VuroHirTV").glob("*.lean"))]:
    for line in fp.read_text(encoding="utf-8").splitlines():
        m = re.match(r"^theorem\s+([A-Za-z0-9_]+)\b", line.strip())
        if m:
            pub_thms.append(m.group(1))
if len(pub_thms) < 20:
    raise SystemExit(f"ERROR: expected >= 20 public theorems in VuroHirTV, got {len(pub_thms)}")
print(f"Token purity & LOC budget passed: {total_loc} LOC (< 4500), {len(pub_thms)} public theorems, 0 forbidden tokens.")
PY

# 3. Kernel-certify VuroHirTV.hir_passes_sound (lake build + leanchecker + strict axiom allowlist).
python3 "$B3_EXEC_SCRIPTS/verify_lean.py" oracle lean:VuroHirTV.hir_passes_sound \
  --project "$REPO_ROOT/formal" \
  --spec-dir Specs

# 4. Print axioms for VuroHirTV.hir_passes_sound and verify all public VuroHirTV theorems.
python3 - "$REPO_ROOT" <<'PY'
import pathlib, re, subprocess, sys

repo = pathlib.Path(sys.argv[1])
allowed = {"propext", "Classical.choice", "Quot.sound"}
thms = []
for fp in [repo / "formal/Proofs/VuroHirTV.lean", *sorted((repo / "formal/Proofs/VuroHirTV").glob("*.lean"))]:
    if fp.name == "ValidatorCli.lean":
        continue
    for line in fp.read_text(encoding="utf-8").splitlines():
        m = re.match(r"^theorem\s+([A-Za-z0-9_]+)\b", line.strip())
        if m:
            thms.append(f"VuroHirTV.{m.group(1)}")

snippet = "import VuroHirTV\n" + "\n".join(f"#print axioms {t}" for t in thms) + "\n"
res = subprocess.run(
    ["lake", "env", "lean", "-DwarningAsError=true", "--stdin"],
    cwd=repo / "formal",
    input=snippet,
    capture_output=True,
    text=True,
)
if res.returncode != 0:
    raise SystemExit(f"ERROR: axiom audit failed:\n{res.stdout}{res.stderr}")

found = {}
for line in res.stdout.splitlines():
    m0 = re.match(r"^'([^']+)' does not depend on any axioms$", line.strip())
    if m0:
        found[m0.group(1)] = set()
        continue
    m1 = re.match(r"^'([^']+)' depends on axioms:\s*\[([^\]]*)\]$", line.strip())
    if m1:
        found[m1.group(1)] = {a.strip() for a in m1.group(2).split(",") if a.strip()}

for t in thms:
    if t not in found:
        raise SystemExit(f"ERROR: missing axiom output for {t}")
    bad = sorted(found[t] - allowed)
    if bad:
        raise SystemExit(f"ERROR: disallowed axioms on {t}: {bad}")

print(f"Axiom audit verified across all {len(thms)} public VuroHirTV theorems.")
for line in res.stdout.splitlines():
    if "VuroHirTV.hir_passes_sound" in line:
        print(line.strip())
PY

# 5. Re-run PLT-002.sh and PLT-008.sh to guarantee zero regression across VuroFormal and VuroModel.
bash "$REPO_ROOT/verify/gates/PLT-002.sh"
bash "$REPO_ROOT/verify/gates/PLT-008.sh"

# 6. Build vuro_hir_tv, run --self-test, and test --check on valid and tampered witnesses.
(cd "$REPO_ROOT/formal" && lake build vuro_hir_tv)
TV_BIN="$REPO_ROOT/formal/.lake/build/bin/vuro_hir_tv"
"$TV_BIN" --self-test

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

cat > "$TMP_DIR/valid_deforestation.json" <<'JSON'
{
  "schema_version": 1,
  "module": "physics_sim",
  "fn_name": "integrate_bodies",
  "pass_kind": "deforestation",
  "deforestation": {
    "elem_count": 4,
    "dt_scaled": 100,
    "pred_min_mass": 1,
    "rows": [
      {"x": 10, "vx": 2, "mass": 5},
      {"x": 0, "vx": 4, "mass": 0},
      {"x": -30, "vx": 1, "mass": 3},
      {"x": 50, "vx": -2, "mass": 1}
    ],
    "fused_single_pass": true,
    "preserves_order": true,
    "pure_effect": true
  }
}
JSON

cat > "$TMP_DIR/valid_auto_soa.json" <<'JSON'
{
  "schema_version": 1,
  "module": "physics_sim",
  "fn_name": "body_soa_layout",
  "pass_kind": "auto_soa",
  "auto_soa": {
    "struct_name": "Body",
    "col_align": 64,
    "field_widths": [8, 8, 8, 8, 8],
    "rows": [
      [10, 20, 1, 2, 5],
      [-5, 15, 0, -1, 3]
    ],
    "order_preserving": true
  }
}
JSON

cat > "$TMP_DIR/valid_perceus_30bit.json" <<'JSON'
{
  "schema_version": 1,
  "module": "vuro_rt",
  "fn_name": "fbip_node_update",
  "pass_kind": "perceus_30bit",
  "perceus_30bit": {
    "initial_rc": 0,
    "ops": ["dup_local", "drop_local", "drop_reuse_local", "promote_atomic", "dup_atomic", "drop_atomic"],
    "sticky_threshold": -1073741824,
    "reuse_only_when_unique": true
  }
}
JSON

cat > "$TMP_DIR/tampered_deforestation.json" <<'JSON'
{
  "schema_version": 1,
  "module": "physics_sim",
  "fn_name": "impure_fusion",
  "pass_kind": "deforestation",
  "deforestation": {
    "elem_count": 1,
    "dt_scaled": 100,
    "pred_min_mass": 1,
    "rows": [{"x": 10, "vx": 2, "mass": 5}],
    "fused_single_pass": true,
    "preserves_order": true,
    "pure_effect": false
  }
}
JSON

cat > "$TMP_DIR/tampered_auto_soa.json" <<'JSON'
{
  "schema_version": 1,
  "module": "physics_sim",
  "fn_name": "misaligned_soa",
  "pass_kind": "auto_soa",
  "auto_soa": {
    "struct_name": "Body",
    "col_align": 32,
    "field_widths": [8, 8, 8, 8, 8],
    "rows": [[10, 20, 1, 2, 5]],
    "order_preserving": true
  }
}
JSON

cat > "$TMP_DIR/tampered_perceus_30bit.json" <<'JSON'
{
  "schema_version": 1,
  "module": "vuro_rt",
  "fn_name": "double_free_uaf",
  "pass_kind": "perceus_30bit",
  "perceus_30bit": {
    "initial_rc": 0,
    "ops": ["drop_local", "drop_local"],
    "sticky_threshold": -1073741824,
    "reuse_only_when_unique": true
  }
}
JSON

for valid in \
  "$TMP_DIR/valid_deforestation.json" \
  "$TMP_DIR/valid_auto_soa.json" \
  "$TMP_DIR/valid_perceus_30bit.json"
do
  out="$("$TV_BIN" --check "$valid")"
  echo "$out"
  if [[ "$out" != TV_PASS:* ]]; then
    echo "ERROR: expected TV_PASS for $valid, got: $out" >&2
    exit 1
  fi
done

for bad in \
  "$TMP_DIR/tampered_deforestation.json" \
  "$TMP_DIR/tampered_auto_soa.json" \
  "$TMP_DIR/tampered_perceus_30bit.json"
do
  set +e
  out="$("$TV_BIN" --check "$bad" 2>&1)"
  rc=$?
  set -e
  echo "$out (exit=$rc)"
  if [[ "$rc" -eq 0 || "$out" != TV_FAIL:* ]]; then
    echo "ERROR: expected non-zero TV_FAIL for tampered witness $bad, got rc=$rc out=$out" >&2
    exit 1
  fi
done

echo "PLT-013 gate PASSED."
