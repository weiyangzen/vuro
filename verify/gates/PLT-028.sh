#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/platform/linear_contract_checker"
GATE_PATH="$REPO_ROOT/verify/gates/PLT-028.sh"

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

echo "=== [PLT-028] Ring-0 <15 ms Linear-Interval Static Contract Checker & JSON fix_hint Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | $(rustc --version)"

# 1. File inventory, SPDX, zero proprietary refs, zero leaf refs, Ring-0 0-external-dep check & LOC < 3800
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import pathlib, re, sys, tomllib

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/interval.rs",
    crate_dir / "src/analyzer.rs",
    crate_dir / "src/report.rs",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "tests/contract_checker_tests.rs",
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
] + [gate_path]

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
assert manifest["package"]["name"] == "linear_contract_checker"
assert manifest["package"].get("license-file") == "../../LICENSE" or manifest["package"].get("license") == "Apache-2.0"
deps = manifest.get("dependencies", {})
assert set(deps.keys()) == {"vuro_v15_unified"}, f"Ring-0 violation: only local vuro_v15_unified allowed, found {deps}"
v15 = deps["vuro_v15_unified"]
assert isinstance(v15, dict) and v15.get("path") == "../vuro_v15_unified" and "version" not in v15, f"invalid local path dep: {v15}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(manifest.get(sec, {})) == 0, f"Ring-0 violation: [{sec}] must be empty, found {manifest.get(sec)}"

assert total_loc < 3800, f"total LOC budget exceeded: {total_loc} >= 3800"
assert non_empty_loc < 3800, f"non-empty LOC budget exceeded: {non_empty_loc} >= 3800"
print(f"[OK] Ring-0 (0 external deps), SPDX, zero proprietary refs & LOC budget passed: {total_loc} total / {non_empty_loc} non-empty (< 3800)")
PY

# 2. Zero-warning native ARM64 release test suite + CLI build + wasm32-unknown-unknown portability check
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-contract-check
RUSTFLAGS="-D warnings" cargo check --manifest-path "$CRATE_DIR/Cargo.toml" --target wasm32-unknown-unknown --lib
echo "[OK] Native ARM64 release tests + CLI build + wasm32-unknown-unknown lib check passed"

# 3. Live CLI --selftest and --check across all 4 Hero 5 bug classes, fixed proof, non-linear & @verify(static_only)
BIN="$CRATE_DIR/target/release/vuro-contract-check"
SELFTEST_JSON="$("$BIN" --selftest)"
echo "[INFO] --selftest: $SELFTEST_JSON"

cat <<'VURO' > "$TMP_DIR/clean.vuro"
module gate::clean;
fn safe_pipeline(s: Slice<i32>, buf: Buffer<u8>, inout sh: SharedSlice<u32>, d: i32) -> i32
    effect(pure) pre(s.len() >= 1u32) pre(buf.len() >= 1u32) pre(sh.len() >= 1u32) pre(d != 0)
{
    let len = s.len();
    let mut acc = 0;
    for i in 0..(len - 1u32) {
        acc += (s[i] + s[i + 1u32]) / d;
    }
    lease(buf) {
        acc += i32(buf[0]);
    }
    let _old = sh.atomic_add(0u32, 1u32);
    return acc;
}
VURO

cat <<'VURO' > "$TMP_DIR/bug1_oob.vuro"
module gate::bug1;
fn bad(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..len { acc += s[i + 1]; }
    return acc;
}
VURO

cat <<'VURO' > "$TMP_DIR/bug2_lease.vuro"
module gate::bug2;
fn bad(mut buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    lease(buf) {
        buf.push(65u8);
        return buf[0];
    }
}
VURO

cat <<'VURO' > "$TMP_DIR/bug3_shared.vuro"
module gate::bug3;
fn bad(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() > 0u32) {
    sh[0] = 9u32;
}
VURO

cat <<'VURO' > "$TMP_DIR/bug4_pure.vuro"
module gate::bug4;
extern "c" fn host_log(x: i32) -> void effect(io);
fn hop2(x: i32) -> void effect(pure) { host_log(x); }
fn hop1(x: i32) -> void effect(pure) { hop2(x); }
fn pure_entry(x: i32) -> void effect(pure) { hop1(x); }
VURO

cat <<'VURO' > "$TMP_DIR/nonlin_default.vuro"
module gate::nonlin_default;
fn quad(s: Slice<i32>, n: u32) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..n { acc += s[i * i]; }
    return acc;
}
VURO

cat <<'VURO' > "$TMP_DIR/nonlin_static_only.vuro"
module gate::nonlin_static_only;
@verify(static_only)
fn quad(s: Slice<i32>, n: u32) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..n { acc += s[i * i]; }
    return acc;
}
VURO

CLEAN_JSON="$("$BIN" --check "$TMP_DIR/clean.vuro")"
NL_DEF_JSON="$("$BIN" --check "$TMP_DIR/nonlin_default.vuro")"
set +e
B1_JSON="$("$BIN" --check "$TMP_DIR/bug1_oob.vuro")"; B1_RC=$?
B2_JSON="$("$BIN" --check "$TMP_DIR/bug2_lease.vuro")"; B2_RC=$?
B3_JSON="$("$BIN" --check "$TMP_DIR/bug3_shared.vuro")"; B3_RC=$?
B4_JSON="$("$BIN" --check "$TMP_DIR/bug4_pure.vuro")"; B4_RC=$?
SO_JSON="$("$BIN" --check "$TMP_DIR/nonlin_static_only.vuro")"; SO_RC=$?
set -e
[[ "$B1_RC" -eq 1 && "$B2_RC" -eq 1 && "$B3_RC" -eq 1 && "$B4_RC" -eq 1 && "$SO_RC" -eq 1 ]] || {
  echo "FAIL: expected exit code 1 on all 5 contract violations, got rc=($B1_RC,$B2_RC,$B3_RC,$B4_RC,$SO_RC)" >&2
  exit 1
}

"$PY3" - "$SELFTEST_JSON" "$CLEAN_JSON" "$B1_JSON" "$B2_JSON" "$B3_JSON" "$B4_JSON" "$NL_DEF_JSON" "$SO_JSON" <<'PY'
import json, sys

st, clean, b1, b2, b3, b4, nl, so = [json.loads(a) for a in sys.argv[1:9]]

assert st["status"] == "ok" and st["hero5_bugs_caught"] == 4
assert st["bench50_functions"] == 50 and st["bench50_elapsed_ms"] < 15.0

assert clean["status"] == "ok" and clean["summary"]["errors"] == 0
assert clean["summary"]["checked_at_runtime"] == 0 and clean["summary"]["static_proven"] >= 7

def check_diag(rep, code, must_in_hint=None, must_in_prov=None):
    assert rep["status"] == "error", f"expected error report for {code}: {rep}"
    matches = [d for d in rep["diagnostics"] if d["code"] == code]
    assert matches, f"missing {code} in {rep['diagnostics']}"
    for d in matches:
        for k in ("code", "severity", "fn_name", "line", "col", "message", "fix_hint", "provenance"):
            assert k in d and d[k] not in (None, ""), f"missing field {k} in {d}"
    if must_in_hint:
        assert any(must_in_hint in d["fix_hint"] for d in matches), f"hint missing `{must_in_hint}`: {matches}"
    if must_in_prov:
        assert any(must_in_prov in d["provenance"] for d in matches), f"prov missing `{must_in_prov}`: {matches}"

check_diag(b1, "E_BOUNDS_PROVEN_OOB", "Change loop upper bound to 0..(len - 1) or guard with if i + 1 < s.len()")
check_diag(b2, "E_LEASE_MUTATION_OR_DETACH", "lease(buf)")
check_diag(b3, "E_SHARED_NON_ATOMIC_WRITE", "atomic_store")
check_diag(b4, "E_TRANSITIVE_IMPURE_CALL", "effect(io)", "pure_entry -> hop1 -> hop2 -> host_log")
check_diag(so, "E_STATIC_ONLY_UNPROVEN", "@verify(static_only)")

assert nl["status"] == "ok" and nl["summary"]["checked_at_runtime"] >= 1
assert any(s["status"] == "checked_at_runtime" and not s["can_elide_runtime_check"] for s in nl["sites"])

print(f"[OK] Live CLI verified: 4/4 Hero 5 bug classes + fixed proof + non-linear fallback + @verify(static_only) + 50-fn latency {st['bench50_elapsed_ms']:.3f} ms (< 15 ms)")
PY

echo "=== [PLT-028] PASS ==="
