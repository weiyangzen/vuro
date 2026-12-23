#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# V2-PM-03 — vuro audit SBOM Exporter, Signed Advisory Checker & 25 Official Seed Packages E2E Gate
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CRATE_DIR="$REPO_ROOT/targets/vuro_pm/audit_sbom_seeds"
CLI_DIR="$REPO_ROOT/targets/vuro_pm/cli_resolver_lockfile"
SERVER_DIR="$REPO_ROOT/targets/vuro_pm/registry_server"
GATE_PATH="$REPO_ROOT/verify/gates/V2-PM-03.sh"

export PATH="$HOME/.cargo/bin:$HOME/.nvm/versions/node/v22.14.0/bin:/opt/homebrew/bin:$PATH"
if [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" && -d "$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin" ]]; then
  export PATH="$HOME/.rustup/toolchains/stable-aarch64-apple-darwin/bin:$PATH"
  export RUSTUP_TOOLCHAIN=stable-aarch64-apple-darwin
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
export CARGO_TERM_COLOR=never

PY3=""
for c in /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11 /usr/local/bin/python3.12 /usr/local/bin/python3.11 "$(command -v python3 || true)"; do
  if [[ -n "$c" && -x "$c" ]] && "$c" -c "import tomllib" 2>/dev/null; then PY3="$c"; break; fi
done
[[ -n "$PY3" ]] || { echo "FAIL: python >= 3.11 with tomllib required" >&2; exit 1; }

TMP_DIR="$(mktemp -d)"
SERVER_PID=""
cleanup() {
  if [[ -n "$SERVER_PID" ]]; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

echo "=== [V2-PM-03] vuro audit SBOM Exporter & 25 Verified Official vuro.pm Seed Packages Gate ==="

# 1. File inventory (all 25 seeds), SPDX, zero host paths, zero GPL/AGPL deps & LOC < 4600
"$PY3" - "$CRATE_DIR" "$GATE_PATH" <<'PY'
import json, pathlib, re, subprocess, sys

crate_dir = pathlib.Path(sys.argv[1])
gate_path = pathlib.Path(sys.argv[2])

expected_seeds = [
    "vuro-json", "vuro-http", "vuro-sql", "vuro-crypto", "vuro-regex",
    "vuro-csv", "vuro-toml", "vuro-simd-math", "vuro-utf8", "vuro-bytes",
    "vuro-time", "vuro-uuid", "vuro-base64", "vuro-hex", "vuro-url",
    "vuro-tar", "vuro-crc32", "vuro-blake3", "vuro-ed25519", "vuro-cli-args",
    "vuro-log", "vuro-test", "vuro-bench", "vuro-matrix", "vuro-det-rng",
]
assert len(expected_seeds) == 25 and len(set(expected_seeds)) == 25

required = [
    crate_dir / "Cargo.toml",
    crate_dir / "src/lib.rs",
    crate_dir / "src/main.rs",
    crate_dir / "src/sbom.rs",
    crate_dir / "src/advisory.rs",
    crate_dir / "src/capability_graph.rs",
    crate_dir / "src/seed_verifier.rs",
    crate_dir / "tests/audit_sbom_seeds_tests.rs",
    gate_path,
]
for seed in expected_seeds:
    required.append(crate_dir / "seeds" / seed / "vuro.toml")
    required.append(crate_dir / "seeds" / seed / "src/lib.vuro")

for req in required:
    assert req.is_file() and req.stat().st_size > 0, f"missing or empty: {req}"

owned = [
    p for p in sorted(crate_dir.rglob("*"))
    if p.is_file() and "target" not in p.parts and p.name != "Cargo.lock"
] + [gate_path]

host_path_re = re.compile(r"/Users/|/home/[a-zA-Z0-9_.-]+/|C:\\\\Users\\\\")
total_loc, non_empty = 0, 0
for fp in owned:
    txt = fp.read_text(encoding="utf-8")
    lines = txt.splitlines()
    total_loc += len(lines)
    non_empty += sum(1 for l in lines if l.strip())
    if fp.suffix == ".rs":
        assert "SPDX-License-Identifier:" in lines[0], f"missing SPDX in {fp}"
    for lineno, line in enumerate(lines, 1):
        if "host_path_re" in line:
            continue
        assert not host_path_re.search(line), f"hardcoded host path in {fp}:{lineno}"

assert total_loc < 4600, f"V2-PM-03 LOC budget exceeded: {total_loc} >= 4600"

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--manifest-path", str(crate_dir / "Cargo.toml")],
    text=True,
))
for pkg in meta["packages"]:
    lic = (pkg.get("license") or "").upper()
    assert "GPL" not in lic and "AGPL" not in lic, f"forbidden license {lic} in {pkg['name']}"

print(f"[PASS 1/5] Inventory (25 seeds), SPDX, 0 GPL/AGPL deps, 0 host paths & LOC={total_loc} total / {non_empty} non-empty (< 4600)")
PY

# 2. Zero-warning release build & full test suite
RUSTFLAGS="-D warnings" cargo test --manifest-path "$CRATE_DIR/Cargo.toml" --release -- --nocapture
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --release --bin vuro-audit
RUSTFLAGS="-D warnings" cargo build --manifest-path "$CLI_DIR/Cargo.toml" --release --bin vuro-pm
RUSTFLAGS="-D warnings" cargo build --manifest-path "$SERVER_DIR/Cargo.toml" --release --bin vuro-pm-server
echo "[PASS 2/5] Zero-warning release build & integration tests passed"

VURO_AUDIT="$CARGO_TARGET_DIR/release/vuro-audit"
VURO_PM="$CARGO_TARGET_DIR/release/vuro-pm"
VURO_SRV="$CARGO_TARGET_DIR/release/vuro-pm-server"

# 3. Verify all 25 seed packages across RefEval, Wasm32 (Node 22), and Native C11 AOT (-O3)
SEEDS_JSON="$("$VURO_AUDIT" verify-seeds --seeds-dir "$CRATE_DIR/seeds" --native-exec)"
"$PY3" - "$SEEDS_JSON" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d["status"] == "ok" and d["total_seeds"] == 25 and d["passed_seeds"] == 25
assert d["wasm_verified"] == 25 and d["native_aot_verified"] == 25
print(f"[PASS 3/5] All 25 seed packages verified with 3-way parity (RefEval == Wasm32 == Native C11 AOT)")
PY

# 4. Live 25-package E2E pipeline: vuro publish -> vuro add -> vuro install --locked -> vuro audit --sbom
PORT_FILE="$TMP_DIR/port.json"
"$VURO_SRV" --data-dir "$TMP_DIR/reg" --bind 127.0.0.1:0 --origin vuro.pm --port-file "$PORT_FILE" > "$TMP_DIR/srv.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 1 100); do [[ -s "$PORT_FILE" ]] && break; sleep 0.05; done
REG_URL="$("$PY3" -c "import json,sys; print(json.load(open(sys.argv[1]))['url'])" "$PORT_FILE")"
REG_PK="$("$PY3" -c "import json,sys; print(json.load(open(sys.argv[1]))['registry_pubkey'])" "$PORT_FILE")"

OFFICIAL_SEED_HEX="7777777777777777777777777777777777777777777777777777777777777777"
ADV_SEED_HEX="8888888888888888888888888888888888888888888888888888888888888888"

PUBLISH_LOG="$TMP_DIR/published.ndjson"
: > "$PUBLISH_LOG"
for pkg in \
  vuro-bytes vuro-simd-math vuro-time vuro-det-rng \
  vuro-utf8 vuro-base64 vuro-hex vuro-crc32 vuro-blake3 vuro-ed25519 \
  vuro-matrix vuro-log vuro-bench \
  vuro-json vuro-sql vuro-regex vuro-csv vuro-toml vuro-url vuro-tar vuro-cli-args \
  vuro-uuid vuro-crypto vuro-test vuro-http; do
  "$VURO_PM" publish "$CRATE_DIR/seeds/$pkg" --registry "$REG_URL" --key-hex "$OFFICIAL_SEED_HEX" >> "$PUBLISH_LOG"
done

APP_DIR="$TMP_DIR/consumer_app"
mkdir -p "$APP_DIR/src"
cat > "$APP_DIR/vuro.toml" <<'EOF'
[package]
name = "vuro-official-ecosystem-check"
version = "2.0.0"
edition = "2026"
license = "Apache-2.0 WITH LLVM-exception"
entry = "src/main.vuro"
effects = ["net", "io", "fs_read", "clock", "env"]
EOF
cat > "$APP_DIR/src/main.vuro" <<'EOF'
module vuro_official_ecosystem_check::main;
fn ok() -> i32 effect(pure) { return 25; }
EOF

for root_dep in \
  vuro-json vuro-http vuro-sql vuro-crypto vuro-regex vuro-csv vuro-toml \
  vuro-uuid vuro-base64 vuro-tar vuro-cli-args vuro-test vuro-bench vuro-matrix; do
  "$VURO_PM" add "${root_dep}@^2.0.0" --project "$APP_DIR" --registry "$REG_URL" > /dev/null
done

INST_JSON="$("$VURO_PM" install --locked --project "$APP_DIR" --registry "$REG_URL" --registry-pubkey "$REG_PK")"
echo "[INFO] 25-pkg install --locked: $INST_JSON"

# Sign clean advisory feed & run vuro-audit twice to prove SBOM byte-reproducibility
cat > "$TMP_DIR/raw_adv.json" <<'EOF'
{
  "feed_version": 2,
  "issuer": "security@vuro.pm",
  "generated_at": "2026-12-23T00:00:00Z",
  "advisories": [
    {
      "id": "VUROSA-2026-0001",
      "package": "vuro-http",
      "affected_range": "<2.0.0",
      "severity": "HIGH",
      "title": "Legacy HTTP/1 header smuggling",
      "cve": "CVE-2026-00001",
      "patched_versions": ">=2.0.0"
    }
  ]
}
EOF
ADV_META="$("$VURO_AUDIT" sign-advisories --in "$TMP_DIR/raw_adv.json" --key-hex "$ADV_SEED_HEX" --out "$TMP_DIR/signed_adv.json")"
ADV_PK="$("$PY3" -c "import json,sys; print(json.loads(sys.argv[1])['authority_pubkey'])" "$ADV_META")"

AUDIT1="$("$VURO_AUDIT" audit \
  --lockfile "$APP_DIR/vuro.lock" \
  --advisories "$TMP_DIR/signed_adv.json" \
  --advisory-pubkey "$ADV_PK" \
  --sbom-cyclonedx "$TMP_DIR/sbom1.cdx.json" \
  --sbom-spdx "$TMP_DIR/sbom1.spdx.json" \
  --cap-graph "$TMP_DIR/caps1.json" \
  --fail-on-advisory)"

"$VURO_AUDIT" audit \
  --lockfile "$APP_DIR/vuro.lock" \
  --advisories "$TMP_DIR/signed_adv.json" \
  --advisory-pubkey "$ADV_PK" \
  --sbom-cyclonedx "$TMP_DIR/sbom2.cdx.json" \
  --sbom-spdx "$TMP_DIR/sbom2.spdx.json" \
  --cap-graph "$TMP_DIR/caps2.json" \
  --fail-on-advisory > /dev/null

cmp -s "$TMP_DIR/sbom1.cdx.json" "$TMP_DIR/sbom2.cdx.json" || { echo "FAIL: CycloneDX 1.5 SBOM not byte-reproducible" >&2; exit 1; }
cmp -s "$TMP_DIR/sbom1.spdx.json" "$TMP_DIR/sbom2.spdx.json" || { echo "FAIL: SPDX 2.3 SBOM not byte-reproducible" >&2; exit 1; }
cmp -s "$TMP_DIR/caps1.json" "$TMP_DIR/caps2.json" || { echo "FAIL: capability graph not byte-reproducible" >&2; exit 1; }

# Tampered advisory feed MUST be rejected fail-closed
"$PY3" - "$TMP_DIR/signed_adv.json" "$TMP_DIR/forged_adv.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["advisories"][0]["severity"] = "LOW"
json.dump(d, open(sys.argv[2], "w"))
PY
if "$VURO_AUDIT" audit --lockfile "$APP_DIR/vuro.lock" --advisories "$TMP_DIR/forged_adv.json" --advisory-pubkey "$ADV_PK" >/dev/null 2>&1; then
  echo "FAIL: forged advisory feed was accepted!" >&2; exit 1
fi
echo "[PASS 4/5] Live 25-package E2E publish -> add -> install --locked -> audit + reproducible CycloneDX 1.5 & SPDX 2.3 verified"

# 5. Emit verified clean JSON manifest of all 25 signed packages + BLAKE3 hashes
MANIFEST_OUT="$CARGO_TARGET_DIR/v2_pm_03_seed_manifest.json"
"$PY3" - "$PUBLISH_LOG" "$INST_JSON" "$AUDIT1" "$TMP_DIR/sbom1.cdx.json" "$TMP_DIR/sbom1.spdx.json" "$MANIFEST_OUT" <<'PY'
import json, pathlib, sys

published = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
inst = json.loads(sys.argv[2])
audit = json.loads(sys.argv[3])
cdx = json.load(open(sys.argv[4]))
spdx = json.load(open(sys.argv[5]))
out_path = pathlib.Path(sys.argv[6])

assert len(published) == 25
assert inst["packages_installed"] == 25 and inst["merkle_proofs_verified"] == 25 and inst["subprocess_spawns"] == 0
assert audit["status"] == "pass" and audit["verified_signed_packages"] == 25
assert audit["unsigned_artifacts"] == 0 and audit["unverified_artifacts"] == 0
assert audit["advisory_feed_verified"] is True and len(audit["matched_advisories"]) == 0
assert cdx["bomFormat"] == "CycloneDX" and cdx["specVersion"] == "1.5" and len(cdx["components"]) == 25
assert spdx["spdxVersion"] == "SPDX-2.3" and len(spdx["packages"]) == 26

manifest = {
    "schema": "vuro.pm.seed_manifest.v2",
    "total_packages": len(published),
    "unsigned_artifacts": audit["unsigned_artifacts"],
    "unverified_artifacts": audit["unverified_artifacts"],
    "lockfile_blake3": audit["lockfile_blake3"],
    "sbom_formats": ["CycloneDX-1.5", "SPDX-2.3"],
    "packages": sorted(
        [
            {
                "name": p["name"],
                "version": p["version"],
                "blake3": p["blake3"],
                "sha256": p["sha256"],
                "publisher_pubkey": p["publisher_pubkey"],
                "signature": p["signature"],
                "effects": p["effects"],
                "merkle_leaf_index": p["leaf_index"],
            }
            for p in published
        ],
        key=lambda x: x["name"],
    ),
}
out_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
print(f"[PASS 5/5] Emitted clean 25-package signed manifest to {out_path.name} (25 signed, 0 unsigned, 0 unverified)")
PY

echo "=== [V2-PM-03] GATE PASSED (EXIT 0) ==="
