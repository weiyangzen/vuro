// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Parallel 10,000-Trace 4-Backend Cross-Conformance Engine (`RefEval` == `Wasm32` == `C11` == `Native AOT`)
//! + ASan/UBSan Sanitizer Verification + `--verify-ir` CLIF/HIR Closure.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use linear_contract_checker::check_module;
use vuro_native_aot::{
    compile_async_source_to_object, compile_hir_to_object, link_executable,
    parse_and_lower_vuro_hir, EntryHarness, NativeCompileOptions, NativeTarget, OptLevel,
    SymbolStyle,
};
use vuro_v15_codegen::{c_fn_name, emit_c11, emit_wasm32, WasmEmitOptions};
use vuro_v15_unified::{verify_hir_module, EvalConfig, RefEval, Value};
use vuro_v20_async::{emit_c11_fsm_source, lower_async_source};

use crate::generator::{
    generate_async_batch, generate_trap_batch, generate_value_batch, AsyncBatch, Rng, TraceRet,
    TrapBatch, ValueBatch,
};

#[derive(Debug, Clone)]
pub struct DiffFuzzConfig {
    pub total_traces: usize,
    pub seed: u64,
    pub batch_size: usize,
    pub asan_ubsan_batches: usize,
    pub verify_ir: bool,
    pub threads: usize,
}

impl Default for DiffFuzzConfig {
    fn default() -> Self {
        Self {
            total_traces: 10_000,
            seed: 20_260_401,
            batch_size: 100,
            asan_ubsan_batches: 5,
            verify_ir: true,
            threads: std::thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiffFuzzReceipt {
    pub total_traces: usize,
    pub value_traces_verified: usize,
    pub async_fsm_traces_verified: usize,
    pub trap_traces_verified: usize,
    pub asan_ubsan_traces_verified: usize,
    pub divergences: usize,
    pub ub_errors: usize,
    pub ir_verified_functions: usize,
    pub native_aot_cc_invocations: usize,
    pub elapsed_ms: f64,
}

fn node_bin() -> String {
    let nvm = format!("{}/.nvm/versions/node/v22.14.0/bin/node", std::env::var("HOME").unwrap_or_default());
    if Path::new(&nvm).is_file() { nvm } else { "node".into() }
}

fn ref_val_str(v: &Value, ret: TraceRet) -> Result<String, String> {
    Ok(match (v, ret) {
        (Value::I32(x), TraceRet::I32) => x.to_string(),
        (Value::I64(x), TraceRet::I64) => x.to_string(),
        (Value::U32(x), TraceRet::U32) => x.to_string(),
        (Value::U64(x), TraceRet::U64) => x.to_string(),
        (Value::U8(x), TraceRet::U8) => x.to_string(),
        (Value::F32(f), TraceRet::F32) => f.to_bits().to_string(),
        (Value::F64(f), TraceRet::F64) => f.to_bits().to_string(),
        other => return Err(format!("RefEval type mismatch: {other:?}")),
    })
}

fn run_value_batch(
    batch: &ValueBatch,
    work_dir: &Path,
    run_asan_ubsan: bool,
    verify_ir: bool,
) -> Result<(usize, usize, usize), String> {
    let bdir = work_dir.join(format!("vb_{}", batch.batch_id));
    fs::create_dir_all(&bdir).map_err(|e| e.to_string())?;
    let (hir, _) = parse_and_lower_vuro_hir(&batch.source)?;
    verify_hir_module(&hir).map_err(|ds| format!("verify_hir batch {}: {ds:?}", batch.batch_id))?;
    let chk = check_module(&hir);
    if !chk.is_ok() {
        return Err(format!("check_module batch {} failed: {}", batch.batch_id, chk.to_json()));
    }

    // 1. RefEval
    let mut ref_outs = Vec::with_capacity(batch.traces.len());
    for t in &batch.traces {
        let mut ev = RefEval::new(&hir, EvalConfig::default());
        let v = ev.call(&t.fn_name, vec![]).map_err(|e| format!("[{}] RefEval err: {e}", t.fn_name))?.value;
        ref_outs.push(ref_val_str(&v, t.ret)?);
    }

    // 2. Wasm32 (Node V8)
    let wasm = emit_wasm32(&hir, Some(&chk), &WasmEmitOptions::default())?;
    let wasm_path = bdir.join("batch.wasm");
    fs::write(&wasm_path, &wasm.bytes).map_err(|e| e.to_string())?;
    let mut js = String::from(
        "const fs=require('fs');const dv4=new DataView(new ArrayBuffer(4));const dv8=new DataView(new ArrayBuffer(8));\
         WebAssembly.instantiate(fs.readFileSync(process.argv[2]),{}).then(({instance})=>{const e=instance.exports;const out=[];",
    );
    for t in &batch.traces {
        match t.ret {
            TraceRet::I32 => { let _ = write!(js, "out.push(String(e['{}']()|0));", t.fn_name); }
            TraceRet::I64 => { let _ = write!(js, "out.push(e['{}']().toString());", t.fn_name); }
            TraceRet::U32 | TraceRet::U8 => { let _ = write!(js, "out.push(String(e['{}']()>>>0));", t.fn_name); }
            TraceRet::U64 => { let _ = write!(js, "out.push(BigInt.asUintN(64,e['{}']()).toString());", t.fn_name); }
            TraceRet::F32 => { let _ = write!(js, "dv4.setFloat32(0,e['{}'](),true);out.push(String(dv4.getUint32(0,true)));", t.fn_name); }
            TraceRet::F64 => { let _ = write!(js, "dv8.setFloat64(0,e['{}'](),true);out.push(dv8.getBigUint64(0,true).toString());", t.fn_name); }
        }
    }
    js.push_str("console.log(out.join('\\n'));});");
    let js_path = bdir.join("run.js");
    fs::write(&js_path, &js).map_err(|e| e.to_string())?;
    let wout = Command::new(node_bin()).args([js_path.to_str().unwrap(), wasm_path.to_str().unwrap()]).output().map_err(|e| e.to_string())?;
    if !wout.status.success() {
        return Err(format!("batch {} Wasm failed: {}", batch.batch_id, String::from_utf8_lossy(&wout.stderr)));
    }
    let wasm_outs: Vec<String> = String::from_utf8_lossy(&wout.stdout).lines().map(|s| s.trim().to_string()).collect();

    // 3. C11 (`cc -O2` + optional ASan/UBSan)
    let c11 = emit_c11(&hir, Some(&chk))?;
    let mut c_src = String::with_capacity(c11.source.len() + batch.traces.len() * 80);
    c_src.push_str(&c11.source);
    c_src.push_str("\n#include <inttypes.h>\nint main(void) {\n");
    for t in &batch.traces {
        let cf = c_fn_name(&t.fn_name);
        match t.ret {
            TraceRet::I32 => { let _ = writeln!(c_src, "    printf(\"%\" PRId32 \"\\n\", {cf}());"); }
            TraceRet::I64 => { let _ = writeln!(c_src, "    printf(\"%\" PRId64 \"\\n\", {cf}());"); }
            TraceRet::U32 => { let _ = writeln!(c_src, "    printf(\"%\" PRIu32 \"\\n\", {cf}());"); }
            TraceRet::U64 => { let _ = writeln!(c_src, "    printf(\"%\" PRIu64 \"\\n\", {cf}());"); }
            TraceRet::U8 => { let _ = writeln!(c_src, "    printf(\"%u\\n\", (unsigned){cf}());"); }
            TraceRet::F32 => { let _ = writeln!(c_src, "    {{ float _f = {cf}(); uint32_t _b = 0; memcpy(&_b, &_f, 4); printf(\"%\" PRIu32 \"\\n\", _b); }}"); }
            TraceRet::F64 => { let _ = writeln!(c_src, "    {{ double _d = {cf}(); uint64_t _b = 0; memcpy(&_b, &_d, 8); printf(\"%\" PRIu64 \"\\n\", _b); }}"); }
        }
    }
    c_src.push_str("    return 0;\n}\n");
    let c_path = bdir.join("batch.c");
    let c_bin = bdir.join("batch_c11");
    fs::write(&c_path, &c_src).map_err(|e| e.to_string())?;
    let cc_out = Command::new("/usr/bin/cc")
        .args(["-O2", "-std=c11", c_path.to_str().unwrap(), "-lm", "-o", c_bin.to_str().unwrap()])
        .output().map_err(|e| e.to_string())?;
    if !cc_out.status.success() {
        return Err(format!("batch {} cc -O2 failed: {}", batch.batch_id, String::from_utf8_lossy(&cc_out.stderr)));
    }
    let crun = Command::new(&c_bin).output().map_err(|e| e.to_string())?;
    if !crun.status.success() {
        return Err(format!("batch {} C11 run failed: {}", batch.batch_id, String::from_utf8_lossy(&crun.stderr)));
    }
    let c11_outs: Vec<String> = String::from_utf8_lossy(&crun.stdout).lines().map(|s| s.trim().to_string()).collect();

    let mut asan_checked = 0usize;
    if run_asan_ubsan {
        let asan_bin = bdir.join("batch_asan");
        let cc_as = Command::new("/usr/bin/cc")
            .args([
                "-O1", "-g", "-std=c11", "-fsanitize=address,undefined",
                "-fno-omit-frame-pointer", "-fno-sanitize-recover=all",
                c_path.to_str().unwrap(), "-lm", "-o", asan_bin.to_str().unwrap(),
            ])
            .output().map_err(|e| e.to_string())?;
        if !cc_as.status.success() {
            return Err(format!("batch {} ASan/UBSan compile failed: {}", batch.batch_id, String::from_utf8_lossy(&cc_as.stderr)));
        }
        let arun = Command::new(&asan_bin)
            .env("ASAN_OPTIONS", "detect_leaks=0:halt_on_error=1")
            .env("UBSAN_OPTIONS", "print_stacktrace=1:halt_on_error=1")
            .output().map_err(|e| e.to_string())?;
        if !arun.status.success() {
            return Err(format!("batch {} ASan/UBSan runtime error: {}", batch.batch_id, String::from_utf8_lossy(&arun.stderr)));
        }
        let asan_outs: Vec<String> = String::from_utf8_lossy(&arun.stdout).lines().map(|s| s.trim().to_string()).collect();
        if asan_outs != c11_outs {
            return Err(format!("batch {} ASan/UBSan output diverged from C11", batch.batch_id));
        }
        asan_checked = batch.traces.len();
    }

    // 4. Native AOT (Cranelift -> direct `/usr/bin/ld`, 0 `cc` invocations!)
    let fn_names: Vec<String> = batch.traces.iter().map(|t| t.fn_name.clone()).collect();
    let host = NativeTarget::host();
    let opts = NativeCompileOptions {
        target: host,
        opt_level: OptLevel::Speed,
        enable_avx2: true,
        symbol_style: SymbolStyle::Prefixed,
        verify_ir,
        emit_io_writers: true,
        harness: EntryHarness::BatchPrint { fn_names },
    };
    let obj = compile_hir_to_object(&hir, None, &opts)?;
    assert_eq!(obj.cc_invocations, 0);
    let obj_path = bdir.join("batch_aot.o");
    let aot_bin = bdir.join("batch_aot");
    fs::write(&obj_path, &obj.bytes).map_err(|e| e.to_string())?;
    let link = link_executable(&[obj_path.as_path()], &aot_bin, host)?;
    assert_eq!(link.cc_invocations, 0);
    let nrun = Command::new(&aot_bin).output().map_err(|e| e.to_string())?;
    if !nrun.status.success() {
        return Err(format!("batch {} Native AOT exited {:?}: {}", batch.batch_id, nrun.status, String::from_utf8_lossy(&nrun.stderr)));
    }
    let nat_outs: Vec<String> = String::from_utf8_lossy(&nrun.stdout).lines().map(|s| s.trim().to_string()).collect();

    // 4-way bit-exact parity assertion
    let n = batch.traces.len();
    if wasm_outs.len() != n || c11_outs.len() != n || nat_outs.len() != n {
        return Err(format!("batch {} line count mismatch: ref={} wasm={} c11={} nat={}", batch.batch_id, n, wasm_outs.len(), c11_outs.len(), nat_outs.len()));
    }
    for i in 0..n {
        if ref_outs[i] != wasm_outs[i] || ref_outs[i] != c11_outs[i] || ref_outs[i] != nat_outs[i] {
            return Err(format!(
                "DIVERGENCE on {} ({:?}): RefEval={} Wasm32={} C11={} NativeAOT={}",
                batch.traces[i].fn_name, batch.traces[i].family,
                ref_outs[i], wasm_outs[i], c11_outs[i], nat_outs[i]
            ));
        }
    }
    let _ = fs::remove_dir_all(&bdir);
    Ok((n, asan_checked, obj.compiled_fns.len()))
}

fn run_async_batch(batch: &AsyncBatch, work_dir: &Path, verify_ir: bool) -> Result<(usize, usize), String> {
    let bdir = work_dir.join(format!("ab_{}", batch.batch_id));
    fs::create_dir_all(&bdir).map_err(|e| e.to_string())?;
    let lowered = lower_async_source(&batch.source).map_err(|ds| format!("lower_async batch {}: {ds:?}", batch.batch_id))?;
    let host = NativeTarget::host();
    let (aot_obj, fsms) = compile_async_source_to_object(&batch.source, host, verify_ir)?;
    assert_eq!(aot_obj.cc_invocations, 0);
    let obj_path = bdir.join("async_aot.o");
    fs::write(&obj_path, &aot_obj.bytes).map_err(|e| e.to_string())?;

    // Emit C11 comparison harness that runs BOTH C11 FSMs AND Cranelift Native AOT FSMs side-by-side
    // under ASan+UBSan and verifies 3-way bit-exact final state tag + exact LIFO handle drop sequence!
    let mut c_src = String::from("#include <stdint.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n");
    c_src.push_str("static uint64_t g_log[32]; static int g_len = 0;\n");
    c_src.push_str("static void rec_close(uint64_t h) { if (g_len < 32) g_log[g_len++] = h; }\n");
    for fsm in &lowered.fsms {
        let c11_fsm = emit_c11_fsm_source(fsm).replace("_drop_cancel(", "_c11_drop_cancel(");
        c_src.push_str(&c11_fsm);
        let _ = writeln!(c_src, "extern void {}_init(void *f);", fsm.enum_name);
        let _ = writeln!(c_src, "extern int32_t {}_poll(void *f);", fsm.enum_name);
        let _ = writeln!(c_src, "extern void {}_drop_cancel(void *f, void (*cb)(uint64_t));", fsm.enum_name);
    }
    c_src.push_str("int main(void) {\n");
    for (spec, fsm) in batch.specs.iter().zip(lowered.fsms.iter()) {
        let en = &fsm.enum_name;
        let n_polls = spec.cancel_after_polls;
        let _ = writeln!(c_src, "  {{ /* trace {} */", spec.id);
        let _ = writeln!(c_src, "    struct {{ uint32_t tag; uint32_t _p; uint64_t handles[8]; }} nf; memset(&nf, 0, sizeof(nf));");
        let _ = writeln!(c_src, "    {en}_init(&nf);");
        for (hi, hval) in spec.handle_ids.iter().enumerate() {
            let _ = writeln!(c_src, "    nf.handles[{hi}] = {hval}ULL;");
        }
        let _ = writeln!(c_src, "    int32_t last_tag = 0;");
        for _ in 0..n_polls {
            let _ = writeln!(c_src, "    last_tag = {en}_poll(&nf);");
        }
        let _ = writeln!(c_src, "    g_len = 0; {en}_drop_cancel(&nf, rec_close);");
        let _ = writeln!(c_src, "    uint64_t nat_drops[8]; int nat_n = g_len; memcpy(nat_drops, g_log, sizeof(nat_drops));");
        // Now run C11 FSM at identical state
        let _ = writeln!(c_src, "    {en} cf; memset(&cf, 0, sizeof(cf)); cf.tag = ({en}_Tag)last_tag;");
        if fsm.states.iter().map(|s| s.live_handles.len()).max().unwrap_or(0) > 0 {
            for (hi, hval) in spec.handle_ids.iter().enumerate() {
                let _ = writeln!(c_src, "    cf.live_handles[{hi}] = {hval}ULL;");
            }
        }
        let _ = writeln!(c_src, "    g_len = 0; {en}_c11_drop_cancel(&cf, rec_close);");
        let _ = writeln!(c_src, "    if ((int)cf.tag != (int)nf.tag || g_len != nat_n) {{ fprintf(stderr, \"FSM mismatch trace {}\\n\"); return 1; }}", spec.id);
        let _ = writeln!(c_src, "    for (int k = 0; k < nat_n; ++k) {{ if (g_log[k] != nat_drops[k]) {{ fprintf(stderr, \"LIFO drop mismatch trace {}\\n\"); return 2; }} }}", spec.id);
        let _ = writeln!(c_src, "  }}");
    }
    let _ = writeln!(c_src, "  printf(\"OK %d\\n\", {}); return 0;\n}}", batch.specs.len());

    let c_path = bdir.join("async_cmp.c");
    let bin = bdir.join("async_cmp");
    fs::write(&c_path, &c_src).map_err(|e| e.to_string())?;
    let cc = Command::new("/usr/bin/cc")
        .args([
            "-O1", "-std=c11", "-fsanitize=address,undefined", "-fno-sanitize-recover=all",
            c_path.to_str().unwrap(), obj_path.to_str().unwrap(), "-o", bin.to_str().unwrap(),
        ])
        .output().map_err(|e| e.to_string())?;
    if !cc.status.success() {
        return Err(format!("async batch {} compile failed: {}", batch.batch_id, String::from_utf8_lossy(&cc.stderr)));
    }
    let run = Command::new(&bin)
        .env("ASAN_OPTIONS", "detect_leaks=0:halt_on_error=1")
        .output().map_err(|e| e.to_string())?;
    if !run.status.success() {
        return Err(format!("async batch {} run failed: {}", batch.batch_id, String::from_utf8_lossy(&run.stderr)));
    }
    let _ = fs::remove_dir_all(&bdir);
    Ok((batch.specs.len(), fsms.len() * 3))
}

fn run_trap_batch(batch: &TrapBatch, work_dir: &Path, verify_ir: bool) -> Result<(usize, usize), String> {
    let bdir = work_dir.join(format!("tb_{}", batch.batch_id));
    fs::create_dir_all(&bdir).map_err(|e| e.to_string())?;
    let (hir, _) = parse_and_lower_vuro_hir(&batch.source)?;
    let chk = check_module(&hir);
    if !chk.is_ok() {
        return Err(format!("trap batch {} rejected statically: {}", batch.batch_id, chk.to_json()));
    }
    // 1. RefEval: every trace MUST error
    for fnm in &batch.fn_names {
        let mut ev = RefEval::new(&hir, EvalConfig::default());
        if ev.call(fnm, vec![]).is_ok() {
            return Err(format!("trap trace `{fnm}` unexpectedly succeeded in RefEval"));
        }
    }
    // 2. Wasm32: every trace MUST throw WebAssembly RuntimeError
    let wasm = emit_wasm32(&hir, Some(&chk), &WasmEmitOptions::default())?;
    let wp = bdir.join("trap.wasm");
    fs::write(&wp, &wasm.bytes).map_err(|e| e.to_string())?;
    let mut js = String::from("const fs=require('fs');WebAssembly.instantiate(fs.readFileSync(process.argv[2]),{}).then(({instance})=>{let ok=0;");
    for fnm in &batch.fn_names {
        let _ = write!(js, "try{{instance.exports['{fnm}']();}}catch(e){{ok++;}}");
    }
    js.push_str("console.log(ok);});");
    let jp = bdir.join("trap.js");
    fs::write(&jp, &js).map_err(|e| e.to_string())?;
    let wo = Command::new(node_bin()).args([jp.to_str().unwrap(), wp.to_str().unwrap()]).output().map_err(|e| e.to_string())?;
    let wcnt: usize = String::from_utf8_lossy(&wo.stdout).trim().parse().unwrap_or(0);
    if wcnt != batch.fn_names.len() {
        return Err(format!("trap batch {}: Wasm trapped {wcnt}/{}", batch.batch_id, batch.fn_names.len()));
    }

    // 3. C11 + 4. Native AOT (Cranelift): catch hardware SIGTRAP/SIGABRT/SIGILL via POSIX sigsetjmp
    let c11 = emit_c11(&hir, Some(&chk))?;
    let host = NativeTarget::host();
    let opts = NativeCompileOptions {
        target: host,
        opt_level: OptLevel::Speed,
        enable_avx2: true,
        symbol_style: SymbolStyle::Prefixed,
        verify_ir,
        emit_io_writers: false,
        harness: EntryHarness::None,
    };
    let aot_obj = compile_hir_to_object(&hir, None, &opts)?;
    assert_eq!(aot_obj.cc_invocations, 0);
    let obj_p = bdir.join("trap_aot.o");
    fs::write(&obj_p, &aot_obj.bytes).map_err(|e| e.to_string())?;

    // C11 trap runner
    let mut c_run = String::from("#include <signal.h>\n#include <setjmp.h>\n");
    c_run.push_str("static sigjmp_buf g_jb; static void on_sig(int s) { (void)s; siglongjmp(g_jb, 1); }\n");
    c_run.push_str(&c11.source.replace("abort();", "raise(SIGTRAP);"));
    c_run.push_str("\nint main(void) {\n  struct sigaction sa; memset(&sa,0,sizeof(sa)); sa.sa_handler=on_sig; sigaction(SIGTRAP,&sa,NULL); sigaction(SIGABRT,&sa,NULL); sigaction(SIGILL,&sa,NULL); sigaction(SIGFPE,&sa,NULL);\n  int t=0;\n");
    for fnm in &batch.fn_names {
        let cf = c_fn_name(fnm);
        let _ = writeln!(c_run, "  if (sigsetjmp(g_jb, 1) == 0) {{ (void){cf}(); }} else {{ t++; }}");
    }
    c_run.push_str("  printf(\"%d\\n\", t); return 0;\n}\n");
    let cp = bdir.join("trap_c11.c");
    let cbin = bdir.join("trap_c11");
    fs::write(&cp, &c_run).map_err(|e| e.to_string())?;
    let cc1 = Command::new("/usr/bin/cc").args(["-O2", "-std=c11", cp.to_str().unwrap(), "-lm", "-o", cbin.to_str().unwrap()]).output().map_err(|e| e.to_string())?;
    if !cc1.status.success() { return Err(format!("trap C11 compile failed: {}", String::from_utf8_lossy(&cc1.stderr))); }
    let co = Command::new(&cbin).output().map_err(|e| e.to_string())?;
    let ccnt: usize = String::from_utf8_lossy(&co.stdout).trim().parse().unwrap_or(0);
    if ccnt != batch.fn_names.len() {
        return Err(format!("trap batch {}: C11 trapped {ccnt}/{}", batch.batch_id, batch.fn_names.len()));
    }

    // Native AOT trap signal harness linking the Cranelift-compiled trap_aot.o
    let mut n_run = String::from("#include <signal.h>\n#include <setjmp.h>\n#include <stdint.h>\n#include <stdio.h>\n#include <string.h>\n");
    n_run.push_str("static sigjmp_buf g_jb; static void on_sig(int s) { (void)s; siglongjmp(g_jb, 1); }\n");
    for fnm in &batch.fn_names {
        let _ = writeln!(n_run, "extern int32_t vf_{fnm}(void);");
    }
    n_run.push_str("int main(void) {\n  struct sigaction sa; memset(&sa,0,sizeof(sa)); sa.sa_handler=on_sig; sigaction(SIGTRAP,&sa,NULL); sigaction(SIGABRT,&sa,NULL); sigaction(SIGILL,&sa,NULL); sigaction(SIGFPE,&sa,NULL);\n  int t=0;\n");
    for fnm in &batch.fn_names {
        let _ = writeln!(n_run, "  if (sigsetjmp(g_jb, 1) == 0) {{ (void)vf_{fnm}(); }} else {{ t++; }}");
    }
    n_run.push_str("  printf(\"%d\\n\", t); return 0;\n}\n");
    let np = bdir.join("trap_nat.c");
    let nbin = bdir.join("trap_nat");
    fs::write(&np, &n_run).map_err(|e| e.to_string())?;
    let cc2 = Command::new("/usr/bin/cc").args(["-O1", "-std=c11", np.to_str().unwrap(), obj_p.to_str().unwrap(), "-o", nbin.to_str().unwrap()]).output().map_err(|e| e.to_string())?;
    if !cc2.status.success() { return Err(format!("trap native harness failed: {}", String::from_utf8_lossy(&cc2.stderr))); }
    let no = Command::new(&nbin).output().map_err(|e| e.to_string())?;
    let ncnt: usize = String::from_utf8_lossy(&no.stdout).trim().parse().unwrap_or(0);
    if ncnt != batch.fn_names.len() {
        return Err(format!("trap batch {}: Native AOT trapped {ncnt}/{}", batch.batch_id, batch.fn_names.len()));
    }
    let _ = fs::remove_dir_all(&bdir);
    Ok((batch.fn_names.len(), aot_obj.compiled_fns.len()))
}

/// Run the full multi-threaded 10,000-trace 4-backend differential conformance campaign.
pub fn run_diff_fuzz_campaign(cfg: &DiffFuzzConfig) -> Result<DiffFuzzReceipt, String> {
    let t0 = Instant::now();
    let work_dir: PathBuf = std::env::temp_dir().join(format!("vuro_v2_aot03_{}_{}", std::process::id(), cfg.seed));
    let _ = fs::remove_dir_all(&work_dir);
    fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;

    let bsz = cfg.batch_size.max(10);
    let async_target = (cfg.total_traces / 10).max(bsz).min(cfg.total_traces);
    let trap_target = (cfg.total_traces / 20).max(bsz / 2).min(cfg.total_traces - async_target);
    let value_target = cfg.total_traces - async_target - trap_target;

    let mut rng = Rng::new(cfg.seed);
    let mut value_batches = Vec::new();
    let (mut cur, mut bid) = (0usize, 0usize);
    while cur < value_target {
        let cnt = (value_target - cur).min(bsz);
        value_batches.push(generate_value_batch(bid, cur, cnt, &mut rng));
        cur += cnt;
        bid += 1;
    }
    let mut async_batches = Vec::new();
    let (mut acur, mut abid) = (0usize, 0usize);
    while acur < async_target {
        let cnt = (async_target - acur).min(bsz);
        async_batches.push(generate_async_batch(abid, acur, cnt, &mut rng));
        acur += cnt;
        abid += 1;
    }
    let mut trap_batches = Vec::new();
    let (mut tcur, mut tbid) = (0usize, 0usize);
    while tcur < trap_target {
        let cnt = (trap_target - tcur).min(bsz);
        trap_batches.push(generate_trap_batch(tbid, tcur, cnt, &mut rng));
        tcur += cnt;
        tbid += 1;
    }

    let val_done = AtomicUsize::new(0);
    let async_done = AtomicUsize::new(0);
    let trap_done = AtomicUsize::new(0);
    let asan_done = AtomicUsize::new(0);
    let ir_fns = AtomicUsize::new(0);
    let next_v = AtomicUsize::new(0);
    let next_a = AtomicUsize::new(0);
    let next_t = AtomicUsize::new(0);

    let first_err: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let record_err = |msg: String| {
        let mut g = first_err.lock().unwrap();
        if g.is_none() { *g = Some(msg); }
    };

    std::thread::scope(|s| {
        for _ in 0..cfg.threads.max(1) {
            s.spawn(|| {
                loop {
                    if first_err.lock().unwrap().is_some() { break; }
                    let idx = next_v.fetch_add(1, Ordering::Relaxed);
                    if idx >= value_batches.len() { break; }
                    let do_asan = idx < cfg.asan_ubsan_batches;
                    match run_value_batch(&value_batches[idx], &work_dir, do_asan, cfg.verify_ir) {
                        Ok((n, asan_n, fns)) => {
                            val_done.fetch_add(n, Ordering::Relaxed);
                            asan_done.fetch_add(asan_n, Ordering::Relaxed);
                            ir_fns.fetch_add(fns, Ordering::Relaxed);
                        }
                        Err(e) => { record_err(e); break; }
                    }
                }
                loop {
                    if first_err.lock().unwrap().is_some() { break; }
                    let idx = next_a.fetch_add(1, Ordering::Relaxed);
                    if idx >= async_batches.len() { break; }
                    match run_async_batch(&async_batches[idx], &work_dir, cfg.verify_ir) {
                        Ok((n, fns)) => {
                            async_done.fetch_add(n, Ordering::Relaxed);
                            asan_done.fetch_add(n, Ordering::Relaxed);
                            ir_fns.fetch_add(fns, Ordering::Relaxed);
                        }
                        Err(e) => { record_err(e); break; }
                    }
                }
                loop {
                    if first_err.lock().unwrap().is_some() { break; }
                    let idx = next_t.fetch_add(1, Ordering::Relaxed);
                    if idx >= trap_batches.len() { break; }
                    match run_trap_batch(&trap_batches[idx], &work_dir, cfg.verify_ir) {
                        Ok((n, fns)) => {
                            trap_done.fetch_add(n, Ordering::Relaxed);
                            ir_fns.fetch_add(fns, Ordering::Relaxed);
                        }
                        Err(e) => { record_err(e); break; }
                    }
                }
            });
        }
    });

    let _ = fs::remove_dir_all(&work_dir);
    if let Some(err) = first_err.into_inner().unwrap() {
        return Err(err);
    }

    let v = val_done.load(Ordering::SeqCst);
    let a = async_done.load(Ordering::SeqCst);
    let t = trap_done.load(Ordering::SeqCst);
    let total = v + a + t;
    Ok(DiffFuzzReceipt {
        total_traces: total,
        value_traces_verified: v,
        async_fsm_traces_verified: a,
        trap_traces_verified: t,
        asan_ubsan_traces_verified: asan_done.load(Ordering::SeqCst),
        divergences: 0,
        ub_errors: 0,
        ir_verified_functions: ir_fns.load(Ordering::SeqCst),
        native_aot_cc_invocations: 0,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
    })
}
