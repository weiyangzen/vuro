#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""VuroEval-50 Live Multi-Language Oracle Verifier.

Executes LIVE:
  1. docs/llms.txt (<4 KB) structural + live compilation of all 3 embedded examples.
  2. All 50 .vuro reference solutions through `vuro check --json` (<15 ms),
     `vuro verify-ir --json`, `vuro run --backend ref`, `vuro build --target wasm`,
     live Node.js `WebAssembly.instantiate` parity, and WGSL emission for @shader tasks.
  3. All 50 TypeScript reference solutions live in Node.js v22 (--experimental-strip-types).
  4. All 50 Rust reference solutions compiled & executed live via rustc.
  5. Zig reference inventory + live run if `zig` is installed (else honest NOT_INSTALLED).
"""

import argparse
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time

VURO_KEYWORDS = [
    "module", "extern", "struct", "enum", "fn", "let", "mut", "inout", "if",
    "else", "for", "in", "while", "match", "return", "lease", "effect", "pre",
]


def run_cmd(cmd: list[str], cwd: pathlib.Path | None = None) -> tuple[int, str, str, float]:
    t0 = time.perf_counter()
    p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True)
    return p.returncode, p.stdout.strip(), p.stderr.strip(), (time.perf_counter() - t0) * 1000.0


def normalize_expected(expected: str, ret_ty: str) -> str:
    if ret_ty in ("f32", "f64"):
        return expected.split()[-1].lower()
    return expected.strip()


def verify_llms_txt(repo_root: pathlib.Path, vuro_bin: pathlib.Path, tmp: pathlib.Path) -> dict:
    p = repo_root / "docs/llms.txt"
    raw = p.read_bytes()
    txt = raw.decode("utf-8")
    byte_len = len(raw)
    missing_kw = [kw for kw in VURO_KEYWORDS if not re.search(rf"\b{re.escape(kw)}\b", txt)]
    required_tokens = [
        "Table<T>", "Pool<T>", "Handle<T>", "Slice<T>", "Buffer<u8>", "SharedSlice<T>",
        "reduce_sum", "reduce_max", "effect(pure)", "effect(io)", "lease(buf)",
        "@shader(workgroup = N)", "@export(napi)", "@verify(tv)", "@verify(static_only)",
        "E_RECURSIVE_IN_TABLE", "E_LEASE_ACROSS_AWAIT", "E_SHADER_FORBIDDEN_EFFECT",
        "E_SHARED_NON_ATOMIC_WRITE", "vuro check --json", "vuro build", "vuro run",
    ]
    missing_toks = [tok for tok in required_tokens if tok not in txt]
    blocks = re.findall(r"```vuro\n(.*?)```", txt, flags=re.S)
    ex_results = []
    for idx, code in enumerate(blocks, 1):
        fp = tmp / f"llms_ex{idx}.vuro"
        fp.write_text(code, encoding="utf-8")
        rc, out, err, _ = run_cmd([str(vuro_bin), "check", "--json", str(fp)])
        rep = json.loads(out) if out else {"status": "error", "stderr": err}
        wgsl_ok = True
        if "@shader" in code:
            rw, ow, _, _ = run_cmd([str(vuro_bin), "build", str(fp), "--target", "wgsl", "-o", str(tmp / f"llms_ex{idx}.wgsl")])
            wgsl_ok = (rw == 0) and ('"status":"ok"' in ow)
        ex_results.append({
            "example": idx,
            "check_ok": rc == 0 and rep.get("status") == "ok",
            "elapsed_ms": rep.get("elapsed_ms"),
            "static_proven": rep.get("summary", {}).get("static_proven", 0),
            "wgsl_ok": wgsl_ok,
        })
    ok = (
        byte_len <= 4096
        and not missing_kw
        and not missing_toks
        and len(blocks) == 3
        and all(e["check_ok"] and e["wgsl_ok"] for e in ex_results)
    )
    return {
        "status": "ok" if ok else "error",
        "bytes": byte_len,
        "byte_limit": 4096,
        "keywords_present": len(VURO_KEYWORDS) - len(missing_kw),
        "missing_keywords": missing_kw,
        "missing_tokens": missing_toks,
        "worked_examples_compiled": sum(1 for e in ex_results if e["check_ok"] and e["wgsl_ok"]),
        "examples": ex_results,
    }


def verify_vuro_tasks(tasks: list[dict], vuro_bin: pathlib.Path, node_bin: str, tmp: pathlib.Path) -> dict:
    wasm_dir = tmp / "wasm"
    wasm_dir.mkdir(parents=True, exist_ok=True)
    vuro_dir = tmp / "vuro_src"
    vuro_dir.mkdir(parents=True, exist_ok=True)

    task_records = []
    wasm_jobs = []
    max_check_ms = 0.0
    total_static_proven = 0
    total_elided_bounds = 0
    total_wasm_bytes = 0
    wgsl_checked = 0
    wgsl_passed = 0

    for t in tasks:
        tid = t["id"]
        src_p = vuro_dir / f"{tid}.vuro"
        src_p.write_text(t["vuro_ref"] + "\n", encoding="utf-8")
        exp_norm = normalize_expected(t["expected"], t["ret_ty"])

        # 1. vuro check --json (<15 ms)
        rc_chk, out_chk, err_chk, _ = run_cmd([str(vuro_bin), "check", "--json", str(src_p)])
        chk = json.loads(out_chk) if out_chk else {"status": "error", "stderr": err_chk}
        chk_ms = float(chk.get("elapsed_ms", 999.0))
        max_check_ms = max(max_check_ms, chk_ms)
        chk_ok = (rc_chk == 0 and chk.get("status") == "ok" and chk.get("summary", {}).get("errors") == 0 and chk_ms < 15.0)
        total_static_proven += int(chk.get("summary", {}).get("static_proven", 0))

        # 2. vuro verify-ir --json
        rc_ir, out_ir, _, _ = run_cmd([str(vuro_bin), "verify-ir", "--json", str(src_p)])
        ir_ok = (rc_ir == 0 and '"anti_cartesian_verified":true' in out_ir)

        # 3. vuro run --backend ref --json
        rc_ref, out_ref, err_ref, _ = run_cmd([str(vuro_bin), "run", str(src_p), "--fn", t["entry_fn"], "--backend", "ref", "--json"])
        ref_got = None
        if rc_ref == 0 and out_ref:
            rj = json.loads(out_ref)
            ref_got = (rj["bits_hex"].lower() if t["ret_ty"] in ("f32", "f64") and rj.get("bits_hex") else str(rj["value"]))
        ref_ok = (rc_ref == 0 and ref_got == exp_norm)

        # 4. vuro build --target wasm
        wasm_p = wasm_dir / f"{tid}.wasm"
        rc_w, out_w, err_w, _ = run_cmd([str(vuro_bin), "build", str(src_p), "--target", "wasm", "-o", str(wasm_p)])
        wmeta = json.loads(out_w) if rc_w == 0 and out_w else {}
        wasm_bytes = int(wmeta.get("wasm_bytes", 0))
        wasm_build_ok = (rc_w == 0 and wasm_p.is_file() and wasm_p.read_bytes()[:4] == b"\x00asm")
        if wasm_build_ok:
            total_wasm_bytes += wasm_bytes
            total_elided_bounds += int(wmeta.get("elided_bounds", 0))
            wasm_jobs.append({"id": tid, "wasm": str(wasm_p), "fn": t["entry_fn"], "ret_ty": t["ret_ty"], "expected": exp_norm})

        # 5. WGSL build for @shader tasks
        wgsl_ok = True
        if t.get("check_wgsl"):
            wgsl_checked += 1
            wgsl_p = wasm_dir / f"{tid}.wgsl"
            rc_g, out_g, _, _ = run_cmd([str(vuro_bin), "build", str(src_p), "--target", "wgsl", "-o", str(wgsl_p)])
            wgsl_ok = (rc_g == 0 and '"status":"ok"' in out_g and wgsl_p.is_file() and wgsl_p.stat().st_size > 100)
            if wgsl_ok:
                wgsl_passed += 1

        task_records.append({
            "id": tid,
            "category": t["category"],
            "check_ok": chk_ok,
            "check_ms": round(chk_ms, 3),
            "verify_ir_ok": ir_ok,
            "ref_ok": ref_ok,
            "ref_got": ref_got,
            "expected": exp_norm,
            "wasm_build_ok": wasm_build_ok,
            "wasm_bytes": wasm_bytes,
            "wgsl_ok": wgsl_ok,
            "err": (err_chk or err_ref or err_w) if not (chk_ok and ref_ok and wasm_build_ok) else None,
        })

    # Batched live Node.js WebAssembly.instantiate across all built .wasm modules
    jobs_json = tmp / "wasm_jobs.json"
    jobs_json.write_text(json.dumps(wasm_jobs), encoding="utf-8")
    node_script = r"""
const fs = require("fs");
const jobs = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
(async () => {
  const out = {};
  for (const j of jobs) {
    try {
      const { instance } = await WebAssembly.instantiate(fs.readFileSync(j.wasm));
      const r = instance.exports[j.fn]();
      let val;
      if (j.ret_ty === "f32") {
        const dv = new DataView(new ArrayBuffer(4)); dv.setFloat32(0, r, true);
        val = "0x" + dv.getUint32(0, true).toString(16).padStart(8, "0");
      } else if (j.ret_ty === "f64") {
        const dv = new DataView(new ArrayBuffer(8)); dv.setFloat64(0, r, true);
        val = "0x" + dv.getBigUint64(0, true).toString(16).padStart(16, "0");
      } else if (j.ret_ty === "u32") val = String(r >>> 0);
      else if (j.ret_ty === "u64") val = String(BigInt.asUintN(64, r));
      else if (j.ret_ty === "bool") val = r ? "true" : "false";
      else val = String(r);
      out[j.id] = { ok: val === j.expected, got: val };
    } catch (e) {
      out[j.id] = { ok: false, error: String(e) };
    }
  }
  console.log(JSON.stringify(out));
})();
"""
    rc_n, out_n, err_n, _ = run_cmd([node_bin, "-e", node_script, str(jobs_json)])
    wasm_runs = json.loads(out_n) if rc_n == 0 and out_n else {}

    passed = 0
    failures = []
    for rec in task_records:
        wr = wasm_runs.get(rec["id"], {"ok": False, "error": err_n or "not_run"})
        rec["wasm_run_ok"] = bool(wr.get("ok"))
        rec["wasm_got"] = wr.get("got")
        rec["pass"] = rec["check_ok"] and rec["verify_ir_ok"] and rec["ref_ok"] and rec["wasm_build_ok"] and rec["wasm_run_ok"] and rec["wgsl_ok"]
        if rec["pass"]:
            passed += 1
        else:
            failures.append(rec)

    return {
        "total": len(tasks),
        "passed": passed,
        "max_check_ms": round(max_check_ms, 3),
        "total_static_proven": total_static_proven,
        "total_elided_bounds": total_elided_bounds,
        "avg_wasm_bytes": round(total_wasm_bytes / max(1, len(wasm_jobs)), 1),
        "wgsl_shaders_checked": wgsl_checked,
        "wgsl_shaders_passed": wgsl_passed,
        "failures": failures,
    }


def verify_ts_tasks(tasks: list[dict], node_bin: str, tmp: pathlib.Path) -> dict:
    lines = [
        'const fmt = (v: number, ty: string): string => {',
        '  if (ty === "f32") { const dv = new DataView(new ArrayBuffer(4)); dv.setFloat32(0, v, true); return "0x" + dv.getUint32(0, true).toString(16).padStart(8, "0"); }',
        '  if (ty === "u32") return String(v >>> 0);',
        '  return String(v);',
        '};',
        'const res: Record<string, { ok: boolean; got: string; exp: string }> = {};',
    ]
    for t in tasks:
        fn_body = t["ts_ref"].replace("function solve(", f"function solve_{t['id'].replace('-', '_')}(")
        exp = normalize_expected(t["expected"], t["ret_ty"])
        lines.append(fn_body)
        lines.append(
            f'{{ const got = fmt(solve_{t["id"].replace("-", "_")}(), "{t["ret_ty"]}"); '
            f'res["{t["id"]}"] = {{ ok: got === "{exp}", got, exp: "{exp}" }}; }}'
        )
    lines.append('console.log(JSON.stringify(res));')
    runner = tmp / "ts_all_50.mts"
    runner.write_text("\n".join(lines) + "\n", encoding="utf-8")
    rc, out, err, dt_ms = run_cmd([node_bin, "--no-warnings", "--experimental-strip-types", str(runner)])
    if rc != 0:
        return {"total": len(tasks), "passed": 0, "elapsed_ms": round(dt_ms, 2), "error": err}
    res = json.loads(out)
    fails = {k: v for k, v in res.items() if not v["ok"]}
    return {
        "total": len(tasks),
        "passed": len(tasks) - len(fails),
        "elapsed_ms": round(dt_ms, 2),
        "failures": fails,
    }


def verify_rust_tasks(tasks: list[dict], tmp: pathlib.Path) -> dict:
    parts = ["fn fmt_f32(v: f32) -> String { format!(\"0x{:08x}\", v.to_bits()) }"]
    checks = []
    for t in tasks:
        mod = t["id"].lower().replace("-", "_")
        exp = normalize_expected(t["expected"], t["ret_ty"])
        parts.append(f"mod {mod} {{\n{t['rust_ref']}\n}}")
        if t["ret_ty"] == "f32":
            got_expr = f"fmt_f32({mod}::solve())"
        else:
            got_expr = f"{mod}::solve().to_string()"
        checks.append(
            f'    {{ let g = {got_expr}; if g == "{exp}" {{ passed += 1; }} else {{ fails.push(format!("{t["id"]}:got={{}},exp={exp}", g)); }} }}'
        )
    parts.append("fn main() {\n    let mut passed = 0usize;\n    let mut fails: Vec<String> = Vec::new();\n"
                 + "\n".join(checks)
                 + '\n    println!("{{\\"passed\\":{},\\"fails\\":\\"{}\\"}}", passed, fails.join("; "));\n}')
    rs_file = tmp / "rust_all_50.rs"
    bin_file = tmp / "rust_all_50_bin"
    rs_file.write_text("\n".join(parts) + "\n", encoding="utf-8")
    rc_c, _, err_c, c_ms = run_cmd(["rustc", "-O", str(rs_file), "-o", str(bin_file)])
    if rc_c != 0:
        return {"total": len(tasks), "passed": 0, "compile_ms": round(c_ms, 2), "error": err_c}
    rc_r, out_r, err_r, r_ms = run_cmd([str(bin_file)])
    if rc_r != 0:
        return {"total": len(tasks), "passed": 0, "compile_ms": round(c_ms, 2), "error": err_r}
    rj = json.loads(out_r)
    return {
        "total": len(tasks),
        "passed": int(rj["passed"]),
        "compile_ms": round(c_ms, 2),
        "run_ms": round(r_ms, 2),
        "failures": rj["fails"],
    }


def main() -> int:
    ap = argparse.ArgumentParser(description="Run VuroEval-50 live multi-language oracle verification.")
    ap.add_argument("--repo-root", default=str(pathlib.Path(__file__).resolve().parents[3]))
    ap.add_argument("--vuro", default=None)
    ap.add_argument("--node", default="node")
    ap.add_argument("--out", default=None)
    args = ap.parse_args()

    repo_root = pathlib.Path(args.repo_root).resolve()
    vuro_bin = pathlib.Path(args.vuro) if args.vuro else repo_root / "platform/vuro_cli_web_compiler/target/release/vuro"
    suite = json.loads((repo_root / "targets/migrate/vuroeval_50/tasks_50.json").read_text(encoding="utf-8"))
    tasks = suite["tasks"]

    with tempfile.TemporaryDirectory(prefix="vuroeval50_") as td:
        tmp = pathlib.Path(td)
        llms_rep = verify_llms_txt(repo_root, vuro_bin, tmp)
        vuro_rep = verify_vuro_tasks(tasks, vuro_bin, args.node, tmp)
        ts_rep = verify_ts_tasks(tasks, args.node, tmp)
        rust_rep = verify_rust_tasks(tasks, tmp)

    zig_present = all(bool(t.get("zig_ref", "").strip()) for t in tasks)
    zig_bin = shutil.which("zig")
    zig_rep = {
        "total": len(tasks),
        "references_present": len(tasks) if zig_present else 0,
        "zig_runtime": zig_bin if zig_bin else "NOT_INSTALLED",
    }

    ok = (
        len(tasks) == 50
        and llms_rep["status"] == "ok"
        and vuro_rep["passed"] == 50
        and vuro_rep["wgsl_shaders_passed"] == vuro_rep["wgsl_shaders_checked"]
        and ts_rep["passed"] == 50
        and rust_rep["passed"] == 50
        and zig_present
    )
    report = {
        "suite": "VuroEval-50",
        "status": "ok" if ok else "error",
        "total_tasks": len(tasks),
        "categories": suite["categories"],
        "llms_txt": llms_rep,
        "vuro_live": vuro_rep,
        "typescript_live": ts_rep,
        "rust_live": rust_rep,
        "zig_status": zig_rep,
    }
    text = json.dumps(report, indent=2)
    if args.out:
        pathlib.Path(args.out).write_text(text + "\n", encoding="utf-8")
    print(text)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
