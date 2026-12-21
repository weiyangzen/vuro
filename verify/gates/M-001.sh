#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
B3_LEARN="${B3EHIVE_LEARN_SCRIPTS:-$HOME/.codex/skills/learn-cron-builder/scripts}"

# 1. Verify all 7 surgical learn notes pass depth=why mechanical check
python3 "$B3_LEARN/check_depth.py" --depth why "$REPO_ROOT/docs/learn/files"

# 2. Verify canon/manifest.tsv entries: pinned 40-char git SHA, level=V, excerpt file exists & sha256 matches exactly
python3 - "$REPO_ROOT" <<'PY'
import csv, hashlib, pathlib, re, sys

root = pathlib.Path(sys.argv[1])
manifest = root / "canon" / "manifest.tsv"
rows = list(csv.DictReader(manifest.open(encoding="utf-8"), delimiter="\t"))
assert len(rows) == 7, f"Expected 7 canon rows, got {len(rows)}"

for r in rows:
    cid = r["id"]
    assert re.fullmatch(r"[0-9a-f]{40}", r["version"]), f"{cid}: invalid commit SHA {r['version']}"
    assert r["level"] == "V", f"{cid}: expected level V, got {r['level']}"
    excerpt = root / "canon" / "excerpts" / f"{cid}.md"
    assert excerpt.is_file(), f"{cid}: missing excerpt {excerpt}"
    actual = hashlib.sha256(excerpt.read_bytes()).hexdigest()
    assert actual == r["sha256"], f"{cid}: sha256 mismatch {actual} != {r['sha256']}"

inst = root / "instruments.tsv"
inst_rows = list(csv.DictReader(inst.open(encoding="utf-8"), delimiter="\t"))
present = {r["id"]: r["status"] for r in inst_rows}
for req in ("perf", "llvm-mca", "ncu", "nsys", "clang-lld", "mlir-tools", "node-v8", "bun-jsc", "rustc-cargo", "hyperfine", "liburing", "lean-lake"):
    assert present.get(req) == "present", f"Required instrument {req} not present (status={present.get(req)})"

print(f"M-001 gate PASSED: {len(rows)} primary-source [V] canon entries verified, all SHA-256 hashes exact, {len(inst_rows)} instruments present.")
PY
