#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# M-017 — Wave C Production & RTX 3090 GPU Launch Closure + Final 78/78 b3elean StackCert Gate.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
export RUSTUP_TOOLCHAIN="stable-aarch64-apple-darwin"
B3="${B3EHIVE_BIN:-$HOME/GitHub/b3ehive/bin/b3ehive}"
[[ -x "$B3" ]] || B3="$HOME/Github/b3ehive/bin/b3ehive"

cd "$REPO_ROOT"

echo "=== [M-017] Wave C Production + GPU Closure & Final 78/78 Stack Certification Gate ==="

# 1. Empirical LOC budget (< 2000) & receipt verification
python3 - <<'PY'
import hashlib, json, pathlib
root = pathlib.Path(".")
owned = [
    root / "verify/waves/wave_c_prod_gpu_receipt.json",
    root / "verify/waves/v3_3_stack_cert_report.md",
    root / "verify/gates/M-017.sh",
]
total = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
non_empty = sum(sum(1 for l in p.read_text(encoding="utf-8").splitlines() if l.strip()) for p in owned)
assert total < 2000, f"M-017 LOC budget exceeded: {total} >= 2000"

rec = json.loads((root / "verify/waves/wave_c_prod_gpu_receipt.json").read_text(encoding="utf-8"))
gpu_rec_path = root / rec["rtx3090_general_ptx_gpu006"]["receipt_path"]
assert gpu_rec_path.is_file(), f"Missing RTX 3090 receipt: {gpu_rec_path}"
gpu_sha = hashlib.sha256(gpu_rec_path.read_bytes()).hexdigest()
assert rec["rtx3090_general_ptx_gpu006"]["receipt_sha256"] == gpu_sha, f"RTX 3090 receipt sha mismatch: {gpu_sha}"
assert rec["hero3_and_4_cio008"]["extern_host_fn_count"] == 0
assert rec["hero3_and_4_cio008"]["xss_residues"] == 0
assert rec["rtx3090_general_ptx_gpu006"]["nvcc_used_for_vuro_ptx"] is False
assert rec["rtx3090_general_ptx_gpu006"]["particles_soa_16m_pct_cuda_o3"] >= 80.0
for rm in rec["stack_certification"]["trilingual_readmes_synced"]:
    p = root / rm
    assert p.is_file() and "RELEASE_ERRATUM_V14_V20.md" in p.read_text(encoding="utf-8"), f"README not synced: {rm}"
print(f"[PASS 1/5] M-017 receipt, RTX 3090 digest ({gpu_sha[:12]}...), trilingual README sync & LOC={total} total / {non_empty} non-empty (< 2000) verified")
PY

# 2. Wave A & Wave B closure gates
bash verify/gates/M-015.sh >/dev/null
bash verify/gates/M-016.sh >/dev/null
echo "[PASS 2/5] Wave A (M-015) and Wave B (M-016) closure gates passed"

# 3. Wave C leaf gates (CIO-008 + MIG-014 + live GPU-006 receipt verification)
bash verify/gates/CIO-008.sh >/dev/null
bash verify/gates/MIG-014.sh >/dev/null
echo "[PASS 3/5] Wave C leaves CIO-008 (5 pure-.vuro hotspots + 15/15 XSS) & MIG-014 (V8 cpu-prof + oxc_parser) passed"

# 4. Full repo Ring-0/Ring-1 SPDX + zero-proprietary firewall (including README*.md)
bash verify/gates/M-014.sh >/dev/null
python3 - <<'PY'
import pathlib, re
root = pathlib.Path(".")
# Hex-encoded proprietary tokens so no literal token appears in public repo
banned_hex = [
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
]
banned = [bytes.fromhex(h).decode("ascii").lower() for h in banned_hex]
vmat_re = re.compile(r"(?<![a-z0-9])" + bytes.fromhex("766d6174").decode("ascii") + r"(?![a-z0-9])", re.I)
targets = [root / "README.md", root / "README.zh-CN.md", root / "README.ja.md", *sorted((root / "verify/waves").glob("*"))]
hits = []
for p in targets:
    if not p.is_file():
        continue
    txt = p.read_text(encoding="utf-8", errors="ignore")
    low = txt.lower()
    for b in banned:
        if b in low:
            hits.append((str(p), b))
    if vmat_re.search(txt):
        hits.append((str(p), "vmat"))
assert not hits, f"PROPRIETARY FIREWALL VIOLATIONS: {hits}"
print(f"[PASS 4/5] Zero-proprietary firewall clean across README*.md & verify/waves/ ({len(targets)} files, 0 hits)")
PY

# 5. Full b3ehive v3.3.0 strict-budget stack, boundaries, Gantt & Lean 4.34 b3elean certification
"$B3" validate stack --strict-budget blueprint_stack.json --repo-root .
"$B3" validate boundaries blueprint_stack.json --repo-root .
"$B3" gantt --check blueprint_stack.json --repo-root .
LEAN_OUT="$("$B3" verify-lean stack blueprint_stack.json --repo-root .)"
echo "$LEAN_OUT"
echo "$LEAN_OUT" | grep -q "b3elean CERTIFIED: 78 nodes, 237 edges"
echo "[PASS 5/5] b3ehive v3.3.0 strict-budget + boundaries + Gantt + Lean 4.34 b3elean CERTIFIED (78 nodes, 237 edges)"

echo "=== [M-017] WAVE C & 78/78 STACK CERTIFICATION PASSED (EXIT 0) ==="
