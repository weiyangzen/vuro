#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Automated Anti-Gaming Receipt Linter for Hero 1 (MIG-012).

Rejects benchmark receipts that violate bit-exact CRC32 parity, sample size (N >= 15),
ABBA/BAAB interleaving, P95 / 95% CI statistics, browser compiler (<1.5 MiB gz, >20 KiB raw)
or user kernel (<=10 KB) size budgets, absent-toolchain honesty, upfront 'Where Vuro Loses'
disclosure, or Rust-as-Vuro / host-extern cheating.
"""

import copy
import json
import pathlib
import re
import sys

HERO_DIR = pathlib.Path(__file__).resolve().parent.parent


def lint_receipt(
    receipt: dict,
    vuro_src_text: str,
    where_loses_text: str,
    index_html_text: str,
) -> list[str]:
    errors: list[str] = []

    def check(cond: bool, msg: str) -> None:
        if not cond:
            errors.append(msg)

    # 1. Schema & methodology (ABBA/BAAB, N >= 15)
    check(receipt.get("schema_version") == "hero1_mig012_v33", "invalid schema_version")
    meth = receipt.get("methodology", {})
    check(
        "ABBA" in str(meth.get("interleaving", "")) and "BAAB" in str(meth.get("interleaving", "")),
        f"methodology.interleaving must specify ABBA/BAAB, got {meth.get('interleaving')!r}",
    )
    n_iters = meth.get("timed_iterations", 0)
    check(isinstance(n_iters, int) and n_iters >= 15, f"timed_iterations must be >= 15, got {n_iters}")
    seq = str(meth.get("schedule_sequence", ""))
    check("AB" in seq and "BA" in seq, "schedule_sequence must show alternating AB/BA rounds")

    # 2. Browser compiler & user kernel size gates (no stub compiler, no bloated kernel)
    bc = receipt.get("browser_compiler", {})
    raw_b = bc.get("raw_bytes", 0)
    gz_b = bc.get("gzip9_bytes", 0)
    check(isinstance(raw_b, int) and raw_b > 20 * 1024, f"stub browser compiler rejected: raw_bytes={raw_b} <= 20480")
    check(isinstance(gz_b, int) and 0 < gz_b < 1536 * 1024, f"browser compiler gzip9 exceeded 1.5 MiB: {gz_b}")
    check(bc.get("cli_and_browser_wasm_identical") is True, "CLI and browser compiler .wasm outputs must match")
    check(bc.get("user_wasm_imports") == 0, f"user kernel must have 0 Wasm imports (no host-fn cheating), got {bc.get('user_wasm_imports')}")
    check(isinstance(bc.get("compile_wasm_ms"), (int, float)) and bc["compile_wasm_ms"] > 0, "missing browser compile_wasm_ms")
    check(isinstance(bc.get("compile_wgsl_ms"), (int, float)) and bc["compile_wgsl_ms"] > 0, "missing browser compile_wgsl_ms")

    # 3. Rust-as-Vuro / host-extern anti-cheating inspection of `.vuro` source
    cheat_patterns = [
        (r'\bextern\s+"[^"]+"\s+fn\b', "extern host fn cheat in .vuro kernel"),
        (r'\bextern\s+fn\b', "extern fn cheat in .vuro kernel"),
        (r'\bnative_fn\b', "native_fn cheat in .vuro kernel"),
        (r'#\[no_mangle\]', "Rust #[no_mangle] pasted as Vuro source"),
        (r'\bunsafe\s*\{', "Rust unsafe block in Vuro source"),
    ]
    for pat, label in cheat_patterns:
        check(re.search(pat, vuro_src_text) is None, f"Rust-as-Vuro / FFI cheat detected: {label}")
    check("@shader(workgroup = 64)" in vuro_src_text, "canonical .vuro kernel must contain @shader(workgroup = 64)")
    check("Table<Particle>" in vuro_src_text, "canonical .vuro kernel must use Auto-SoA Table<Particle>")

    # 4. Bit-exact CRC32 parity across ALL measured implementations + raw Float32 columns + RefEval smoke
    parity = receipt.get("parity", {})
    golden = parity.get("golden_crc32_hex")
    check(isinstance(golden, str) and bool(re.fullmatch(r"0x[0-9a-f]{8}", golden)), f"invalid golden_crc32_hex: {golden!r}")
    check(parity.get("all_backends_bit_exact") is True, "parity.all_backends_bit_exact must be true")

    checked = parity.get("checked_backends", {})
    for req_b in ("vuro_native_c11_o3", "vuro_wasm_node", "vuro_wasm_browser_compiler", "rust_nostd_wasm_node", "typedarray_soa_node"):
        check(req_b in checked, f"missing parity backend: {req_b}")
        if req_b in checked:
            check(checked[req_b] == golden, f"CRC32 mismatch for {req_b}: {checked[req_b]} != {golden}")
    for bname, crc in checked.items():
        check(crc == golden, f"CRC32 mismatch for {bname}: {crc} != {golden}")

    raw_cols = parity.get("raw_f32_columns_checked", {})
    raw_golden = parity.get("raw_f32_columns_crc32_hex")
    check(isinstance(raw_golden, str) and bool(re.fullmatch(r"0x[0-9a-f]{8}", raw_golden)), "missing raw_f32_columns_crc32_hex")
    for req_r in ("vuro_wasm", "rust_nostd_wasm", "typedarray_soa_node"):
        check(raw_cols.get(req_r) == raw_golden, f"raw Float32 columns CRC32 mismatch for {req_r}: {raw_cols.get(req_r)} != {raw_golden}")

    smoke = parity.get("smoke_4way_ref_eval_match", {})
    smoke_golden = parity.get("smoke_16x4_crc32_hex")
    for req_s in ("browser_ref_eval", "vuro_c11", "vuro_wasm", "rust_nostd_wasm", "typedarray_soa_node"):
        check(smoke.get(req_s) == smoke_golden, f"smoke RefEval parity mismatch for {req_s}")

    # 5. Per-peer required metrics, user kernel <= 10 KB, statistical invariants (N >= 15, P95, 95% CI)
    peers = receipt.get("peers", {})
    for req_peer in ("vuro_wasm_node", "vuro_native_c11_o3", "rust_nostd_wasm_node", "typedarray_soa_node"):
        check(req_peer in peers and peers[req_peer].get("status") == "measured", f"required peer missing or unmeasured: {req_peer}")

    vw = peers.get("vuro_wasm_node", {})
    vuro_kb = vw.get("wasm_raw_bytes", 0)
    check(isinstance(vuro_kb, int) and 256 < vuro_kb <= 10 * 1024, f"Vuro core kernel wasm size out of (256 B, 10 KB]: {vuro_kb}")
    check(vw.get("wasm_imports") == 0, "vuro_wasm_node must report 0 Wasm imports")
    check(isinstance(vw.get("compile_cli_ms"), (int, float)) and vw["compile_cli_ms"] > 0, "missing vuro_wasm_node compile_cli_ms")
    check(isinstance(vw.get("compile_browser_ms"), (int, float)) and vw["compile_browser_ms"] > 0, "missing vuro_wasm_node compile_browser_ms")

    rn = peers.get("rust_nostd_wasm_node", {})
    check(isinstance(rn.get("wasm_raw_bytes"), int) and rn["wasm_raw_bytes"] > 256, "missing/stub rust_nostd_wasm_node wasm_raw_bytes")
    check(isinstance(rn.get("compile_ms"), (int, float)) and rn["compile_ms"] > 0, "missing rust_nostd_wasm_node compile_ms")

    vn = peers.get("vuro_native_c11_o3", {})
    check(isinstance(vn.get("compile_native_o3_ms"), (int, float)) and vn["compile_native_o3_ms"] > 0, "missing vuro_native_c11_o3 compile_native_o3_ms")
    check(isinstance(vn.get("standalone_process_e2e_ms"), (int, float)) and vn["standalone_process_e2e_ms"] > 0, "missing standalone_process_e2e_ms")

    for pname, p in peers.items():
        if p.get("status") == "toolchain_absent_on_host":
            check("timing" not in p and "wasm_raw_bytes" not in p, f"fabricated metrics on absent peer {pname}")
            continue
        if p.get("status") != "measured":
            errors.append(f"unexpected peer status for {pname}: {p.get('status')}")
            continue
        check(p.get("crc32_hex") == golden, f"peer {pname} crc32_hex {p.get('crc32_hex')} != {golden}")
        t = p.get("timing", {})
        for k in ("n", "min_ms", "median_ms", "mean_ms", "p95_ms", "max_ms", "ci95_low_ms", "ci95_high_ms", "samples_ms"):
            check(k in t, f"peer {pname} timing missing required field `{k}`")
        if all(k in t for k in ("n", "min_ms", "median_ms", "mean_ms", "p95_ms", "max_ms", "ci95_low_ms", "ci95_high_ms", "samples_ms")):
            check(isinstance(t["n"], int) and t["n"] >= 15, f"peer {pname} n < 15: {t['n']}")
            check(isinstance(t["samples_ms"], list) and len(t["samples_ms"]) == t["n"], f"peer {pname} samples_ms length mismatch")
            check(0 < t["min_ms"] <= t["median_ms"] <= t["p95_ms"] <= t["max_ms"], f"peer {pname} invalid order stats")
            check(t["ci95_low_ms"] <= t["mean_ms"] + 1e-4 and t["mean_ms"] <= t["ci95_high_ms"] + 1e-4, f"peer {pname} mean outside 95% CI")

    # 6. Absent optional toolchains must never fabricate timings or sizes
    for opt_name, opt in receipt.get("optional_peers", {}).items():
        if opt.get("status") == "toolchain_absent_on_host":
            check(opt.get("measured") is False, f"absent optional peer {opt_name} must set measured=false")
            for forbidden in ("timing", "median_ms", "wasm_raw_bytes", "crc32_hex"):
                check(forbidden not in opt, f"fabricated field `{forbidden}` on absent toolchain {opt_name}")

    # 7. Upfront "Where Vuro Loses" honesty disclosure in both Markdown AND Playground UI
    low_md = where_loses_text.lower()
    for topic, needles in [
        ("sub-1 KB FFI -> stay in JS", ("1 kb", "ffi")),
        ("dynamic JS/DOM/React -> stay in TS/React", ("react", "dom")),
        ("crates.io/npm ecosystem -> stay in Rust/Node", ("crates.io", "npm")),
        ("GEMM/FlashAttention -> Triton/CUDA", ("gemm", "triton", "cuda")),
    ]:
        check(all(n in low_md for n in needles), f"WHERE_VURO_LOSES.md missing honest disclosure for: {topic}")

    low_html = index_html_text.lower()
    check("where vuro" in low_html and "loses" in low_html, "web/index.html missing upfront 'Where Vuro Loses' section")
    check("triton" in low_html and "crates.io" in low_html and "1 kb" in low_html, "web/index.html missing honest loss table rows")

    return errors


def run_self_tests(receipt: dict, vuro_src: str, where_md: str, index_html: str) -> None:
    baseline = lint_receipt(receipt, vuro_src, where_md, index_html)
    assert not baseline, f"valid baseline receipt failed linter: {baseline}"

    cases = []

    # 1. Mismatched CRC32
    r1 = copy.deepcopy(receipt)
    r1["peers"]["rust_nostd_wasm_node"]["crc32_hex"] = "0xdeadbeef"
    cases.append(("mismatched_crc32", r1, vuro_src, where_md, index_html))

    # 2. N < 15
    r2 = copy.deepcopy(receipt)
    r2["methodology"]["timed_iterations"] = 10
    r2["peers"]["vuro_wasm_node"]["timing"]["n"] = 10
    r2["peers"]["vuro_wasm_node"]["timing"]["samples_ms"] = r2["peers"]["vuro_wasm_node"]["timing"]["samples_ms"][:10]
    cases.append(("n_below_15", r2, vuro_src, where_md, index_html))

    # 3. Missing P95 / CI
    r3 = copy.deepcopy(receipt)
    del r3["peers"]["typedarray_soa_node"]["timing"]["p95_ms"]
    del r3["peers"]["typedarray_soa_node"]["timing"]["ci95_high_ms"]
    cases.append(("missing_p95_ci", r3, vuro_src, where_md, index_html))

    # 4. Stub browser compiler (< 20 KiB)
    r4 = copy.deepcopy(receipt)
    r4["browser_compiler"]["raw_bytes"] = 112
    cases.append(("stub_browser_compiler", r4, vuro_src, where_md, index_html))

    # 5. Bloated core user kernel (> 10 KB)
    r5 = copy.deepcopy(receipt)
    r5["peers"]["vuro_wasm_node"]["wasm_raw_bytes"] = 15000
    cases.append(("bloated_user_kernel", r5, vuro_src, where_md, index_html))

    # 6. Rust-as-Vuro / extern host fn cheat
    bad_vuro = vuro_src + '\nextern "c" fn rust_fast_sim(n: u32) -> u32 effect(pure);\n'
    cases.append(("rust_as_vuro_extern_cheat", receipt, bad_vuro, where_md, index_html))

    # 7. Fabricated timing on absent toolchain
    r7 = copy.deepcopy(receipt)
    r7["optional_peers"]["zig_wasm32_freestanding"] = {
        "status": "toolchain_absent_on_host",
        "measured": False,
        "median_ms": 0.42,
    }
    cases.append(("fabricated_absent_toolchain", r7, vuro_src, where_md, index_html))

    # 8. Stripped "Where Vuro Loses" disclosure
    cases.append(("missing_where_vuro_loses", receipt, vuro_src, "# Vuro wins everything!", index_html))

    for name, rc, vs, wm, ih in cases:
        errs = lint_receipt(rc, vs, wm, ih)
        assert errs, f"ADVERSARIAL SELF-TEST FAILED: linter accepted cheat `{name}`!"
    print(f"[OK] Anti-gaming linter adversarial self-tests passed: {len(cases)}/{len(cases)} cheat classes rejected")


def main() -> int:
    args = sys.argv[1:]
    self_test = "--self-test" in args
    positional = [a for a in args if not a.startswith("--")]
    receipt_path = pathlib.Path(positional[0]) if positional else HERO_DIR / "dist/hero1_receipt.json"

    receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
    vuro_src = (HERO_DIR / "particles_10k.vuro").read_text(encoding="utf-8")
    where_md = (HERO_DIR / "WHERE_VURO_LOSES.md").read_text(encoding="utf-8")
    index_html = (HERO_DIR / "web/index.html").read_text(encoding="utf-8")

    errs = lint_receipt(receipt, vuro_src, where_md, index_html)
    if errs:
        print(f"FAIL: anti-gaming receipt linter rejected {receipt_path} ({len(errs)} error(s)):", file=sys.stderr)
        for e in errs:
            print(f"  - {e}", file=sys.stderr)
        return 1

    print(
        f"[OK] Anti-gaming receipt linter PASSED: {receipt_path.name} | "
        f"CRC32={receipt['parity']['golden_crc32_hex']} | "
        f"N={receipt['methodology']['timed_iterations']} ({receipt['methodology']['interleaving']}) | "
        f"compiler={receipt['browser_compiler']['gzip9_kib']} KiB gz | "
        f"kernel={receipt['peers']['vuro_wasm_node']['wasm_raw_bytes']} B"
    )
    if self_test:
        run_self_tests(receipt, vuro_src, where_md, index_html)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
