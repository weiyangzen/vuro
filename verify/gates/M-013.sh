#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Gate top#M-013: b3ehive v3.2 Empirical LOC Variance & Pre-Claim Decomposition Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
AUDIT_JSON="$REPO_ROOT/docs/open_seams/empirical_loc_audit_w6_w7.json"
GATE_SCRIPT="$REPO_ROOT/verify/gates/M-013.sh"
STACK_MANIFEST="$REPO_ROOT/blueprint_stack.json"
BUDGET_CAP=1200

echo "=== [M-013] b3ehive v3.2 Empirical LOC Variance & Pre-Claim Decomposition Gate ==="

# 1. Verify required owned files exist and gate is executable
for req_file in "$AUDIT_JSON" "$GATE_SCRIPT" "$STACK_MANIFEST"; do
  [[ -s "$req_file" ]] || { echo "FAIL: missing or empty file: $req_file" >&2; exit 1; }
done
[[ -x "$GATE_SCRIPT" ]] || { echo "FAIL: gate script not executable: $GATE_SCRIPT" >&2; exit 1; }

# 2. Discover PY3 (>=3.11 with tomllib, cleanly falling back to python3 for stdlib json/re/pathlib)
PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then
    PY3="$c"
    break
  fi
done
if [[ -z "$PY3" ]]; then
  FALLBACK_PY="$(command -v python3 || true)"
  if [[ -n "$FALLBACK_PY" && -x "$FALLBACK_PY" ]] && "$FALLBACK_PY" -c "import json, re, pathlib" 2>/dev/null; then
    PY3="$FALLBACK_PY"
  else
    echo "FAIL: python3 (stdlib json/re/pathlib) required" >&2
    exit 1
  fi
fi
echo "[OK] Python: $PY3 ($("$PY3" --version 2>&1))"

# 3. Check zero proprietary product references in M-013 owned_paths
FORBIDDEN_RE='(vuro''mat|v''mat|zen''mail|compat''pane|mail''deck|ifc''broker|zenkit''-labs|LicenseRef''-Zenkit|lib''cef|gp''ui|ve''llo)'
if grep -niE "$FORBIDDEN_RE" "$AUDIT_JSON" "$GATE_SCRIPT"; then
  echo "FAIL: disallowed proprietary reference detected in M-013 owned_paths" >&2
  exit 1
fi
echo "[OK] Apache-2.0 public firewall clean (0 matches in owned_paths)"

# 4. Enforce M-013 own total LOC strictly < 1200
AUDIT_LOC="$(wc -l < "$AUDIT_JSON" | tr -d ' ')"
GATE_LOC="$(wc -l < "$GATE_SCRIPT" | tr -d ' ')"
TOTAL_OWNED_LOC=$((AUDIT_LOC + GATE_LOC))
if (( TOTAL_OWNED_LOC <= 0 || TOTAL_OWNED_LOC >= BUDGET_CAP )); then
  echo "FAIL: M-013 owned LOC ${TOTAL_OWNED_LOC} violates 0 < loc < ${BUDGET_CAP}" >&2
  exit 1
fi
echo "[OK] M-013 owned LOC: ${TOTAL_OWNED_LOC} < ${BUDGET_CAP} (audit=${AUDIT_LOC}, gate=${GATE_LOC})"

# 5. Locate validate_blueprint_stack.py
VALIDATE_PY=""
for v in \
  "${B3EHIVE_EXEC_SCRIPTS:-}/validate_blueprint_stack.py" \
  "$HOME/.codex/skills/execution-cron-builder/scripts/validate_blueprint_stack.py" \
  "$HOME/.codex/skills/execution-cron-builder/scripts/validate_blueprint_stack.py" \
  "$HOME/.cursor/skills/execution-cron-builder/scripts/validate_blueprint_stack.py" \
  "$HOME/.gemini/config/skills/execution-cron-builder/scripts/validate_blueprint_stack.py" \
  "$HOME/.grok/skills/execution-cron-builder/scripts/validate_blueprint_stack.py"; do
  if [[ -n "$v" && -f "$v" ]]; then VALIDATE_PY="$v"; break; fi
done
[[ -n "$VALIDATE_PY" ]] || { echo "FAIL: validate_blueprint_stack.py not found" >&2; exit 1; }

# 6. Run strict-budget stack validator and manifest-driven export-ir
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/vuro_m013_XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT
TMP_IR="$TMP_DIR/stack_ir.json"
"$PY3" "$VALIDATE_PY" stack "$STACK_MANIFEST" --repo-root "$REPO_ROOT" --strict-budget
"$PY3" "$VALIDATE_PY" export-ir "$STACK_MANIFEST" --repo-root "$REPO_ROOT" -o "$TMP_IR"

# 7. Cross-check manifest, IR, Wave-5 receipt, all 5 blueprints, audit JSON, and live source LOC
"$PY3" - "$REPO_ROOT" "$STACK_MANIFEST" "$AUDIT_JSON" "$TMP_IR" <<'PY'
import hashlib, json, os, pathlib, re, sys

repo_root, manifest_path, audit_path, ir_path = [pathlib.Path(a).resolve() for a in sys.argv[1:5]]
ITEM_RE = re.compile(r"^- \[(.)\] \[([A-Za-z0-9._-]+)\] (.+)$")
FIELD_RE = re.compile(r"^  - ([a-z_]+): (.+)$")
IGNORE_DIRS = frozenset({"target", ".git", ".lake", "node_modules", "__pycache__", "dist", "build", ".build", ".cargo"})
IGNORE_FILES = frozenset({"Cargo.lock", ".DS_Store"})
BINARY_EXTS = frozenset({
    ".a", ".so", ".dylib", ".dll", ".lib", ".o", ".obj", ".rlib", ".rmeta", ".wasm", ".vrb",
    ".bin", ".png", ".jpg", ".jpeg", ".gif", ".ico", ".pdf", ".zip", ".tar", ".gz", ".xz",
    ".zst", ".exe", ".node", ".olean", ".ilean", ".trace", ".pdb",
})
EXPECTED_COHORT = {
    "M-010", "M-011", "M-012", "M-013", "M-008", "M-009",
    "PLT-021", "PLT-025", "PLT-022", "PLT-023", "PLT-026", "PLT-024",
    "MIG-006", "MIG-007", "MIG-008", "MIG-009", "MIG-010",
}
EXPECTED_SPLITS = ["PLT-021 -> PLT-021 + PLT-025", "PLT-023 -> PLT-023 + PLT-026"]
errors = []


def check(cond, msg):
    if not cond:
        errors.append(msg)


def norm_path(raw):
    p = raw.strip().replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    return re.sub(r"/+", "/", p).rstrip("/")


def parse_list(raw):
    s = raw.strip()
    if s.startswith("[") and s.endswith("]"):
        s = s[1:-1]
    return [tok.strip() for tok in s.split(",") if tok.strip()]


def parse_blueprint(path):
    items, cur = [], None
    for line in path.read_text(encoding="utf-8").splitlines():
        im = ITEM_RE.match(line)
        if im:
            if cur is not None:
                items.append(cur)
            cur = {"mark": im.group(1), "id": im.group(2), "fields": {}}
        elif cur is not None:
            fm = FIELD_RE.match(line)
            if fm:
                cur["fields"][fm.group(1)] = fm.group(2).strip()
            elif line.startswith("#"):
                items.append(cur)
                cur = None
    if cur is not None:
        items.append(cur)
    return items


def classify_ratio(val, cap, strict_less=False):
    if val < 0 or (val >= cap if strict_less else val > cap):
        return "over_budget"
    return "ok" if val < 0.9 * cap else "watch_near_cap"


def count_file_loc(fp):
    if fp.name in IGNORE_FILES or fp.suffix.lower() in BINARY_EXTS or fp.is_symlink():
        return 0
    try:
        raw = fp.read_bytes()
    except FileNotFoundError:
        return 0
    if not raw or b"\x00" in raw[:8192]:
        return 0
    return raw.count(b"\n") + (0 if raw.endswith(b"\n") else 1)


def measure_owned_loc(root, owned_paths):
    total = present = 0
    seen = set()
    for rel in owned_paths:
        target = root / rel
        if not target.exists():
            continue
        present += 1
        if target.is_file():
            key = str(target.resolve())
            if key not in seen:
                seen.add(key)
                total += count_file_loc(target)
        elif target.is_dir():
            for dp, dns, fns in os.walk(target):
                dns[:] = sorted(d for d in dns if d not in IGNORE_DIRS)
                base = pathlib.Path(dp)
                for fn in sorted(fns):
                    fp = base / fn
                    key = str(fp.resolve())
                    if key not in seen:
                        seen.add(key)
                        total += count_file_loc(fp)
    return total, present


# In-memory boundary checks for classifier semantics
assert classify_ratio(4319, 4800) == "ok"
assert classify_ratio(4320, 4800) == "watch_near_cap"
assert classify_ratio(4800, 4800, strict_less=True) == "over_budget"
assert classify_ratio(4801, 4800, strict_less=False) == "over_budget"

manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
ir = json.loads(ir_path.read_text(encoding="utf-8"))
audit = json.loads(audit_path.read_text(encoding="utf-8"))

# Manifest and manifest-driven IR contract
check(manifest.get("budget_enforcement") == "empirical", "manifest budget_enforcement != 'empirical'")
check(manifest.get("min_loc_per_learn_file") == 60, "manifest min_loc_per_learn_file != 60")
check(manifest.get("default_budget_loc_cap") == 5000, "manifest default_budget_loc_cap != 5000")
check(len(manifest.get("blueprints", [])) == 5, "manifest must list exactly 5 blueprints")
check(ir.get("require_empirical_budget") is True, "IR require_empirical_budget must be True")
check(ir.get("budget_enforcement") == "empirical", "IR budget_enforcement != 'empirical'")
check(ir.get("min_loc_per_learn_file") == 60, "IR min_loc_per_learn_file != 60")
check(ir.get("default_budget_loc_cap") == 5000, "IR default_budget_loc_cap != 5000")

# Top-level audit schema & Wave-5 empirical baseline receipt
for k, want in (
    ("license", "Apache-2.0"),
    ("schema", "vuro.empirical_loc_audit.v1"),
    ("b3ehive_version", "3.2.0"),
    ("budget_enforcement", "empirical"),
    ("min_loc_per_learn_file", 60),
    ("default_budget_loc_cap", 5000),
    ("splits_completed", EXPECTED_SPLITS),
    ("total_items", 59),
):
    check(audit.get(k) == want, f"audit.{k} mismatch: got {audit.get(k)!r}, expected {want!r}")

w5 = audit.get("wave5_baseline", {})
check(w5.get("source") == "verify/waves/wave5_receipt.json", "wave5_baseline.source mismatch")
w5_path = repo_root / "verify/waves/wave5_receipt.json"
if w5_path.is_file():
    w5_raw = w5_path.read_bytes()
    w5_doc = json.loads(w5_raw.decode("utf-8"))
    crates = w5_doc.get("wave5_loc_by_crate", {})
    check(w5.get("total_crate_loc") == 24114 == w5_doc.get("wave5_total_loc") == sum(crates.values()), "wave5 total_crate_loc mismatch")
    check(w5.get("crate_count") == 7 == len(crates), "wave5 crate_count != 7")
    check(w5.get("avg_loc_per_crate") == 3444.9 == round(sum(crates.values()) / len(crates), 1), "wave5 avg_loc_per_crate != 3444.9")
    check(w5.get("loc_by_crate") == crates, "wave5 loc_by_crate mismatch")
    check(w5.get("source_sha256") == hashlib.sha256(w5_raw).hexdigest(), "wave5 source_sha256 mismatch")
else:
    errors.append("missing verify/waves/wave5_receipt.json")

# Re-parse all 5 blueprints (state-transition tolerant across [ ], [_], [x])
loc_cap = int(manifest.get("default_budget_loc_cap", 5000))
bp_items, bp_stats = {}, {}
marks = {"x": 0, "_": 0, " ": 0}
for entry in manifest.get("blueprints", []):
    bpid, rel = entry["blueprint_id"], entry["path"]
    parsed = parse_blueprint(repo_root / rel)
    bp_est = bp_bud = 0
    for it in parsed:
        iid, mark, f = it["id"], it["mark"], it["fields"]
        check(mark in marks, f"{bpid}#{iid}: invalid state mark {mark!r}")
        marks[mark] = marks.get(mark, 0) + 1
        bm = re.match(r"^loc<(\d+)$", f.get("budget", ""))
        em = re.match(r"^(\d+)$", f.get("est_loc", ""))
        basis = f.get("estimate_basis", "").strip()
        check(bm is not None and em is not None, f"{bpid}#{iid}: malformed budget or est_loc")
        check(len(basis) >= 12 and bool(re.search(r"(\d|/|@|×|\bx\b)", basis)), f"{bpid}#{iid}: vague estimate_basis")
        if bm and em:
            b_val, e_val = int(bm.group(1)), int(em.group(1))
            check(0 < e_val <= b_val <= loc_cap, f"{bpid}#{iid}: violates 0 < {e_val} <= {b_val} <= {loc_cap}")
            bp_est += e_val
            bp_bud += b_val
            bp_items[iid] = {
                "blueprint": bpid, "mark": mark, "layer": f.get("layer", ""), "tier": f.get("tier", ""),
                "budget_loc": b_val, "est_loc": e_val, "estimate_basis": basis,
                "owned_paths": [norm_path(p) for p in parse_list(f.get("owned_paths", "")) if norm_path(p)],
            }
    bp_stats[bpid] = {"role": entry["role"], "path": rel, "item_count": len(parsed), "total_est_loc": bp_est, "total_budget_loc": bp_bud}

check(len(bp_items) == 59 == len(ir.get("nodes", [])), f"item count mismatch: bp={len(bp_items)} ir={len(ir.get('nodes', []))}")
for node in ir.get("nodes", []):
    ref = bp_items.get(node["item_id"])
    if ref:
        check((node["blueprint_id"], node["budget_loc"], node["est_loc"], node["layer"]) ==
              (ref["blueprint"], ref["budget_loc"], ref["est_loc"], ref["layer"]), f"IR mismatch for {node['item_id']}")
for sid in ("PLT-021", "PLT-025", "PLT-023", "PLT-026"):
    check(sid in bp_items, f"post-split item missing: {sid}")
for row in audit.get("blueprint_summary", []):
    st = bp_stats.get(row.get("blueprint_id"))
    check(st is not None and all(row.get(k) == st[k] for k in st), f"blueprint_summary mismatch for {row.get('blueprint_id')}")

# Cross-check Wave 6-7 cohort records and live non-target/non-Cargo.lock source LOC
audit_rows = audit.get("open_wave6_wave7_items", [])
seen_ids, watch_items = set(), []
print("--- Wave 6-7 Empirical Budget & Live Source LOC Audit ---")
for row in audit_rows:
    iid = row.get("id", "")
    check(iid not in seen_ids, f"duplicate audit entry: {iid}")
    seen_ids.add(iid)
    ref = bp_items.get(iid)
    if ref is None:
        errors.append(f"audit item absent from blueprints: {iid}")
        continue
    b_val, e_val = ref["budget_loc"], ref["est_loc"]
    exp_util = round(100.0 * e_val / b_val, 1)
    exp_status = classify_ratio(e_val, b_val, strict_less=False)
    for k, want in (
        ("blueprint", ref["blueprint"]), ("layer", ref["layer"]), ("tier", ref["tier"]),
        ("budget_loc", b_val), ("est_loc", e_val), ("headroom_loc", b_val - e_val),
        ("split_threshold_pct", 90.0), ("utilization_pct", exp_util),
        ("status", exp_status), ("estimate_basis", ref["estimate_basis"]),
    ):
        check(row.get(k) == want, f"{iid}.{k}: got {row.get(k)!r}, expected {want!r}")

    live_loc, present = measure_owned_loc(repo_root, ref["owned_paths"])
    live_pct = 100.0 * live_loc / b_val
    if present == 0 or live_loc == 0:
        tag = "PENDING"
    elif live_loc >= b_val:
        tag = "FAIL"
        errors.append(f"{ref['blueprint']}#{iid}: live LOC {live_loc} violates loc<{b_val}")
    elif live_loc >= 0.9 * b_val:
        tag = "WATCH"
        watch_items.append(f"{ref['blueprint']}#{iid} ({live_loc}/{b_val}, {live_pct:.1f}%)")
    else:
        tag = "OK"
    print(f"[{tag:7s}] [{ref['mark']}] {ref['blueprint']}#{iid:7s} {ref['layer']:3s} est={e_val:4d} live={live_loc:4d} cap=loc<{b_val:<4d} est_util={exp_util:5.1f}% live_util={live_pct:5.1f}% paths={present}/{len(ref['owned_paths'])}")

check(seen_ids == EXPECTED_COHORT, f"cohort mismatch: missing={sorted(EXPECTED_COHORT - seen_ids)} extra={sorted(seen_ids - EXPECTED_COHORT)}")
unaudited_open = sorted(iid for iid, ref in bp_items.items() if ref["mark"] != "x" and iid not in seen_ids)
check(not unaudited_open, f"open blueprint items missing from audit JSON: {unaudited_open}")

agg = audit.get("aggregate_open_wave6_wave7", {})
tot_e, tot_b = sum(r["est_loc"] for r in audit_rows), sum(r["budget_loc"] for r in audit_rows)
check(agg.get("item_count") == len(audit_rows) == 17, "aggregate item_count mismatch")
check(agg.get("total_est_loc") == tot_e and agg.get("total_budget_loc") == tot_b, "aggregate est/budget sum mismatch")
check(agg.get("aggregate_utilization_pct") == round(100.0 * tot_e / tot_b, 1), "aggregate utilization mismatch")
check(agg.get("watch_near_cap_count") == sum(1 for r in audit_rows if r["status"] == "watch_near_cap"), "aggregate watch_near_cap_count mismatch")
check(agg.get("ok_count") == sum(1 for r in audit_rows if r["status"] == "ok"), "aggregate ok_count mismatch")

if errors:
    for err in errors:
        print(f"FAIL: {err}", file=sys.stderr)
    sys.exit(1)
if watch_items:
    print(f"[WATCH] Near-cap items (>=90% of budget_loc, review for split): {', '.join(watch_items)}")
print(f"[OK] Verified 5 blueprints / {len(bp_items)} items (accepted={marks['x']}, submitted={marks['_']}, open={marks[' ']}), cohort={len(audit_rows)}, watch={len(watch_items)}, over_budget=0")
PY

echo "=== [M-013] PASS ==="
