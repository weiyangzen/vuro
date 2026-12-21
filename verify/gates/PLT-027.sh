#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/vuro_v15_unified"
LEAN_FILE="$REPO_ROOT/formal/V15Specs/AntiCartesianV15.lean"
GATE_PATH="$REPO_ROOT/verify/gates/PLT-027.sh"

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

echo "=== [PLT-027] Unified Vuro v1.5 Frontend, Typed VuroHIR, RefEval & Lean 4 Anti-Cartesian Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version)"

# 1. File inventory, SPDX, zero proprietary refs, zero leaf refs, Ring-0 0-dep check & LOC < 4800
"$PY3" - "$CRATE_DIR" "$LEAN_FILE" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
lean_file = pathlib.Path(sys.argv[2])
gate_path = pathlib.Path(sys.argv[3])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/diag.rs",
    crate_dir / "src/lexer.rs",
    crate_dir / "src/ast.rs",
    crate_dir / "src/parser.rs",
    crate_dir / "src/hir.rs",
    crate_dir / "src/typeck.rs",
    crate_dir / "src/ref_eval.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/v15_unified_tests.rs",
    lean_file,
    gate_path,
]
for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty required file: {req}"

leaf_pat = re.compile(bytes.fromhex("746172676574732f").decode())
forbidden_hex = (
    "7675726f6d6174", "766d6174", "7a656e6d61696c", "7a6d61696c",
    "636f6d70617470616e65", "6d61696c6465636b", "69666362726f6b6572",
    "7a656e6b69742d6c616273", "6c6963656e73657265662d7a656e6b6974", "6c6962636566",
)
prop_pat = re.compile("|".join(re.escape(bytes.fromhex(h).decode()) for h in forbidden_hex), re.IGNORECASE)

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [lean_file, gate_path]

total_loc, non_empty_loc = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty_loc += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier: Apache-2.0" in lines[0], f"missing SPDX in {fp}"
    assert not leaf_pat.search(txt), f"DAG boundary violation in {fp}"
    m = prop_pat.search(txt)
    assert not m, f"proprietary token violation in {fp}: {m.group(0)}"

manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
assert manifest["package"]["name"] == "vuro_v15_unified"
assert manifest["package"].get("license-file") == "../../LICENSE" or manifest["package"].get("license") == "Apache-2.0"
for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
    deps = manifest.get(sec, {})
    assert len(deps) == 0, f"Ring-0 violation: [{sec}] must be empty, found {deps}"

assert total_loc < 4800, f"total LOC budget exceeded: {total_loc} >= 4800"
assert non_empty_loc < 4800, f"non-empty LOC budget exceeded: {non_empty_loc} >= 4800"
print(f"[OK] Ring-0 (0 deps), SPDX, zero proprietary refs & LOC budget passed: {total_loc} total / {non_empty_loc} non-empty (< 4800)")
PY

# 2. Zero-warning release test suite + CLI build + wasm32 portability check
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-v15-check
RUSTFLAGS="-D warnings" cargo check --manifest-path "$CRATE_DIR/Cargo.toml" --target wasm32-unknown-unknown --lib
echo "[OK] Native ARM64 release tests + wasm32-unknown-unknown lib check passed"

# 3. Live CLI --selftest, --check (positive + negative), and --eval
BIN="$CRATE_DIR/target/release/vuro-v15-check"
SELFTEST_JSON="$("$BIN" --selftest)"
echo "[INFO] --selftest: $SELFTEST_JSON"

cat <<'VURO' > "$TMP_DIR/ok.vuro"
module gate::ok;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
fn main_entry() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(2);
    ps.push(Particle { pos: Vec3 { x: 2.0, y: 0.0, z: 0.0 }, vel: Vec3 { x: 3.0, y: 0.0, z: 0.0 }, mass: 5.0 });
    let dt = 2.0;
    ps[0].pos.x += ps[0].vel.x * dt;
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass);
}
VURO

cat <<'VURO' > "$TMP_DIR/bad_law1.vuro"
module gate::bad_law1;
enum Expr { Lit(i32), Add(Expr, Expr) }
fn bad(t: Table<Expr>) -> u32 effect(pure) { return t.len(); }
VURO

cat <<'VURO' > "$TMP_DIR/bad_law4.vuro"
module gate::bad_law4;
fn bad(inout sh: SharedSlice<u32>) -> void effect(pure) { sh[0] = 7u32; }
VURO

OK_JSON="$("$BIN" --check "$TMP_DIR/ok.vuro")"
EVAL_JSON="$("$BIN" --eval "$TMP_DIR/ok.vuro" main_entry)"
set +e
BAD1_JSON="$("$BIN" --check "$TMP_DIR/bad_law1.vuro")"; BAD1_RC=$?
BAD4_JSON="$("$BIN" --check "$TMP_DIR/bad_law4.vuro")"; BAD4_RC=$?
set -e
[[ "$BAD1_RC" -ne 0 && "$BAD4_RC" -ne 0 ]] || { echo "FAIL: adversarial inputs unexpectedly passed" >&2; exit 1; }

"$PY3" - "$SELFTEST_JSON" "$OK_JSON" "$EVAL_JSON" "$BAD1_JSON" "$BAD4_JSON" <<'PY'
import json, sys
st, ok, ev, b1, b4 = [json.loads(a) for a in sys.argv[1:6]]
assert st["status"] == "ok" and st["keywords"] == 18 and st["particle_soa_cols"] == 7
assert ok["status"] == "ok" and ok["soa_columns"] == 10 and ok["keywords"] == 18
assert ev["status"] == "ok" and ev["value"] == "F32(13.0)"
assert b1["status"] == "error" and any(d["code"] == "E_RECURSIVE_IN_TABLE" and d["fix_hint"] for d in b1["diagnostics"])
assert b4["status"] == "error" and any(d["code"] == "E_SHARED_NON_ATOMIC_WRITE" and d["fix_hint"] for d in b4["diagnostics"])
print("[OK] CLI --selftest, --check, --eval & adversarial Law 1/4 JSON diagnostics verified")
PY

# 4. Lean 4.34 Anti-Cartesian Exclusion Laws typecheck + clean-axiom verification
LEAN_OUT="$(cd "$REPO_ROOT/formal" && lake env lean -DwarningAsError=true V15Specs/AntiCartesianV15.lean 2>&1)"
echo "$LEAN_OUT"
"$PY3" - "$LEAN_FILE" "$LEAN_OUT" <<'PY'
import pathlib, re, sys
src = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
code_only = re.sub(r"/-.*?-/", "", src, flags=re.S)
code_only = re.sub(r"--[^\n]*", "", code_only)
out = sys.argv[2]
assert not re.search(r"\bsorry\b|\badmit\b|\baxiom\b", code_only), "forbidden sorry/admit/axiom in AntiCartesianV15.lean"
assert "sorryAx" not in out, f"sorryAx detected in Lean axiom output:\n{out}"
required = [
    "V15Specs.AntiCartesianV15.law1_table_excludes_recursive_adt",
    "V15Specs.AntiCartesianV15.law2_lease_excludes_await",
    "V15Specs.AntiCartesianV15.law3_shader_excludes_io_async_heap",
    "V15Specs.AntiCartesianV15.law4_shared_slice_requires_atomic",
    "V15Specs.AntiCartesianV15.anti_cartesian_v15_sound",
]
for thm in required:
    assert thm in out, f"missing #print axioms output for {thm}"
allowed = {"propext", "Quot.sound", "Classical.choice"}
for line in out.splitlines():
    if "depends on axioms:" in line:
        m = re.search(r"\[([^\]]*)\]", line)
        assert m, f"unparseable axiom line: {line}"
        used = {x.strip() for x in m.group(1).split(",") if x.strip()}
        assert used.issubset(allowed), f"disallowed axiom(s) in {line}: {used - allowed}"
print("[OK] Lean 4.34 AntiCartesianV15.lean verified (0 warnings, 0 sorry, clean axioms)")
PY

echo "=== [PLT-027] PASS ==="
