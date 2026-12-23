#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-PLT-01 — Lean 4.34 Formal Soundness Gate (Vuro2Sound.vuro2_monomorph_async_sound)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"

SPEC_FILE="$REPO_ROOT/formal/V20Specs/Vuro2SoundSpec.lean"
PROOF_FILE="$REPO_ROOT/formal/Proofs/Vuro2Sound.lean"
GATE_PATH="$REPO_ROOT/verify/gates/V2-PLT-01.sh"

echo "=== [V2-PLT-01] Lean 4.34 Formal Soundness Gate ==="

# 1. File inventory, LOC budget (< 3800), zero hardcoded host paths & zero sorry/axiom/native_decide
python3 - "$SPEC_FILE" "$PROOF_FILE" "$GATE_PATH" <<'PY'
import pathlib, re, sys

spec = pathlib.Path(sys.argv[1])
proof = pathlib.Path(sys.argv[2])
gate = pathlib.Path(sys.argv[3])

for fp in (spec, proof, gate):
    assert fp.is_file() and fp.stat().st_size > 0, f"missing or empty required file: {fp}"

owned = [spec, proof, gate]
total_loc = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
non_empty = sum(sum(1 for l in p.read_text(encoding="utf-8").splitlines() if l.strip()) for p in owned)
assert total_loc < 3800, f"V2-PLT-01 LOC budget exceeded: {total_loc} >= 3800"

host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
for fp in owned:
    for lineno, line in enumerate(fp.read_text(encoding="utf-8").splitlines(), 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"

forbidden = re.compile(r"\b(sorry|axiom|native_decide|admit)\b")
for fp in (spec, proof):
    in_block = False
    for lineno, line in enumerate(fp.read_text(encoding="utf-8").splitlines(), 1):
        s = line
        if "/-" in s:
            in_block = True
        if in_block:
            if "-/" in s:
                in_block = False
            continue
        code = s.split("--", 1)[0]
        m = forbidden.search(code)
        assert not m, f"forbidden Lean token '{m.group(1)}' in {fp}:{lineno}"

print(f"[PASS 1/4] Token audit (0 sorry/axiom/native_decide), 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 3800)")
PY

# 2. Full `lake build` with 0 warnings across entire formal project (preserving all v1.5/v1.6 targets!)
(
  cd "$REPO_ROOT/formal"
  BUILD_OUT="$(lake build 2>&1)" || { echo "$BUILD_OUT" >&2; exit 1; }
  echo "$BUILD_OUT"
  if echo "$BUILD_OUT" | grep -qiE "(^warning:|warning: )"; then
    echo "FAIL: lake build emitted warnings" >&2
    exit 1
  fi
  lake env lean -DwarningAsError=true V20Specs/Vuro2SoundSpec.lean
  lake env lean -DwarningAsError=true Proofs/Vuro2Sound.lean
)
echo "[PASS 2/4] lake build (all v1.6 + v2.0 targets) & -DwarningAsError=true clean (0 warnings)"

# 3. Run b3ehive verify-lean oracle (lake build + leanchecker + strict axiom allowlist)
B3_BIN=""
for cand in "${B3EHIVE_BIN:-}" "$(command -v b3ehive || true)" "$REPO_ROOT/../b3ehive/bin/b3ehive" "$HOME/GitHub/b3ehive/bin/b3ehive"; do
  if [[ -n "$cand" && -x "$cand" ]]; then B3_BIN="$cand"; break; fi
done
[[ -n "$B3_BIN" ]] || { echo "FAIL: b3ehive CLI not found (set B3EHIVE_BIN or install b3ehive)" >&2; exit 1; }

"$B3_BIN" verify-lean oracle --project "$REPO_ROOT/formal" Vuro2Sound.vuro2_monomorph_async_sound
echo "[PASS 3/4] b3ehive verify-lean oracle passed (leanchecker + strict axiom allowlist)"

# 4. Print exact axiom footprint for receipt auditing
AXIOM_OUT="$(cd "$REPO_ROOT/formal" && printf 'import Vuro2Sound\n#print axioms Vuro2Sound.vuro2_monomorph_async_sound\n' | lake env lean -DwarningAsError=true --stdin)"
echo "[PASS 4/4] Axiom footprint: $AXIOM_OUT"
echo "=== [V2-PLT-01] GATE PASSED (EXIT 0) ==="
