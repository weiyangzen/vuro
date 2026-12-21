#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/verify_ir_tv"
LEAN_FILE="$REPO_ROOT/formal/V15Specs/VerifyIrV15.lean"
GATE_PATH="$REPO_ROOT/verify/gates/PLT-030.sh"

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
command -v node >/dev/null 2>&1 || { echo "FAIL: node required for live Wasm32 mutation-kill oracle" >&2; exit 1; }
command -v cc >/dev/null 2>&1 || { echo "FAIL: cc required for live C11 mutation-kill oracle" >&2; exit 1; }
command -v lake >/dev/null 2>&1 || { echo "FAIL: lake (Lean 4.34) required for live TV witness verification" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "=== [PLT-030] Alive2-Style Opt-In Per-Program Translation Validation + 20/20 Compiler Mutation-Kill Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version) | node $(node --version)"

# 1. File inventory, SPDX, zero proprietary/leaf refs, Ring-0 0-external-dep check & LOC < 4800
"$PY3" - "$CRATE_DIR" "$LEAN_FILE" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
lean_file = pathlib.Path(sys.argv[2])
gate_path = pathlib.Path(sys.argv[3])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/opt_passes.rs",
    crate_dir / "src/lean_tv.rs",
    crate_dir / "src/tv_engine.rs",
    crate_dir / "src/mutation_suite.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/verify_ir_tv_tests.rs",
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
assert manifest["package"]["name"] == "verify_ir_tv"
assert manifest["package"].get("license-file") == "../../LICENSE" or manifest["package"].get("license") == "Apache-2.0"
deps = manifest.get("dependencies", {})
expected_deps = {
    "vuro_v15_unified": "../vuro_v15_unified",
    "linear_contract_checker": "../linear_contract_checker",
    "vuro_v15_codegen": "../vuro_v15_codegen",
    "wgsl_backend": "../wgsl_backend",
}
assert set(deps.keys()) == set(expected_deps.keys()), f"Ring-0 violation: found {deps}"
for k, expected_path in expected_deps.items():
    d = deps[k]
    assert isinstance(d, dict) and d.get("path") == expected_path and "version" not in d, f"invalid local path dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(manifest.get(sec, {})) == 0, f"Ring-0 violation: [{sec}] must be empty"

assert total_loc < 4800, f"total LOC budget exceeded: {total_loc} >= 4800"
assert non_empty_loc < 4800, f"non-empty LOC budget exceeded: {non_empty_loc} >= 4800"
print(f"[OK] Ring-0 (0 external deps), SPDX, zero proprietary refs & LOC budget passed: {total_loc} total / {non_empty_loc} non-empty (< 4800)")
PY

# 2. Lean 4.34 VerifyIrV15.lean formal spec check (0 warnings, 0 sorry, clean axioms)
LEAN_OUT="$(cd "$REPO_ROOT/formal" && lake env lean -DwarningAsError=true V15Specs/VerifyIrV15.lean 2>&1)"
echo "$LEAN_OUT"
"$PY3" - "$LEAN_FILE" "$LEAN_OUT" <<'PY'
import pathlib, re, sys
src = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
code_only = re.sub(r"/-.*?-/", "", src, flags=re.S)
code_only = re.sub(r"--[^\n]*", "", code_only)
out = sys.argv[2]
assert not re.search(r"\bsorry\b|\badmit\b|\baxiom\b", code_only), "forbidden sorry/admit/axiom in VerifyIrV15.lean"
assert "sorryAx" not in out, f"sorryAx detected in Lean output:\n{out}"
required = [
    "V15Specs.VerifyIrV15.bv32_mul_pow2_eq_shl",
    "V15Specs.VerifyIrV15.foldExpr_sound",
    "V15Specs.VerifyIrV15.optStmt_sound",
    "V15Specs.VerifyIrV15.bounds_elision_sound",
    "V15Specs.VerifyIrV15.soa_col_update_equiv",
    "V15Specs.VerifyIrV15.checkTvExpr_sound",
    "V15Specs.VerifyIrV15.checkTvObligation_sound",
    "V15Specs.VerifyIrV15.verify_ir_v15_master_sound",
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
print("[OK] Lean 4.34 VerifyIrV15.lean verified (Init-only, 0 warnings, 0 sorry, clean axioms)")
PY

# 3. Zero-warning native ARM64 release tests + CLI build + wasm32-unknown-unknown --lib check
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-verify-ir
RUSTFLAGS="-D warnings" cargo check --manifest-path "$CRATE_DIR/Cargo.toml" --target wasm32-unknown-unknown --lib
echo "[OK] Native ARM64 release tests + CLI build + wasm32-unknown-unknown --lib check passed"

# 4. Live CLI --verify-lean on multi-function .vuro program (verifiable int/SoA + @fast_math/float/IO SKIPPED)
BIN="$CRATE_DIR/target/release/vuro-verify-ir"
cat <<'VURO' > "$TMP_DIR/multi_program.vuro"
module gate::plt030_multi;
extern "c" fn host_trace(v: i32) -> void effect(io);

struct Sensor { lo: i32, hi: i32 }

@verify(tv)
fn scale_and_fold(x: i32, y: i32) -> i32 effect(pure) {
    let factor = 8;
    let t = (x * factor) + (y + 0) - (y - y);
    if true {
        return t;
    } else {
        return -999;
    }
}

@verify(tv)
fn hash_mix_u32(u: u32) -> u32 effect(pure) {
    return (u * 4u32) + (u / 8u32) + (u % 16u32);
}

@verify(tv)
fn bounded_prefix(base: i32) -> i32 effect(pure) {
    let mut acc = base + 0;
    for i in 0..4 {
        acc = acc + (i * 2);
    }
    return acc;
}

@verify(tv)
fn soa_span(t: Table<Sensor>, idx: u32) -> i32 effect(pure) {
    return (t.hi[idx] * 4) - (t.lo[idx] * 2) + 0;
}

@fast_math
fn fast_lerp(a: f32, b: f32, t: f32) -> f32 effect(pure) {
    return a + (b - a) * t;
}

fn emit_log(x: i32) -> void effect(io) {
    host_trace(x);
}
VURO

WITNESS_FILE="$TMP_DIR/multi_witness.lean"
TV_JSON="$("$BIN" --verify-lean "$TMP_DIR/multi_program.vuro" --save-witness "$WITNESS_FILE")"
echo "[INFO] --verify-lean receipt: $TV_JSON"

# Independently re-verify the generated witness file with Lean 4.34 (-DwarningAsError=true)!
mkdir -p "$TMP_DIR/olean/V15Specs"
(cd "$REPO_ROOT/formal" && lake env lean -DwarningAsError=true -o "$TMP_DIR/olean/V15Specs/VerifyIrV15.olean" V15Specs/VerifyIrV15.lean >/dev/null)
BASE_LP="$(cd "$REPO_ROOT/formal" && lake env printenv LEAN_PATH)"
LEAN_BIN="$(cd "$REPO_ROOT/formal" && lake env which lean)"
WIT_OUT="$(cd "$REPO_ROOT/formal" && LEAN_PATH="$TMP_DIR/olean:$BASE_LP" "$LEAN_BIN" -DwarningAsError=true "$WITNESS_FILE" 2>&1)"
echo "[INFO] Live generated witness axioms:"
echo "$WIT_OUT"

# 5. Live CLI --mutation-kill (mandatory 20/20 = 100.0% kill rate) + --selftest
MUT_JSON="$("$BIN" --mutation-kill)"
SELFTEST_JSON="$("$BIN" --selftest)"
echo "[INFO] --selftest: $SELFTEST_JSON"

"$PY3" - "$TV_JSON" "$WIT_OUT" "$MUT_JSON" "$SELFTEST_JSON" <<'PY'
import json, sys

tv, wit_out, mut, st = json.loads(sys.argv[1]), sys.argv[2], json.loads(sys.argv[3]), json.loads(sys.argv[4])

assert tv["status"] == "ok"
assert tv["verified_fns"] == 4 and tv["skipped_fns"] == 2 and tv["refuted_fns"] == 0 and tv["total_fns"] == 6
assert tv["lean_verified_fns"] == 4 and tv["lean_axioms_clean"] is True
assert "sorryAx" not in wit_out
by_name = {f["fn_name"]: f for f in tv["functions"]}
for vname in ("scale_and_fold", "hash_mix_u32", "bounded_prefix", "soa_span"):
    assert by_name[vname]["status"] == "VERIFIED" and by_name[vname]["lean_verified"] is True
for sname in ("fast_lerp", "emit_log"):
    assert by_name[sname]["status"] == "SKIPPED" and by_name[sname]["lean_verified"] is False
    assert by_name[sname].get("skip_reason"), f"missing skip_reason for {sname}"

assert mut["status"] == "ok" and mut["total"] == 20 and mut["killed"] == 20 and mut["survived"] == 0
assert mut["kill_rate_pct"] == 100.0
layers = {}
for m in mut["mutants"]:
    assert m["killed"] is True, f"mutant survived: {m}"
    layers[m["layer"]] = layers.get(m["layer"], 0) + 1
assert layers == {"hir_optimizer": 5, "wasm32_codegen": 5, "c11_codegen": 5, "wgsl_codegen": 5}, f"unexpected layers: {layers}"

assert st["status"] == "ok" and st["mutants_killed"] == 20 and st["lean_axioms_clean"] is True

print(f"[OK] Live --verify-lean verified ({tv['verified_fns']} VERIFIED + {tv['skipped_fns']} honest SKIPPED + 0 REFUTED, {tv['lean_verified_fns']}/4 Lean 4.34 proved)")
print(f"[OK] Live --mutation-kill verified: {mut['killed']} / {mut['total']} ({mut['kill_rate_pct']:.1f}%) killed across {layers} in {mut['elapsed_ms']:.1f} ms")
PY

echo "=== [PLT-030] PASS ==="
