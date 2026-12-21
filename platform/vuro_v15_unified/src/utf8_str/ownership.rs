// SPDX-License-Identifier: Apache-2.0
//! Zero-GC affine ownership verifier and deterministic lexical drop planner
//! for owned UTF-8 `String` vs borrowed `Str` values (`VUR-Z-001`).

use std::collections::BTreeMap;

use crate::diag::{Diagnostic, Span};
use crate::hir::{HirExpr, HirExprKind, HirFn, HirModule, HirStmt};
use crate::utf8_str::{intrinsic_allocates, is_string_type};

/// Ownership state of an affine `String` binding along control-flow paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnState {
    Live,
    Moved(Span),
    PartiallyMoved(Span),
}

/// Deterministic drop event emitted at scope exit or early return for zero-GC cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringDropPoint {
    pub var_name: String,
    pub scope_depth: usize,
    pub reason: String,
}

/// Recorded ownership move event for downstream Perceus reuse optimization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringMoveEvent {
    pub var_name: String,
    pub span: Span,
    pub consumer: String,
}

/// Complete zero-GC `String` ownership & drop plan for one function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StringDropPlan {
    pub fn_name: String,
    pub drops: Vec<StringDropPoint>,
    pub moves: Vec<StringMoveEvent>,
}

/// Verify zero-GC ownership rules on all `String` bindings in a `HirModule`:
/// - `Str` is `Copy` (zero-cost `.rodata`/borrowed descriptor).
/// - `String` is affine: moving into `let b = a`, passing by value to non-borrow calls,
///   or calling `.drop()` consumes `a` (`E_STRING_USE_AFTER_MOVE` on subsequent use).
/// - Borrowing via `.as_str()`, `.len()`, `.char_len()`, `.clone()`, `.slice_bytes()`,
///   `.slice_chars()`, `.byte_at()`, `.char_at()`, `.starts_with()`, `.ends_with()`,
///   `.contains()`, `.eq()`, `format(...)`, or mut-borrowing `.push_str()`/`.push_byte()`
///   does NOT consume ownership.
/// - Mutating or moving a `String` inside active `lease(s)` is rejected (`E_LEASE_CONFLICT`).
/// - Heap-allocating `String` operations inside `@shader` are rejected (`E_SHADER_FORBIDDEN_EFFECT`).
pub fn verify_string_ownership(module: &HirModule) -> Result<Vec<StringDropPlan>, Vec<Diagnostic>> {
    let mut diags = Vec::new();
    let mut plans = Vec::new();

    for f in &module.functions {
        let mut checker = FnOwnChecker::new(f, &mut diags);
        checker.run();
        plans.push(StringDropPlan {
            fn_name: f.name.clone(),
            drops: checker.drops,
            moves: checker.moves,
        });
    }

    if diags.is_empty() {
        Ok(plans)
    } else {
        Err(diags)
    }
}

struct FnOwnChecker<'a> {
    func: &'a HirFn,
    is_shader: bool,
    scopes: Vec<BTreeMap<String, OwnState>>,
    leased: Vec<String>,
    diags: &'a mut Vec<Diagnostic>,
    drops: Vec<StringDropPoint>,
    moves: Vec<StringMoveEvent>,
}

fn is_borrowing_intrinsic(callee: &str) -> bool {
    matches!(
        callee,
        "__vuro_string_as_str"
            | "__vuro_string_len"
            | "__vuro_string_char_len"
            | "__vuro_string_clone"
            | "__vuro_string_push_str"
            | "__vuro_string_push_byte"
            | "__vuro_str_len"
            | "__vuro_str_char_len"
            | "__vuro_str_is_empty"
            | "__vuro_str_is_ascii"
            | "__vuro_str_byte_at"
            | "__vuro_str_char_at"
            | "__vuro_str_slice_bytes"
            | "__vuro_str_slice_chars"
            | "__vuro_str_eq"
            | "__vuro_str_starts_with"
            | "__vuro_str_ends_with"
            | "__vuro_str_contains"
            | "__vuro_str_find_byte"
            | "__vuro_str_concat"
            | "__vuro_str_fmt"
            | "__vuro_string_from_str"
    )
}

impl<'a> FnOwnChecker<'a> {
    fn new(func: &'a HirFn, diags: &'a mut Vec<Diagnostic>) -> Self {
        let mut root = BTreeMap::new();
        for p in &func.params {
            if is_string_type(&p.ty) {
                root.insert(p.name.clone(), OwnState::Live);
            }
        }
        Self {
            func,
            is_shader: func.attrs.shader_workgroup.is_some(),
            scopes: vec![root],
            leased: Vec::new(),
            diags,
            drops: Vec::new(),
            moves: Vec::new(),
        }
    }

    fn run(&mut self) {
        self.check_stmts(&self.func.body);
        self.pop_scope_drops("fn_exit", None);
    }

    fn lookup_state(&self, name: &str) -> Option<OwnState> {
        self.scopes.iter().rev().find_map(|s| s.get(name).copied())
    }

    fn set_state(&mut self, name: &str, state: OwnState) {
        for s in self.scopes.iter_mut().rev() {
            if s.contains_key(name) {
                s.insert(name.to_string(), state);
                return;
            }
        }
    }

    fn is_leased(&self, name: &str) -> bool {
        self.leased.iter().any(|x| x == name)
    }

    fn check_live(&mut self, name: &str, span: Span) -> bool {
        match self.lookup_state(name) {
            Some(OwnState::Live) => true,
            Some(OwnState::Moved(moved_at)) => {
                self.diags.push(Diagnostic::new(
                    "E_STRING_USE_AFTER_MOVE",
                    format!(
                        "use of moved owned `String` `{}` (previously moved at line {})",
                        name, moved_at.line
                    ),
                    span,
                    Some(format!(
                        "Borrow via `{}.as_str()` or duplicate explicitly via `{}.clone()` before moving.",
                        name, name
                    )),
                ));
                false
            }
            Some(OwnState::PartiallyMoved(moved_at)) => {
                self.diags.push(Diagnostic::new(
                    "E_STRING_USE_AFTER_MOVE",
                    format!(
                        "use of conditionally moved `String` `{}` (moved on one branch at line {})",
                        name, moved_at.line
                    ),
                    span,
                    Some(format!(
                        "Re-assign `{}` on all branches or borrow via `{}.as_str()`.",
                        name, name
                    )),
                ));
                false
            }
            None => true,
        }
    }

    fn move_if_string_var(&mut self, expr: &HirExpr, consumer: &str) {
        if let HirExprKind::Var(name) = &expr.kind {
            if is_string_type(&expr.ty) && self.lookup_state(name).is_some() {
                if self.is_leased(name) {
                    self.diags.push(Diagnostic::new(
                        "E_LEASE_CONFLICT",
                        format!("cannot move leased `String` `{}` inside `lease({})`", name, name),
                        expr.span,
                        Some(format!("Borrow `{}.as_str()` or move `{}` after `lease({})` ends.", name, name, name)),
                    ));
                    return;
                }
                if self.check_live(name, expr.span) {
                    self.set_state(name, OwnState::Moved(expr.span));
                    self.moves.push(StringMoveEvent {
                        var_name: name.clone(),
                        span: expr.span,
                        consumer: consumer.into(),
                    });
                }
            }
        }
    }

    fn pop_scope_drops(&mut self, reason: &str, skip_var: Option<&str>) {
        let depth = self.scopes.len();
        if let Some(top) = self.scopes.pop() {
            for (name, st) in top {
                if st == OwnState::Live && skip_var != Some(name.as_str()) {
                    self.drops.push(StringDropPoint {
                        var_name: name,
                        scope_depth: depth,
                        reason: reason.into(),
                    });
                }
            }
        }
    }

    fn record_return_drops(&mut self, skip_var: Option<&str>) {
        for (idx, scope) in self.scopes.iter().enumerate().rev() {
            for (name, st) in scope {
                if *st == OwnState::Live && skip_var != Some(name.as_str()) {
                    self.drops.push(StringDropPoint {
                        var_name: name.clone(),
                        scope_depth: idx + 1,
                        reason: "early_return".into(),
                    });
                }
            }
        }
    }

    fn check_stmts(&mut self, stmts: &[HirStmt]) {
        for stmt in stmts {
            match stmt {
                HirStmt::Let { name, ty, value, .. } => {
                    self.check_expr(value, true);
                    if is_string_type(ty) {
                        if let Some(top) = self.scopes.last_mut() {
                            top.insert(name.clone(), OwnState::Live);
                        }
                    }
                }
                HirStmt::Assign { name, value, span } => {
                    self.check_expr(value, true);
                    if self.lookup_state(name).is_some() {
                        if self.is_leased(name) {
                            self.diags.push(Diagnostic::new(
                                "E_LEASE_CONFLICT",
                                format!("cannot overwrite leased `String` `{}` inside `lease({})`", name, name),
                                *span,
                                Some("Perform assignment after `lease(...)` ends.".into()),
                            ));
                        } else {
                            if self.lookup_state(name) == Some(OwnState::Live) {
                                self.drops.push(StringDropPoint {
                                    var_name: name.clone(),
                                    scope_depth: self.scopes.len(),
                                    reason: "overwrite_drop".into(),
                                });
                            }
                            self.set_state(name, OwnState::Live);
                        }
                    }
                }
                HirStmt::FieldSet { value, .. } | HirStmt::Pre { cond: value, .. } => {
                    self.check_expr(value, true);
                }
                HirStmt::IndexSet { index, value, .. }
                | HirStmt::TableColSet { index, value, .. }
                | HirStmt::TableRowSet { index, value, .. } => {
                    self.check_expr(index, false);
                    self.check_expr(value, true);
                }
                HirStmt::ExprStmt { expr, .. } => {
                    self.check_expr(expr, false);
                }
                HirStmt::Return { value, .. } => {
                    let ret_var = value.as_ref().and_then(|e| match &e.kind {
                        HirExprKind::Var(v) if is_string_type(&e.ty) => Some(v.as_str()),
                        _ => None,
                    });
                    if let Some(e) = value {
                        self.check_expr(e, true);
                    }
                    self.record_return_drops(ret_var);
                }
                HirStmt::If { cond, then_body, else_body, .. } => {
                    self.check_expr(cond, false);
                    let saved = self.scopes.clone();
                    self.scopes.push(BTreeMap::new());
                    self.check_stmts(then_body);
                    self.pop_scope_drops("if_then_exit", None);
                    let after_then = self.scopes.clone();

                    self.scopes = saved;
                    self.scopes.push(BTreeMap::new());
                    self.check_stmts(else_body);
                    self.pop_scope_drops("if_else_exit", None);
                    let after_else = self.scopes.clone();

                    // Join branch states conservatively
                    for (scope, (t_sc, e_sc)) in
                        self.scopes.iter_mut().zip(after_then.iter().zip(after_else.iter()))
                    {
                        for (k, st) in scope.iter_mut() {
                            let ts = t_sc.get(k).copied().unwrap_or(*st);
                            let es = e_sc.get(k).copied().unwrap_or(*st);
                            *st = match (ts, es) {
                                (OwnState::Live, OwnState::Live) => OwnState::Live,
                                (OwnState::Moved(sp), OwnState::Moved(_)) => OwnState::Moved(sp),
                                (OwnState::Moved(sp), _)
                                | (_, OwnState::Moved(sp))
                                | (OwnState::PartiallyMoved(sp), _)
                                | (_, OwnState::PartiallyMoved(sp)) => OwnState::PartiallyMoved(sp),
                            };
                        }
                    }
                }
                HirStmt::ForRange { start, end, body, .. } => {
                    self.check_expr(start, false);
                    self.check_expr(end, false);
                    self.scopes.push(BTreeMap::new());
                    self.check_stmts(body);
                    self.pop_scope_drops("for_iter_exit", None);
                }
                HirStmt::While { cond, body, .. } => {
                    self.check_expr(cond, false);
                    self.scopes.push(BTreeMap::new());
                    self.check_stmts(body);
                    self.pop_scope_drops("while_iter_exit", None);
                }
                HirStmt::Match { scrutinee, arms, .. } => {
                    self.check_expr(scrutinee, false);
                    for arm in arms {
                        self.scopes.push(BTreeMap::new());
                        self.check_stmts(&arm.body);
                        if let Some(v) = &arm.value {
                            self.check_expr(v, true);
                        }
                        self.pop_scope_drops("match_arm_exit", None);
                    }
                }
                HirStmt::Lease { targets, body, .. } => {
                    let prev = self.leased.len();
                    self.leased.extend(targets.iter().cloned());
                    self.scopes.push(BTreeMap::new());
                    self.check_stmts(body);
                    self.pop_scope_drops("lease_exit", None);
                    self.leased.truncate(prev);
                }
                HirStmt::AwaitSlot { expr, .. } => {
                    if let Some(e) = expr {
                        self.check_expr(e, false);
                    }
                }
            }
        }
    }

    fn check_expr(&mut self, expr: &HirExpr, consuming_context: bool) {
        if self.is_shader && is_string_type(&expr.ty) {
            self.diags.push(Diagnostic::new(
                "E_SHADER_FORBIDDEN_EFFECT",
                "@shader kernel cannot allocate or own heap `String` values (Anti-Cartesian Law 3)",
                expr.span,
                Some("Use immutable `.rodata` `Str` or fixed numeric columns in `@shader`.".into()),
            ));
        }

        match &expr.kind {
            HirExprKind::Var(name) => {
                if is_string_type(&expr.ty) && self.lookup_state(name).is_some() {
                    if consuming_context {
                        self.move_if_string_var(expr, "value_move");
                    } else {
                        self.check_live(name, expr.span);
                    }
                }
            }
            HirExprKind::Call { callee, args, .. } => {
                if self.is_shader && intrinsic_allocates(callee) {
                    self.diags.push(Diagnostic::new(
                        "E_SHADER_FORBIDDEN_EFFECT",
                        format!("@shader kernel cannot call allocating string intrinsic `{}` (Law 3)", callee),
                        expr.span,
                        Some("Pre-format strings on host outside `@shader`.".into()),
                    ));
                }
                if matches!(callee.as_str(), "__vuro_string_push_str" | "__vuro_string_push_byte") {
                    if let Some(first) = args.first() {
                        if let HirExprKind::Var(target) = &first.kind {
                            if self.is_leased(target) {
                                self.diags.push(Diagnostic::new(
                                    "E_LEASE_CONFLICT",
                                    format!("cannot mutate leased `String` `{}` inside `lease({})`", target, target),
                                    expr.span,
                                    Some("Move `.push_str(...)` outside `lease(...)`.".into()),
                                ));
                            }
                        }
                    }
                }
                if callee == "__vuro_string_drop" {
                    if let Some(first) = args.first() {
                        self.move_if_string_var(first, "explicit_drop");
                    }
                    return;
                }
                let borrows = is_borrowing_intrinsic(callee);
                for a in args {
                    self.check_expr(a, !borrows);
                }
            }
            HirExprKind::StructInit { fields, .. } => {
                for (_, fe) in fields {
                    self.check_expr(fe, true);
                }
            }
            HirExprKind::EnumInit { payload, .. } => {
                for a in payload {
                    self.check_expr(a, true);
                }
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                self.check_expr(cond, false);
                self.check_expr(then_expr, consuming_context);
                self.check_expr(else_expr, consuming_context);
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                self.scopes.push(BTreeMap::new());
                self.check_stmts(stmts);
                if let Some(t) = tail {
                    self.check_expr(t, consuming_context);
                }
                self.pop_scope_drops("block_expr_exit", None);
            }
            HirExprKind::MatchExpr { scrutinee, arms } => {
                self.check_expr(scrutinee, false);
                for a in arms {
                    self.scopes.push(BTreeMap::new());
                    self.check_stmts(&a.body);
                    if let Some(v) = &a.value {
                        self.check_expr(v, consuming_context);
                    }
                    self.pop_scope_drops("match_expr_arm_exit", None);
                }
            }
            _ => {
                expr.for_each_child(&mut |child| self.check_expr(child, false));
            }
        }
    }
}
