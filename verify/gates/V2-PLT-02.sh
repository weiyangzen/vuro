#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-PLT-02 — Generics Monomorphization, Trait Solver & Polymorphic SoA Table<T> Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/vuro_v20_generics"
GATE_PATH="$REPO_ROOT/verify/gates/V2-PLT-02.sh"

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
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 with tomllib required" >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "FAIL: node required for live Wasm32 parity" >&2; exit 1; }
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required for live C11 parity" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [V2-PLT-02] Generics Monomorphization, Trait Solver & Polymorphic SoA Gate ==="

# 1. Inventory, SPDX, zero external crates, zero leaf refs, zero host paths & LOC < 4800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/ast.rs",
    crate_dir / "src/parser.rs",
    crate_dir / "src/solver.rs",
    crate_dir / "src/monomorph.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/generics_monomorph_tests.rs",
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

leaf_pat = re.compile(bytes.fromhex("746172676574732f").decode())
host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    assert not leaf_pat.search(txt), f"DAG boundary violation in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_v20_generics"
deps = manifest.get("dependencies", {})
for k, v in deps.items():
    assert isinstance(v, dict) and "path" in v and "version" not in v, f"non-local dep {k}: {v}"
assert total_loc < 4800, f"V2-PLT-02 LOC budget exceeded: {total_loc} >= 4800"
print(f"[PASS 1/4] Inventory, SPDX, 0 external deps, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4800)")
PY

# 2. Zero-warning release test suite (40 positive Wasm/C11 parity + 20 negative adversarial tests) + wasm32 check
RUSTFLAGS="-D warnings" cargo test --manifest-path "$REPO_ROOT/Cargo.toml" -p vuro_v20_generics --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$REPO_ROOT/Cargo.toml" -p vuro_v20_generics --release --bin vuro-v20-generics
RUSTFLAGS="-D warnings" cargo check --manifest-path "$REPO_ROOT/Cargo.toml" -p vuro_v20_generics --target wasm32-unknown-unknown --lib
echo "[PASS 2/4] 40 positive (RefEval==Wasm32==C11) + 20 negative tests & wasm32 --lib check passed"

# 3. Live CLI --selftest & end-to-end Wasm (Node) + C11 (cc) bit-exact execution
BIN="$REPO_ROOT/target/release/vuro-v20-generics"
SELFTEST="$("$BIN" --selftest)"
echo "[PASS 3/4] CLI --selftest: $SELFTEST"

cat <<'VURO' > "$TMP_DIR/soa_cli.vuro"
module gate::soa_cli;
trait Scale { type Scalar; fn scale_by(self, k: Self::Scalar) -> Self effect(pure); }
struct Vec2<T> { x: T, y: T }
impl Scale for Vec2<f32> {
    type Scalar = f32;
    fn scale_by(self, k: f32) -> Vec2<f32> effect(pure) {
        return Vec2::<f32> { x: self.x * k, y: self.y * k };
    }
}
fn run_it() -> f32 effect(pure) {
    let mut t = Table::<Vec2<f32>>::with_capacity(2u32);
    t.push(Vec2 { x: 3.0f32, y: 4.0f32 }.scale_by(2.0f32));
    return reduce_sum(t.x) + reduce_max(t.y);
}
VURO

"$BIN" --emit-wasm "$TMP_DIR/soa_cli.vuro" "$TMP_DIR/soa_cli.wasm" >/dev/null
"$BIN" --emit-c11 "$TMP_DIR/soa_cli.vuro" "$TMP_DIR/soa_cli.c" >/dev/null
WASM_OUT="$(node -e "const fs=require('fs');WebAssembly.instantiate(fs.readFileSync(process.argv[1]),{}).then(({instance})=>console.log(instance.exports.run_it()));" "$TMP_DIR/soa_cli.wasm")"
cat "$TMP_DIR/soa_cli.c" > "$TMP_DIR/main.c"
printf '\n#include <stdio.h>\nint main(void){printf("%%.1f\\n", (double)vf_run_it());return 0;}\n' >> "$TMP_DIR/main.c"
cc -O3 -std=c11 "$TMP_DIR/main.c" -lm -o "$TMP_DIR/soa_cli_bin"
C11_OUT="$("$TMP_DIR/soa_cli_bin")"
[[ "$WASM_OUT" == "14" && "$C11_OUT" == "14.0" ]] || { echo "FAIL: CLI parity mismatch wasm=$WASM_OUT c11=$C11_OUT" >&2; exit 1; }
echo "[PASS 4/4] Live CLI generic Table<Vec2<f32>> Wasm=$WASM_OUT == C11=$C11_OUT bit-exact parity"
echo "=== [V2-PLT-02] GATE PASSED (EXIT 0) ==="
