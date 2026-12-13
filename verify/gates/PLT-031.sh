#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for plt#PLT-031: Ring-1 Audited Production TLS/Crypto (rustls),
# Real wasmtime Tier-S2 AOT/Fuel/Memory .vrb Sandbox & HitlSignedReceipt@0.3.0 Conformance.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/ring1_net_wasm_hitl"
GATE_PATH="$REPO_ROOT/verify/gates/PLT-031.sh"
POLICY_PATH="$REPO_ROOT/docs/open_seams/ring0_ring1_policy_v33.json"
BUDGET_CAP=4200

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 (with tomllib) required" >&2; exit 1; }

echo "=== [PLT-031] Ring-1 rustls TLS 1.3 + wasmtime Tier-S2 VRB2 Sandbox + HitlSignedReceipt@0.3.0 Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | Python: $("$PY3" --version 2>&1)"

# ---------------------------------------------------------------------------
# 1. Owned file inventory, SPDX headers, Ring-1 manifest metadata, firewall & LOC < 4200
# ---------------------------------------------------------------------------
"$PY3" - "$REPO_ROOT" "$CRATE_DIR" "$GATE_PATH" "$BUDGET_CAP" <<'PY'
import pathlib, re, sys, tomllib

repo = pathlib.Path(sys.argv[1]).resolve()
crate_dir = pathlib.Path(sys.argv[2]).resolve()
gate_path = pathlib.Path(sys.argv[3]).resolve()
budget_cap = int(sys.argv[4])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "src/tls_ssrf.rs",
    crate_dir / "src/wasmtime_sandbox.rs",
    crate_dir / "src/hitl_v03.rs",
    crate_dir / "tests/ring1_conformance_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

# Hex-encoded 11 exact + 1 word-bounded zero-proprietary firewall (matches M-014)
FORBIDDEN_11_HEX = (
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
)
WORD_BOUNDED_HEX = ("766d6174",)
fw_parts = [re.escape(bytes.fromhex(h).decode("ascii")) for h in FORBIDDEN_11_HEX]
fw_parts.extend(r"\b" + re.escape(bytes.fromhex(h).decode("ascii")) + r"\b" for h in WORD_BOUNDED_HEX)
fw_regex = re.compile("|".join(fw_parts), re.IGNORECASE)
leaf_pat = re.compile(bytes.fromhex("746172676574732f").decode("ascii"))

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

total_loc, non_empty_loc = 0, 0
per_file = []
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    ne = sum(1 for l in lines if l.strip())
    total_loc += len(lines)
    non_empty_loc += ne
    per_file.append((fp.relative_to(repo).as_posix(), len(lines), ne))
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    assert not leaf_pat.search(txt), f"DAG leaf boundary violation in {fp}"
    m = fw_regex.search(txt)
    assert m is None, f"ZERO-PROPRIETARY FIREWALL VIOLATION in {fp}: match at offset {m.start()}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
pkg = manifest["package"]
assert pkg["license"] == "Apache-2.0", f"expected Apache-2.0 license, got {pkg.get('license')}"
assert pkg.get("metadata", {}).get("vuro", {}).get("ring") == "ring1", "missing [package.metadata.vuro] ring = 'ring1'"

assert 0 < total_loc < budget_cap, f"total LOC budget exceeded: {total_loc} >= {budget_cap}"
assert 0 < non_empty_loc < budget_cap, f"non-empty LOC budget exceeded: {non_empty_loc} >= {budget_cap}"
print(f"[PASS 1/5] Owned LOC, SPDX headers, Ring-1 metadata & 0-proprietary firewall: {total_loc} total / {non_empty_loc} non-empty (< {budget_cap})")
for rel, tot, ne in per_file:
    print(f"           - {rel}: {tot} total ({ne} non-empty)")
PY

# ---------------------------------------------------------------------------
# 2. `cargo metadata` SPDX Audit across ALL transitive dependencies (0 GPL/AGPL/LGPL/MPL)
# ---------------------------------------------------------------------------
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT
HOST_TRIPLE="$(rustc -vV | awk '/^host:/ {print $2}')"
cargo metadata --manifest-path "$CRATE_DIR/Cargo.toml" --format-version 1 > "$TMP_DIR/meta_all.json"
cargo metadata --manifest-path "$CRATE_DIR/Cargo.toml" --filter-platform "$HOST_TRIPLE" --format-version 1 > "$TMP_DIR/meta_host.json"
"$PY3" - "$POLICY_PATH" "$TMP_DIR/meta_all.json" "$TMP_DIR/meta_host.json" "$HOST_TRIPLE" <<'PY'
import json, re, sys

policy = json.load(open(sys.argv[1], encoding="utf-8"))
meta = json.load(open(sys.argv[2], encoding="utf-8"))
meta_host = json.load(open(sys.argv[3], encoding="utf-8"))
host_triple = sys.argv[4]
allowed = set(policy["ring_definitions"]["ring1"]["allowed_spdx_licenses"])
forbidden = tuple(t.lower() for t in policy["ring_definitions"]["ring1"]["forbidden_spdx_tokens"])
pkgs = meta["packages"]

required_crates = {
    "rustls", "ring", "rustls-native-certs", "rcgen",
    "wasmtime", "p256", "ed25519-dalek", "sha2", "serde", "serde_json",
    "vuro_v15_codegen", "vuro_v15_unified",
}
present = {p["name"] for p in pkgs}
missing = sorted(required_crates - present)
assert not missing, f"missing required Ring-1 crates in cargo metadata: {missing}"

violations = []
for p in pkgs:
    lic = p.get("license")
    if not lic or not lic.strip():
        violations.append(f"{p['name']}@{p['version']}: missing license field")
        continue
    low = lic.lower()
    bad = [t for t in forbidden if t in low]
    if bad:
        violations.append(f"{p['name']}@{p['version']}: forbidden SPDX token {bad} in `{lic}`")
        continue
    cleaned = re.sub(r"\s+WITH\s+[A-Za-z0-9.-]+", "", lic.strip()).replace("/", " OR ")
    or_clauses = [c.strip(" ()") for c in re.split(r"\s+OR\s+", cleaned) if c.strip(" ()")]
    ok = any(
        parts and all(part in allowed for part in parts)
        for cl in or_clauses
        for parts in [[x.strip(" ()") for x in re.split(r"\s+AND\s+", cl) if x.strip(" ()")]]
    )
    if not ok:
        violations.append(f"{p['name']}@{p['version']}: license `{lic}` not in Ring-1 allowed SPDX set")

assert not violations, "cargo metadata SPDX audit FAILED:\n  " + "\n  ".join(violations)
print(f"[PASS 2/5] cargo metadata SPDX audit: {len(pkgs)} total packages (all targets), 0 GPL/AGPL/LGPL/MPL, 100% Ring-1 permissive")
print(f"           - Host ({host_triple}) active dependency graph: {len(meta_host['packages'])} packages (0 copyleft)")
PY

# ---------------------------------------------------------------------------
# 3. Zero-warning native ARM64 release test suite + CLI build
# ---------------------------------------------------------------------------
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-ring1-audit
echo "[PASS 3/5] RUSTFLAGS='-D warnings' cargo test --release & CLI release build succeeded"

# ---------------------------------------------------------------------------
# 4. Live `vuro-ring1-audit --selftest` JSON receipt verification
# ---------------------------------------------------------------------------
"$CRATE_DIR/target/release/vuro-ring1-audit" --selftest > "$TMP_DIR/selftest.json"
cat "$TMP_DIR/selftest.json"
"$PY3" - "$TMP_DIR/selftest.json" <<'PY'
import json, sys

r = json.load(open(sys.argv[1], encoding="utf-8"))
assert r["status"] == "ok" and r["ring"] == "ring1" and r["blueprint_item"] == "PLT-031"
assert r["tls_pinned_ok"] is True and r["tls_protocol"] == "TLSv1_3"
assert r["tls_cipher_suite"].startswith("TLS13_")
assert r["tls_rogue_ca_rejected"] is True and r["tls_wrong_san_rejected"] is True
assert r["ssrf_loopback_blocked"] is True and r["ssrf_imds_blocked"] is True
assert r["os_native_root_cas"] > 0
assert r["wasm_particles_f32_bits"] == "0x41d40000" and r["wasm_particles_aot_no_jit"] is True
assert r["wasm_particles_fuel_consumed"] > 0
assert r["wasm_rfc5322_headers"] == 3 and r["wasm_rfc5322_body_offset"] == 58
assert r["wasm_infinite_loop_fuel_trapped"] is True and r["wasm_infinite_loop_fuel_consumed"] >= 49900
assert r["wasm_oom_4mib_trapped"] is True and r["wasm_oom_attempted_bytes"] > 4 * 1024 * 1024
assert r["wasm_uaf_trapped"] is True
assert r["hitl_v03_vectors_passed"] == 8 and r["hitl_v03_vectors_total"] == 8
assert r["hitl_v03_resign_matches"] == 2 and r["hitl_v03_replay_rejections"] == 2
assert r["hitl_v03_wit_sha256"] == "61b4f4d5e209b29bf249125c1d102a93c7142761a78016845a3b3a5ed4d748e9"
print(
    f"[PASS 4/5] Live selftest verified: TLS 1.3 ({r['tls_cipher_suite']}, {r['os_native_root_cas']} OS roots, {r['live_https_status']}), "
    f"wasmtime AOT fuel/OOM/UAF traps PASS, HITL@0.3.0 8/8 vectors + 2/2 resign + 2/2 replay PASS"
)
PY

# ---------------------------------------------------------------------------
# 5. Confirm M-014 Ring-0/Ring-1 SPDX policy & firewall gate stays 100% green
# ---------------------------------------------------------------------------
bash "$REPO_ROOT/verify/gates/M-014.sh"
echo "[PASS 5/5] M-014 Ring-0/Ring-1 SPDX policy, WIT@0.3.0 parity & firewall gate remains 100% green"
echo "=== [PLT-031] ALL 5 GATES PASSED (EXIT 0) ==="
