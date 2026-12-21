#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Gate for VUR-Z-002: Acyclic DAG Multi-Module import/.vpkg Loader,
# trait/const Generics & 32-Bit Mobile effect(...) Capability Row Checker.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_zroid_gate}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
mkdir -p "$CARGO_HOME"

echo "================================================================"
echo " VUR-Z-002 Gate: DAG import/.vpkg, trait/const & 32-Bit Effects"
echo "================================================================"

echo "[1/5] Checking SPDX headers & LOC < 3200 budget for owned paths..."
python3 - "$REPO_ROOT" <<'PY'
import pathlib, sys
repo = pathlib.Path(sys.argv[1])
owned = sorted((repo / "platform/vuro_v15_unified/src/mod_effect").glob("*.rs"))
owned.append(repo / "verify/gates/VUR-Z-002.sh")
total = 0
for p in owned:
    txt = p.read_text(encoding="utf-8")
    if "SPDX-License-Identifier: Apache-2.0" not in "\n".join(txt.splitlines()[:5]):
        raise SystemExit(f"MISSING SPDX in {p}")
    total += len(txt.splitlines())
print(f"VUR-Z-002 owned LOC = {total} (budget < 3200)")
if total >= 3200:
    raise SystemExit(f"BUDGET EXCEEDED: {total} >= 3200")
PY

echo "[2/5] Running vuro_v15_unified full test suite (VUR-Z-002 + VUR-Z-001 + existing 15 tests)..."
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --release --offline

echo "[3/5] Building vuro-v15-check & verifying multi-module .vpkg DAG + traits/const..."
cargo build --manifest-path "$REPO_ROOT/platform/vuro_v15_unified/Cargo.toml" --bin vuro-v15-check --release --offline
BIN="$REPO_ROOT/platform/vuro_v15_unified/target/release/vuro-v15-check"
TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

mkdir -p "$TMPDIR/pkg_ok"
cat > "$TMPDIR/pkg_ok/package.vpkg" <<'VPKG'
name = "zroid_cam"
version = "1.6.0"
entry = "zroid_cam::main"
capabilities = ["io", "camera", "gpu", "ipc"]
modules = ["zroid_cam::sensor", "zroid_cam::main"]
VPKG
cat > "$TMPDIR/pkg_ok/sensor.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module zroid_cam::sensor;
const GAIN: u32 = 4u32;
extern "zbus" fn hal_capture(id: u32) -> u32 effect(camera, gpu);
fn read_frame(id: u32) -> u32 effect(camera, gpu) { return hal_capture(id) * GAIN; }
VURO
cat > "$TMPDIR/pkg_ok/main.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module zroid_cam::main;
import zroid_cam::sensor::{read_frame};
fn run(id: u32) -> u32 effect(camera, gpu, ipc) { return read_frame(id); }
VURO
OUT_PKG="$("$BIN" --check-vpkg "$TMPDIR/pkg_ok" zroid_cam::main)"
echo "$OUT_PKG"
echo "$OUT_PKG" | grep -q '"status":"ok"'

echo "[4/5] Verifying fail-closed 32-bit effect escalation JSON fix_hint & import cycle rejection..."
cat > "$TMPDIR/esc.vuro" <<'VURO'
// SPDX-License-Identifier: Apache-2.0
module repro::esc;
extern "zbus" fn modem_call(n: i32) -> i32 effect(telephony, net);
fn caller(n: i32) -> i32 effect(io, ipc) { return modem_call(n); }
VURO
if "$BIN" --check "$TMPDIR/esc.vuro" > "$TMPDIR/esc.out" 2>&1; then
    echo "ERROR: undeclared effect escalation unexpectedly succeeded!" >&2
    exit 1
fi
cat "$TMPDIR/esc.out"
grep -q 'E_EFFECT_VIOLATION' "$TMPDIR/esc.out"
grep -q '"fix_hint":' "$TMPDIR/esc.out"
grep -q 'telephony' "$TMPDIR/esc.out"

mkdir -p "$TMPDIR/pkg_cyc"
printf '// SPDX-License-Identifier: Apache-2.0\nmodule c::a;\nimport c::b;\nfn a() -> i32 effect(pure) { return 1; }\n' > "$TMPDIR/pkg_cyc/a.vuro"
printf '// SPDX-License-Identifier: Apache-2.0\nmodule c::b;\nimport c::a;\nfn b() -> i32 effect(pure) { return 2; }\n' > "$TMPDIR/pkg_cyc/b.vuro"
if "$BIN" --check-vpkg "$TMPDIR/pkg_cyc" c::a > "$TMPDIR/cyc.out" 2>&1; then
    echo "ERROR: import cycle unexpectedly succeeded!" >&2
    exit 1
fi
grep -q 'E_IMPORT_CYCLE' "$TMPDIR/cyc.out"

echo "[5/5] Verifying < 15 ms live incremental check latency..."
BENCH="$("$BIN" --bench-incremental 24 32)"
echo "$BENCH"
python3 - "$BENCH" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok", d
assert d["median_us"] < 15000, f"median {d['median_us']}us >= 15000us"
assert d["p99_us"] < 15000, f"p99 {d['p99_us']}us >= 15000us"
assert d["reparsed_modules"] == 1, d
print(f"Incremental bench PASS: median={d['median_us']}us p99={d['p99_us']}us (budget < 15000us)")
PY

echo "VUR-Z-002 GATE PASS"
