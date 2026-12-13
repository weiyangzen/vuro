#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for GPU-005: Headless WebGPU (wgpu/Metal) Differential Oracle & Fair WGSL Benchmark.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/parallel_gpu/wgsl_general_oracle"
POLICY_PATH="$REPO_ROOT/docs/open_seams/ring0_ring1_policy_v33.json"
GATE_PATH="$REPO_ROOT/verify/gates/GPU-005.sh"
BUDGET_CAP=3800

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

echo "=== [GPU-005] Headless WebGPU Differential Oracle & Fair WGSL Benchmark Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version)"

# 1. File inventory, Ring-1 manifest, leaf boundary, zero proprietary/template tokens, LOC < 3800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" "$BUDGET_CAP" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])
budget_cap = int(sys.argv[3])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/wgpu_runner.rs",
    crate_dir / "src/diff_oracle.rs",
    crate_dir / "src/fair_bench.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/oracle_tests.rs",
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
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    assert not sibling_pat.search(txt), f"sibling leaf import violation in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"
    tm = tmpl_pat.search(txt)
    assert not tm, f"hardcoded Q-06 template token in {fp}: {tm.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "wgsl_general_oracle"
assert manifest["package"]["license"] == "Apache-2.0"
meta = manifest["package"].get("metadata", {}).get("vuro", {})
assert meta.get("ring") == "ring1" and meta.get("blueprint_item") == "GPU-005"
deps = manifest.get("dependencies", {})
assert deps["vuro_v15_unified"]["path"] == "../../../platform/vuro_v15_unified"
assert deps["wgsl_backend"]["path"] == "../../../platform/wgsl_backend"
assert "wgpu" in deps and "pollster" in deps and "bytemuck" in deps

assert total_loc < budget_cap, f"total LOC budget exceeded: {total_loc} >= {budget_cap}"
assert non_empty_loc < budget_cap, f"non-empty LOC budget exceeded: {non_empty_loc} >= {budget_cap}"
print(f"[PASS 1/4] Inventory, Ring-1 manifest, zero proprietary/template tokens & LOC: {total_loc} total / {non_empty_loc} non-empty (< {budget_cap})")
PY

# 2. Full transitive SPDX license audit via cargo metadata (0 GPL/AGPL/LGPL/MPL)
META_JSON="$TMP_DIR/cargo_meta.json"
cargo metadata --manifest-path "$CRATE_DIR/Cargo.toml" --format-version 1 > "$META_JSON"
"$PY3" - "$META_JSON" "$POLICY_PATH" <<'PY'
import json, re, sys

meta = json.loads(open(sys.argv[1], encoding="utf-8").read())
policy = json.loads(open(sys.argv[2], encoding="utf-8").read())
ring1 = policy["ring_definitions"]["ring1"]
allowed = set(ring1["allowed_spdx_licenses"])
forbidden = tuple(t.lower() for t in ring1["forbidden_spdx_tokens"])

def validate_spdx(expr):
    if not expr or not expr.strip():
        return False, "missing license"
    low = expr.lower()
    for bad in forbidden:
        if bad in low:
            return False, f"forbidden SPDX `{bad}` in `{expr}`"
    cleaned = re.sub(r"\s+WITH\s+[A-Za-z0-9.-]+", "", expr.strip())
    for clause in [c.strip(" ()") for c in re.split(r"\s+OR\s+|/", cleaned) if c.strip(" ()")]:
        parts = [p.strip(" ()") for p in re.split(r"\s+AND\s+", clause) if p.strip(" ()")]
        if parts and all(p in allowed for p in parts):
            return True, "ok"
    return False, f"non-allowlisted SPDX `{expr}`"

pkgs = meta["packages"]
errs = []
for p in pkgs:
    ok, why = validate_spdx(p.get("license"))
    if not ok:
        errs.append(f"{p['name']}@{p['version']}: {why}")
assert not errs, "SPDX audit failed:\n  " + "\n  ".join(errs)
print(f"[PASS 2/4] Transitive Ring-1 SPDX audit: {len(pkgs)} packages verified, 0 GPL/AGPL/LGPL/MPL violations")
PY

# 3. Zero-warning native ARM64 release test suite + CLI build
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-wgsl-oracle
echo "[PASS 3/4] Zero-warning release tests and vuro-wgsl-oracle binary passed"

# 4. Live Apple M3 Max Metal differential oracle + fair ABBA/BAAB WGSL benchmark CLI + receipt verification
RECEIPT_JSON="$TMP_DIR/gpu005_receipt.json"
"$CRATE_DIR/target/release/vuro-wgsl-oracle" --all --iters 20 --json-out "$RECEIPT_JSON"

"$PY3" - "$RECEIPT_JSON" <<'PY'
import json, sys

d = json.loads(open(sys.argv[1], encoding="utf-8").read())
assert d["schema"] == "vuro.gpu005_wgsl_general_oracle.v1"
assert d["blueprint_item"] == "GPU-005"

ad = d["adapter"]
assert ad["name"] and ad["device_type"] != "Cpu", f"expected hardware GPU, got {ad}"
assert ad["backend"] in ("Metal", "Vulkan"), f"unexpected backend: {ad['backend']}"

neg = d["negative_probes"]
assert neg["tamper_detected"] and neg["invalid_wgsl_rejected"]
assert neg["f64_shader_rejected"] and neg["io_shader_rejected"]

ora = d["differential_oracle"]
assert ora["total_workloads"] >= 25, f"expected >=25 workloads, got {ora['total_workloads']}"
assert ora["passed_workloads"] == ora["total_workloads"]
assert ora["failed_workloads"] == 0 and ora["total_mismatches"] == 0
assert ora["total_elements_verified"] > 400_000
cats = ora["category_counts"]
for c in ("AutoSoaParticles", "RandomizedTransform", "WorkgroupReduction", "FusedSoaReduce", "InteriorStencil", "SharedAtomics"):
    assert cats.get(c, 0) >= 1, f"missing category {c}"
p_lens = [r["len"] for r in ora["results"] if r["category"] == "AutoSoaParticles"]
assert p_lens == [1, 63, 64, 65, 257, 4096, 65536], f"unexpected particle lengths: {p_lens}"

bench = d["fair_benchmark"]
assert bench["baseline_policy"] == "strict_wgsl_to_wgsl_same_gpu_zero_cpu_js_comparison"
assert bench["n"] == 1_048_576 and bench["iters_per_side"] >= 15 and bench["schedule"] == "ABBA/BAAB"
assert len(bench["cases"]) == 3
for c in bench["cases"]:
    assert c["parity_passed"] is True
    assert c["vuro_wgsl_emit_us"] < 50_000
    for key in ("dispatch_wall", "e2e_h2d_dispatch_d2h"):
        pair = c[key]
        assert pair["vuro_wgsl"]["n"] == bench["iters_per_side"]
        assert pair["hand_wgsl"]["n"] == bench["iters_per_side"]
        assert pair["vuro_wgsl"]["median_ms"] > 0 and pair["hand_wgsl"]["median_ms"] > 0
        assert 0.1 < pair["ratio_vuro_over_hand"] < 5.0, f"anomalous ratio in {c['name']} {key}: {pair['ratio_vuro_over_hand']}"

print(
    f"[PASS 4/4] Live receipt verified: {ad['name']} ({ad['backend']}) | "
    f"Oracle {ora['passed_workloads']}/{ora['total_workloads']} (0 mismatches, {ora['total_elements_verified']} elems) | "
    f"Fair ABBA/BAAB N={bench['n']} iters={bench['iters_per_side']} x 3 kernels PASS"
)
PY
echo "=== [GPU-005] PASS ==="
