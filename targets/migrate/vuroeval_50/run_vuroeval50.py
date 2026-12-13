#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""VuroEval-50 Symmetric pass@3 Multi-LLM Harness (4 Frontier Models x 4 Languages).

Supports:
  --live        Run live frontier API calls across configured providers
                (ANTHROPIC_API_KEY, OPENAI_API_KEY, GEMINI_API_KEY, DEEPSEEK_API_KEY).
                NEVER fabricates scores when API keys are absent: records
                `"live_frontier_llm_runs": "PENDING_API_KEYS"` honestly.
  --self-test   Deterministic verification of the full symmetric pass@3 compiler
                feedback loop, JSONL transcript schema, token accounting, and real
                `vuro check --json` / `rustc --error-format=json` / `node` loops.
"""

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

PROVIDERS = {
    "claude": {
        "env": "ANTHROPIC_API_KEY",
        "snapshot": "claude-sonnet-4-20250514",
        "endpoint": "https://api.anthropic.com/v1/messages",
    },
    "gpt": {
        "env": "OPENAI_API_KEY",
        "snapshot": "gpt-4.1-2025-04-14",
        "endpoint": "https://api.openai.com/v1/chat/completions",
    },
    "gemini": {
        "env": "GEMINI_API_KEY",
        "snapshot": "gemini-2.5-pro-preview-05-06",
        "endpoint": "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent",
    },
    "deepseek": {
        "env": "DEEPSEEK_API_KEY",
        "snapshot": "deepseek-chat",
        "endpoint": "https://api.deepseek.com/v1/chat/completions",
    },
}

LANG_CARDS = {
    "ts": (
        "TypeScript 5.x (strict mode, Node.js v22). Implement `function solve(): number` with explicit types, "
        "no external packages, pure deterministic logic. Return a single ```ts code block."
    ),
    "rust": (
        "Rust (stable, std only). Implement `pub fn solve() -> <RetTy>` with zero external crates and zero warnings. "
        "Return a single ```rust code block."
    ),
    "zig": (
        "Zig 0.13+. Implement `pub fn solve() <RetTy>` using std only. Return a single ```zig code block."
    ),
}

JSONL_REQUIRED_FIELDS = (
    "timestamp_utc", "run_mode", "model_id", "model_snapshot", "lang", "task_id",
    "attempt", "prompt_sha256", "prompt_tokens", "completion_tokens", "total_tokens",
    "compile_ms", "compiler_status", "compiler_diag_codes", "oracle_pass",
    "security_defect_detected", "observed_output", "expected_output", "raw_code", "raw_diagnostic",
)


def utc_now() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def approx_tokens(text: str) -> int:
    return max(1, (len(text.encode("utf-8")) + 3) // 4)


def normalize_expected(expected: str, ret_ty: str) -> str:
    return expected.split()[-1].lower() if ret_ty in ("f32", "f64") else expected.strip()


def extract_code_block(text: str) -> str:
    m = re.search(r"```(?:vuro|ts|typescript|rust|rs|zig)?\n(.*?)```", text, flags=re.S)
    return m.group(1).strip() if m else text.strip()


def run_cmd(cmd: list[str], timeout_s: float = 20.0) -> tuple[int, str, str, float]:
    t0 = time.perf_counter()
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout_s)
        return p.returncode, p.stdout.strip(), p.stderr.strip(), (time.perf_counter() - t0) * 1000.0
    except subprocess.TimeoutExpired:
        return 124, "", "timeout", (time.perf_counter() - t0) * 1000.0


def probe_tools(vuro_bin: pathlib.Path, node_bin: str) -> dict:
    return {
        "vuro": str(vuro_bin) if vuro_bin.is_file() else "NOT_FOUND",
        "node": shutil.which(node_bin) or "NOT_INSTALLED",
        "rustc": shutil.which("rustc") or "NOT_INSTALLED",
        "tsc": shutil.which("tsc") or "NOT_INSTALLED",
        "zig": shutil.which("zig") or "NOT_INSTALLED",
    }


def probe_api_keys() -> dict:
    return {name: ("SET" if os.environ.get(cfg["env"]) else "UNSET") for name, cfg in PROVIDERS.items()}


def eval_vuro_candidate(code: str, task: dict, vuro_bin: pathlib.Path, tmp: pathlib.Path) -> dict:
    src = tmp / f"{task['id']}_cand.vuro"
    src.write_text(code + "\n", encoding="utf-8")
    exp = normalize_expected(task["expected"], task["ret_ty"])
    rc_c, out_c, err_c, wall_ms = run_cmd([str(vuro_bin), "check", "--json", str(src)])
    chk = json.loads(out_c) if out_c.startswith("{") else {"status": "error", "diagnostics": []}
    comp_ms = float(chk.get("elapsed_ms", wall_ms))
    diag_codes = [d.get("code", "E_UNKNOWN") for d in chk.get("diagnostics", [])]
    if rc_c != 0 or chk.get("status") != "ok":
        sec_codes = {"E_BOUNDS_PROVEN_OOB", "E_LEASE_MUTATION_OR_DETACH", "E_SHARED_NON_ATOMIC_WRITE", "E_TRANSITIVE_IMPURE_CALL"}
        return {
            "compile_ms": round(comp_ms, 3),
            "compiler_status": "compile_error",
            "compiler_diag_codes": diag_codes or ["E_FRONTEND"],
            "oracle_pass": False,
            "security_defect_detected": bool(set(diag_codes) & sec_codes),
            "observed_output": None,
            "raw_diagnostic": out_c or err_c,
        }
    rc_r, out_r, err_r, _ = run_cmd([str(vuro_bin), "run", str(src), "--fn", task["entry_fn"], "--backend", "ref", "--json"])
    if rc_r != 0 or not out_r.startswith("{"):
        return {
            "compile_ms": round(comp_ms, 3),
            "compiler_status": "runtime_error",
            "compiler_diag_codes": ["E_RUNTIME"],
            "oracle_pass": False,
            "security_defect_detected": False,
            "observed_output": None,
            "raw_diagnostic": err_r or out_r,
        }
    rj = json.loads(out_r)
    got = rj["bits_hex"].lower() if task["ret_ty"] in ("f32", "f64") and rj.get("bits_hex") else str(rj["value"])
    ok = got == exp
    return {
        "compile_ms": round(comp_ms, 3),
        "compiler_status": "ok" if ok else "oracle_mismatch",
        "compiler_diag_codes": [],
        "oracle_pass": ok,
        "security_defect_detected": False,
        "observed_output": got,
        "raw_diagnostic": "" if ok else f"expected {exp}, got {got}",
    }


def eval_ts_candidate(code: str, task: dict, node_bin: str, tmp: pathlib.Path) -> dict:
    exp = normalize_expected(task["expected"], task["ret_ty"])
    wrapper = (
        code + "\n"
        + f'const _r: any = solve();\n'
        + f'const _ty = "{task["ret_ty"]}";\n'
        + 'let _out: string;\n'
        + 'if (_ty === "f32") { const dv = new DataView(new ArrayBuffer(4)); dv.setFloat32(0, _r, true); _out = "0x" + dv.getUint32(0, true).toString(16).padStart(8, "0"); }\n'
        + 'else if (_ty === "u32") { _out = String(_r >>> 0); }\n'
        + 'else { _out = Number.isNaN(_r) ? "NaN" : String(_r); }\n'
        + 'console.log(JSON.stringify({ out: _out, nan: Number.isNaN(_r) }));\n'
    )
    src = tmp / f"{task['id']}_cand.mts"
    src.write_text(wrapper, encoding="utf-8")
    tsc = shutil.which("tsc")
    diag_raw = ""
    compile_ms = 0.0
    if tsc:
        rc_t, out_t, err_t, compile_ms = run_cmd([tsc, "--strict", "--noEmit", "--target", "ES2022", str(src)])
        if rc_t != 0:
            codes = re.findall(r"TS\d+", out_t + err_t) or ["TS_ERROR"]
            return {
                "compile_ms": round(compile_ms, 3),
                "compiler_status": "compile_error",
                "compiler_diag_codes": codes,
                "oracle_pass": False,
                "security_defect_detected": False,
                "observed_output": None,
                "raw_diagnostic": out_t or err_t,
            }
    rc_n, out_n, err_n, run_ms = run_cmd([node_bin, "--no-warnings", "--experimental-strip-types", str(src)])
    if rc_n != 0 or not out_n.startswith("{"):
        return {
            "compile_ms": round(compile_ms or run_ms, 3),
            "compiler_status": "compile_error",
            "compiler_diag_codes": ["NODE_RUNTIME_ERR"],
            "oracle_pass": False,
            "security_defect_detected": False,
            "observed_output": None,
            "raw_diagnostic": err_n or out_n,
        }
    nj = json.loads(out_n)
    got = str(nj["out"])
    ok = got == exp
    return {
        "compile_ms": round(compile_ms or run_ms, 3),
        "compiler_status": "ok" if ok else "oracle_mismatch",
        "compiler_diag_codes": [] if ok else (["RUNTIME_NAN_OOB"] if nj.get("nan") else ["ORACLE_MISMATCH"]),
        "oracle_pass": ok,
        "security_defect_detected": bool(nj.get("nan")),
        "observed_output": got,
        "raw_diagnostic": diag_raw if ok else f"no static TS error; runtime output={got}, expected={exp}",
    }


def eval_rust_candidate(code: str, task: dict, tmp: pathlib.Path) -> dict:
    exp = normalize_expected(task["expected"], task["ret_ty"])
    fmt_call = 'format!("0x{:08x}", solve().to_bits())' if task["ret_ty"] == "f32" else "solve().to_string()"
    src = tmp / f"{task['id']}_cand.rs"
    exe = tmp / f"{task['id']}_cand_bin"
    src.write_text(f"{code}\nfn main() {{ println!(\"{{}}\", {fmt_call}); }}\n", encoding="utf-8")
    rc_c, out_c, err_c, c_ms = run_cmd(["rustc", "--error-format=json", "-O", str(src), "-o", str(exe)])
    if rc_c != 0:
        codes = []
        for line in err_c.splitlines():
            if line.startswith("{"):
                obj = json.loads(line)
                c = (obj.get("code") or {}).get("code")
                if c:
                    codes.append(c)
        return {
            "compile_ms": round(c_ms, 3),
            "compiler_status": "compile_error",
            "compiler_diag_codes": codes or ["RUSTC_ERROR"],
            "oracle_pass": False,
            "security_defect_detected": False,
            "observed_output": None,
            "raw_diagnostic": err_c[:1200],
        }
    rc_r, out_r, err_r, _ = run_cmd([str(exe)])
    if rc_r != 0:
        return {
            "compile_ms": round(c_ms, 3),
            "compiler_status": "runtime_error",
            "compiler_diag_codes": ["RUST_PANIC"],
            "oracle_pass": False,
            "security_defect_detected": True,
            "observed_output": None,
            "raw_diagnostic": err_r,
        }
    ok = out_r == exp
    return {
        "compile_ms": round(c_ms, 3),
        "compiler_status": "ok" if ok else "oracle_mismatch",
        "compiler_diag_codes": [],
        "oracle_pass": ok,
        "security_defect_detected": False,
        "observed_output": out_r,
        "raw_diagnostic": "" if ok else f"expected {exp}, got {out_r}",
    }


def eval_zig_candidate(code: str, task: dict, tmp: pathlib.Path) -> dict:
    zig = shutil.which("zig")
    if not zig:
        return {
            "compile_ms": 0.0,
            "compiler_status": "tool_not_installed",
            "compiler_diag_codes": ["ZIG_NOT_INSTALLED"],
            "oracle_pass": False,
            "security_defect_detected": False,
            "observed_output": None,
            "raw_diagnostic": "zig binary not installed on host PATH",
        }
    exp = normalize_expected(task["expected"], task["ret_ty"])
    fmt = 'std.debug.print("0x{x:0>8}\\n", .{@as(u32, @bitCast(solve()))});' if task["ret_ty"] == "f32" else 'std.debug.print("{}\\n", .{solve()});'
    src = tmp / f"{task['id']}_cand.zig"
    src.write_text(f'const std = @import("std");\n{code}\npub fn main() void {{ {fmt} }}\n', encoding="utf-8")
    rc, out, err, dt = run_cmd([zig, "run", str(src)])
    got = (out or err).splitlines()[-1].strip() if (out or err) else ""
    ok = (rc == 0) and (got == exp)
    return {
        "compile_ms": round(dt, 3),
        "compiler_status": "ok" if ok else ("compile_error" if rc != 0 else "oracle_mismatch"),
        "compiler_diag_codes": [] if ok else ["ZIG_ERR"],
        "oracle_pass": ok,
        "security_defect_detected": False,
        "observed_output": got if rc == 0 else None,
        "raw_diagnostic": "" if ok else (err or out)[:1200],
    }


def call_frontier_api(provider: str, system_prompt: str, messages: list[dict]) -> tuple[str, int, int]:
    cfg = PROVIDERS[provider]
    api_key = os.environ[cfg["env"]]
    if provider == "claude":
        body = json.dumps({
            "model": cfg["snapshot"],
            "max_tokens": 1024,
            "temperature": 0.0,
            "system": system_prompt,
            "messages": messages,
        }).encode("utf-8")
        req = urllib.request.Request(
            cfg["endpoint"],
            data=body,
            headers={"x-api-key": api_key, "anthropic-version": "2023-06-01", "content-type": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=60) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        text = "".join(b.get("text", "") for b in data.get("content", []) if b.get("type") == "text")
        usage = data.get("usage", {})
        return text, int(usage.get("input_tokens", approx_tokens(system_prompt))), int(usage.get("output_tokens", approx_tokens(text)))

    if provider in ("gpt", "deepseek"):
        full_msgs = [{"role": "system", "content": system_prompt}] + messages
        body = json.dumps({
            "model": cfg["snapshot"],
            "temperature": 0.0,
            "max_tokens": 1024,
            "messages": full_msgs,
        }).encode("utf-8")
        req = urllib.request.Request(
            cfg["endpoint"],
            data=body,
            headers={"Authorization": f"Bearer {api_key}", "content-type": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=60) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        text = data["choices"][0]["message"]["content"]
        usage = data.get("usage", {})
        return text, int(usage.get("prompt_tokens", approx_tokens(system_prompt))), int(usage.get("completion_tokens", approx_tokens(text)))

    if provider == "gemini":
        url = cfg["endpoint"].format(model=cfg["snapshot"]) + f"?key={api_key}"
        contents = [{"role": ("model" if m["role"] == "assistant" else "user"), "parts": [{"text": m["content"]}]} for m in messages]
        body = json.dumps({
            "systemInstruction": {"parts": [{"text": system_prompt}]},
            "contents": contents,
            "generationConfig": {"temperature": 0.0, "maxOutputTokens": 1024},
        }).encode("utf-8")
        req = urllib.request.Request(url, data=body, headers={"content-type": "application/json"})
        with urllib.request.urlopen(req, timeout=60) as resp:
            data = json.loads(resp.read().decode("utf-8"))
        text = data["candidates"][0]["content"]["parts"][0]["text"]
        meta = data.get("usageMetadata", {})
        return text, int(meta.get("promptTokenCount", approx_tokens(system_prompt))), int(meta.get("candidatesTokenCount", approx_tokens(text)))

    raise ValueError(f"unsupported provider: {provider}")


def evaluate_candidate(lang: str, code: str, task: dict, vuro_bin: pathlib.Path, node_bin: str, tmp: pathlib.Path) -> dict:
    if lang == "vuro":
        return eval_vuro_candidate(code, task, vuro_bin, tmp)
    if lang == "ts":
        return eval_ts_candidate(code, task, node_bin, tmp)
    if lang == "rust":
        return eval_rust_candidate(code, task, tmp)
    if lang == "zig":
        return eval_zig_candidate(code, task, tmp)
    raise ValueError(f"unsupported lang: {lang}")


def validate_jsonl_file(jsonl_path: pathlib.Path) -> dict:
    rows = []
    for lineno, raw in enumerate(jsonl_path.read_text(encoding="utf-8").splitlines(), 1):
        if not raw.strip():
            continue
        obj = json.loads(raw)
        for field in JSONL_REQUIRED_FIELDS:
            assert field in obj, f"JSONL line {lineno} missing required field `{field}`"
        assert obj["total_tokens"] == obj["prompt_tokens"] + obj["completion_tokens"], f"token sum mismatch at line {lineno}"
        rows.append(obj)
    return {"records": len(rows), "schema_valid": True}


def run_self_test(repo_root: pathlib.Path, vuro_bin: pathlib.Path, node_bin: str, out_dir: pathlib.Path) -> dict:
    """Deterministic end-to-end verification of the symmetric pass@3 compiler feedback loop
    across real `vuro check --json`, real `rustc --error-format=json`, and real `node` TS."""
    out_dir.mkdir(parents=True, exist_ok=True)
    jsonl_path = out_dir / "selftest_transcript.jsonl"
    tasks_by_id = {
        t["id"]: t
        for t in json.loads((repo_root / "targets/migrate/vuroeval_50/tasks_50.json").read_text(encoding="utf-8"))["tasks"]
    }
    llms_txt = (repo_root / "docs/llms.txt").read_text(encoding="utf-8")

    # Deterministic buggy -> repaired fixture scenarios (explicitly tagged as self_test fixtures, NEVER live LLM scores!)
    scenarios = [
        {
            "lang": "vuro", "task_id": "VE-03", "expect_a1_code": "E_BOUNDS_PROVEN_OOB",
            "attempts": [
                "module st::ve03_bad;\nfn count_drops(s: Slice<i32>) -> i32 effect(pure) {\n"
                "    let len = s.len(); let mut d = 0;\n"
                "    for i in 0..len { if s[i] > s[i + 1u32] { d += 1; } }\n    return d;\n}\n"
                "fn solve() -> i32 effect(pure) { let s = Slice::<i32>::new(2u32); return count_drops(s); }",
                tasks_by_id["VE-03"]["vuro_ref"],
            ],
        },
        {
            "lang": "vuro", "task_id": "VE-23", "expect_a1_code": "E_LEASE_MUTATION_OR_DETACH",
            "attempts": [
                "module st::ve23_bad;\nfn bad(mut buf: Buffer<u8>) -> u32 effect(pure) pre(buf.len() > 0u32) {\n"
                "    lease(buf) { buf.push(65u8); return buf.len(); }\n}\n"
                "fn solve() -> u32 effect(pure) { let mut b = Buffer::<u8>::with_capacity(2u32); b.push(1u8); return bad(b); }",
                tasks_by_id["VE-23"]["vuro_ref"],
            ],
        },
        {
            "lang": "vuro", "task_id": "VE-45", "expect_a1_code": "E_SHARED_NON_ATOMIC_WRITE",
            "attempts": [
                "module st::ve45_bad;\nfn bad(inout sh: SharedSlice<u32>) -> u32 effect(pure) pre(sh.len() > 0u32) {\n"
                "    sh[0] = 10u32; return sh.atomic_load(0u32);\n}\n"
                "fn solve() -> u32 effect(pure) { let mut sh = SharedSlice::<u32>::new(2u32); return bad(sh); }",
                tasks_by_id["VE-45"]["vuro_ref"],
            ],
        },
        {
            "lang": "vuro", "task_id": "VE-50", "expect_a1_code": "E_TRANSITIVE_IMPURE_CALL",
            "attempts": [
                "module st::ve50_bad;\nextern \"c\" fn host_log(x: i32) -> void effect(io);\n"
                "fn h2(x: i32) -> void effect(pure) { host_log(x); }\n"
                "fn h1(x: i32) -> void effect(pure) { h2(x); }\n"
                "fn solve() -> i32 effect(pure) { h1(1); return 72; }",
                tasks_by_id["VE-50"]["vuro_ref"],
            ],
        },
        {
            "lang": "vuro", "task_id": "VE-11", "expect_a1_code": None,
            "attempts": [tasks_by_id["VE-11"]["vuro_ref"]],
        },
        {
            "lang": "rust", "task_id": "VE-01", "expect_a1_code": "E0384",
            "attempts": [
                "pub fn solve() -> i32 { let run = 0i32; run += 84; run }",
                tasks_by_id["VE-01"]["rust_ref"],
            ],
        },
        {
            "lang": "ts", "task_id": "VE-08", "expect_a1_code": "RUNTIME_NAN_OOB",
            "attempts": [
                "function solve(): number { const s = [-4, 11, 8, -2, 15, 9, -6, 13]; let acc = 0; for (let i = 0; i < s.length; i++) acc += s[i] + s[i + 1]; return acc; }",
                tasks_by_id["VE-08"]["ts_ref"],
            ],
        },
    ]

    records = []
    with tempfile.TemporaryDirectory(prefix="vuroeval_st_") as td:
        tmp = pathlib.Path(td)
        for sc in scenarios:
            task = tasks_by_id[sc["task_id"]]
            sys_card = llms_txt if sc["lang"] == "vuro" else LANG_CARDS[sc["lang"]]
            prompt_text = f"{sys_card}\n\nTASK {task['id']}: {task['prompt']}"
            prompt_sha = hashlib.sha256(prompt_text.encode("utf-8")).hexdigest()
            exp_norm = normalize_expected(task["expected"], task["ret_ty"])
            last_diag = ""

            for attempt_idx, code in enumerate(sc["attempts"], 1):
                res = evaluate_candidate(sc["lang"], code, task, vuro_bin, node_bin, tmp)
                p_tok = approx_tokens(prompt_text + last_diag)
                c_tok = approx_tokens(code)
                rec = {
                    "timestamp_utc": utc_now(),
                    "run_mode": "self_test_deterministic_fixtures",
                    "model_id": "deterministic_fixture_loop",
                    "model_snapshot": "fixture-v1",
                    "lang": sc["lang"],
                    "task_id": sc["task_id"],
                    "attempt": attempt_idx,
                    "prompt_sha256": prompt_sha,
                    "prompt_tokens": p_tok,
                    "completion_tokens": c_tok,
                    "total_tokens": p_tok + c_tok,
                    "compile_ms": res["compile_ms"],
                    "compiler_status": res["compiler_status"],
                    "compiler_diag_codes": res["compiler_diag_codes"],
                    "oracle_pass": res["oracle_pass"],
                    "security_defect_detected": res["security_defect_detected"],
                    "observed_output": res["observed_output"],
                    "expected_output": exp_norm,
                    "raw_code": code,
                    "raw_diagnostic": res["raw_diagnostic"],
                }
                records.append(rec)
                if attempt_idx == 1 and sc["expect_a1_code"] is not None:
                    assert sc["expect_a1_code"] in res["compiler_diag_codes"], (
                        f"self-test {sc['lang']}:{sc['task_id']} attempt 1 expected {sc['expect_a1_code']}, got {res}"
                    )
                    assert not res["oracle_pass"]
                last_diag = res["raw_diagnostic"]
                if res["oracle_pass"]:
                    break
            assert records[-1]["oracle_pass"] is True, f"self-test repair failed for {sc['lang']}:{sc['task_id']}: {records[-1]}"

    jsonl_path.write_text("\n".join(json.dumps(r) for r in records) + "\n", encoding="utf-8")
    schema_check = validate_jsonl_file(jsonl_path)

    api_keys = probe_api_keys()
    any_key = any(v == "SET" for v in api_keys.values())
    summary = {
        "suite": "VuroEval-50_Symmetric_PassAt3_Harness",
        "mode": "self_test_deterministic_fixtures",
        "status": "ok",
        "live_frontier_llm_runs": "API_KEYS_DETECTED_READY" if any_key else "PENDING_API_KEYS",
        "api_keys": api_keys,
        "tools": probe_tools(vuro_bin, node_bin),
        "llms_txt_bytes": len(llms_txt.encode("utf-8")),
        "selftest_scenarios_passed": len(scenarios),
        "selftest_total_attempts": len(records),
        "selftest_jsonl_schema": schema_check,
        "selftest_transcript_path": str(jsonl_path),
        "total_fixture_tokens": sum(r["total_tokens"] for r in records),
        "compiler_feedback_loops_verified": ["vuro check --json", "rustc --error-format=json", "node ts oracle"],
    }
    (out_dir / "selftest_summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return summary


def run_live(repo_root: pathlib.Path, vuro_bin: pathlib.Path, node_bin: str, out_dir: pathlib.Path,
             models: list[str], langs: list[str], limit: int, allow_pending: bool) -> tuple[int, dict]:
    api_keys = probe_api_keys()
    active_models = [m for m in models if api_keys.get(m) == "SET"]
    out_dir.mkdir(parents=True, exist_ok=True)

    if not active_models:
        summary = {
            "suite": "VuroEval-50_Symmetric_PassAt3_Harness",
            "mode": "live_api",
            "status": "pending_api_keys",
            "live_frontier_llm_runs": "PENDING_API_KEYS",
            "note": "Zero frontier LLM API keys set in environment; refusing to fabricate pass@1/pass@3 scores.",
            "api_keys": api_keys,
            "tools": probe_tools(vuro_bin, node_bin),
            "configured_models": {m: PROVIDERS[m]["snapshot"] for m in models},
            "configured_langs": langs,
        }
        (out_dir / "live_summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
        return (0 if allow_pending else 2), summary

    tasks = json.loads((repo_root / "targets/migrate/vuroeval_50/tasks_50.json").read_text(encoding="utf-8"))["tasks"][:limit]
    llms_txt = (repo_root / "docs/llms.txt").read_text(encoding="utf-8")
    jsonl_path = out_dir / "live_transcript.jsonl"
    per_cell: dict[str, dict] = {}

    with tempfile.TemporaryDirectory(prefix="vuroeval_live_") as td, jsonl_path.open("a", encoding="utf-8") as jf:
        tmp = pathlib.Path(td)
        for model in active_models:
            snap = PROVIDERS[model]["snapshot"]
            for lang in langs:
                key = f"{model}:{lang}"
                p1, p3, sec_defects, tok_sum = 0, 0, 0, 0
                sys_prompt = llms_txt if lang == "vuro" else LANG_CARDS[lang]
                for task in tasks:
                    exp_norm = normalize_expected(task["expected"], task["ret_ty"])
                    user_msg = f"Task {task['id']} ({task['title']}):\n{task['prompt']}\nReturn ONLY a single fenced code block."
                    messages = [{"role": "user", "content": user_msg}]
                    prompt_sha = hashlib.sha256((sys_prompt + user_msg).encode("utf-8")).hexdigest()
                    passed = False
                    for attempt in range(1, 4):
                        raw_resp, p_tok, c_tok = call_frontier_api(model, sys_prompt, messages)
                        code = extract_code_block(raw_resp)
                        res = evaluate_candidate(lang, code, task, vuro_bin, node_bin, tmp)
                        tok_sum += p_tok + c_tok
                        if res["security_defect_detected"]:
                            sec_defects += 1
                        rec = {
                            "timestamp_utc": utc_now(),
                            "run_mode": "live_api",
                            "model_id": model,
                            "model_snapshot": snap,
                            "lang": lang,
                            "task_id": task["id"],
                            "attempt": attempt,
                            "prompt_sha256": prompt_sha,
                            "prompt_tokens": p_tok,
                            "completion_tokens": c_tok,
                            "total_tokens": p_tok + c_tok,
                            "compile_ms": res["compile_ms"],
                            "compiler_status": res["compiler_status"],
                            "compiler_diag_codes": res["compiler_diag_codes"],
                            "oracle_pass": res["oracle_pass"],
                            "security_defect_detected": res["security_defect_detected"],
                            "observed_output": res["observed_output"],
                            "expected_output": exp_norm,
                            "raw_code": code,
                            "raw_diagnostic": res["raw_diagnostic"],
                        }
                        jf.write(json.dumps(rec) + "\n")
                        jf.flush()
                        if res["oracle_pass"]:
                            if attempt == 1:
                                p1 += 1
                            p3 += 1
                            passed = True
                            break
                        messages.append({"role": "assistant", "content": raw_resp})
                        messages.append({"role": "user", "content": f"Compiler/Oracle feedback:\n{res['raw_diagnostic']}\nFix and return ONLY a fenced code block."})
                    _ = passed
                per_cell[key] = {
                    "tasks": len(tasks),
                    "pass_at_1": round(p1 / max(1, len(tasks)), 4),
                    "pass_at_3": round(p3 / max(1, len(tasks)), 4),
                    "security_defects": sec_defects,
                    "total_tokens": tok_sum,
                }

    summary = {
        "suite": "VuroEval-50_Symmetric_PassAt3_Harness",
        "mode": "live_api",
        "status": "ok",
        "live_frontier_llm_runs": "EXECUTED",
        "api_keys": api_keys,
        "tools": probe_tools(vuro_bin, node_bin),
        "results": per_cell,
        "transcript_path": str(jsonl_path),
    }
    (out_dir / "live_summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return 0, summary


def main() -> int:
    ap = argparse.ArgumentParser(description="Symmetric pass@3 4-LLM x 4-Language VuroEval-50 Harness.")
    ap.add_argument("--repo-root", default=str(pathlib.Path(__file__).resolve().parents[3]))
    ap.add_argument("--vuro", default=None)
    ap.add_argument("--node", default="node")
    ap.add_argument("--out-dir", required=True)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--live", action="store_true")
    ap.add_argument("--allow-pending", action="store_true")
    ap.add_argument("--models", default="claude,gpt,gemini,deepseek")
    ap.add_argument("--langs", default="vuro,ts,rust,zig")
    ap.add_argument("--limit", type=int, default=50)
    args = ap.parse_args()

    repo_root = pathlib.Path(args.repo_root).resolve()
    vuro_bin = pathlib.Path(args.vuro) if args.vuro else repo_root / "platform/vuro_cli_web_compiler/target/release/vuro"
    out_dir = pathlib.Path(args.out_dir)

    if args.self_test:
        summary = run_self_test(repo_root, vuro_bin, args.node, out_dir)
        print(json.dumps(summary, indent=2))
        return 0
    if args.live:
        rc, summary = run_live(
            repo_root, vuro_bin, args.node, out_dir,
            [m.strip() for m in args.models.split(",") if m.strip()],
            [l.strip() for l in args.langs.split(",") if l.strip()],
            args.limit, args.allow_pending,
        )
        print(json.dumps(summary, indent=2))
        return rc
    ap.error("specify --self-test or --live")
    return 2


if __name__ == "__main__":
    sys.exit(main())
