// SPDX-License-Identifier: Apache-2.0
//! Zero-heap stackless coroutine frame liveness analysis and `<= 256 B`/task static
//! layout verifier (`VUR-Z-003`).

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{Diagnostic, Span};
use crate::hir::{align_up, HirExpr, HirExprKind, HirFn, HirModule, HirStmt, HirType};

/// Hard Zroid per-task coroutine frame size cap (`256 bytes`, zero heap allocation).
pub const MAX_ASYNC_FRAME_BYTES: u32 = 256;
/// Fixed header size at offset 0 of every coroutine frame: `[state: u32, wait_token: u32, flags: u32]`.
pub const ASYNC_FRAME_HEADER_BYTES: u32 = 12;

/// One live local or parameter promoted into the flat static coroutine frame struct.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameField {
    pub name: String,
    pub ty: HirType,
    pub offset: u32,
    pub byte_size: u32,
    pub align: u32,
    pub is_param: bool,
}

/// Complete statically-sized coroutine frame layout (`total_bytes <= 256`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncFrameLayout {
    pub fn_name: String,
    pub await_count: usize,
    pub fields: Vec<FrameField>,
    pub total_bytes: u32,
    pub max_align: u32,
    pub spilled_count: usize,
    pub stack_only_locals: usize,
}

impl AsyncFrameLayout {
    pub fn field(&self, name: &str) -> Option<&FrameField> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// Compute exact size & alignment of a `HirType` inside a flat stackless coroutine frame.
pub fn frame_type_size_align(ty: &HirType, module: &HirModule) -> (u32, u32) {
    match ty {
        HirType::Prim(p) => (p.byte_size(), p.align()),
        HirType::Handle(_) => (8, 8),
        HirType::Struct(name) => {
            if let Some(lay) = module.soa_layout(name) {
                (lay.total_row_bytes.max(1), lay.max_align.max(1))
            } else if let Some(st) = module.find_struct(name) {
                let (mut off, mut ma) = (0u32, 1u32);
                for f in &st.fields {
                    let (sz, al) = frame_type_size_align(&f.ty, module);
                    off = align_up(off, al);
                    ma = ma.max(al);
                    off += sz;
                }
                (align_up(off, ma).max(1), ma)
            } else {
                (8, 8)
            }
        }
        HirType::Enum(name) => module
            .find_enum(name)
            .map(|e| (e.byte_size.max(4), e.align.max(4)))
            .unwrap_or((8, 4)),
        HirType::Slice(_) | HirType::SharedSlice(_) => (16, 8),
        HirType::Buffer => (24, 8),
        HirType::Table(_) => (32, 8),
        HirType::Pool(_) => (48, 8),
    }
}

/// Perform live-variable analysis across all top-level `AwaitSlot` suspension points of `func`
/// and compute its statically-sized flat coroutine frame layout (`<= 256 B`).
pub fn compute_async_frame_layout(
    func: &HirFn,
    module: &HirModule,
) -> Result<AsyncFrameLayout, Diagnostic> {
    // Partition top-level statements into segments separated by `HirStmt::AwaitSlot`.
    let mut segments: Vec<Vec<&HirStmt>> = vec![Vec::new()];
    let mut await_exprs: Vec<Option<&HirExpr>> = Vec::new();
    for stmt in &func.body {
        if let HirStmt::AwaitSlot { expr, .. } = stmt {
            await_exprs.push(expr.as_ref());
            segments.push(Vec::new());
        } else {
            segments.last_mut().unwrap().push(stmt);
        }
    }
    let await_count = await_exprs.len();

    // Collect all variable declarations (params + locals) with their defining segment index.
    let mut var_types: BTreeMap<String, (HirType, usize, bool)> = BTreeMap::new();
    for p in &func.params {
        var_types.insert(p.name.clone(), (p.ty.clone(), 0, true));
    }
    for (seg_idx, seg) in segments.iter().enumerate() {
        for s in seg {
            collect_defs(s, seg_idx, &mut var_types);
        }
    }

    // Collect every variable used in segment `seg_idx` (or in `await_exprs[seg_idx]`).
    let mut seg_uses: Vec<BTreeSet<String>> = vec![BTreeSet::new(); segments.len()];
    for (seg_idx, seg) in segments.iter().enumerate() {
        for s in seg {
            collect_uses_stmt(s, &mut seg_uses[seg_idx]);
        }
        if let Some(Some(ae)) = await_exprs.get(seg_idx) {
            collect_uses_expr(ae, &mut seg_uses[seg_idx]);
        }
    }

    // A binding MUST live in the coroutine frame iff:
    // - it is a function parameter (needed to initialize state 0 in `init()`), OR
    // - it is defined in segment `d` and referenced in any later segment `u > d` (crosses an await!).
    let mut frame_vars: Vec<(String, HirType, bool)> = Vec::new();
    let mut stack_only_locals = 0usize;
    for (name, (ty, def_seg, is_param)) in &var_types {
        let used_later = seg_uses
            .iter()
            .enumerate()
            .any(|(u, set)| u > *def_seg && set.contains(name));
        if *is_param || used_later {
            frame_vars.push((name.clone(), ty.clone(), *is_param));
        } else {
            stack_only_locals += 1;
        }
    }

    // Pack fields after the 12-byte header, sorting largest-alignment first to minimize padding.
    let mut sized: Vec<(String, HirType, u32, u32, bool)> = frame_vars
        .into_iter()
        .map(|(n, ty, is_param)| {
            let (sz, al) = frame_type_size_align(&ty, module);
            (n, ty, sz, al, is_param)
        })
        .collect();
    sized.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));

    let mut offset = ASYNC_FRAME_HEADER_BYTES;
    let mut max_align = 4u32;
    let mut fields = Vec::with_capacity(sized.len());
    for (name, ty, sz, al, is_param) in sized {
        offset = align_up(offset, al);
        max_align = max_align.max(al);
        fields.push(FrameField { name, ty, offset, byte_size: sz, align: al, is_param });
        offset += sz;
    }
    let total_bytes = align_up(offset, max_align);

    if total_bytes > MAX_ASYNC_FRAME_BYTES {
        let mut by_size: Vec<String> = fields
            .iter()
            .map(|f| format!("{}:{}B", f.name, f.byte_size))
            .collect();
        by_size.truncate(5);
        return Err(Diagnostic::new(
            "E_ASYNC_FRAME_TOO_LARGE",
            format!(
                "stackless async frame for `{}` is {} bytes, exceeding the {} B zero-heap task cap (live across await: [{}])",
                func.name,
                total_bytes,
                MAX_ASYNC_FRAME_BYTES,
                by_size.join(", ")
            ),
            func.span,
            Some(
                "Reduce locals live across `await` points, move large containers outside the coroutine, or split the async task."
                    .into(),
            ),
        ));
    }

    let spilled_count = fields.iter().filter(|f| !f.is_param).count();
    Ok(AsyncFrameLayout {
        fn_name: func.name.clone(),
        await_count,
        fields,
        total_bytes,
        max_align,
        spilled_count,
        stack_only_locals,
    })
}

fn collect_defs(
    stmt: &HirStmt,
    seg_idx: usize,
    out: &mut BTreeMap<String, (HirType, usize, bool)>,
) {
    match stmt {
        HirStmt::Let { name, ty, .. } => {
            out.entry(name.clone())
                .or_insert_with(|| (ty.clone(), seg_idx, false));
        }
        HirStmt::If { then_body, else_body, .. } => {
            for s in then_body {
                collect_defs(s, seg_idx, out);
            }
            for s in else_body {
                collect_defs(s, seg_idx, out);
            }
        }
        HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } | HirStmt::Lease { body, .. } => {
            for s in body {
                collect_defs(s, seg_idx, out);
            }
        }
        HirStmt::Match { arms, .. } => {
            for a in arms {
                for s in &a.body {
                    collect_defs(s, seg_idx, out);
                }
            }
        }
        _ => {}
    }
}

fn collect_uses_stmt(stmt: &HirStmt, out: &mut BTreeSet<String>) {
    match stmt {
        HirStmt::Let { value, .. }
        | HirStmt::Pre { cond: value, .. }
        | HirStmt::ExprStmt { expr: value, .. } => collect_uses_expr(value, out),
        HirStmt::Assign { name, value, .. } => {
            out.insert(name.clone());
            collect_uses_expr(value, out);
        }
        HirStmt::FieldSet { var, value, .. } => {
            out.insert(var.clone());
            collect_uses_expr(value, out);
        }
        HirStmt::IndexSet { target, index, value, .. } => {
            out.insert(target.clone());
            collect_uses_expr(index, out);
            collect_uses_expr(value, out);
        }
        HirStmt::TableColSet { table, index, value, .. }
        | HirStmt::TableRowSet { table, index, value, .. } => {
            out.insert(table.clone());
            collect_uses_expr(index, out);
            collect_uses_expr(value, out);
        }
        HirStmt::Return { value: Some(v), .. } | HirStmt::AwaitSlot { expr: Some(v), .. } => {
            collect_uses_expr(v, out);
        }
        HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
        HirStmt::If { cond, then_body, else_body, .. } => {
            collect_uses_expr(cond, out);
            for s in then_body {
                collect_uses_stmt(s, out);
            }
            for s in else_body {
                collect_uses_stmt(s, out);
            }
        }
        HirStmt::ForRange { start, end, body, .. } => {
            collect_uses_expr(start, out);
            collect_uses_expr(end, out);
            for s in body {
                collect_uses_stmt(s, out);
            }
        }
        HirStmt::While { cond, body, .. } => {
            collect_uses_expr(cond, out);
            for s in body {
                collect_uses_stmt(s, out);
            }
        }
        HirStmt::Match { scrutinee, arms, .. } => {
            collect_uses_expr(scrutinee, out);
            for a in arms {
                for s in &a.body {
                    collect_uses_stmt(s, out);
                }
                if let Some(v) = &a.value {
                    collect_uses_expr(v, out);
                }
            }
        }
        HirStmt::Lease { targets, body, .. } => {
            for t in targets {
                out.insert(t.clone());
            }
            for s in body {
                collect_uses_stmt(s, out);
            }
        }
    }
}

fn collect_uses_expr(expr: &HirExpr, out: &mut BTreeSet<String>) {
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
                collect_uses_stmt(s, out);
            }
        }
        HirExprKind::MatchExpr { arms, .. } => {
            for a in arms {
                for s in &a.body {
                    collect_uses_stmt(s, out);
                }
            }
        }
        _ => {}
    }
    expr.for_each_child(&mut |c| collect_uses_expr(c, out));
}

#[allow(dead_code)]
fn _keep_span(_: Span) {}
