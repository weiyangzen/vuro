#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for VUR-Z-015: Wire vrb2_veat (112B VRB2 + 148B Ed25519 VEAT + 32-bit ZCap),
# subpage_cage (<= 12 KiB/app), and wasm32_simd128 into live vuro-build-zpk CLI & zero-orphan audit.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_HOME="${CARGO_HOME:-/tmp/cargo_ring1_home}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
mkdir -p "$CARGO_HOME"

echo "=================================================================="
echo " VUR-Z-015 Gate: vuro-build-zpk CLI, Tamper Fail-Closed & 0-Orphan"
echo "=================================================================="

echo "[1/5] Auditing SPDX headers, Ring-0 local-only deps, LOC budget (<3400) & 0-orphan VUR-Z-* wiring..."
python3 - "$REPO_ROOT" << 'PY'
import pathlib, sys, tomllib

root = pathlib.Path(sys.argv[1])
owned = [
    root / "platform/vuro_v15_codegen/src/zpk_cli.rs",
    root / "platform/vuro_v15_codegen/src/bin/vuro-build-zpk.rs",
    root / "platform/vuro_v15_codegen/src/lib.rs",
    root / "platform/hardening/src/lib.rs",
    root / "verify/gates/VUR-Z-015.sh",
]
total_loc = 0
for fp in owned:
    assert fp.is_file(), f"missing owned file: {fp}"
    lines = fp.read_text(encoding="utf-8").splitlines()
    assert any("SPDX-License-Identifier: Apache-2.0" in l for l in lines[:3]), f"missing SPDX in {fp}"
    total_loc += len(lines)

assert 0 < total_loc < 3400, f"VUR-Z-015 LOC budget exceeded: {total_loc} >= 3400"

hard_m = tomllib.loads((root / "platform/hardening/Cargo.toml").read_text(encoding="utf-8"))
for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
    assert len(hard_m.get(sec, {})) == 0, f"hardening Ring-0 violation: [{sec}]={hard_m.get(sec)}"

cg_m = tomllib.loads((root / "platform/vuro_v15_codegen/Cargo.toml").read_text(encoding="utf-8"))
for k, d in cg_m.get("dependencies", {}).items():
    assert isinstance(d, dict) and "path" in d and "version" not in d, f"codegen external dep {k}: {d}"
for sec in ("dev-dependencies", "build-dependencies"):
    assert len(cg_m.get(sec, {})) == 0, f"codegen Ring-0 violation: [{sec}]={cg_m.get(sec)}"

def strip_cfg_test(text: str) -> str:
    idx = text.find("#[cfg(test)]")
    return text[:idx] if idx != -1 else text

checks = [
    ("subpage_cage (VUR-Z-006)", root / "platform/hardening/src/lib.rs", ["pub use subpage_cage::", "provision_zpk_subpage_cage"]),
    ("subpage_cage in cage.rs", root / "platform/hardening/src/cage.rs", ["crate::subpage_cage::SubpageCage"]),
    ("subpage_cage in zpk_cli.rs", root / "platform/vuro_v15_codegen/src/zpk_cli.rs", ["subpage_cage::", "provision_zpk_subpage_cage"]),
    ("vrb2_veat (VUR-Z-007) in lib.rs", root / "platform/vuro_v15_codegen/src/lib.rs", ["pub use vrb2_veat::", "pack_reconciled_vrb2"]),
    ("vrb2_veat in zpk_cli.rs", root / "platform/vuro_v15_codegen/src/zpk_cli.rs", ["pack_reconciled_vrb2", "unpack_and_verify_reconciled_vrb2"]),
    ("wasm32_simd128 (VUR-Z-009) in lib.rs", root / "platform/vuro_v15_codegen/src/lib.rs", ["compile_to_wasm_simd128", "emit_wasm32_simd128"]),
    ("wasm32_simd128 in zpk_cli.rs", root / "platform/vuro_v15_codegen/src/zpk_cli.rs", ["emit_wasm32_simd128"]),
    ("perceus_drop (VUR-Z-004) in main.rs", root / "platform/vuro_v15_codegen/src/main.rs", ["emit_c11_with_perceus"]),
    ("vurosoa2 (VUR-Z-010) in vuroui_protocol", root / "platform/vuroui_protocol/src/lib.rs", ["pub use vurosoa2::"]),
]
for label, fp, needles in checks:
    live_src = strip_cfg_test(fp.read_text(encoding="utf-8"))
    for needle in needles:
        assert needle in live_src, f"ORPHAN DETECTED [{label}]: missing `{needle}` in live non-test {fp}"

print(f"[OK] SPDX, Ring-0 (0 external deps), LOC={total_loc} (<3400), and 0 orphaned VUR-Z-* modules verified.")
PY

echo "[2/5] Building live vuro-build-zpk CLI binary (--release --offline)..."
cargo build --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --bin vuro-build-zpk --release --offline
ZPK_BIN="$REPO_ROOT/platform/vuro_v15_codegen/target/release/vuro-build-zpk"
test -x "$ZPK_BIN"

echo "[3/5] Running live vuro-build-zpk pack & verify on real Linux x86-64 ELF64 + Wasm32-SIMD128 fallback..."
TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

SEED_HEX="4242424242424242424242424242424242424242424242424242424242424242"
PUBKEY_HEX="$("$ZPK_BIN" pubkey --sign-key "$SEED_HEX")"
echo "Derived Ed25519 pubkey: $PUBKEY_HEX"

REAL_ELF="/bin/true"
if [ ! -f "$REAL_ELF" ]; then
    REAL_ELF="$ZPK_BIN"
fi
ZPK_OUT="$TMPDIR/demo_app.zpk"

PACK_JSON="$("$ZPK_BIN" pack \
    --elf "$REAL_ELF" \
    --app-id "org.zroid.clock" \
    --zcap 0x1601 \
    --sign-key "$SEED_HEX" \
    --emit-wasm-fallback \
    --out "$ZPK_OUT")"
echo "$PACK_JSON"

VERIFY_JSON="$("$ZPK_BIN" verify \
    --zpk "$ZPK_OUT" \
    --pubkey "$PUBKEY_HEX" \
    --require-zcap 0x1601)"
echo "$VERIFY_JSON"

python3 - "$PACK_JSON" "$VERIFY_JSON" "$ZPK_OUT" << 'PY'
import json, pathlib, sys
p = json.loads(sys.argv[1])
v = json.loads(sys.argv[2])
raw = pathlib.Path(sys.argv[3]).read_bytes()
assert raw[:4] == b"VRB2", f"bad magic: {raw[:4]!r}"
assert p["status"] == "ok" and p["header_bytes"] == 112 and p["veat_trailer_bytes"] == 148, p
assert p["wasm_fallback_bytes"] > 0 and p["wasm_simd128_ops"] > 0, p
assert v["status"] == "ok" and v["header_bytes"] == 112 and v["veat_trailer_bytes"] == 148, v
assert v["elf_sha256"] == p["elf_sha256"], "sha256 mismatch"
assert v["cage_out_of_band"] is True, v
assert 0 < v["cage_marginal_bytes"] <= 12288, f"cage marginal exceeded 12 KiB: {v}"
assert v["wasm_fallback_verified"] is True, v
print(f"[OK] Real ELF ZPK pack+verify passed: elf={v['elf_bytes']}B, zpk={p['zpk_bytes']}B, cage_marginal={v['cage_marginal_bytes']}B (<=12288B)")
PY

echo "[4/5] Running adversarial fail-closed 1-bit tamper & ungranted ZCap negative checks..."
python3 - "$ZPK_BIN" "$ZPK_OUT" "$PUBKEY_HEX" "$TMPDIR" << 'PY'
import pathlib, subprocess, sys

zpk_bin, zpk_path, pubkey, tmpdir = sys.argv[1:5]
orig = bytearray(pathlib.Path(zpk_path).read_bytes())

def expect_fail(label: str, args: list[str]) -> None:
    proc = subprocess.run([zpk_bin, *args], capture_output=True, text=True)
    if proc.returncode == 0:
        raise SystemExit(f"SECURITY FAILURE [{label}]: expected non-zero exit, got 0! stdout={proc.stdout}")
    print(f"  [PASS fail-closed] {label} -> exit={proc.returncode}: {proc.stderr.strip()}")

b = bytearray(orig); b[10] ^= 0x01
p1 = pathlib.Path(tmpdir) / "bad_hdr.zpk"; p1.write_bytes(b)
expect_fail("1-bit VRB2 header tamper", ["verify", "--zpk", str(p1), "--pubkey", pubkey])

b = bytearray(orig); b[128] ^= 0x01
p2 = pathlib.Path(tmpdir) / "bad_elf.zpk"; p2.write_bytes(b)
expect_fail("1-bit ELF payload tamper", ["verify", "--zpk", str(p2), "--pubkey", pubkey])

b = bytearray(orig); b[-1] ^= 0x01
p3 = pathlib.Path(tmpdir) / "bad_sig.zpk"; p3.write_bytes(b)
expect_fail("1-bit VEAT Ed25519 signature tamper", ["verify", "--zpk", str(p3), "--pubkey", pubkey])

b = bytearray(orig); b[-130] ^= 0x01
p4 = pathlib.Path(tmpdir) / "bad_veat.zpk"; p4.write_bytes(b)
expect_fail("1-bit VEAT record tamper", ["verify", "--zpk", str(p4), "--pubkey", pubkey])

expect_fail("ungranted ZCap bit 0x8000", ["verify", "--zpk", zpk_path, "--pubkey", pubkey, "--require-zcap", "0x8000"])
expect_fail("ungranted ZCap superset 0x1605", ["verify", "--zpk", zpk_path, "--pubkey", pubkey, "--require-zcap", "0x1605"])

bad_pk = ("00" if pubkey[:2] != "00" else "ff") + pubkey[2:]
expect_fail("wrong Ed25519 pubkey", ["verify", "--zpk", zpk_path, "--pubkey", bad_pk])

expect_fail("SubpageCage >12 KiB budget", ["verify", "--zpk", zpk_path, "--pubkey", pubkey, "--cage-bytes", "16384"])
PY

echo "[5/5] Running full upstream cargo test regression suites (hardening + vuro_v15_codegen + vuroui_protocol)..."
cargo test --manifest-path "$REPO_ROOT/platform/hardening/Cargo.toml" --release --offline
cargo test --manifest-path "$REPO_ROOT/platform/vuro_v15_codegen/Cargo.toml" --release --offline
cargo test --manifest-path "$REPO_ROOT/platform/vuroui_protocol/Cargo.toml" --release --offline

echo "VUR-Z-015 GATE PASS: vuro-build-zpk live CLI + 112B VRB2/148B VEAT + <=12KiB SubpageCage + Wasm32-SIMD128 + 0-orphan + full regression GREEN."
