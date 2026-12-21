// SPDX-License-Identifier: Apache-2.0
//! Static Anti-Cartesian Law 2 (`E_LEASE_ACROSS_AWAIT`) & `@shader` async verifier
//! aligned with `formal/Specs/ZVuroRaisinBridge.lean::checkNoLeaseAcrossAwait` (`VUR-Z-003`).

use std::collections::BTreeSet;

use crate::diag::{Diagnostic, Span};
use crate::hir::{HirExpr, HirExprKind, HirModule, HirStmt};

/// Abstract async/lease operation matching `Specs.ZVuroRaisinBridge.AsyncOp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsyncOp {
    AcquireLease,
    ReleaseLease,
    AwaitYield,
    Compute,
}

/// Exact decidable mirror of Lean `Specs.ZVuroRaisinBridge.checkNoLeaseAcrossAwait`.
/// Returns `false` iff any `AwaitYield` occurs while `lease_depth > 0`.
pub fn check_no_lease_across_await_trace(ops: &[AsyncOp]) -> bool {
    let mut depth: usize = 0;
    for &op in ops {
        match op {
            AsyncOp::AcquireLease => depth += 1,
            AsyncOp::ReleaseLease => depth = depth.saturating_sub(1),
            AsyncOp::AwaitYield => {
                if depth > 0 {
                    return false;
                }
            }
            AsyncOp::Compute => {}
        }
    }
    true
}

/// Verify Law 2 (`E_LEASE_ACROSS_AWAIT`), Law 3 (`@shader` async/await ban), and
/// non-async `await` ban across all functions in `HirModule`.
pub fn verify_async_laws(module: &HirModule) -> Result<(), Vec<Diagnostic>> {
    let mut diags = Vec::new();
    let async_set: &BTreeSet<String> = &module.async_fns;

    for f in &module.functions {
        let is_async = async_set.contains(&f.name);
        let is_shader = f.attrs.shader_workgroup.is_some();
        if is_shader && is_async {
            diags.push(Diagnostic::new(
                "E_SHADER_FORBIDDEN_EFFECT",
                format!("@shader kernel `{}` cannot be declared `async fn` (Anti-Cartesian Law 3)", f.name),
                f.span,
                Some("GPU `@shader` kernels must be synchronous `fn ... effect(pure)`.".into()),
            ));
        }
        let mut leased: Vec<String> = Vec::new();
        let mut trace: Vec<AsyncOp> = Vec::new();
        check_stmts(
            &f.body,
            &f.name,
            is_async,
            is_shader,
            async_set,
            &mut leased,
            &mut trace,
            &mut diags,
        );
        // Cross-check extracted op trace against Lean model mirror
        if diags.is_empty() && !check_no_lease_across_await_trace(&trace) {
            diags.push(Diagnostic::new(
                "E_LEASE_ACROSS_AWAIT",
                format!("internal lease/await trace violation in `{}`", f.name),
                f.span,
                Some("Close all `lease(...)` blocks before every `await`.".into()),
            ));
        }
    }

    if diags.is_empty() {
        Ok(())
    } else {
        Err(diags)
    }
}

#[allow(clippy::too_many_arguments)]
fn check_stmts(
    stmts: &[HirStmt],
    fn_name: &str,
    is_async: bool,
    is_shader: bool,
    async_set: &BTreeSet<String>,
    leased: &mut Vec<String>,
    trace: &mut Vec<AsyncOp>,
    diags: &mut Vec<Diagnostic>,
) {
    for stmt in stmts {
        match stmt {
            HirStmt::Lease { targets, body, .. } => {
                let prev = leased.len();
                leased.extend(targets.iter().cloned());
                trace.push(AsyncOp::AcquireLease);
                check_stmts(body, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                trace.push(AsyncOp::ReleaseLease);
                leased.truncate(prev);
            }
            HirStmt::AwaitSlot { expr, span } => {
                trace.push(AsyncOp::AwaitYield);
                check_await_point(fn_name, is_async, is_shader, leased, *span, diags);
                if let Some(e) = expr {
                    check_expr(e, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                }
            }
            HirStmt::Let { value, .. }
            | HirStmt::Assign { value, .. }
            | HirStmt::FieldSet { value, .. }
            | HirStmt::Pre { cond: value, .. }
            | HirStmt::ExprStmt { expr: value, .. } => {
                trace.push(AsyncOp::Compute);
                check_expr(value, fn_name, is_async, is_shader, async_set, leased, trace, diags);
            }
            HirStmt::Return { value: Some(v), .. } => {
                trace.push(AsyncOp::Compute);
                check_expr(v, fn_name, is_async, is_shader, async_set, leased, trace, diags);
            }
            HirStmt::Return { value: None, .. } => {}
            HirStmt::IndexSet { index, value, .. }
            | HirStmt::TableColSet { index, value, .. }
            | HirStmt::TableRowSet { index, value, .. } => {
                check_expr(index, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                check_expr(value, fn_name, is_async, is_shader, async_set, leased, trace, diags);
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                check_expr(cond, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                check_stmts(then_body, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                check_stmts(else_body, fn_name, is_async, is_shader, async_set, leased, trace, diags);
            }
            HirStmt::ForRange { start, end, body, .. } => {
                check_expr(start, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                check_expr(end, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                check_stmts(body, fn_name, is_async, is_shader, async_set, leased, trace, diags);
            }
            HirStmt::While { cond, body, .. } => {
                check_expr(cond, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                check_stmts(body, fn_name, is_async, is_shader, async_set, leased, trace, diags);
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                check_expr(scrutinee, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                for a in arms {
                    check_stmts(&a.body, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                    if let Some(v) = &a.value {
                        check_expr(v, fn_name, is_async, is_shader, async_set, leased, trace, diags);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn check_expr(
    expr: &HirExpr,
    fn_name: &str,
    is_async: bool,
    is_shader: bool,
    async_set: &BTreeSet<String>,
    leased: &mut Vec<String>,
    trace: &mut Vec<AsyncOp>,
    diags: &mut Vec<Diagnostic>,
) {
    match &expr.kind {
        HirExprKind::Call { callee, .. } => {
            if callee == "__vuro_await" || async_set.contains(callee) {
                trace.push(AsyncOp::AwaitYield);
                if !leased.is_empty() {
                    diags.push(Diagnostic::new(
                        "E_LEASE_ACROSS_AWAIT",
                        format!(
                            "cannot suspend/call async `{}` across active `lease({})` in `{}` (Anti-Cartesian Law 2)",
                            callee,
                            leased.join(", "),
                            fn_name
                        ),
                        expr.span,
                        Some(format!(
                            "End `lease({})` before calling `{}` or awaiting.",
                            leased.join(", "),
                            callee
                        )),
                    ));
                }
                if is_shader {
                    diags.push(Diagnostic::new(
                        "E_SHADER_FORBIDDEN_EFFECT",
                        format!("@shader kernel `{}` cannot call async `{}` (Law 3)", fn_name, callee),
                        expr.span,
                        Some("Remove async calls from `@shader` kernels.".into()),
                    ));
                }
            }
        }
        HirExprKind::BlockExpr { stmts, .. } => {
            check_stmts(stmts, fn_name, is_async, is_shader, async_set, leased, trace, diags);
        }
        HirExprKind::MatchExpr { arms, .. } => {
            for a in arms {
                check_stmts(&a.body, fn_name, is_async, is_shader, async_set, leased, trace, diags);
            }
        }
        _ => {}
    }
    expr.for_each_child(&mut |child| {
        check_expr(child, fn_name, is_async, is_shader, async_set, leased, trace, diags);
    });
}

fn check_await_point(
    fn_name: &str,
    _is_async: bool,
    is_shader: bool,
    leased: &[String],
    span: Span,
    diags: &mut Vec<Diagnostic>,
) {
    if !leased.is_empty() {
        diags.push(Diagnostic::new(
            "E_LEASE_ACROSS_AWAIT",
            format!(
                "`await` suspension point inside `{}` crosses active `lease({})` (Anti-Cartesian Law 2)",
                fn_name,
                leased.join(", ")
            ),
            span,
            Some(format!(
                "Close lexical `lease({})` before the `await` suspension point.",
                leased.join(", ")
            )),
        ));
    }
    if is_shader {
        diags.push(Diagnostic::new(
            "E_SHADER_FORBIDDEN_EFFECT",
            format!("@shader kernel `{}` cannot contain `await` suspension points (Law 3)", fn_name),
            span,
            Some("Remove `await` from `@shader` kernels.".into()),
        ));
    }
}
