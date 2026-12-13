#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# MIG-012 Oracle Gate: Hero 1 Wave A — vurolang.com Live <1.5 MiB Browser Compiler,
# <=10 KB Bit-Exact Wasm + WebGPU Canvas, Fair ABBA/BAAB Peer Bench, Upfront "Where Vuro Loses"
# & 1-Command verify/repro_all_v33.sh.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HERO_DIR="$REPO_ROOT/targets/migrate/hero1_vurolang_playground"
REPRO_SCRIPT="$REPO_ROOT/verify/repro_all_v33.sh"
GATE_PATH="$REPO_ROOT/verify/gates/MIG-012.sh"
DIST_DIR="$HERO_DIR/dist"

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
for tool in rustc cargo node cc gzip; do
  command -v "$tool" >/dev/null 2>&1 || { echo "FAIL: required tool \`$tool\` not found" >&2; exit 1; }
done

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [MIG-012] Hero 1 Live Browser Compiler, Fair Peer ABBA/BAAB Bench & repro_all_v33.sh Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | node $(node --version) | bun $(bun --version 2>/dev/null || echo absent)"

# 1. File inventory, SPDX headers, Ring-0 (0 external deps), zero proprietary tokens & LOC < 4200
"$PY3" - "$HERO_DIR" "$REPRO_SCRIPT" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

hero_dir = pathlib.Path(sys.argv[1])
repro_path = pathlib.Path(sys.argv[2])
gate_path = pathlib.Path(sys.argv[3])

required = [
    hero_dir / "particles_10k.vuro",
    hero_dir / "WHERE_VURO_LOSES.md",
    hero_dir / "web/index.html",
    hero_dir / "web/styles.css",
    hero_dir / "web/playground.mjs",
    hero_dir / "web/vuro_web_compiler.mjs",
    hero_dir / "web/verify_playground.mjs",
    hero_dir / "bench/rust_nostd_peer/Cargo.toml",
    hero_dir / "bench/rust_nostd_peer/src/lib.rs",
    hero_dir / "bench/typedarray_peer.mjs",
    hero_dir / "bench/run_peer_bench.mjs",
    hero_dir / "bench/lint_receipt.py",
    repro_path,
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

assert repro_path.stat().st_mode & 0o111, f"{repro_path} must be executable"
assert gate_path.stat().st_mode & 0o111, f"{gate_path} must be executable"

forbidden_hex = (
    "7675726f6d6174", "7a656e6d61696c", "7a6d61696c",
    "636f6d70617470616e65", "6d61696c6465636b", "69666362726f6b6572",
    "7a656e6b69742d6c616273", "6c6963656e73657265662d7a656e6b6974", "6c6962636566",
)
prop_pat = re.compile(
    "|".join(re.escape(bytes.fromhex(h).decode()) for h in forbidden_hex)
    + r"|\b" + re.escape(bytes.fromhex("766d6174").decode()) + r"\b",
    re.IGNORECASE,
)

skip_dirs = {"target", "dist", "build", "__pycache__"}
owned = [
    p for p in sorted(hero_dir.rglob("*"))
    if p.is_file() and not (skip_dirs & set(p.parts)) and p.name != "Cargo.lock"
] + [repro_path, gate_path]

total_loc, non_empty_loc = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty_loc += sum(1 for l in lines if l.strip())
    if fp.suffix in (".rs", ".mjs", ".py", ".sh", ".vuro", ".css"):
        assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"

manifest = tomllib.loads((hero_dir / "bench/rust_nostd_peer/Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["license"] == "Apache-2.0"
for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
    assert len(manifest.get(sec, {})) == 0, f"Ring-0 violation in rust_nostd_peer: [{sec}] must be empty"
prof = manifest.get("profile", {}).get("release", {})
assert prof.get("opt-level") == "z" and prof.get("lto") is True and prof.get("panic") == "abort" and prof.get("strip") is True

assert total_loc < 4200, f"total LOC budget exceeded: {total_loc} >= 4200"
assert non_empty_loc < 4200, f"non-empty LOC budget exceeded: {non_empty_loc} >= 4200"
print(f"[OK] Inventory, Ring-0 (0 external deps), SPDX, 0 proprietary tokens & LOC passed: {total_loc} total / {non_empty_loc} non-empty (< 4200) across {len(owned)} files")
PY

# 2. SPDX cargo metadata license check on rust_nostd_peer (0 GPL/AGPL/LGPL/MPL/Proprietary)
cargo metadata --manifest-path "$HERO_DIR/bench/rust_nostd_peer/Cargo.toml" --format-version 1 > "$TMP_DIR/meta.json"
"$PY3" - "$TMP_DIR/meta.json" <<'PY'
import json, sys
meta = json.load(open(sys.argv[1], encoding="utf-8"))
pkgs = meta["packages"]
assert len(pkgs) == 1, f"expected 0 external crates (only hero1_rust_nostd_peer), found {len(pkgs)}"
lic = (pkgs[0].get("license") or "").strip()
assert lic == "Apache-2.0", f"unexpected license: {lic}"
print(f"[OK] Cargo metadata audit passed: 1 package ({pkgs[0]['name']}), 0 external deps, 0 GPL/AGPL/LGPL")
PY

# 3. Shell syntax checks on both entrypoint scripts
bash -n "$REPRO_SCRIPT"
bash -n "$GATE_PATH"

# 4. Run 1-command reproducibility entrypoint LIVE end-to-end
bash "$REPRO_SCRIPT"

# 5. Independent oracle audit of receipt, sizes, bit-exact parity, ABBA/BAAB stats, and Bun presence
"$PY3" - "$DIST_DIR/hero1_receipt.json" "$DIST_DIR/vuro_web_compiler.wasm" "$DIST_DIR/vuro_web_compiler.wasm.gz" "$DIST_DIR/particles_10k.wasm" <<'PY'
import json, pathlib, shutil, sys

rec = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
comp_raw = pathlib.Path(sys.argv[2]).stat().st_size
comp_gz = pathlib.Path(sys.argv[3]).stat().st_size
kern_raw = pathlib.Path(sys.argv[4]).stat().st_size

assert comp_raw > 20 * 1024, f"compiler wasm stub: {comp_raw}"
assert comp_gz < 1536 * 1024, f"compiler wasm.gz >= 1.5 MiB: {comp_gz}"
assert 256 < kern_raw <= 10 * 1024, f"user kernel wasm > 10 KB: {kern_raw}"
assert rec["browser_compiler"]["raw_bytes"] == comp_raw
assert rec["browser_compiler"]["gzip9_bytes"] == comp_gz
assert rec["peers"]["vuro_wasm_node"]["wasm_raw_bytes"] == kern_raw
assert rec["browser_compiler"]["user_wasm_imports"] == 0
assert rec["methodology"]["timed_iterations"] >= 15
assert rec["methodology"]["interleaving"] == "ABBA/BAAB"

golden = rec["parity"]["golden_crc32_hex"]
expected_peers = ["vuro_wasm_node", "vuro_native_c11_o3", "rust_nostd_wasm_node", "typedarray_soa_node"]
if shutil.which("bun"):
    expected_peers.extend(["vuro_wasm_bun", "rust_nostd_wasm_bun", "typedarray_soa_bun"])

for p in expected_peers:
    entry = rec["peers"][p]
    assert entry["status"] == "measured", f"{p} not measured"
    assert entry["crc32_hex"] == golden, f"{p} CRC32 {entry['crc32_hex']} != {golden}"
    assert entry["timing"]["n"] >= 15, f"{p} n < 15"

print(
    f"[OK] Oracle audit PASSED: golden CRC32={golden} across {len(expected_peers)} measured peers | "
    f"raw f32 cols CRC32={rec['parity']['raw_f32_columns_crc32_hex']} | "
    f"compiler={comp_gz/1024:.2f} KiB gz (< 1536 KiB) | kernel={kern_raw} B (<= 10240 B) | "
    f"Rust no_std={rec['peers']['rust_nostd_wasm_node']['wasm_raw_bytes']} B"
)
PY

echo "=== [MIG-012] ALL CHECKS PASSED ==="
