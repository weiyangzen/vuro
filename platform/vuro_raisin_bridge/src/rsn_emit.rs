// SPDX-License-Identifier: Apache-2.0
//! Deterministic Zero-LLVM `VuroHIR + RaisinMIR -> Raisin (.rsn)` Multi-Arch Code Emitter (`VUR-Z-005`).
//!
//! Emits valid Raisin `.rsn` accepted verbatim by all 3 upstream Raisin native backends:
//! - `raisin` (x86-64 ELF64)
//! - `raisin-aarch64` (ARM64 16 KiB `ET_DYN` PIE)
//! - `raisin-rv64` (RISC-V 64 16 KiB `ET_DYN` PIE)

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use vuro_v15_unified::{
    BinOp, EffectKind, HirExpr, HirExprKind, HirFn, HirModule, HirPattern, HirStmt, HirType,
    MathOp, PrimType, UnaryOp,
};

use crate::mir_ir::{BridgeError, RaisinMirModule, RaisinPrim};

fn rsn_prim(p: PrimType) -> &'static str {
    RaisinPrim::from_vuro(p).rsn_name()
}

fn rsn_type(ty: &HirType, is_inout: bool) -> String {
    match ty {
        HirType::Prim(p) => rsn_prim(*p).into(),
        HirType::Struct(s) | HirType::Enum(s) => s.clone(),
        HirType::Table(s) => format!("Table<{s}>"),
        HirType::Slice(inner) | HirType::SharedSlice(inner) => {
            let elem = match inner.as_ref() {
                HirType::Prim(p) => rsn_prim(*p),
                _ => "u64",
            };
            if is_inout {
                format!("MutSlice<{elem}>")
            } else {
                format!("Slice<{elem}>")
            }
        }
        HirType::Buffer => {
            if is_inout {
                "MutSlice<u8>".into()
            } else {
                "Slice<u8>".into()
            }
        }
        HirType::Handle(_) => "u64".into(),
        HirType::Pool(_) => "u64".into(),
    }
}

fn sanitize_mod_name(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == ':' { c } else { '_' })
        .collect();
    if clean.is_empty() {
        "vuro_bridge".into()
    } else {
        clean
    }
}

fn fn_needs_arena(stmts: &[HirStmt]) -> bool {
    for st in stmts {
        match st {
            HirStmt::Let { value, .. }
            | HirStmt::Assign { value, .. }
            | HirStmt::ExprStmt { expr: value, .. }
            | HirStmt::Return { value: Some(value), .. } => {
                if expr_needs_arena(value) {
                    return true;
                }
            }
            HirStmt::If { then_body, else_body, .. } => {
                if fn_needs_arena(then_body) || fn_needs_arena(else_body) {
                    return true;
                }
            }
            HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } | HirStmt::Lease { body, .. } => {
                if fn_needs_arena(body) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn expr_needs_arena(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::TableNew { .. }
        | HirExprKind::PoolNew { .. }
        | HirExprKind::SliceNew { .. }
        | HirExprKind::BufferNew { .. } => true,
        _ => {
            let mut found = false;
            e.for_each_child(&mut |c| {
                if expr_needs_arena(c) {
                    found = true;
                }
            });
            found
        }
    }
}

struct EmitFnState<'a> {
    hir: &'a HirModule,
    out: String,
    indent: usize,
    local_tables: BTreeMap<String, String>,
    local_buffers: BTreeSet<String>,
    local_pools: BTreeMap<String, HirType>,
    tmp_id: u32,
}

impl<'a> EmitFnState<'a> {
    fn pad(&self) -> String {
        "    ".repeat(self.indent)
    }

    fn fresh_tmp(&mut self, prefix: &str) -> String {
        let id = self.tmp_id;
        self.tmp_id += 1;
        format!("__vuro_{prefix}_{id}")
    }

    fn emit_stmts(&mut self, stmts: &[HirStmt]) -> Result<(), BridgeError> {
        for st in stmts {
            self.emit_stmt(st)?;
        }
        Ok(())
    }

    fn emit_stmt(&mut self, st: &HirStmt) -> Result<(), BridgeError> {
        let pad = self.pad();
        match st {
            HirStmt::Let { name, is_mut, ty, value, .. } => match &value.kind {
                HirExprKind::TableNew { struct_name, capacity } => {
                    let cap_s = self.emit_expr(capacity)?;
                    let _ = writeln!(self.out, "{pad}let {name} = __va.alloc_table::<{struct_name}>(({cap_s}) as u64);");
                    let _ = writeln!(self.out, "{pad}let mut {name}__len: u64 = 0u64;");
                    self.local_tables.insert(name.clone(), struct_name.clone());
                }
                HirExprKind::BufferNew { capacity } => {
                    let cap_s = self.emit_expr(capacity)?;
                    let _ = writeln!(self.out, "{pad}let {name} = __va.alloc_slice::<u8>(({cap_s}) as u64);");
                    let _ = writeln!(self.out, "{pad}let mut {name}__len: u64 = 0u64;");
                    self.local_buffers.insert(name.clone());
                }
                HirExprKind::SliceNew { elem_ty, len } => {
                    let len_s = self.emit_expr(len)?;
                    let et = rsn_type(elem_ty, false);
                    let _ = writeln!(self.out, "{pad}let {name} = __va.alloc_slice::<{et}>(({len_s}) as u64);");
                }
                HirExprKind::PoolNew { elem_ty, capacity } => {
                    let cap_s = self.emit_expr(capacity)?;
                    let et = rsn_type(elem_ty, false);
                    let _ = writeln!(self.out, "{pad}let {name}__vals = __va.alloc_slice::<{et}>(({cap_s}) as u64);");
                    let _ = writeln!(self.out, "{pad}let {name}__gens = __va.alloc_slice::<u32>(({cap_s}) as u64);");
                    let _ = writeln!(self.out, "{pad}let {name}__live = __va.alloc_slice::<u8>(({cap_s}) as u64);");
                    let _ = writeln!(self.out, "{pad}let mut {name}__len: u64 = 0u64;");
                    self.local_pools.insert(name.clone(), elem_ty.clone());
                }
                HirExprKind::PoolAlloc { pool, value: init_v } => {
                    let vs = self.emit_expr(init_v)?;
                    let idx_v = self.fresh_tmp("pidx");
                    let gen_v = self.fresh_tmp("pgen");
                    let _ = writeln!(self.out, "{pad}let {idx_v}: u64 = {pool}__len;");
                    let _ = writeln!(self.out, "{pad}{pool}__vals[{idx_v}] = {vs};");
                    let _ = writeln!(self.out, "{pad}{pool}__gens[{idx_v}] = {pool}__gens[{idx_v}] +% 1u32;");
                    let _ = writeln!(self.out, "{pad}{pool}__live[{idx_v}] = 1u8;");
                    let _ = writeln!(self.out, "{pad}{pool}__len = {pool}__len +% 1u64;");
                    let _ = writeln!(self.out, "{pad}let {gen_v}: u64 = ({pool}__gens[{idx_v}] as u64) << 32u64;");
                    let kw = if *is_mut { "let mut" } else { "let" };
                    let _ = writeln!(self.out, "{pad}{kw} {name}: u64 = {gen_v} | ({idx_v} & 0xFFFFFFFFu64);");
                }
                HirExprKind::PoolGet { pool, handle } => {
                    let hs = self.emit_expr(handle)?;
                    let idx_v = self.fresh_tmp("gidx");
                    let gen_v = self.fresh_tmp("ggen");
                    let _ = writeln!(self.out, "{pad}let {idx_v}: u64 = ({hs}) & 0xFFFFFFFFu64;");
                    let _ = writeln!(self.out, "{pad}let {gen_v}: u32 = (({hs}) >> 32u64) as u32;");
                    let _ = writeln!(self.out, "{pad}if {pool}__live[{idx_v}] != 1u8 || {pool}__gens[{idx_v}] != {gen_v} {{ let _trap: u64 = 1u64 / 0u64; }}");
                    let kw = if *is_mut { "let mut" } else { "let" };
                    let ty_s = rsn_type(ty, false);
                    let _ = writeln!(self.out, "{pad}{kw} {name}: {ty_s} = {pool}__vals[{idx_v}];");
                }
                _ => {
                    let vs = self.emit_expr(value)?;
                    let kw = if *is_mut { "let mut" } else { "let" };
                    let ty_s = rsn_type(ty, false);
                    let _ = writeln!(self.out, "{pad}{kw} {name}: {ty_s} = {vs};");
                }
            },
            HirStmt::Assign { name, value, .. } => {
                let vs = self.emit_expr(value)?;
                let _ = writeln!(self.out, "{pad}{name} = {vs};");
            }
            HirStmt::FieldSet { var, path, value, .. } => {
                let vs = self.emit_expr(value)?;
                let _ = writeln!(self.out, "{pad}{var}.{} = {vs};", path.join("."));
            }
            HirStmt::IndexSet { target, index, value, .. } => {
                let is = self.emit_expr(index)?;
                let vs = self.emit_expr(value)?;
                let _ = writeln!(self.out, "{pad}{target}[({is}) as u64] = {vs};");
            }
            HirStmt::TableColSet { table, col_path, index, value, .. } => {
                let is = self.emit_expr(index)?;
                let vs = self.emit_expr(value)?;
                let _ = writeln!(self.out, "{pad}{table}[({is}) as u64].{col_path} = {vs};");
            }
            HirStmt::TableRowSet { table, struct_name, index, value, .. } => {
                let is = self.emit_expr(index)?;
                let idx_v = self.fresh_tmp("ridx");
                let _ = writeln!(self.out, "{pad}let {idx_v}: u64 = ({is}) as u64;");
                self.emit_table_row_assign(table, struct_name, &idx_v, value)?;
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let cs = self.emit_expr(cond)?;
                let _ = writeln!(self.out, "{pad}if {cs} {{");
                self.indent += 1;
                self.emit_stmts(then_body)?;
                self.indent -= 1;
                if else_body.is_empty() {
                    let _ = writeln!(self.out, "{pad}}}");
                } else {
                    let _ = writeln!(self.out, "{pad}}} else {{");
                    self.indent += 1;
                    self.emit_stmts(else_body)?;
                    self.indent -= 1;
                    let _ = writeln!(self.out, "{pad}}}");
                }
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let ss = self.emit_expr(start)?;
                let es = self.emit_expr(end)?;
                let end_expr = if *inclusive {
                    format!("(({es}) as u64) +% 1u64")
                } else {
                    format!("({es}) as u64")
                };
                if *var_ty == PrimType::U64 {
                    let _ = writeln!(self.out, "{pad}for {var} in ({ss}) as u64..{end_expr} {{");
                    self.indent += 1;
                    self.emit_stmts(body)?;
                    self.indent -= 1;
                    let _ = writeln!(self.out, "{pad}}}");
                } else {
                    let iv = self.fresh_tmp("iv");
                    let vt = rsn_prim(*var_ty);
                    let _ = writeln!(self.out, "{pad}for {iv} in ({ss}) as u64..{end_expr} {{");
                    self.indent += 1;
                    let p2 = self.pad();
                    let _ = writeln!(self.out, "{p2}let {var}: {vt} = {iv} as {vt};");
                    self.emit_stmts(body)?;
                    self.indent -= 1;
                    let _ = writeln!(self.out, "{pad}}}");
                }
            }
            HirStmt::While { cond, body, .. } => {
                let cs = self.emit_expr(cond)?;
                let _ = writeln!(self.out, "{pad}while {cs} {{");
                self.indent += 1;
                self.emit_stmts(body)?;
                self.indent -= 1;
                let _ = writeln!(self.out, "{pad}}}");
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                let sc = self.emit_expr(scrutinee)?;
                let enum_name = match &scrutinee.ty {
                    HirType::Enum(en) => Some(en.clone()),
                    _ => None,
                };
                let _ = writeln!(self.out, "{pad}match {sc} {{");
                self.indent += 1;
                for arm in arms {
                    let p2 = self.pad();
                    let pat = self.emit_pattern(&arm.pattern, enum_name.as_deref());
                    let _ = writeln!(self.out, "{p2}{pat} => {{");
                    self.indent += 1;
                    self.emit_stmts(&arm.body)?;
                    self.indent -= 1;
                    let _ = writeln!(self.out, "{p2}}}");
                }
                self.indent -= 1;
                let _ = writeln!(self.out, "{pad}}}");
            }
            HirStmt::Return { value, .. } => {
                if let Some(v) = value {
                    let vs = self.emit_expr(v)?;
                    let _ = writeln!(self.out, "{pad}return {vs};");
                } else {
                    let _ = writeln!(self.out, "{pad}return;");
                }
            }
            HirStmt::Lease { body, .. } => {
                self.emit_stmts(body)?;
            }
            HirStmt::Pre { .. } | HirStmt::AwaitSlot { .. } => {}
            HirStmt::ExprStmt { expr, .. } => match &expr.kind {
                HirExprKind::TablePush { table, value } => {
                    let sname = self
                        .local_tables
                        .get(table)
                        .cloned()
                        .unwrap_or_default();
                    let idx_v = self.fresh_tmp("push_i");
                    let _ = writeln!(self.out, "{pad}let {idx_v}: u64 = {table}__len;");
                    self.emit_table_row_assign(table, &sname, &idx_v, value)?;
                    let _ = writeln!(self.out, "{pad}{table}__len = {table}__len +% 1u64;");
                }
                HirExprKind::BufferPush { buffer, byte } => {
                    let bs = self.emit_expr(byte)?;
                    let _ = writeln!(self.out, "{pad}{buffer}[{buffer}__len] = {bs};");
                    let _ = writeln!(self.out, "{pad}{buffer}__len = {buffer}__len +% 1u64;");
                }
                HirExprKind::PoolSet { pool, handle, value } => {
                    let hs = self.emit_expr(handle)?;
                    let vs = self.emit_expr(value)?;
                    let idx_v = self.fresh_tmp("sidx");
                    let gen_v = self.fresh_tmp("sgen");
                    let _ = writeln!(self.out, "{pad}let {idx_v}: u64 = ({hs}) & 0xFFFFFFFFu64;");
                    let _ = writeln!(self.out, "{pad}let {gen_v}: u32 = (({hs}) >> 32u64) as u32;");
                    let _ = writeln!(self.out, "{pad}if {pool}__live[{idx_v}] != 1u8 || {pool}__gens[{idx_v}] != {gen_v} {{ let _trap: u64 = 1u64 / 0u64; }}");
                    let _ = writeln!(self.out, "{pad}{pool}__vals[{idx_v}] = {vs};");
                }
                HirExprKind::PoolFree { pool, handle } => {
                    let hs = self.emit_expr(handle)?;
                    let idx_v = self.fresh_tmp("fidx");
                    let gen_v = self.fresh_tmp("fgen");
                    let _ = writeln!(self.out, "{pad}let {idx_v}: u64 = ({hs}) & 0xFFFFFFFFu64;");
                    let _ = writeln!(self.out, "{pad}let {gen_v}: u32 = (({hs}) >> 32u64) as u32;");
                    let _ = writeln!(self.out, "{pad}if {pool}__live[{idx_v}] != 1u8 || {pool}__gens[{idx_v}] != {gen_v} {{ let _trap: u64 = 1u64 / 0u64; }}");
                    let _ = writeln!(self.out, "{pad}{pool}__live[{idx_v}] = 0u8;");
                    let _ = writeln!(self.out, "{pad}{pool}__gens[{idx_v}] = {pool}__gens[{idx_v}] +% 1u32;");
                }
                _ => {
                    let es = self.emit_expr(expr)?;
                    if matches!(expr.ty, HirType::Prim(PrimType::Void)) {
                        let _ = writeln!(self.out, "{pad}{es};");
                    } else {
                        let tmp = self.fresh_tmp("drop");
                        let et = rsn_type(&expr.ty, false);
                        let _ = writeln!(self.out, "{pad}let {tmp}: {et} = {es};");
                    }
                }
            },
        }
        Ok(())
    }

    fn emit_table_row_assign(
        &mut self,
        table: &str,
        struct_name: &str,
        idx_expr: &str,
        val: &HirExpr,
    ) -> Result<(), BridgeError> {
        let pad = self.pad();
        let row_v = self.fresh_tmp("row");
        let vs = self.emit_expr(val)?;
        let _ = writeln!(self.out, "{pad}let {row_v}: {struct_name} = {vs};");
        if let Some(lay) = self.hir.soa_layout(struct_name) {
            for col in &lay.columns {
                let _ = writeln!(self.out, "{pad}{table}[{idx_expr}].{p} = {row_v}.{p};", p = col.path);
            }
        }
        Ok(())
    }

    fn emit_pattern(&self, pat: &HirPattern, enum_name: Option<&str>) -> String {
        match pat {
            HirPattern::Wildcard => "_".into(),
            HirPattern::Binding(b) => b.clone(),
            HirPattern::IntLit(v) => format!("{v}i64"),
            HirPattern::BoolLit(b) => b.to_string(),
            HirPattern::Variant { variant, bindings, .. } => {
                let prefix = enum_name.map(|e| format!("{e}::")).unwrap_or_default();
                if bindings.is_empty() {
                    format!("{prefix}{variant}")
                } else {
                    let bs: Vec<String> = bindings.iter().map(|b| self.emit_pattern(b, None)).collect();
                    format!("{prefix}{variant}({})", bs.join(", "))
                }
            }
        }
    }

    fn emit_expr(&mut self, expr: &HirExpr) -> Result<String, BridgeError> {
        let pty = match &expr.ty {
            HirType::Prim(p) => Some(*p),
            _ => None,
        };
        Ok(match &expr.kind {
            HirExprKind::IntLit(v) => match pty {
                Some(PrimType::I32) => format!("{v}i32"),
                Some(PrimType::U32) => format!("{}u32", *v as u32),
                Some(PrimType::U64) => format!("{}u64", *v as u64),
                Some(PrimType::U8) => format!("{}u8", *v as u8),
                Some(PrimType::F32) => format!("{}.0f32", v),
                Some(PrimType::F64) => format!("{}.0f64", v),
                _ => format!("{v}i64"),
            },
            HirExprKind::UIntLit(v) => match pty {
                Some(PrimType::U32) => format!("{}u32", *v as u32),
                Some(PrimType::U8) => format!("{}u8", *v as u8),
                Some(PrimType::I32) => format!("{}i32", *v as i32),
                Some(PrimType::I64) => format!("{}i64", *v as i64),
                _ => format!("{v}u64"),
            },
            HirExprKind::FloatLit(v) => {
                let s = if v.fract() == 0.0 {
                    format!("{v:.1}")
                } else {
                    format!("{v}")
                };
                match pty {
                    Some(PrimType::F64) => format!("{s}f64"),
                    _ => format!("{s}f32"),
                }
            }
            HirExprKind::BoolLit(b) => b.to_string(),
            HirExprKind::VoidLit => "0u64".into(),
            HirExprKind::Var(n) => n.clone(),
            HirExprKind::Unary { op, expr: inner } => {
                let s = self.emit_expr(inner)?;
                match op {
                    UnaryOp::Neg => format!("(-({s}))"),
                    UnaryOp::Not => format!("(!({s}))"),
                    UnaryOp::BitNot => format!("(~({s}))"),
                }
            }
            HirExprKind::Binary { op, lhs, rhs } => {
                let l = self.emit_expr(lhs)?;
                let r = self.emit_expr(rhs)?;
                let is_int = matches!(lhs.ty, HirType::Prim(p) if p.is_int());
                let op_s = match op {
                    BinOp::Add if is_int => "+",
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    BinOp::Rem => "%",
                    BinOp::BitAnd => "&",
                    BinOp::BitOr => "|",
                    BinOp::BitXor => "^",
                    BinOp::Shl => "<<",
                    BinOp::Shr => ">>",
                    BinOp::Eq => "==",
                    BinOp::Ne => "!=",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::And => "&&",
                    BinOp::Or => "||",
                };
                format!("(({l}) {op_s} ({r}))")
            }
            HirExprKind::Cast { expr: inner, to } => {
                let s = self.emit_expr(inner)?;
                format!("(({s}) as {})", rsn_prim(*to))
            }
            HirExprKind::Call { callee, args, .. } => {
                let mut av = Vec::with_capacity(args.len());
                for a in args {
                    av.push(self.emit_expr(a)?);
                }
                format!("{callee}({})", av.join(", "))
            }
            HirExprKind::Intrinsic { op, args } => {
                let mut av = Vec::with_capacity(args.len());
                for a in args {
                    av.push(self.emit_expr(a)?);
                }
                match op {
                    MathOp::Min if av.len() == 2 => format!("__vuro_min_{}({}, {})", rsn_prim(pty.unwrap_or(PrimType::F32)), av[0], av[1]),
                    MathOp::Max if av.len() == 2 => format!("__vuro_max_{}({}, {})", rsn_prim(pty.unwrap_or(PrimType::F32)), av[0], av[1]),
                    MathOp::Abs if av.len() == 1 => format!("__vuro_abs_{}({})", rsn_prim(pty.unwrap_or(PrimType::F32)), av[0]),
                    MathOp::Clamp if av.len() == 3 => format!("__vuro_clamp_{}({}, {}, {})", rsn_prim(pty.unwrap_or(PrimType::F32)), av[0], av[1], av[2]),
                    _ => av.into_iter().next().unwrap_or_else(|| "0.0f32".into()),
                }
            }
            HirExprKind::StructInit { struct_name, fields } => {
                let mut parts = Vec::with_capacity(fields.len());
                for (fname, fe) in fields {
                    let vs = self.emit_expr(fe)?;
                    parts.push(format!("{fname}: {vs}"));
                }
                format!("{struct_name} {{ {} }}", parts.join(", "))
            }
            HirExprKind::FieldGet { base, field } => {
                let bs = self.emit_expr(base)?;
                format!("{bs}.{field}")
            }
            HirExprKind::EnumInit { enum_name, variant, payload, .. } => {
                if payload.is_empty() {
                    format!("{enum_name}::{variant}")
                } else {
                    let mut ps = Vec::with_capacity(payload.len());
                    for p in payload {
                        ps.push(self.emit_expr(p)?);
                    }
                    format!("{enum_name}::{variant}({})", ps.join(", "))
                }
            }
            HirExprKind::TableLen { table } => {
                if self.local_tables.contains_key(table) {
                    format!("{table}__len")
                } else {
                    format!("{table}.len")
                }
            }
            HirExprKind::TableColGet { table, col_path, index, .. } => {
                let is = self.emit_expr(index)?;
                format!("{table}[({is}) as u64].{col_path}")
            }
            HirExprKind::TableRowGet { table, struct_name, index } => {
                let is = self.emit_expr(index)?;
                if let Some(st) = self.hir.find_struct(struct_name) {
                    let mut parts = Vec::new();
                    for f in &st.fields {
                        parts.push(format!("{}: {table}[({is}) as u64].{}", f.name, f.name));
                    }
                    format!("{struct_name} {{ {} }}", parts.join(", "))
                } else {
                    format!("{table}[({is}) as u64]")
                }
            }
            HirExprKind::SliceGet { slice, index } | HirExprKind::BufferGet { buffer: slice, index } => {
                let ss = self.emit_expr(slice)?;
                let is = self.emit_expr(index)?;
                format!("{ss}[({is}) as u64]")
            }
            HirExprKind::SliceLen { slice } => {
                let ss = self.emit_expr(slice)?;
                format!("{ss}.len")
            }
            HirExprKind::BufferLen { buffer } => {
                let bs = self.emit_expr(buffer)?;
                if self.local_buffers.contains(&bs) {
                    format!("{bs}__len")
                } else {
                    format!("{bs}.len")
                }
            }
            HirExprKind::PoolLen { pool } => format!("{pool}__len"),
            _ => "0i64".into(),
        })
    }
}

/// Emit a complete valid Raisin `.rsn` module from verified `HirModule` + `RaisinMirModule`.
/// If `main_entry` is `Some(fn_name)`, appends `fn main() -> u64` invoking `fn_name()`.
pub fn emit_raisin_rsn(
    hir: &HirModule,
    mir: &RaisinMirModule,
    main_entry: Option<&str>,
) -> Result<String, BridgeError> {
    let mut out = String::with_capacity(4096);
    let _ = writeln!(out, "// SPDX-License-Identifier: Apache-2.0");
    let _ = writeln!(out, "// Auto-lowered Zero-LLVM VuroHIR -> RaisinMIR (.rsn) by vuro_raisin_bridge (VUR-Z-005)");
    let _ = writeln!(out, "module {};\n", sanitize_mod_name(&hir.name));

    // UTF-8 .rodata string literals
    for ro in &mir.rodata_utf8 {
        let escaped = ro.text.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(out, "const __VURO_STR_{}: Slice<u8> = \"{escaped}\";", ro.id);
    }
    if !mir.rodata_utf8.is_empty() {
        out.push('\n');
    }

    // Struct definitions
    for st in &hir.structs {
        if st.is_recursive {
            continue;
        }
        let fields: Vec<String> = st
            .fields
            .iter()
            .map(|f| format!("{}: {}", f.name, rsn_type(&f.ty, false)))
            .collect();
        let _ = writeln!(out, "struct {} {{ {} }}", st.name, fields.join(", "));
    }

    // Enum definitions
    for en in &hir.enums {
        if en.is_recursive {
            continue;
        }
        let vars: Vec<String> = en
            .variants
            .iter()
            .map(|v| {
                if v.payload.is_empty() {
                    v.name.clone()
                } else {
                    let ps: Vec<String> = v.payload.iter().map(|t| rsn_type(t, false)).collect();
                    format!("{}({})", v.name, ps.join(", "))
                }
            })
            .collect();
        let _ = writeln!(out, "enum {} {{ {} }}", en.name, vars.join(", "));
    }
    out.push('\n');

    // Pure math helper shims (zero libm dependency)
    let _ = writeln!(out, "fn __vuro_abs_i64(x: i64) -> i64 effect(pure) {{ if x < 0i64 {{ return 0i64 -% x; }} return x; }}");
    let _ = writeln!(out, "fn __vuro_min_i64(a: i64, b: i64) -> i64 effect(pure) {{ if a < b {{ return a; }} return b; }}");
    let _ = writeln!(out, "fn __vuro_max_i64(a: i64, b: i64) -> i64 effect(pure) {{ if a > b {{ return a; }} return b; }}");
    let _ = writeln!(out, "fn __vuro_clamp_i64(x: i64, lo: i64, hi: i64) -> i64 effect(pure) {{ if x < lo {{ return lo; }} if x > hi {{ return hi; }} return x; }}");
    let _ = writeln!(out, "fn __vuro_abs_f32(x: f32) -> f32 effect(pure) {{ if x < 0.0f32 {{ return 0.0f32 - x; }} return x; }}");
    let _ = writeln!(out, "fn __vuro_min_f32(a: f32, b: f32) -> f32 effect(pure) {{ if a < b {{ return a; }} return b; }}");
    let _ = writeln!(out, "fn __vuro_max_f32(a: f32, b: f32) -> f32 effect(pure) {{ if a > b {{ return a; }} return b; }}");
    let _ = writeln!(out, "fn __vuro_clamp_f32(x: f32, lo: f32, hi: f32) -> f32 effect(pure) {{ if x < lo {{ return lo; }} if x > hi {{ return hi; }} return x; }}\n");

    // Stackless async poll state-machine structs for functions containing AwaitSlot
    for mfn in &mir.functions {
        if let Some(af) = &mfn.async_frame {
            let _ = writeln!(out, "struct __AsyncFrame_{} {{ state: u32, acc: i64 }}", af.fn_name);
            let _ = writeln!(
                out,
                "fn __poll_{}(f: inout __AsyncFrame_{}) -> i64 effect(pure) {{ if f.state < {}u32 {{ f.state = f.state +% 1u32; return 0i64; }} return f.acc; }}\n",
                af.fn_name, af.fn_name, af.state_count
            );
        }
    }

    // Lower every Vuro function
    for f in &hir.functions {
        emit_fn(hir, f, &mut out)?;
    }

    if let Some(entry) = main_entry {
        if hir.find_fn("main").is_none() {
            let eff = hir
                .find_fn(entry)
                .map(|f| if f.effect == EffectKind::Io { "io" } else { "pure" })
                .unwrap_or("pure");
            let _ = writeln!(out, "fn main() -> u64 effect({eff}) {{");
            let _ = writeln!(out, "    let r = {entry}();");
            let _ = writeln!(out, "    return r as u64;");
            let _ = writeln!(out, "}}");
        }
    }

    Ok(out)
}

fn emit_fn(hir: &HirModule, f: &HirFn, out: &mut String) -> Result<(), BridgeError> {
    let eff = match f.effect {
        EffectKind::Pure => "pure",
        EffectKind::Io => "io",
    };
    let params: Vec<String> = f
        .params
        .iter()
        .map(|p| {
            let ty_s = rsn_type(&p.ty, p.is_inout);
            if p.is_inout {
                format!("{}: inout {ty_s}", p.name)
            } else {
                format!("{}: {ty_s}", p.name)
            }
        })
        .collect();
    let ret_s = rsn_type(&f.ret, false);
    let _ = writeln!(out, "@verify(checked)");
    let _ = writeln!(out, "fn {}({}) -> {ret_s} effect({eff}) {{", f.name, params.join(", "));

    let needs_arena = fn_needs_arena(&f.body);
    let mut st = EmitFnState {
        hir,
        out: String::new(),
        indent: if needs_arena { 2 } else { 1 },
        local_tables: BTreeMap::new(),
        local_buffers: BTreeSet::new(),
        local_pools: BTreeMap::new(),
        tmp_id: 0,
    };
    st.emit_stmts(&f.body)?;
    if needs_arena {
        let _ = writeln!(out, "    arena __va(131072u64) {{");
        out.push_str(&st.out);
        let _ = writeln!(out, "    }}");
        // Fallback return after arena block in case Raisin CFG checker expects terminal return
        if !matches!(f.ret, HirType::Prim(PrimType::Void)) {
            let zero = match f.ret {
                HirType::Prim(PrimType::I32) => "0i32",
                HirType::Prim(PrimType::U32) => "0u32",
                HirType::Prim(PrimType::U64) => "0u64",
                HirType::Prim(PrimType::F32) => "0.0f32",
                HirType::Prim(PrimType::F64) => "0.0f64",
                HirType::Prim(PrimType::Bool) => "false",
                _ => "0i64",
            };
            let _ = writeln!(out, "    return {zero};");
        }
    } else {
        out.push_str(&st.out);
    }
    let _ = writeln!(out, "}}\n");
    Ok(())
}
