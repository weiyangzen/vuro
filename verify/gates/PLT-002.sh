#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_EXEC_SCRIPTS="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"

export PATH="$HOME/.elan/bin:$PATH"

# 1. Verify canonical VURO v1 specification artifacts exist and are well-formed.
SPEC_DIR="$REPO_ROOT/platform/spec"
for req in \
  "$SPEC_DIR/vuro_spec_v1.md" \
  "$SPEC_DIR/grammar.ebnf" \
  "$SPEC_DIR/diagnostics_schema.json" \
  "$REPO_ROOT/formal/lean-toolchain" \
  "$REPO_ROOT/formal/lakefile.toml" \
  "$REPO_ROOT/formal/Specs/EffectSoundness.lean" \
  "$REPO_ROOT/formal/Specs/HandleSafety.lean" \
  "$REPO_ROOT/formal/Proofs/VuroFormal.lean"
do
  if [[ ! -s "$req" ]]; then
    echo "ERROR: missing or empty required PLT-002 artifact: $req" >&2
    exit 1
  fi
done

# 2. Validate diagnostics JSON schema & platform boundary hygiene.
python3 - "$REPO_ROOT" <<'PY'
import json
import pathlib
import re
import sys

repo = pathlib.Path(sys.argv[1])
schema_path = repo / "platform/spec/diagnostics_schema.json"
schema = json.loads(schema_path.read_text(encoding="utf-8"))

req_fields = {"code", "severity", "span", "message", "fix_hint", "counterexample"}
missing = req_fields - set(schema.get("required", []))
if missing:
    raise SystemExit(f"ERROR: diagnostics_schema.json missing required fields: {sorted(missing)}")

# Verify boundary invariant: no leaf target root string appears in platform/spec/.
manifest = json.loads((repo / "blueprint_stack.json").read_text(encoding="utf-8"))
leaf_roots = list(manifest.get("boundaries", {}).get("leaf_roots", {}).values())
for fp in sorted((repo / "platform/spec").rglob("*")):
    if fp.is_file():
        txt = fp.read_text(encoding="utf-8")
        for lr in leaf_roots:
            if lr and lr in txt:
                raise SystemExit(f"ERROR: boundary leakage '{lr}' found in {fp}")

# Verify zero sorry, custom axiom, or native_decide tokens in Lean source code.
forbidden = re.compile(r"\b(sorry|axiom|native_decide)\b")
for sub in ("formal/Specs", "formal/Proofs"):
    for fp in sorted((repo / sub).rglob("*.lean")):
        lines = fp.read_text(encoding="utf-8").splitlines()
        in_block = False
        for lineno, line in enumerate(lines, 1):
            stripped = line
            if "/-" in stripped:
                in_block = True
            if in_block:
                if "-/" in stripped:
                    in_block = False
                continue
            code = stripped.split("--", 1)[0]
            m = forbidden.search(code)
            if m:
                raise SystemExit(f"ERROR: forbidden Lean token '{m.group(1)}' in {fp}:{lineno}")

print("Spec artifacts, diagnostics schema, boundary hygiene, and Lean token audit passed.")
PY

# 3. Kernel-certify VuroFormal.core_soundness (lake build + leanchecker + strict axiom allowlist).
python3 "$B3_EXEC_SCRIPTS/verify_lean.py" oracle lean:VuroFormal.core_soundness \
  --project "$REPO_ROOT/formal" \
  --spec-dir Specs
