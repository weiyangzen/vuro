// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Static Linear Handle Liveness Verifier & Anti-Cartesian Law 2 (`lease x await`) / Law 3
//! (`@shader x async/io/alloc`) Checker across every suspension boundary.

use std::collections::{BTreeMap, BTreeSet};
use crate::ast_parser::*;
use vuro_v15_unified::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleState {
    Live(ResourceKind),
    Consumed(Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuspendPointInfo {
    pub state_index: usize,
    pub live_handles: Vec<(String, ResourceKind)>,
    pub live_values: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAsyncFn {
    pub name: String,
    pub is_async: bool,
    pub effect: AsyncEffect,
    pub suspend_points: Vec<SuspendPointInfo>,
    pub total_handles_acquired: usize,
    pub total_handles_consumed: usize,
    pub max_live_handles_at_suspend: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncVerificationReport {
    pub module_name: String,
    pub functions: Vec<VerifiedAsyncFn>,
    pub total_suspend_points: usize,
    pub lease_across_await_violations: usize,
    pub shader_async_violations: usize,
    pub linear_handle_leaks: usize,
}

pub fn verify_async_module(module: &AsyncModule) -> Result<AsyncVerificationReport, Vec<Diagnostic>> {
    let mut diags = Vec::new();
    let mut verified_fns = Vec::new();
    let mut total_suspends = 0usize;

    for f in &module.functions {
        let mut checker = FnLinearChecker {
            fn_def: f,
            handles: BTreeMap::new(),
            acquisition_order: Vec::new(),
            values: BTreeSet::new(),
            leased: Vec::new(),
            suspend_points: Vec::new(),
            acquired_count: 0,
            consumed_count: 0,
            diags: Vec::new(),
        };
        checker.check();
        if !checker.diags.is_empty() {
            diags.extend(checker.diags);
        } else {
            let max_live = checker
                .suspend_points
                .iter()
                .map(|sp| sp.live_handles.len())
                .max()
                .unwrap_or(0);
            total_suspends += checker.suspend_points.len();
            verified_fns.push(VerifiedAsyncFn {
                name: f.name.clone(),
                is_async: f.is_async,
                effect: f.effect,
                suspend_points: checker.suspend_points,
                total_handles_acquired: checker.acquired_count,
                total_handles_consumed: checker.consumed_count,
                max_live_handles_at_suspend: max_live,
            });
        }
    }

    if diags.is_empty() {
        Ok(AsyncVerificationReport {
            module_name: module.name.clone(),
            functions: verified_fns,
            total_suspend_points: total_suspends,
            lease_across_await_violations: 0,
            shader_async_violations: 0,
            linear_handle_leaks: 0,
        })
    } else {
        Err(diags)
    }
}

struct FnLinearChecker<'a> {
    fn_def: &'a AsyncFnDef,
    handles: BTreeMap<String, HandleState>,
    acquisition_order: Vec<String>,
    values: BTreeSet<String>,
    leased: Vec<String>,
    suspend_points: Vec<SuspendPointInfo>,
    acquired_count: usize,
    consumed_count: usize,
    diags: Vec<Diagnostic>,
}

impl<'a> FnLinearChecker<'a> {
    fn check(&mut self) {
        let is_shader = self.fn_def.is_shader.is_some();
        if is_shader {
            if self.fn_def.is_async || self.fn_def.effect != AsyncEffect::Pure {
                self.diags.push(Diagnostic::new(
                    "E_SHADER_FORBIDDEN_EFFECT",
                    format!(
                        "@shader function `{}` cannot be `async` or have non-pure effect `{:?}` (Anti-Cartesian Law 3)",
                        self.fn_def.name, self.fn_def.effect
                    ),
                    self.fn_def.span,
                    Some("Remove `async` and mark `@shader` kernel `effect(pure)`.".into()),
                ));
            }
        }
        if self.fn_def.is_async && self.fn_def.effect < AsyncEffect::Async {
            self.diags.push(Diagnostic::new(
                "E_EFFECT_VIOLATION",
                format!("`async fn {}` requires `effect(async)`", self.fn_def.name),
                self.fn_def.span,
                Some("Change effect annotation to `effect(async)` or omit it on `async fn`.".into()),
            ));
        }

        for (pname, pty) in &self.fn_def.params {
            if pty.ends_with("Handle") || pty == "Socket" || pty == "Pipe" {
                self.handles.insert(pname.clone(), HandleState::Live(ResourceKind::Handle));
                self.acquisition_order.push(pname.clone());
                self.acquired_count += 1;
            } else {
                self.values.insert(pname.clone());
            }
        }

        let returned = self.check_stmts(&self.fn_def.body);
        if !returned {
            self.verify_no_leaked_handles_at_exit(self.fn_def.span);
        }
    }

    fn verify_no_leaked_handles_at_exit(&mut self, span: Span) {
        let leaked: Vec<String> = self
            .handles
            .iter()
            .filter_map(|(k, v)| match v {
                HandleState::Live(_) => Some(k.clone()),
                HandleState::Consumed(_) => None,
            })
            .collect();
        for name in leaked {
            self.diags.push(Diagnostic::new(
                "E_LINEAR_HANDLE_LEAK",
                format!(
                    "linear resource handle `{}` in `{}` is still live at function exit without explicit close/consume",
                    name, self.fn_def.name
                ),
                span,
                Some(format!("Call `sock_close({})` or `handle_close({})` before returning.", name, name)),
            ));
        }
    }

    fn snapshot_live_handles_in_order(&self) -> Vec<(String, ResourceKind)> {
        let mut out = Vec::new();
        for name in &self.acquisition_order {
            if let Some(HandleState::Live(kind)) = self.handles.get(name) {
                out.push((name.clone(), *kind));
            }
        }
        out
    }

    fn check_await_site(&mut self, span: Span) {
        if self.fn_def.is_shader.is_some() {
            self.diags.push(Diagnostic::new(
                "E_SHADER_FORBIDDEN_EFFECT",
                format!("@shader kernel `{}` cannot contain `await` suspension points (Anti-Cartesian Law 3)", self.fn_def.name),
                span,
                Some("Remove `await` from `@shader` kernels.".into()),
            ));
        } else if !self.fn_def.is_async {
            self.diags.push(Diagnostic::new(
                "E_AWAIT_OUTSIDE_ASYNC",
                format!("`await` used inside non-async function `{}`", self.fn_def.name),
                span,
                Some(format!("Declare `async fn {}` with `effect(async)`.", self.fn_def.name)),
            ));
        }
        if !self.leased.is_empty() {
            self.diags.push(Diagnostic::new(
                "E_LEASE_ACROSS_AWAIT",
                format!(
                    "`await` cannot suspend while lexical `lease({})` is active (Anti-Cartesian Law 2)",
                    self.leased.join(", ")
                ),
                span,
                Some("Close the lexical `lease(...)` block before awaiting.".into()),
            ));
        }
        let state_index = self.suspend_points.len() + 1;
        let live_handles = self.snapshot_live_handles_in_order();
        let live_values = self.values.iter().cloned().collect();
        self.suspend_points.push(SuspendPointInfo {
            state_index,
            live_handles,
            live_values,
            span,
        });
    }

    fn check_expr(&mut self, expr: &AsyncExpr, span: Span) {
        match expr {
            AsyncExpr::IntLit(_) => {}
            AsyncExpr::Ident(v) => {
                if let Some(HandleState::Consumed(prev)) = self.handles.get(v) {
                    self.diags.push(Diagnostic::new(
                        "E_LINEAR_USE_AFTER_MOVE",
                        format!("linear handle `{}` used after being consumed at line {}", v, prev.line),
                        span,
                        Some("Do not reference linear handles after closing/moving them.".into()),
                    ));
                }
            }
            AsyncExpr::Call { args, .. } => {
                for a in args {
                    if let Some(HandleState::Consumed(prev)) = self.handles.get(a) {
                        self.diags.push(Diagnostic::new(
                            "E_LINEAR_USE_AFTER_MOVE",
                            format!("linear handle `{}` passed after consumption at line {}", a, prev.line),
                            span,
                            None,
                        ));
                    }
                }
            }
            AsyncExpr::AwaitExpr { inner, span: asp } => {
                self.check_expr(inner, *asp);
                self.check_await_site(*asp);
            }
        }
    }

    fn check_stmts(&mut self, stmts: &[AsyncStmt]) -> bool {
        let mut terminated = false;
        for stmt in stmts {
            match stmt {
                AsyncStmt::LetAcquire { var, kind, span, .. } => {
                    if self.fn_def.is_shader.is_some() {
                        self.diags.push(Diagnostic::new(
                            "E_SHADER_FORBIDDEN_EFFECT",
                            "@shader kernel cannot acquire OS/async linear handles (Anti-Cartesian Law 3)",
                            *span,
                            None,
                        ));
                    }
                    if let Some(HandleState::Live(_)) = self.handles.get(var) {
                        self.diags.push(Diagnostic::new(
                            "E_LINEAR_HANDLE_LEAK",
                            format!("overwriting live linear handle `{}` leaks the previous handle", var),
                            *span,
                            Some(format!("Close `{}` before rebinding.", var)),
                        ));
                    }
                    self.handles.insert(var.clone(), HandleState::Live(*kind));
                    if !self.acquisition_order.contains(var) {
                        self.acquisition_order.push(var.clone());
                    }
                    self.acquired_count += 1;
                }
                AsyncStmt::LetValue { var, expr, span } => {
                    self.check_expr(expr, *span);
                    self.values.insert(var.clone());
                }
                AsyncStmt::UseHandle { var, op, span } => match self.handles.get(var) {
                    Some(HandleState::Live(_)) => {}
                    Some(HandleState::Consumed(prev)) => {
                        self.diags.push(Diagnostic::new(
                            "E_LINEAR_USE_AFTER_MOVE",
                            format!("cannot call `{}` on consumed linear handle `{}` (closed at line {})", op, var, prev.line),
                            *span,
                            Some("Move I/O operations before closing the handle.".into()),
                        ));
                    }
                    None => {}
                },
                AsyncStmt::ConsumeHandle { var, op, span } => match self.handles.get(var).copied() {
                    Some(HandleState::Live(_)) => {
                        self.handles.insert(var.clone(), HandleState::Consumed(*span));
                        self.consumed_count += 1;
                    }
                    Some(HandleState::Consumed(prev)) => {
                        self.diags.push(Diagnostic::new(
                            "E_LINEAR_DOUBLE_CLOSE",
                            format!("double-close of linear handle `{}` via `{}` (already consumed at line {})", var, op, prev.line),
                            *span,
                            Some("Remove redundant close call.".into()),
                        ));
                    }
                    None => {}
                },
                AsyncStmt::Await { bind, target, span } => {
                    self.check_expr(target, *span);
                    self.check_await_site(*span);
                    if let Some(b) = bind {
                        self.values.insert(b.clone());
                    }
                }
                AsyncStmt::Lease { targets, body, .. } => {
                    let prev = self.leased.len();
                    self.leased.extend(targets.iter().cloned());
                    let _ = self.check_stmts(body);
                    self.leased.truncate(prev);
                }
                AsyncStmt::Scope { body, .. } => {
                    let _ = self.check_stmts(body);
                }
                AsyncStmt::Spawn { span, .. } => {
                    if self.fn_def.is_shader.is_some() {
                        self.diags.push(Diagnostic::new(
                            "E_SHADER_FORBIDDEN_EFFECT",
                            "@shader kernel cannot spawn async tasks (Anti-Cartesian Law 3)",
                            *span,
                            None,
                        ));
                    }
                }
                AsyncStmt::If { then_body, else_body, span, .. } => {
                    let saved_handles = self.handles.clone();
                    let saved_values = self.values.clone();
                    let t_ret = self.check_stmts(then_body);
                    let then_handles = self.handles.clone();

                    self.handles = saved_handles;
                    self.values = saved_values;
                    let e_ret = self.check_stmts(else_body);
                    let else_handles = self.handles.clone();

                    if t_ret && e_ret {
                        terminated = true;
                    } else if t_ret {
                        self.handles = else_handles;
                    } else if e_ret {
                        self.handles = then_handles;
                    } else {
                        // Branch join check: every linear handle must agree on liveness across both branches
                        let all_keys: BTreeSet<String> = then_handles.keys().chain(else_handles.keys()).cloned().collect();
                        for k in all_keys {
                            let tl = matches!(then_handles.get(&k), Some(HandleState::Live(_)));
                            let el = matches!(else_handles.get(&k), Some(HandleState::Live(_)));
                            if tl != el {
                                self.diags.push(Diagnostic::new(
                                    "E_LINEAR_HANDLE_LEAK",
                                    format!("linear handle `{}` has divergent ownership across `if`/`else` branches", k),
                                    *span,
                                    Some(format!("Ensure `{}` is consistently consumed or kept live on both branches.", k)),
                                ));
                            }
                        }
                        self.handles = then_handles;
                    }
                }
                AsyncStmt::While { body, .. } => {
                    let _ = self.check_stmts(body);
                }
                AsyncStmt::Return { value, span } => {
                    if let Some(v) = value {
                        self.check_expr(v, *span);
                    }
                    self.verify_no_leaked_handles_at_exit(*span);
                    terminated = true;
                }
                AsyncStmt::ExprStmt { expr, span } => {
                    self.check_expr(expr, *span);
                }
            }
        }
        terminated
    }
}
