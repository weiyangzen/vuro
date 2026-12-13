#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for CIO-008: Hero 3 (1-File 4-Target Zero-node-gyp Demo) &
# Hero 4 (5 Real-World 100%-Vuro OSS JS/TS Hotspots + 15-Vector XSS/MIME Proof + ABBA/BAAB FFI Curves).
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TARGET_DIR="$REPO_ROOT/targets/cpu_io/hero34_real_oss_hotspots"
GATE_PATH="$REPO_ROOT/verify/gates/CIO-008.sh"
VURO_BIN="$REPO_ROOT/platform/vuro_cli_web_compiler/target/release/vuro"
BUDGET_CAP=4800

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] && \
   RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin rustc --version >/dev/null 2>&1; then
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import json, pathlib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python3 required" >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "FAIL: node required" >&2; exit 1; }
command -v bun >/dev/null 2>&1 || { echo "FAIL: bun required" >&2; exit 1; }
command -v rustc >/dev/null 2>&1 || { echo "FAIL: rustc required" >&2; exit 1; }
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required" >&2; exit 1; }
[[ -x "$VURO_BIN" ]] || { echo "FAIL: missing compiled vuro CLI at $VURO_BIN" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [CIO-008] Hero 3 (1-File 4-Target) & Hero 4 (5 100%-Vuro OSS Hotspots + Zero-XSS Email Kernel) Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | node $(node -v) | bun $(bun -v) | $(rustc --version) | $("$VURO_BIN" version)"

# 1. Inventory, SPDX, Ring-0 (0 external GPL/AGPL/npm deps), Firewall (0 proprietary tokens),
#    0 sibling leaf imports, 0 `extern` in all .vuro files, and strict LOC < 4800 budget.
"$PY3" - "$TARGET_DIR" "$GATE_PATH" "$BUDGET_CAP" <<'PY'
import pathlib, re, sys

target_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])
budget_cap = int(sys.argv[3])

required = [
    target_dir / "README.md",
    target_dir / "hero3_four_target/particles_4target.vuro",
    target_dir / "hero3_four_target/run_hero3_demo.mjs",
    target_dir / "kernels/01_rfc5322_mime_html_sanitizer.vuro",
    target_dir / "kernels/02_ndjson_csv_filter.vuro",
    target_dir / "kernels/03_commonmark_fence_scanner.vuro",
    target_dir / "kernels/04_spatial_hash_ecs.vuro",
    target_dir / "kernels/05_utf8_crc32_log_filter.vuro",
    target_dir / "bench/js_peers.mjs",
    target_dir / "bench/bun_peer.mjs",
    target_dir / "bench/rust_peer.rs",
    target_dir / "bench/run_hero34.mjs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

# Hex-encoded proprietary firewall & sibling-leaf patterns (never literal inside gate)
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

sibling_hex = ("746172676574732f706172616c6c656c5f677075", "746172676574732f6d696772617465")
sibling_pat = re.compile("|".join(re.escape(bytes.fromhex(h).decode()) for h in sibling_hex))
gpl_pat = re.compile(r"\b(A?GPL|LGPL)-?[0-9.]*\b", re.IGNORECASE)

owned = [
    p for p in sorted(target_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and "node_modules" not in p.parts
] + [gate_path]

# Ring-0 zero external dependency manifest check
for mf in owned:
    assert mf.name not in ("Cargo.toml", "package.json", "package-lock.json"), f"unexpected dependency manifest in Ring-0 target: {mf}"

total_loc, non_empty_loc = 0, 0
vuro_files = []
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    ne = sum(1 for l in lines if l.strip())
    total_loc += len(lines)
    non_empty_loc += ne
    if fp.suffix in (".vuro", ".mjs", ".rs", ".sh"):
        assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary firewall violation in {fp}: {m.group(0)}"
    assert not sibling_pat.search(txt), f"sibling leaf import violation in {fp}"
    if fp.name != gate_path.name:
        assert not gpl_pat.search(txt), f"GPL/AGPL/LGPL reference in {fp}"
    if fp.suffix == ".vuro":
        vuro_files.append(fp)
        # Strip comments before checking for `extern` declarations
        no_cmt = re.sub(r"//.*", "", txt)
        assert not re.search(r"\bextern\b", no_cmt), f"anti-cheating violation: `extern` found in {fp}"

assert len(vuro_files) == 6, f"expected 6 .vuro files (1 Hero 3 + 5 Hero 4), found {len(vuro_files)}"
assert total_loc < budget_cap, f"total LOC budget exceeded: {total_loc} >= {budget_cap}"
assert non_empty_loc < budget_cap, f"non-empty LOC budget exceeded: {non_empty_loc} >= {budget_cap}"
print(f"[PASS 1/4] Inventory (13 files, 6 .vuro), Ring-0 (0 external deps, 0 GPL/AGPL), 0 proprietary tokens, 0 externs, LOC={total_loc} total / {non_empty_loc} non-empty (< {budget_cap})")
PY

# 2. Live Hero 3 — 1-File 4-Target Zero-node-gyp Build & Bit-Exact Parity Proof
HERO3_JSON="$TMP_DIR/hero3_receipt.json"
VURO_BIN="$VURO_BIN" node "$TARGET_DIR/hero3_four_target/run_hero3_demo.mjs" --json-out "$HERO3_JSON" >/dev/null

"$PY3" - "$HERO3_JSON" <<'PY'
import json, sys

d = json.loads(open(sys.argv[1], encoding="utf-8").read())
assert d["schema"] == "vuro.cio008_hero3_four_target.v1"
assert d["single_file_four_targets"] is True
assert d["zero_node_gyp"] is True
assert d["anti_cartesian_verified"] is True
assert d["static_contracts"]["errors"] == 0

t = d["targets"]
assert t["native_arm64"]["tier"] == "C2_cc_O3" and t["native_arm64"]["artifact_bytes"] > 0
assert t["napi_node_v8"]["tier"] == "C2_cc_O3" and t["napi_node_v8"]["zero_node_gyp"] is True and t["napi_node_v8"]["exports"] == 2
assert t["wasm32_zero_llvm"]["tier"] == "C1_pure_rust_zero_llvm" and t["wasm32_zero_llvm"]["wasm_bytes"] <= 10240
assert t["wgsl_webgpu"]["workgroup_size"] == 64 and t["wgsl_webgpu"]["entry_points"] == 1
assert all(t["wgsl_webgpu"]["checks"][k] for k in ("has_compute_attr", "has_entry_fn", "has_soa_pos_x", "has_soa_vel_z", "has_workgroup_barrier"))

p = d["parity"]
assert p["all_four_targets_bit_exact"] is True
assert p["ref_eval_bits"] == p["native_bits"] == p["napi_bits"] == p["wasm_bits"]
assert p["slice_256_napi_eq_wasm"] is True and p["slice_mismatches"] == 0

print(
    f"[PASS 2/4] Hero 3 1-File 4-Target bit-exact ({p['ref_eval_bits']}): "
    f"native={t['native_arm64']['artifact_bytes']}B ({t['native_arm64']['build_ms']:.1f}ms C2), "
    f"napi={t['napi_node_v8']['artifact_bytes']}B (zero-node-gyp, {t['napi_node_v8']['build_ms']:.1f}ms C2), "
    f"wasm={t['wasm32_zero_llvm']['wasm_bytes']}B ({t['wasm32_zero_llvm']['emit_us']}us C1 <=10KB), "
    f"wgsl={t['wgsl_webgpu']['wgsl_bytes']}B ({t['wgsl_webgpu']['emit_us']}us)"
)
PY

# 3. Live Hero 4 — 5 100%-Vuro Hotspots, 15/15 XSS Sanitizer Proof, 6-Backend Parity & ABBA/BAAB FFI Curves
HERO4_JSON="$TMP_DIR/hero4_receipt.json"
VURO_BIN="$VURO_BIN" node "$TARGET_DIR/bench/run_hero34.mjs" --json-out "$HERO4_JSON"

# 4. Strict Receipt Verification (Anti-cheating, 15/15 XSS, 4-way + 6-backend parity, N>=15 ABBA/BAAB curves)
"$PY3" - "$HERO4_JSON" <<'PY'
import json, sys

d = json.loads(open(sys.argv[1], encoding="utf-8").read())
assert d["schema"] == "vuro.cio008_hero4_real_oss_hotspots.v1"
assert d["blueprint_item"] == "CIO-008"

ac = d["anti_cheating"]
assert ac["all_5_kernels_100pct_vuro"] is True
assert ac["extern_host_fn_count"] == 0 and ac["rust_native_fn_standins"] == 0
assert ac["zero_node_gyp_all_5"] is True and ac["all_wasm_le_10kb"] is True

meth = d["methodology"]
assert meth["schedule"] == "ABBA/BAAB" and meth["samples_per_side"] >= 15
assert meth["payload_sizes"] == ["256B", "8KB", "64KB"]

hotspots = ["h1_email_sanitizer", "h2_ndjson_filter", "h3_commonmark", "h4_spatial_ecs", "h5_utf8_crc32_logs"]
for hid in hotspots:
    b = d["builds"][hid]
    assert b["tier_c1_wasm"]["wasm_bytes"] <= 10240, f"{hid} wasm > 10KB"
    assert b["tier_c2_napi"]["zero_node_gyp"] is True
    sp = b["selftest_4way_parity"]
    assert sp["exact"] is True and sp["ref"] == sp["c11"] == sp["wasm"] == sp["napi"], f"{hid} 4-way mismatch"

xss = d["xss_mime_15_vector_proof"]
assert xss["total_vectors"] == 15 and xss["passed_vectors"] == 15
assert xss["zero_xss_residues"] is True and xss["all_backends_bit_exact"] is True
v15 = [v for v in xss["vectors"] if v["id"] == "V15_rfc5322_folded_mime_xss"][0]
assert v15["mime"]["header_count"] == 4 and v15["mime"]["folded_lines"] == 1
assert v15["mime"]["mime_parts"] == 2 and v15["mime"]["has_crlf"] == 1

ex = d["extra_functional_checks"]
assert ex["csv_quoted_parity"] is True
assert ex["crc32_123456789_hex"] == "0xcbf43926"
assert ex["invalid_utf8_rejected"] == 4

crossover_observed = False
for sz in ("256B", "8KB", "64KB"):
    for hid in hotspots:
        c = d["benchmarks"][sz][hid]
        assert c["parity_all_6_backends_exact"] is True
        for key in ("vuro_napi_zero_copy", "vuro_napi_e2e_materialized", "vuro_wasm32", "node_js_typedarray", "bun_js_typedarray", "rust_native_o3"):
            assert c[key]["n"] >= 15 and c[key]["median_us"] > 0, f"bad stats {sz}/{hid}/{key}"
        if sz == "256B" and c["speedups"]["vuro_e2e_over_node_js"] < 1.0:
            crossover_observed = True
        if sz == "64KB":
            assert c["speedups"]["vuro_zc_over_node_js"] > 1.3, f"{hid} 64KB ZC speedup too low: {c['speedups']}"

assert crossover_observed, "expected honest <1KB FFI crossover (<1.0x E2E at 256B) on at least one hotspot"

print(
    f"[PASS 3/4] 15/15 XSS/MIME vectors ZERO residue & 100% bit-exact across RefEval==C11==Wasm32==N-API==Node==Bun==Rust | "
    f"All 5 Wasm <= 10KB (max={max(d['builds'][h]['tier_c1_wasm']['wasm_bytes'] for h in hotspots)}B)"
)
print(
    f"[PASS 4/4] ABBA/BAAB N={meth['samples_per_side']} FFI curves verified across 256B/8KB/64KB "
    f"(honest <1KB crossover verified; 64KB ZC/Node speedups: "
    + ", ".join(f"{h}={d['benchmarks']['64KB'][h]['speedups']['vuro_zc_over_node_js']}x" for h in hotspots)
    + ")"
)
PY

echo "=== [CIO-008] PASS ==="
