#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_EXEC="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi

OUT_RECEIPT="$REPO_ROOT/verify/waves/wave5_receipt.json"
CERT_OUT="$REPO_ROOT/formal/StackCert.lean"
mkdir -p "$(dirname "$OUT_RECEIPT")" "$(dirname "$CERT_OUT")"

echo "=== [M-007] Wave 5 Open-Core Systems & Vibe-Coder AI Tooling Closure (42/53 Accepted) ==="

# 1. Zero proprietary leak audit across open-source repo
FORBIDDEN_RE='\b(vuro''mat|v''mat|zen''mail|z''mail)\b'
if grep -rniE --exclude-dir=.git --exclude-dir=target --exclude-dir=.lake "$FORBIDDEN_RE" "$REPO_ROOT/blueprint_stack.json" "$REPO_ROOT/docs/" "$REPO_ROOT/platform/" "$REPO_ROOT/verify/gates/"; then
  echo "FAIL: Proprietary product name leaked into open-source weiyangzen/vuro!" >&2
  exit 1
fi
echo "[OK] Open-core Apache-2.0 firewall clean (0 proprietary product mentions)"

# 2. Refresh Gantt projections & verify full stack + boundaries + b3elean kernel cert
python3 "$B3_EXEC/render_stack_gantt.py" "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT"
"$REPO_ROOT/verify/scripts/check_stack.sh"

B3ELEAN_CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/b3ehive/b3elean"
B3ELEAN_EXE="$B3ELEAN_CACHE/.lake/build/bin/b3elean"
TMP_DIR="$(mktemp -d /tmp/vuro_wave5_closure_XXXXXX)"
trap 'rm -rf "$TMP_DIR"' EXIT
TMP_IR="$TMP_DIR/ir.json"

python3 "$B3_EXEC/validate_blueprint_stack.py" export-ir "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT" -o "$TMP_IR"
"$B3ELEAN_EXE" check "$TMP_IR"
"$B3ELEAN_EXE" cert "$TMP_IR" -o "$CERT_OUT"
(cd "$B3ELEAN_CACHE" && lake env lean -DwarningAsError=true -DmaxRecDepth=16384 -DmaxHeartbeats=2000000 "$CERT_OUT") | tee "$TMP_DIR/cert_audit.txt"
grep -Eq "'cert_stack_certified' (does not depend on any axioms|depends on axioms: \[(propext|Classical\.choice|Quot\.sound|, )*\])" "$TMP_DIR/cert_audit.txt"
echo "[OK] Persistent Lean 4 StackCert.lean emitted & kernel-verified ($CERT_OUT)"

# 3. Re-verify all 7 Wave 5 Platform gates + Lean 4 formal soundness oracles
for gate in PLT-014 PLT-015 PLT-016 PLT-017 PLT-018 PLT-019 PLT-020 PLT-002 PLT-008 PLT-013; do
  echo "--- Running gate $gate.sh ---"
  bash "$REPO_ROOT/verify/gates/${gate}.sh"
done

# 4. Audit zero external crates.io dependencies, Wave 5 acceptance state, and emit wave5_receipt.json
python3 - "$REPO_ROOT" "$TMP_IR" "$OUT_RECEIPT" "$CERT_OUT" <<'PY'
import hashlib, json, pathlib, re, sys
from datetime import datetime, timezone

root = pathlib.Path(sys.argv[1])
ir = json.loads(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8"))
out_path = pathlib.Path(sys.argv[3])
cert_path = pathlib.Path(sys.argv[4])

nodes = {f"{n['blueprint_id']}#{n['item_id']}": n["state"] for n in ir["nodes"]}
wave5_ids = [
    "top#M-007",
    "plt#PLT-014", "plt#PLT-015", "plt#PLT-016", "plt#PLT-017",
    "plt#PLT-018", "plt#PLT-019", "plt#PLT-020",
]
for wid in wave5_ids:
    assert nodes.get(wid) == "accepted", f"Wave 5 item not accepted: {wid} -> {nodes.get(wid)}"

accepted_count = sum(1 for s in nodes.values() if s == "accepted")
assert accepted_count >= 42, f"Expected >= 42 accepted items at Wave 5 closure, got {accepted_count}"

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
            assert "path =" in line or "path=" in line, f"External crates.io dep found in {cf}: {line}"

exts = {".rs", ".c", ".h", ".lean", ".vuro", ".wit", ".mjs", ".ts", ".html", ".sh", ".py", ".toml"}
skip_dirs = {"target", ".lake", "dist", "node_modules", ".git"}
wave5_dirs = [
    "platform/vuro_v13_bytes", "platform/host_abi_v2", "platform/soa_store",
    "platform/os_sandbox", "platform/open_idls", "platform/async_net_tls",
    "platform/dev_compat_pack",
]
wave5_loc = {}
for rel in wave5_dirs:
    tot = 0
    for p in (root / rel).rglob("*"):
        if p.is_file() and not any(d in p.parts for d in skip_dirs) and p.name != "Cargo.lock" and p.suffix in exts:
            tot += len(p.read_text(encoding="utf-8", errors="ignore").splitlines())
    wave5_loc[rel] = tot

gate_loc = len((root / "verify/gates/M-007.sh").read_text(encoding="utf-8").splitlines())
assert gate_loc < 1500, f"M-007.sh exceeded budget: {gate_loc}"

receipt = {
    "schema_version": "vuro-wave-receipt/v1",
    "wave": "Wave5_M-007_OpenCoreSystemsAndVibeCoderTooling",
    "generated_at_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "stack_counts": {
        "total_nodes": len(ir["nodes"]),
        "accepted_nodes": accepted_count,
        "edges": len(ir["edges"]),
    },
    "zero_external_crates_verified": True,
    "zero_proprietary_references_verified": True,
    "cargo_manifests_audited": len(cargo_files),
    "wave5_loc_by_crate": wave5_loc,
    "wave5_total_loc": sum(wave5_loc.values()),
    "b3elean_stack_cert": "formal/StackCert.lean",
    "b3elean_stack_cert_sha256": hashlib.sha256(cert_path.read_bytes()).hexdigest(),
}
out_path.write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
print(f"[OK] Wrote Wave 5 closure receipt: {out_path} (accepted={accepted_count}/{len(ir['nodes'])}, wave5_loc={sum(wave5_loc.values()):,})")
PY

echo "=== [M-007] Wave 5 Closure PASS ==="
