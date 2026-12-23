#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-M-01 — Vuro v2.0 Constitutional Language Spec, ABI Freeze, Cargo Workspace & SPDX Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" && -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
  export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 with tomllib required" >&2; exit 1; }

cd "$REPO_ROOT"
echo "=== [V2-M-01] Vuro v2.0 Spec, Frozen ABI Matrix, Workspace & SPDX Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version)"

# 1. Verify owned files, LOC budget (< 2800), zero hardcoded host paths, ABI matrix hashes & SPDX audit
"$PY3" - "$REPO_ROOT" <<'PY'
import hashlib, json, pathlib, re, sys, tomllib

repo = pathlib.Path(sys.argv[1])
spec_path = repo / "docs/v2_language_spec.md"
abi_path = repo / "docs/v2_abi_compat_matrix.json"
gate_path = repo / "verify/gates/V2-M-01.sh"
root_cargo = repo / "Cargo.toml"

for p in (spec_path, abi_path, gate_path, root_cargo):
    assert p.is_file() and p.stat().st_size > 0, f"missing or empty required file: {p}"

owned = [spec_path, abi_path, gate_path]
total_loc = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
non_empty = sum(sum(1 for l in p.read_text(encoding="utf-8").splitlines() if l.strip()) for p in owned)
assert total_loc < 2800, f"V2-M-01 LOC budget exceeded: {total_loc} >= 2800"

# Zero hardcoded host path check across V2-M-01 owned files + root Cargo.toml
host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
for p in owned + [root_cargo]:
    txt = p.read_text(encoding="utf-8")
    for idx, line in enumerate(txt.splitlines(), 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {p}:{idx}: {line}"

# Validate docs/v2_language_spec.md required sections
spec_txt = spec_path.read_text(encoding="utf-8")
for kw in (
    "vuro_rt_v1", "VRB2", "HitlSignedReceipt@0.3.0", "MAX_MONO_DEPTH",
    "async", "await", "scope", "vuro.toml",
    "native-macos-arm64", "native-win-x64", "native-linux-x64", "native-linux-arm64",
    "E_MONO_DEPTH", "E_LEASE_ACROSS_AWAIT", "E_RECURSIVE_IN_TABLE", "E_IMPORT_CYCLE",
):
    assert kw in spec_txt, f"docs/v2_language_spec.md missing required topic: {kw}"

# Validate docs/v2_abi_compat_matrix.json + live SHA-256 verification of frozen WIT contracts
abi = json.loads(abi_path.read_text(encoding="utf-8"))
assert abi["schema"] == "vuro.v2_abi_compat_matrix.v1"
assert abi["blueprint_item"] == "Vuro_V2_Master#V2-M-01"
assert abi["frozen_v16_abis"]["vuro_rt_v1"]["soa_column_alignment_bytes"] == 16
assert abi["frozen_v16_abis"]["vrb2"]["header_bytes"] == 112
assert abi["frozen_v16_abis"]["vuro_host_abi_v2"]["reactor_completion_bytes"] == 24
assert len(abi["cli_targets"]["v16_frozen_targets"]) == 9
assert len(abi["cli_targets"]["v20_additive_native_aot_targets"]) == 4

for wit in abi["frozen_v16_abis"]["hitl_signed_receipt"]["specs"]:
    wp = repo / wit["path"]
    assert wp.is_file(), f"frozen WIT missing: {wp}"
    got = hashlib.sha256(wp.read_bytes()).hexdigest()
    assert got == wit["sha256"], f"frozen WIT hash drift for {wp}: got {got}, expected {wit['sha256']}"

# Validate root Cargo.toml workspace and SPDX license cleanliness (0 GPL/AGPL/LGPL)
ws_toml = tomllib.loads(root_cargo.read_text(encoding="utf-8"))
assert "workspace" in ws_toml, "root Cargo.toml must define [workspace]"
allowed_spdx = set(abi["license_policy"]["allowed_spdx"])
forbidden_prefixes = tuple(p.upper() for p in abi["license_policy"]["forbidden_spdx_prefixes"])

checked_manifests = 0
for mpath in [root_cargo] + sorted((repo / "platform").glob("*/Cargo.toml")):
    data = tomllib.loads(mpath.read_text(encoding="utf-8"))
    pkg = data.get("package")
    if pkg:
        checked_manifests += 1
        lic = pkg.get("license")
        lic_file = pkg.get("license-file")
        if isinstance(lic, dict) and lic.get("workspace"):
            lic = ws_toml.get("workspace", {}).get("package", {}).get("license")
        assert lic or lic_file, f"missing license/license-file in {mpath}"
        if lic:
            up = lic.upper()
            for fp in forbidden_prefixes:
                assert fp not in up, f"forbidden license '{lic}' in {mpath}"
            assert lic in allowed_spdx, f"non-allowlisted SPDX '{lic}' in {mpath}"
    for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        for dep_name, dep_val in data.get(sec, {}).items():
            if isinstance(dep_val, dict):
                assert "git" not in dep_val, f"unpinned git dependency '{dep_name}' in {mpath}"

print(f"[PASS 1/3] Spec, frozen WIT SHA-256 (3/3), SPDX ({checked_manifests} manifests, 0 violations) & LOC={total_loc} total / {non_empty} non-empty (< 2800)")
PY

# 2. Verify Cargo workspace metadata resolves cleanly with 0 errors
META_JSON="$(cargo metadata --manifest-path "$REPO_ROOT/Cargo.toml" --no-deps --format-version 1)"
"$PY3" - "$META_JSON" <<'PY'
import json, sys
meta = json.loads(sys.argv[1])
assert "workspace_members" in meta and "packages" in meta
print(f"[PASS 2/3] Root Cargo.toml workspace metadata valid ({len(meta['workspace_members'])} active v2.0 members)")
PY

# 3. 100% pass on frozen v1.6.0 core regression crates
for crate in platform/vuro_v15_unified platform/linear_contract_checker platform/vuro_v15_codegen; do
  echo "[INFO] Running v1.6.0 regression suite: $crate"
  RUSTFLAGS="-D warnings" cargo test --manifest-path "$REPO_ROOT/$crate/Cargo.toml" --release --quiet
done
echo "[PASS 3/3] 100% pass on frozen v1.6.0 core regression suites (vuro_v15_unified, linear_contract_checker, vuro_v15_codegen)"
echo "=== [V2-M-01] GATE PASSED (EXIT 0) ==="
