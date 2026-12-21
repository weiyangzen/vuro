#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Gate for VUR-Z-009: Wasm32 SIMD128 Backend & 4..256 MiB Segregated Freelist Engine.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
mkdir -p "$CARGO_HOME"

echo "================================================================"
echo " VUR-Z-009 Gate: Wasm32 SIMD128 & 4..256 MiB Freelist Engine"
echo "================================================================"

echo "[1/3] Checking SPDX headers & LOC < 3200 budget..."
python3 - "$REPO_ROOT" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
owned = sorted((repo / "platform/vuro_v15_codegen/src/wasm32_simd128").glob("*.rs"))
owned.append(repo / "verify/gates/VUR-Z-009.sh")
total = 0
for p in owned:
    txt = p.read_text(encoding="utf-8")
    if "SPDX-License-Identifier: Apache-2.0" not in "\n".join(txt.splitlines()[:5]):
        raise SystemExit(f"MISSING SPDX in {p}")
    total += len(txt.splitlines())
print(f"VUR-Z-009 owned LOC = {total} (budget < 3200)")
if total >= 3200:
    raise SystemExit(f"BUDGET EXCEEDED: {total} >= 3200")
PY

echo "[2/3] Running full vuro_v15_codegen test suite (VUR-Z-009 + VUR-Z-004 + existing 9 tests)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --release --offline

echo "[3/3] Running CLI --emit-wasm-simd128 & live Node.js WebAssembly SIMD128 verification..."
cargo build --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --bin vuro-codegen --release --offline
BIN="$REPO_ROOT/platform/vuro_v15_codegen/target/release/vuro-codegen"
TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

cat > "$TMPDIR/vec.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::simd;
fn saxpy(a: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) pre(x.len() == y.len()) {
    for i in 0..x.len() { y[i] = a * x[i] + y[i]; }
}
VURO
"$BIN" --emit-wasm-simd128 "$TMPDIR/vec.vuro" "$TMPDIR/vec.wasm"
node - "$TMPDIR/vec.wasm" <<'JS'
const fs = require('node:fs');
const bytes = fs.readFileSync(process.argv[2]);
if (!WebAssembly.validate(bytes)) throw new Error('Wasm SIMD128 validation failed');
WebAssembly.instantiate(bytes).then(({ instance }) => {
  const ex = instance.exports;
  ex.vuro_fl_init();
  const n = 23;
  const px = ex.vuro_fl_alloc(n * 4);
  const py = ex.vuro_fl_alloc(n * 4);
  const f = new Float32Array(ex.memory.buffer);
  for (let i = 0; i < n; i++) { f[(px >> 2) + i] = 2.0; f[(py >> 2) + i] = 1.0; }
  ex.vuro_simd_saxpy_f32(3.0, px, py, n);
  const s = ex.vuro_simd_reduce_sum_f32(py, n);
  if (Math.abs(s - 23 * 7.0) > 1e-3) throw new Error('bad sum ' + s);
  ex.vuro_fl_free(px);
  ex.vuro_fl_free(py);
  if (ex.vuro_fl_live_bytes() !== 0 || ex.vuro_fl_page_count() !== 64) throw new Error('leak/grow');
  console.log(`VUR_Z009_CLI_OK:sum=${s}:pages=${ex.vuro_fl_page_count()}:live=0`);
}).catch(e => { console.error(e); process.exit(1); });
JS

echo "VUR-Z-009 GATE PASS"
