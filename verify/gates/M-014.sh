#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Oracle gate for top#M-014: v3.3 Truth Reset, Release Erratum, Ring-0/Ring-1 SPDX Policy,
# HitlSignedReceipt@0.3.0 Parity & Zero-Proprietary Firewall Audit.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ERRATUM_PATH="$REPO_ROOT/docs/RELEASE_ERRATUM_V14_V20.md"
POLICY_PATH="$REPO_ROOT/docs/open_seams/ring0_ring1_policy_v33.json"
WIT_PARITY_PATH="$REPO_ROOT/docs/open_seams/wit_v0_3_parity.json"
GATE_PATH="$REPO_ROOT/verify/gates/M-014.sh"
BUDGET_CAP=2200

export PATH="$HOME/.elan/bin:$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then
    PY3="$c"
    break
  fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 (with stdlib tomllib) required" >&2; exit 1; }

echo "=== [M-014] v3.3 Truth Reset, Ring-0/Ring-1 SPDX, WIT@0.3.0 & Firewall Gate ==="
echo "[INFO] Host: $(uname -s) $(uname -m) | Python: $PY3 ($("$PY3" --version 2>&1))"

for f in "$ERRATUM_PATH" "$POLICY_PATH" "$WIT_PARITY_PATH" "$GATE_PATH"; do
  [[ -s "$f" ]] || { echo "FAIL: missing or empty owned file: $f" >&2; exit 1; }
done
[[ -x "$GATE_PATH" ]] || { echo "FAIL: gate script is not executable: $GATE_PATH" >&2; exit 1; }

"$PY3" - "$REPO_ROOT" "$ERRATUM_PATH" "$POLICY_PATH" "$WIT_PARITY_PATH" "$GATE_PATH" "$BUDGET_CAP" <<'PY'
import base64
import hashlib
import hmac
import json
import pathlib
import re
import struct
import subprocess
import sys
import tomllib

repo = pathlib.Path(sys.argv[1]).resolve()
erratum_path = pathlib.Path(sys.argv[2]).resolve()
policy_path = pathlib.Path(sys.argv[3]).resolve()
wit_parity_path = pathlib.Path(sys.argv[4]).resolve()
gate_path = pathlib.Path(sys.argv[5]).resolve()
budget_cap = int(sys.argv[6])

owned_files = [erratum_path, policy_path, wit_parity_path, gate_path]

# ---------------------------------------------------------------------------
# 1. Empirical LOC budget gate (< 2200)
# ---------------------------------------------------------------------------
total_lines = 0
non_empty_lines = 0
per_file_loc = []
for fp in owned_files:
    lines = fp.read_text(encoding="utf-8").splitlines()
    ne = sum(1 for ln in lines if ln.strip())
    total_lines += len(lines)
    non_empty_lines += ne
    per_file_loc.append((fp.relative_to(repo).as_posix(), len(lines), ne))

assert 0 < total_lines < budget_cap, f"LOC budget exceeded: total_lines={total_lines} >= {budget_cap}"
assert 0 < non_empty_lines < budget_cap, f"non-empty LOC budget exceeded: {non_empty_lines} >= {budget_cap}"
print(f"[PASS 1/5] Owned LOC budget: total={total_lines}, non_empty={non_empty_lines} (< {budget_cap})")
for rel, tot, ne in per_file_loc:
    print(f"           - {rel}: {tot} lines ({ne} non-empty)")

# ---------------------------------------------------------------------------
# 2. Release Erratum & Quarantine Disk Reality Audit
# ---------------------------------------------------------------------------
erratum_text = erratum_path.read_text(encoding="utf-8")
policy = json.loads(policy_path.read_text(encoding="utf-8"))
assert policy["schema"] == "vuro.ring_spdx_policy.v3_3"
assert policy["blueprint_item"] == "top#M-014"

# Verify deprecated git tags still exist (no silent history rewriting) and match OIDs/commits
for tag_entry in policy["deprecated_git_tags"]:
    tag = tag_entry["tag"]
    tag_oid = subprocess.check_output(["git", "-C", str(repo), "rev-parse", tag], text=True).strip()
    commit_sha = subprocess.check_output(["git", "-C", str(repo), "rev-parse", f"{tag}^{{commit}}"], text=True).strip()
    assert tag_oid == tag_entry["tag_oid"], f"tag {tag} OID mismatch: {tag_oid} != {tag_entry['tag_oid']}"
    assert commit_sha == tag_entry["commit_sha"], f"tag {tag} commit mismatch: {commit_sha} != {tag_entry['commit_sha']}"
    assert tag in erratum_text and tag_oid in erratum_text and commit_sha in erratum_text, (
        f"erratum missing verified git provenance for {tag}"
    )

# Verify EVERY backticked repo file/dir path cited in RELEASE_ERRATUM_V14_V20.md exists on disk
cited_paths = sorted(set(re.findall(r"`((?:platform|targets|verify|docs|formal)/[A-Za-z0-9_./-]+)`", erratum_text)))
assert len(cited_paths) >= 20, f"expected >=20 cited paths in erratum, got {len(cited_paths)}"
planned_v33_dirs = {
    c["crate_dir"] for c in policy["crate_assignments"] if c["status"] == "v33_planned"
}
planned_v33_files = {"formal/V15Specs/VerifyIrV15.lean"}
verified_disk_paths = 0
for raw in cited_paths:
    rel = raw.rstrip("/")
    if rel in planned_v33_dirs or rel in planned_v33_files:
        continue
    full = repo / rel
    assert full.exists(), f"erratum cites non-existent path on disk: {raw}"
    verified_disk_paths += 1

# Verify all 9 quarantine entries Q-01..Q-09, exact line bounds, and live defect signatures
q_entries = policy["quarantine_registry"]
assert [q["id"] for q in q_entries] == [f"Q-0{i}" for i in range(1, 10)], "expected Q-01..Q-09"
q_file_checks = 0
for q in q_entries:
    assert q["id"] in erratum_text, f"erratum missing {q['id']}"
    for fspec in q["files"]:
        fp = repo / fspec["path"]
        assert fp.is_file(), f"quarantined file missing on disk: {fspec['path']}"
        assert fspec["path"] in erratum_text, f"erratum missing quarantined path: {fspec['path']}"
        nlines = len(fp.read_text(encoding="utf-8").splitlines())
        for tok in fspec["lines"].split(","):
            if "-" in tok:
                lo, hi = (int(x) for x in tok.split("-", 1))
                assert 1 <= lo <= hi <= nlines, f"{fspec['path']} range {tok} out of 1..={nlines}"
            else:
                ln = int(tok)
                assert 1 <= ln <= nlines, f"{fspec['path']} line {ln} out of 1..={nlines}"
        q_file_checks += 1

# Live defect spot checks across all 9 quarantined prototypes
assert "fn skip_until(" in (repo / "platform/vuro_v14_core/src/parser.rs").read_text("utf-8")
assert 'b"VMOD"' in (repo / "platform/vuro_pkg_vrb/src/debug_hmr.rs").read_text("utf-8")
apps12_txt = (repo / "targets/migrate/sovereign_graduation/src/apps_12.rs").read_text("utf-8")
assert apps12_txt.count("{ return seed; }") == 12, "expected 12 { return seed; } placeholders in apps_12.rs"
cases36_txt = (repo / "targets/migrate/showcase_36_oracle/src/cases.rs").read_text("utf-8")
assert cases36_txt.count("kernels::") == 36, "expected 36 Rust kernels:: bindings in showcase_36_oracle/src/cases.rs"
mjs_txt = (repo / "targets/migrate/vibe_adapt_studio/studio/playground.mjs").read_text("utf-8")
m_b64 = re.search(r'EMBEDDED_WASM_BASE64 = "([^"]+)"', mjs_txt)
assert m_b64 and len(base64.b64decode(m_b64.group(1))) == 120, "expected 120-byte stub Wasm in playground.mjs"
ptx_txt = (repo / "targets/parallel_gpu/shader_dogfood/src/emit_ptx.rs").read_text("utf-8")
assert "FusedStencilVSearch" in ptx_txt and "BlockPartialReduce" in ptx_txt
tv_txt = (repo / "platform/vuro_v12/src/tv_witness.rs").read_text("utf-8")
assert "DeforestationRow { x: 10, vx: 2, mass: 5 }" in tv_txt
tls_txt = (repo / "platform/async_net_tls/src/tls13_stream.rs").read_text("utf-8")
assert "HS_CERTIFICATE" not in tls_txt and "CertificateVerify" not in tls_txt
part_txt = (repo / "targets/migrate/hybrid_partitioner/src/partition.rs").read_text("utf-8")
assert "fn summarize_stmt_vuro(" in part_txt and '"// return <expr>"' in part_txt

print(
    f"[PASS 2/5] Erratum & Quarantine audit: 2 deprecated tags verified intact, "
    f"{verified_disk_paths} cited disk paths verified, 9/9 Q-01..Q-09 ({q_file_checks} files) confirmed live"
)

# ---------------------------------------------------------------------------
# 3. Ring-0 / Ring-1 Cargo.toml, Cargo.lock & SPDX License Scanner
# ---------------------------------------------------------------------------
ring0_def = policy["ring_definitions"]["ring0"]
ring1_def = policy["ring_definitions"]["ring1"]
allowed_ring0_spdx = set(ring0_def["allowed_spdx_licenses"])
allowed_ring1_spdx = set(ring1_def["allowed_spdx_licenses"])
forbidden_spdx = tuple(t.lower() for t in ring1_def["forbidden_spdx_tokens"])
legacy_inherited = set(ring0_def["legacy_inherited_root_license_crates"])
ring1_prefixes = tuple(policy["ring1_allowed_prefixes"])
assignment_by_dir = {c["crate_dir"]: c for c in policy["crate_assignments"]}

def validate_spdx(expr: str, allowed_set: set[str]) -> tuple[bool, str]:
    if not expr or not expr.strip():
        return False, "empty SPDX expression"
    low = expr.lower()
    for bad in forbidden_spdx:
        if bad in low:
            return False, f"forbidden SPDX token `{bad}` in `{expr}`"
    # Strip WITH exceptions (e.g. `Apache-2.0 WITH LLVM-exception`) after checking forbidden tokens
    cleaned = re.sub(r"\s+WITH\s+[A-Za-z0-9.-]+", "", expr.strip())
    # Validate OR / AND disjunctive/conjunctive clauses
    or_clauses = [c.strip(" ()") for c in re.split(r"\s+OR\s+", cleaned) if c.strip(" ()")]
    if not or_clauses:
        return False, f"unparseable SPDX `{expr}`"
    for clause in or_clauses:
        parts = [p.strip(" ()") for p in re.split(r"\s+AND\s+", clause) if p.strip(" ()")]
        if parts and all(p in allowed_set for p in parts):
            return True, "ok"
    return False, f"no allowed SPDX branch in `{expr}`"

def audit_cargo_toml_data(cdir: str, data: dict, ring: str) -> list[str]:
    errs = []
    pkg = data.get("package", {})
    lic = pkg.get("license")
    lic_file = pkg.get("license-file")
    allowed = allowed_ring0_spdx if ring == "ring0" else allowed_ring1_spdx
    if lic_file is not None and ring0_def.get("allow_root_license_file"):
        resolved_lf = (repo / cdir / str(lic_file)).resolve()
        if resolved_lf != (repo / "LICENSE").resolve():
            errs.append(f"{cdir}: license-file `{lic_file}` does not resolve to root LICENSE")
    elif lic is None:
        if cdir not in legacy_inherited:
            errs.append(f"{cdir}: missing [package].license or license-file (only legacy root-inherited allowlist permitted)")
    else:
        ok, why = validate_spdx(str(lic), allowed)
        if not ok:
            errs.append(f"{cdir}: {why}")
    for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        for dep_name, spec in data.get(sec, {}).items():
            is_local = isinstance(spec, dict) and "path" in spec and "version" not in spec and "git" not in spec
            if is_local:
                resolved = (repo / cdir / spec["path"]).resolve()
                if not resolved.is_relative_to(repo):
                    errs.append(f"{cdir}: [{sec}] {dep_name} local path escapes repo: {spec['path']}")
            elif ring == "ring0":
                errs.append(f"{cdir}: Ring-0 forbids external dep [{sec}] {dep_name}={spec}")
    return errs

# Verify root LICENSE matches policy root_license and includes Section 3 Compiler Output Exception
root_license_txt = (repo / "LICENSE").read_text(encoding="utf-8")
assert policy["root_license"] in root_license_txt, f"root LICENSE missing {policy['root_license']}"
assert policy["compiler_output_and_stdlib_exception"] in root_license_txt, "root LICENSE missing Section 3 Compiler Output Exception"
assert "SECTION 3. COMPILER OUTPUT" in root_license_txt, "root LICENSE missing Section 3 header"

# Negative self-tests proving the Ring-0 / SPDX scanner catches real violations
neg_toml_ring0_ext = {"package": {"name": "bad", "license": "Apache-2.0"}, "dependencies": {"serde": "1.0"}}
assert audit_cargo_toml_data("platform/frontend", neg_toml_ring0_ext, "ring0"), "scanner failed to reject Ring-0 external dep"
for bad_spdx in ("GPL-3.0-only", "AGPL-3.0-or-later", "LGPL-2.1-only", "MIT AND GPL-2.0-only", "MPL-2.0", "LicenseRef-Custom"):
    ok, _ = validate_spdx(bad_spdx, allowed_ring1_spdx)
    assert not ok, f"scanner failed to reject forbidden SPDX `{bad_spdx}`"
for good_spdx in ("Apache-2.0", "Apache-2.0 OR CC0-1.0", "MIT OR Apache-2.0", "BSD-3-Clause", "ISC", "Zlib", "Apache-2.0 WITH LLVM-exception"):
    ok, why = validate_spdx(good_spdx, allowed_ring1_spdx)
    assert ok, f"scanner falsely rejected valid SPDX `{good_spdx}`: {why}"

# Live scan of EVERY Cargo.toml and Cargo.lock in vuro (excluding target/)
cargo_tomls = sorted(p for p in repo.rglob("Cargo.toml") if "target" not in p.parts and ".git" not in p.parts)
cargo_locks = sorted(p for p in repo.rglob("Cargo.lock") if "target" not in p.parts and ".git" not in p.parts)
assert len(cargo_tomls) >= 45, f"expected >=45 Cargo.toml files, got {len(cargo_tomls)}"

ring0_count = 0
ring1_count = 0
scanner_errors = []
for ct in cargo_tomls:
    cdir = ct.parent.relative_to(repo).as_posix()
    data = tomllib.loads(ct.read_text(encoding="utf-8"))
    if "package" not in data:
        continue
    assigned = assignment_by_dir.get(cdir)
    if assigned is not None:
        ring = assigned["ring"]
        if assigned["package_name"] is not None:
            actual_pkg = data["package"].get("name")
            if actual_pkg != assigned["package_name"]:
                scanner_errors.append(f"{cdir}: package name mismatch {actual_pkg} != {assigned['package_name']}")
    else:
        if cdir.startswith("platform/"):
            scanner_errors.append(f"{cdir}: unregistered platform/ crate (must be declared in ring0_ring1_policy_v33.json)")
        ring = "ring1" if any(cdir == pfx or cdir.startswith(pfx + "/") for pfx in ring1_prefixes) else "ring0"
    if ring == "ring0":
        ring0_count += 1
    else:
        ring1_count += 1
    scanner_errors.extend(audit_cargo_toml_data(cdir, data, ring))

lock_ext_ring0 = 0
lock_forbidden_hits = 0
for cl in cargo_locks:
    cdir = cl.parent.relative_to(repo).as_posix()
    assigned = assignment_by_dir.get(cdir)
    ring = assigned["ring"] if assigned else ("ring1" if any(cdir == pfx or cdir.startswith(pfx + "/") for pfx in ring1_prefixes) else "ring0")
    raw_lock = cl.read_text(encoding="utf-8")
    ldata = tomllib.loads(raw_lock)
    for pkg in ldata.get("package", []):
        if "source" in pkg:
            if ring == "ring0":
                lock_ext_ring0 += 1
                scanner_errors.append(f"{cdir}/Cargo.lock: Ring-0 external package {pkg.get('name')} ({pkg.get('source')})")
        if "license" in pkg:
            ok, why = validate_spdx(str(pkg["license"]), allowed_ring1_spdx)
            if not ok:
                lock_forbidden_hits += 1
                scanner_errors.append(f"{cdir}/Cargo.lock: {pkg.get('name')} {why}")

assert not scanner_errors, "Ring-0/Ring-1 SPDX scanner failed:\n  " + "\n  ".join(scanner_errors)
print(
    f"[PASS 3/5] Ring-0/Ring-1 SPDX audit: {len(cargo_tomls)} Cargo.toml ({ring0_count} Ring-0, {ring1_count} Ring-1), "
    f"{len(cargo_locks)} Cargo.lock, 0 Ring-0 external deps, 0 GPL/AGPL/LGPL, 7/7 negative self-tests PASS"
)

# ---------------------------------------------------------------------------
# 4. Canonical HitlSignedReceipt@0.3.0 WIT Parity & Cryptographic Vector Gate
# ---------------------------------------------------------------------------
wit_doc = json.loads(wit_parity_path.read_text(encoding="utf-8"))
assert wit_doc["schema"] == "vuro.hitl_wit_v0_3_parity.v1"

v03_spec = wit_doc["canonical_spec"]
v03_path = repo / v03_spec["path"]
assert v03_path.is_file(), f"missing WIT@0.3.0: {v03_path}"
v03_bytes = v03_path.read_bytes()
v03_sha = hashlib.sha256(v03_bytes).hexdigest()
assert v03_sha == "61b4f4d5e209b29bf249125c1d102a93c7142761a78016845a3b3a5ed4d748e9", f"WIT@0.3.0 SHA mismatch: {v03_sha}"
assert v03_sha == v03_spec["sha256"] and len(v03_bytes) == v03_spec["byte_len"]
v03_txt = v03_bytes.decode("utf-8")
for required_tok in (
    "package vuro:hitl-signed-receipt@0.3.0;",
    "enum signature-alg",
    "ed25519,",
    "es256-se,",
    '"vuro.hitl.receipt.v3\\0"',
    "symmetric_mac_allowed = false",
    "malleable-high-s-signature,",
):
    assert required_tok in v03_txt, f"WIT@0.3.0 missing token `{required_tok}`"

# Frozen @0.2.0 and @0.1.0 coexistence verification
for ver_key in ("v0_2", "v0_1"):
    co = wit_doc["frozen_coexistence"][ver_key]
    p = repo / co["path"]
    assert p.is_file(), f"missing frozen {ver_key} WIT: {p}"
    b = p.read_bytes()
    assert hashlib.sha256(b).hexdigest() == co["sha256"], f"frozen {ver_key} WIT SHA drifted"
    assert len(b) == co["byte_len"], f"frozen {ver_key} WIT length drifted"
    assert f"package {co['package']};" in b.decode("utf-8")

wc = wit_doc["wire_contract"]
assert wc["symmetric_mac_allowed"] is False
domain_v3 = bytes.fromhex(wc["domain_tag_hex"])
assert domain_v3 == b"vuro.hitl.receipt.v3\0" and len(domain_v3) == 21
assert wc["domain_tag_hex"] != wit_doc["frozen_coexistence"]["v0_2"]["domain_tag_hex"]

# Pure-Python RFC 8032 Ed25519 + NIST P-256 ECDSA-SHA256 low-S verifiers (zero external deps)
ED_P = 2**255 - 19
ED_L = 2**252 + 27742317777372353535851937790883648493
ED_D = (-121665 * pow(121666, ED_P - 2, ED_P)) % ED_P
ED_I = pow(2, (ED_P - 1) // 4, ED_P)

def ed_recover_x(y: int, sign: int):
    x2 = (y * y - 1) * pow(ED_D * y * y + 1, ED_P - 2, ED_P) % ED_P
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (ED_P + 3) // 8, ED_P)
    if (x * x - x2) % ED_P != 0:
        x = (x * ED_I) % ED_P
    if (x * x - x2) % ED_P != 0:
        return None
    return (ED_P - x) if (x & 1) != sign else x

ED_GY = (4 * pow(5, ED_P - 2, ED_P)) % ED_P
ED_GX = ed_recover_x(ED_GY, 0)
ED_G = (ED_GX, ED_GY, 1, (ED_GX * ED_GY) % ED_P)

def ed_add(P, Q):
    X1, Y1, Z1, T1 = P
    X2, Y2, Z2, T2 = Q
    A, B = ((Y1 - X1) * (Y2 - X2)) % ED_P, ((Y1 + X1) * (Y2 + X2)) % ED_P
    C, D = (2 * T1 * T2 * ED_D) % ED_P, (2 * Z1 * Z2) % ED_P
    E, F, G, H = (B - A) % ED_P, (D - C) % ED_P, (D + C) % ED_P, (B + A) % ED_P
    return ((E * F) % ED_P, (G * H) % ED_P, (F * G) % ED_P, (E * H) % ED_P)

def ed_mul(P, s: int):
    Q = (0, 1, 1, 0)
    while s > 0:
        if s & 1: Q = ed_add(Q, P)
        P = ed_add(P, P)
        s >>= 1
    return Q

def ed_encode(P) -> bytes:
    X, Y, Z, _ = P
    zi = pow(Z, ED_P - 2, ED_P)
    b = bytearray(((Y * zi) % ED_P).to_bytes(32, "little"))
    b[31] |= (((X * zi) % ED_P) & 1) << 7
    return bytes(b)

def ed_decode(b: bytes):
    if len(b) != 32: return None
    y = int.from_bytes(b, "little") & ((1 << 255) - 1)
    if y >= ED_P: return None
    x = ed_recover_x(y, (b[31] >> 7) & 1)
    return None if x is None else (x, y, 1, (x * y) % ED_P)

def ed_verify(pk: bytes, msg: bytes, sig: bytes) -> bool:
    if len(pk) != 32 or len(sig) != 64: return False
    A, R = ed_decode(pk), ed_decode(sig[:32])
    S = int.from_bytes(sig[32:], "little")
    if A is None or R is None or S >= ED_L: return False
    k = int.from_bytes(hashlib.sha512(sig[:32] + pk + msg).digest(), "little") % ED_L
    return ed_encode(ed_mul(ED_G, S)) == ed_encode(ed_add(R, ed_mul(A, k)))

P256_P = 0xffffffff00000001000000000000000000000000ffffffffffffffffffffffff
P256_A = P256_P - 3
P256_B = 0x5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b
P256_N = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551
P256_HALF_N = P256_N // 2
P256_G = (
    0x6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296,
    0x4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5,
)

def p256_add(P, Q):
    if P is None: return Q
    if Q is None: return P
    x1, y1 = P
    x2, y2 = Q
    if x1 == x2:
        if (y1 + y2) % P256_P == 0: return None
        lam = (3 * x1 * x1 + P256_A) * pow(2 * y1, P256_P - 2, P256_P) % P256_P
    else:
        lam = (y2 - y1) * pow(x2 - x1, P256_P - 2, P256_P) % P256_P
    x3 = (lam * lam - x1 - x2) % P256_P
    return (x3, (lam * (x1 - x3) - y1) % P256_P)

def p256_mul(P, k: int):
    R = None
    while k > 0:
        if k & 1: R = p256_add(R, P)
        P = p256_add(P, P)
        k >>= 1
    return R

def p256_verify_raw(pk: bytes, msg: bytes, sig: bytes) -> tuple[bool, bool]:
    if len(pk) != 65 or pk[0] != 4 or len(sig) != 64: return False, False
    qx, qy = int.from_bytes(pk[1:33], "big"), int.from_bytes(pk[33:65], "big")
    if (qy * qy - (qx * qx * qx + P256_A * qx + P256_B)) % P256_P != 0: return False, False
    r, s = int.from_bytes(sig[:32], "big"), int.from_bytes(sig[32:], "big")
    if not (1 <= r < P256_N and 1 <= s < P256_N): return False, False
    z = int.from_bytes(hashlib.sha256(msg).digest(), "big")
    w = pow(s, P256_N - 2, P256_N)
    pt = p256_add(p256_mul(P256_G, (z * w) % P256_N), p256_mul((qx, qy), (r * w) % P256_N))
    return (pt is not None and (pt[0] % P256_N) == r), (s <= P256_HALF_N)

def build_v3_preimage(v: dict) -> bytes:
    def pb(b: bytes) -> bytes: return struct.pack("<I", len(b)) + b
    prop = v["proposal"]
    p_sha = bytes.fromhex(prop["payload_sha256_hex"])
    assert hashlib.sha256(prop["payload_ascii"].encode("utf-8")).digest() == p_sha, f"payload sha mismatch in {v['id']}"
    return (
        domain_v3
        + bytes([v["alg_ordinal"]])
        + pb(prop["proposal_id"].encode("utf-8"))
        + pb(prop["capability_scope"].encode("utf-8"))
        + pb(prop["action_summary"].encode("utf-8"))
        + bytes([wc["risk_tier_ordinals"][prop["risk"]]])
        + pb(p_sha)
        + struct.pack("<QQ", prop["issued_at_ms"], prop["expires_at_ms"])
        + bytes([wc["authenticator_ordinals"][v["authenticator"]]])
        + pb(bytes.fromhex(v["signer_pubkey_hex"]))
        + pb(bytes.fromhex(v["nonce_hex"]))
        + struct.pack("<Q", v["signed_at_ms"])
    )

def eval_v3_vector(v: dict) -> tuple[str, str | None]:
    pre = build_v3_preimage(v)
    assert pre.hex() == v["preimage_hex"], f"preimage mismatch in {v['id']}"
    pk = bytes.fromhex(v["signer_pubkey_hex"])
    sig = bytes.fromhex(v["signature_hex"])
    alg_ord = v["alg_ordinal"]
    if alg_ord not in (0, 1):
        # Confirm forged symmetric MAC vector actually carries a genuine HMAC-SHA256 tag before rejecting it
        if v.get("symmetric_mac_rejected"):
            assert hmac.new(pk, pre, hashlib.sha256).digest() == sig, "forged HMAC vector tag mismatch"
        return "err", "unsupported-algorithm"
    if alg_ord == 0:
        if not ed_verify(pk, pre, sig):
            return "err", "invalid-signature"
    else:
        raw_ok, is_low_s = p256_verify_raw(pk, pre, sig)
        if not raw_ok:
            return "err", "invalid-signature"
        if not is_low_s:
            return "err", "malleable-high-s-signature"
    if v["verify_now_ms"] > v["proposal"]["expires_at_ms"]:
        return "err", "expired-receipt"
    return "ok", None

vectors = wit_doc["test_vectors"]
assert len(vectors) >= 8, f"expected >=8 HITL@0.3.0 vectors, got {len(vectors)}"
categories_seen = set()
for v in vectors:
    res, err = eval_v3_vector(v)
    assert res == v["expected_result"] and err == v["expected_error"], (
        f"vector {v['id']} got ({res}, {err}), expected ({v['expected_result']}, {v['expected_error']})"
    )
    categories_seen.add(v["category"])
for req_cat in ("valid", "negative_1byte_tampered", "negative_malleable_high_s", "negative_expired", "negative_symmetric_mac_rejected"):
    assert req_cat in categories_seen, f"missing required vector category `{req_cat}`"

print(
    f"[PASS 4/5] WIT@0.3.0 parity & crypto vectors: SHA-256 {v03_sha[:16]}... exact, "
    f"frozen @0.2.0 & @0.1.0 intact, {len(vectors)}/{len(vectors)} live Ed25519 + P-256 low-S vectors verified"
)

# ---------------------------------------------------------------------------
# 5. Automated 11-Token + Word-Bounded Short-Token Zero-Proprietary Firewall
# ---------------------------------------------------------------------------
# Strictly hex-encoded so zero proprietary strings appear anywhere in this public Apache-2.0 repo.
FORBIDDEN_11_HEX = (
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
WORD_BOUNDED_HEX = ("766d6174",)
assert len(FORBIDDEN_11_HEX) == policy["zero_proprietary_firewall"]["forbidden_exact_token_count"]
assert len(WORD_BOUNDED_HEX) == policy["zero_proprietary_firewall"]["forbidden_word_bounded_short_token_count"]

fw_parts = [re.escape(bytes.fromhex(h).decode("ascii")) for h in FORBIDDEN_11_HEX]
fw_parts.extend(r"\b" + re.escape(bytes.fromhex(h).decode("ascii")) + r"\b" for h in WORD_BOUNDED_HEX)
fw_regex = re.compile("|".join(fw_parts), re.IGNORECASE)

# Negative self-test proving firewall catches all 11 + 1 word-bounded tokens without false positives
for h in FORBIDDEN_11_HEX:
    sample = f"prefix {bytes.fromhex(h).decode('ascii')} suffix"
    assert fw_regex.search(sample) is not None, f"firewall failed self-test on hex token {h[:12]}"
wb_tok = bytes.fromhex(WORD_BOUNDED_HEX[0]).decode("ascii")
assert fw_regex.search(f"standalone {wb_tok} token") is not None, "firewall failed word-bounded self-test"
assert fw_regex.search(f"benign {wb_tok}rix and co{wb_tok}2") is None, "firewall false-positived on substring"

IGNORE_DIRS = frozenset({"target", ".git", ".lake", "node_modules", "__pycache__", "dist", "build", ".cargo"})
BINARY_EXTS = frozenset({
    ".a", ".so", ".dylib", ".dll", ".lib", ".o", ".obj", ".rlib", ".rmeta", ".wasm", ".vrb",
    ".bin", ".png", ".jpg", ".jpeg", ".gif", ".ico", ".pdf", ".zip", ".tar", ".gz", ".xz",
    ".zst", ".exe", ".node", ".olean", ".ilean", ".trace", ".pdb",
})

scan_targets = [repo / p for p in policy["zero_proprietary_firewall"]["scan_roots"] if (repo / p).exists()] + [gate_path]
# Practical hygiene: forbid hardcoded local user home paths (/Users/<name>/ or /home/<name>/)
host_path_re = re.compile(r"(?:/Users/[A-Za-z0-9._-]+/|/home/[A-Za-z0-9._-]+/)")
assert host_path_re.search("VURO_ROOT=/Users/alice/GitHub/vuro") is not None, "host path regex self-test failed"
host_path_hits = []
scanned_files = 0
fw_hits = []
seen = set()
for root in scan_targets:
    candidates = [root] if root.is_file() else [
        f for f in sorted(root.rglob("*"))
        if f.is_file() and not (set(f.parts) & IGNORE_DIRS) and f.suffix.lower() not in BINARY_EXTS
    ]
    for fp in candidates:
        rp = fp.resolve()
        if rp in seen:
            continue
        seen.add(rp)
        try:
            txt = fp.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
        scanned_files += 1
        m = fw_regex.search(txt)
        if m:
            line_no = txt.count("\n", 0, m.start()) + 1
            fw_hits.append(f"{fp.relative_to(repo).as_posix()}:{line_no}")
        if rp != gate_path.resolve() and not ("receipt" in fp.name and fp.suffix == ".json"):
            hm = host_path_re.search(txt)
            if hm:
                line_no = txt.count("\n", 0, hm.start()) + 1
                host_path_hits.append(f"{fp.relative_to(repo).as_posix()}:{line_no} ({hm.group(0)})")

assert not fw_hits, f"ZERO-PROPRIETARY FIREWALL VIOLATION ({len(fw_hits)} hits): " + ", ".join(fw_hits[:10])
assert not host_path_hits, f"HARDCODED HOST USER PATH VIOLATION ({len(host_path_hits)} hits): " + ", ".join(host_path_hits[:10])
print(
    f"[PASS 5/5] Zero-proprietary & host-path hygiene firewall: 11+1 + host-path self-tests PASS, "
    f"{scanned_files} files scanned -> 0 proprietary hits, 0 local user path leaks"
)
print("=== [M-014] ALL 5 GATES PASSED (EXIT 0) ===")
PY
