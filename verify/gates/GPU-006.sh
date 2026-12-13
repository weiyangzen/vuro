#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for GPU-006: Ring-0 100% General Auto-SoA & Warp-Reduce VuroHIR -> CUDA sm_86 PTX
# Backend, Live RTX 3090 PTX==RefEval Differential Oracle, and Fair CUDA C++ Roofline Benchmark.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/parallel_gpu/ptx_general_roofline"
POLICY_PATH="$REPO_ROOT/docs/open_seams/ring0_ring1_policy_v33.json"
GATE_PATH="$REPO_ROOT/verify/gates/GPU-006.sh"
RECEIPT_PATH="$CRATE_DIR/rtx3090_verified_receipt.json"
BUDGET_CAP=4600
REMOTE_HOST="${VURO_GPU006_HOST:-sansha-249}"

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
[[ -n "$PY3" ]] || { echo "FAIL: python >=3.11 with tomllib required" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [GPU-006] Ring-0 General sm_86 PTX Backend & Live RTX 3090 Roofline Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | Remote GPU host: $REMOTE_HOST"

# 1. File inventory, Ring-0 manifest (0 external deps), leaf boundary, zero proprietary/template tokens, LOC < 4600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" "$BUDGET_CAP" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])
budget_cap = int(sys.argv[3])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/emit_ptx.rs",
    crate_dir / "src/workloads.rs",
    crate_dir / "src/rtx3090_bridge.rs",
    crate_dir / "src/main.rs",
    crate_dir / "cuda_driver_bench/vuro_ptx_harness.c",
    crate_dir / "cuda_driver_bench/cuda_cpp_peers.cu",
    crate_dir / "tests/ptx_compiler_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

# Hex-encoded boundary, proprietary, and Q-06 template patterns
sibling_hex = ("746172676574732f6370755f696f", "746172676574732f6d696772617465")
sibling_pat = re.compile("|".join(re.escape(bytes.fromhex(h).decode()) for h in sibling_hex))

prop_exact_hex = (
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
prop_parts = [re.escape(bytes.fromhex(h).decode()) for h in prop_exact_hex]
prop_parts.append(r"\b" + re.escape(bytes.fromhex("766d6174").decode()) + r"\b")
prop_pat = re.compile("|".join(prop_parts), re.IGNORECASE)

tmpl_hex = (
    "46757365645374656e63696c56536561726368",
    "426c6f636b5061727469616c526564756365",
    "5737526573756c74",
    "5737506172616d73",
    "77375f706172616d73",
    "656d69745f66757365645f7374656e63696c",
    "656d69745f626c6f636b5f726564756365",
)
tmpl_pat = re.compile("|".join(re.escape(bytes.fromhex(h).decode()) for h in tmpl_hex))

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

total_loc, non_empty_loc = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    ne = sum(1 for l in lines if l.strip())
    total_loc += len(lines)
    non_empty_loc += ne
    if fp.suffix in (".rs", ".c", ".cu"):
        assert "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    assert not sibling_pat.search(txt), f"sibling leaf import violation in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"
    tm = tmpl_pat.search(txt)
    assert not tm, f"hardcoded Q-06 template token in {fp}: {tm.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "ptx_general_roofline"
assert manifest["package"]["license"] == "Apache-2.0"
meta = manifest["package"].get("metadata", {}).get("vuro", {})
assert meta.get("ring") == "ring0" and meta.get("blueprint_item") == "GPU-006"
deps = manifest.get("dependencies", {})
assert len(deps) == 3, f"expected exactly 3 local Ring-0 deps, got {list(deps)}"
for k, v in deps.items():
    assert isinstance(v, dict) and "path" in v and "version" not in v, f"non-local dep `{k}` forbidden in Ring-0"
assert deps["vuro_v15_unified"]["path"] == "../../../platform/vuro_v15_unified"
assert deps["linear_contract_checker"]["path"] == "../../../platform/linear_contract_checker"
assert deps["verify_ir_tv"]["path"] == "../../../platform/verify_ir_tv"

assert total_loc < budget_cap, f"total LOC budget exceeded: {total_loc} >= {budget_cap}"
assert non_empty_loc < budget_cap, f"non-empty LOC budget exceeded: {non_empty_loc} >= {budget_cap}"
print(f"[PASS 1/4] Inventory, Ring-0 manifest (0 external deps), zero proprietary/template tokens & LOC: {total_loc} total / {non_empty_loc} non-empty (< {budget_cap})")
PY

# 2. Full transitive Ring-0 audit via cargo metadata (0 external crates, 100% Ring-0 SPDX)
META_JSON="$TMP_DIR/cargo_meta.json"
cargo metadata --manifest-path "$CRATE_DIR/Cargo.toml" --format-version 1 > "$META_JSON"
"$PY3" - "$META_JSON" "$POLICY_PATH" <<'PY'
import json, sys

meta = json.loads(open(sys.argv[1], encoding="utf-8").read())
policy = json.loads(open(sys.argv[2], encoding="utf-8").read())
allowed = set(policy["ring_definitions"]["ring0"]["allowed_spdx_licenses"])
pkgs = meta["packages"]
for p in pkgs:
    assert p.get("source") is None, f"external crates.io dep forbidden in Ring-0: {p['name']} ({p['source']})"
    lic = p.get("license")
    assert lic in allowed, f"Ring-0 SPDX violation on {p['name']}: {lic}"
print(f"[PASS 2/4] Transitive Ring-0 audit: {len(pkgs)} local workspace packages, 0 external crates, 100% Apache-2.0")
PY

# 3. Zero-warning native ARM64 release test suite + CLI build + local self-test
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-ptx-roofline
"$CRATE_DIR/target/release/vuro-ptx-roofline" --self-test
echo "[PASS 3/4] Zero-warning release tests and vuro-ptx-roofline CLI passed"

# 4. LIVE RTX 3090 execution on sansha-249 (ptxas sm_86 audit + cuModuleLoadDataEx + RefEval parity + ABBA/BAAB vs CUDA C++ -O3)
if ssh -o ConnectTimeout=5 -o BatchMode=yes "$REMOTE_HOST" "nvidia-smi -L >/dev/null 2>&1"; then
  "$CRATE_DIR/target/release/vuro-ptx-roofline" \
    --run-sansha249 --host "$REMOTE_HOST" --bench-n 16777216 --iters 20 \
    --receipt-out "$RECEIPT_PATH"
elif [[ "${VURO_ALLOW_OFFLINE_RECEIPT:-0}" == "1" && -s "$RECEIPT_PATH" ]]; then
  echo "[WARN] $REMOTE_HOST unreachable; verifying cached $RECEIPT_PATH (VURO_ALLOW_OFFLINE_RECEIPT=1)"
else
  echo "FAIL: cannot reach live RTX 3090 host $REMOTE_HOST via SSH" >&2
  exit 1
fi

"$PY3" - "$RECEIPT_PATH" "$CRATE_DIR" "$GATE_PATH" "$BUDGET_CAP" <<'PY'
import json, pathlib, sys

d = json.loads(open(sys.argv[1], encoding="utf-8").read())
crate_dir = pathlib.Path(sys.argv[2])
gate_path = pathlib.Path(sys.argv[3])
budget_cap = int(sys.argv[4])

assert d["schema"] == "vuro.gpu006_ptx_general_roofline.v1"
assert d["blueprint_item"] == "GPU-006"

dev = d["device"]
assert "RTX 3090" in dev["name"] and dev["compute_cap"] == "8.6" and dev["sm_count"] == 82
assert dev["theoretical_bw_gb_s"] > 900.0 and dev["empirical_dtod_roofline_gb_s"] > 700.0

aud = d["ptx_compiler_audit"]
assert aud["ring"] == "ring0" and aud["external_crates"] == 0 and aud["nvcc_used_for_vuro_ptx"] is False
assert aud["ptxas_sm86_validated_files"] >= 16 and aud["max_vuro_ptx_emit_us"] < 50_000

ora = d["differential_oracle"]
assert ora["total_workloads"] >= 10
assert ora["passed_workloads"] == ora["total_workloads"]
assert ora["failed_workloads"] == 0 and ora["total_mismatches"] == 0
assert ora["tamper_probe_detected"] is True
assert ora["total_elements_verified"] > 30_000

bench = d["roofline_benchmarks"]
assert bench["n"] == 16_777_216 and bench["iters_per_side"] >= 15
assert bench["schedule"] == "ABBA/BAAB" and bench["baseline"] == "cuda_cpp_nvcc_O3_sm_86"
assert len(bench["cases"]) == 3
for c in bench["cases"]:
    assert c["parity_passed"] is True, f"benchmark parity failed: {c['name']}"
    assert c["vuro_ptx_emit_us"] < 50_000
    assert c["vuro_ptx_bw_pct_of_cuda_cpp"] >= 80.0, f"{c['name']} below 80% of CUDA C++: {c['vuro_ptx_bw_pct_of_cuda_cpp']}%"
    if c["name"] in ("particles_soa_7col_16m", "axpy_clamp_16m"):
        assert c["vuro_ptx_pct_theoretical_roofline"] >= 80.0, f"{c['name']} below 80% theoretical Roofline: {c['vuro_ptx_pct_theoretical_roofline']}%"

e2e = d["e2e_pcie_breakeven_curves"]
assert len(e2e) == 6
ns_seen = sorted({(r["kernel"], r["n"]) for r in e2e})
for k in ("axpy_clamp", "particles_soa_7col"):
    for n in (10_000, 1_000_000, 16_777_216):
        assert (k, n) in ns_seen, f"missing E2E point ({k}, {n})"
for r in e2e:
    assert r["h2d_ms"] > 0 and r["vuro_kernel_ms"] > 0 and r["d2h_ms"] > 0 and r["vuro_e2e_ms"] > 0 and r["cpu_1t_ms"] > 0

wvl = d["where_vuro_ptx_loses"]
assert "Triton" in wvl["handoff_targets"] and len(wvl["losing_workloads"]) >= 3

# Post-run LOC check including receipt JSON
owned = [p for p in sorted(crate_dir.rglob("*")) if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"] + [gate_path]
tot = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in owned)
ne = sum(sum(1 for l in p.read_text(encoding="utf-8").splitlines() if l.strip()) for p in owned)
assert tot < budget_cap and ne < budget_cap, f"post-run LOC exceeded: {tot} total / {ne} non-empty >= {budget_cap}"

print(
    f"[PASS 4/4] LIVE RTX 3090 receipt verified: {dev['name']} (sm_{dev['compute_cap'].replace('.','')}, "
    f"DtoD={dev['empirical_dtod_roofline_gb_s']:.1f} GB/s) | "
    f"Oracle {ora['passed_workloads']}/{ora['total_workloads']} (0 mismatches, {ora['total_elements_verified']} elems, tamper=PASS) | "
    f"16M Roofline vs CUDA-O3: "
    + ", ".join(f"{c['name']}={c['vuro_ptx_gb_s']:.1f}GB/s({c['vuro_ptx_bw_pct_of_cuda_cpp']:.1f}%)" for c in bench["cases"])
    + f" | Post-run LOC={tot} total / {ne} non-empty (< {budget_cap})"
)
PY
echo "=== [GPU-006] PASS ==="
