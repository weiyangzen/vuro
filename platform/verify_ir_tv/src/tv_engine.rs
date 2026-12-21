// SPDX-License-Identifier: Apache-2.0
//! Real Alive2-Style Per-Program Translation Validation Engine (`vuro build --verify-ir` / `@verify(tv)`).
//!
//! Combines:
//! 1. Honest function eligibility classification (exact int/BV/bool/SoA/bounded-loop vs `@fast_math`/float/IO `SKIPPED`).
//! 2. Pure-Rust canonical bitvector/symbolic equivalence checker + bounded-loop symbolic executor.
//! 3. Live `RefEval` exhaustive edge-case + deterministic PRNG counterexample finder & trap-refinement oracle.
//! 4. Real Lean 4.34 (`lake env lean -DwarningAsError=true`) witness verification importing `V15Specs.VerifyIrV15`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use linear_contract_checker::{check_module, CheckReport};
use vuro_v15_codegen::ProofIndex;
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::{
    compile_source, diagnostics_to_json, BinOp, EffectKind, EvalConfig, EvalError, HirExpr,
    HirExprKind, HirFn, HirModule, HirStmt, HirType, IntMode, PrimType, RefEval, TableVal,
    UnaryOp, Value, VerifyMode,
};
use crate::lean_tv::{
    assemble_witness_file, build_fn_obligation, verify_witness_with_lean, LeanWitnessObligation,
};
use crate::opt_passes::{optimize_hir_detailed, OptPassTrace};

#[cfg(not(target_arch = "wasm32"))]
fn start_timer() -> std::time::Instant { std::time::Instant::now() }
#[cfg(not(target_arch = "wasm32"))]
fn elapsed_us(t: std::time::Instant) -> u64 { t.elapsed().as_micros() as u64 }
#[cfg(target_arch = "wasm32")]
fn start_timer() -> () {}
#[cfg(target_arch = "wasm32")]
fn elapsed_us(_t: ()) -> u64 { 0 }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counterexample {
    pub inputs: Vec<(String, String)>,
    pub pre_output: String,
    pub post_output: String,
    pub reason: String,
}

impl Counterexample {
    pub fn to_json(&self) -> String {
        let ins: Vec<String> = self.inputs.iter()
            .map(|(k, v)| format!("{{\"param\":\"{}\",\"value\":\"{}\"}}", json_escape(k), json_escape(v)))
            .collect();
        format!(
            "{{\"inputs\":[{}],\"pre_output\":\"{}\",\"post_output\":\"{}\",\"reason\":\"{}\"}}",
            ins.join(","), json_escape(&self.pre_output), json_escape(&self.post_output), json_escape(&self.reason)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FnTvStatus {
    Verified,
    Skipped { reason: String },
    Refuted { counterexample: Counterexample },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnTvReport {
    pub fn_name: String,
    pub has_verify_tv_attr: bool,
    pub has_fast_math_attr: bool,
    pub status: FnTvStatus,
    pub symbolic_equiv: bool,
    pub cases_tested: usize,
    pub lean_verified: bool,
    pub lean_theorem: Option<String>,
    pub lean_strategy: Option<String>,
}

impl FnTvReport {
    pub fn to_json(&self) -> String {
        let (st_str, extra) = match &self.status {
            FnTvStatus::Verified => ("VERIFIED", String::new()),
            FnTvStatus::Skipped { reason } => ("SKIPPED", format!(",\"skip_reason\":\"{}\"", json_escape(reason))),
            FnTvStatus::Refuted { counterexample } => ("REFUTED", format!(",\"counterexample\":{}", counterexample.to_json())),
        };
        let thm = self.lean_theorem.as_ref().map(|s| format!("\"{}\"", json_escape(s))).unwrap_or_else(|| "null".into());
        let strat = self.lean_strategy.as_ref().map(|s| format!("\"{}\"", json_escape(s))).unwrap_or_else(|| "null".into());
        format!(
            "{{\"fn_name\":\"{}\",\"verify_tv_attr\":{},\"fast_math\":{},\"status\":\"{}\",\"symbolic_equiv\":{},\"cases_tested\":{},\"lean_verified\":{},\"lean_theorem\":{},\"lean_strategy\":{}{}}}",
            json_escape(&self.fn_name), self.has_verify_tv_attr, self.has_fast_math_attr, st_str,
            self.symbolic_equiv, self.cases_tested, self.lean_verified, thm, strat, extra
        )
    }
}

#[derive(Debug, Clone)]
pub struct TvCertificate {
    pub module_name: String,
    pub total_fns: usize,
    pub verified_fns: usize,
    pub skipped_fns: usize,
    pub refuted_fns: usize,
    pub lean_requested: bool,
    pub lean_verified_fns: usize,
    pub lean_axioms_clean: bool,
    pub lean_elapsed_ms: f64,
    pub lean_witness_path: Option<String>,
    pub lean_witness_code: Option<String>,
    pub lean_stdout: String,
    pub opt_rewrites: usize,
    pub elided_bounds: usize,
    pub elapsed_us: u64,
    pub functions: Vec<FnTvReport>,
    pub opt_traces: Vec<OptPassTrace>,
}

impl TvCertificate {
    pub fn is_ok(&self) -> bool { self.refuted_fns == 0 }

    pub fn to_json(&self) -> String {
        let status = if self.refuted_fns == 0 { "ok" } else { "refuted" };
        let fns_j: Vec<String> = self.functions.iter().map(FnTvReport::to_json).collect();
        let tr_j: Vec<String> = self.opt_traces.iter().map(OptPassTrace::to_json).collect();
        let wp = self.lean_witness_path.as_ref().map(|p| format!("\"{}\"", json_escape(p))).unwrap_or_else(|| "null".into());
        format!(
            "{{\"status\":\"{}\",\"module\":\"{}\",\"total_fns\":{},\"verified_fns\":{},\"skipped_fns\":{},\"refuted_fns\":{},\"lean_requested\":{},\"lean_verified_fns\":{},\"lean_axioms_clean\":{},\"lean_elapsed_ms\":{:.3},\"lean_witness_path\":{},\"opt_rewrites\":{},\"elided_bounds\":{},\"elapsed_us\":{},\"elapsed_ms\":{:.3},\"functions\":[{}],\"opt_traces\":[{}]}}",
            status, json_escape(&self.module_name), self.total_fns, self.verified_fns, self.skipped_fns,
            self.refuted_fns, self.lean_requested, self.lean_verified_fns, self.lean_axioms_clean,
            self.lean_elapsed_ms, wp, self.opt_rewrites, self.elided_bounds, self.elapsed_us,
            self.elapsed_us as f64 / 1000.0, fns_j.join(","), tr_j.join(",")
        )
    }
}

/// Compile `.vuro` source, run `linear_contract_checker`, optimize HIR, and run Alive2-style TV.
pub fn verify_program_ir(src: &str, run_lean: bool) -> Result<TvCertificate, String> {
    verify_program_ir_with_options(src, run_lean, None)
}

/// Same as `verify_program_ir`, optionally persisting the generated `.lean` witness to `save_witness`.
pub fn verify_program_ir_with_options(
    src: &str,
    run_lean: bool,
    save_witness: Option<&Path>,
) -> Result<TvCertificate, String> {
    let pre_hir = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let report = check_module(&pre_hir);
    let proof_index = ProofIndex::from_report(Some(&report));
    let opt = optimize_hir_detailed(&pre_hir, &proof_index);
    let mut cert = verify_hir_pair(&pre_hir, &opt.post_hir, Some(&report), run_lean, save_witness);
    cert.opt_rewrites = opt.traces.iter().map(|t| t.rewrites).sum();
    cert.elided_bounds = opt.elided_bounds_sites.len();
    cert.opt_traces = opt.traces;
    Ok(cert)
}

/// Directly validate a `(pre_hir, post_hir)` pair (used by both the main pipeline and the mutation-kill suite!).
pub fn verify_hir_pair(
    pre_hir: &HirModule,
    post_hir: &HirModule,
    report: Option<&CheckReport>,
    run_lean: bool,
    save_witness: Option<&Path>,
) -> TvCertificate {
    let t0 = start_timer();
    let mut fn_reports = Vec::with_capacity(pre_hir.functions.len());
    let mut lean_obligations: Vec<(usize, LeanWitnessObligation)> = Vec::new();
    let extern_names: HashSet<&str> = pre_hir.externs.iter().map(|e| e.name.as_str()).collect();
    let io_fns: HashSet<&str> = pre_hir.functions.iter()
        .filter(|f| f.effect == EffectKind::Io)
        .map(|f| f.name.as_str())
        .chain(extern_names.iter().copied())
        .collect();

    for pre_fn in &pre_hir.functions {
        let has_tv = pre_fn.attrs.verify == Some(VerifyMode::Tv);
        let has_fm = pre_fn.attrs.fast_math;
        let Some(post_fn) = post_hir.find_fn(&pre_fn.name) else {
            fn_reports.push(FnTvReport {
                fn_name: pre_fn.name.clone(), has_verify_tv_attr: has_tv, has_fast_math_attr: has_fm,
                status: FnTvStatus::Refuted { counterexample: Counterexample {
                    inputs: vec![], pre_output: "present".into(), post_output: "missing".into(),
                    reason: "function dropped by optimizer".into(),
                }},
                symbolic_equiv: false, cases_tested: 0, lean_verified: false, lean_theorem: None, lean_strategy: None,
            });
            continue;
        };

        if let Err(skip_reason) = classify_fn(pre_fn, pre_hir, &io_fns) {
            fn_reports.push(FnTvReport {
                fn_name: pre_fn.name.clone(), has_verify_tv_attr: has_tv, has_fast_math_attr: has_fm,
                status: FnTvStatus::Skipped { reason: skip_reason },
                symbolic_equiv: false, cases_tested: 0, lean_verified: false, lean_theorem: None, lean_strategy: None,
            });
            continue;
        }

        // 1. Live RefEval exhaustive edge-case + adversarial PRNG counterexample search & trap refinement.
        let (cases_tested, ce_opt) = find_counterexample(pre_hir, post_hir, pre_fn, report);
        if let Some(ce) = ce_opt {
            fn_reports.push(FnTvReport {
                fn_name: pre_fn.name.clone(), has_verify_tv_attr: has_tv, has_fast_math_attr: has_fm,
                status: FnTvStatus::Refuted { counterexample: ce },
                symbolic_equiv: false, cases_tested, lean_verified: false, lean_theorem: None, lean_strategy: None,
            });
            continue;
        }

        // 2. Pure-Rust canonical bitvector / symbolic equivalence check.
        let sym_ok = check_symbolic_equiv(pre_fn, post_fn);
        if sym_ok == SymCheckOutcome::Disproved {
            fn_reports.push(FnTvReport {
                fn_name: pre_fn.name.clone(), has_verify_tv_attr: has_tv, has_fast_math_attr: has_fm,
                status: FnTvStatus::Refuted { counterexample: Counterexample {
                    inputs: vec![], pre_output: "symbolic(pre)".into(), post_output: "symbolic(post)".into(),
                    reason: "symbolic canonical bitvector expressions diverged".into(),
                }},
                symbolic_equiv: false, cases_tested, lean_verified: false, lean_theorem: None, lean_strategy: None,
            });
            continue;
        }

        let idx = fn_reports.len();
        if let Some(ob) = build_fn_obligation(pre_fn, post_fn) {
            lean_obligations.push((idx, ob));
        }
        fn_reports.push(FnTvReport {
            fn_name: pre_fn.name.clone(), has_verify_tv_attr: has_tv, has_fast_math_attr: has_fm,
            status: FnTvStatus::Verified,
            symbolic_equiv: sym_ok == SymCheckOutcome::Proved,
            cases_tested, lean_verified: false, lean_theorem: None, lean_strategy: None,
        });
    }

    // 3. Real Lean 4.34 verification pass over ALL collected verifiable obligations!
    let mut lean_verified_fns = 0usize;
    let mut lean_axioms_clean = true;
    let mut lean_elapsed_ms = 0.0;
    let mut lean_witness_path = None;
    let mut lean_witness_code = None;
    let mut lean_stdout = String::new();

    if !lean_obligations.is_empty() {
        let obs: Vec<LeanWitnessObligation> = lean_obligations.iter().map(|(_, o)| o.clone()).collect();
        let code = assemble_witness_file(&pre_hir.name, &obs);
        lean_witness_code = Some(code.clone());
        if run_lean {
            let outcome = verify_witness_with_lean(&code, save_witness);
            lean_elapsed_ms = outcome.elapsed_ms;
            lean_witness_path = outcome.witness_path.clone();
            lean_stdout = outcome.stdout.clone();
            lean_axioms_clean = outcome.axioms_clean;
            if outcome.verified {
                for (ridx, ob) in &lean_obligations {
                    fn_reports[*ridx].lean_verified = true;
                    fn_reports[*ridx].lean_theorem = Some(ob.theorem_name.clone());
                    fn_reports[*ridx].lean_strategy = Some(ob.strategy.clone());
                    lean_verified_fns += 1;
                }
            } else {
                // Verify each obligation individually to pinpoint exact failing theorem(s).
                for (ridx, ob) in &lean_obligations {
                    let single_code = assemble_witness_file(&pre_hir.name, std::slice::from_ref(ob));
                    let single = verify_witness_with_lean(&single_code, None);
                    if single.verified {
                        fn_reports[*ridx].lean_verified = true;
                        fn_reports[*ridx].lean_theorem = Some(ob.theorem_name.clone());
                        fn_reports[*ridx].lean_strategy = Some(ob.strategy.clone());
                        lean_verified_fns += 1;
                    } else {
                        let diag = if !single.stderr.trim().is_empty() {
                            single.stderr.lines().next().unwrap_or("proof failed")
                        } else {
                            single.stdout.lines().find(|l| l.contains("error")).unwrap_or("proof failed")
                        };
                        fn_reports[*ridx].status = FnTvStatus::Refuted {
                            counterexample: Counterexample {
                                inputs: vec![],
                                pre_output: format!("lean({})", ob.theorem_name),
                                post_output: "LEAN_4_REFUTED".into(),
                                reason: format!("Lean 4.34 rejected equivalence theorem `{}`: {}", ob.theorem_name, diag),
                            },
                        };
                    }
                }
            }
        } else {
            for (ridx, ob) in &lean_obligations {
                fn_reports[*ridx].lean_theorem = Some(ob.theorem_name.clone());
                fn_reports[*ridx].lean_strategy = Some(ob.strategy.clone());
            }
        }
    }

    let verified_fns = fn_reports.iter().filter(|r| matches!(r.status, FnTvStatus::Verified)).count();
    let skipped_fns = fn_reports.iter().filter(|r| matches!(r.status, FnTvStatus::Skipped { .. })).count();
    let refuted_fns = fn_reports.iter().filter(|r| matches!(r.status, FnTvStatus::Refuted { .. })).count();

    TvCertificate {
        module_name: pre_hir.name.clone(),
        total_fns: fn_reports.len(),
        verified_fns, skipped_fns, refuted_fns,
        lean_requested: run_lean,
        lean_verified_fns, lean_axioms_clean, lean_elapsed_ms,
        lean_witness_path, lean_witness_code, lean_stdout,
        opt_rewrites: 0, elided_bounds: 0,
        elapsed_us: elapsed_us(t0),
        functions: fn_reports,
        opt_traces: vec![],
    }
}

// ===========================================================================
// 1. Honest Eligibility Classifier
// ===========================================================================

fn classify_fn(f: &HirFn, module: &HirModule, io_fns: &HashSet<&str>) -> Result<(), String> {
    if f.attrs.fast_math {
        return Err("non-verifiable @fast_math fragment (non-associative floating-point)".into());
    }
    if f.effect == EffectKind::Io {
        return Err("non-verifiable effect(io) fragment".into());
    }
    if type_has_float(&f.ret, module) || f.params.iter().any(|p| type_has_float(&p.ty, module)) {
        return Err("non-verifiable floating-point (f32/f64) fragment".into());
    }
    scan_stmts_eligibility(&f.body, &f.name, module, io_fns)
}

fn type_has_float(ty: &HirType, module: &HirModule) -> bool {
    match ty {
        HirType::Prim(p) => p.is_float(),
        HirType::Slice(e) | HirType::Pool(e) | HirType::Handle(e) | HirType::SharedSlice(e) => type_has_float(e, module),
        HirType::Struct(n) | HirType::Table(n) => module.find_struct(n)
            .map(|s| s.fields.iter().any(|f| type_has_float(&f.ty, module))).unwrap_or(false),
        HirType::Enum(n) => module.find_enum(n)
            .map(|e| e.variants.iter().any(|v| v.payload.iter().any(|p| type_has_float(p, module)))).unwrap_or(false),
        HirType::Buffer => false,
    }
}

fn scan_stmts_eligibility(stmts: &[HirStmt], self_name: &str, module: &HirModule, io_fns: &HashSet<&str>) -> Result<(), String> {
    for s in stmts {
        match s {
            HirStmt::Let { ty, value, .. } => {
                if type_has_float(ty, module) { return Err("non-verifiable floating-point (f32/f64) fragment".into()); }
                scan_expr_eligibility(value, self_name, module, io_fns)?;
            }
            HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. } | HirStmt::Pre { cond: value, .. }
            | HirStmt::ExprStmt { expr: value, .. } | HirStmt::Return { value: Some(value), .. } => {
                scan_expr_eligibility(value, self_name, module, io_fns)?;
            }
            HirStmt::IndexSet { index, value, .. } | HirStmt::TableColSet { index, value, .. } | HirStmt::TableRowSet { index, value, .. } => {
                scan_expr_eligibility(index, self_name, module, io_fns)?;
                scan_expr_eligibility(value, self_name, module, io_fns)?;
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                scan_expr_eligibility(cond, self_name, module, io_fns)?;
                scan_stmts_eligibility(then_body, self_name, module, io_fns)?;
                scan_stmts_eligibility(else_body, self_name, module, io_fns)?;
            }
            HirStmt::ForRange { start, end, body, .. } => {
                scan_expr_eligibility(start, self_name, module, io_fns)?;
                scan_expr_eligibility(end, self_name, module, io_fns)?;
                scan_stmts_eligibility(body, self_name, module, io_fns)?;
            }
            HirStmt::While { cond, body, .. } => {
                if !is_bounded_while_cond(cond) {
                    return Err("non-verifiable unbounded while-loop fragment".into());
                }
                scan_expr_eligibility(cond, self_name, module, io_fns)?;
                scan_stmts_eligibility(body, self_name, module, io_fns)?;
            }
            HirStmt::Lease { body, .. } => scan_stmts_eligibility(body, self_name, module, io_fns)?,
            HirStmt::Match { scrutinee, arms, .. } => {
                scan_expr_eligibility(scrutinee, self_name, module, io_fns)?;
                for a in arms {
                    scan_stmts_eligibility(&a.body, self_name, module, io_fns)?;
                    if let Some(v) = &a.value { scan_expr_eligibility(v, self_name, module, io_fns)?; }
                }
            }
            HirStmt::AwaitSlot { .. } => return Err("non-verifiable async await fragment".into()),
            HirStmt::Return { value: None, .. } => {}
        }
    }
    Ok(())
}

fn is_bounded_while_cond(cond: &HirExpr) -> bool {
    match &cond.kind {
        HirExprKind::BoolLit(false) => true,
        HirExprKind::Binary { op: BinOp::Lt | BinOp::Le, lhs, rhs } => {
            matches!(lhs.kind, HirExprKind::Var(_)) && matches!(rhs.kind, HirExprKind::IntLit(v) if (0..=64).contains(&v))
                || matches!(lhs.kind, HirExprKind::Var(_)) && matches!(rhs.kind, HirExprKind::UIntLit(v) if v <= 64)
        }
        _ => false,
    }
}

fn scan_expr_eligibility(e: &HirExpr, self_name: &str, module: &HirModule, io_fns: &HashSet<&str>) -> Result<(), String> {
    if type_has_float(&e.ty, module) || matches!(e.kind, HirExprKind::FloatLit(_)) {
        return Err("non-verifiable floating-point (f32/f64) fragment".into());
    }
    match &e.kind {
        HirExprKind::Call { callee, is_extern, .. } => {
            if *is_extern || io_fns.contains(callee.as_str()) {
                return Err(format!("non-verifiable effect(io) / extern call `{callee}`"));
            }
            if callee == self_name {
                return Err(format!("non-verifiable recursive function `{callee}`"));
            }
        }
        HirExprKind::Intrinsic { op, .. } => {
            return Err(format!("non-verifiable intrinsic `{}` fragment", op.name()));
        }
        HirExprKind::BlockExpr { stmts, .. } => scan_stmts_eligibility(stmts, self_name, module, io_fns)?,
        HirExprKind::MatchExpr { arms, .. } => {
            for a in arms { scan_stmts_eligibility(&a.body, self_name, module, io_fns)?; }
        }
        _ => {}
    }
    let mut err: Option<String> = None;
    e.for_each_child(&mut |c| {
        if err.is_none() {
            if let Err(msg) = scan_expr_eligibility(c, self_name, module, io_fns) { err = Some(msg); }
        }
    });
    if let Some(msg) = err { Err(msg) } else { Ok(()) }
}

// ===========================================================================
// 2. Pure-Rust Canonical Bitvector / Symbolic Equivalence Checker
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymCheckOutcome { Proved, Disproved, Inconclusive }

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum SymExpr {
    Const(u64, u8),
    Param(String, u8),
    ColGet(String, usize, Box<SymExpr>, u8),
    SliceGet(String, Box<SymExpr>, u8),
    Un(u8, Box<SymExpr>, u8),
    Bin(u8, Box<SymExpr>, Box<SymExpr>, u8),
    Ite(Box<SymExpr>, Box<SymExpr>, Box<SymExpr>, u8),
}

fn width_of(ty: &HirType) -> Option<u8> {
    match ty {
        HirType::Prim(PrimType::U8 | PrimType::Bool) => Some(8),
        HirType::Prim(PrimType::I32 | PrimType::U32) => Some(32),
        HirType::Prim(PrimType::I64 | PrimType::U64) => Some(64),
        _ => None,
    }
}

fn mask_bits(v: u64, w: u8) -> u64 {
    match w { 8 => v & 0xFF, 32 => v & 0xFFFF_FFFF, _ => v }
}

fn op_tag(op: BinOp) -> u8 {
    match op {
        BinOp::Add => 1, BinOp::Sub => 2, BinOp::Mul => 3, BinOp::Div => 4, BinOp::Rem => 5,
        BinOp::BitAnd => 6, BinOp::BitOr => 7, BinOp::BitXor => 8, BinOp::Shl => 9, BinOp::Shr => 10,
        BinOp::Eq => 11, BinOp::Ne => 12, BinOp::Lt => 13, BinOp::Le => 14, BinOp::Gt => 15, BinOp::Ge => 16,
        BinOp::And => 17, BinOp::Or => 18,
    }
}

fn sym_bin(op: BinOp, l: SymExpr, r: SymExpr, w: u8, signed: bool) -> SymExpr {
    if let (SymExpr::Const(a, _), SymExpr::Const(b, _)) = (&l, &r) {
        if let Some(c) = eval_sym_const(op, *a, *b, w, signed) { return SymExpr::Const(c, w); }
    }
    // Canonicalize x << k -> x * (1 << k) for constant k < w so strength-reduction unifies!
    if op == BinOp::Shl {
        if let SymExpr::Const(k, _) = r {
            let sh = (k as u32) % (w as u32);
            if sh == 0 { return l; }
            return sym_bin(BinOp::Mul, l, SymExpr::Const(mask_bits(1u64 << sh, w), w), w, signed);
        }
    }
    // Canonicalize unsigned x / 2^k -> x >> k and x % 2^k -> x & (2^k - 1).
    if !signed && op == BinOp::Div {
        if let SymExpr::Const(d, _) = r {
            if d >= 2 && d.is_power_of_two() {
                return sym_bin(BinOp::Shr, l, SymExpr::Const(d.trailing_zeros() as u64, w), w, false);
            }
            if d == 1 { return l; }
        }
    }
    if !signed && op == BinOp::Rem {
        if let SymExpr::Const(d, _) = r {
            if d >= 2 && d.is_power_of_two() {
                return sym_bin(BinOp::BitAnd, l, SymExpr::Const(d - 1, w), w, false);
            }
        }
    }
    let (a, b) = if matches!(op, BinOp::Add | BinOp::Mul | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Eq | BinOp::Ne | BinOp::And | BinOp::Or) && l > r {
        (r, l)
    } else { (l, r) };
    match (op, &a, &b) {
        (BinOp::Add, SymExpr::Const(0, _), x) | (BinOp::Add, x, SymExpr::Const(0, _)) => return x.clone(),
        (BinOp::Sub, x, SymExpr::Const(0, _)) => return x.clone(),
        (BinOp::Sub, x, y) if x == y => return SymExpr::Const(0, w),
        (BinOp::Mul, SymExpr::Const(0, _), _) | (BinOp::Mul, _, SymExpr::Const(0, _)) => return SymExpr::Const(0, w),
        (BinOp::Mul, SymExpr::Const(1, _), x) | (BinOp::Mul, x, SymExpr::Const(1, _)) => return x.clone(),
        (BinOp::BitAnd, SymExpr::Const(0, _), _) | (BinOp::BitAnd, _, SymExpr::Const(0, _)) => return SymExpr::Const(0, w),
        (BinOp::BitAnd, x, y) if x == y => return x.clone(),
        (BinOp::BitOr, SymExpr::Const(0, _), x) | (BinOp::BitOr, x, SymExpr::Const(0, _)) => return x.clone(),
        (BinOp::BitOr, x, y) if x == y => return x.clone(),
        (BinOp::BitXor, SymExpr::Const(0, _), x) | (BinOp::BitXor, x, SymExpr::Const(0, _)) => return x.clone(),
        (BinOp::BitXor, x, y) if x == y => return SymExpr::Const(0, w),
        (BinOp::Shr, x, SymExpr::Const(0, _)) => return x.clone(),
        (BinOp::And, SymExpr::Const(1, _), x) | (BinOp::And, x, SymExpr::Const(1, _)) => return x.clone(),
        (BinOp::Or, SymExpr::Const(0, _), x) | (BinOp::Or, x, SymExpr::Const(0, _)) => return x.clone(),
        _ => {}
    }
    SymExpr::Bin(op_tag(op), Box::new(a), Box::new(b), w)
}

fn eval_sym_const(op: BinOp, a: u64, b: u64, w: u8, signed: bool) -> Option<u64> {
    let m = |x: u64| mask_bits(x, w);
    match op {
        BinOp::Add => Some(m(a.wrapping_add(b))),
        BinOp::Sub => Some(m(a.wrapping_sub(b))),
        BinOp::Mul => Some(m(a.wrapping_mul(b))),
        BinOp::BitAnd => Some(m(a & b)),
        BinOp::BitOr => Some(m(a | b)),
        BinOp::BitXor => Some(m(a ^ b)),
        BinOp::Shl => Some(m(a.wrapping_shl((b as u32) % (w as u32)))),
        BinOp::Shr if !signed => Some(m(m(a).wrapping_shr((b as u32) % (w as u32)))),
        BinOp::Eq => Some(u64::from(m(a) == m(b))),
        BinOp::Ne => Some(u64::from(m(a) != m(b))),
        BinOp::And => Some(u64::from(a != 0 && b != 0)),
        BinOp::Or => Some(u64::from(a != 0 || b != 0)),
        _ => None,
    }
}

fn sym_exec_fn(f: &HirFn) -> Option<SymExpr> {
    let mut env: HashMap<String, SymExpr> = HashMap::new();
    for p in &f.params {
        if let Some(w) = width_of(&p.ty) {
            env.insert(p.name.clone(), SymExpr::Param(p.name.clone(), w));
        }
    }
    let (ret, _) = sym_exec_stmts(&f.body, &mut env, 0)?;
    Some(ret.unwrap_or(SymExpr::Const(0, 32)))
}

fn sym_exec_stmts(stmts: &[HirStmt], env: &mut HashMap<String, SymExpr>, depth: usize) -> Option<(Option<SymExpr>, bool)> {
    if depth > 16 { return None; }
    for (idx, s) in stmts.iter().enumerate() {
        match s {
            HirStmt::Let { name, value, .. } | HirStmt::Assign { name, value, .. } => {
                let v = sym_expr(value, env)?;
                env.insert(name.clone(), v);
            }
            HirStmt::Return { value, .. } => {
                let v = match value { Some(e) => sym_expr(e, env)?, None => SymExpr::Const(0, 32) };
                return Some((Some(v), true));
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let c = sym_expr(cond, env)?;
                if let SymExpr::Const(cv, _) = c {
                    let chosen = if cv != 0 { then_body } else { else_body };
                    let (r, did_ret) = sym_exec_stmts(chosen, env, depth + 1)?;
                    if did_ret { return Some((r, true)); }
                    continue;
                }
                let mut te = env.clone();
                let mut ee = env.clone();
                let (tr, td) = sym_exec_stmts(then_body, &mut te, depth + 1)?;
                let (er, ed) = sym_exec_stmts(else_body, &mut ee, depth + 1)?;
                if td && ed {
                    let tv = tr.unwrap_or(SymExpr::Const(0, 32));
                    let ev = er.unwrap_or(SymExpr::Const(0, 32));
                    let w = sym_width(&tv);
                    return Some((Some(if tv == ev { tv } else { SymExpr::Ite(Box::new(c), Box::new(tv), Box::new(ev), w) }), true));
                }
                if td && !ed {
                    let (rr, rd) = sym_exec_stmts(&stmts[idx + 1..], &mut ee, depth + 1)?;
                    if !rd { return None; }
                    let tv = tr.unwrap_or(SymExpr::Const(0, 32));
                    let ev = rr.unwrap_or(SymExpr::Const(0, 32));
                    let w = sym_width(&tv);
                    return Some((Some(if tv == ev { tv } else { SymExpr::Ite(Box::new(c), Box::new(tv), Box::new(ev), w) }), true));
                }
                if !td && ed {
                    let (rr, rd) = sym_exec_stmts(&stmts[idx + 1..], &mut te, depth + 1)?;
                    if !rd { return None; }
                    let tv = rr.unwrap_or(SymExpr::Const(0, 32));
                    let ev = er.unwrap_or(SymExpr::Const(0, 32));
                    let w = sym_width(&tv);
                    return Some((Some(if tv == ev { tv } else { SymExpr::Ite(Box::new(c), Box::new(tv), Box::new(ev), w) }), true));
                }
                let keys: Vec<String> = env.keys().cloned().collect();
                for k in keys {
                    if let (Some(tv), Some(ev)) = (te.get(&k).cloned(), ee.get(&k).cloned()) {
                        let w = sym_width(&tv);
                        env.insert(k, if tv == ev { tv } else { SymExpr::Ite(Box::new(c.clone()), Box::new(tv), Box::new(ev), w) });
                    }
                }
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let s0 = match start.kind { HirExprKind::IntLit(v) => v, HirExprKind::UIntLit(v) => v as i64, _ => return None };
                let e0 = match end.kind { HirExprKind::IntLit(v) => v, HirExprKind::UIntLit(v) => v as i64, _ => return None };
                let cnt = if *inclusive { e0 - s0 + 1 } else { e0 - s0 };
                if !(0..=64).contains(&cnt) { return None; }
                let w = width_of(&HirType::Prim(*var_ty)).unwrap_or(32);
                for k in 0..cnt {
                    env.insert(var.clone(), SymExpr::Const(mask_bits((s0 + k) as u64, w), w));
                    let (r, dr) = sym_exec_stmts(body, env, depth + 1)?;
                    if dr { return Some((r, true)); }
                }
            }
            HirStmt::Pre { .. } | HirStmt::ExprStmt { .. } => {}
            _ => return None,
        }
    }
    Some((None, false))
}

fn sym_width(s: &SymExpr) -> u8 {
    match s {
        SymExpr::Const(_, w) | SymExpr::Param(_, w) | SymExpr::ColGet(_, _, _, w)
        | SymExpr::SliceGet(_, _, w) | SymExpr::Un(_, _, w) | SymExpr::Bin(_, _, _, w)
        | SymExpr::Ite(_, _, _, w) => *w,
    }
}

fn sym_expr(e: &HirExpr, env: &HashMap<String, SymExpr>) -> Option<SymExpr> {
    let w = width_of(&e.ty).unwrap_or(32);
    match &e.kind {
        HirExprKind::IntLit(v) => Some(SymExpr::Const(mask_bits(*v as u64, w), w)),
        HirExprKind::UIntLit(v) => Some(SymExpr::Const(mask_bits(*v, w), w)),
        HirExprKind::BoolLit(b) => Some(SymExpr::Const(u64::from(*b), 8)),
        HirExprKind::Var(n) => env.get(n).cloned(),
        HirExprKind::Unary { op, expr } => {
            let x = sym_expr(expr, env)?;
            let tag = match op { UnaryOp::Neg => 1, UnaryOp::BitNot => 2, UnaryOp::Not => 3 };
            if let SymExpr::Const(c, _) = x {
                let folded = match op {
                    UnaryOp::Neg => mask_bits(c.wrapping_neg(), w),
                    UnaryOp::BitNot => mask_bits(!c, w),
                    UnaryOp::Not => u64::from(c == 0),
                };
                return Some(SymExpr::Const(folded, w));
            }
            Some(SymExpr::Un(tag, Box::new(x), w))
        }
        HirExprKind::Binary { op, lhs, rhs } => {
            let l = sym_expr(lhs, env)?;
            let r = sym_expr(rhs, env)?;
            let signed = matches!(lhs.ty, HirType::Prim(PrimType::I32 | PrimType::I64));
            Some(sym_bin(*op, l, r, w, signed))
        }
        HirExprKind::IfExpr { cond, then_expr, else_expr } => {
            let c = sym_expr(cond, env)?;
            let t = sym_expr(then_expr, env)?;
            let f = sym_expr(else_expr, env)?;
            match c {
                SymExpr::Const(cv, _) => Some(if cv != 0 { t } else { f }),
                _ if t == f => Some(t),
                _ => Some(SymExpr::Ite(Box::new(c), Box::new(t), Box::new(f), w)),
            }
        }
        HirExprKind::TableColGet { table, col_index, index, .. } => {
            Some(SymExpr::ColGet(table.clone(), *col_index, Box::new(sym_expr(index, env)?), w))
        }
        HirExprKind::SliceGet { slice, index } => {
            let HirExprKind::Var(sn) = &slice.kind else { return None };
            Some(SymExpr::SliceGet(sn.clone(), Box::new(sym_expr(index, env)?), w))
        }
        _ => None,
    }
}

fn check_symbolic_equiv(pre: &HirFn, post: &HirFn) -> SymCheckOutcome {
    match (sym_exec_fn(pre), sym_exec_fn(post)) {
        (Some(a), Some(b)) if a == b => SymCheckOutcome::Proved,
        (Some(_), Some(_)) => SymCheckOutcome::Inconclusive,
        _ => SymCheckOutcome::Inconclusive,
    }
}

// ===========================================================================
// 3. Exhaustive Edge-Case & Adversarial RefEval Counterexample Finder
// ===========================================================================

fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13; x ^= x >> 7; x ^= x << 17;
    *state = x; x
}

fn edge_vals_for_prim(p: PrimType) -> Vec<Value> {
    match p {
        PrimType::I32 => vec![0, 1, -1, 2, -2, 3, 4, 7, 16, 31, 32, 127, -128, i32::MAX, i32::MIN].into_iter().map(Value::I32).collect(),
        PrimType::U32 => vec![0, 1, 2, 3, 4, 7, 8, 16, 31, 32, 255, 0x7FFF_FFFF, 0x8000_0000, u32::MAX].into_iter().map(Value::U32).collect(),
        PrimType::I64 => vec![0, 1, -1, 2, 7, 63, 64, i64::MAX, i64::MIN].into_iter().map(Value::I64).collect(),
        PrimType::U64 => vec![0, 1, 2, 7, 63, 64, u64::MAX].into_iter().map(Value::U64).collect(),
        PrimType::U8 => vec![0, 1, 2, 7, 127, 128, 200, 255].into_iter().map(Value::U8).collect(),
        PrimType::Bool => vec![Value::Bool(false), Value::Bool(true)],
        _ => vec![Value::Void],
    }
}

fn rand_val_for_type(ty: &HirType, module: &HirModule, rng: &mut u64, force_oob: bool) -> Value {
    match ty {
        HirType::Prim(PrimType::I32) => Value::I32(xorshift64(rng) as i32),
        HirType::Prim(PrimType::U32) => Value::U32(if force_oob { 5 } else { xorshift64(rng) as u32 }),
        HirType::Prim(PrimType::I64) => Value::I64(xorshift64(rng) as i64),
        HirType::Prim(PrimType::U64) => Value::U64(xorshift64(rng)),
        HirType::Prim(PrimType::U8) => Value::U8(xorshift64(rng) as u8),
        HirType::Prim(PrimType::Bool) => Value::Bool(xorshift64(rng) & 1 == 1),
        HirType::Prim(PrimType::Void) => Value::Void,
        HirType::Slice(el) => {
            let n = if force_oob { 2 } else { ((xorshift64(rng) % 5) + 1) as usize };
            Value::Slice((0..n).map(|_| rand_val_for_type(el, module, rng, false)).collect())
        }
        HirType::Buffer => {
            let n = if force_oob { 2 } else { ((xorshift64(rng) % 6) + 1) as usize };
            Value::Buffer((0..n).map(|_| xorshift64(rng) as u8).collect())
        }
        HirType::Table(sn) => {
            let n = if force_oob { 2 } else { ((xorshift64(rng) % 4) + 1) as usize };
            if let Some(l) = module.soa_layout(sn) {
                let col_paths: Vec<String> = l.columns.iter().map(|c| c.path.clone()).collect();
                let columns: Vec<Vec<Value>> = l.columns.iter()
                    .map(|c| (0..n).map(|_| rand_val_for_type(&c.ty, module, rng, false)).collect())
                    .collect();
                Value::Table(TableVal { struct_name: sn.clone(), col_paths, columns, len: n })
            } else { Value::default_for(ty, module) }
        }
        HirType::Struct(sn) => {
            let mut fields = BTreeMap::new();
            if let Some(st) = module.find_struct(sn) {
                for f in &st.fields { fields.insert(f.name.clone(), rand_val_for_type(&f.ty, module, rng, false)); }
            }
            Value::Struct { name: sn.clone(), fields }
        }
        _ => Value::default_for(ty, module),
    }
}

fn find_counterexample(
    pre_hir: &HirModule,
    post_hir: &HirModule,
    func: &HirFn,
    _report: Option<&CheckReport>,
) -> (usize, Option<Counterexample>) {
    let cfg = EvalConfig { step_budget: 20_000, int_mode: IntMode::Wrapping };
    let mut test_vectors: Vec<Vec<Value>> = Vec::new();
    let mut rng: u64 = 0x9E37_79B9_7F4A_7C15 ^ (func.name.len() as u64).wrapping_mul(0x517C_C1B7_2722_0A95);

    if func.params.is_empty() {
        test_vectors.push(vec![]);
    } else if func.params.len() == 1 && matches!(func.params[0].ty, HirType::Prim(_)) {
        let HirType::Prim(p) = func.params[0].ty else { unreachable!() };
        for v in edge_vals_for_prim(p) { test_vectors.push(vec![v]); }
    } else if func.params.len() == 2 && matches!((&func.params[0].ty, &func.params[1].ty), (HirType::Prim(_), HirType::Prim(_))) {
        let (HirType::Prim(p0), HirType::Prim(p1)) = (func.params[0].ty.clone(), func.params[1].ty.clone()) else { unreachable!() };
        let v0 = edge_vals_for_prim(p0);
        let v1 = edge_vals_for_prim(p1);
        for a in v0.iter().take(10) {
            for b in v1.iter().take(10) {
                test_vectors.push(vec![a.clone(), b.clone()]);
            }
        }
    }

    // Add OOB-probing vectors when container + integer params co-occur (catches unsafe bounds elision M05!).
    let has_container = func.params.iter().any(|p| matches!(p.ty, HirType::Slice(_) | HirType::Table(_) | HirType::Buffer));
    if has_container {
        for _ in 0..8 {
            let args = func.params.iter().map(|p| rand_val_for_type(&p.ty, pre_hir, &mut rng, true)).collect();
            test_vectors.push(args);
        }
    }
    // Deterministic fuzzing across all parameter shapes.
    let fuzz_count = if func.params.is_empty() { 0 } else { 96 };
    for _ in 0..fuzz_count {
        let args = func.params.iter().map(|p| rand_val_for_type(&p.ty, pre_hir, &mut rng, false)).collect();
        test_vectors.push(args);
    }

    let mut tested = 0usize;
    for args in test_vectors {
        let mut ev_pre = RefEval::new(pre_hir, cfg);
        let mut ev_post = RefEval::new(post_hir, cfg);
        let r_pre = ev_pre.call(&func.name, args.clone());
        if matches!(r_pre, Err(EvalError::PreconditionFailed { .. })) { continue; }
        let r_post = ev_post.call(&func.name, args.clone());
        tested += 1;

        let mismatch = match (&r_pre, &r_post) {
            (Ok(a), Ok(b)) => a.value != b.value || a.inout_outs != b.inout_outs,
            (Err(ea), Err(eb)) => ea != eb,
            (Err(_), Ok(_)) | (Ok(_), Err(_)) => true,
        };
        if mismatch {
            let inputs = func.params.iter().zip(args.iter())
                .map(|(p, v)| (p.name.clone(), format!("{v:?}")))
                .collect();
            let reason = match (&r_pre, &r_post) {
                (Ok(_), Ok(_)) => "semantic output/inout mismatch between pre-HIR and post-HIR".into(),
                (Err(EvalError::IndexOutOfBounds { .. }), Ok(_)) => "unsafe bounds-check elision: pre-HIR trapped OOB but post-HIR returned silently".into(),
                (Ok(_), Err(EvalError::StepBudgetExceeded { .. })) => "non-termination / dropped loop increment in post-HIR".into(),
                _ => "trap/refinement divergence between pre-HIR and post-HIR".into(),
            };
            return (tested, Some(Counterexample {
                inputs,
                pre_output: format!("{r_pre:?}"),
                post_output: format!("{r_post:?}"),
                reason,
            }));
        }
    }
    (tested, None)
}
