#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# M-016 — Wave B Public Launch Closure Gate (Hero 5, VuroEval-50 & <4 KB llms.txt).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
export RUSTUP_TOOLCHAIN="stable-aarch64-apple-darwin"

cd "$REPO_ROOT"

echo "=== [M-016] Wave B Vibe-Coder & VuroEval-50 Closure Gate ==="

# 1. Run live MIG-013 oracle gate
bash verify/gates/MIG-013.sh

# 2. Verify receipt schema, llms.txt SHA-256 & byte budget, zero fabricated LLM scores, LOC < 1800
python3 - <<'PY'
import hashlib, json, pathlib
root = pathlib.Path(".")
owned = [
    root / "verify/waves/wave_b_vuroeval50_receipt.json",
    root / "verify/gates/M-016.sh",
]
total = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
non_empty = sum(sum(1 for l in p.read_text(encoding="utf-8").splitlines() if l.strip()) for p in owned)
assert total < 1800, f"M-016 LOC budget exceeded: {total} >= 1800"

rec = json.loads((root / "verify/waves/wave_b_vuroeval50_receipt.json").read_text(encoding="utf-8"))
llms_bytes = (root / "docs/llms.txt").read_bytes()
llms_sha = hashlib.sha256(llms_bytes).hexdigest()
assert len(llms_bytes) <= 4096, f"docs/llms.txt too large: {len(llms_bytes)} > 4096"
assert rec["llms_txt"]["sha256"] == llms_sha, f"llms.txt sha mismatch: {llms_sha}"
assert rec["hero5_static_catch"]["bugs_caught_statically"] == 4
assert rec["vuroeval_50"]["vuro_ref_eq_wasm32_passed"] == 50
assert rec["vuroeval_50"]["typescript_node22_passed"] == 50
assert rec["vuroeval_50"]["rust_arm64_passed"] == 50
assert rec["vuroeval_50"]["fabricated_llm_scores"] is False
print(f"[PASS] M-016 receipt verified: llms.txt={len(llms_bytes)}B (sha={llms_sha[:12]}...), VuroEval-50=50/50, fabricated_llm_scores=False, owned LOC={total} total / {non_empty} non-empty (< 1800)")
PY

echo "=== [M-016] WAVE B CLOSURE PASSED (EXIT 0) ==="
