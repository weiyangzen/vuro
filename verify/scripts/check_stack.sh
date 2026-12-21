#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_EXEC_SCRIPTS="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"
B3_LEARN_SCRIPTS="${B3EHIVE_LEARN_SCRIPTS:-$HOME/.codex/skills/learn-cron-builder/scripts}"

python3 "$B3_EXEC_SCRIPTS/validate_blueprint_stack.py" stack "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT"
python3 "$B3_EXEC_SCRIPTS/validate_blueprint_stack.py" boundaries "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT"
python3 "$B3_EXEC_SCRIPTS/render_stack_gantt.py" --check "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT"

if [[ -f "$REPO_ROOT/canon/lessons.tsv" && -f "$B3_LEARN_SCRIPTS/find_lesson.py" ]]; then
  python3 "$B3_LEARN_SCRIPTS/find_lesson.py" --ledger "$REPO_ROOT/canon/lessons.tsv" check
fi

if [[ "${B3_FORMAL_VERIFIER:-auto}" != "off" ]] && command -v lake >/dev/null 2>&1; then
  python3 "$B3_EXEC_SCRIPTS/verify_lean.py" stack "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT"
  B3ELEAN_CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/b3ehive/b3elean"
  B3ELEAN_EXE="$B3ELEAN_CACHE/.lake/build/bin/b3elean"
  TMP_DIR="$(mktemp -d /tmp/vuro_b3e_cert_XXXXXX)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  python3 "$B3_EXEC_SCRIPTS/validate_blueprint_stack.py" export-ir "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT" -o "$TMP_DIR/ir.json"
  "$B3ELEAN_EXE" cert "$TMP_DIR/ir.json" -o "$TMP_DIR/StackCert.lean"
  CERT_OUT="$(cd "$B3ELEAN_CACHE" && lake env lean -DwarningAsError=true -DmaxRecDepth=16384 -DmaxHeartbeats=2000000 "$TMP_DIR/StackCert.lean")"
  echo "$CERT_OUT"
  echo "$CERT_OUT" | grep -Eq "'cert_stack_certified' (does not depend on any axioms|depends on axioms: \[(propext|Classical\.choice|Quot\.sound|, )*\])"
  echo "b3elean kernel cert verified (clean axioms, maxRecDepth=16384, maxHeartbeats=2000000)."
fi
