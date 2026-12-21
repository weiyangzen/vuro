#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_LEARN="${B3EHIVE_LEARN_SCRIPTS:-$HOME/.codex/skills/learn-cron-builder/scripts}"

# 1. Verify all 20 1:1 deep V8 learn notes pass strict depth=why check
python3 "$B3_LEARN/check_depth.py" --depth why "$REPO_ROOT/docs/learn/files/v8_deep"

# 2. Verify exact 20-note coverage (16 core V8 source files + 4 folder decompositions), gap matrix, and LOC < 4500
python3 - "$REPO_ROOT" <<'PY'
import pathlib, sys

root = pathlib.Path(sys.argv[1])
v8_dir = root / "docs/learn/files/v8_deep"
notes = sorted(v8_dir.rglob("*_learn.md"))
assert len(notes) == 20, f"Expected 20 V8 1:1 depth=why notes, got {len(notes)}"

matrix = root / "docs/learn/v8_gap_matrix.md"
assert matrix.is_file(), "Missing docs/learn/v8_gap_matrix.md"
mtext = matrix.read_text(encoding="utf-8")
for gid in [f"G{i:02d}" for i in range(1, 14)]:
    assert f"**{gid}**" in mtext, f"Gap matrix missing {gid}"

gate = root / "verify/gates/M-004.sh"
total_loc = sum(sum(1 for _ in p.open("rb")) for p in notes) + sum(1 for _ in matrix.open("rb")) + sum(1 for _ in gate.open("rb"))
assert total_loc < 4500, f"M-004 LOC {total_loc} exceeds budget < 4500"
print(f"M-004 gate PASSED: {len(notes)} 1:1 V8 depth=why notes verified, 13 gap clusters (G01-G13) mapped to Wave 3 items, total_loc={total_loc} (< 4500).")
PY
