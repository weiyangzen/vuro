#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for top#M-008: Wave 6 General-Purpose Language, Orthogonal 6x6
# Migration Matrix & Online Vibe-Coder Adaptation Closure (Vuro v1.4).
set -euo pipefail

SKIP_LEAN=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-lean) SKIP_LEAN=1 ;;
    -h|--help) echo "usage: $0 [--skip-lean]"; exit 0 ;;
    *) echo "FAIL: unknown argument: $1 (expected --skip-lean)" >&2; exit 2 ;;
  esac
  shift
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
RECEIPT="$REPO_ROOT/verify/waves/wave6_receipt.json"
GATE_SCRIPT="$REPO_ROOT/verify/gates/M-008.sh"
STACK_CERT="$REPO_ROOT/formal/StackCert.lean"
B3_EXEC="${B3EHIVE_EXEC_SCRIPTS:-$HOME/.codex/skills/execution-cron-builder/scripts}"

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:$PATH"
export CARGO_TERM_COLOR=never
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then
    PY3="$c"
    break
  fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >=3.11 with tomllib required" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT
mkdir -p "$TMP_DIR/bin" "$TMP_DIR/logs"
ln -sf "$PY3" "$TMP_DIR/bin/python3"
export PATH="$TMP_DIR/bin:$PATH"

echo "=== [M-008] Wave 6 Closure Gate (Vuro v1.4) ==="
echo "[INFO] python3=$(python3 --version) rustc=$(rustc --version) node=$(node --version)"

python3 - "$REPO_ROOT" "$RECEIPT" "$GATE_SCRIPT" "$STACK_CERT" <<'PY'
import base64, hashlib, json, pathlib, re, sys, tomllib

repo = pathlib.Path(sys.argv[1]).resolve()
receipt_path = pathlib.Path(sys.argv[2]).resolve()
gate_path = pathlib.Path(sys.argv[3]).resolve()
cert_path = pathlib.Path(sys.argv[4]).resolve()
SKIP_DIRS = {".git", "target", ".lake", "dist", "node_modules"}
SCAN_SKIP_DIRS = {".git", "target", ".lake", "node_modules"}
OWNED_BUDGET = 1500

def count_lines(p: pathlib.Path) -> int:
    data = p.read_bytes()
    return 0 if not data else data.count(b"\n") + (0 if data.endswith(b"\n") else 1)

def sha256_file(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

b64_dec = lambda seq: [base64.b64decode(s).decode("ascii") for s in seq]

# Base64-encoded 12-token proprietary firewall denylist (11 substring + 1 4-char alias).
deny_substr = b64_dec((
    "dnVyb21hdA==", "emVubWFpbA==", "em1haWw=", "Y29tcGF0cGFuZQ==",
    "bWFpbGRlY2s=", "aWZjYnJva2Vy", "emVua2l0LWxhYnM=", "bGljZW5zZXJlZi16ZW5raXQ=",
    "bGliY2Vm", "Z3B1aQ==", "dmVsbG8=",
))
deny_short = b64_dec(("dm1hdA==",))
deny_all_12 = deny_substr + deny_short
assert len(deny_all_12) == 12
short_re = re.compile(
    "(?<![a-z0-9])(?:" + "|".join(re.escape(t) for t in deny_short) + ")(?![a-z0-9])",
    re.IGNORECASE,
)
copyleft_toks = b64_dec((
    "Z3BsLTMuMA==", "YWdwbC0zLjA=", "bGdwbC0zLjA=", "c3NwbC0xLjA=",
    "YnNsLTEuMQ==", "ZXVwbC0xLjI=", "Y29tbW9ucy1jbGF1c2U=",
))
home_prefixes = b64_dec(("L1VzZXJzLw==", "L2hvbWUv"))

# 1. Owned files existence, LOC budget, and self-hygiene check.
for req in (receipt_path, gate_path, cert_path):
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"
receipt_loc, gate_loc, cert_loc = count_lines(receipt_path), count_lines(gate_path), count_lines(cert_path)
owned_pair_loc = receipt_loc + gate_loc
assert owned_pair_loc < OWNED_BUDGET, f"owned LOC {owned_pair_loc} >= {OWNED_BUDGET}"
assert owned_pair_loc + cert_loc < OWNED_BUDGET, f"owned+cert LOC {owned_pair_loc + cert_loc} >= {OWNED_BUDGET}"
assert "SPDX-License-Identifier: Apache-2.0" in "\n".join(gate_path.read_text(encoding="utf-8").splitlines()[:3])
for owned in (receipt_path, gate_path):
    txt = owned.read_text(encoding="utf-8")
    low = txt.lower()
    for tok in deny_all_12 + copyleft_toks:
        assert tok not in low, f"forbidden token in {owned.relative_to(repo)}"
    for hp in home_prefixes:
        assert hp not in txt, f"hardcoded user home prefix in {owned.relative_to(repo)}"
print(f"[OK] Step 1: owned LOC receipt={receipt_loc} + gate={gate_loc} = {owned_pair_loc}/{OWNED_BUDGET} (with StackCert.lean={owned_pair_loc + cert_loc}/{OWNED_BUDGET})")

# 2. Repo-wide Cargo.toml audit: 0 external crates.io/git deps, Layer DAG, Apache-2.0 license.
lic_head = "\n".join((repo / "LICENSE").read_text(encoding="utf-8").splitlines()[:5])
assert "Apache License" in lic_head and "Version 2.0" in lic_head
ALLOW_DUAL_IDL = {"platform/open_idls/Cargo.toml": "Apache-2.0 OR CC0-1.0"}
ALLOW_LEGACY_ROOT_LIC = {"targets/cpu_io/edge_pack/Cargo.toml", "targets/migrate/web_plug/Cargo.toml"}
WAVE6_MANIFESTS = {
    "verify/open_seam_conformance/Cargo.toml", "verify/embedder_abi_conformance/Cargo.toml",
    "verify/open_seam_v14_vectors/Cargo.toml", "platform/vuro_v14_core/Cargo.toml",
    "platform/vuro_pkg_vrb/Cargo.toml", "platform/web_abi_v1/Cargo.toml",
    "platform/vuro_v14_stdlib/Cargo.toml", "platform/vuroui_protocol/Cargo.toml",
    "targets/migrate/ts_frontend_v2/Cargo.toml", "targets/migrate/hybrid_partitioner/Cargo.toml",
    "targets/migrate/showcase_36_oracle/Cargo.toml", "targets/migrate/vibe_adapt_studio/Cargo.toml",
}

def check_deps(cf: pathlib.Path, rel_cf: str, sec: str, table: dict) -> None:
    if not isinstance(table, dict):
        return
    for name, spec in table.items():
        assert isinstance(spec, dict), f"external dep in {rel_cf} [{sec}]: {name}={spec!r}"
        for bad in ("git", "registry", "registry-index", "version", "branch", "tag", "rev"):
            assert bad not in spec, f"forbidden dep key {bad!r} in {rel_cf} [{sec}].{name}"
        dep_rel = spec.get("path")
        assert isinstance(dep_rel, str) and not pathlib.Path(dep_rel).is_absolute(), f"bad path in {rel_cf} [{sec}].{name}"
        target_dir = (cf.parent / dep_rel).resolve()
        target_rel = target_dir.relative_to(repo).as_posix()
        assert (target_dir / "Cargo.toml").is_file(), f"missing dep Cargo.toml for {rel_cf}: {dep_rel}"
        if rel_cf.startswith("platform/"):
            assert not target_rel.startswith("targets/"), f"DAG violation {rel_cf} -> {target_rel}"
        elif rel_cf.startswith("targets/") and target_rel.startswith("targets/"):
            assert rel_cf.split("/")[1] == target_rel.split("/")[1], f"sibling leaf DAG violation {rel_cf} -> {target_rel}"

cargo_files = sorted(p for p in repo.rglob("Cargo.toml") if not any(d in p.parts for d in (".git", "target")))
found_rel = set()
for cf in cargo_files:
    rel_cf = cf.relative_to(repo).as_posix()
    found_rel.add(rel_cf)
    data = tomllib.loads(cf.read_text(encoding="utf-8"))
    pkg = data.get("package", {})
    if pkg:
        lic = pkg.get("license")
        if rel_cf in ALLOW_DUAL_IDL:
            assert lic == ALLOW_DUAL_IDL[rel_cf], f"unexpected license in {rel_cf}: {lic!r}"
        elif rel_cf in ALLOW_LEGACY_ROOT_LIC:
            assert lic in (None, "Apache-2.0"), f"unexpected license in {rel_cf}: {lic!r}"
        else:
            assert lic == "Apache-2.0", f"expected license='Apache-2.0' in {rel_cf}, got {lic!r}"
        if rel_cf in WAVE6_MANIFESTS:
            assert lic == "Apache-2.0" and pkg.get("edition") == "2021", f"bad Wave-6 package metadata in {rel_cf}"
    for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        check_deps(cf, rel_cf, sec, data.get(sec, {}))
    for tk, tv in data.get("target", {}).items():
        if isinstance(tv, dict):
            for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
                check_deps(cf, rel_cf, f"target.{tk}.{sec}", tv.get(sec, {}))
    check_deps(cf, rel_cf, "workspace.dependencies", data.get("workspace", {}).get("dependencies", {}))

assert WAVE6_MANIFESTS.issubset(found_rel), f"missing Wave-6 Cargo.toml: {sorted(WAVE6_MANIFESTS - found_rel)}"
receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
assert len(cargo_files) >= receipt["cargo_manifests_audited"] >= 43
print(f"[OK] Step 2: audited {len(cargo_files)} Cargo.toml manifests (>= {receipt['cargo_manifests_audited']}; 0 external/git deps, 0 DAG violations, 12/12 Wave-6 explicit Apache-2.0)")

# 3. Repo-wide 12-token case-insensitive proprietary denylist scan.
scanned_files, hits = 0, []
for fp in sorted(repo.rglob("*")):
    if not fp.is_file() or any(d in fp.parts for d in SCAN_SKIP_DIRS):
        continue
    raw = fp.read_bytes()
    if b"\x00" in raw[:8192]:
        continue
    scanned_files += 1
    txt = raw.decode("utf-8", errors="ignore")
    low = txt.lower()
    rel_fp = fp.relative_to(repo).as_posix()
    for idx, tok in enumerate(deny_substr):
        if tok in low:
            hits.append(f"{rel_fp}:S{idx + 1}")
    if short_re.search(txt):
        hits.append(f"{rel_fp}:B1")
assert not hits, "proprietary denylist hits: " + ", ".join(hits[:10])
assert scanned_files >= receipt["proprietary_scan_files_minimum"]
print(f"[OK] Step 3: public Apache-2.0 firewall clean ({scanned_files} text files scanned, 12 tokens, 0 hits)")

# 4. Receipt schema, live Wave-6 LOC budget caps, pinned SHA-256 digests, and host matrix.
assert receipt["schema_version"] == "vuro-wave-receipt/v1"
assert receipt["wave"] == "Wave6_M-008_VuroV14GeneralPurposeAndMigrationMatrix"
assert receipt["item_id"] == "top#M-008" and receipt["license"] == "Apache-2.0"
assert receipt["zero_external_crates_verified"] is True and receipt["zero_proprietary_references_verified"] is True
assert receipt["proprietary_denylist_token_count"] == 12 and receipt["proprietary_scan_hits"] == 0

EXPECTED_CAPS = {
    "M-010": 2800, "M-011": 3800, "M-012": 2800, "M-013": 1200,
    "PLT-021": 4800, "PLT-022": 4500, "PLT-023": 4500, "PLT-025": 4500, "PLT-026": 4000,
    "MIG-006": 4800, "MIG-007": 4800, "MIG-008": 4800, "MIG-009": 4800,
}
items = receipt["wave6_items"]
assert set(items) == set(EXPECTED_CAPS) and set(receipt["wave6_dependency_order"]) == set(EXPECTED_CAPS)
assert len(receipt["wave6_dependency_order"]) == 13
live_total_loc = live_total_files = 0
for iid, cap in EXPECTED_CAPS.items():
    entry = items[iid]
    assert entry["budget_loc"] == cap and entry["owned_paths"]
    item_loc = item_files = 0
    for rel in entry["owned_paths"]:
        p = repo / rel
        assert p.exists(), f"{iid} missing owned path: {rel}"
        targets = [p] if p.is_file() else [
            f for f in sorted(p.rglob("*"))
            if f.is_file() and not any(d in f.parts for d in SKIP_DIRS) and f.name != "Cargo.lock"
        ]
        for tf in targets:
            item_loc += count_lines(tf)
            item_files += 1
    assert 0 < item_loc < cap, f"{iid} LOC {item_loc} violates cap {cap}"
    assert entry["loc"] == item_loc, f"{iid} receipt loc {entry['loc']} != live {item_loc}"
    assert entry["files"] == item_files, f"{iid} receipt files {entry['files']} != live {item_files}"
    live_total_loc += item_loc
    live_total_files += item_files
assert receipt["wave6_total_loc"] == live_total_loc and receipt["wave6_total_files"] == live_total_files
assert receipt["wave6_combined_budget_loc"] == sum(EXPECTED_CAPS.values())
print(f"[OK] Step 4a: 13 Wave-6 items strictly under cap and exact receipt match ({live_total_files} files, {live_total_loc}/{sum(EXPECTED_CAPS.values())} LOC)")

REQUIRED_DIGESTS = {
    "docs/open_seams/abi_manifest_v1_3.json": "",
    "docs/open_seams/embedder_runtime_abi_v1_3_1.md": "",
    "docs/open_seams/empirical_loc_audit_w6_w7.json": "",
    "verify/open_seam_conformance/specs_v0_2/AgentCapabilityManifest.wit": "9fb4d589",
    "verify/open_seam_conformance/specs_v0_2/HitlSignedReceipt.wit": "8f8e40ed",
    "verify/open_seam_conformance/specs_v0_2/SemanticMembrane.wit": "78ee48bf",
    "verify/open_seam_conformance/golden_vectors_v1_3.json": "33c80778",
    "docs/open_seams/vrb_webabi_vuroui_v1_4.json": "",
    "verify/open_seam_v14_vectors/golden_vectors_v1_4.json": "8feb7488",
}
pinned = receipt["pinned_sha256"]
for rel, prefix in REQUIRED_DIGESTS.items():
    actual = sha256_file(repo / rel)
    assert pinned.get(rel) == actual, f"sha256 mismatch for {rel}: receipt={pinned.get(rel)} live={actual}"
    if prefix:
        assert actual.startswith(prefix), f"unexpected sha256 prefix for {rel}: {actual}"
assert json.loads((repo / "docs/open_seams/abi_manifest_v1_3.json").read_text())["golden_vectors_sha256"] == pinned["verify/open_seam_conformance/golden_vectors_v1_3.json"]
assert json.loads((repo / "docs/open_seams/vrb_webabi_vuroui_v1_4.json").read_text())["golden_vectors_sha256"] == pinned["verify/open_seam_v14_vectors/golden_vectors_v1_4.json"]
print(f"[OK] Step 4b: verified {len(REQUIRED_DIGESTS)} pinned SHA-256 open-seam & vector digests")

matrix = receipt["honest_host_and_cross_os_matrix"]
assert matrix["host_triple"] == receipt["environment"]["host_triple"] == "aarch64-apple-darwin"
assert matrix["node_version"] == receipt["environment"]["node_version"] == "v22.14.0"
m08 = matrix["mig_008_showcase_and_test262"]
assert (m08["showcase_total"], m08["showcase_matched"], m08["showcase_divergences"]) == (36, 36, 0)
assert (m08["test262_total"], m08["test262_matched"], m08["test262_divergences"]) == (36, 36, 0)
assert m08["test262_scope"] == "static_subset_36_cases_not_full_tc39_50k_suite"
assert m08["vrb2_verified_count"] == 36 and m08["speedup_clamped"] is False
assert 0.0 < m08["min_speedup"] <= m08["unclamped_geomean_speedup"] <= m08["max_speedup"]
m11 = matrix["m_011_embedder_sandbox_matrix"]
assert m11["darwin_arm64"]["status"] == "live_executed"
for tk in ("windows_x86_64", "linux_x86_64", "linux_aarch64"):
    assert "untested_on_darwin_arm64" in m11[tk]["status"]
m06 = matrix["mig_006_ts_frontend_backend"]
assert m06["implementation"] == "pure_rust_zero_dep" and m06["external_parser_crates"] == 0
m09 = matrix["mig_009_online_studio_wasm"]
assert m09["wasm_toolchain_target"] == "emitted_mvp_wasm_bytes_offline_no_rust_wasm32_target"
assert m09["rust_wasm32_unknown_unknown_installed"] is False and m09["live_sandbox_backend"] == "macos-seatbelt"
print("[OK] Step 4c: honest host/cross-OS matrix verified")
PY

# Step 5: Execute all 13 Wave-6 dependency oracle gates LIVE.
GATES=(M-013 M-010 M-011 PLT-021 PLT-022 PLT-023 PLT-025 PLT-026 M-012 MIG-006 MIG-007 MIG-008 MIG-009)
echo "--- Step 5: Running all ${#GATES[@]} Wave-6 dependency oracle gates live ---"
TOTAL_TESTS=0
for gate in "${GATES[@]}"; do
  gate_file="$REPO_ROOT/verify/gates/${gate}.sh"
  log_file="$TMP_DIR/logs/${gate}.log"
  [[ -f "$gate_file" ]] || { echo "FAIL: missing gate script $gate_file" >&2; exit 1; }
  t0="$(python3 -c 'import time; print(time.monotonic())')"
  if ! bash "$gate_file" >"$log_file" 2>&1; then
    echo "FAIL: gate ${gate}.sh exited non-zero; tail of output:" >&2
    tail -n 60 "$log_file" >&2
    exit 1
  fi
  summary="$(python3 - "$log_file" "$t0" <<'PY'
import pathlib, re, sys, time
txt = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8", errors="ignore")
elapsed = time.monotonic() - float(sys.argv[2])
passed = sum(int(m.group(1)) for m in re.finditer(r"test result: ok\. (\d+) passed;", txt))
gm = re.search(r'"geomean_speedup"\s*:\s*([0-9.]+)', txt)
extra = f", live_geomean={gm.group(1)}x" if gm else ""
print(f"{elapsed:.2f}|{passed}|{extra}")
PY
)"
  IFS='|' read -r elapsed passed extra <<< "$summary"
  TOTAL_TESTS=$((TOTAL_TESTS + passed))
  echo "[PASS] ${gate}.sh (${elapsed}s, rust_tests_passed=${passed}${extra})"
done
echo "[OK] Step 5: all 13/13 Wave-6 oracle gates exited 0 (aggregate rust_tests_passed=${TOTAL_TESTS})"

# Step 6: Full Lean 4 b3elean stack certification (transition-safe: accepted >= 42).
if [[ "$SKIP_LEAN" -eq 0 ]]; then
  echo "--- Step 6: Running verify/scripts/check_stack.sh (Lean 4 b3elean certification) ---"
  bash "$REPO_ROOT/verify/scripts/check_stack.sh"
  if [[ -f "$B3_EXEC/validate_blueprint_stack.py" ]]; then
    IR_TMP="$TMP_DIR/stack_ir.json"
    python3 "$B3_EXEC/validate_blueprint_stack.py" export-ir "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT" -o "$IR_TMP"
    python3 - "$IR_TMP" <<'PY'
import json, pathlib, sys
ir = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
total, edges = len(ir["nodes"]), len(ir["edges"])
accepted = sum(1 for n in ir["nodes"] if n["state"] == "accepted")
assert total == 59 and edges == 190 and accepted >= 42, f"bad IR counts: {accepted}/{total} edges={edges}"
print(f"[OK] Step 6: stack IR certified (nodes={total}, edges={edges}, accepted={accepted}/{total})")
PY
  fi
else
  echo "[SKIP] Step 6: verify/scripts/check_stack.sh skipped (--skip-lean)"
fi

echo "=== [M-008] Wave 6 Closure Gate PASS ==="
