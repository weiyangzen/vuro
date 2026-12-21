#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for top#M-009: Wave 7 Post-NPM / Post-JS Sovereign Language Closure (Vuro v2.0).
set -euo pipefail

FULL_MODE=0
SKIP_LEAN=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --full) FULL_MODE=1 ;;
    --skip-lean) SKIP_LEAN=1 ;;
    -h|--help) echo "usage: $0 [--full] [--skip-lean]"; exit 0 ;;
    *) echo "FAIL: unknown argument: $1 (expected --full or --skip-lean)" >&2; exit 2 ;;
  esac
  shift
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
RECEIPT="$REPO_ROOT/verify/waves/wave7_sovereign_receipt.json"
GATE_SCRIPT="$REPO_ROOT/verify/gates/M-009.sh"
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

echo "=== [M-009] Wave 7 Post-NPM / Post-JS Sovereign Language Closure Gate (Vuro v2.0) ==="
echo "[INFO] python3=$(python3 --version) rustc=$(rustc --version) node=$(node --version) full=${FULL_MODE} skip_lean=${SKIP_LEAN}"

python3 - "$REPO_ROOT" "$RECEIPT" "$GATE_SCRIPT" "$STACK_CERT" <<'PY'
import base64, copy, hashlib, json, os, pathlib, re, sys, tomllib

repo = pathlib.Path(sys.argv[1]).resolve()
receipt_path = pathlib.Path(sys.argv[2]).resolve()
gate_path = pathlib.Path(sys.argv[3]).resolve()
cert_path = pathlib.Path(sys.argv[4]).resolve()
SKIP_DIRS = {".git", "target", ".lake", "dist", "node_modules"}
SCAN_SKIP_DIRS = {".git", "target", ".lake", "node_modules"}
PAIR_BUDGET, TOTAL_BUDGET = 1100, 1500

def count_lines(p: pathlib.Path) -> int:
    data = p.read_bytes()
    return 0 if not data else data.count(b"\n") + (0 if data.endswith(b"\n") else 1)

def sha256_file(p: pathlib.Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

def measure_paths(rels: list[str]) -> tuple[int, int]:
    files = loc = 0
    for rel in rels:
        p = repo / rel
        assert p.exists(), f"missing owned path: {rel}"
        targets = [p] if p.is_file() else [
            f for f in sorted(p.rglob("*"))
            if f.is_file() and not any(d in f.parts for d in SKIP_DIRS) and f.name != "Cargo.lock"
        ]
        for tf in targets:
            files += 1
            loc += count_lines(tf)
    return files, loc

b64_dec = lambda seq: [base64.b64decode(s).decode("ascii") for s in seq]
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

# Step 1: Owned pair existence, executable bit, LOC budgets, and raw-substring self-hygiene.
for req in (receipt_path, gate_path, cert_path):
    assert req.is_file() and req.stat().st_size > 0, f"missing/empty required file: {req}"
assert os.access(gate_path, os.X_OK), "M-009.sh must be executable"
receipt_loc, gate_loc, cert_loc = count_lines(receipt_path), count_lines(gate_path), count_lines(cert_path)
pair_loc = receipt_loc + gate_loc
assert pair_loc < PAIR_BUDGET, f"owned pair LOC {pair_loc} >= {PAIR_BUDGET}"
assert pair_loc + cert_loc < TOTAL_BUDGET, f"owned+cert LOC {pair_loc + cert_loc} >= {TOTAL_BUDGET}"
assert "SPDX-License-Identifier: Apache-2.0" in "\n".join(gate_path.read_text(encoding="utf-8").splitlines()[:3])
for owned in (receipt_path, gate_path):
    txt = owned.read_text(encoding="utf-8")
    low = txt.lower()
    for tok in deny_all_12 + copyleft_toks:
        assert tok not in low, f"forbidden token in {owned.relative_to(repo)}"
    for hp in home_prefixes:
        assert hp not in txt, f"hardcoded user home prefix in {owned.relative_to(repo)}"
print(f"[OK] Step 1: owned LOC receipt={receipt_loc} + gate={gate_loc} = {pair_loc}/{PAIR_BUDGET} (with StackCert.lean={pair_loc + cert_loc}/{TOTAL_BUDGET})")

# Step 2: Repo-wide Cargo.toml audit (>= 45 manifests, 0 external/git deps, Layer DAG, Apache-2.0).
lic_head = "\n".join((repo / "LICENSE").read_text(encoding="utf-8").splitlines()[:5])
assert "Apache License" in lic_head and "Version 2.0" in lic_head
ALLOW_DUAL_IDL = {"platform/open_idls/Cargo.toml": "Apache-2.0 OR CC0-1.0"}
ALLOW_LEGACY_ROOT_LIC = {"targets/cpu_io/edge_pack/Cargo.toml", "targets/migrate/web_plug/Cargo.toml"}
STRICT_W6_W7 = {
    "verify/open_seam_conformance/Cargo.toml", "verify/embedder_abi_conformance/Cargo.toml",
    "verify/open_seam_v14_vectors/Cargo.toml", "platform/vuro_v14_core/Cargo.toml",
    "platform/vuro_pkg_vrb/Cargo.toml", "platform/web_abi_v1/Cargo.toml",
    "platform/vuro_v14_stdlib/Cargo.toml", "platform/vuroui_protocol/Cargo.toml",
    "targets/migrate/ts_frontend_v2/Cargo.toml", "targets/migrate/hybrid_partitioner/Cargo.toml",
    "targets/migrate/showcase_36_oracle/Cargo.toml", "targets/migrate/vibe_adapt_studio/Cargo.toml",
    "platform/sovereign_registry/Cargo.toml", "targets/migrate/sovereign_graduation/Cargo.toml",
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
found_rel, explicit_apache = set(), 0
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
            assert lic == "Apache-2.0", f"expected Apache-2.0 in {rel_cf}, got {lic!r}"
            explicit_apache += 1
        if rel_cf in STRICT_W6_W7:
            assert lic == "Apache-2.0" and pkg.get("edition") == "2021", f"bad W6/W7 metadata in {rel_cf}"
    for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        check_deps(cf, rel_cf, sec, data.get(sec, {}))
    for tv in data.get("target", {}).values():
        if isinstance(tv, dict):
            for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
                check_deps(cf, rel_cf, f"target.{sec}", tv.get(sec, {}))
    check_deps(cf, rel_cf, "workspace.dependencies", data.get("workspace", {}).get("dependencies", {}))
assert STRICT_W6_W7.issubset(found_rel), f"missing W6/W7 Cargo.toml: {sorted(STRICT_W6_W7 - found_rel)}"
assert len(cargo_files) >= 45 and explicit_apache >= 42
print(f"[OK] Step 2: audited {len(cargo_files)} Cargo.toml manifests ({explicit_apache} explicit Apache-2.0, 3 grandfathered pre-W6 baselines, 14/14 W6+W7 Apache-2.0/2021, 0 external/git deps, 0 DAG violations)")

# Step 3: Repo-wide 12-token case-insensitive proprietary denylist scan.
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
print(f"[OK] Step 3: public Apache-2.0 firewall clean ({scanned_files} text files scanned, 12 tokens, 0 hits)")

# Step 4: Live LOC, pinned SHA-256, sovereign metrics, and honest scope validator.
w6_src = json.loads((repo / "verify/waves/wave6_receipt.json").read_text(encoding="utf-8"))
W7_SPECS = {
    "PLT-024": (["platform/sovereign_registry", "verify/gates/PLT-024.sh"], 4800),
    "MIG-010": (["targets/migrate/sovereign_graduation", "verify/gates/MIG-010.sh"], 4800),
}
live_w7 = {k: (*measure_paths(paths), cap) for k, (paths, cap) in W7_SPECS.items()}
live_w6 = {}
for k, entry in w6_src["wave6_items"].items():
    f, l = measure_paths(entry["owned_paths"])
    assert (f, l) == (entry["files"], entry["loc"]), f"Wave-6 drift in {k}"
    live_w6[k] = (f, l, entry["budget_loc"])
live_w6["M-008"] = (*measure_paths(["verify/waves/wave6_receipt.json", "verify/gates/M-008.sh"]), 1500)

REQUIRED_DIGESTS = {
    "verify/waves/wave5_receipt.json": "",
    "verify/waves/wave6_receipt.json": "",
    "verify/gates/M-008.sh": "",
    "verify/gates/PLT-024.sh": "",
    "verify/gates/MIG-010.sh": "",
    "docs/open_seams/abi_manifest_v1_3.json": "",
    "docs/open_seams/embedder_runtime_abi_v1_3_1.md": "",
    "docs/open_seams/empirical_loc_audit_w6_w7.json": "",
    "docs/open_seams/vrb_webabi_vuroui_v1_4.json": "",
    "verify/open_seam_conformance/specs_v0_2/AgentCapabilityManifest.wit": "9fb4d589",
    "verify/open_seam_conformance/specs_v0_2/HitlSignedReceipt.wit": "8f8e40ed",
    "verify/open_seam_conformance/specs_v0_2/SemanticMembrane.wit": "78ee48bf",
    "verify/open_seam_conformance/golden_vectors_v1_3.json": "33c80778",
    "verify/open_seam_v14_vectors/golden_vectors_v1_4.json": "8feb7488",
}
live_sha = {rel: sha256_file(repo / rel) for rel in REQUIRED_DIGESTS}
abi_v13_gv = json.loads((repo / "docs/open_seams/abi_manifest_v1_3.json").read_text(encoding="utf-8"))["golden_vectors_sha256"]
abi_v14_gv = json.loads((repo / "docs/open_seams/vrb_webabi_vuroui_v1_4.json").read_text(encoding="utf-8"))["golden_vectors_sha256"]
ctx = {
    "cargo_count": len(cargo_files), "explicit_apache": explicit_apache,
    "scanned_files": scanned_files, "live_w7": live_w7, "live_w6": live_w6,
    "live_sha": live_sha, "abi_v13_gv": abi_v13_gv, "abi_v14_gv": abi_v14_gv,
}

def validate_receipt(rec: dict, c: dict) -> None:
    assert rec["schema_version"] == "vuro-wave-receipt/v1"
    assert rec["wave"] == "Wave7_M-009_VuroV20PostJsSovereignClosure"
    assert rec["item_id"] == "top#M-009" and rec["layer"] == "L14" and rec["license"] == "Apache-2.0"
    assert rec["status"] == "PASS", f"non-PASS status: {rec['status']!r}"
    assert rec["zero_external_crates_verified"] is True and rec["zero_proprietary_references_verified"] is True
    assert rec["proprietary_denylist_token_count"] == 12 and rec["proprietary_scan_hits"] == 0
    assert c["scanned_files"] >= rec["proprietary_scan_files_minimum"] >= 736
    assert c["cargo_count"] >= rec["cargo_manifests_audited"] >= 45
    cla = rec["cargo_license_audit"]
    assert cla["wave6_manifests_total"] == 12 and cla["wave7_manifests_total"] == 2
    assert cla["wave6_wave7_manifests_explicit_apache_2_0"] == 14
    assert c["explicit_apache"] >= cla["repo_manifests_explicit_apache_2_0"] >= 42
    assert cla["external_crates_io_or_git_deps"] == 0 and cla["layer_dag_violations"] == 0
    assert set(rec["wave7_dependency_order"]) == {"M-008", "PLT-024", "MIG-010"}
    assert set(rec["wave7_items"]) == set(c["live_w7"])
    for k, (f, l, cap) in c["live_w7"].items():
        e = rec["wave7_items"][k]
        assert 0 < l < cap and e["budget_loc"] == cap
        assert e["files"] == f and e["loc"] == l, f"{k} LOC/files mismatch"
    w7_f = sum(v[0] for v in c["live_w7"].values())
    w7_l = sum(v[1] for v in c["live_w7"].values())
    assert rec["wave7_impl_total_files"] == w7_f and rec["wave7_impl_total_loc"] == w7_l
    assert rec["wave7_impl_combined_budget_loc"] == 9600
    w6r = rec["wave6_rollup"]
    assert set(w6r["items"]) == set(c["live_w6"])
    for k, (f, l, cap) in c["live_w6"].items():
        e = w6r["items"][k]
        assert 0 < l < cap and e["files"] == f and e["loc"] == l and e["budget_loc"] == cap, f"W6 {k} mismatch"
    w6_13_f = sum(v[0] for k, v in c["live_w6"].items() if k != "M-008")
    w6_13_l = sum(v[1] for k, v in c["live_w6"].items() if k != "M-008")
    w6_14_f, w6_14_l = w6_13_f + c["live_w6"]["M-008"][0], w6_13_l + c["live_w6"]["M-008"][1]
    assert (w6r["wave6_13_deps_total_files"], w6r["wave6_13_deps_total_loc"]) == (w6_13_f, w6_13_l)
    assert (w6r["wave6_14_total_files"], w6r["wave6_14_total_loc"]) == (w6_14_f, w6_14_l)
    assert rec["wave6_plus_wave7_excl_m009_files"] == w6_14_f + w7_f
    assert rec["wave6_plus_wave7_excl_m009_loc"] == w6_14_l + w7_l
    pinned = rec["pinned_sha256"]
    for rel, prefix in REQUIRED_DIGESTS.items():
        actual = c["live_sha"][rel]
        assert pinned.get(rel) == actual, f"sha256 mismatch for {rel}"
        if prefix:
            assert actual.startswith(prefix), f"bad sha256 prefix for {rel}"
    assert c["abi_v13_gv"] == pinned["verify/open_seam_conformance/golden_vectors_v1_3.json"]
    assert c["abi_v14_gv"] == pinned["verify/open_seam_v14_vectors/golden_vectors_v1_4.json"]
    p24 = rec["sovereign_closure"]["plt_024_registry"]
    assert p24["postinstall_hooks_allowed"] == 0 and p24["vurohir_bc_allowed_in_sovereign"] is False
    assert p24["js_bytes"] == 0 and p24["package_json_count"] == 0 and p24["node_modules_entries"] == 0
    assert p24["leak_rejected"] is True and p24["mirror_verified"] is True and p24["pure_sovereign_certified"] is True
    m10 = rec["sovereign_closure"]["mig_010_graduation"]
    assert m10["apps_graduated"] == 12 and m10["v8_matched"] == 12 and m10["v8_divergences"] == 0
    assert m10["total_tier_c_after"] == 0 and m10["total_js_bytes"] == 0
    assert m10["total_package_json_count"] == 0 and m10["total_node_modules_entries"] == 0
    assert m10["registry_tree_size"] == 12 and m10["contracts_verified"] == 12 and m10["contract_negative_rejects"] == 12
    assert m10["all_inclusion_proofs_verified"] is True and m10["consistency_chain_verified"] is True
    assert m10["speedup_clamped"] is False and 0.0 < m10["min_speedup_sample"] <= m10["unclamped_geomean_speedup_sample"] <= m10["max_speedup_sample"]
    notes = rec["honest_scope_notes"]
    assert notes["host_triple"] == "aarch64-apple-darwin" and notes["node_version"] == "v22.14.0"
    sb = notes["m_011_cross_os_sandbox"]
    assert "live_executed" in sb["darwin_arm64"]
    for tk in ("windows_x86_64", "linux_x86_64", "linux_aarch64"):
        assert "untested_on_darwin_arm64" in sb[tk]
    assert notes["mig_009_online_studio_wasm"]["rust_wasm32_unknown_unknown_installed"] is False
    assert notes["mig_006_ts_frontend"]["implementation"] == "pure_rust_zero_dep"
    assert notes["mig_006_ts_frontend"]["external_parser_crates"] == 0
    assert rec["pending_release_tags"] == notes["pending_release_tags"] == ["v1.3.0", "v1.3.1", "v1.4.0", "v2.0.0"]
    assert "compiled native Rust/Vuro reference kernels" in notes["mig_008_mig_010_v8_parity_and_speedup"]

receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
validate_receipt(receipt, ctx)
print(f"[OK] Step 4: receipt verified (PLT-024={live_w7['PLT-024'][1]}/4800, MIG-010={live_w7['MIG-010'][1]}/4800, W6-14={receipt['wave6_rollup']['wave6_14_total_loc']}/53600, {len(REQUIRED_DIGESTS)} pinned SHA-256 digests)")

# Step 5: In-memory negative self-tests verifying fail-closed receipt validation.
def flip_hex(s: str) -> str:
    return s[:-1] + ("0" if s[-1] != "0" else "1")

mutations = [
    ("plt024_loc_drift", lambda r: r["wave7_items"]["PLT-024"].__setitem__("loc", r["wave7_items"]["PLT-024"]["loc"] + 1)),
    ("wave6_loc_drift", lambda r: r["wave6_rollup"].__setitem__("wave6_14_total_loc", r["wave6_rollup"]["wave6_14_total_loc"] - 1)),
    ("total_js_bytes_nonzero", lambda r: r["sovereign_closure"]["mig_010_graduation"].__setitem__("total_js_bytes", 1)),
    ("v8_divergences_nonzero", lambda r: r["sovereign_closure"]["mig_010_graduation"].__setitem__("v8_divergences", 1)),
    ("apps_graduated_lt_12", lambda r: r["sovereign_closure"]["mig_010_graduation"].__setitem__("apps_graduated", 11)),
    ("tampered_wave6_receipt_sha256", lambda r: r["pinned_sha256"].__setitem__("verify/waves/wave6_receipt.json", flip_hex(r["pinned_sha256"]["verify/waves/wave6_receipt.json"]))),
    ("non_pass_status", lambda r: r.__setitem__("status", "FAIL")),
    ("postinstall_hooks_nonzero", lambda r: r["sovereign_closure"]["plt_024_registry"].__setitem__("postinstall_hooks_allowed", 1)),
]
for label, mutate in mutations:
    bad = copy.deepcopy(receipt)
    mutate(bad)
    try:
        validate_receipt(bad, ctx)
    except AssertionError:
        continue
    raise SystemExit(f"FAIL: negative self-test did not reject mutation: {label}")
assert len(mutations) >= receipt["negative_selftests_required"] >= 6
print(f"[OK] Step 5: {len(mutations)}/{len(mutations)} in-memory negative self-tests rejected as expected")
PY

# Step 6: Optional --full re-execution of Wave-6 closure gate M-008.sh.
if [[ "$FULL_MODE" -eq 1 ]]; then
  echo "--- Step 6: Running M-008.sh --skip-lean (--full mode) ---"
  M008_LOG="$TMP_DIR/logs/M-008.log"
  if ! bash "$REPO_ROOT/verify/gates/M-008.sh" --skip-lean >"$M008_LOG" 2>&1; then
    echo "FAIL: M-008.sh exited non-zero; tail:" >&2
    tail -n 60 "$M008_LOG" >&2
    exit 1
  fi
  echo "[PASS] Step 6: M-008.sh --skip-lean exited 0"
else
  echo "[INFO] Step 6: M-008.sh pinned by SHA-256 (pass --full to also re-run all 13 Wave-6 gates live)"
fi

# Step 7: Execute PLT-024.sh and MIG-010.sh LIVE and assert deterministic sovereign invariants.
echo "--- Step 7: Running Wave-7 oracle gates PLT-024.sh and MIG-010.sh live ---"
for gate in PLT-024 MIG-010; do
  gate_file="$REPO_ROOT/verify/gates/${gate}.sh"
  log_file="$TMP_DIR/logs/${gate}.log"
  [[ -x "$gate_file" ]] || { echo "FAIL: missing executable $gate_file" >&2; exit 1; }
  t0="$(python3 -c 'import time; print(time.monotonic())')"
  if ! bash "$gate_file" >"$log_file" 2>&1; then
    echo "FAIL: ${gate}.sh exited non-zero; tail:" >&2
    tail -n 60 "$log_file" >&2
    exit 1
  fi
  python3 - "$gate" "$log_file" "$RECEIPT" "$t0" <<'PY'
import json, pathlib, re, sys, time
gate, txt = sys.argv[1], pathlib.Path(sys.argv[2]).read_text(encoding="utf-8", errors="ignore")
rec = json.loads(pathlib.Path(sys.argv[3]).read_text(encoding="utf-8"))
elapsed = time.monotonic() - float(sys.argv[4])
passed = sum(int(m.group(1)) for m in re.finditer(r"test result: ok\. (\d+) passed;", txt))
failed = sum(int(m.group(1)) for m in re.finditer(r"(\d+) failed;", txt))
assert failed == 0, f"{gate} had {failed} failed tests"
if gate == "PLT-024":
    assert passed >= rec["sovereign_closure"]["plt_024_registry"]["adversarial_tests_min"]
    m = re.search(r"\[INFO\] selftest: (\{.*\})", txt)
    assert m, "missing PLT-024 selftest JSON"
    st = json.loads(m.group(1))
    assert st["status"] == "ok" and st["js_bytes"] == 0 and st["package_json_count"] == 0
    assert st["node_modules_entries"] == 0 and st["leak_rejected"] is True and st["pure_sovereign_certified"] is True
    print(f"[PASS] PLT-024.sh ({elapsed:.2f}s, tests_passed={passed}, js_bytes=0, pure_sovereign_certified=true)")
else:
    m10 = rec["sovereign_closure"]["mig_010_graduation"]
    assert passed >= m10["adversarial_tests_min"]
    m = re.search(
        r"12/12 graduated \| js_bytes=(\d+) package_json=(\d+) node_modules=(\d+) "
        r"\| tree_size=(\d+) root=([0-9a-f]+)\.\.\. \| node=(\S+) v8_divergences=(\d+) "
        r"\| unclamped_geomean_speedup=([0-9.]+)x", txt,
    )
    assert m, "missing MIG-010 graduation summary line"
    assert (int(m.group(1)), int(m.group(2)), int(m.group(3)), int(m.group(4)), int(m.group(7))) == (0, 0, 0, 12, 0)
    assert m.group(5) == m10["merkle_root"][:16] and m.group(6) == "v22.14.0" and float(m.group(8)) > 0.0
    assert "vuro-graduate --selftest passed" in txt
    print(f"[PASS] MIG-010.sh ({elapsed:.2f}s, tests_passed={passed}, apps=12/12, js_bytes=0, root={m.group(5)}..., v8_divergences=0, live_geomean={m.group(8)}x)")
PY
done

# Step 8: Full Lean 4 b3elean stack certification (transition-safe: accepted >= 42).
if [[ "$SKIP_LEAN" -eq 0 ]]; then
  echo "--- Step 8: Running verify/scripts/check_stack.sh (Lean 4 b3elean certification) ---"
  STACK_LOG="$TMP_DIR/logs/check_stack.log"
  if ! bash "$REPO_ROOT/verify/scripts/check_stack.sh" >"$STACK_LOG" 2>&1; then
    cat "$STACK_LOG" >&2
    exit 1
  fi
  cat "$STACK_LOG"
  grep -q "b3elean kernel cert verified" "$STACK_LOG"
  grep -Eq "'cert_stack_certified' (does not depend on any axioms|depends on axioms: \[(propext|Quot\.sound|, )*\])" "$STACK_LOG"
  ! grep -q "sorryAx" "$STACK_LOG"
  [[ -f "$B3_EXEC/validate_blueprint_stack.py" ]] || { echo "FAIL: missing validate_blueprint_stack.py" >&2; exit 1; }
  IR_TMP="$TMP_DIR/stack_ir.json"
  python3 "$B3_EXEC/validate_blueprint_stack.py" export-ir "$REPO_ROOT/blueprint_stack.json" --repo-root "$REPO_ROOT" -o "$IR_TMP"
  python3 - "$IR_TMP" <<'PY'
import json, pathlib, sys
ir = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
total, edges = len(ir["nodes"]), len(ir["edges"])
accepted = sum(1 for n in ir["nodes"] if n["state"] == "accepted")
assert total == 59 and edges == 190 and accepted >= 42, f"bad IR counts: {accepted}/{total} edges={edges}"
print(f"[OK] Step 8: stack IR certified (nodes={total}, edges={edges}, accepted={accepted}/{total})")
PY
else
  echo "[SKIP] Step 8: verify/scripts/check_stack.sh skipped (--skip-lean)"
fi

echo "=== [M-009] Wave 7 Post-NPM / Post-JS Sovereign Language Closure Gate PASS ==="
