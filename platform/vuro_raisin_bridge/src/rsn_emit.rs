// SPDX-License-Identifier: Apache-2.0
//! Deterministic Zero-LLVM `VuroHIR + RaisinMIR -> Raisin (.rsn)` Multi-Arch Code Emitter
//! (`VUR-Z-005`, `VUR-Z-012`, `VUR-Z-013`).
//!
//! Guarantees exhaustive `HirExprKind` lowering, real UTF-8 `.rodata` string tables & primitives,
//! mutable `Buffer`/`MutSlice` reads & writes, real stackless `async` state-machine lowering,
//! persistent app arena + explicit `.reset()` (zero 128 KiB per-call leaks), and `extern "zbus"` ABI.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use vuro_v15_unified::stackless_async::{lower_async_module, AsyncStateMachine, StateTransition};
use vuro_v15_unified::utf8_str::{parse_format_template, FmtPart, FmtSpec};
use vuro_v15_unified::{
    BinOp, EffectKind, HirExpr, HirExprKind, HirFn, HirModule, HirPattern, HirStmt, HirType,
    MathOp, PrimType, ReduceOp, Span, UnaryOp,
};
use crate::hostcall_emit::{
    emit_extern_hostcalls, emit_mobile_app_main, extern_needs_arena, extern_needs_str_slab,
    has_mobile_app_hooks, HostcallMode,
};
use crate::mir_ir::{BridgeError, RaisinMirModule, RaisinPrim};

#[derive(Debug, Clone)]
pub struct EmitOptions {
    pub main_entry: Option<String>,
    pub hostcall_mode: HostcallMode,
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self { main_entry: None, hostcall_mode: HostcallMode::OsBuiltin }
    }
}

pub fn rsn_prim(p: PrimType) -> &'static str { RaisinPrim::from_vuro(p).rsn_name() }

pub fn rsn_type(ty: &HirType, is_mut_slice: bool) -> String {
    match ty {
        HirType::Prim(p) => rsn_prim(*p).into(),
        HirType::Struct(s) | HirType::Enum(s) => s.clone(),
        HirType::Table(s) => format!("Table<{s}>"),
        HirType::Slice(inner) | HirType::SharedSlice(inner) => {
            let elem = match inner.as_ref() { HirType::Prim(p) => rsn_prim(*p), _ => "u64" };
            if is_mut_slice { format!("MutSlice<{elem}>") } else { format!("Slice<{elem}>") }
        }
        HirType::Buffer => if is_mut_slice { "MutSlice<u8>".into() } else { "Slice<u8>".into() },
        HirType::Handle(_) | HirType::Pool(_) => "u64".into(),
    }
}

pub fn rsn_zero_literal(ty: &HirType) -> String {
    match ty {
        HirType::Prim(PrimType::U8) => "0u8".into(),
        HirType::Prim(PrimType::I32) => "0i32".into(),
        HirType::Prim(PrimType::U32) => "0u32".into(),
        HirType::Prim(PrimType::I64) => "0i64".into(),
        HirType::Prim(PrimType::U64 | PrimType::Void) => "0u64".into(),
        HirType::Prim(PrimType::F32) => "0.0f32".into(),
        HirType::Prim(PrimType::F64) => "0.0f64".into(),
        HirType::Prim(PrimType::Bool) => "false".into(),
        HirType::Struct(s) if s == "Str" => "Str { id: 0u32, offset: 0u32, len: 0u32 }".into(),
        HirType::Struct(s) if s == "String" => "String { arena_id: 0x80000000u32, len: 0u32, cap: 0u32 }".into(),
        _ => "0u64".into(),
    }
}

fn rsn_zero_for_hir(hir: &HirModule, ty: &HirType) -> String {
    match ty {
        HirType::Struct(sname) => hir.find_struct(sname).map(|st| {
            let fs: Vec<String> = st.fields.iter().map(|f| format!("{}: {}", f.name, rsn_zero_for_hir(hir, &f.ty))).collect();
            format!("{sname} {{ {} }}", fs.join(", "))
        }).unwrap_or_else(|| rsn_zero_literal(ty)),
        HirType::Enum(ename) => hir.find_enum(ename).and_then(|en| en.variants.first()).map(|v| {
            if v.payload.is_empty() { format!("{ename}::{}", v.name) }
            else { format!("{ename}::{}({})", v.name, v.payload.iter().map(|t| rsn_zero_for_hir(hir, t)).collect::<Vec<_>>().join(", ")) }
        }).unwrap_or_else(|| "0u64".into()),
        _ => rsn_zero_literal(ty),
    }
}

fn sanitize_mod_name(raw: &str) -> String {
    let clean: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == ':' { c } else { '_' }).collect();
    if clean.is_empty() { "vuro_bridge".into() } else { clean }
}

/// Encode raw UTF-8 bytes into a valid Raisin `b"..."` byte-string literal.
pub fn encode_rsn_byte_str(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() + 4);
    s.push_str("b\"");
    for &b in bytes {
        match b {
            b'\\' => s.push_str("\\\\"), b'"' => s.push_str("\\\""),
            b'\n' => s.push_str("\\n"), b'\r' => s.push_str("\\r"),
            b'\t' => s.push_str("\\t"), 0 => s.push_str("\\0"),
            0x20..=0x7E => s.push(b as char),
            _ => { let _ = write!(s, "\\x{:02x}", b); }
        }
    }
    s.push('"');
    s
}

fn is_str_builtin_callee(callee: &str) -> bool {
    callee.starts_with("__vuro_str_") || callee.starts_with("__vuro_string_")
        || matches!(callee, "str_eq" | "str_byte_at" | "str_concat" | "i64_to_str" | "itoa" | "buf_write_str")
}

fn collect_direct_reqs_stmts(stmts: &[HirStmt], na: &mut bool, ns: &mut bool, cs: &mut BTreeSet<String>) {
    for st in stmts {
        match st {
            HirStmt::Let { value, .. } | HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
            | HirStmt::Pre { cond: value, .. } | HirStmt::ExprStmt { expr: value, .. }
            | HirStmt::Return { value: Some(value), .. } | HirStmt::AwaitSlot { expr: Some(value), .. } => {
                collect_direct_reqs_expr(value, na, ns, cs);
            }
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
            HirStmt::IndexSet { index, value, .. } | HirStmt::TableColSet { index, value, .. } | HirStmt::TableRowSet { index, value, .. } => {
                collect_direct_reqs_expr(index, na, ns, cs); collect_direct_reqs_expr(value, na, ns, cs);
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                collect_direct_reqs_expr(cond, na, ns, cs);
                collect_direct_reqs_stmts(then_body, na, ns, cs); collect_direct_reqs_stmts(else_body, na, ns, cs);
            }
            HirStmt::ForRange { start, end, body, .. } => {
                collect_direct_reqs_expr(start, na, ns, cs); collect_direct_reqs_expr(end, na, ns, cs);
                collect_direct_reqs_stmts(body, na, ns, cs);
            }
            HirStmt::While { cond, body, .. } => { collect_direct_reqs_expr(cond, na, ns, cs); collect_direct_reqs_stmts(body, na, ns, cs); }
            HirStmt::Match { scrutinee, arms, .. } => {
                collect_direct_reqs_expr(scrutinee, na, ns, cs);
                for a in arms { collect_direct_reqs_stmts(&a.body, na, ns, cs); if let Some(v) = &a.value { collect_direct_reqs_expr(v, na, ns, cs); } }
            }
            HirStmt::Lease { body, .. } => collect_direct_reqs_stmts(body, na, ns, cs),
        }
    }
}

fn collect_direct_reqs_expr(e: &HirExpr, na: &mut bool, ns: &mut bool, cs: &mut BTreeSet<String>) {
    match &e.kind {
        HirExprKind::TableNew { .. } | HirExprKind::PoolNew { .. } | HirExprKind::SliceNew { .. }
        | HirExprKind::BufferNew { .. } | HirExprKind::SharedSliceNew { .. } | HirExprKind::TableColSlice { .. }
        | HirExprKind::HigherOrderMap { .. } | HirExprKind::HigherOrderFilter { .. } => *na = true,
        HirExprKind::Call { callee, .. } => { if is_str_builtin_callee(callee) { *ns = true; } else { cs.insert(callee.clone()); } }
        HirExprKind::BlockExpr { stmts, .. } => collect_direct_reqs_stmts(stmts, na, ns, cs),
        HirExprKind::MatchExpr { arms, .. } => { for a in arms { collect_direct_reqs_stmts(&a.body, na, ns, cs); } }
        _ => {}
    }
    e.for_each_child(&mut |c| collect_direct_reqs_expr(c, na, ns, cs));
}

fn analyze_hidden_params(hir: &HirModule) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut na_set, mut ns_set) = (BTreeSet::new(), BTreeSet::new());
    let mut cg: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for ex in &hir.externs {
        if extern_needs_arena(ex) { na_set.insert(ex.name.clone()); }
        if extern_needs_str_slab(ex) { ns_set.insert(ex.name.clone()); }
    }
    for f in &hir.functions {
        let (mut na, mut ns, mut cs) = (false, false, BTreeSet::new());
        collect_direct_reqs_stmts(&f.body, &mut na, &mut ns, &mut cs);
        if na { na_set.insert(f.name.clone()); }
        if ns { ns_set.insert(f.name.clone()); }
        cg.insert(f.name.clone(), cs);
    }
    let mut changed = true;
    while changed {
        changed = false;
        for (fname, callees) in &cg {
            for c in callees {
                if na_set.contains(c) && na_set.insert(fname.clone()) { changed = true; }
                if ns_set.contains(c) && ns_set.insert(fname.clone()) { changed = true; }
            }
        }
    }
    (na_set, ns_set)
}

fn module_uses_string_runtime(hir: &HirModule, needs_slab: &BTreeSet<String>) -> bool {
    !needs_slab.is_empty() || !hir.rodata_strings.is_empty() || hir.find_struct("Str").is_some() || hir.find_struct("String").is_some()
}

struct EmitFnState<'a> {
    hir: &'a HirModule,
    fn_name: String,
    arena_var: &'static str,
    needs_arena: &'a BTreeSet<String>,
    needs_slab: &'a BTreeSet<String>,
    out: String,
    indent: usize,
    local_tables: BTreeMap<String, String>,
    local_buffers: BTreeSet<String>,
    local_pools: BTreeMap<String, HirType>,
    async_frame_vars: BTreeSet<String>,
    async_step_ret: Option<(String, HirType)>,
    coerce_return_u64: bool,
    tmp_id: u32,
}

impl<'a> EmitFnState<'a> {
    fn pad(&self) -> String { "    ".repeat(self.indent) }
    fn fresh_tmp(&mut self, pfx: &str) -> String { let id = self.tmp_id; self.tmp_id += 1; format!("__vuro_{pfx}_{id}") }
    fn emit_stmts(&mut self, stmts: &[HirStmt]) -> Result<(), BridgeError> { for st in stmts { self.emit_stmt(st)?; } Ok(()) }

    fn emit_stmt(&mut self, st: &HirStmt) -> Result<(), BridgeError> {
        let pad = self.pad();
        match st {
            HirStmt::Let { name, is_mut, ty, value, .. } => match &value.kind {
                HirExprKind::TableNew { struct_name, capacity } => {
                    let cap_s = self.emit_expr(capacity)?; let av = self.arena_var;
                    let _ = writeln!(self.out, "{pad}let {name} = {av}.alloc_table::<{struct_name}>(({cap_s}) as u64);\n{pad}let mut {name}__len: u64 = 0u64;");
                    self.local_tables.insert(name.clone(), struct_name.clone());
                }
                HirExprKind::BufferNew { capacity } => {
                    let cap_s = self.emit_expr(capacity)?; let av = self.arena_var;
                    let _ = writeln!(self.out, "{pad}let mut {name}: MutSlice<u8> = {av}.alloc_slice::<u8>(({cap_s}) as u64);\n{pad}let mut {name}__len: u64 = 0u64;");
                    self.local_buffers.insert(name.clone());
                }
                HirExprKind::SliceNew { elem_ty, len } | HirExprKind::SharedSliceNew { elem_ty, len } => {
                    let len_s = self.emit_expr(len)?; let et = rsn_type(elem_ty, false); let av = self.arena_var;
                    let _ = writeln!(self.out, "{pad}let mut {name}: MutSlice<{et}> = {av}.alloc_slice::<{et}>(({len_s}) as u64);");
                }
                HirExprKind::PoolNew { elem_ty, capacity } => {
                    let cap_s = self.emit_expr(capacity)?; let et = rsn_type(elem_ty, false); let av = self.arena_var;
                    let _ = writeln!(self.out, "{pad}let mut {name}__vals: MutSlice<{et}> = {av}.alloc_slice::<{et}>(({cap_s}) as u64);\n{pad}let mut {name}__gens: MutSlice<u32> = {av}.alloc_slice::<u32>(({cap_s}) as u64);\n{pad}let mut {name}__live: MutSlice<u8> = {av}.alloc_slice::<u8>(({cap_s}) as u64);\n{pad}let mut {name}__len: u64 = 0u64;");
                    self.local_pools.insert(name.clone(), elem_ty.clone());
                }
                HirExprKind::PoolAlloc { pool, value: init_v } => {
                    let h = self.emit_pool_alloc_expr(pool, init_v)?;
                    self.emit_let_or_frame_bind(name, *is_mut, &HirType::Prim(PrimType::U64), &h);
                }
                HirExprKind::PoolGet { pool, handle } => {
                    let v = self.emit_pool_get_expr(pool, handle, ty)?;
                    self.emit_let_or_frame_bind(name, *is_mut, ty, &v);
                }
                _ => { let vs = self.emit_expr(value)?; self.emit_let_or_frame_bind(name, *is_mut, ty, &vs); }
            },
            HirStmt::Assign { name, value, .. } => {
                let vs = self.emit_expr(value)?;
                if self.async_frame_vars.contains(name) { let _ = writeln!(self.out, "{pad}frame.v_{name} = {vs};"); }
                else { let _ = writeln!(self.out, "{pad}{name} = {vs};"); }
            }
            HirStmt::FieldSet { var, path, value, .. } => {
                let vs = self.emit_expr(value)?;
                let tgt = if self.async_frame_vars.contains(var) { format!("frame.v_{var}") } else { var.clone() };
                let _ = writeln!(self.out, "{pad}{tgt}.{} = {vs};", path.join("."));
            }
            HirStmt::IndexSet { target, index, value, .. } => {
                let (is, vs) = (self.emit_expr(index)?, self.emit_expr(value)?);
                let iv = self.fresh_tmp("idx");
                let _ = writeln!(self.out, "{pad}let {iv}: u64 = ({is}) as u64; {target}[{iv}] = {vs};");
                if self.local_buffers.contains(target) {
                    let _ = writeln!(self.out, "{pad}if {iv} +% 1u64 > {target}__len {{ {target}__len = {iv} +% 1u64; }}");
                }
            }
            HirStmt::TableColSet { table, col_path, index, value, .. } => {
                let (is, vs) = (self.emit_expr(index)?, self.emit_expr(value)?);
                let _ = writeln!(self.out, "{pad}{table}[({is}) as u64].{col_path} = {vs};");
            }
            HirStmt::TableRowSet { table, struct_name, index, value, .. } => {
                let is = self.emit_expr(index)?; let iv = self.fresh_tmp("ridx");
                let _ = writeln!(self.out, "{pad}let {iv}: u64 = ({is}) as u64;");
                self.emit_table_row_assign(table, struct_name, &iv, value)?;
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let cs = self.emit_expr(cond)?;
                let _ = writeln!(self.out, "{pad}if {cs} {{");
                self.indent += 1; self.emit_stmts(then_body)?; self.indent -= 1;
                if else_body.is_empty() { let _ = writeln!(self.out, "{pad}}}"); }
                else { let _ = writeln!(self.out, "{pad}}} else {{"); self.indent += 1; self.emit_stmts(else_body)?; self.indent -= 1; let _ = writeln!(self.out, "{pad}}}"); }
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let (ss, es) = (self.emit_expr(start)?, self.emit_expr(end)?);
                let end_e = if *inclusive { format!("(({es}) as u64) +% 1u64") } else { format!("({es}) as u64") };
                if *var_ty == PrimType::U64 {
                    let _ = writeln!(self.out, "{pad}for {var} in ({ss}) as u64..{end_e} {{");
                    self.indent += 1; self.emit_stmts(body)?; self.indent -= 1; let _ = writeln!(self.out, "{pad}}}");
                } else {
                    let iv = self.fresh_tmp("iv"); let vt = rsn_prim(*var_ty);
                    let _ = writeln!(self.out, "{pad}for {iv} in ({ss}) as u64..{end_e} {{");
                    self.indent += 1; let p2 = self.pad(); let _ = writeln!(self.out, "{p2}let {var}: {vt} = {iv} as {vt};");
                    self.emit_stmts(body)?; self.indent -= 1; let _ = writeln!(self.out, "{pad}}}");
                }
            }
            HirStmt::While { cond, body, .. } => {
                let saved = self.out.len(); let cs = self.emit_expr(cond)?;
                if self.out.len() == saved {
                    let _ = writeln!(self.out, "{pad}while {cs} {{");
                    self.indent += 1; self.emit_stmts(body)?; self.indent -= 1; let _ = writeln!(self.out, "{pad}}}");
                } else {
                    let pre = self.out.split_off(saved);
                    let _ = writeln!(self.out, "{pad}while true {{");
                    self.indent += 1; let p2 = self.pad();
                    for line in pre.lines() { let _ = writeln!(self.out, "    {line}"); }
                    let _ = writeln!(self.out, "{p2}if !({cs}) {{ break; }}");
                    self.emit_stmts(body)?; self.indent -= 1; let _ = writeln!(self.out, "{pad}}}");
                }
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                let sc = self.emit_expr(scrutinee)?;
                let ename = match &scrutinee.ty { HirType::Enum(e) => Some(e.clone()), _ => None };
                let iprim = match &scrutinee.ty { HirType::Prim(p) => *p, _ => PrimType::I64 };
                let _ = writeln!(self.out, "{pad}match {sc} {{");
                self.indent += 1;
                for arm in arms {
                    let p2 = self.pad(); let pat = self.emit_pattern(&arm.pattern, ename.as_deref(), iprim);
                    let _ = writeln!(self.out, "{p2}{pat} => {{");
                    self.indent += 1; self.emit_stmts(&arm.body)?; self.indent -= 1; let _ = writeln!(self.out, "{p2}}}");
                }
                self.indent -= 1; let _ = writeln!(self.out, "{pad}}}");
            }
            HirStmt::Return { value, .. } => {
                if let Some((res_ty, rty)) = self.async_step_ret.clone() {
                    let vs = match value { Some(v) => self.emit_expr(v)?, None => rsn_zero_for_hir(self.hir, &rty) };
                    let _ = writeln!(self.out, "{pad}frame.__result = {vs}; frame.__done = true; frame.__state = 0xFFFFFFFFu32;\n{pad}return {res_ty} {{ tag: 1u32, wait_token: 0u32, value: frame.__result }};");
                } else if self.coerce_return_u64 {
                    if let Some(v) = value { let vs = self.emit_expr(v)?; let _ = writeln!(self.out, "{pad}return ({vs}) as u64;"); }
                    else { let _ = writeln!(self.out, "{pad}return 0u64;"); }
                } else if let Some(v) = value {
                    let vs = self.emit_expr(v)?; let _ = writeln!(self.out, "{pad}return {vs};");
                } else { let _ = writeln!(self.out, "{pad}return;"); }
            }
            HirStmt::Lease { body, .. } => self.emit_stmts(body)?,
            HirStmt::Pre { .. } | HirStmt::AwaitSlot { .. } => {}
            HirStmt::ExprStmt { expr, .. } => match &expr.kind {
                HirExprKind::TablePush { table, value } => {
                    let sn = self.local_tables.get(table).cloned().unwrap_or_default();
                    let iv = self.fresh_tmp("push_i"); let _ = writeln!(self.out, "{pad}let {iv}: u64 = {table}__len;");
                    self.emit_table_row_assign(table, &sn, &iv, value)?;
                    let _ = writeln!(self.out, "{pad}{table}__len = {table}__len +% 1u64;");
                }
                HirExprKind::BufferPush { buffer, byte } => {
                    let bs = self.emit_expr(byte)?;
                    let _ = writeln!(self.out, "{pad}{buffer}[{buffer}__len] = {bs}; {buffer}__len = {buffer}__len +% 1u64;");
                }
                HirExprKind::PoolSet { pool, handle, value } => self.emit_pool_set_stmt(pool, handle, value)?,
                HirExprKind::PoolFree { pool, handle } => self.emit_pool_free_stmt(pool, handle)?,
                HirExprKind::SharedAtomicStore { target, index, value } => {
                    let (is, vs) = (self.emit_expr(index)?, self.emit_expr(value)?);
                    let _ = writeln!(self.out, "{pad}{target}[({is}) as u64] = {vs};");
                }
                _ => {
                    let es = self.emit_expr(expr)?;
                    if matches!(expr.ty, HirType::Prim(PrimType::Void)) { let _ = writeln!(self.out, "{pad}{es};"); }
                    else { let tmp = self.fresh_tmp("drop"); let et = rsn_type(&expr.ty, false); let _ = writeln!(self.out, "{pad}let {tmp}: {et} = {es};"); }
                }
            },
        }
        Ok(())
    }

    fn emit_let_or_frame_bind(&mut self, name: &str, is_mut: bool, ty: &HirType, val_expr: &str) {
        let pad = self.pad();
        if self.async_frame_vars.contains(name) {
            let _ = writeln!(self.out, "{pad}frame.v_{name} = {val_expr};");
        } else {
            let kw = if is_mut { "let mut" } else { "let" };
            let ty_s = rsn_type(ty, is_mut && matches!(ty, HirType::Buffer | HirType::Slice(_) | HirType::SharedSlice(_)));
            let _ = writeln!(self.out, "{pad}{kw} {name}: {ty_s} = {val_expr};");
        }
    }

    fn emit_pool_alloc_expr(&mut self, pool: &str, init_v: &HirExpr) -> Result<String, BridgeError> {
        let pad = self.pad(); let vs = self.emit_expr(init_v)?;
        let (iv, gv, hv) = (self.fresh_tmp("pidx"), self.fresh_tmp("pgen"), self.fresh_tmp("phdl"));
        let _ = writeln!(self.out, "{pad}let {iv}: u64 = {pool}__len; {pool}__vals[{iv}] = {vs}; {pool}__gens[{iv}] = {pool}__gens[{iv}] +% 1u32; {pool}__live[{iv}] = 1u8; {pool}__len = {pool}__len +% 1u64;");
        let _ = writeln!(self.out, "{pad}let {gv}: u64 = ({pool}__gens[{iv}] as u64) << 32u64; let {hv}: u64 = {gv} | ({iv} & 0xFFFFFFFFu64);");
        Ok(hv)
    }

    fn emit_pool_get_expr(&mut self, pool: &str, handle: &HirExpr, ty: &HirType) -> Result<String, BridgeError> {
        let pad = self.pad(); let hs = self.emit_expr(handle)?;
        let (iv, gv, vv) = (self.fresh_tmp("gidx"), self.fresh_tmp("ggen"), self.fresh_tmp("gval"));
        let ty_s = rsn_type(ty, false);
        let _ = writeln!(self.out, "{pad}let {iv}: u64 = ({hs}) & 0xFFFFFFFFu64; let {gv}: u32 = (({hs}) >> 32u64) as u32;");
        let _ = writeln!(self.out, "{pad}if {pool}__live[{iv}] != 1u8 || {pool}__gens[{iv}] != {gv} {{ let _trap: u64 = 1u64 / 0u64; }}");
        let _ = writeln!(self.out, "{pad}let {vv}: {ty_s} = {pool}__vals[{iv}];");
        Ok(vv)
    }

    fn emit_pool_set_stmt(&mut self, pool: &str, handle: &HirExpr, value: &HirExpr) -> Result<(), BridgeError> {
        let pad = self.pad(); let (hs, vs) = (self.emit_expr(handle)?, self.emit_expr(value)?);
        let (iv, gv) = (self.fresh_tmp("sidx"), self.fresh_tmp("sgen"));
        let _ = writeln!(self.out, "{pad}let {iv}: u64 = ({hs}) & 0xFFFFFFFFu64; let {gv}: u32 = (({hs}) >> 32u64) as u32;");
        let _ = writeln!(self.out, "{pad}if {pool}__live[{iv}] != 1u8 || {pool}__gens[{iv}] != {gv} {{ let _trap: u64 = 1u64 / 0u64; }} {pool}__vals[{iv}] = {vs};");
        Ok(())
    }

    fn emit_pool_free_stmt(&mut self, pool: &str, handle: &HirExpr) -> Result<(), BridgeError> {
        let pad = self.pad(); let hs = self.emit_expr(handle)?;
        let (iv, gv) = (self.fresh_tmp("fidx"), self.fresh_tmp("fgen"));
        let _ = writeln!(self.out, "{pad}let {iv}: u64 = ({hs}) & 0xFFFFFFFFu64; let {gv}: u32 = (({hs}) >> 32u64) as u32;");
        let _ = writeln!(self.out, "{pad}if {pool}__live[{iv}] != 1u8 || {pool}__gens[{iv}] != {gv} {{ let _trap: u64 = 1u64 / 0u64; }} {pool}__live[{iv}] = 0u8; {pool}__gens[{iv}] = {pool}__gens[{iv}] +% 1u32;");
        Ok(())
    }

    fn emit_table_row_assign(&mut self, table: &str, sname: &str, idx_e: &str, val: &HirExpr) -> Result<(), BridgeError> {
        let pad = self.pad(); let rv = self.fresh_tmp("row"); let vs = self.emit_expr(val)?;
        let _ = writeln!(self.out, "{pad}let {rv}: {sname} = {vs};");
        if let Some(lay) = self.hir.soa_layout(sname) {
            for col in &lay.columns { let _ = writeln!(self.out, "{pad}{table}[{idx_e}].{p} = {rv}.{p};", p = col.path); }
        }
        Ok(())
    }

    fn emit_pattern(&self, pat: &HirPattern, ename: Option<&str>, iprim: PrimType) -> String {
        match pat {
            HirPattern::Wildcard => "_".into(),
            HirPattern::Binding(b) => b.clone(),
            HirPattern::IntLit(v) => format!("{v}{}", rsn_prim(iprim)),
            HirPattern::BoolLit(b) => b.to_string(),
            HirPattern::Variant { variant, bindings, .. } => {
                let pfx = ename.map(|e| format!("{e}::")).unwrap_or_default();
                if bindings.is_empty() { format!("{pfx}{variant}") }
                else { format!("{pfx}{variant}({})", bindings.iter().map(|b| self.emit_pattern(b, None, iprim)).collect::<Vec<_>>().join(", ")) }
            }
        }
    }

    fn coerce_to_str(&mut self, expr: &HirExpr) -> Result<String, BridgeError> {
        let s = self.emit_expr(expr)?;
        if matches!(&expr.ty, HirType::Struct(n) if n == "String") { Ok(format!("__vuro_string_as_str({s})")) } else { Ok(s) }
    }

    fn emit_format_call(&mut self, args: &[HirExpr]) -> Result<String, BridgeError> {
        let pad = self.pad();
        let tmpl_id = args.first().and_then(|first| match &first.kind {
            HirExprKind::StructInit { struct_name, fields } if struct_name == "Str" => {
                fields.iter().find_map(|(k, v)| if k == "id" { if let HirExprKind::UIntLit(id) = v.kind { Some(id as u32) } else { None } } else { None })
            }
            _ => None,
        }).ok_or_else(|| BridgeError::UnsupportedConstruct { fn_name: self.fn_name.clone(), detail: "format() requires compile-time string literal template".into() })?;
        let tmpl = self.hir.rodata_strings.get_str(tmpl_id).ok_or(BridgeError::InvalidUtf8Rodata { id: tmpl_id })?;
        let parts = parse_format_template(tmpl, Span::default()).map_err(|d| BridgeError::FrontendDiag(format!("{}: {}", d.code, d.message)))?;
        let out_v = self.fresh_tmp("fmt");
        let _ = writeln!(self.out, "{pad}let mut {out_v}: String = __vuro_string_new(__vuro_slab, __vuro_meta);");
        let mut arg_idx = 1usize;
        for part in parts {
            match part {
                FmtPart::Literal(lit) if !lit.is_empty() => {
                    let _ = writeln!(self.out, "{pad}__vuro_string_push_slice({out_v}, {}, __vuro_slab, __vuro_meta);", encode_rsn_byte_str(lit.as_bytes()));
                }
                FmtPart::Literal(_) => {}
                FmtPart::Placeholder(spec) => {
                    let arg = args.get(arg_idx).ok_or_else(|| BridgeError::UnsupportedConstruct { fn_name: self.fn_name.clone(), detail: "format() arg out of range".into() })?;
                    arg_idx += 1;
                    let av = self.emit_expr(arg)?;
                    match &arg.ty {
                        HirType::Struct(n) if n == "Str" => { let _ = writeln!(self.out, "{pad}__vuro_string_push_str({out_v}, {av}, __vuro_slab, __vuro_meta);"); }
                        HirType::Struct(n) if n == "String" => { let _ = writeln!(self.out, "{pad}__vuro_string_push_str({out_v}, __vuro_string_as_str({av}), __vuro_slab, __vuro_meta);"); }
                        HirType::Prim(PrimType::Bool) => { let _ = writeln!(self.out, "{pad}if {av} {{ __vuro_string_push_slice({out_v}, b\"true\", __vuro_slab, __vuro_meta); }} else {{ __vuro_string_push_slice({out_v}, b\"false\", __vuro_slab, __vuro_meta); }}"); }
                        HirType::Prim(PrimType::I32 | PrimType::I64) if spec == FmtSpec::Default => {
                            let ts = self.fresh_tmp("fnum");
                            let _ = writeln!(self.out, "{pad}let {ts}: Str = __vuro_i64_to_str(({av}) as i64, __vuro_slab, __vuro_meta); __vuro_string_push_str({out_v}, {ts}, __vuro_slab, __vuro_meta);");
                        }
                        HirType::Prim(p) if p.is_int() => {
                            let (rad, up) = match spec { FmtSpec::Default => ("10u64", "false"), FmtSpec::LowerHex => ("16u64", "false"), FmtSpec::UpperHex => ("16u64", "true"), FmtSpec::Binary => ("2u64", "false") };
                            let ts = self.fresh_tmp("fhex");
                            let _ = writeln!(self.out, "{pad}let {ts}: Str = __vuro_u64_to_str(({av}) as u64, {rad}, {up}, __vuro_slab, __vuro_meta); __vuro_string_push_str({out_v}, {ts}, __vuro_slab, __vuro_meta);");
                        }
                        HirType::Prim(PrimType::F32 | PrimType::F64) => {
                            let ts = self.fresh_tmp("fflt");
                            let _ = writeln!(self.out, "{pad}let {ts}: Str = __vuro_i64_to_str(({av}) as i64, __vuro_slab, __vuro_meta); __vuro_string_push_str({out_v}, {ts}, __vuro_slab, __vuro_meta);");
                        }
                        other => return Err(BridgeError::UnsupportedConstruct { fn_name: self.fn_name.clone(), detail: format!("format() cannot format `{}`", other.display_name()) }),
                    }
                }
            }
        }
        Ok(out_v)
    }

    fn emit_call_expr(&mut self, callee: &str, args: &[HirExpr], ret_ty: &HirType) -> Result<String, BridgeError> {
        match callee {
            "__vuro_async_take_ready" => return Ok(format!("(ready_val as {})", match ret_ty { HirType::Prim(p) => rsn_prim(*p), _ => "i64" })),
            "__vuro_await" => return if let Some(a0) = args.first() { self.emit_expr(a0) } else { Ok(rsn_zero_for_hir(self.hir, ret_ty)) },
            "__vuro_str_fmt" => return self.emit_format_call(args),
            "__vuro_str_len" | "__vuro_str_is_empty" => return Ok(format!("{callee}({})", self.coerce_to_str(&args[0])?)),
            "__vuro_string_len" | "__vuro_string_as_str" | "__vuro_string_drop" => return Ok(format!("{callee}({})", self.emit_expr(&args[0])?)),
            "__vuro_str_byte_at" | "__vuro_str_char_at" | "__vuro_str_find_byte" => return Ok(format!("{callee}({}, {}, __vuro_slab)", self.coerce_to_str(&args[0])?, self.emit_expr(&args[1])?)),
            "__vuro_str_is_ascii" | "__vuro_str_char_len" => return Ok(format!("{callee}({}, __vuro_slab)", self.coerce_to_str(&args[0])?)),
            "__vuro_string_char_len" => return Ok(format!("__vuro_str_char_len({}, __vuro_slab)", self.coerce_to_str(&args[0])?)),
            "__vuro_str_eq" | "__vuro_str_starts_with" | "__vuro_str_ends_with" | "__vuro_str_contains" => return Ok(format!("{callee}({}, {}, __vuro_slab)", self.coerce_to_str(&args[0])?, self.coerce_to_str(&args[1])?)),
            "__vuro_str_slice_bytes" | "__vuro_str_slice_chars" => return Ok(format!("{callee}({}, {}, {}, __vuro_slab)", self.coerce_to_str(&args[0])?, self.emit_expr(&args[1])?, self.emit_expr(&args[2])?)),
            "__vuro_str_concat" => return Ok(format!("__vuro_str_concat({}, {}, __vuro_slab, __vuro_meta)", self.coerce_to_str(&args[0])?, self.coerce_to_str(&args[1])?)),
            "__vuro_string_new" => return Ok("__vuro_string_new(__vuro_slab, __vuro_meta)".into()),
            "__vuro_string_with_capacity" | "__vuro_string_clone" => return Ok(format!("{callee}({}, __vuro_slab, __vuro_meta)", self.emit_expr(&args[0])?)),
            "__vuro_string_from_str" => return Ok(format!("__vuro_string_from_str({}, __vuro_slab, __vuro_meta)", self.coerce_to_str(&args[0])?)),
            "__vuro_string_push_str" => return Ok(format!("__vuro_string_push_str({}, {}, __vuro_slab, __vuro_meta)", self.emit_expr(&args[0])?, self.coerce_to_str(&args[1])?)),
            "__vuro_string_push_byte" => return Ok(format!("__vuro_string_push_byte({}, {}, __vuro_slab, __vuro_meta)", self.emit_expr(&args[0])?, self.emit_expr(&args[1])?)),
            _ => {}
        }
        let exp_ps: Option<Vec<HirType>> = self.hir.find_fn(callee).map(|f| f.params.iter().map(|p| p.ty.clone()).collect())
            .or_else(|| self.hir.externs.iter().find(|e| e.name == callee).map(|e| e.params.iter().map(|p| p.ty.clone()).collect()));
        let mut av = Vec::with_capacity(args.len() + 3);
        for (idx, a) in args.iter().enumerate() {
            if exp_ps.as_ref().and_then(|ps| ps.get(idx)).map(|t| matches!(t, HirType::Struct(n) if n == "Str")).unwrap_or(false) {
                av.push(self.coerce_to_str(a)?);
            } else { av.push(self.emit_expr(a)?); }
        }
        if self.needs_arena.contains(callee) { av.push(self.arena_var.to_string()); }
        if self.needs_slab.contains(callee) { av.push("__vuro_slab".into()); av.push("__vuro_meta".into()); }
        Ok(format!("{callee}({})", av.join(", ")))
    }

    /// Exhaustive `HirExprKind` lowering — every variant explicitly matched!
    fn emit_expr(&mut self, expr: &HirExpr) -> Result<String, BridgeError> {
        let pty = match &expr.ty { HirType::Prim(p) => Some(*p), _ => None };
        Ok(match &expr.kind {
            HirExprKind::IntLit(v) => match pty {
                Some(PrimType::I32) => if *v == i32::MIN as i64 { "(-2147483647i32 -% 1i32)".into() } else { format!("{v}i32") },
                Some(PrimType::U32) => format!("{}u32", *v as u32),
                Some(PrimType::U64) => format!("{}u64", *v as u64),
                Some(PrimType::U8) => format!("{}u8", *v as u8),
                Some(PrimType::F32) => format!("{v}.0f32"),
                Some(PrimType::F64) => format!("{v}.0f64"),
                _ => if *v == i64::MIN { "(-9223372036854775807i64 -% 1i64)".into() } else { format!("{v}i64") },
            },
            HirExprKind::UIntLit(v) => match pty {
                Some(PrimType::U32) => format!("{}u32", *v as u32),
                Some(PrimType::U8) => format!("{}u8", *v as u8),
                Some(PrimType::I32) => format!("{}i32", *v as i32),
                Some(PrimType::I64) => format!("{}i64", *v as i64),
                _ => format!("{v}u64"),
            },
            HirExprKind::FloatLit(v) => {
                let s = if v.fract() == 0.0 { format!("{v:.1}") } else { format!("{v}") };
                if matches!(pty, Some(PrimType::F64)) { format!("{s}f64") } else { format!("{s}f32") }
            }
            HirExprKind::BoolLit(b) => b.to_string(),
            HirExprKind::VoidLit => "0u64".into(),
            HirExprKind::Var(n) => if self.async_frame_vars.contains(n) { format!("frame.v_{n}") } else { n.clone() },
            HirExprKind::Unary { op, expr: inner } => {
                let s = self.emit_expr(inner)?;
                match op { UnaryOp::Neg => format!("(-({s}))"), UnaryOp::Not => format!("(!({s}))"), UnaryOp::BitNot => format!("(~({s}))") }
            }
            HirExprKind::Binary { op, lhs, rhs } => {
                let (l, r) = (self.emit_expr(lhs)?, self.emit_expr(rhs)?);
                let op_s = match op {
                    BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*", BinOp::Div => "/", BinOp::Rem => "%",
                    BinOp::BitAnd => "&", BinOp::BitOr => "|", BinOp::BitXor => "^", BinOp::Shl => "<<", BinOp::Shr => ">>",
                    BinOp::Eq => "==", BinOp::Ne => "!=", BinOp::Lt => "<", BinOp::Le => "<=", BinOp::Gt => ">", BinOp::Ge => ">=",
                    BinOp::And => "&&", BinOp::Or => "||",
                };
                format!("(({l}) {op_s} ({r}))")
            }
            HirExprKind::Cast { expr: inner, to } => format!("(({}) as {})", self.emit_expr(inner)?, rsn_prim(*to)),
            HirExprKind::Call { callee, args, .. } => self.emit_call_expr(callee, args, &expr.ty)?,
            HirExprKind::Intrinsic { op, args } => {
                let mut av = Vec::with_capacity(args.len());
                for a in args { av.push(self.emit_expr(a)?); }
                let p = pty.unwrap_or(PrimType::F32);
                match op {
                    MathOp::Min if av.len() == 2 => format!("__vuro_min_{}({}, {})", rsn_prim(p), av[0], av[1]),
                    MathOp::Max if av.len() == 2 => format!("__vuro_max_{}({}, {})", rsn_prim(p), av[0], av[1]),
                    MathOp::Abs if av.len() == 1 => format!("__vuro_abs_{}({})", rsn_prim(p), av[0]),
                    MathOp::Clamp if av.len() == 3 => format!("__vuro_clamp_{}({}, {}, {})", rsn_prim(p), av[0], av[1], av[2]),
                    MathOp::PackRgba8 if av.len() == 4 => format!("((((({}) as u32) & 255u32) | (((({}) as u32) & 255u32) << 8u32) | (((({}) as u32) & 255u32) << 16u32) | (((({}) as u32) & 255u32) << 24u32)))", av[0], av[1], av[2], av[3]),
                    other => return Err(BridgeError::UnsupportedConstruct { fn_name: self.fn_name.clone(), detail: format!("math intrinsic `{}` not lowered for `{}`", other.name(), rsn_prim(p)) }),
                }
            }
            HirExprKind::StructInit { struct_name, fields } => {
                let mut parts = Vec::with_capacity(fields.len());
                for (fname, fe) in fields { parts.push(format!("{fname}: {}", self.emit_expr(fe)?)); }
                format!("{struct_name} {{ {} }}", parts.join(", "))
            }
            HirExprKind::FieldGet { base, field } => format!("{}.{field}", self.emit_expr(base)?),
            HirExprKind::EnumInit { enum_name, variant, payload, .. } => {
                if payload.is_empty() { format!("{enum_name}::{variant}") }
                else {
                    let mut ps = Vec::with_capacity(payload.len());
                    for p in payload { ps.push(self.emit_expr(p)?); }
                    format!("{enum_name}::{variant}({})", ps.join(", "))
                }
            }
            HirExprKind::TableNew { struct_name, capacity } => {
                let cap_s = self.emit_expr(capacity)?; let tmp = self.fresh_tmp("tbl"); let pad = self.pad(); let av = self.arena_var;
                let _ = writeln!(self.out, "{pad}let {tmp} = {av}.alloc_table::<{struct_name}>(({cap_s}) as u64);\n{pad}let mut {tmp}__len: u64 = 0u64;");
                self.local_tables.insert(tmp.clone(), struct_name.clone()); tmp
            }
            HirExprKind::TablePush { table, value } => {
                let sn = self.local_tables.get(table).cloned().unwrap_or_default(); let pad = self.pad(); let iv = self.fresh_tmp("push_i");
                let _ = writeln!(self.out, "{pad}let {iv}: u64 = {table}__len;");
                self.emit_table_row_assign(table, &sn, &iv, value)?;
                let _ = writeln!(self.out, "{pad}{table}__len = {table}__len +% 1u64;"); "0u64".into()
            }
            HirExprKind::TableLen { table } => if self.local_tables.contains_key(table) { format!("(({table}__len) as u32)") } else { format!("(({table}.len) as u32)") },
            HirExprKind::TableColGet { table, col_path, index, .. } => format!("{table}[({}) as u64].{col_path}", self.emit_expr(index)?),
            HirExprKind::TableRowGet { table, struct_name, index } => {
                let is = self.emit_expr(index)?;
                if let Some(st) = self.hir.find_struct(struct_name) {
                    format!("{struct_name} {{ {} }}", st.fields.iter().map(|f| format!("{}: {table}[({is}) as u64].{}", f.name, f.name)).collect::<Vec<_>>().join(", "))
                } else { format!("{table}[({is}) as u64]") }
            }
            HirExprKind::TableColSlice { table, col_path, elem_ty, .. } => {
                let pad = self.pad(); let et = rsn_type(elem_ty, false); let av = self.arena_var;
                let le = if self.local_tables.contains_key(table) { format!("{table}__len") } else { format!("{table}.len") };
                let (tmp, iv) = (self.fresh_tmp("col"), self.fresh_tmp("ci"));
                let _ = writeln!(self.out, "{pad}let mut {tmp}: MutSlice<{et}> = {av}.alloc_slice::<{et}>({le});\n{pad}for {iv} in 0u64..{le} {{ {tmp}[{iv}] = {table}[{iv}].{col_path}; }}");
                tmp
            }
            HirExprKind::PoolNew { .. } => return Err(BridgeError::UnsupportedConstruct { fn_name: self.fn_name.clone(), detail: "Pool::new must be bound directly to a `let mut` variable".into() }),
            HirExprKind::PoolAlloc { pool, value } => self.emit_pool_alloc_expr(pool, value)?,
            HirExprKind::PoolGet { pool, handle } => self.emit_pool_get_expr(pool, handle, &expr.ty)?,
            HirExprKind::PoolSet { pool, handle, value } => { self.emit_pool_set_stmt(pool, handle, value)?; "0u64".into() }
            HirExprKind::PoolFree { pool, handle } => { self.emit_pool_free_stmt(pool, handle)?; "0u64".into() }
            HirExprKind::PoolLen { pool } => format!("(({pool}__len) as u32)"),
            HirExprKind::SliceNew { elem_ty, len } | HirExprKind::SharedSliceNew { elem_ty, len } => {
                let len_s = self.emit_expr(len)?; let et = rsn_type(elem_ty, false); let tmp = self.fresh_tmp("sl"); let pad = self.pad(); let av = self.arena_var;
                let _ = writeln!(self.out, "{pad}let mut {tmp}: MutSlice<{et}> = {av}.alloc_slice::<{et}>(({len_s}) as u64);"); tmp
            }
            HirExprKind::SliceGet { slice, index } | HirExprKind::BufferGet { buffer: slice, index } => {
                format!("{}[({}) as u64]", self.emit_expr(slice)?, self.emit_expr(index)?)
            }
            HirExprKind::SliceLen { slice } => format!("(({}.len) as u32)", self.emit_expr(slice)?),
            HirExprKind::BufferNew { capacity } => {
                let cap_s = self.emit_expr(capacity)?; let tmp = self.fresh_tmp("buf"); let pad = self.pad(); let av = self.arena_var;
                let _ = writeln!(self.out, "{pad}let mut {tmp}: MutSlice<u8> = {av}.alloc_slice::<u8>(({cap_s}) as u64);\n{pad}let mut {tmp}__len: u64 = 0u64;");
                self.local_buffers.insert(tmp.clone()); tmp
            }
            HirExprKind::BufferPush { buffer, byte } => {
                let pad = self.pad(); let bs = self.emit_expr(byte)?;
                let _ = writeln!(self.out, "{pad}{buffer}[{buffer}__len] = {bs}; {buffer}__len = {buffer}__len +% 1u64;"); "0u64".into()
            }
            HirExprKind::BufferLen { buffer } => {
                let bs = self.emit_expr(buffer)?;
                if self.local_buffers.contains(&bs) { format!("(({bs}__len) as u32)") } else { format!("(({bs}.len) as u32)") }
            }
            HirExprKind::SharedAtomicLoad { target, index } => format!("{target}[({}) as u64]", self.emit_expr(index)?),
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let pad = self.pad(); let (is, vs) = (self.emit_expr(index)?, self.emit_expr(value)?);
                let _ = writeln!(self.out, "{pad}{target}[({is}) as u64] = {vs};"); "0u64".into()
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let pad = self.pad(); let (is, vs) = (self.emit_expr(index)?, self.emit_expr(value)?);
                let (iv, ov) = (self.fresh_tmp("aidx"), self.fresh_tmp("aold")); let ty_s = rsn_type(&expr.ty, false);
                let _ = writeln!(self.out, "{pad}let {iv}: u64 = ({is}) as u64; let {ov}: {ty_s} = {target}[{iv}]; {target}[{iv}] = {ov} + ({vs});"); ov
            }
            HirExprKind::SharedLen { target } => format!("(({target}.len) as u32)"),
            HirExprKind::Reduce { op, source } => {
                let pad = self.pad(); let ss = self.emit_expr(source)?;
                let le = if self.local_buffers.contains(&ss) { format!("{ss}__len") } else { format!("{ss}.len") };
                let (acc, iv) = (self.fresh_tmp("red"), self.fresh_tmp("ri"));
                let ty_s = rsn_type(&expr.ty, false); let zero = rsn_zero_for_hir(self.hir, &expr.ty);
                let _ = writeln!(self.out, "{pad}let mut {acc}: {ty_s} = {zero};");
                match op {
                    ReduceOp::Sum => { let _ = writeln!(self.out, "{pad}for {iv} in 0u64..{le} {{ {acc} = {acc} + ({ss}[{iv}] as {ty_s}); }}"); }
                    ReduceOp::Max => { let _ = writeln!(self.out, "{pad}if {le} > 0u64 {{ {acc} = {ss}[0u64] as {ty_s}; for {iv} in 1u64..{le} {{ if ({ss}[{iv}] as {ty_s}) > {acc} {{ {acc} = {ss}[{iv}] as {ty_s}; }} }} }}"); }
                }
                acc
            }
            HirExprKind::HigherOrderMap { source, lifted_fn, captures } => {
                let pad = self.pad(); let ss = self.emit_expr(source)?;
                let mut cargs = Vec::with_capacity(captures.len() + 4);
                for c in captures { cargs.push(self.emit_expr(c)?); }
                let oe = match &expr.ty { HirType::Slice(el) => rsn_type(el, false), _ => "u64".into() };
                let (ov, iv) = (self.fresh_tmp("map"), self.fresh_tmp("mi")); let av = self.arena_var;
                cargs.push(format!("{ss}[{iv}]"));
                if self.needs_arena.contains(lifted_fn) { cargs.push(av.into()); }
                if self.needs_slab.contains(lifted_fn) { cargs.push("__vuro_slab".into()); cargs.push("__vuro_meta".into()); }
                let _ = writeln!(self.out, "{pad}let mut {ov}: MutSlice<{oe}> = {av}.alloc_slice::<{oe}>({ss}.len);\n{pad}for {iv} in 0u64..{ss}.len {{ {ov}[{iv}] = {lifted_fn}({}); }}", cargs.join(", "));
                ov
            }
            HirExprKind::HigherOrderFilter { source, lifted_fn, captures } => {
                let pad = self.pad(); let ss = self.emit_expr(source)?;
                let mut cargs = Vec::with_capacity(captures.len() + 4);
                for c in captures { cargs.push(self.emit_expr(c)?); }
                let oe = match &expr.ty { HirType::Slice(el) => rsn_type(el, false), _ => "u64".into() };
                let (ov, cv, iv) = (self.fresh_tmp("flt"), self.fresh_tmp("fcnt"), self.fresh_tmp("fi")); let av = self.arena_var;
                cargs.push(format!("{ss}[{iv}]"));
                if self.needs_arena.contains(lifted_fn) { cargs.push(av.into()); }
                if self.needs_slab.contains(lifted_fn) { cargs.push("__vuro_slab".into()); cargs.push("__vuro_meta".into()); }
                let _ = writeln!(self.out, "{pad}let mut {ov}: MutSlice<{oe}> = {av}.alloc_slice::<{oe}>({ss}.len); let mut {cv}: u64 = 0u64;\n{pad}for {iv} in 0u64..{ss}.len {{ if {lifted_fn}({}) {{ {ov}[{cv}] = {ss}[{iv}]; {cv} = {cv} +% 1u64; }} }}", cargs.join(", "));
                format!("{ov}[0u64..{cv}]")
            }
            HirExprKind::HigherOrderReduce { source, init, lifted_fn, captures } => {
                let pad = self.pad(); let (ss, ii) = (self.emit_expr(source)?, self.emit_expr(init)?);
                let mut cargs = Vec::with_capacity(captures.len() + 5);
                for c in captures { cargs.push(self.emit_expr(c)?); }
                let (acc, iv) = (self.fresh_tmp("hred"), self.fresh_tmp("hi")); let ty_s = rsn_type(&expr.ty, false);
                cargs.push(acc.clone()); cargs.push(format!("{ss}[{iv}]"));
                if self.needs_arena.contains(lifted_fn) { cargs.push(self.arena_var.into()); }
                if self.needs_slab.contains(lifted_fn) { cargs.push("__vuro_slab".into()); cargs.push("__vuro_meta".into()); }
                let _ = writeln!(self.out, "{pad}let mut {acc}: {ty_s} = {ii};\n{pad}for {iv} in 0u64..{ss}.len {{ {acc} = {lifted_fn}({}); }}", cargs.join(", "));
                acc
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                let pad = self.pad(); let cs = self.emit_expr(cond)?; let rv = self.fresh_tmp("ifv");
                let ty_s = rsn_type(&expr.ty, false); let zero = rsn_zero_for_hir(self.hir, &expr.ty);
                let _ = writeln!(self.out, "{pad}let mut {rv}: {ty_s} = {zero};\n{pad}if {cs} {{");
                self.indent += 1; let tv = self.emit_expr(then_expr)?; let p2 = self.pad(); let _ = writeln!(self.out, "{p2}{rv} = {tv};");
                self.indent -= 1; let _ = writeln!(self.out, "{pad}}} else {{");
                self.indent += 1; let ev = self.emit_expr(else_expr)?; let _ = writeln!(self.out, "{p2}{rv} = {ev};");
                self.indent -= 1; let _ = writeln!(self.out, "{pad}}}"); rv
            }
            HirExprKind::MatchExpr { scrutinee, arms } => {
                let pad = self.pad(); let sc = self.emit_expr(scrutinee)?;
                let ename = match &scrutinee.ty { HirType::Enum(e) => Some(e.clone()), _ => None };
                let iprim = match &scrutinee.ty { HirType::Prim(p) => *p, _ => PrimType::I64 };
                let rv = self.fresh_tmp("mv"); let ty_s = rsn_type(&expr.ty, false); let zero = rsn_zero_for_hir(self.hir, &expr.ty);
                let _ = writeln!(self.out, "{pad}let mut {rv}: {ty_s} = {zero};\n{pad}match {sc} {{");
                self.indent += 1;
                for arm in arms {
                    let p2 = self.pad(); let pat = self.emit_pattern(&arm.pattern, ename.as_deref(), iprim);
                    let _ = writeln!(self.out, "{p2}{pat} => {{");
                    self.indent += 1; self.emit_stmts(&arm.body)?;
                    if let Some(v) = &arm.value { let av = self.emit_expr(v)?; let p3 = self.pad(); let _ = writeln!(self.out, "{p3}{rv} = {av};"); }
                    self.indent -= 1; let _ = writeln!(self.out, "{p2}}}");
                }
                self.indent -= 1; let _ = writeln!(self.out, "{pad}}}"); rv
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                self.emit_stmts(stmts)?;
                if let Some(t) = tail { self.emit_expr(t)? } else { "0u64".into() }
            }
        })
    }
}

fn emit_utf8_str_runtime(mir: &RaisinMirModule, out: &mut String) {
    let _ = writeln!(out, "@verify(checked)\nfn __vuro_rodata_slice(id: u32) -> Slice<u8> effect(pure) {{");
    for ro in &mir.rodata_utf8 { let _ = writeln!(out, "    if id == {}u32 {{ return __VURO_STR_{}; }}", ro.id, ro.id); }
    out.push_str(r#"    return "";
}
@verify(checked) fn __vuro_string_as_str(s: String) -> Str effect(pure) { return Str { id: s.arena_id, offset: 0u32, len: s.len }; }
@verify(checked) fn __vuro_str_len(s: Str) -> u32 effect(pure) { return s.len; }
@verify(checked) fn __vuro_string_len(s: String) -> u32 effect(pure) { return s.len; }
@verify(checked) fn __vuro_str_is_empty(s: Str) -> bool effect(pure) { return s.len == 0u32; }
@verify(checked) fn __vuro_string_drop(s: String) -> void effect(pure) { let _d: u32 = s.arena_id; return; }
@verify(checked) fn __vuro_str_slice_view(s: Str, slab: Slice<u8>) -> Slice<u8> effect(pure) {
    if (s.id & 0x80000000u32) != 0u32 {
        let lo: u64 = ((s.id & 0x7FFFFFFFu32) as u64) +% (s.offset as u64); let hi: u64 = lo +% (s.len as u64);
        if lo <= hi && hi <= slab.len { return slab[lo..hi]; } return "";
    }
    let raw: Slice<u8> = __vuro_rodata_slice(s.id); let lo: u64 = s.offset as u64; let hi: u64 = lo +% (s.len as u64);
    if lo <= hi && hi <= raw.len { return raw[lo..hi]; } return raw;
}
@verify(checked) fn __vuro_str_byte_at(s: Str, idx: u32, slab: Slice<u8>) -> u8 effect(pure) { let v: Slice<u8> = __vuro_str_slice_view(s, slab); return v[idx as u64]; }
@verify(checked) fn __vuro_str_eq(a: Str, b: Str, slab: Slice<u8>) -> bool effect(pure) {
    if a.len != b.len { return false; }
    let va: Slice<u8> = __vuro_str_slice_view(a, slab); let vb: Slice<u8> = __vuro_str_slice_view(b, slab);
    for i in 0u64..(a.len as u64) { if va[i] != vb[i] { return false; } } return true;
}
@verify(checked) fn __vuro_str_starts_with(s: Str, pfx: Str, slab: Slice<u8>) -> bool effect(pure) {
    if s.len < pfx.len { return false; }
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab); let vp: Slice<u8> = __vuro_str_slice_view(pfx, slab);
    for i in 0u64..(pfx.len as u64) { if vs[i] != vp[i] { return false; } } return true;
}
@verify(checked) fn __vuro_str_ends_with(s: Str, sfx: Str, slab: Slice<u8>) -> bool effect(pure) {
    if s.len < sfx.len { return false; }
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab); let vp: Slice<u8> = __vuro_str_slice_view(sfx, slab);
    let off: u64 = (s.len -% sfx.len) as u64;
    for i in 0u64..(sfx.len as u64) { if vs[off +% i] != vp[i] { return false; } } return true;
}
@verify(checked) fn __vuro_str_contains(s: Str, needle: Str, slab: Slice<u8>) -> bool effect(pure) {
    if needle.len == 0u32 { return true; } if needle.len > s.len { return false; }
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab); let vn: Slice<u8> = __vuro_str_slice_view(needle, slab);
    for i in 0u64..(((s.len -% needle.len) as u64) +% 1u64) {
        let mut ok: bool = true;
        for j in 0u64..(needle.len as u64) { if vs[i +% j] != vn[j] { ok = false; break; } }
        if ok { return true; }
    } return false;
}
@verify(checked) fn __vuro_str_find_byte(s: Str, needle: u8, slab: Slice<u8>) -> i32 effect(pure) {
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab);
    for i in 0u64..(s.len as u64) { if vs[i] == needle { return i as i32; } } return -1i32;
}
@verify(checked) fn __vuro_str_is_ascii(s: Str, slab: Slice<u8>) -> bool effect(pure) {
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab);
    for i in 0u64..(s.len as u64) { if vs[i] >= 128u8 { return false; } } return true;
}
@verify(checked) fn __vuro_str_char_len(s: Str, slab: Slice<u8>) -> u32 effect(pure) {
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab); let mut cnt: u32 = 0u32;
    for i in 0u64..(s.len as u64) { if (vs[i] & 0xC0u8) != 0x80u8 { cnt = cnt +% 1u32; } } return cnt;
}
@verify(checked) fn __vuro_str_char_at(s: Str, target: u32, slab: Slice<u8>) -> u32 effect(pure) {
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab); let mut ci: u32 = 0u32; let mut i: u64 = 0u64;
    while i < vs.len {
        let b0: u8 = vs[i]; let mut cp: u32 = b0 as u32; let mut step: u64 = 1u64;
        if (b0 & 0xE0u8) == 0xC0u8 && i +% 1u64 < vs.len { cp = (((b0 & 0x1Fu8) as u32) << 6u32) | ((vs[i +% 1u64] & 0x3Fu8) as u32); step = 2u64; }
        else if (b0 & 0xF0u8) == 0xE0u8 && i +% 2u64 < vs.len { cp = (((b0 & 0x0Fu8) as u32) << 12u32) | (((vs[i +% 1u64] & 0x3Fu8) as u32) << 6u32) | ((vs[i +% 2u64] & 0x3Fu8) as u32); step = 3u64; }
        else if (b0 & 0xF8u8) == 0xF0u8 && i +% 3u64 < vs.len { cp = (((b0 & 0x07u8) as u32) << 18u32) | (((vs[i +% 1u64] & 0x3Fu8) as u32) << 12u32) | (((vs[i +% 2u64] & 0x3Fu8) as u32) << 6u32) | ((vs[i +% 3u64] & 0x3Fu8) as u32); step = 4u64; }
        if ci == target { return cp; } ci = ci +% 1u32; i = i +% step;
    } return 0u32;
}
@verify(checked) fn __vuro_str_slice_bytes(s: Str, lo: u32, hi: u32, slab: Slice<u8>) -> Str effect(pure) {
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab);
    if lo > hi || hi > s.len { let _trap: u64 = 1u64 / 0u64; }
    if lo < s.len && (vs[lo as u64] & 0xC0u8) == 0x80u8 { let _trap: u64 = 1u64 / 0u64; }
    if hi < s.len && (vs[hi as u64] & 0xC0u8) == 0x80u8 { let _trap: u64 = 1u64 / 0u64; }
    return Str { id: s.id, offset: s.offset +% lo, len: hi -% lo };
}
@verify(checked) fn __vuro_str_slice_chars(s: Str, lo_c: u32, hi_c: u32, slab: Slice<u8>) -> Str effect(pure) {
    let vs: Slice<u8> = __vuro_str_slice_view(s, slab); let mut b_lo: u32 = s.len; let mut b_hi: u32 = s.len; let mut ci: u32 = 0u32;
    for i in 0u64..(s.len as u64) { if (vs[i] & 0xC0u8) != 0x80u8 { if ci == lo_c { b_lo = i as u32; } if ci == hi_c { b_hi = i as u32; } ci = ci +% 1u32; } }
    return Str { id: s.id, offset: s.offset +% b_lo, len: b_hi -% b_lo };
}
@verify(checked) fn __vuro_str_concat(a: Str, b: Str, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> String effect(pure) {
    let base: u64 = meta[0]; let total: u64 = (a.len as u64) +% (b.len as u64);
    if base +% total > slab.len { return String { arena_id: 0x80000000u32, len: 0u32, cap: 0u32 }; }
    let mut pos: u64 = base;
    for i in 0u64..(a.len as u64) { slab[pos] = __vuro_str_byte_at(a, i as u32, slab); pos = pos +% 1u64; }
    for j in 0u64..(b.len as u64) { slab[pos] = __vuro_str_byte_at(b, j as u32, slab); pos = pos +% 1u64; }
    meta[0] = pos; return String { arena_id: (0x80000000u32 | (base as u32)), len: total as u32, cap: total as u32 };
}
@verify(checked) fn __vuro_u64_to_str(val: u64, radix: u64, upper: bool, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> Str effect(pure) {
    let base: u64 = meta[0]; if base +% 72u64 > slab.len { return Str { id: 0x80000000u32, offset: 0u32, len: 0u32 }; }
    let mut pos: u64 = base;
    if val == 0u64 { slab[pos] = 48u8; pos = pos +% 1u64; } else {
        let mut u: u64 = val;
        while u > 0u64 {
            let q: u64 = u / radix; let rem: u64 = u -% q *% radix; let mut ch: u8 = (48u64 +% rem) as u8;
            if rem >= 10u64 { if upper { ch = (55u64 +% rem) as u8; } else { ch = (87u64 +% rem) as u8; } }
            slab[pos] = ch; pos = pos +% 1u64; u = q;
        }
        let mut l: u64 = base; let mut r: u64 = pos -% 1u64;
        while l < r { let t: u8 = slab[l]; slab[l] = slab[r]; slab[r] = t; l = l +% 1u64; r = r -% 1u64; }
    }
    meta[0] = pos; return Str { id: (0x80000000u32 | (base as u32)), offset: 0u32, len: (pos -% base) as u32 };
}
@verify(checked) fn __vuro_i64_to_str(val: i64, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> Str effect(pure) {
    let base: u64 = meta[0]; if base +% 32u64 > slab.len { return Str { id: 0x80000000u32, offset: 0u32, len: 0u32 }; }
    let mut pos: u64 = base; let mut u: u64 = 0u64;
    if val < 0i64 { slab[pos] = 45u8; pos = pos +% 1u64; u = (0i64 -% val) as u64; } else { u = val as u64; }
    let start_d: u64 = pos;
    if u == 0u64 { slab[pos] = 48u8; pos = pos +% 1u64; } else {
        while u > 0u64 { let q: u64 = u / 10u64; slab[pos] = (48u64 +% (u -% q *% 10u64)) as u8; pos = pos +% 1u64; u = q; }
        let mut l: u64 = start_d; let mut r: u64 = pos -% 1u64;
        while l < r { let t: u8 = slab[l]; slab[l] = slab[r]; slab[r] = t; l = l +% 1u64; r = r -% 1u64; }
    }
    meta[0] = pos; return Str { id: (0x80000000u32 | (base as u32)), offset: 0u32, len: (pos -% base) as u32 };
}
@verify(checked) fn __vuro_string_new(slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> String effect(pure) { let _c: u64 = slab.len; return String { arena_id: (0x80000000u32 | (meta[0] as u32)), len: 0u32, cap: 0u32 }; }
@verify(checked) fn __vuro_string_with_capacity(cap: u32, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> String effect(pure) { let b: u64 = meta[0]; if b +% (cap as u64) <= slab.len { meta[0] = b +% (cap as u64); } return String { arena_id: (0x80000000u32 | (b as u32)), len: 0u32, cap: cap }; }
@verify(checked) fn __vuro_string_from_str(s: Str, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> String effect(pure) { return __vuro_str_concat(s, Str { id: 0x80000000u32, offset: 0u32, len: 0u32 }, slab, meta); }
@verify(checked) fn __vuro_string_clone(s: String, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> String effect(pure) { return __vuro_string_from_str(__vuro_string_as_str(s), slab, meta); }
@verify(checked) fn __vuro_string_push_str(s: inout String, rhs: Str, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> void effect(pure) { let n: String = __vuro_str_concat(__vuro_string_as_str(s), rhs, slab, meta); s.arena_id = n.arena_id; s.len = n.len; s.cap = n.cap; return; }
@verify(checked) fn __vuro_string_push_slice(s: inout String, bytes: Slice<u8>, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> void effect(pure) {
    let base: u64 = meta[0]; let total: u64 = (s.len as u64) +% bytes.len; if base +% total > slab.len { return; }
    let mut pos: u64 = base; let cur: Str = __vuro_string_as_str(s);
    for i in 0u64..(s.len as u64) { slab[pos] = __vuro_str_byte_at(cur, i as u32, slab); pos = pos +% 1u64; }
    for j in 0u64..bytes.len { slab[pos] = bytes[j]; pos = pos +% 1u64; }
    meta[0] = pos; s.arena_id = 0x80000000u32 | (base as u32); s.len = total as u32; s.cap = total as u32; return;
}
@verify(checked) fn __vuro_string_push_byte(s: inout String, b: u8, slab: inout MutSlice<u8>, meta: inout MutSlice<u64>) -> void effect(pure) {
    let base: u64 = meta[0]; let total: u64 = (s.len as u64) +% 1u64; if base +% total > slab.len { return; }
    let mut pos: u64 = base; let cur: Str = __vuro_string_as_str(s);
    for i in 0u64..(s.len as u64) { slab[pos] = __vuro_str_byte_at(cur, i as u32, slab); pos = pos +% 1u64; }
    slab[pos] = b; meta[0] = pos +% 1u64; s.arena_id = 0x80000000u32 | (base as u32); s.len = total as u32; s.cap = total as u32; return;
}
@verify(checked) fn __vuro_str_copy_to_buf(s: Str, dst: inout MutSlice<u8>, off: u64, slab: Slice<u8>) -> u64 effect(pure) {
    let v: Slice<u8> = __vuro_str_slice_view(s, slab); let mut n: u64 = v.len;
    if off +% n > dst.len { if off >= dst.len { return 0u64; } n = dst.len -% off; }
    for i in 0u64..n { dst[off +% i] = v[i]; } return n;
}
@verify(checked) fn __vuro_stdout_write_str(s: Str, slab: Slice<u8>) -> i64 effect(io) { return os::stdout_write(__vuro_str_slice_view(s, slab)); }
@verify(checked) fn __vuro_stderr_write_str(s: Str, slab: Slice<u8>) -> i64 effect(io) { return os::stderr_write(__vuro_str_slice_view(s, slab)); }

"#);
}

fn emit_async_state_machines(
    hir: &HirModule, machines: &[AsyncStateMachine],
    needs_arena: &BTreeSet<String>, needs_slab: &BTreeSet<String>, out: &mut String,
) -> Result<(), BridgeError> {
    for m in machines {
        let fname = &m.fn_name;
        let (state_ty, res_ty) = (format!("AsyncState_{fname}"), format!("AsyncStepResult_{fname}"));
        let ret_is_void = matches!(m.ret_ty, HirType::Prim(PrimType::Void));
        let val_ty_s = if ret_is_void { "u64".into() } else { rsn_type(&m.ret_ty, false) };
        let val_zero = if ret_is_void { "0u64".into() } else { rsn_zero_for_hir(hir, &m.ret_ty) };
        let eff = hir.find_fn(fname).map(|f| if f.effect == EffectKind::Io { "io" } else { "pure" }).unwrap_or("pure");

        let mut sfields = vec!["__state: u32".into(), "__wait_token: u32".into(), "__done: bool".into(), format!("__result: {val_ty_s}")];
        let mut frame_vars = BTreeSet::new();
        for f in &m.frame.fields { frame_vars.insert(f.name.clone()); sfields.push(format!("v_{}: {}", f.name, rsn_type(&f.ty, false))); }
        let _ = writeln!(out, "struct {state_ty} {{ {} }}\nstruct {res_ty} {{ tag: u32, wait_token: u32, value: {val_ty_s} }}", sfields.join(", "));

        let init_params: Vec<String> = m.params.iter().map(|p| format!("{}: {}", p.name, rsn_type(&p.ty, p.is_inout || p.is_mut))).collect();
        let mut inits = vec!["__state: 0u32".into(), "__wait_token: 0u32".into(), "__done: false".into(), format!("__result: {val_zero}")];
        for f in &m.frame.fields {
            inits.push(if f.is_param { format!("v_{}: {}", f.name, f.name) } else { format!("v_{}: {}", f.name, rsn_zero_for_hir(hir, &f.ty)) });
        }
        let _ = writeln!(out, "@verify(checked)\nfn {fname}_init({}) -> {state_ty} effect(pure) {{\n    return {state_ty} {{ {} }};\n}}\n", init_params.join(", "), inits.join(", "));

        let mut step_params = vec![format!("frame: inout {state_ty}"), "has_ready: bool".into(), "ready_val: i64".into()];
        let mut pass_hidden = Vec::new();
        if needs_arena.contains(fname) { step_params.push("__va: inout Arena".into()); pass_hidden.push("__va".to_string()); }
        if needs_slab.contains(fname) {
            step_params.push("__vuro_slab: inout MutSlice<u8>".into()); step_params.push("__vuro_meta: inout MutSlice<u64>".into());
            pass_hidden.push("__vuro_slab".to_string()); pass_hidden.push("__vuro_meta".to_string());
        }
        let _ = writeln!(out, "@verify(checked)\nfn {fname}_step({}) -> {res_ty} effect({eff}) {{", step_params.join(", "));
        let _ = writeln!(out, "    if frame.__state == 0xFFFFFFFFu32 {{ return {res_ty} {{ tag: 2u32, wait_token: 0u32, value: {val_zero} }}; }}");

        for block in &m.states {
            let _ = writeln!(out, "    if frame.__state == {}u32 {{", block.state_id);
            if block.state_id > 0 {
                let _ = writeln!(out, "        if !has_ready {{ return {res_ty} {{ tag: 0u32, wait_token: frame.__wait_token, value: {val_zero} }}; }}");
            }
            let mut st = EmitFnState {
                hir, fn_name: fname.clone(), arena_var: "__va", needs_arena, needs_slab,
                out: String::new(), indent: 2, local_tables: BTreeMap::new(), local_buffers: BTreeSet::new(),
                local_pools: BTreeMap::new(), async_frame_vars: frame_vars.clone(),
                async_step_ret: Some((res_ty.clone(), m.ret_ty.clone())), coerce_return_u64: false,
                tmp_id: block.state_id * 100,
            };
            st.emit_stmts(&block.stmts)?;
            match &block.transition {
                StateTransition::Suspend { await_expr, next_state, .. } => {
                    let wt = match await_expr { Some(ae) => format!("({}) as u32", st.emit_expr(ae)?), None => "0u32".into() };
                    out.push_str(&st.out);
                    let _ = writeln!(out, "        frame.__wait_token = {wt}; frame.__state = {next_state}u32;\n        return {res_ty} {{ tag: 0u32, wait_token: frame.__wait_token, value: {val_zero} }};");
                }
                StateTransition::Complete { ret_expr } => {
                    let rv = match ret_expr { Some(re) => st.emit_expr(re)?, None => val_zero.clone() };
                    out.push_str(&st.out);
                    let _ = writeln!(out, "        frame.__result = {rv}; frame.__done = true; frame.__state = 0xFFFFFFFFu32;\n        return {res_ty} {{ tag: 1u32, wait_token: 0u32, value: frame.__result }};");
                }
            }
            let _ = writeln!(out, "    }}");
        }
        let _ = writeln!(out, "    return {res_ty} {{ tag: 2u32, wait_token: 0u32, value: {val_zero} }};\n}}\n");

        let mut drv_params = init_params.clone();
        if needs_arena.contains(fname) { drv_params.push("__va: inout Arena".into()); }
        if needs_slab.contains(fname) { drv_params.push("__vuro_slab: inout MutSlice<u8>".into()); drv_params.push("__vuro_meta: inout MutSlice<u64>".into()); }
        let pnames: Vec<String> = m.params.iter().map(|p| p.name.clone()).collect();
        let mut sargs = vec!["__fr".into(), "__has".into(), "__rval".into()];
        sargs.extend(pass_hidden);
        let _ = writeln!(out, "@verify(checked)\nfn {fname}({}) -> {} effect({eff}) {{", drv_params.join(", "), rsn_type(&m.ret_ty, false));
        let _ = writeln!(out, "    let mut __fr: {state_ty} = {fname}_init({}); let mut __has: bool = false; let mut __rval: i64 = 0i64; let mut __steps: u32 = 0u32;", pnames.join(", "));
        let _ = writeln!(out, "    while __steps < 128u32 {{\n        let __sr: {res_ty} = {fname}_step({});", sargs.join(", "));
        if ret_is_void { let _ = writeln!(out, "        if __sr.tag == 1u32 || __sr.tag == 2u32 {{ return; }}"); }
        else { let _ = writeln!(out, "        if __sr.tag == 1u32 {{ return __sr.value; }}\n        if __sr.tag == 2u32 {{ return {val_zero}; }}"); }
        let _ = writeln!(out, "        __has = true; __rval = __sr.wait_token as i64; __steps = __steps +% 1u32;\n    }}");
        if ret_is_void { let _ = writeln!(out, "    return;\n}}\n"); } else { let _ = writeln!(out, "    return __fr.__result;\n}}\n"); }
    }
    Ok(())
}

pub fn emit_raisin_rsn(hir: &HirModule, mir: &RaisinMirModule, main_entry: Option<&str>) -> Result<String, BridgeError> {
    emit_raisin_rsn_with_options(hir, mir, &EmitOptions { main_entry: main_entry.map(|s| s.into()), hostcall_mode: HostcallMode::OsBuiltin })
}

pub fn emit_raisin_rsn_with_options(hir: &HirModule, mir: &RaisinMirModule, opts: &EmitOptions) -> Result<String, BridgeError> {
    let (needs_arena, needs_slab) = analyze_hidden_params(hir);
    let uses_strings = module_uses_string_runtime(hir, &needs_slab);
    let async_machines = if !hir.async_fns.is_empty() {
        lower_async_module(hir).map_err(|ds| BridgeError::FrontendDiag(ds.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>().join("; ")))?
    } else { Vec::new() };

    let mut out = String::with_capacity(8192);
    let _ = writeln!(out, "// SPDX-License-Identifier: Apache-2.0\n// Auto-lowered Zero-LLVM VuroHIR -> RaisinMIR (.rsn) by vuro_raisin_bridge (VUR-Z-012/013)\nmodule {};\n", sanitize_mod_name(&hir.name));
    for ro in &mir.rodata_utf8 { let _ = writeln!(out, "const __VURO_STR_{}: Slice<u8> = {};", ro.id, encode_rsn_byte_str(ro.text.as_bytes())); }
    if !mir.rodata_utf8.is_empty() { out.push('\n'); }

    let mut emitted_structs = BTreeSet::new();
    for st in &hir.structs {
        if st.is_recursive { continue; }
        let fs: Vec<String> = st.fields.iter().map(|f| format!("{}: {}", f.name, rsn_type(&f.ty, false))).collect();
        let _ = writeln!(out, "struct {} {{ {} }}", st.name, fs.join(", "));
        emitted_structs.insert(st.name.clone());
    }
    if uses_strings {
        if !emitted_structs.contains("Str") { let _ = writeln!(out, "struct Str {{ id: u32, offset: u32, len: u32 }}"); }
        if !emitted_structs.contains("String") { let _ = writeln!(out, "struct String {{ arena_id: u32, len: u32, cap: u32 }}"); }
    }
    for en in &hir.enums {
        if en.is_recursive { continue; }
        let vars: Vec<String> = en.variants.iter().map(|v| {
            if v.payload.is_empty() { v.name.clone() }
            else { format!("{}({})", v.name, v.payload.iter().map(|t| rsn_type(t, false)).collect::<Vec<_>>().join(", ")) }
        }).collect();
        let _ = writeln!(out, "enum {} {{ {} }}", en.name, vars.join(", "));
    }
    out.push_str("\n@verify(checked) fn __vuro_abs_i64(x: i64) -> i64 effect(pure) { if x < 0i64 { return 0i64 -% x; } return x; }\n\
@verify(checked) fn __vuro_min_i64(a: i64, b: i64) -> i64 effect(pure) { if a < b { return a; } return b; }\n\
@verify(checked) fn __vuro_max_i64(a: i64, b: i64) -> i64 effect(pure) { if a > b { return a; } return b; }\n\
@verify(checked) fn __vuro_clamp_i64(x: i64, lo: i64, hi: i64) -> i64 effect(pure) { if x < lo { return lo; } if x > hi { return hi; } return x; }\n\
@verify(checked) fn __vuro_abs_i32(x: i32) -> i32 effect(pure) { if x < 0i32 { return 0i32 -% x; } return x; }\n\
@verify(checked) fn __vuro_min_i32(a: i32, b: i32) -> i32 effect(pure) { if a < b { return a; } return b; }\n\
@verify(checked) fn __vuro_max_i32(a: i32, b: i32) -> i32 effect(pure) { if a > b { return a; } return b; }\n\
@verify(checked) fn __vuro_clamp_i32(x: i32, lo: i32, hi: i32) -> i32 effect(pure) { if x < lo { return lo; } if x > hi { return hi; } return x; }\n\
@verify(checked) fn __vuro_abs_f32(x: f32) -> f32 effect(pure) { if x < 0.0f32 { return 0.0f32 - x; } return x; }\n\
@verify(checked) fn __vuro_min_f32(a: f32, b: f32) -> f32 effect(pure) { if a < b { return a; } return b; }\n\
@verify(checked) fn __vuro_max_f32(a: f32, b: f32) -> f32 effect(pure) { if a > b { return a; } return b; }\n\
@verify(checked) fn __vuro_clamp_f32(x: f32, lo: f32, hi: f32) -> f32 effect(pure) { if x < lo { return lo; } if x > hi { return hi; } return x; }\n\n");

    if uses_strings { emit_utf8_str_runtime(mir, &mut out); }
    emit_extern_hostcalls(hir, opts.hostcall_mode, &mut out)?;

    for f in &hir.functions {
        if !hir.async_fns.contains(&f.name) {
            emit_fn(hir, f, &needs_arena, &needs_slab, uses_strings, &mut out)?;
        }
    }
    if !async_machines.is_empty() {
        emit_async_state_machines(hir, &async_machines, &needs_arena, &needs_slab, &mut out)?;
    }

    if hir.find_fn("main").is_none() {
        if let Some(ref entry) = opts.main_entry {
            let eff = hir.find_fn(entry).map(|f| if f.effect == EffectKind::Io { "io" } else { "pure" }).unwrap_or("pure");
            let (e_arena, e_slab) = (needs_arena.contains(entry), needs_slab.contains(entry));
            let ret_void = hir.find_fn(entry).map(|f| matches!(f.ret, HirType::Prim(PrimType::Void))).unwrap_or(false);
            let _ = writeln!(out, "@verify(checked)\nfn main() -> u64 effect({eff}) {{");
            let mut cargs = Vec::new();
            if e_arena { cargs.push("__app_arena"); }
            if e_slab { cargs.push("__vuro_slab"); cargs.push("__vuro_meta"); }
            if e_slab {
                let _ = writeln!(out, "    arena __str_arena(65536u64) {{\n        let mut __vuro_slab: MutSlice<u8> = __str_arena.alloc_slice::<u8>(32768u64);\n        let mut __vuro_meta: MutSlice<u64> = __str_arena.alloc_slice::<u64>(4u64);\n        __vuro_meta[0] = 0u64;");
            }
            if e_arena { let _ = writeln!(out, "        arena __app_arena(262144u64) {{"); }
            if ret_void {
                let _ = writeln!(out, "            {entry}({});", cargs.join(", "));
                if e_arena { let _ = writeln!(out, "            __app_arena.reset();"); }
                let _ = writeln!(out, "            return 0u64;");
            } else {
                let _ = writeln!(out, "            let __r = {entry}({});", cargs.join(", "));
                if e_arena { let _ = writeln!(out, "            __app_arena.reset();"); }
                let _ = writeln!(out, "            return __r as u64;");
            }
            if e_arena { let _ = writeln!(out, "        }}"); }
            if e_slab { let _ = writeln!(out, "    }}"); }
            if e_arena || e_slab { let _ = writeln!(out, "    return 0u64;"); }
            let _ = writeln!(out, "}}");
        } else if has_mobile_app_hooks(hir) {
            emit_mobile_app_main(hir, opts.hostcall_mode, uses_strings, &needs_arena, &needs_slab, &mut out);
        }
    }
    Ok(out)
}

fn emit_fn(
    hir: &HirModule, f: &HirFn, needs_arena: &BTreeSet<String>, needs_slab: &BTreeSet<String>,
    module_uses_strings: bool, out: &mut String,
) -> Result<(), BridgeError> {
    let eff = if f.effect == EffectKind::Io { "io" } else { "pure" };
    let is_user_main = f.name == "main";
    let (fn_arena, fn_slab) = (needs_arena.contains(&f.name), needs_slab.contains(&f.name));
    let mut params: Vec<String> = f.params.iter().map(|p| {
        let ms = p.is_inout || p.is_mut; let ty_s = rsn_type(&p.ty, ms);
        if p.is_inout || (ms && matches!(p.ty, HirType::Buffer | HirType::Slice(_) | HirType::SharedSlice(_))) {
            format!("{}: inout {ty_s}", p.name)
        } else { format!("{}: {ty_s}", p.name) }
    }).collect();
    if !is_user_main {
        if fn_arena { params.push("__va: inout Arena".into()); }
        if fn_slab { params.push("__vuro_slab: inout MutSlice<u8>".into()); params.push("__vuro_meta: inout MutSlice<u64>".into()); }
    }
    let ret_s = if is_user_main { "u64".into() } else { rsn_type(&f.ret, false) };
    let _ = writeln!(out, "@verify(checked)\nfn {}({}) -> {ret_s} effect({eff}) {{", f.name, params.join(", "));
    let open_str = is_user_main && (fn_slab || module_uses_strings);
    let open_app = is_user_main && fn_arena;
    let extra_ind = usize::from(open_str) + usize::from(open_app);
    let mut st = EmitFnState {
        hir, fn_name: f.name.clone(), arena_var: if open_app { "__app_arena" } else { "__va" },
        needs_arena, needs_slab, out: String::new(), indent: 1 + extra_ind,
        local_tables: BTreeMap::new(), local_buffers: BTreeSet::new(), local_pools: BTreeMap::new(),
        async_frame_vars: BTreeSet::new(), async_step_ret: None,
        coerce_return_u64: is_user_main && !matches!(f.ret, HirType::Prim(PrimType::U64)), tmp_id: 0,
    };
    st.emit_stmts(&f.body)?;
    if open_str {
        let _ = writeln!(out, "    arena __str_arena(65536u64) {{\n        let mut __vuro_slab: MutSlice<u8> = __str_arena.alloc_slice::<u8>(32768u64);\n        let mut __vuro_meta: MutSlice<u64> = __str_arena.alloc_slice::<u64>(4u64);\n        __vuro_meta[0] = 0u64;");
    }
    if open_app { let _ = writeln!(out, "        arena __app_arena(262144u64) {{"); }
    out.push_str(&st.out);
    if open_app { let _ = writeln!(out, "            __app_arena.reset();\n        }}"); }
    if open_str { let _ = writeln!(out, "    }}"); }
    if open_str || open_app { let _ = writeln!(out, "    return 0u64;"); }
    let _ = writeln!(out, "}}\n");
    Ok(())
}
