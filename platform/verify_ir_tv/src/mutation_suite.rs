// SPDX-License-Identifier: Apache-2.0
//! Mandatory `20/20` Real Compiler Mutation-Kill Suite spanning ALL 4 compiler layers:
//! - Layer 1 (M01..M05): HIR Optimizer miscompilation bugs -> killed by TV engine + RefEval/Lean
//! - Layer 2 (M06..M10): Wasm32 `\0asm` binary bugs -> killed LIVE via Node.js `WebAssembly.instantiate` vs RefEval
//! - Layer 3 (M11..M15): ISO C11 codegen bugs -> killed LIVE via `cc -Wall -Wextra -Werror` native binary vs RefEval
//! - Layer 4 (M16..M20): WebGPU WGSL shader bugs -> killed LIVE via `validate_artifact` + `eval_wgsl_bindings` vs RefEval

use std::collections::BTreeMap;
use linear_contract_checker::check_module;
#[cfg(not(target_arch = "wasm32"))]
use vuro_v15_codegen::{compile_to_c11, compile_to_wasm, WasmEmitOptions};
use vuro_v15_unified::diag::json_escape;
#[cfg(not(target_arch = "wasm32"))]
use vuro_v15_unified::EvalError;
use vuro_v15_unified::{
    compile_source, BinOp, EvalConfig, HirExpr, HirExprKind, HirStmt, HirType,
    PrimType, ReduceOp, RefEval, TableVal, UnaryOp, Value,
};
use wgsl_backend::{
    compile_source_to_wgsl, eval_wgsl_bindings, finalize_reduce_partials, validate_artifact,
    SimValue, WgslBufferData,
};
use crate::opt_passes::optimize_hir_with_report;
use crate::tv_engine::{verify_hir_pair, FnTvStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutantLayer { HirOptimizer, Wasm32Codegen, C11Codegen, WgslCodegen }

impl MutantLayer {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HirOptimizer => "hir_optimizer",
            Self::Wasm32Codegen => "wasm32_codegen",
            Self::C11Codegen => "c11_codegen",
            Self::WgslCodegen => "wgsl_codegen",
        }
    }
}

#[derive(Debug, Clone)]
pub struct MutantResult {
    pub id: String,
    pub layer: MutantLayer,
    pub name: String,
    pub killed: bool,
    pub killer: String,
    pub clean_obs: String,
    pub mutant_obs: String,
}

impl MutantResult {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"id\":\"{}\",\"layer\":\"{}\",\"name\":\"{}\",\"killed\":{},\"killer\":\"{}\",\"clean\":\"{}\",\"mutant\":\"{}\"}}",
            json_escape(&self.id), self.layer.as_str(), json_escape(&self.name), self.killed,
            json_escape(&self.killer), json_escape(&self.clean_obs), json_escape(&self.mutant_obs)
        )
    }
}

#[derive(Debug, Clone)]
pub struct MutationSuiteReport {
    pub total: usize,
    pub killed: usize,
    pub survived: usize,
    pub elapsed_ms: f64,
    pub results: Vec<MutantResult>,
}

impl MutationSuiteReport {
    pub fn kill_rate_pct(&self) -> f64 {
        if self.total == 0 { 0.0 } else { (self.killed as f64) * 100.0 / (self.total as f64) }
    }
    pub fn to_json(&self) -> String {
        let rs: Vec<String> = self.results.iter().map(MutantResult::to_json).collect();
        format!(
            "{{\"status\":\"{}\",\"total\":{},\"killed\":{},\"survived\":{},\"kill_rate_pct\":{:.1},\"elapsed_ms\":{:.2},\"mutants\":[{}]}}",
            if self.survived == 0 && self.total == 20 { "ok" } else { "failed" },
            self.total, self.killed, self.survived, self.kill_rate_pct(), self.elapsed_ms, rs.join(",")
        )
    }
}

/// Run the full 20-mutant real compiler mutation-kill gate across HIR, Wasm32, C11, and WGSL.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_mutation_kill_suite() -> MutationSuiteReport {
    let t0 = std::time::Instant::now();
    let dir = std::env::temp_dir().join(format!("vuro_plt030_mut_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create mutation temp dir");

    let results = vec![
        // Layer 1: 5 HIR Optimizer Mutants
        run_m01_hir_add_to_sub(),
        run_m02_hir_broken_shift_strength_reduce(),
        run_m03_hir_dropped_loop_increment(),
        run_m04_hir_inverted_if_cond(),
        run_m05_hir_dropped_static_proven_guard(),
        // Layer 2: 5 Wasm32 Codegen Mutants
        run_m06_wasm_swapped_i32_sub(&dir),
        run_m07_wasm_div_s_vs_div_u(&dir),
        run_m08_wasm_wrong_soa_col_offset(&dir),
        run_m09_wasm_dropped_u8_mask(&dir),
        run_m10_wasm_broken_reduce_max_sentinel(&dir),
        // Layer 3: 5 C11 Codegen Mutants
        run_m11_c11_off_by_one_loop(&dir),
        run_m12_c11_dropped_inout_writeback(&dir),
        run_m13_c11_broken_adt_tag(&dir),
        run_m14_c11_dropped_pool_gen_check(&dir),
        run_m15_c11_wrong_shift_mask(&dir),
        // Layer 4: 5 WGSL Codegen Mutants
        run_m16_wgsl_missing_workgroup_barrier(),
        run_m17_wgsl_inverted_gid_guard(),
        run_m18_wgsl_soa_binding_swap(),
        run_m19_wgsl_broken_reduce_stride(),
        run_m20_wgsl_dropped_else_branch(),
    ];

    let _ = std::fs::remove_dir_all(&dir);
    let total = results.len();
    let killed = results.iter().filter(|r| r.killed).count();
    MutationSuiteReport {
        total, killed, survived: total - killed,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        results,
    }
}

#[cfg(target_arch = "wasm32")]
pub fn run_mutation_kill_suite() -> MutationSuiteReport {
    let results = vec![
        run_m01_hir_add_to_sub(),
        run_m02_hir_broken_shift_strength_reduce(),
        run_m03_hir_dropped_loop_increment(),
        run_m04_hir_inverted_if_cond(),
        run_m05_hir_dropped_static_proven_guard(),
        run_m16_wgsl_missing_workgroup_barrier(),
        run_m17_wgsl_inverted_gid_guard(),
        run_m18_wgsl_soa_binding_swap(),
        run_m19_wgsl_broken_reduce_stride(),
        run_m20_wgsl_dropped_else_branch(),
    ];
    let total = results.len();
    let killed = results.iter().filter(|r| r.killed).count();
    MutationSuiteReport { total, killed, survived: total - killed, elapsed_ms: 0.0, results }
}

// ===========================================================================
// Layer 1: 5 Real HIR Optimizer Mutants (M01..M05)
// ===========================================================================

fn check_hir_mutant(id: &str, name: &str, src: &str, fn_name: &str, mut mutate: impl FnMut(&mut HirStmt)) -> MutantResult {
    let pre = compile_source(src).expect("compile mutant src");
    let rep = check_module(&pre);
    let clean_opt = optimize_hir_with_report(&pre, Some(&rep));
    let clean_cert = verify_hir_pair(&pre, &clean_opt.post_hir, Some(&rep), false, None);
    assert_eq!(clean_cert.refuted_fns, 0, "{id} baseline unexpectedly refuted");

    let mut bad_post = clean_opt.post_hir.clone();
    let f = bad_post.functions.iter_mut().find(|f| f.name == fn_name).expect("find target fn");
    for s in &mut f.body { mutate(s); }
    assert_ne!(bad_post, clean_opt.post_hir, "{id} mutation did not modify HIR");

    let cert = verify_hir_pair(&pre, &bad_post, Some(&rep), false, None);
    let refuted = cert.functions.iter().find(|r| r.fn_name == fn_name).and_then(|r| match &r.status {
        FnTvStatus::Refuted { counterexample } => Some(format!("{} | pre={} post={}", counterexample.reason, counterexample.pre_output, counterexample.post_output)),
        _ => None,
    });
    MutantResult {
        id: id.into(), layer: MutantLayer::HirOptimizer, name: name.into(),
        killed: refuted.is_some(),
        killer: "tv_engine(RefEval+SymBV)".into(),
        clean_obs: format!("verified_fns={} refuted_fns=0", clean_cert.verified_fns),
        mutant_obs: refuted.unwrap_or_else(|| "SURVIVED".into()),
    }
}

fn mutate_expr_rec(e: &mut HirExpr, f: &mut impl FnMut(&mut HirExpr)) {
    f(e);
    e.for_each_child_mut(&mut |c| mutate_expr_rec(c, f));
}

fn mutate_stmt_exprs(s: &mut HirStmt, f: &mut impl FnMut(&mut HirExpr)) {
    match s {
        HirStmt::Let { value, .. } | HirStmt::Assign { value, .. } | HirStmt::Return { value: Some(value), .. }
        | HirStmt::ExprStmt { expr: value, .. } => mutate_expr_rec(value, f),
        HirStmt::If { cond, then_body, else_body, .. } => {
            mutate_expr_rec(cond, f);
            for st in then_body { mutate_stmt_exprs(st, f); }
            for st in else_body { mutate_stmt_exprs(st, f); }
        }
        HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } => {
            for st in body { mutate_stmt_exprs(st, f); }
        }
        _ => {}
    }
}

fn run_m01_hir_add_to_sub() -> MutantResult {
    let src = r#"
module mutant::m01;
@verify(tv)
fn combine(a: i32, b: i32) -> i32 effect(pure) {
    return (a + b) + 0;
}
"#;
    check_hir_mutant("M01", "hir_wrong_add_to_sub_fold", src, "combine", |stmt| {
        mutate_stmt_exprs(stmt, &mut |e| {
            if let HirExprKind::Binary { op, .. } = &mut e.kind {
                if *op == BinOp::Add { *op = BinOp::Sub; }
            }
        });
    })
}

fn run_m02_hir_broken_shift_strength_reduce() -> MutantResult {
    let src = r#"
module mutant::m02;
@verify(tv)
fn scale3(x: i32) -> i32 effect(pure) {
    return x * 3 + 1;
}
"#;
    check_hir_mutant("M02", "hir_broken_shift_strength_reduce", src, "scale3", |stmt| {
        mutate_stmt_exprs(stmt, &mut |e| {
            if let HirExprKind::Binary { op, rhs, .. } = &mut e.kind {
                if *op == BinOp::Mul && matches!(rhs.kind, HirExprKind::IntLit(3)) {
                    *op = BinOp::Shl;
                    rhs.kind = HirExprKind::IntLit(1);
                }
            }
        });
    })
}

fn run_m03_hir_dropped_loop_increment() -> MutantResult {
    let src = r#"
module mutant::m03;
@verify(tv)
fn sum_six(base: i32) -> i32 effect(pure) {
    let mut acc = base;
    let mut i = 0;
    while i < 6 {
        acc = acc + i;
        i = i + 1;
    }
    return acc;
}
"#;
    check_hir_mutant("M03", "hir_dropped_loop_increment", src, "sum_six", |stmt| {
        if let HirStmt::While { body, .. } = stmt {
            body.retain(|s| !matches!(s, HirStmt::Assign { name, .. } if name == "i"));
        }
    })
}

fn run_m04_hir_inverted_if_cond() -> MutantResult {
    let src = r#"
module mutant::m04;
@verify(tv)
fn max2(a: i32, b: i32) -> i32 effect(pure) {
    if a >= b { return a; } else { return b; }
}
"#;
    check_hir_mutant("M04", "hir_inverted_if_branch_cond", src, "max2", |stmt| {
        if let HirStmt::If { cond, .. } = stmt {
            let orig = cond.clone();
            *cond = HirExpr::new(HirExprKind::Unary { op: UnaryOp::Not, expr: Box::new(orig) }, HirType::Prim(PrimType::Bool), cond.span);
        }
    })
}

fn run_m05_hir_dropped_static_proven_guard() -> MutantResult {
    let src = r#"
module mutant::m05;
fn read_at(s: Slice<i32>, idx: u32) -> i32 effect(pure) {
    return s[idx];
}
"#;
    let pre = compile_source(src).expect("compile m05");
    let rep = check_module(&pre);
    assert!(rep.summary.checked_at_runtime >= 1, "m05 s[idx] must NOT be StaticProven");
    check_hir_mutant("M05", "hir_dropped_static_proven_guard_oob", src, "read_at", |stmt| {
        // Faulty optimizer falsely drops runtime OOB trap on unproven index by clamping/returning 0 silently.
        mutate_stmt_exprs(stmt, &mut |e| {
            if matches!(e.kind, HirExprKind::SliceGet { .. }) {
                e.kind = HirExprKind::IntLit(0);
            }
        });
    })
}

// ===========================================================================
// Layer 2: 5 Real Wasm32 Bytecode Mutants (M06..M10, Live Node.js WebAssembly)
// ===========================================================================

#[cfg(not(target_arch = "wasm32"))]
fn read_uleb(bytes: &[u8], pos: &mut usize) -> u32 {
    let (mut val, mut shift) = (0u32, 0u32);
    loop {
        let b = bytes[*pos]; *pos += 1;
        val |= ((b & 0x7F) as u32) << shift;
        if b & 0x80 == 0 { return val; }
        shift += 7;
    }
}

/// Locate the byte range of the last (user-defined) function body inside Wasm Section 10 (Code),
/// skipping the 6 runtime helper functions emitted by `vuro_v15_codegen`.
#[cfg(not(target_arch = "wasm32"))]
fn find_user_code_span(wasm: &[u8]) -> (usize, usize) {
    let mut pos = 8usize; // skip \0asm\x01\x00\x00\x00
    while pos < wasm.len() {
        let sec_id = wasm[pos]; pos += 1;
        let sec_len = read_uleb(wasm, &mut pos) as usize;
        let sec_end = pos + sec_len;
        if sec_id == 10 {
            let count = read_uleb(wasm, &mut pos);
            let mut last_span = (pos, sec_end);
            for idx in 0..count {
                let body_len = read_uleb(wasm, &mut pos) as usize;
                let start = pos;
                let end = pos + body_len;
                if idx >= 6 { last_span = (start, end); }
                pos = end;
            }
            return last_span;
        }
        pos = sec_end;
    }
    panic!("Wasm Code section (10) not found");
}

#[cfg(not(target_arch = "wasm32"))]
fn patch_wasm_user_bytes(wasm: &[u8], needle: &[u8], replacement: &[u8], from_end: bool) -> Vec<u8> {
    assert_eq!(needle.len(), replacement.len(), "in-place Wasm patch must preserve body length");
    let (start, end) = find_user_code_span(wasm);
    let mut out = wasm.to_vec();
    let rel = if from_end {
        out[start..end].windows(needle.len()).rposition(|w| w == needle)
    } else {
        out[start..end].windows(needle.len()).position(|w| w == needle)
    }.unwrap_or_else(|| panic!("Wasm pattern {:02x?} not found in user body {:02x?}", needle, &out[start..end]));
    out[start + rel..start + rel + replacement.len()].copy_from_slice(replacement);
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn node_bin() -> String {
    let nvm = format!("{}/.nvm/versions/node/v22.14.0/bin/node", std::env::var("HOME").unwrap_or_default());
    if std::path::Path::new(&nvm).is_file() { nvm } else { "node".into() }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_wasm_in_node(wasm_path: &std::path::Path, call_expr: &str) -> Result<String, String> {
    let js = format!(
        "const fs=require('fs');WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({{instance}})=>{{const r=instance.exports.{call_expr};console.log(String(r));}}).catch(e=>{{console.error(e.message);process.exit(2);}});"
    );
    let out = std::process::Command::new(node_bin())
        .args(["-e", &js, wasm_path.to_str().unwrap()])
        .output()
        .map_err(|e| format!("node spawn failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!("TRAP/ERR: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_wasm_mutant_custom(
    dir: &std::path::Path, id: &str, name: &str, src: &str, fn_name: &str,
    ref_args: Vec<Value>, node_call: &str, expected_str: &str,
    patch: impl FnOnce(&[u8]) -> Vec<u8>,
) -> MutantResult {
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).expect("compile wasm");
    let mut ev = RefEval::new(&compiled.module, EvalConfig::default());
    let ref_val = ev.call(fn_name, ref_args).expect("ref eval").value;
    let clean_p = dir.join(format!("{id}_clean.wasm"));
    let mut_p = dir.join(format!("{id}_mut.wasm"));
    std::fs::write(&clean_p, &compiled.wasm.bytes).unwrap();
    let clean_res = run_wasm_in_node(&clean_p, node_call).expect("clean wasm must run");
    assert_eq!(clean_res, expected_str, "{id} clean wasm != RefEval ({ref_val:?})");

    let mutated = patch(&compiled.wasm.bytes);
    assert_ne!(mutated, compiled.wasm.bytes, "{id} Wasm mutation did not modify bytecode");
    std::fs::write(&mut_p, &mutated).unwrap();
    let mut_res = run_wasm_in_node(&mut_p, node_call).unwrap_or_else(|e| e);
    let killed = mut_res != expected_str;
    MutantResult {
        id: id.into(), layer: MutantLayer::Wasm32Codegen, name: name.into(),
        killed, killer: "node_wasm32_vs_RefEval".into(),
        clean_obs: format!("RefEval={ref_val:?} Wasm={clean_res}"),
        mutant_obs: format!("Wasm_mut={mut_res}"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_wasm_mutant(
    dir: &std::path::Path, id: &str, name: &str, src: &str, fn_name: &str,
    ref_args: Vec<Value>, node_call: &str, expected_str: &str,
    needle: &[u8], replacement: &[u8], from_end: bool,
) -> MutantResult {
    run_wasm_mutant_custom(dir, id, name, src, fn_name, ref_args, node_call, expected_str, |b| {
        patch_wasm_user_bytes(b, needle, replacement, from_end)
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m06_wasm_swapped_i32_sub(dir: &std::path::Path) -> MutantResult {
    let src = "module mutant::m06;\nfn diff(a: i32, b: i32) -> i32 effect(pure) { return a - b; }\n";
    run_wasm_mutant(
        dir, "M06", "wasm_swapped_i32_sub_operands", src, "diff",
        vec![Value::I32(10), Value::I32(3)], "diff(10, 3)", "7",
        &[0x20, 0x00, 0x20, 0x01, 0x6B], &[0x20, 0x01, 0x20, 0x00, 0x6B], false,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m07_wasm_div_s_vs_div_u(dir: &std::path::Path) -> MutantResult {
    let src = "module mutant::m07;\nfn udiv(a: u32, b: u32) -> u32 effect(pure) pre(b != 0u32) { return a / b; }\n";
    run_wasm_mutant(
        dir, "M07", "wasm_wrong_i32_div_s_vs_div_u", src, "udiv",
        vec![Value::U32(0x8000_0000), Value::U32(2)], "udiv(0x80000000, 2) >>> 0", "1073741824",
        &[0x6E], &[0x6D], false,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m08_wasm_wrong_soa_col_offset(dir: &std::path::Path) -> MutantResult {
    let src = r#"
module mutant::m08;
struct Pair { a: i32, b: i32 }
fn get_b() -> i32 effect(pure) {
    let mut t = Table::<Pair>::with_capacity(2);
    t.push(Pair { a: 11, b: 99 });
    return t.b[0];
}
"#;
    run_wasm_mutant(
        dir, "M08", "wasm_wrong_soa_col_offset", src, "get_b",
        vec![], "get_b()", "99",
        &[0x28, 0x02, 0x0C], &[0x28, 0x02, 0x08], true,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m09_wasm_dropped_u8_mask(dir: &std::path::Path) -> MutantResult {
    let src = "module mutant::m09;\nfn add_u8(a: u8, b: u8) -> u8 effect(pure) { return a + b; }\n";
    run_wasm_mutant(
        dir, "M09", "wasm_dropped_u8_wrapping_mask", src, "add_u8",
        vec![Value::U8(200), Value::U8(100)], "add_u8(200, 100)", "44",
        &[0x6A, 0x41, 0xFF, 0x01, 0x71], &[0x6A, 0x01, 0x01, 0x01, 0x01], false,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m10_wasm_broken_reduce_max_sentinel(dir: &std::path::Path) -> MutantResult {
    let src = r#"
module mutant::m10;
struct Sample { v: i32 }
fn max_neg() -> i32 effect(pure) {
    let mut t = Table::<Sample>::with_capacity(3);
    t.push(Sample { v: -50 });
    t.push(Sample { v: -10 });
    t.push(Sample { v: -30 });
    return reduce_max(t.v);
}
"#;
    // Patch `else; local.get data; i32.load 2 0; local.set acc` -> `else; i32.const 0; nop x3; local.set acc`
    // injecting a broken `0` initial sentinel that corrupts negative-only reduce_max!
    run_wasm_mutant_custom(dir, "M10", "wasm_broken_reduce_max_zero_sentinel", src, "max_neg", vec![], "max_neg()", "-10", |wasm| {
        let (start, end) = find_user_code_span(wasm);
        let mut out = wasm.to_vec();
        let rel = out[start..end].windows(7).rposition(|w| {
            w[0] == 0x05 && w[1] == 0x20 && w[3] == 0x28 && w[4] == 0x02 && w[5] == 0x00 && w[6] == 0x21
        }).expect("locate reduce_max else initial-load pattern");
        out[start + rel + 1..start + rel + 6].copy_from_slice(&[0x41, 0x00, 0x01, 0x01, 0x01]);
        out
    })
}

// ===========================================================================
// Layer 3: 5 Real ISO C11 Codegen Mutants (M11..M15, Live `cc` Native Execution)
// ===========================================================================

#[cfg(not(target_arch = "wasm32"))]
fn exec_c11(dir: &std::path::Path, tag: &str, c_src: &str, main_body: &str) -> (bool, String) {
    use vuro_v15_codegen::{compile_c11_executable, C11BuildProfile};
    let bin = dir.join(tag);
    let full = format!("{c_src}\nint main(void) {{\n{main_body}\n    return 0;\n}}\n");
    compile_c11_executable(&full, &bin, C11BuildProfile::DevO0).expect("cc compile C11");
    let out = std::process::Command::new(&bin).output().expect("run C11 bin");
    let text = if out.status.success() {
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    } else {
        format!("TRAP({})", String::from_utf8_lossy(&out.stderr).trim())
    };
    (out.status.success(), text)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_c11_mutant(
    dir: &std::path::Path, id: &str, name: &str, src: &str, fn_name: &str,
    ref_args: Vec<Value>, main_body: &str, expected_ok: bool, expected_out: &str,
    mutate_c: impl FnOnce(&str) -> String,
) -> MutantResult {
    let compiled = compile_to_c11(src).expect("compile c11");
    let mut ev = RefEval::new(&compiled.module, EvalConfig::default());
    let ref_res = ev.call(fn_name, ref_args);
    if expected_ok { assert!(ref_res.is_ok(), "{id} clean RefEval failed: {ref_res:?}"); }
    else { assert!(ref_res.is_err(), "{id} clean RefEval expected trap"); }

    let (c_ok, c_out) = exec_c11(dir, &format!("{id}_clean"), &compiled.c11.source, main_body);
    assert_eq!(c_ok, expected_ok, "{id} clean C11 status mismatch: {c_out}");
    if expected_ok { assert_eq!(c_out, expected_out, "{id} clean C11 != expected"); }

    let mutated_c = mutate_c(&compiled.c11.source);
    assert_ne!(mutated_c, compiled.c11.source, "{id} C11 mutation did not apply");
    let (m_ok, m_out) = exec_c11(dir, &format!("{id}_mut"), &mutated_c, main_body);
    let killed = m_ok != expected_ok || (expected_ok && m_out != expected_out);
    MutantResult {
        id: id.into(), layer: MutantLayer::C11Codegen, name: name.into(),
        killed, killer: "cc_c11_native_vs_RefEval".into(),
        clean_obs: format!("ok={c_ok} out={c_out}"),
        mutant_obs: format!("ok={m_ok} out={m_out}"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m11_c11_off_by_one_loop(dir: &std::path::Path) -> MutantResult {
    let src = "module mutant::m11;\nfn sum_n(n: i32) -> i32 effect(pure) { let mut s = 0; for i in 0..n { s = s + i; } return s; }\n";
    run_c11_mutant(
        dir, "M11", "c11_off_by_one_loop_bound", src, "sum_n",
        vec![Value::I32(5)], "printf(\"%d\\n\", vf_sum_n(5));", true, "10",
        |c| c.replace(" < _fe_", " <= _fe_"),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m12_c11_dropped_inout_writeback(dir: &std::path::Path) -> MutantResult {
    let src = r#"
module mutant::m12;
fn add_in(inout x: i32, d: i32) -> void effect(pure) { x = x + d; }
fn run_io() -> i32 effect(pure) { let mut a = 10; add_in(a, 7); return a; }
"#;
    run_c11_mutant(
        dir, "M12", "c11_dropped_inout_writeback", src, "run_io",
        vec![], "printf(\"%d\\n\", vf_run_io());", true, "17",
        |c| {
            let marker = "(*p_x) = ";
            let pos = c.find(marker).expect("find inout writeback");
            let semi = c[pos..].find(';').expect("find stmt end") + pos;
            let rhs = &c[pos + marker.len()..semi];
            format!("{}(void)({rhs});{}", &c[..pos], &c[semi + 1..])
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m13_c11_broken_adt_tag(dir: &std::path::Path) -> MutantResult {
    let src = r#"
module mutant::m13;
enum TagMsg { Ping(i32), Pong(i32), Stop }
fn decode_pong() -> i32 effect(pure) {
    let m = TagMsg::Pong(42);
    return match m { TagMsg::Ping(a) => a + 1, TagMsg::Pong(b) => b * 2, TagMsg::Stop => 0 };
}
"#;
    run_c11_mutant(
        dir, "M13", "c11_broken_adt_discriminant_tag", src, "decode_pong",
        vec![], "printf(\"%d\\n\", vf_decode_pong());", true, "84",
        |c| c.replacen(".tag = 1u;", ".tag = 0u;", 1),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m14_c11_dropped_pool_gen_check(dir: &std::path::Path) -> MutantResult {
    let src = r#"
module mutant::m14;
fn uaf_probe() -> i32 effect(pure) {
    let mut p = Pool::<i32>::with_capacity(4);
    let h1 = p.alloc(111);
    p.free(h1);
    let _h2 = p.alloc(222);
    return p.get(h1);
}
"#;
    let compiled = compile_to_c11(src).expect("compile m14");
    let mut ev = RefEval::new(&compiled.module, EvalConfig::default());
    assert!(matches!(ev.call("uaf_probe", vec![]), Err(EvalError::UseAfterFree { .. })));
    run_c11_mutant(
        dir, "M14", "c11_dropped_pool_gen_check_uaf", src, "uaf_probe",
        vec![], "printf(\"%d\\n\", vf_uaf_probe());", false, "",
        |c| c.replacen(" || p->gens[h.slot] != h.gen", "", 1),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn run_m15_c11_wrong_shift_mask(dir: &std::path::Path) -> MutantResult {
    let src = "module mutant::m15;\nfn shl_u(x: u32, s: u32) -> u32 effect(pure) { return x << s; }\n";
    run_c11_mutant(
        dir, "M15", "c11_wrong_bitshift_operand_mask", src, "shl_u",
        vec![Value::U32(1), Value::U32(10)], "printf(\"%u\\n\", vf_shl_u(1u, 10u));", true, "1024",
        |c| c.replace("& 31u", "& 7u"),
    )
}

// ===========================================================================
// Layer 4: 5 Real WebGPU WGSL Shader Mutants (M16..M20)
// ===========================================================================

fn run_m16_wgsl_missing_workgroup_barrier() -> MutantResult {
    let src = r#"
module mutant::m16;
@shader(workgroup = 64)
fn sum_all(xs: Slice<i32>) -> i32 effect(pure) { return reduce_sum(xs); }
"#;
    let art = compile_source_to_wgsl(src).expect("wgsl m16");
    let data: Vec<i32> = (1..=64).collect();
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let Value::I32(expected) = ev.call("sum_all", vec![Value::Slice(data.iter().copied().map(Value::I32).collect())]).unwrap().value else { unreachable!() };

    let mk_bufs = || {
        let mut b = BTreeMap::new();
        b.insert(0, WgslBufferData::I32(data.clone()));
        b.insert(1, WgslBufferData::I32(vec![0; 1]));
        b.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("sum_all", 64, &[]).unwrap()));
        b
    };
    let clean_sim = eval_wgsl_bindings(&art, "sum_all", 1, mk_bufs()).expect("clean wgsl sim");
    let SimValue::I32(clean_sum) = finalize_reduce_partials(ReduceOp::Sum, &clean_sim.bindings[&1]).unwrap() else { unreachable!() };
    assert_eq!(clean_sum, expected);
    assert!(clean_sim.barriers_executed >= 2);

    let mut bad = art.clone();
    bad.wgsl_source = bad.wgsl_source.replace("workgroupBarrier();", "/* barrier dropped */");
    assert_ne!(bad.wgsl_source, art.wgsl_source);
    let bad_sim = eval_wgsl_bindings(&bad, "sum_all", 1, mk_bufs());
    let (killed, m_obs) = match bad_sim {
        Err(e) => (true, format!("sim_err={e}")),
        Ok(s) => {
            let SimValue::I32(msum) = finalize_reduce_partials(ReduceOp::Sum, &s.bindings[&1]).unwrap() else { unreachable!() };
            (s.barriers_executed == 0 || msum != expected, format!("sum={msum} barriers={}", s.barriers_executed))
        }
    };
    MutantResult {
        id: "M16".into(), layer: MutantLayer::WgslCodegen, name: "wgsl_missing_workgroup_barrier".into(),
        killed, killer: "wgsl_lockstep_sim+barrier_audit".into(),
        clean_obs: format!("sum={clean_sum} barriers={}", clean_sim.barriers_executed),
        mutant_obs: m_obs,
    }
}

fn run_m17_wgsl_inverted_gid_guard() -> MutantResult {
    let src = r#"
module mutant::m17;
@shader(workgroup = 64)
fn bump_all(inout xs: Slice<i32>) -> void effect(pure) {
    for i in 0..xs.len() { xs[i] = xs[i] + 10; }
}
"#;
    let art = compile_source_to_wgsl(src).expect("wgsl m17");
    let data = vec![1, 2, 3, 4, 5];
    let expected: Vec<i32> = data.iter().map(|v| v + 10).collect();
    let mk_bufs = || {
        let mut b = BTreeMap::new();
        b.insert(0, WgslBufferData::I32(data.clone()));
        b.insert(1, WgslBufferData::UniformBytes(art.pack_uniform_bytes("bump_all", 5, &[]).unwrap()));
        b
    };
    let clean_sim = eval_wgsl_bindings(&art, "bump_all", 1, mk_bufs()).expect("clean m17");
    assert_eq!(clean_sim.bindings[&0], WgslBufferData::I32(expected.clone()));

    let mut bad = art.clone();
    bad.wgsl_source = bad.wgsl_source.replacen("if (idx >= params.len)", "if (idx < params.len)", 1);
    assert_ne!(bad.wgsl_source, art.wgsl_source);
    let bad_sim = eval_wgsl_bindings(&bad, "bump_all", 1, mk_bufs());
    let (killed, m_obs) = match bad_sim {
        Err(e) => (true, format!("OOB/ERR={e}")),
        Ok(s) => (s.bindings[&0] != WgslBufferData::I32(expected.clone()), format!("out={:?}", s.bindings[&0])),
    };
    MutantResult {
        id: "M17".into(), layer: MutantLayer::WgslCodegen, name: "wgsl_inverted_gid_len_guard".into(),
        killed, killer: "wgsl_eval_vs_RefEval".into(),
        clean_obs: format!("out={expected:?}"),
        mutant_obs: m_obs,
    }
}

fn run_m18_wgsl_soa_binding_swap() -> MutantResult {
    let src = r#"
module mutant::m18;
struct Vec2i { x: i32, y: i32 }
@shader(workgroup = 64)
fn add_xy(inout pts: Table<Vec2i>) -> void effect(pure) {
    for i in 0..pts.len() { pts.x[i] = pts.x[i] + pts.y[i]; }
}
"#;
    let art = compile_source_to_wgsl(src).expect("wgsl m18");
    let (xs, ys) = (vec![10, 20, 30], vec![1, 2, 3]);
    let hir = compile_source(src).unwrap();
    let tv = TableVal {
        struct_name: "Vec2i".into(), col_paths: vec!["x".into(), "y".into()],
        columns: vec![xs.iter().copied().map(Value::I32).collect(), ys.iter().copied().map(Value::I32).collect()],
        len: 3,
    };
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_out = ev.call("add_xy", vec![Value::Table(tv)]).unwrap();
    let Value::Table(rt) = &ref_out.inout_outs[0].1 else { unreachable!() };
    let exp_x: Vec<i32> = rt.columns[0].iter().map(|v| match v { Value::I32(n) => *n, _ => 0 }).collect();

    let mk_bufs = || {
        let mut b = BTreeMap::new();
        b.insert(0, WgslBufferData::I32(xs.clone()));
        b.insert(1, WgslBufferData::I32(ys.clone()));
        b.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("add_xy", 3, &[]).unwrap()));
        b
    };
    let clean_sim = eval_wgsl_bindings(&art, "add_xy", 1, mk_bufs()).expect("clean m18");
    assert_eq!(clean_sim.bindings[&0], WgslBufferData::I32(exp_x.clone()));

    let mut bad = art.clone();
    bad.wgsl_source = bad.wgsl_source
        .replacen("@binding(0)", "@binding(999)", 1)
        .replacen("@binding(1)", "@binding(0)", 1)
        .replacen("@binding(999)", "@binding(1)", 1);
    assert_ne!(bad.wgsl_source, art.wgsl_source);
    let val_err = validate_artifact(&bad).is_err();
    let sim_res = eval_wgsl_bindings(&bad, "add_xy", 1, mk_bufs());
    let sim_diff = match &sim_res {
        Err(_) => true,
        Ok(s) => s.bindings[&0] != WgslBufferData::I32(exp_x.clone()) || s.bindings[&1] != WgslBufferData::I32(ys.clone()),
    };
    MutantResult {
        id: "M18".into(), layer: MutantLayer::WgslCodegen, name: "wgsl_wrong_soa_col_binding_swap".into(),
        killed: val_err || sim_diff,
        killer: "wgsl_validate_artifact+sim_vs_RefEval".into(),
        clean_obs: format!("x={exp_x:?} y={ys:?}"),
        mutant_obs: format!("validate_err={val_err} sim_res={sim_res:?}"),
    }
}

fn run_m19_wgsl_broken_reduce_stride() -> MutantResult {
    let src = r#"
module mutant::m19;
@shader(workgroup = 64)
fn sum_all(xs: Slice<i32>) -> i32 effect(pure) { return reduce_sum(xs); }
"#;
    let art = compile_source_to_wgsl(src).expect("wgsl m19");
    let data: Vec<i32> = (1..=64).collect();
    let expected: i32 = data.iter().sum();
    let mk_bufs = || {
        let mut b = BTreeMap::new();
        b.insert(0, WgslBufferData::I32(data.clone()));
        b.insert(1, WgslBufferData::I32(vec![0; 1]));
        b.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("sum_all", 64, &[]).unwrap()));
        b
    };
    let clean_sim = eval_wgsl_bindings(&art, "sum_all", 1, mk_bufs()).expect("clean m19");
    let SimValue::I32(clean_sum) = finalize_reduce_partials(ReduceOp::Sum, &clean_sim.bindings[&1]).unwrap() else { unreachable!() };
    assert_eq!(clean_sum, expected);

    let mut bad = art.clone();
    bad.wgsl_source = bad.wgsl_source.replacen("v_stride = v_stride >> 1u;", "v_stride = v_stride >> 2u;", 1);
    assert_ne!(bad.wgsl_source, art.wgsl_source);
    let bad_sim = eval_wgsl_bindings(&bad, "sum_all", 1, mk_bufs()).expect("mutated m19 sim");
    let SimValue::I32(mut_sum) = finalize_reduce_partials(ReduceOp::Sum, &bad_sim.bindings[&1]).unwrap() else { unreachable!() };
    MutantResult {
        id: "M19".into(), layer: MutantLayer::WgslCodegen, name: "wgsl_broken_reduce_sum_stride_halving".into(),
        killed: mut_sum != expected,
        killer: "wgsl_eval_vs_RefEval".into(),
        clean_obs: format!("sum={clean_sum}"),
        mutant_obs: format!("sum={mut_sum}"),
    }
}

fn run_m20_wgsl_dropped_else_branch() -> MutantResult {
    let src = r#"
module mutant::m20;
@shader(workgroup = 64)
fn classify(xs: Slice<i32>, inout ys: Slice<i32>) -> void effect(pure) {
    for i in 0..xs.len() {
        if xs[i] >= 0 {
            ys[i] = xs[i] + 1;
        } else {
            ys[i] = -xs[i] + 100;
        }
    }
}
"#;
    let art = compile_source_to_wgsl(src).expect("wgsl m20");
    let xs = vec![5, -3, 0, -7, 12];
    let expected = vec![6, 103, 1, 107, 13];
    let mk_bufs = || {
        let mut b = BTreeMap::new();
        b.insert(0, WgslBufferData::I32(xs.clone()));
        b.insert(1, WgslBufferData::I32(vec![0; 5]));
        b.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("classify", 5, &[]).unwrap()));
        b
    };
    let clean_sim = eval_wgsl_bindings(&art, "classify", 1, mk_bufs()).expect("clean m20");
    assert_eq!(clean_sim.bindings[&1], WgslBufferData::I32(expected.clone()));

    let mut bad = art.clone();
    let else_pos = bad.wgsl_source.find("} else {").expect("find else branch");
    let close_pos = bad.wgsl_source[else_pos + 8..].find('}').expect("find else close") + else_pos + 8;
    bad.wgsl_source = format!("{}}}{}", &bad.wgsl_source[..else_pos], &bad.wgsl_source[close_pos + 1..]);
    assert_ne!(bad.wgsl_source, art.wgsl_source);
    let bad_sim = eval_wgsl_bindings(&bad, "classify", 1, mk_bufs()).expect("mutated m20 sim");
    MutantResult {
        id: "M20".into(), layer: MutantLayer::WgslCodegen, name: "wgsl_dropped_else_branch".into(),
        killed: bad_sim.bindings[&1] != WgslBufferData::I32(expected.clone()),
        killer: "wgsl_eval_vs_RefEval".into(),
        clean_obs: format!("ys={expected:?}"),
        mutant_obs: format!("ys={:?}", bad_sim.bindings[&1]),
    }
}
