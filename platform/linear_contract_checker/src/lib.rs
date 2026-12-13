// SPDX-License-Identifier: Apache-2.0
//! Ring-0 Decidable `<15 ms` Linear-Interval Static Contract Checker & Structured JSON
//! `fix_hint` Engine for Unified Vuro v1.5.
//!
//! Zero external crates.io dependencies (depends only on local `vuro_v15_unified`) and
//! `wasm32-unknown-unknown` portable.

pub mod analyzer;
pub mod interval;
pub mod report;

pub use analyzer::check_module;
pub use interval::{AttainedBounds, AttainedEndpoint, Interval, LinExpr, LinState, VarId, VarTable, ZERO};
pub use report::{CheckDiagnostic, CheckKind, CheckReport, CheckSite, CheckStatus, CheckSummary, Severity};

use std::collections::{HashMap, HashSet};
use vuro_v15_unified::ast::{self, AssignOp, Attr, BinOp, EffectKind, Expr, ExprKind, Item, MatchBody, Stmt};
use vuro_v15_unified::{
    check_and_lower, lex, parse, Diagnostic, HirExpr, HirExprKind, HirModule, HirStmt, HirType,
};

const CONTRACT_OWNED_CODES: &[&str] = &[
    "E_LEASE_CONFLICT",
    "E_SHARED_NON_ATOMIC_WRITE",
    "E_EFFECT_VIOLATION",
    "E_LEASE_ACROSS_AWAIT",
    "E_SHADER_FORBIDDEN_EFFECT",
];

/// Compile Vuro v1.5 source text and run the full 4-class static contract checker.
///
/// - Returns `Err(Vec<Diagnostic>)` for lex, parse, type, arity, or Anti-Cartesian Law 1 errors.
/// - Returns `Ok(CheckReport)` for all well-typed programs, including rich contract-violation
///   reports (`E_BOUNDS_PROVEN_OOB`, `E_DIV_BY_ZERO_POSSIBLE`, `E_LEASE_MUTATION_OR_DETACH`,
///   `E_SHARED_NON_ATOMIC_WRITE`, `E_TRANSITIVE_IMPURE_CALL`, `E_STATIC_ONLY_UNPROVEN`) with
///   per-site `CheckStatus`, structured `fix_hint`s, and `elapsed_us`.
pub fn check_source(src: &str) -> Result<CheckReport, Vec<Diagnostic>> {
    let tokens = lex(src)?;
    let ast_mod = parse(&tokens)?;
    match check_and_lower(&ast_mod) {
        Ok(hir) => Ok(check_module(&hir)),
        Err(diags) => {
            let only_contract_errs = !diags.is_empty()
                && diags.iter().all(|d| CONTRACT_OWNED_CODES.contains(&d.code.as_str()));
            if !only_contract_errs {
                return Err(diags);
            }
            match lower_preserving_contract_violations(&ast_mod, &diags) {
                Ok(hir) => Ok(check_module(&hir)),
                Err(_) => Err(diags),
            }
        }
    }
}

struct SavedContractInfo {
    fn_effects: HashMap<String, EffectKind>,
    fn_shaders: HashMap<String, Option<u32>>,
    lease_targets: HashMap<(usize, usize), Vec<String>>,
    shared_write_spans: HashSet<(usize, usize)>,
}

fn lower_preserving_contract_violations(
    ast_mod: &ast::Module,
    diags: &[Diagnostic],
) -> Result<HirModule, Vec<Diagnostic>> {
    let shared_locs: HashSet<(u32, u32)> = diags
        .iter()
        .filter(|d| d.code == "E_SHARED_NON_ATOMIC_WRITE")
        .map(|d| (d.line, d.col))
        .collect();

    let mut saved = SavedContractInfo {
        fn_effects: HashMap::new(),
        fn_shaders: HashMap::new(),
        lease_targets: HashMap::new(),
        shared_write_spans: HashSet::new(),
    };

    let mut relaxed = ast_mod.clone();
    for item in &mut relaxed.items {
        if let Item::Fn(f) = item {
            saved.fn_effects.insert(f.name.clone(), f.effect.unwrap_or(EffectKind::Pure));
            let wg = f.attrs.iter().find_map(|a| match a {
                Attr::Shader { workgroup, .. } => Some(*workgroup),
                _ => None,
            });
            saved.fn_shaders.insert(f.name.clone(), wg);
            f.effect = Some(EffectKind::Io);
            f.attrs.retain(|a| !matches!(a, Attr::Shader { .. }));
            relax_stmts(&mut f.body, &shared_locs, &mut saved);
        }
    }

    let mut hir = check_and_lower(&relaxed)?;
    restore_hir_contracts(&mut hir, &saved);
    Ok(hir)
}

fn relax_stmts(stmts: &mut [Stmt], shared_locs: &HashSet<(u32, u32)>, saved: &mut SavedContractInfo) {
    for stmt in stmts.iter_mut() {
        match stmt {
            Stmt::Lease { targets, body, span } => {
                saved.lease_targets.insert((span.start, span.end), targets.clone());
                targets.clear();
                relax_stmts(body, shared_locs, saved);
            }
            Stmt::Assign { target, op, value, span } => {
                relax_expr(value, shared_locs, saved);
                if shared_locs.contains(&(span.line, span.col)) {
                    if let ExprKind::Index { base, index } = &target.kind {
                        saved.shared_write_spans.insert((span.start, span.end));
                        let stored_val = match op {
                            AssignOp::Assign => value.clone(),
                            other => {
                                let bin = match other {
                                    AssignOp::AddAssign => BinOp::Add,
                                    AssignOp::SubAssign => BinOp::Sub,
                                    AssignOp::MulAssign => BinOp::Mul,
                                    AssignOp::DivAssign => BinOp::Div,
                                    AssignOp::RemAssign => BinOp::Rem,
                                    AssignOp::Assign => unreachable!(),
                                };
                                let load = Expr {
                                    kind: ExprKind::MethodCall {
                                        receiver: base.clone(),
                                        method: "atomic_load".into(),
                                        args: vec![(**index).clone()],
                                    },
                                    span: target.span,
                                };
                                Expr {
                                    kind: ExprKind::Binary {
                                        op: bin,
                                        lhs: Box::new(load),
                                        rhs: Box::new(value.clone()),
                                    },
                                    span: *span,
                                }
                            }
                        };
                        let call = Expr {
                            kind: ExprKind::MethodCall {
                                receiver: base.clone(),
                                method: "atomic_store".into(),
                                args: vec![(**index).clone(), stored_val],
                            },
                            span: *span,
                        };
                        *stmt = Stmt::ExprStmt { expr: call, span: *span };
                    }
                }
            }
            Stmt::Let { value, .. } | Stmt::Pre { cond: value, .. } | Stmt::ExprStmt { expr: value, .. } => {
                relax_expr(value, shared_locs, saved);
            }
            Stmt::Return { value: Some(v), .. } => relax_expr(v, shared_locs, saved),
            Stmt::Return { value: None, .. } => {}
            Stmt::If { cond, then_body, else_body, .. } => {
                relax_expr(cond, shared_locs, saved);
                relax_stmts(then_body, shared_locs, saved);
                relax_stmts(else_body, shared_locs, saved);
            }
            Stmt::For { body, .. } => relax_stmts(body, shared_locs, saved),
            Stmt::While { cond, body, .. } => {
                relax_expr(cond, shared_locs, saved);
                relax_stmts(body, shared_locs, saved);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                relax_expr(scrutinee, shared_locs, saved);
                for a in arms {
                    match &mut a.body {
                        MatchBody::Block(bs) => relax_stmts(bs, shared_locs, saved),
                        MatchBody::Expr(e) => relax_expr(e, shared_locs, saved),
                    }
                }
            }
        }
    }
}

fn relax_expr(expr: &mut Expr, shared_locs: &HashSet<(u32, u32)>, saved: &mut SavedContractInfo) {
    match &mut expr.kind {
        ExprKind::BlockExpr { stmts, tail } => {
            relax_stmts(stmts, shared_locs, saved);
            if let Some(t) = tail {
                relax_expr(t, shared_locs, saved);
            }
        }
        ExprKind::IfExpr { cond, then_expr, else_expr } => {
            relax_expr(cond, shared_locs, saved);
            relax_expr(then_expr, shared_locs, saved);
            relax_expr(else_expr, shared_locs, saved);
        }
        ExprKind::MatchExpr { scrutinee, arms } => {
            relax_expr(scrutinee, shared_locs, saved);
            for a in arms {
                match &mut a.body {
                    MatchBody::Block(bs) => relax_stmts(bs, shared_locs, saved),
                    MatchBody::Expr(e) => relax_expr(e, shared_locs, saved),
                }
            }
        }
        ExprKind::Closure { body, .. } => relax_expr(body, shared_locs, saved),
        _ => {}
    }
}

fn restore_hir_contracts(hir: &mut HirModule, saved: &SavedContractInfo) {
    for f in &mut hir.functions {
        let base_name = f.name.split("__").next().unwrap_or(f.name.as_str());
        if let Some(&eff) = saved.fn_effects.get(&f.name).or_else(|| saved.fn_effects.get(base_name)) {
            f.effect = eff;
        }
        if let Some(&wg) = saved.fn_shaders.get(&f.name).or_else(|| saved.fn_shaders.get(base_name)) {
            f.attrs.shader_workgroup = wg;
        }
        let mut var_tys: HashMap<String, HirType> =
            f.params.iter().map(|p| (p.name.clone(), p.ty.clone())).collect();
        restore_hir_stmts(&mut f.body, saved, &mut var_tys);
    }
}

fn restore_hir_stmts(
    stmts: &mut [HirStmt],
    saved: &SavedContractInfo,
    var_tys: &mut HashMap<String, HirType>,
) {
    for stmt in stmts.iter_mut() {
        match stmt {
            HirStmt::Let { name, ty, value, .. } => {
                var_tys.insert(name.clone(), ty.clone());
                restore_hir_expr(value, saved, var_tys);
            }
            HirStmt::Lease { targets, body, span } => {
                if let Some(orig) = saved.lease_targets.get(&(span.start, span.end)) {
                    *targets = orig.clone();
                }
                restore_hir_stmts(body, saved, var_tys);
            }
            HirStmt::ExprStmt { expr, span } => {
                if saved.shared_write_spans.contains(&(span.start, span.end)) {
                    if let HirExprKind::SharedAtomicStore { target, index, value } = &expr.kind {
                        let target_ty = var_tys
                            .get(target)
                            .cloned()
                            .unwrap_or_else(|| HirType::SharedSlice(Box::new(value.ty.clone())));
                        *stmt = HirStmt::IndexSet {
                            target: target.clone(),
                            target_ty,
                            index: (**index).clone(),
                            value: (**value).clone(),
                            span: *span,
                        };
                        continue;
                    }
                }
                restore_hir_expr(expr, saved, var_tys);
            }
            HirStmt::If { then_body, else_body, .. } => {
                restore_hir_stmts(then_body, saved, var_tys);
                restore_hir_stmts(else_body, saved, var_tys);
            }
            HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } => {
                restore_hir_stmts(body, saved, var_tys);
            }
            HirStmt::Match { arms, .. } => {
                for a in arms {
                    restore_hir_stmts(&mut a.body, saved, var_tys);
                }
            }
            _ => {}
        }
    }
}

fn restore_hir_expr(
    expr: &mut HirExpr,
    saved: &SavedContractInfo,
    var_tys: &mut HashMap<String, HirType>,
) {
    match &mut expr.kind {
        HirExprKind::BlockExpr { stmts, tail } => {
            restore_hir_stmts(stmts, saved, var_tys);
            if let Some(t) = tail {
                restore_hir_expr(t, saved, var_tys);
            }
        }
        HirExprKind::MatchExpr { arms, .. } => {
            for a in arms {
                restore_hir_stmts(&mut a.body, saved, var_tys);
            }
        }
        _ => {}
    }
}
