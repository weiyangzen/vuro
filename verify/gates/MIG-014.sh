#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/migrate/profile_oxc_adapt"
GATE_PATH="$REPO_ROOT/verify/gates/MIG-014.sh"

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
command -v node >/dev/null 2>&1 || { echo "FAIL: node required for live V8 --cpu-prof & N-API verification" >&2; exit 1; }
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required for zero-node-gyp N-API v8 linking" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [MIG-014] Honest Profiling-Driven vuro profile (V8 --cpu-prof) + Ring-1 oxc_parser Hot-Kernel vuro adapt Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | node $(node --version)"

# 1. File inventory, SPDX headers, Ring-1 manifest, 0 proprietary tokens, 0 comment-stub regressions & LOC < 3800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/v8_profiler.rs",
    crate_dir / "src/oxc_adapt.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/profile_adapt_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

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

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

total_loc, non_empty_loc = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty_loc += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["license"] == "Apache-2.0"
assert manifest["package"]["metadata"]["vuro"]["ring"] == "ring1", "must declare ring = 'ring1'"
deps = manifest.get("dependencies", {})
for req_dep in ("oxc_parser", "oxc_allocator", "oxc_span", "oxc_ast", "serde", "serde_json", "vuro_v15_unified", "vuro_v15_codegen"):
    assert req_dep in deps, f"missing required dependency `{req_dep}`"

assert total_loc < 3800, f"total LOC budget exceeded: {total_loc} >= 3800"
assert non_empty_loc < 3800, f"non-empty LOC budget exceeded: {non_empty_loc} >= 3800"
print(f"[OK] Inventory, Ring-1 manifest, SPDX headers, 0 proprietary tokens & LOC passed: {total_loc} total / {non_empty_loc} non-empty (< 3800)")
PY

# 2. Full `cargo metadata` SPDX license audit: 0 GPL / AGPL / LGPL / Proprietary + real MIT oxc_parser
cargo metadata --manifest-path "$CRATE_DIR/Cargo.toml" --format-version 1 > "$TMP_DIR/metadata.json"
"$PY3" - "$TMP_DIR/metadata.json" "$REPO_ROOT/LICENSE" <<'PY'
import json, pathlib, sys

meta = json.load(open(sys.argv[1], encoding="utf-8"))
root_lic = pathlib.Path(sys.argv[2]).resolve()
pkgs = meta["packages"]
by_name = {p["name"]: p for p in pkgs}
for oxc_pkg in ("oxc_parser", "oxc_allocator", "oxc_span", "oxc_ast"):
    assert oxc_pkg in by_name, f"missing resolved {oxc_pkg}"
    assert "MIT" in (by_name[oxc_pkg].get("license") or ""), f"{oxc_pkg} license not MIT"

bad = []
for p in pkgs:
    lic = (p.get("license") or "").strip()
    lf = (p.get("license_file") or "").strip()
    if not lic and lf:
        resolved = (pathlib.Path(p["manifest_path"]).parent / lf).resolve()
        if resolved == root_lic and "Apache License" in root_lic.read_text(encoding="utf-8"):
            lic = "LicenseRef-Apache-2.0-No-Claude"
    up = lic.upper()
    if not lic or any(k in up for k in ("GPL", "AGPL", "LGPL", "PROPRIETARY", "MPL")):
        bad.append((p["name"], p["version"], lic))
assert not bad, f"disallowed license(s) found: {bad}"
print(f"[OK] SPDX cargo metadata audit passed: {len(pkgs)} resolved packages, 0 GPL/AGPL/LGPL, oxc_parser={by_name['oxc_parser']['version']} (MIT)")
PY

# 3. Zero-warning native ARM64 release tests + CLI binary build
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-adapt
echo "[OK] Zero-warning release test suite + vuro-adapt binary build passed"

# 4. Live E2E CLI Verification: Node.js --cpu-prof -> oxc_parser -> PLT-029 .node -> diff_harness.mjs
BIN="$CRATE_DIR/target/release/vuro-adapt"

cat <<'TS' > "$TMP_DIR/kernels.ts"
export function fnv1aChecksum(buf: Uint8Array): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < buf.length; i++) {
    h = Math.imul(h ^ buf[i], 16777619) >>> 0;
  }
  return h >>> 0;
}

export function countDelimiter(buf: Buffer, needle: number): number {
  let count = 0;
  for (let i = 0; i < buf.length; i++) {
    if (buf[i] === needle) {
      count++;
    }
  }
  return count;
}

export function scaleSumF32(xs: Float32Array, scale: number): number {
  let acc = 0.0;
  for (let i = 0; i < xs.length; i++) {
    acc += xs[i] * scale;
  }
  return acc;
}

export function smallBufHash(buf: Uint8Array): number {
  let h = 5381 >>> 0;
  for (let i = 0; i < buf.length; i++) {
    h = ((h << 5) + h + buf[i]) >>> 0;
  }
  return h >>> 0;
}

export function tinyHelper(a: number, b: number): number {
  return a + b * 2;
}

export function evalRejected(x: any): number {
  return eval("x + 1");
}

export function proxyRejected(buf: Uint8Array): number {
  const p = new Proxy(buf, {});
  return p.length;
}

export function domClosureRejected(buf: Uint8Array): number {
  const readTitle = () => document.title;
  return readTitle().length + buf.length;
}
TS

cat <<'MTS' > "$TMP_DIR/workload.mts"
import { fnv1aChecksum, countDelimiter, scaleSumF32, smallBufHash, tinyHelper } from "./kernels.ts";

const bigU8 = new Uint8Array(65536);
const bigBuf = Buffer.alloc(65536);
const bigF32 = new Float32Array(16384);
const small256 = new Uint8Array(256);

for (let i = 0; i < 65536; i++) {
  bigU8[i] = (i * 31 + 7) & 0xff;
  bigBuf[i] = (i * 17 + 3) & 0xff;
}
for (let i = 0; i < 16384; i++) bigF32[i] = ((i % 64) - 32) * 0.25;
for (let i = 0; i < 256; i++) small256[i] = (i * 13) & 0xff;

let acc = 0;
for (let r = 0; r < 1400; r++) {
  acc = (acc + fnv1aChecksum(bigU8)) >>> 0;
  acc = (acc + countDelimiter(bigBuf, 42)) >>> 0;
  acc = (acc + (scaleSumF32(bigF32, 1.5) | 0)) >>> 0;
}
for (let r = 0; r < 30000; r++) {
  acc = (acc + smallBufHash(small256)) >>> 0;
}
acc = (acc + tinyHelper(10, 20)) >>> 0;
console.log("gate_acc=" + acc);
MTS

"$BIN" profile --out "$TMP_DIR/profile.json" -- node "$TMP_DIR/workload.mts"
"$BIN" adapt "$TMP_DIR/kernels.ts" --profile "$TMP_DIR/profile.json" --out-dir "$TMP_DIR/out" --build-napi --json > "$TMP_DIR/adapt.json"
node --no-warnings "$TMP_DIR/out/diff_harness.mjs" > "$TMP_DIR/diff.json"

"$PY3" - "$TMP_DIR/profile.json" "$TMP_DIR/adapt.json" "$TMP_DIR/diff.json" "$TMP_DIR/out/hot_kernels.vuro" <<'PY'
import json, pathlib, sys

prof = json.load(open(sys.argv[1], encoding="utf-8"))
adapt = json.load(open(sys.argv[2], encoding="utf-8"))
diff = json.load(open(sys.argv[3], encoding="utf-8"))
vuro_src = pathlib.Path(sys.argv[4]).read_text(encoding="utf-8")

assert prof["total_samples"] > 10 and prof["active_cpu_ms"] > 5.0
rec = set(prof["recommended_kernels"])
assert "fnv1aChecksum" in rec and "countDelimiter" in rec, f"missing expected hot kernels: {rec}"

by_name = {f["name"]: f for f in adapt["functions"]}
assert adapt["verified_vuro_v15"] is True and adapt["zero_node_gyp"] is True
assert adapt["elided_bounds_checks"] >= 2
assert adapt["napi_addon_bytes"] and adapt["napi_addon_bytes"] > 0
for dyn in ("evalRejected", "proxyRejected", "domClosureRejected"):
    assert by_name[dyn]["disposition"] == "SKIP_DYNAMIC_JS", f"{dyn} was not SKIP_DYNAMIC_JS"
    assert f"fn {dyn}(" not in vuro_src
for keep in ("smallBufHash", "tinyHelper"):
    assert by_name[keep]["disposition"] == "KEEP_IN_JS", f"{keep} was not KEEP_IN_JS"
for stub in ("// if <cond>", "// loop { ... }", "// return <expr>", "// stmt"):
    assert stub not in vuro_src, f"forbidden legacy comment stub found: {stub}"

assert diff["parity_ok"] is True and len(diff["kernels"]) >= 2
for k in diff["kernels"]:
    assert k["body_lowered"] is True and k["parity_checks"] == 6
    sizes = [t["payload_bytes"] for t in k["tiers"]]
    assert sizes == [256, 8192, 65536], f"unexpected payload tiers: {sizes}"

print(f"[OK] Live E2E gate passed: samples={prof['total_samples']}, recommended={sorted(rec)}, adapted={adapt['adapted_count']}, skipped_dynamic={adapt['skipped_dynamic_count']}, kept_in_js={adapt['kept_in_js_count']}, elided_bounds={adapt['elided_bounds_checks']}, addon={adapt['napi_addon_bytes']}B")
for k in diff["kernels"]:
    tiers = " | ".join(f"{t['payload_bytes']}B: {t['js_ns_per_call']}ns vs {t['napi_ns_per_call']}ns ({t['speedup_x']}x)" for t in k["tiers"])
    print(f"     [PARITY 6/6] {k['name']}: {tiers}")
PY

echo "=== [MIG-014] PASS ==="
