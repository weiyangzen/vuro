// SPDX-License-Identifier: Apache-2.0
//! 4-Class Static Contract Analyzer & `checked_at_runtime` Fallback Classifier.
//!
//! Verifies over `HirModule` in strictly bounded `O(V*E)` time:
//! 1. Linear slice/buffer/table/shared-slice bounds (`StaticProven`, `E_BOUNDS_PROVEN_OOB`, `CheckedAtRuntime`),
//! 2. Non-zero integer divisors (`StaticProven`, `E_DIV_BY_ZERO_POSSIBLE`, `CheckedAtRuntime`),
//! 3. Lexical `lease(buf)` non-aliasing & detach/resize/free ban (`E_LEASE_MUTATION_OR_DETACH`),
//! 4. Atomic-only `SharedSlice<T>` writes (`E_SHARED_NON_ATOMIC_WRITE`) & transitive call-graph
//!    `effect(pure)` enforcement (`E_TRANSITIVE_IMPURE_CALL`),
//! plus `@verify(static_only)` rejection (`E_STATIC_ONLY_UNPROVEN`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use vuro_v15_unified::{
    BinOp, EffectKind, HirExpr, HirExprKind, HirFn, HirModule, HirPattern, HirStmt, HirType,
    PrimType, Span, UnaryOp, VerifyMode,
};
use crate::interval::{AttainedBounds, AttainedEndpoint, Interval, LinExpr, LinState, VarId, VarTable, ZERO};
use crate::report::{CheckDiagnostic, CheckKind, CheckReport, CheckSite, CheckStatus};

const MAX_LOOP_ITERS: usize = 4;
const DETACH_NAME_TOKENS: &[&str] = &["detach", "resize", "free", "drop", "release", "clear", "shrink", "realloc", "dealloc"];

#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn now_timer() -> std::time::Instant { std::time::Instant::now() }
#[cfg(not(target_arch = "wasm32"))]
#[inline]
fn elapsed_us_since(t: std::time::Instant) -> u64 { t.elapsed().as_micros() as u64 }
#[cfg(target_arch = "wasm32")]
#[inline]
fn now_timer() -> () {}
#[cfg(target_arch = "wasm32")]
#[inline]
fn elapsed_us_since(_t: ()) -> u64 { 0 }

/// Analyze a typed, monomorphized `HirModule` and return a complete `CheckReport`.
pub fn check_module(hir: &HirModule) -> CheckReport {
    let t0 = now_timer();
    let (mut sites, mut diags) = (Vec::new(), Vec::new());
    let cg = ModuleCallGraph::build(hir);
    check_transitive_purity(hir, &cg, &mut sites, &mut diags);
    for f in &hir.functions {
        let mut fa = FnAnalyzer::new(f, &cg);
        fa.run(f);
        sites.extend(fa.sites);
        diags.extend(fa.diags);
    }
    CheckReport::new(hir.name.clone(), hir.functions.len(), elapsed_us_since(t0), sites, diags)
}

struct ModuleCallGraph {
    declared_effects: BTreeMap<String, EffectKind>,
    extern_names: HashSet<String>,
    direct_calls: BTreeMap<String, Vec<(String, Span)>>,
    has_await: HashSet<String>,
    inout_params: HashMap<String, Vec<bool>>,
    param_struct_mut: HashMap<String, Vec<bool>>,
}

impl ModuleCallGraph {
    fn build(hir: &HirModule) -> Self {
        let (mut declared_effects, mut extern_names) = (BTreeMap::new(), HashSet::new());
        let (mut direct_calls, mut has_await) = (BTreeMap::new(), HashSet::new());
        let (mut inout_params, mut param_struct_mut) = (HashMap::new(), HashMap::new());

        for ex in &hir.externs {
            declared_effects.insert(ex.name.clone(), ex.effect);
            extern_names.insert(ex.name.clone());
            let io: Vec<bool> = ex.params.iter().map(|p| p.is_inout).collect();
            param_struct_mut.insert(ex.name.clone(), io.clone());
            inout_params.insert(ex.name.clone(), io);
        }
        for f in &hir.functions {
            declared_effects.insert(f.name.clone(), f.effect);
            inout_params.insert(f.name.clone(), f.params.iter().map(|p| p.is_inout).collect());
            let (mut calls, mut await_seen, mut mutated) = (Vec::new(), false, HashSet::new());
            let mut visit = |node: HirNode| match node {
                HirNode::Stmt(HirStmt::Assign { name, .. }) => { mutated.insert(name.clone()); }
                HirNode::Stmt(HirStmt::AwaitSlot { .. }) => { await_seen = true; }
                HirNode::Expr(e) => match &e.kind {
                    HirExprKind::Call { callee, .. } => calls.push((callee.clone(), e.span)),
                    HirExprKind::HigherOrderMap { lifted_fn, .. }
                    | HirExprKind::HigherOrderFilter { lifted_fn, .. }
                    | HirExprKind::HigherOrderReduce { lifted_fn, .. } => calls.push((lifted_fn.clone(), e.span)),
                    HirExprKind::BufferPush { buffer: t, .. } | HirExprKind::TablePush { table: t, .. }
                    | HirExprKind::PoolAlloc { pool: t, .. } | HirExprKind::PoolFree { pool: t, .. } => { mutated.insert(t.clone()); }
                    _ => {}
                },
                _ => {}
            };
            for pre in &f.preconditions { walk_hir_expr(pre, &mut visit); }
            walk_hir_stmts(&f.body, &mut visit);
            if await_seen { has_await.insert(f.name.clone()); }
            direct_calls.insert(f.name.clone(), calls);
            param_struct_mut.insert(f.name.clone(), f.params.iter().map(|p| mutated.contains(&p.name)).collect());
        }

        // Bounded transitive propagation of structural mutations through helper calls.
        for _ in 0..8 {
            let mut changed = false;
            for f in &hir.functions {
                let pmap: HashMap<&str, usize> = f.params.iter().enumerate().map(|(i, p)| (p.name.as_str(), i)).collect();
                let mut cur = param_struct_mut.get(&f.name).cloned().unwrap_or_default();
                let mut visit = |node: HirNode| {
                    if let HirNode::Expr(HirExpr { kind: HirExprKind::Call { callee, args, .. }, .. }) = node {
                        if let Some(cm) = param_struct_mut.get(callee) {
                            for (idx, arg) in args.iter().enumerate() {
                                if cm.get(idx).copied().unwrap_or(false) {
                                    if let HirExprKind::Var(v) = &arg.kind {
                                        if let Some(&pi) = pmap.get(v.as_str()) {
                                            if pi < cur.len() && !cur[pi] { cur[pi] = true; changed = true; }
                                        }
                                    }
                                }
                            }
                        }
                    }
                };
                walk_hir_stmts(&f.body, &mut visit);
                param_struct_mut.insert(f.name.clone(), cur);
            }
            if !changed { break; }
        }
        Self { declared_effects, extern_names, direct_calls, has_await, inout_params, param_struct_mut }
    }
}

enum HirNode<'a> { Stmt(&'a HirStmt), Expr(&'a HirExpr) }

fn walk_hir_stmts<'a>(stmts: &'a [HirStmt], f: &mut impl FnMut(HirNode<'a>)) {
    for s in stmts {
        f(HirNode::Stmt(s));
        match s {
            HirStmt::Let { value, .. } | HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
            | HirStmt::Pre { cond: value, .. } | HirStmt::ExprStmt { expr: value, .. }
            | HirStmt::Return { value: Some(value), .. } | HirStmt::AwaitSlot { expr: Some(value), .. } => {
                walk_hir_expr(value, f);
            }
            HirStmt::IndexSet { index, value, .. } | HirStmt::TableColSet { index, value, .. }
            | HirStmt::TableRowSet { index, value, .. } => {
                walk_hir_expr(index, f);
                walk_hir_expr(value, f);
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                walk_hir_expr(cond, f);
                walk_hir_stmts(then_body, f);
                walk_hir_stmts(else_body, f);
            }
            HirStmt::ForRange { start, end, body, .. } => {
                walk_hir_expr(start, f);
                walk_hir_expr(end, f);
                walk_hir_stmts(body, f);
            }
            HirStmt::While { cond, body, .. } => {
                walk_hir_expr(cond, f);
                walk_hir_stmts(body, f);
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                walk_hir_expr(scrutinee, f);
                for a in arms {
                    walk_hir_stmts(&a.body, f);
                    if let Some(v) = &a.value { walk_hir_expr(v, f); }
                }
            }
            HirStmt::Lease { body, .. } => walk_hir_stmts(body, f),
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
        }
    }
}

fn walk_hir_expr<'a>(expr: &'a HirExpr, f: &mut impl FnMut(HirNode<'a>)) {
    f(HirNode::Expr(expr));
    match &expr.kind {
        HirExprKind::MatchExpr { arms, .. } => for a in arms { walk_hir_stmts(&a.body, f); },
        HirExprKind::BlockExpr { stmts, .. } => walk_hir_stmts(stmts, f),
        _ => {}
    }
    expr.for_each_child(&mut |c| walk_hir_expr(c, f));
}

fn check_transitive_purity(hir: &HirModule, cg: &ModuleCallGraph, sites: &mut Vec<CheckSite>, diags: &mut Vec<CheckDiagnostic>) {
    for f in &hir.functions {
        let is_shader = f.attrs.shader_workgroup.is_some();
        if is_shader && f.effect == EffectKind::Io {
            diags.push(CheckDiagnostic::error(
                "E_SHADER_FORBIDDEN_EFFECT", &f.name, f.span,
                format!("@shader function `{}` cannot declare `effect(io)`", f.name),
                format!("Change `{}` to `effect(pure)` and remove host I/O calls.", f.name),
                "Anti-Cartesian Law 3: @shader kernels must be effect(pure)",
            ));
            sites.push(CheckSite::new(&f.name, CheckKind::EffectPurity, CheckStatus::Error, f.span, &f.name, format!("@shader fn {}", f.name), "effect(io) forbidden on @shader"));
            continue;
        }
        if f.effect != EffectKind::Pure && !is_shader { continue; }
        if let Some((chain, first_span)) = find_impure_call_chain(&f.name, cg) {
            let sink = chain.last().cloned().unwrap_or_default();
            let first_hop = chain.get(1).cloned().unwrap_or_else(|| sink.clone());
            let chain_str = chain.join(" -> ");
            let prov = format!("call_chain: {} ({} hop(s))", chain_str, chain.len().saturating_sub(1));
            let hint = if is_shader {
                format!("Remove transitive `effect(io)` call through `{}` to `{}`; @shader functions must stay pure.", first_hop, sink)
            } else {
                format!("Mark `{}` as `effect(io)` or refactor `{}` to eliminate the `effect(io)` call to `{}`.", f.name, first_hop, sink)
            };
            diags.push(CheckDiagnostic::error(
                "E_TRANSITIVE_IMPURE_CALL", &f.name, first_span,
                format!("`effect(pure)` function `{}` transitively calls `effect(io)` target `{}` via `{}`", f.name, sink, chain_str),
                hint, &prov,
            ));
            sites.push(CheckSite::new(&f.name, CheckKind::EffectPurity, CheckStatus::Error, first_span, sink, chain_str, prov));
        } else {
            sites.push(CheckSite::new(&f.name, CheckKind::EffectPurity, CheckStatus::StaticProven, f.span, &f.name, format!("effect(pure) {}", f.name), "verified transitive effect(pure) across call graph"));
        }
    }
}

fn find_impure_call_chain(root: &str, cg: &ModuleCallGraph) -> Option<(Vec<String>, Span)> {
    let (mut visited, mut parent, mut first_span_for) = (HashSet::from([root.to_string()]), HashMap::new(), HashMap::new());
    let mut q = VecDeque::new();
    for (callee, span) in cg.direct_calls.get(root)? {
        if visited.insert(callee.clone()) {
            parent.insert(callee.clone(), root.to_string());
            first_span_for.insert(callee.clone(), *span);
            q.push_back(callee.clone());
        }
    }
    let mut found = None;
    while let Some(cur) = q.pop_front() {
        if cg.declared_effects.get(&cur) == Some(&EffectKind::Io) || cg.has_await.contains(&cur) {
            found = Some(cur);
            break;
        }
        if let Some(edges) = cg.direct_calls.get(&cur) {
            let root_sp = first_span_for[&cur];
            for (next, _) in edges {
                if visited.insert(next.clone()) {
                    parent.insert(next.clone(), cur.clone());
                    first_span_for.insert(next.clone(), root_sp);
                    q.push_back(next.clone());
                }
            }
        }
    }
    let hit = found?;
    let call_span = first_span_for[&hit];
    let (mut chain, mut cur) = (vec![hit.clone()], hit.clone());
    while let Some(p) = parent.get(&cur) { chain.push(p.clone()); cur = p.clone(); }
    chain.reverse();

    // Extend along downstream `effect(io)` edges to surface the root `extern` sink.
    let (mut seen_tail, mut tail): (HashSet<String>, String) = (chain.iter().cloned().collect(), hit);
    for _ in 0..16 {
        if cg.extern_names.contains(&tail) { break; }
        let next_io = cg.direct_calls.get(&tail).and_then(|edges| {
            edges.iter().find_map(|(callee, _)| {
                (!seen_tail.contains(callee) && (cg.declared_effects.get(callee) == Some(&EffectKind::Io) || cg.has_await.contains(callee)))
                    .then(|| callee.clone())
            })
        });
        if let Some(nxt) = next_io { seen_tail.insert(nxt.clone()); chain.push(nxt.clone()); tail = nxt; } else { break; }
    }
    Some((chain, call_span))
}

struct FnAnalyzer<'a> {
    cg: &'a ModuleCallGraph,
    fn_name: String,
    static_only: bool,
    is_shader: bool,
    vars: VarTable,
    var_types: HashMap<String, HirType>,
    active_leases: Vec<(String, Span)>,
    lease_violated: Vec<bool>,
    recording: bool,
    sites: Vec<CheckSite>,
    diags: Vec<CheckDiagnostic>,
}

impl<'a> FnAnalyzer<'a> {
    fn new(f: &HirFn, cg: &'a ModuleCallGraph) -> Self {
        Self {
            cg, fn_name: f.name.clone(), static_only: f.attrs.verify == Some(VerifyMode::StaticOnly),
            is_shader: f.attrs.shader_workgroup.is_some(), vars: VarTable::new(), var_types: HashMap::new(),
            active_leases: Vec::new(), lease_violated: Vec::new(), recording: true, sites: Vec::new(), diags: Vec::new(),
        }
    }

    fn push_site(&mut self, kind: CheckKind, status: CheckStatus, span: Span, target: impl Into<String>, summary: impl Into<String>, prov: impl Into<String>) {
        if self.recording { self.sites.push(CheckSite::new(&self.fn_name, kind, status, span, target, summary, prov)); }
    }

    fn push_diag(&mut self, code: &str, span: Span, msg: impl Into<String>, hint: impl Into<String>, prov: impl Into<String>) {
        if self.recording { self.diags.push(CheckDiagnostic::error(code, &self.fn_name, span, msg, hint, prov)); }
    }

    fn run(&mut self, f: &HirFn) {
        let mut state = LinState::top(16);
        for p in &f.params { self.register_binding(&mut state, &p.name, &p.ty); }
        for pre in &f.preconditions {
            self.check_expr(pre, &mut state);
            state = self.assume_cond(&state, pre, true);
        }
        let _ = self.eval_stmts(&f.body, state);
    }

    fn register_binding(&mut self, state: &mut LinState, name: &str, ty: &HirType) {
        self.var_types.insert(name.to_string(), ty.clone());
        match ty {
            HirType::Prim(p) if p.is_int() => { let id = self.vars.intern(name); apply_prim_bounds(state, id, *p); }
            t if is_container_ty(t) => { let lv = self.vars.intern_len(name); state.add_ge_const(lv, 0); state.add_le_const(lv, u32::MAX as i128); }
            _ => {}
        }
    }

    fn eval_stmts(&mut self, stmts: &[HirStmt], mut state: LinState) -> (LinState, bool) {
        for stmt in stmts {
            if state.bottom { return (state, true); }
            let (next, returned) = self.eval_stmt(stmt, state);
            state = next;
            if returned { return (LinState::bottom(), true); }
        }
        (state, false)
    }

    fn eval_stmt(&mut self, stmt: &HirStmt, mut state: LinState) -> (LinState, bool) {
        match stmt {
            HirStmt::Let { name, ty, value, .. } => {
                self.check_expr(value, &mut state);
                self.var_types.insert(name.clone(), ty.clone());
                if let HirType::Prim(p) = ty { if p.is_int() { let id = self.vars.intern(name); self.bind_int_var(&mut state, id, value, *p); } }
                else if is_container_ty(ty) { let lv = self.vars.intern_len(name); self.bind_container_len(&mut state, lv, value); }
                (state, false)
            }
            HirStmt::Assign { name, value, span } => {
                if self.is_leased(name) {
                    self.emit_lease_err(name, *span, format!("cannot reassign or detach actively leased `{}` inside `lease({})`", name, name), format!("Move reassignment of `{}` outside the `lease({}) {{ ... }}` block.", name, name));
                }
                self.check_expr(value, &mut state);
                if let Some(HirType::Prim(p)) = self.var_types.get(name).cloned() {
                    if p.is_int() {
                        let id = self.vars.intern(name);
                        if let Some(delta) = self_shift_delta(name, value) { state.shift(id, delta); apply_prim_bounds(&mut state, id, p); }
                        else { self.bind_int_var(&mut state, id, value, p); }
                    }
                } else if self.var_types.get(name).map_or(false, is_container_ty) {
                    let lv = self.vars.intern_len(name);
                    self.bind_container_len(&mut state, lv, value);
                }
                (state, false)
            }
            HirStmt::FieldSet { value, .. } | HirStmt::ExprStmt { expr: value, .. } => { self.check_expr(value, &mut state); (state, false) }
            HirStmt::IndexSet { target, target_ty, index, value, span } => {
                self.check_expr(index, &mut state);
                self.check_expr(value, &mut state);
                if matches!(target_ty, HirType::SharedSlice(_)) {
                    self.push_diag("E_SHARED_NON_ATOMIC_WRITE", *span, format!("non-atomic indexed write `{}[...]` to `SharedSlice` is forbidden (data-race hazard)", target), format!("Use `{}.atomic_store(idx, val)` or `{}.atomic_add(idx, val)` instead of direct indexed assignment.", target, target), "Anti-Cartesian Law 4: SharedSlice<T> requires atomic writes");
                    self.push_site(CheckKind::SharedSliceAtomic, CheckStatus::Error, *span, target, format!("{}[{}] = ...", target, format_expr(index)), "direct non-atomic write on SharedSlice<T>");
                }
                self.check_bounds(&state, target, target, index, *span);
                (state, false)
            }
            HirStmt::TableColSet { table, col_path, index, value, span, .. } => {
                self.check_expr(index, &mut state);
                self.check_expr(value, &mut state);
                self.check_bounds(&state, table, &format!("{}.{}", table, col_path), index, *span);
                (state, false)
            }
            HirStmt::TableRowSet { table, index, value, span, .. } => {
                self.check_expr(index, &mut state);
                self.check_expr(value, &mut state);
                self.check_bounds(&state, table, table, index, *span);
                (state, false)
            }
            HirStmt::Pre { cond, .. } => { self.check_expr(cond, &mut state); (self.assume_cond(&state, cond, true), false) }
            HirStmt::If { cond, then_body, else_body, .. } => {
                self.check_expr(cond, &mut state);
                let (then_in, else_in) = (self.assume_cond(&state, cond, true), self.assume_cond(&state, cond, false));
                let ((then_out, tr), (else_out, er)) = (self.eval_stmts(then_body, then_in), self.eval_stmts(else_body, else_in));
                match (tr, er) {
                    (true, true) => (LinState::bottom(), true),
                    (true, false) => (else_out, false),
                    (false, true) => (then_out, false),
                    (false, false) => (then_out.join(&else_out), false),
                }
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                self.check_expr(start, &mut state);
                self.check_expr(end, &mut state);
                let iv = self.vars.intern(var);
                self.var_types.insert(var.clone(), HirType::Prim(*var_ty));
                let entry = self.apply_for_range_bounds(&state, iv, *var_ty, start, end, *inclusive);
                if entry.bottom { return (state, false); }
                let saved = self.recording;
                self.recording = false;
                let mut inv = entry;
                for iter in 0..MAX_LOOP_ITERS {
                    let iter_in = self.apply_for_range_bounds(&inv, iv, *var_ty, start, end, *inclusive);
                    let (body_out, body_ret) = self.eval_stmts(body, iter_in);
                    if body_ret { break; }
                    let joined = inv.join(&body_out);
                    if joined.constraints_eq(&inv) { break; }
                    inv = if iter >= 1 { inv.widen(&joined) } else { joined };
                }
                inv.close();
                self.recording = saved;
                let final_in = self.apply_for_range_bounds(&inv, iv, *var_ty, start, end, *inclusive);
                let (final_out, _) = self.eval_stmts(body, final_in);
                let mut post = state.join(&final_out);
                post.forget(iv);
                (post, false)
            }
            HirStmt::While { cond, body, .. } => {
                let saved = self.recording;
                self.recording = false;
                let mut inv = state;
                for iter in 0..MAX_LOOP_ITERS {
                    let body_in = self.assume_cond(&inv, cond, true);
                    if body_in.bottom { break; }
                    let (body_out, body_ret) = self.eval_stmts(body, body_in);
                    if body_ret { break; }
                    let joined = inv.join(&body_out);
                    if joined.constraints_eq(&inv) { break; }
                    inv = if iter >= 1 { inv.widen(&joined) } else { joined };
                }
                inv.close();
                self.recording = saved;
                self.check_expr(cond, &mut inv);
                let mut body_in = self.assume_cond(&inv, cond, true);
                self.attach_while_attained_bounds(&mut body_in, cond, body);
                let _ = self.eval_stmts(body, body_in);
                (self.assume_cond(&inv, cond, false), false)
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                self.check_expr(scrutinee, &mut state);
                let scrut_var = match &scrutinee.kind { HirExprKind::Var(n) => self.vars.lookup(n), _ => None };
                let (mut joined, mut all_ret): (Option<LinState>, bool) = (None, !arms.is_empty());
                for arm in arms {
                    let mut arm_st = state.clone();
                    if let (Some(sv), HirPattern::IntLit(k)) = (scrut_var, &arm.pattern) { arm_st.add_eq_const(sv, *k as i128); }
                    let (mut out, ret) = self.eval_stmts(&arm.body, arm_st);
                    if !ret {
                        if let Some(v) = &arm.value { self.check_expr(v, &mut out); }
                        all_ret = false;
                        joined = Some(match joined { None => out, Some(p) => p.join(&out) });
                    }
                }
                if all_ret { (LinState::bottom(), true) } else { (joined.unwrap_or(state), false) }
            }
            HirStmt::Lease { targets, body, span } => {
                let (mut seen, mut conflict) = (HashSet::new(), false);
                for t in targets {
                    if !seen.insert(t.as_str()) {
                        conflict = true;
                        self.emit_lease_err(t, *span, format!("duplicate conflicting lease on `{}` inside `lease({})`", t, targets.join(", ")), format!("Lease `{}` once per lexical `lease(...)` scope.", t));
                    } else if self.is_leased(t) {
                        conflict = true;
                        self.emit_lease_err(t, *span, format!("nested conflicting `lease({})` while `{}` is already leased", t, t), format!("Remove nested `lease({})` or split into non-overlapping lexical scopes.", t));
                    }
                }
                let prev = self.active_leases.len();
                for t in targets { self.active_leases.push((t.clone(), *span)); self.lease_violated.push(conflict); }
                let (out, ret) = self.eval_stmts(body, state);
                let any_viol = self.lease_violated[prev..].iter().any(|&v| v);
                self.active_leases.truncate(prev);
                self.lease_violated.truncate(prev);
                if !any_viol && !targets.is_empty() {
                    let joined = targets.join(", ");
                    self.push_site(CheckKind::LeaseNonAliasing, CheckStatus::StaticProven, *span, &joined, format!("lease({})", joined), "lexical lease non-aliasing and no resize/detach/free proven");
                }
                (out, ret)
            }
            HirStmt::AwaitSlot { expr, span } => {
                if let Some(e) = expr { self.check_expr(e, &mut state); }
                if !self.active_leases.is_empty() {
                    let names: Vec<&str> = self.active_leases.iter().map(|(n, _)| n.as_str()).collect();
                    for v in &mut self.lease_violated { *v = true; }
                    self.push_diag("E_LEASE_ACROSS_AWAIT", *span, format!("`await` suspension point inside active `lease({})`", names.join(", ")), "Close lexical `lease(...)` scope before any `await` suspension point.", "Anti-Cartesian Law 2: lexical lease cannot cross await");
                }
                if self.is_shader {
                    self.push_diag("E_SHADER_FORBIDDEN_EFFECT", *span, "@shader kernel cannot contain `await` suspension points", "Remove `await` from @shader kernels.", "Anti-Cartesian Law 3: @shader excludes async/await");
                }
                (state, false)
            }
            HirStmt::Return { value, .. } => { if let Some(v) = value { self.check_expr(v, &mut state); } (LinState::bottom(), true) }
        }
    }

    fn apply_for_range_bounds(&mut self, base: &LinState, iv: VarId, var_ty: PrimType, start: &HirExpr, end: &HirExpr, inclusive: bool) -> LinState {
        let mut s = base.clone();
        s.forget(iv);
        apply_prim_bounds(&mut s, iv, var_ty);
        let ((start_lin, start_iv), (end_lin, end_iv)) = (self.extract_lin_and_interval(base, start), self.extract_lin_and_interval(base, end));
        let delta = if inclusive { 0i128 } else { -1i128 };
        let lower_ep = match &start_lin {
            LinExpr::Const(c) => { s.add_ge_const(iv, *c); Some(AttainedEndpoint { base: ZERO, offset: *c, bound_label: format_expr(start), inclusive_range: inclusive }) }
            LinExpr::Affine { var, offset } => { s.add_diff(*var, iv, offset.saturating_neg()); Some(AttainedEndpoint { base: *var, offset: *offset, bound_label: format_expr(start), inclusive_range: inclusive }) }
            _ => { if let Some(lo) = start_iv.lo { s.add_ge_const(iv, lo); } None }
        };
        let upper_ep = match &end_lin {
            LinExpr::Const(c) => { let ub = c.saturating_add(delta); s.add_le_const(iv, ub); Some(AttainedEndpoint { base: ZERO, offset: ub, bound_label: format_expr(end), inclusive_range: inclusive }) }
            LinExpr::Affine { var, offset } => { let off = offset.saturating_add(delta); s.add_diff(iv, *var, off); Some(AttainedEndpoint { base: *var, offset: off, bound_label: format_expr(end), inclusive_range: inclusive }) }
            LinExpr::Diff { pos, neg, offset } => {
                if let Some(nl) = base.interval(*neg).lo { s.add_diff(iv, *pos, offset.saturating_sub(nl).saturating_add(delta)); }
                if let Some(hi) = end_iv.hi { s.add_le_const(iv, hi.saturating_add(delta)); }
                None
            }
            _ => { if let Some(hi) = end_iv.hi { s.add_le_const(iv, hi.saturating_add(delta)); } None }
        };
        if lower_ep.is_some() || upper_ep.is_some() { s.attained.insert(iv, AttainedBounds { lower: lower_ep, upper: upper_ep }); }
        s
    }

    fn attach_while_attained_bounds(&mut self, body_in: &mut LinState, cond: &HirExpr, body: &[HirStmt]) {
        let HirExprKind::Binary { op, lhs, rhs } = &cond.kind else { return };
        if !matches!(op, BinOp::Lt | BinOp::Le) { return; }
        let HirExprKind::Var(var_name) = &lhs.kind else { return };
        if !body_increments_var_by_one(body, var_name) { return; }
        let Some(vid) = self.vars.lookup(var_name) else { return };
        let (rhs_lin, _) = self.extract_lin_and_interval(body_in, rhs);
        let (inclusive, delta, label) = (*op == BinOp::Le, if *op == BinOp::Le { 0 } else { -1 }, format_expr(rhs));
        let ep = match rhs_lin {
            LinExpr::Const(c) => Some(AttainedEndpoint { base: ZERO, offset: c + delta, bound_label: label, inclusive_range: inclusive }),
            LinExpr::Affine { var, offset } => Some(AttainedEndpoint { base: var, offset: offset + delta, bound_label: label, inclusive_range: inclusive }),
            _ => None,
        };
        if let Some(upper) = ep { body_in.attained.entry(vid).or_default().upper = Some(upper); }
    }

    fn check_expr(&mut self, expr: &HirExpr, state: &mut LinState) {
        if state.bottom { return; }
        match &expr.kind {
            HirExprKind::Binary { op: BinOp::And, lhs, rhs } => {
                self.check_expr(lhs, state);
                let mut rs = self.assume_cond(state, lhs, true);
                self.check_expr(rhs, &mut rs);
                return;
            }
            HirExprKind::Binary { op: BinOp::Or, lhs, rhs } => {
                self.check_expr(lhs, state);
                let mut rs = self.assume_cond(state, lhs, false);
                self.check_expr(rhs, &mut rs);
                return;
            }
            HirExprKind::Binary { op: BinOp::Div | BinOp::Rem, lhs, rhs } => {
                self.check_expr(lhs, state);
                self.check_expr(rhs, state);
                if matches!(rhs.ty, HirType::Prim(p) if p.is_int()) { self.check_divisor(state, rhs, expr.span); }
                return;
            }
            HirExprKind::SliceGet { slice: base, index } | HirExprKind::BufferGet { buffer: base, index } => {
                self.check_expr(base, state);
                self.check_expr(index, state);
                if let Some(c) = container_root_name(base) { self.check_bounds(state, &c, &format_expr(base), index, expr.span); }
                return;
            }
            HirExprKind::TableColGet { table, col_path, index, .. } => {
                self.check_expr(index, state);
                self.check_bounds(state, table, &format!("{}.{}", table, col_path), index, expr.span);
                return;
            }
            HirExprKind::TableRowGet { table, index, .. } => { self.check_expr(index, state); self.check_bounds(state, table, table, index, expr.span); return; }
            HirExprKind::SharedAtomicLoad { target, index } => {
                self.check_expr(index, state);
                self.push_site(CheckKind::SharedSliceAtomic, CheckStatus::StaticProven, expr.span, target, format!("{}.atomic_load(...)", target), "atomic SharedSlice<T> access verified (Anti-Cartesian Law 4)");
                self.check_bounds(state, target, target, index, expr.span);
                return;
            }
            HirExprKind::SharedAtomicAdd { target, index, value } | HirExprKind::SharedAtomicStore { target, index, value } => {
                let op = if matches!(expr.kind, HirExprKind::SharedAtomicAdd { .. }) { "atomic_add" } else { "atomic_store" };
                self.check_expr(index, state);
                self.check_expr(value, state);
                self.push_site(CheckKind::SharedSliceAtomic, CheckStatus::StaticProven, expr.span, target, format!("{}.{}(...)", target, op), "atomic SharedSlice<T> access verified (Anti-Cartesian Law 4)");
                self.check_bounds(state, target, target, index, expr.span);
                return;
            }
            HirExprKind::BufferPush { buffer: t, byte: v } | HirExprKind::TablePush { table: t, value: v } | HirExprKind::PoolAlloc { pool: t, value: v } => {
                let (kind, op) = match &expr.kind {
                    HirExprKind::BufferPush { .. } => ("Buffer", "push"),
                    HirExprKind::TablePush { .. } => ("Table", "push"),
                    _ => ("Pool", "alloc"),
                };
                self.check_expr(v, state);
                if self.is_leased(t) {
                    self.emit_lease_err(t, expr.span, format!("cannot resize/{} leased {} `{}` inside `lease({})`", op, kind, t, t), format!("Move `{}.{}(...)` outside the `lease({}) {{ ... }}` block.", t, op, t));
                }
                let lv = self.vars.intern_len(t);
                state.shift(lv, 1);
                return;
            }
            HirExprKind::PoolFree { pool: t, handle } => {
                self.check_expr(handle, state);
                if self.is_leased(t) {
                    self.emit_lease_err(t, expr.span, format!("cannot free/detach handle in leased Pool `{}` inside `lease({})`", t, t), format!("Move `{}.free(...)` outside `lease({})` to prevent use-after-detach.", t, t));
                }
                let lv = self.vars.intern_len(t);
                state.shift(lv, -1);
                state.add_ge_const(lv, 0);
                return;
            }
            HirExprKind::Call { callee, args, .. } => {
                for a in args { self.check_expr(a, state); }
                self.check_call_leases_and_effects(callee, args, expr.span, state);
                return;
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                self.check_expr(cond, state);
                let (mut ts, mut es) = (self.assume_cond(state, cond, true), self.assume_cond(state, cond, false));
                self.check_expr(then_expr, &mut ts);
                self.check_expr(else_expr, &mut es);
                return;
            }
            HirExprKind::MatchExpr { scrutinee, arms } => {
                self.check_expr(scrutinee, state);
                for a in arms {
                    let (mut arm_st, ret) = self.eval_stmts(&a.body, state.clone());
                    if !ret { if let Some(v) = &a.value { self.check_expr(v, &mut arm_st); } }
                }
                return;
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                let (mut bs, ret) = self.eval_stmts(stmts, state.clone());
                if !ret { if let Some(t) = tail { self.check_expr(t, &mut bs); } }
                return;
            }
            _ => {}
        }
        expr.for_each_child(&mut |c| self.check_expr(c, state));
    }

    fn check_call_leases_and_effects(&mut self, callee: &str, args: &[HirExpr], span: Span, state: &mut LinState) {
        let lower = callee.to_ascii_lowercase();
        let looks_detach = DETACH_NAME_TOKENS.iter().any(|tok| lower.contains(tok));
        let (inout_flags, mut_flags) = (self.cg.inout_params.get(callee), self.cg.param_struct_mut.get(callee));
        let mut seen_inout = HashSet::new();
        for (i, arg) in args.iter().enumerate() {
            let HirExprKind::Var(vname) = &arg.kind else { continue };
            let is_inout = inout_flags.and_then(|v| v.get(i).copied()).unwrap_or(false);
            let mutates = mut_flags.and_then(|v| v.get(i).copied()).unwrap_or(false);
            if is_inout && !seen_inout.insert(vname.as_str()) {
                self.emit_lease_err(vname, span, format!("conflicting aliased `inout` argument `{}` passed multiple times to `{}`", vname, callee), format!("Pass distinct non-aliasing buffers to `{}`.", callee));
            }
            if self.is_leased(vname) && (is_inout || mutates || looks_detach) {
                self.emit_lease_err(vname, span, format!("cannot pass leased `{}` to mutating/detaching call `{}(...)` inside `lease({})`", vname, callee, vname), format!("Close `lease({})` before calling `{}` or pass an immutable read-only view.", vname, callee));
            }
            if is_inout && matches!(self.var_types.get(vname), Some(HirType::Buffer | HirType::Table(_) | HirType::Pool(_))) {
                let lv = self.vars.intern_len(vname);
                state.forget(lv);
                state.add_ge_const(lv, 0);
                state.add_le_const(lv, u32::MAX as i128);
            }
        }
    }

    fn is_leased(&self, name: &str) -> bool { self.active_leases.iter().any(|(n, _)| n == name) }

    fn emit_lease_err(&mut self, target: &str, span: Span, message: String, fix_hint: String) {
        for (i, (n, _)) in self.active_leases.iter().enumerate() { if n == target { self.lease_violated[i] = true; } }
        self.push_diag("E_LEASE_MUTATION_OR_DETACH", span, message, fix_hint, format!("lexical lease({}) active at {}:{}", target, span.line, span.col));
        self.push_site(CheckKind::LeaseNonAliasing, CheckStatus::Error, span, target, format!("lease({}) violation", target), "lexical lease mutation/detach/aliasing conflict");
    }

    fn check_bounds(&mut self, state: &LinState, container: &str, target_disp: &str, index: &HirExpr, span: Span) {
        if !self.recording || state.bottom { return; }
        let len_var = self.vars.intern_len(container);
        let (idx_lin, idx_iv) = self.extract_lin_and_interval(state, index);
        let (idx_str, expr_summary) = (format_expr(index), format!("{}[{}]", target_disp, format_expr(index)));

        // 1. StaticProven: 0 <= idx && idx < len(container)
        let lower_ok = state.lower_diff_expr(&idx_lin, ZERO).map_or(false, |lb| lb >= 0) || idx_iv.lo.map_or(false, |lo| lo >= 0);
        let upper_ok = state.upper_diff_expr(&idx_lin, len_var).map_or(false, |ub| ub <= -1)
            || matches!((idx_iv.hi, state.interval(len_var).lo), (Some(hi), Some(llo)) if hi < llo);
        if lower_ok && upper_ok {
            let note = state.upper_diff_expr(&idx_lin, len_var).map(|d| format!("{} - {}.len() <= {}", idx_str, container, d))
                .unwrap_or_else(|| format!("{} in {} < {}.len()", idx_str, idx_iv.format_range(), container));
            self.push_site(CheckKind::Bounds, CheckStatus::StaticProven, span, target_disp, expr_summary, format!("proven 0 <= {} and {}", idx_str, note));
            return;
        }

        // 2a. Definitely negative (< 0) or definitely >= len(container)
        if state.upper_diff_expr(&idx_lin, ZERO).map_or(false, |ub| ub < 0) || idx_iv.hi.map_or(false, |hi| hi < 0) {
            let prov = format!("index interval {} strictly below 0", idx_iv.format_range());
            self.push_diag("E_BOUNDS_PROVEN_OOB", span, format!("index `{}` into `{}` is statically provably negative (< 0)", idx_str, target_disp), format!("Ensure index `{}` is non-negative (`>= 0`) or guard with `if {} >= 0 {{ ... }}`.", idx_str, idx_str), &prov);
            self.push_site(CheckKind::Bounds, CheckStatus::Error, span, target_disp, expr_summary, prov);
            return;
        }
        if state.lower_diff_expr(&idx_lin, len_var).map_or(false, |lb| lb >= 0)
            || matches!((idx_iv.lo, state.interval(len_var).hi), (Some(lo), Some(lhi)) if lo >= lhi)
        {
            let prov = format!("proven {} - {}.len() >= 0", idx_str, container);
            self.push_diag("E_BOUNDS_PROVEN_OOB", span, format!("index `{}` into `{}` is statically out of bounds (`{} >= {}.len()`)", idx_str, target_disp, idx_str, container), format!("Ensure index `{}` satisfies `0 <= {} < {}.len()` or guard with `if {} < {}.len()`.", idx_str, idx_str, container, idx_str, container), &prov);
            self.push_site(CheckKind::Bounds, CheckStatus::Error, span, target_disp, expr_summary, prov);
            return;
        }

        // 2b. Attained loop-endpoint counterexample (e.g., `for i in 0..len { s[i + 1] }`).
        if let LinExpr::Affine { var, offset } = idx_lin {
            if let Some(att) = state.attained.get(&var) {
                if let Some(up) = &att.upper {
                    let at_ep = LinExpr::Affine { var: up.base, offset: up.offset.saturating_add(offset) };
                    let req_pos = (up.base != ZERO).then_some(len_var);
                    if state.lower_diff_expr(&at_ep, len_var).map_or(false, |d| d >= 0)
                        && state.is_endpoint_feasible(var, up.base, up.offset, req_pos)
                    {
                        let (vname, ep) = (self.vars.display_name(var), format_endpoint(&self.vars, up.base, up.offset));
                        let hint = if up.inclusive_range && offset == 0 {
                            format!("Change inclusive loop bound 0..={} to 0..{} or guard with if {} < {}.len()", up.bound_label, up.bound_label, idx_str, container)
                        } else if offset >= 1 {
                            format!("Change loop upper bound to 0..({} - {}) or guard with if {} < {}.len()", up.bound_label, offset, idx_str, container)
                        } else {
                            format!("Tighten loop upper bound below {}.len() or guard with if {} < {}.len()", container, idx_str, container)
                        };
                        let prov = format!("counterexample: {} = {} => {} >= {}.len()", vname, ep, idx_str, container);
                        self.push_diag("E_BOUNDS_PROVEN_OOB", span, format!("out-of-bounds index `{}` on `{}` at loop upper endpoint `{} = {}`", idx_str, target_disp, vname, ep), hint, &prov);
                        self.push_site(CheckKind::Bounds, CheckStatus::Error, span, target_disp, expr_summary, prov);
                        return;
                    }
                }
                if let Some(lo) = &att.lower {
                    let at_ep = LinExpr::Affine { var: lo.base, offset: lo.offset.saturating_add(offset) };
                    let req_pos = (lo.base != ZERO).then_some(len_var);
                    if state.upper_diff_expr(&at_ep, ZERO).map_or(false, |u| u < 0)
                        && state.is_endpoint_feasible(var, lo.base, lo.offset, req_pos)
                    {
                        let (vname, ep) = (self.vars.display_name(var), format_endpoint(&self.vars, lo.base, lo.offset));
                        let hi_lbl = att.upper.as_ref().map(|u| u.bound_label.as_str()).unwrap_or("len");
                        let start_fix = offset.saturating_neg().max(1);
                        let prov = format!("counterexample: {} = {} => {} < 0", vname, ep, idx_str);
                        self.push_diag("E_BOUNDS_PROVEN_OOB", span, format!("negative out-of-bounds index `{}` on `{}` at loop lower endpoint `{} = {}`", idx_str, target_disp, vname, ep), format!("Start loop at {}..{} or guard with if {} >= {}", start_fix, hi_lbl, vname, start_fix), &prov);
                        self.push_site(CheckKind::Bounds, CheckStatus::Error, span, target_disp, expr_summary, prov);
                        return;
                    }
                }
            }
        }

        // 3. Fallback (`CheckedAtRuntime` or `@verify(static_only)` -> `E_STATIC_ONLY_UNPROVEN`).
        let is_nonlin = matches!(idx_lin, LinExpr::NonLinear | LinExpr::Scaled { .. })
            || matches!(idx_lin, LinExpr::Affine { var, .. } if state.non_linear_vars.contains_key(&var));
        let reason = if is_nonlin {
            format!("non-linear index `{}` outside decidable linear-interval fragment", idx_str)
        } else {
            format!("index `{}` (interval {}) not statically proven within `0..{}.len()`", idx_str, idx_iv.format_range(), container)
        };
        if self.static_only {
            self.push_diag("E_STATIC_ONLY_UNPROVEN", span, format!("`@verify(static_only)` rejected unproven bounds on `{}`: {}", expr_summary, reason), format!("Guard with `if {} < {}.len() {{ ... }}`, add a `pre(...)` contract, or remove `@verify(static_only)`.", idx_str, container), &reason);
            self.push_site(CheckKind::Bounds, CheckStatus::Error, span, target_disp, expr_summary, reason);
        } else {
            self.push_site(CheckKind::Bounds, CheckStatus::CheckedAtRuntime, span, target_disp, expr_summary, format!("checked_at_runtime fallback guard: {}", reason));
        }
    }

    fn check_divisor(&mut self, state: &LinState, rhs: &HirExpr, span: Span) {
        if !self.recording || state.bottom { return; }
        let (div_lin, div_iv) = self.extract_lin_and_interval(state, rhs);
        let div_str = format_expr(rhs);
        let proven_nz = div_iv.excludes_zero()
            || matches!(div_lin, LinExpr::Const(c) if c != 0)
            || matches!(div_lin, LinExpr::Affine { var, offset } if state.proves_neq(var, ZERO, offset.saturating_neg()))
            || matches!(div_lin, LinExpr::Diff { pos, neg, offset } if state.proves_neq(pos, neg, offset.saturating_neg()));
        if proven_nz {
            self.push_site(CheckKind::Divisor, CheckStatus::StaticProven, span, &div_str, format!("divisor `{}` != 0", div_str), format!("proven non-zero (interval {})", div_iv.format_range()));
            return;
        }
        let mut zero_prov = (div_iv.is_definitely_zero() || div_lin == LinExpr::Const(0)).then(|| format!("divisor `{}` evaluates to constant 0", div_str));
        if zero_prov.is_none() {
            if let LinExpr::Affine { var, offset } = div_lin {
                if let Some(att) = state.attained.get(&var) {
                    for ep in [att.lower.as_ref(), att.upper.as_ref()].into_iter().flatten() {
                        if ep.base == ZERO && ep.offset.saturating_add(offset) == 0 && state.is_endpoint_feasible(var, ZERO, ep.offset, None) {
                            zero_prov = Some(format!("counterexample: {} = {} => divisor `{}` == 0", self.vars.display_name(var), ep.offset, div_str));
                            break;
                        }
                    }
                }
            }
        }
        if let Some(prov) = zero_prov {
            self.push_diag("E_DIV_BY_ZERO_POSSIBLE", span, format!("integer division/modulo by provably reachable zero divisor `{}`", div_str), format!("Guard divisor with `if {} != 0 {{ ... }}` or add `pre({} != 0)`.", div_str, div_str), &prov);
            self.push_site(CheckKind::Divisor, CheckStatus::Error, span, &div_str, format!("divisor `{}`", div_str), prov);
            return;
        }
        let reason = format!("integer divisor `{}` (interval {}) not statically proven non-zero", div_str, div_iv.format_range());
        if self.static_only {
            self.push_diag("E_STATIC_ONLY_UNPROVEN", span, format!("`@verify(static_only)` rejected unproven divisor `{}`", div_str), format!("Add `pre({} != 0)` or guard with `if {} != 0 {{ ... }}`.", div_str, div_str), &reason);
            self.push_site(CheckKind::Divisor, CheckStatus::Error, span, &div_str, format!("divisor `{}`", div_str), reason);
        } else {
            self.push_site(CheckKind::Divisor, CheckStatus::CheckedAtRuntime, span, &div_str, format!("divisor `{}`", div_str), format!("checked_at_runtime fallback guard: {}", reason));
        }
    }

    fn assume_cond(&mut self, state: &LinState, cond: &HirExpr, truth: bool) -> LinState {
        if state.bottom { return state.clone(); }
        match &cond.kind {
            HirExprKind::BoolLit(b) => if *b == truth { state.clone() } else { LinState::bottom() },
            HirExprKind::Unary { op: UnaryOp::Not, expr } => self.assume_cond(state, expr, !truth),
            HirExprKind::Binary { op: BinOp::And, lhs, rhs } => {
                if truth { let s1 = self.assume_cond(state, lhs, true); self.assume_cond(&s1, rhs, true) }
                else { self.assume_cond(state, lhs, false).join(&self.assume_cond(state, rhs, false)) }
            }
            HirExprKind::Binary { op: BinOp::Or, lhs, rhs } => {
                if truth { self.assume_cond(state, lhs, true).join(&self.assume_cond(state, rhs, true)) }
                else { let s1 = self.assume_cond(state, lhs, false); self.assume_cond(&s1, rhs, false) }
            }
            HirExprKind::Binary { op, lhs, rhs } if matches!(op, BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne) => {
                let eff_op = if truth { *op } else { negate_cmp(*op) };
                let ((ll, _), (rl, _)) = (self.extract_lin_and_interval(state, lhs), self.extract_lin_and_interval(state, rhs));
                let mut out = state.clone();
                apply_lin_cmp(&mut out, eff_op, &ll, &rl);
                out
            }
            _ => state.clone(),
        }
    }

    fn bind_int_var(&mut self, state: &mut LinState, id: VarId, value: &HirExpr, prim: PrimType) {
        let (lin, iv) = self.extract_lin_and_interval(state, value);
        let propagated = match &lin {
            LinExpr::Affine { var, offset } if *var != id => state.attained.get(var).map(|ab| AttainedBounds {
                lower: ab.lower.as_ref().map(|e| AttainedEndpoint { base: e.base, offset: e.offset.saturating_add(*offset), bound_label: e.bound_label.clone(), inclusive_range: e.inclusive_range }),
                upper: ab.upper.as_ref().map(|e| AttainedEndpoint { base: e.base, offset: e.offset.saturating_add(*offset), bound_label: e.bound_label.clone(), inclusive_range: e.inclusive_range }),
            }),
            _ => None,
        };
        let is_self = matches!(lin, LinExpr::Affine { var, .. } if var == id);
        state.forget(id);
        apply_prim_bounds(state, id, prim);
        match lin {
            LinExpr::Const(c) => state.add_eq_const(id, c),
            LinExpr::Affine { var, offset } if !is_self => {
                state.add_eq_offset(id, var, offset);
                if let Some(ab) = propagated { state.attained.insert(id, ab); }
            }
            LinExpr::NonLinear => {
                if let Some(lo) = iv.lo { state.add_ge_const(id, lo); }
                if let Some(hi) = iv.hi { state.add_le_const(id, hi); }
                state.non_linear_vars.insert(id, format_expr(value));
            }
            _ => {
                if let Some(lo) = iv.lo { state.add_ge_const(id, lo); }
                if let Some(hi) = iv.hi { state.add_le_const(id, hi); }
            }
        }
    }

    fn bind_container_len(&mut self, state: &mut LinState, lv: VarId, value: &HirExpr) {
        state.forget(lv);
        state.add_ge_const(lv, 0);
        state.add_le_const(lv, u32::MAX as i128);
        match &value.kind {
            HirExprKind::TableNew { .. } | HirExprKind::BufferNew { .. } | HirExprKind::PoolNew { .. } => state.add_eq_const(lv, 0),
            HirExprKind::SliceNew { len, .. } | HirExprKind::SharedSliceNew { len, .. } => self.bind_int_var(state, lv, len, PrimType::U32),
            HirExprKind::TableColSlice { table, .. } => { let tlv = self.vars.intern_len(table); state.add_eq_offset(lv, tlv, 0); }
            HirExprKind::Var(other) => { let olv = self.vars.intern_len(other); state.add_eq_offset(lv, olv, 0); }
            HirExprKind::HigherOrderMap { source, .. } => if let Some(r) = container_root_name(source) { let slv = self.vars.intern_len(&r); state.add_eq_offset(lv, slv, 0); },
            HirExprKind::HigherOrderFilter { source, .. } => if let Some(r) = container_root_name(source) { let slv = self.vars.intern_len(&r); state.add_diff(lv, slv, 0); },
            _ => {}
        }
    }

    fn extract_lin_and_interval(&mut self, state: &LinState, expr: &HirExpr) -> (LinExpr, Interval) {
        match &expr.kind {
            HirExprKind::IntLit(v) => (LinExpr::Const(*v as i128), Interval::exact(*v as i128)),
            HirExprKind::UIntLit(v) => (LinExpr::Const(*v as i128), Interval::exact(*v as i128)),
            HirExprKind::Var(name) => { let id = self.vars.intern(name); (LinExpr::Affine { var: id, offset: 0 }, state.interval(id)) }
            HirExprKind::SliceLen { slice: b } | HirExprKind::BufferLen { buffer: b } => {
                container_root_name(b).map(|r| { let lv = self.vars.intern_len(&r); (LinExpr::Affine { var: lv, offset: 0 }, state.interval(lv)) })
                    .unwrap_or((LinExpr::NonLinear, Interval::NON_NEG))
            }
            HirExprKind::TableLen { table: t } | HirExprKind::SharedLen { target: t } | HirExprKind::PoolLen { pool: t } => {
                let lv = self.vars.intern_len(t); (LinExpr::Affine { var: lv, offset: 0 }, state.interval(lv))
            }
            HirExprKind::Unary { op: UnaryOp::Neg, expr: inner } => { let (l, iv) = self.extract_lin_and_interval(state, inner); (l.negate(), iv.neg()) }
            HirExprKind::Cast { expr: inner, to } if to.is_int() => {
                let (l, iv) = self.extract_lin_and_interval(state, inner);
                let (tmin, tmax) = prim_range(*to);
                let fits = matches!((iv.lo, iv.hi), (Some(lo), Some(hi)) if lo >= tmin && hi <= tmax);
                let widening = matches!((&inner.ty, to), (HirType::Prim(PrimType::U8), PrimType::U32 | PrimType::U64 | PrimType::I32 | PrimType::I64) | (HirType::Prim(PrimType::U32), PrimType::U64 | PrimType::I64) | (HirType::Prim(PrimType::I32), PrimType::I64));
                if fits || widening { (l, iv) }
                else { (LinExpr::NonLinear, Interval { lo: Some(iv.lo.map_or(tmin, |x| x.max(tmin))), hi: Some(iv.hi.map_or(tmax, |x| x.min(tmax))) }) }
            }
            HirExprKind::Binary { op, lhs, rhs } => {
                let ((ll, liv), (rl, riv)) = (self.extract_lin_and_interval(state, lhs), self.extract_lin_and_interval(state, rhs));
                match op {
                    BinOp::Add => { let lin = ll.add(rl); let iv = tighten_interval(state, &lin, liv.add(riv)); (lin, iv) }
                    BinOp::Sub => { let lin = ll.sub(rl); let iv = tighten_interval(state, &lin, liv.sub(riv)); (lin, iv) }
                    BinOp::Mul => { let lin = ll.mul(rl); let iv = tighten_interval(state, &lin, liv.mul(riv)); (lin, iv) }
                    _ => (LinExpr::NonLinear, prim_interval_of(&expr.ty)),
                }
            }
            _ => (LinExpr::NonLinear, prim_interval_of(&expr.ty)),
        }
    }
}

fn tighten_interval(state: &LinState, lin: &LinExpr, raw: Interval) -> Interval {
    let ev = state.eval_interval(lin);
    Interval {
        lo: match (raw.lo, ev.lo) { (Some(a), Some(b)) => Some(a.max(b)), (Some(a), None) | (None, Some(a)) => Some(a), _ => None },
        hi: match (raw.hi, ev.hi) { (Some(a), Some(b)) => Some(a.min(b)), (Some(a), None) | (None, Some(a)) => Some(a), _ => None },
    }
}

fn apply_lin_cmp(state: &mut LinState, op: BinOp, lhs: &LinExpr, rhs: &LinExpr) {
    match lhs.clone().sub(rhs.clone()) {
        LinExpr::Const(c) => {
            let ok = match op { BinOp::Lt => c < 0, BinOp::Le => c <= 0, BinOp::Gt => c > 0, BinOp::Ge => c >= 0, BinOp::Eq => c == 0, BinOp::Ne => c != 0, _ => true };
            if !ok { state.bottom = true; }
        }
        LinExpr::Affine { var, offset } => {
            let rc = offset.saturating_neg();
            match op {
                BinOp::Lt => state.add_le_const(var, rc.saturating_sub(1)), BinOp::Le => state.add_le_const(var, rc),
                BinOp::Gt => state.add_ge_const(var, rc.saturating_add(1)), BinOp::Ge => state.add_ge_const(var, rc),
                BinOp::Eq => state.add_eq_const(var, rc), BinOp::Ne => state.add_neq(var, ZERO, rc), _ => {}
            }
        }
        LinExpr::Diff { pos, neg, offset } => {
            let k = offset.saturating_neg();
            match op {
                BinOp::Lt => state.add_diff(pos, neg, k.saturating_sub(1)), BinOp::Le => state.add_diff(pos, neg, k),
                BinOp::Gt => state.add_diff(neg, pos, offset.saturating_sub(1)), BinOp::Ge => state.add_diff(neg, pos, offset),
                BinOp::Eq => state.add_eq_offset(pos, neg, k), BinOp::Ne => state.add_neq(pos, neg, k), _ => {}
            }
        }
        LinExpr::Scaled { coeff, var, offset } if coeff != 0 => {
            let (c, eff_op, rc) = if coeff > 0 { (coeff, op, offset.saturating_neg()) } else { (coeff.saturating_neg(), flip_cmp(op), offset) };
            match eff_op {
                BinOp::Lt => state.add_le_const(var, floor_div(rc - 1, c)), BinOp::Le => state.add_le_const(var, floor_div(rc, c)),
                BinOp::Gt => state.add_ge_const(var, ceil_div(rc + 1, c)), BinOp::Ge => state.add_ge_const(var, ceil_div(rc, c)),
                BinOp::Eq => if rc % c == 0 { state.add_eq_const(var, rc / c); } else { state.bottom = true; },
                BinOp::Ne if rc % c == 0 => state.add_neq(var, ZERO, rc / c),
                _ => {}
            }
        }
        _ => {}
    }
}

fn floor_div(a: i128, b: i128) -> i128 { let (q, r) = (a / b, a % b); if r != 0 && ((r < 0) != (b < 0)) { q - 1 } else { q } }
fn ceil_div(a: i128, b: i128) -> i128 { let (q, r) = (a / b, a % b); if r != 0 && ((r > 0) == (b > 0)) { q + 1 } else { q } }
fn negate_cmp(op: BinOp) -> BinOp { match op { BinOp::Lt => BinOp::Ge, BinOp::Le => BinOp::Gt, BinOp::Gt => BinOp::Le, BinOp::Ge => BinOp::Lt, BinOp::Eq => BinOp::Ne, BinOp::Ne => BinOp::Eq, o => o } }
fn flip_cmp(op: BinOp) -> BinOp { match op { BinOp::Lt => BinOp::Gt, BinOp::Le => BinOp::Ge, BinOp::Gt => BinOp::Lt, BinOp::Ge => BinOp::Le, o => o } }
fn is_container_ty(ty: &HirType) -> bool { matches!(ty, HirType::Slice(_) | HirType::Buffer | HirType::Table(_) | HirType::SharedSlice(_) | HirType::Pool(_)) }

fn prim_range(p: PrimType) -> (i128, i128) {
    match p {
        PrimType::U8 => (0, u8::MAX as i128), PrimType::U32 => (0, u32::MAX as i128), PrimType::U64 => (0, u64::MAX as i128),
        PrimType::I32 => (i32::MIN as i128, i32::MAX as i128), _ => (i64::MIN as i128, i64::MAX as i128),
    }
}

fn prim_interval_of(ty: &HirType) -> Interval {
    match ty { HirType::Prim(p) if p.is_int() => { let (lo, hi) = prim_range(*p); Interval::range(lo, hi) } _ => Interval::TOP }
}

fn apply_prim_bounds(state: &mut LinState, id: VarId, p: PrimType) {
    if p.is_int() { let (lo, hi) = prim_range(p); state.add_ge_const(id, lo); state.add_le_const(id, hi); }
}

fn self_shift_delta(var: &str, expr: &HirExpr) -> Option<i128> {
    let HirExprKind::Binary { op, lhs, rhs } = &expr.kind else { return None };
    match op {
        BinOp::Add => match (&lhs.kind, &rhs.kind) {
            (HirExprKind::Var(v), HirExprKind::IntLit(k)) | (HirExprKind::IntLit(k), HirExprKind::Var(v)) if v == var => Some(*k as i128),
            (HirExprKind::Var(v), HirExprKind::UIntLit(k)) | (HirExprKind::UIntLit(k), HirExprKind::Var(v)) if v == var => Some(*k as i128),
            _ => None,
        },
        BinOp::Sub => match (&lhs.kind, &rhs.kind) {
            (HirExprKind::Var(v), HirExprKind::IntLit(k)) if v == var => Some(-(*k as i128)),
            (HirExprKind::Var(v), HirExprKind::UIntLit(k)) if v == var => Some(-(*k as i128)),
            _ => None,
        },
        _ => None,
    }
}

fn body_increments_var_by_one(stmts: &[HirStmt], var: &str) -> bool {
    stmts.iter().any(|s| match s {
        HirStmt::Assign { name, value, .. } if name == var => self_shift_delta(var, value) == Some(1),
        HirStmt::If { then_body, else_body, .. } => body_increments_var_by_one(then_body, var) || body_increments_var_by_one(else_body, var),
        HirStmt::Lease { body, .. } => body_increments_var_by_one(body, var),
        _ => false,
    })
}

fn container_root_name(expr: &HirExpr) -> Option<String> {
    match &expr.kind { HirExprKind::Var(v) => Some(v.clone()), HirExprKind::TableColSlice { table, .. } => Some(table.clone()), _ => None }
}

fn format_endpoint(vars: &VarTable, base: VarId, offset: i128) -> String {
    if base == ZERO { offset.to_string() }
    else if offset == 0 { vars.display_name(base) }
    else if offset > 0 { format!("{} + {}", vars.display_name(base), offset) }
    else { format!("{} - {}", vars.display_name(base), offset.saturating_neg()) }
}

pub(crate) fn format_expr(expr: &HirExpr) -> String {
    match &expr.kind {
        HirExprKind::IntLit(v) => v.to_string(),
        HirExprKind::UIntLit(v) => v.to_string(),
        HirExprKind::FloatLit(v) => format!("{}", v),
        HirExprKind::BoolLit(b) => b.to_string(),
        HirExprKind::VoidLit => "()".into(),
        HirExprKind::Var(v) => v.clone(),
        HirExprKind::Unary { op, expr } => format!("{}{}", match op { UnaryOp::Neg => "-", UnaryOp::Not => "!", UnaryOp::BitNot => "~" }, format_expr(expr)),
        HirExprKind::Binary { op, lhs, rhs } => {
            let s = match op {
                BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*", BinOp::Div => "/", BinOp::Rem => "%",
                BinOp::BitAnd => "&", BinOp::BitOr => "|", BinOp::BitXor => "^", BinOp::Shl => "<<", BinOp::Shr => ">>",
                BinOp::Eq => "==", BinOp::Ne => "!=", BinOp::Lt => "<", BinOp::Le => "<=", BinOp::Gt => ">", BinOp::Ge => ">=",
                BinOp::And => "&&", BinOp::Or => "||",
            };
            format!("{} {} {}", format_expr(lhs), s, format_expr(rhs))
        }
        HirExprKind::Cast { expr, to } => format!("{}({})", to.name(), format_expr(expr)),
        HirExprKind::SliceLen { slice: b } | HirExprKind::BufferLen { buffer: b } => format!("{}.len()", format_expr(b)),
        HirExprKind::TableLen { table: t } | HirExprKind::SharedLen { target: t } | HirExprKind::PoolLen { pool: t } => format!("{}.len()", t),
        HirExprKind::TableColSlice { table, col_path, .. } => format!("{}.{}", table, col_path),
        HirExprKind::Call { callee, .. } => format!("{}(...)", callee),
        HirExprKind::Intrinsic { op, .. } => format!("{}(...)", op.name()),
        HirExprKind::FieldGet { base, field } => format!("{}.{}", format_expr(base), field),
        _ => "<expr>".into(),
    }
}
