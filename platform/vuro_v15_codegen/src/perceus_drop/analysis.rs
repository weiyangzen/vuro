// SPDX-License-Identifier: Apache-2.0
//! Deterministic Perceus ownership, lexical drop, and in-place container reuse analysis
//! aligned with `formal/Specs/ZVuroRaisinBridge.lean::perceus_region_drop_no_use_after_free` (`VUR-Z-004`).

use std::collections::{BTreeMap, BTreeSet};

use vuro_v15_unified::{HirExpr, HirExprKind, HirFn, HirModule, HirStmt, HirType};

/// Ownership state mirror of `Specs.ZVuroRaisinBridge.OwnershipState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipState {
    Live,
    Moved,
    Dropped,
}

impl OwnershipState {
    pub const fn can_use(self) -> bool {
        matches!(self, Self::Live)
    }

    /// Mirrors `Specs.ZVuroRaisinBridge.dropBinding`: succeeds only once from `Live -> Dropped`.
    pub const fn drop_once(self) -> Option<Self> {
        match self {
            Self::Live => Some(Self::Dropped),
            Self::Moved | Self::Dropped => None,
        }
    }
}

/// Returns true iff `ty` owns a heap-backed C11 container buffer requiring deterministic drop.
pub fn is_heap_owned_type(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::Table(_)
            | HirType::Pool(_)
            | HirType::Buffer
            | HirType::Slice(_)
            | HirType::SharedSlice(_)
    )
}

/// Identified in-place Perceus reuse opportunity: dead container `donor` can supply its
/// allocation directly to fresh container `recipient` of identical type (`0` malloc/free).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReuseSite {
    pub donor_var: String,
    pub recipient_var: String,
    pub ty: HirType,
    pub stmt_index: usize,
}

/// Planned drop event for one owned local binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropAction {
    pub var_name: String,
    pub ty: HirType,
    pub scope_depth: usize,
    pub reason: String,
}

/// Complete Perceus ownership, drop, and reuse plan for one HIR function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnPerceusPlan {
    pub fn_name: String,
    pub owned_locals: Vec<(String, HirType)>,
    pub drops: Vec<DropAction>,
    pub reuse_sites: Vec<ReuseSite>,
    pub returned_vars: BTreeSet<String>,
}

/// Module-wide Perceus drop & reuse analysis summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModulePerceusPlan {
    pub functions: BTreeMap<String, FnPerceusPlan>,
    pub total_owned_locals: usize,
    pub total_drops_planned: usize,
    pub total_reuse_sites: usize,
}

/// Analyze every function in `module` for deterministic Perceus drops and in-place reuse.
pub fn analyze_module_perceus(module: &HirModule) -> Result<ModulePerceusPlan, String> {
    let mut functions = BTreeMap::new();
    let mut total_owned_locals = 0usize;
    let mut total_drops_planned = 0usize;
    let mut total_reuse_sites = 0usize;

    for f in &module.functions {
        let plan = analyze_fn_perceus(f)?;
        total_owned_locals += plan.owned_locals.len();
        total_drops_planned += plan.drops.len();
        total_reuse_sites += plan.reuse_sites.len();
        functions.insert(f.name.clone(), plan);
    }

    Ok(ModulePerceusPlan {
        functions,
        total_owned_locals,
        total_drops_planned,
        total_reuse_sites,
    })
}

fn analyze_fn_perceus(func: &HirFn) -> Result<FnPerceusPlan, String> {
    let mut owned_locals = Vec::new();
    let mut drops = Vec::new();
    let mut reuse_sites = Vec::new();
    let mut returned_vars = BTreeSet::new();

    // Pre-scan top-level statement last uses to detect Perceus in-place reuse sites.
    let mut last_use: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, stmt) in func.body.iter().enumerate() {
        let mut used = BTreeSet::new();
        collect_stmt_var_refs(stmt, &mut used);
        for v in used {
            last_use.insert(v, idx);
        }
    }

    let mut top_live: BTreeMap<String, (HirType, OwnershipState)> = BTreeMap::new();
    for (idx, stmt) in func.body.iter().enumerate() {
        if let HirStmt::Let { name, ty, value, .. } = stmt {
            if is_heap_owned_type(ty) {
                owned_locals.push((name.clone(), ty.clone()));
                // Check if `value` is a fresh container constructor eligible for Perceus reuse
                // from an already-dead same-type local in the same scope!
                if is_fresh_alloc_expr(value) {
                    let candidate = top_live.iter().find_map(|(donor, (dty, st))| {
                        if *st == OwnershipState::Live
                            && dty == ty
                            && last_use.get(donor).copied().unwrap_or(0) < idx
                        {
                            Some(donor.clone())
                        } else {
                            None
                        }
                    });
                    if let Some(donor) = candidate {
                        top_live.get_mut(&donor).unwrap().1 = OwnershipState::Moved;
                        reuse_sites.push(ReuseSite {
                            donor_var: donor,
                            recipient_var: name.clone(),
                            ty: ty.clone(),
                            stmt_index: idx,
                        });
                    }
                }
                top_live.insert(name.clone(), (ty.clone(), OwnershipState::Live));
            }
        } else if let HirStmt::Return { value: Some(v), .. } = stmt {
            if let HirExprKind::Var(rv) = &v.kind {
                if let Some((_, st)) = top_live.get_mut(rv) {
                    *st = OwnershipState::Moved;
                    returned_vars.insert(rv.clone());
                }
            }
        }
        // Recurse nested blocks for drop accounting
        collect_nested_owned_drops(stmt, 1, &mut owned_locals, &mut drops);
    }

    // Record lexical fn-exit drops for all remaining live top-level owned locals.
    for (var_name, (ty, st)) in top_live {
        if let Some(OwnershipState::Dropped) = st.drop_once() {
            drops.push(DropAction {
                var_name,
                ty,
                scope_depth: 0,
                reason: "lexical_fn_exit".into(),
            });
        }
    }

    Ok(FnPerceusPlan {
        fn_name: func.name.clone(),
        owned_locals,
        drops,
        reuse_sites,
        returned_vars,
    })
}

fn is_fresh_alloc_expr(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::BufferNew { .. }
            | HirExprKind::TableNew { .. }
            | HirExprKind::SliceNew { .. }
            | HirExprKind::PoolNew { .. }
            | HirExprKind::SharedSliceNew { .. }
    )
}

fn collect_nested_owned_drops(
    stmt: &HirStmt,
    depth: usize,
    owned_locals: &mut Vec<(String, HirType)>,
    drops: &mut Vec<DropAction>,
) {
    let mut scan_block = |body: &[HirStmt], reason: &str| {
        for s in body {
            if let HirStmt::Let { name, ty, .. } = s {
                if is_heap_owned_type(ty) {
                    owned_locals.push((name.clone(), ty.clone()));
                    drops.push(DropAction {
                        var_name: name.clone(),
                        ty: ty.clone(),
                        scope_depth: depth,
                        reason: reason.into(),
                    });
                }
            }
            collect_nested_owned_drops(s, depth + 1, owned_locals, drops);
        }
    };
    match stmt {
        HirStmt::If { then_body, else_body, .. } => {
            scan_block(then_body, "if_then_exit");
            scan_block(else_body, "if_else_exit");
        }
        HirStmt::ForRange { body, .. } => scan_block(body, "for_iter_exit"),
        HirStmt::While { body, .. } => scan_block(body, "while_iter_exit"),
        HirStmt::Lease { body, .. } => scan_block(body, "lease_exit"),
        HirStmt::Match { arms, .. } => {
            for a in arms {
                scan_block(&a.body, "match_arm_exit");
            }
        }
        _ => {}
    }
}

fn collect_stmt_var_refs(stmt: &HirStmt, out: &mut BTreeSet<String>) {
    match stmt {
        HirStmt::Let { value, .. }
        | HirStmt::Pre { cond: value, .. }
        | HirStmt::ExprStmt { expr: value, .. } => collect_expr_var_refs(value, out),
        HirStmt::Assign { name, value, .. } => {
            out.insert(name.clone());
            collect_expr_var_refs(value, out);
        }
        HirStmt::FieldSet { var, value, .. } => {
            out.insert(var.clone());
            collect_expr_var_refs(value, out);
        }
        HirStmt::IndexSet { target, index, value, .. } => {
            out.insert(target.clone());
            collect_expr_var_refs(index, out);
            collect_expr_var_refs(value, out);
        }
        HirStmt::TableColSet { table, index, value, .. }
        | HirStmt::TableRowSet { table, index, value, .. } => {
            out.insert(table.clone());
            collect_expr_var_refs(index, out);
            collect_expr_var_refs(value, out);
        }
        HirStmt::Return { value: Some(v), .. } | HirStmt::AwaitSlot { expr: Some(v), .. } => {
            collect_expr_var_refs(v, out);
        }
        HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
        HirStmt::If { cond, then_body, else_body, .. } => {
            collect_expr_var_refs(cond, out);
            for s in then_body {
                collect_stmt_var_refs(s, out);
            }
            for s in else_body {
                collect_stmt_var_refs(s, out);
            }
        }
        HirStmt::ForRange { start, end, body, .. } => {
            collect_expr_var_refs(start, out);
            collect_expr_var_refs(end, out);
            for s in body {
                collect_stmt_var_refs(s, out);
            }
        }
        HirStmt::While { cond, body, .. } => {
            collect_expr_var_refs(cond, out);
            for s in body {
                collect_stmt_var_refs(s, out);
            }
        }
        HirStmt::Match { scrutinee, arms, .. } => {
            collect_expr_var_refs(scrutinee, out);
            for a in arms {
                for s in &a.body {
                    collect_stmt_var_refs(s, out);
                }
                if let Some(v) = &a.value {
                    collect_expr_var_refs(v, out);
                }
            }
        }
        HirStmt::Lease { targets, body, .. } => {
            for t in targets {
                out.insert(t.clone());
            }
            for s in body {
                collect_stmt_var_refs(s, out);
            }
        }
    }
}

fn collect_expr_var_refs(expr: &HirExpr, out: &mut BTreeSet<String>) {
    match &expr.kind {
        HirExprKind::Var(n) => {
            out.insert(n.clone());
        }
        HirExprKind::TableLen { table }
        | HirExprKind::TablePush { table, .. }
        | HirExprKind::TableColGet { table, .. }
        | HirExprKind::TableRowGet { table, .. }
        | HirExprKind::TableColSlice { table, .. } => {
            out.insert(table.clone());
        }
        HirExprKind::PoolAlloc { pool, .. }
        | HirExprKind::PoolGet { pool, .. }
        | HirExprKind::PoolSet { pool, .. }
        | HirExprKind::PoolFree { pool, .. }
        | HirExprKind::PoolLen { pool } => {
            out.insert(pool.clone());
        }
        HirExprKind::BufferPush { buffer, .. } => {
            out.insert(buffer.clone());
        }
        HirExprKind::SharedAtomicAdd { target, .. }
        | HirExprKind::SharedAtomicLoad { target, .. }
        | HirExprKind::SharedAtomicStore { target, .. }
        | HirExprKind::SharedLen { target } => {
            out.insert(target.clone());
        }
        HirExprKind::BlockExpr { stmts, .. } => {
            for s in stmts {
                collect_stmt_var_refs(s, out);
            }
        }
        HirExprKind::MatchExpr { arms, .. } => {
            for a in arms {
                for s in &a.body {
                    collect_stmt_var_refs(s, out);
                }
            }
        }
        _ => {}
    }
    expr.for_each_child(&mut |c| collect_expr_var_refs(c, out));
}
