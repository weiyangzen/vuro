#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Hero 5 Split-Screen Verifier: 4 bug classes caught statically by Vuro (<15 ms)
vs live Node.js/TypeScript runtime counterexamples + fixed Vuro RefEval == Wasm32 parity."""

import argparse
import json
import pathlib
import subprocess
import sys
import time

HERO5_CASES = [
    {
        "id": "hero5_bug1_bounds_oob",
        "title": "Linear bounds off-by-one (i + 1 <= len)",
        "bad_vuro": "bug1_bounds_bad.vuro",
        "fixed_vuro": "bug1_bounds_fixed.vuro",
        "ts_file": "bug1_bounds_ts.mts",
        "expected_code": "E_BOUNDS_PROVEN_OOB",
        "expected_hint_substr": "0..(len - 1)",
        "expected_prov_substr": None,
        "expected_fixed_output": "30",
        "ts_check_key": "silent_corruption",
    },
    {
        "id": "hero5_bug2_lease_detach",
        "title": "Use-after-detach / resize under lease(buf)",
        "bad_vuro": "bug2_lease_bad.vuro",
        "fixed_vuro": "bug2_lease_fixed.vuro",
        "ts_file": "bug2_lease_ts.mts",
        "expected_code": "E_LEASE_MUTATION_OR_DETACH",
        "expected_hint_substr": "lease(buf)",
        "expected_prov_substr": None,
        "expected_fixed_output": "75",
        "ts_check_key": "detached",
    },
    {
        "id": "hero5_bug3_shared_non_atomic",
        "title": "Non-atomic SharedSlice<T> data race",
        "bad_vuro": "bug3_shared_bad.vuro",
        "fixed_vuro": "bug3_shared_fixed.vuro",
        "ts_file": "bug3_shared_ts.mts",
        "expected_code": "E_SHARED_NON_ATOMIC_WRITE",
        "expected_hint_substr": "atomic_store",
        "expected_prov_substr": None,
        "expected_fixed_output": "4",
        "ts_check_key": "data_race_permitted_by_lang",
    },
    {
        "id": "hero5_bug4_transitive_io",
        "title": "Transitive 3-hop effect(pure) calling effect(io)",
        "bad_vuro": "bug4_effect_bad.vuro",
        "fixed_vuro": "bug4_effect_fixed.vuro",
        "ts_file": "bug4_effect_ts.mts",
        "expected_code": "E_TRANSITIVE_IMPURE_CALL",
        "expected_hint_substr": "effect(io)",
        "expected_prov_substr": "pure_scorer -> format_score -> emit_metric -> host_audit_log",
        "expected_fixed_output": "84",
        "ts_check_key": "silent_impurity_leak",
    },
]


def run_cmd(cmd: list[str]) -> tuple[int, str, str, float]:
    t0 = time.perf_counter()
    p = subprocess.run(cmd, capture_output=True, text=True)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    return p.returncode, p.stdout.strip(), p.stderr.strip(), dt_ms


def verify_hero5(repo_root: pathlib.Path, vuro_bin: pathlib.Path, node_bin: str) -> dict:
    hero_dir = repo_root / "targets/migrate/vuroeval_50/hero5"
    results = []
    all_ok = True

    for case in HERO5_CASES:
        bad_path = hero_dir / case["bad_vuro"]
        fixed_path = hero_dir / case["fixed_vuro"]
        ts_path = hero_dir / case["ts_file"]

        # 1. Buggy .vuro MUST be caught statically by `vuro check --json` in <15 ms
        rc_bad, out_bad, err_bad, wall_bad_ms = run_cmd([str(vuro_bin), "check", "--json", str(bad_path)])
        bad_json = json.loads(out_bad)
        diags = bad_json.get("diagnostics", [])
        matched = [d for d in diags if d.get("code") == case["expected_code"]]
        compiler_ms = float(bad_json.get("elapsed_ms", wall_bad_ms))
        hint_ok = any(case["expected_hint_substr"] in (d.get("fix_hint") or "") for d in matched)
        prov_ok = True
        primary = matched[0] if matched else None
        if case["expected_prov_substr"]:
            prov_matches = [d for d in matched if case["expected_prov_substr"] in (d.get("provenance") or "")]
            prov_ok = bool(prov_matches)
            if prov_matches:
                primary = prov_matches[0]
        bad_ok = (rc_bad != 0) and bool(matched) and hint_ok and prov_ok and (compiler_ms < 15.0)

        # 2. Fixed .vuro MUST pass `vuro check --json` (0 errors, StaticProven) AND RefEval == Wasm32
        rc_fix, out_fix, err_fix, wall_fix_ms = run_cmd([str(vuro_bin), "check", "--json", str(fixed_path)])
        fix_json = json.loads(out_fix)
        fix_compiler_ms = float(fix_json.get("elapsed_ms", wall_fix_ms))
        rc_ref, out_ref, err_ref, _ = run_cmd([str(vuro_bin), "run", str(fixed_path), "--fn", "main", "--backend", "ref"])
        rc_wasm, out_wasm, err_wasm, _ = run_cmd([str(vuro_bin), "run", str(fixed_path), "--fn", "main", "--backend", "wasm"])
        fix_ok = (
            rc_fix == 0
            and fix_json.get("status") == "ok"
            and fix_json.get("summary", {}).get("errors") == 0
            and fix_json.get("summary", {}).get("static_proven", 0) >= 1
            and fix_compiler_ms < 15.0
            and rc_ref == 0
            and rc_wasm == 0
            and out_ref == case["expected_fixed_output"]
            and out_wasm == case["expected_fixed_output"]
        )

        # 3. TypeScript counterexample executed LIVE in Node v22 (zero static error + runtime defect)
        rc_ts, out_ts, err_ts, wall_ts_ms = run_cmd(
            [node_bin, "--no-warnings", "--experimental-strip-types", str(ts_path)]
        )
        ts_json = json.loads(out_ts) if rc_ts == 0 and out_ts else {"error": err_ts}
        ts_ok = (
            rc_ts == 0
            and ts_json.get("ts_static_error") is False
            and ts_json.get(case["ts_check_key"]) is True
        )

        case_ok = bad_ok and fix_ok and ts_ok
        if not case_ok:
            all_ok = False
        results.append({
            "id": case["id"],
            "title": case["title"],
            "pass": case_ok,
            "vuro_bad": {
                "rc": rc_bad,
                "caught_code": primary["code"] if primary else None,
                "fix_hint": primary.get("fix_hint") if primary else None,
                "provenance": primary.get("provenance") if primary else None,
                "compiler_ms": round(compiler_ms, 3),
                "wall_ms": round(wall_bad_ms, 3),
                "pass": bad_ok,
            },
            "vuro_fixed": {
                "rc": rc_fix,
                "static_proven": fix_json.get("summary", {}).get("static_proven", 0),
                "checked_at_runtime": fix_json.get("summary", {}).get("checked_at_runtime", 0),
                "compiler_ms": round(fix_compiler_ms, 3),
                "ref_output": out_ref,
                "wasm_output": out_wasm,
                "expected": case["expected_fixed_output"],
                "pass": fix_ok,
            },
            "ts_counterexample": {
                "rc": rc_ts,
                "wall_ms": round(wall_ts_ms, 3),
                "observed": ts_json,
                "pass": ts_ok,
            },
        })

    return {
        "suite": "Hero5_SplitScreen_4BugClasses",
        "status": "ok" if all_ok else "error",
        "bugs_caught_statically": sum(1 for r in results if r["vuro_bad"]["pass"]),
        "fixed_verified": sum(1 for r in results if r["vuro_fixed"]["pass"]),
        "ts_counterexamples_verified": sum(1 for r in results if r["ts_counterexample"]["pass"]),
        "max_vuro_check_ms": round(max(r["vuro_bad"]["compiler_ms"] for r in results), 3),
        "cases": results,
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Verify Hero 5 4-bug-class split-screen showcase.")
    ap.add_argument("--repo-root", default=str(pathlib.Path(__file__).resolve().parents[4]))
    ap.add_argument("--vuro", default=None)
    ap.add_argument("--node", default="node")
    ap.add_argument("--out", default=None)
    args = ap.parse_args()

    repo_root = pathlib.Path(args.repo_root).resolve()
    vuro_bin = pathlib.Path(args.vuro) if args.vuro else repo_root / "platform/vuro_cli_web_compiler/target/release/vuro"
    report = verify_hero5(repo_root, vuro_bin, args.node)
    text = json.dumps(report, indent=2)
    if args.out:
        pathlib.Path(args.out).write_text(text + "\n", encoding="utf-8")
    print(text)
    return 0 if report["status"] == "ok" else 1


if __name__ == "__main__":
    sys.exit(main())
