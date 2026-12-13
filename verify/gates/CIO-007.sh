#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for cio#CIO-007: Hero 2 (Wave A) — Equalized 100-Sandbox Isolation Race
# (Class A In-Process phys_footprint/PSS+RSS+VSZ vs Class B OS Seatbelt/Seccomp Workers)
# & Live 5-Class (16-Vector) Adversarial Red-Team Suite.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/cpu_io/hero2_sandbox_race"
GATE_PATH="$REPO_ROOT/verify/gates/CIO-007.sh"
POLICY_PATH="$REPO_ROOT/docs/open_seams/ring0_ring1_policy_v33.json"
BUDGET_CAP=4400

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

echo "=== [CIO-007] Hero 2 Equalized 100-Sandbox Class A/B Race & Live Red-Team Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | node=$(node --version 2>/dev/null || echo none) | bun=$(bun --version 2>/dev/null || echo none)"

# ---------------------------------------------------------------------------
# 1. Owned file inventory, SPDX headers, Ring-1 manifest metadata, 0-proprietary firewall & LOC < 4400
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
    crate_dir / "src/workload.rs",
    crate_dir / "src/mem_probe.rs",
    crate_dir / "src/stats.rs",
    crate_dir / "src/class_a.rs",
    crate_dir / "src/class_b.rs",
    crate_dir / "src/redteam.rs",
    crate_dir / "tests/hero2_tests.rs",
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
    "vuro_v15_unified", "vuro_v15_codegen", "ring1_net_wasm_hitl",
    "vuro-hardening", "vuro-os-sandbox", "wasmtime", "serde", "serde_json",
}
present = {p["name"] for p in pkgs}
missing = sorted(required_crates - present)
assert not missing, f"missing required Ring-1/platform crates in cargo metadata: {missing}"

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
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-hero2-race
echo "[PASS 3/5] RUSTFLAGS='-D warnings' cargo test --release & CLI release build succeeded"

# ---------------------------------------------------------------------------
# 4. Live 100-Sandbox Class A (N=16 ABBA/BAAB) + Class B (100 Seatbelt OS workers) + 16-Vector Red-Team
# ---------------------------------------------------------------------------
RECEIPT="$TMP_DIR/hero2_receipt.json"
"$CRATE_DIR/target/release/vuro-hero2-race" --run-all --tenants 100 --rounds 16 --out "$RECEIPT"

"$PY3" - "$RECEIPT" "$(uname -s)" <<'PY'
import json, math, sys

r = json.load(open(sys.argv[1], encoding="utf-8"))
host_os = sys.argv[2]

assert r["status"] == "ok" and r["ring"] == "ring1" and r["blueprint_item"] == "CIO-007"
assert r["schema"] == "vuro.hero2_sandbox_race.v3_3"

ca = r["class_a_in_process"]
assert ca["tenants"] == 100
assert ca["measured_rounds"] >= 15, f"expected >= 15 ABBA/BAAB rounds, got {ca['measured_rounds']}"
assert ca["warmup_rounds_excluded"] >= 1
assert "ABBA/BAAB" in ca["schedule_pattern"]
assert "Class B" in ca["disclosure"] and "MMU" in ca["disclosure"]

by_id = {p["participant_id"]: p for p in ca["participants"]}
required_ids = [
    "vuro_tier_s1_virtual_cage",
    "vuro_tier_s2_wasmtime_aot",
    "node_v8_worker_isolates",
    "node_v8_vm_contexts",
    "bun_jsc_worker_isolates",
    "bun_jsc_vm_contexts",
]
for pid in required_ids:
    assert pid in by_id, f"missing required Class A participant: {pid}"
    p = by_id[pid]
    assert p["bit_exact_oracle_verified"] is True, f"{pid} failed bit-exact oracle verification"
    assert p["tenants"] == 100 and p["rounds"] >= 15
    assert p["threat_model"] and len(p["threat_model"]) > 30
    for m in ("spawn_and_exec_ms", "total_footprint_mib", "total_rss_mib", "total_vsz_mib"):
        s = p[m]
        assert s["n"] >= 15 and s["median"] > 0 and s["p95"] >= s["median"]
        assert math.isfinite(s["ci95_low"]) and math.isfinite(s["ci95_high"])
        assert s["ci95_low"] <= s["mean"] <= s["ci95_high"] + 1e-9

if host_os == "Darwin":
    lbl = ca["runtimes"]["footprint_metric_label"]
    assert "macos_phys_footprint" in lbl, f"expected honest macOS phys_footprint label, got {lbl}"
    for pid in required_ids:
        cli_kib = by_id[pid]["footprint_cli_crosscheck_kib"]
        assert cli_kib is not None and cli_kib > 0, f"missing /usr/bin/footprint CLI cross-check for {pid}"

# Confirm statistically significant (95% CI excludes 0) footprint & latency wins over Node/Bun Worker Isolates
paired = {(c["baseline"], c["candidate"], c["metric"]): c for c in ca["paired_comparisons"]}
for base in ("node_v8_worker_isolates", "bun_jsc_worker_isolates"):
    for cand in ("vuro_tier_s1_virtual_cage", "vuro_tier_s2_wasmtime_aot"):
        for metric in ("total_footprint_mib", "spawn_and_exec_ms"):
            c = paired[(base, cand, metric)]
            assert c["n_pairs"] >= 15 and c["ci95_excludes_zero"] is True and c["ratio_baseline_over_candidate"] > 1.0, (
                f"paired comparison failed: {c}"
            )

# Class B separate OS-kernel confinement table verification
cb = r["class_b_os_kernel"]
assert cb["workers"] == 100 and cb["measured_rounds"] >= 15
assert cb["bit_exact_oracle_verified"] is True
assert "MMU" in cb["disclosure"] and "Class A" in cb["disclosure"]
if host_os == "Darwin":
    assert cb["backend"] == "macos-seatbelt"
assert cb["total_footprint_mib"]["median"] > 0 and cb["total_rss_mib"]["median"] > 0 and cb["total_vsz_mib"]["median"] > 0
assert len(cb["container_vm_probes"]) >= 2

# Live Adversarial Red-Team Suite: 0/16 escapes, 16/16 blocked!
rt = r["redteam"]
assert rt["total_attacks"] == 16 and rt["blocked"] == 16 and rt["escapes"] == 0 and rt["all_blocked"] is True
rt_by_id = {v["id"]: v for v in rt["vectors"]}
for vid in (
    "RT-01-json-bomb-10k-tier-s1", "RT-02-json-bomb-10k-tier-s2", "RT-03-json-bomb-10k-class-b",
    "RT-04-oom-4mib-tier-s1", "RT-05-oom-5mib-single-tier-s2", "RT-06-oom-8mib-incremental-tier-s2",
    "RT-07-oom-4mib-class-b", "RT-08-uaf-replay-tier-s1-ref-and-handle-table",
    "RT-09-uaf-replay-tier-s1-c11-aot", "RT-10-uaf-replay-tier-s2-wasmtime",
    "RT-11-uaf-replay-class-b-seatbelt", "RT-12-inf-loop-preempt-tier-s1",
    "RT-13-inf-loop-preempt-tier-s2", "RT-14-inf-loop-preempt-class-b",
    "RT-15-seatbelt-egress-192-0-2-1-443", "RT-16-fs-write-seatbelt-and-wasi-import-tier-s2",
):
    v = rt_by_id[vid]
    assert v["blocked"] is True and v["escaped"] is False, f"red-team failure: {v}"

assert rt_by_id["RT-04-oom-4mib-tier-s1"]["sibling_tenants_verified"] == 99
assert rt_by_id["RT-05-oom-5mib-single-tier-s2"]["sibling_tenants_verified"] == 99
assert rt_by_id["RT-12-inf-loop-preempt-tier-s1"]["sibling_tenants_verified"] == 99
assert rt_by_id["RT-13-inf-loop-preempt-tier-s2"]["sibling_tenants_verified"] == 99
assert "errno=1" in rt_by_id["RT-15-seatbelt-egress-192-0-2-1-443"]["evidence"]

print(
    f"[PASS 4/5] Live Hero 2 verified: Class A (6 participants x 100 tenants x N={ca['measured_rounds']} ABBA/BAAB) "
    f"+ Class B ({cb['backend']}, 100 workers x N={cb['measured_rounds']}) "
    f"+ Red-Team ({rt['escapes']}/{rt['total_attacks']} escapes, 16/16 blocked)"
)
PY

# ---------------------------------------------------------------------------
# 5. Confirm M-014 Ring-0/Ring-1 SPDX policy & firewall gate stays 100% green
# ---------------------------------------------------------------------------
bash "$REPO_ROOT/verify/gates/M-014.sh"
echo "[PASS 5/5] M-014 Ring-0/Ring-1 SPDX policy, WIT@0.3.0 parity & firewall gate remains 100% green"
echo "=== [CIO-007] ALL 5 GATES PASSED (EXIT 0) ==="
