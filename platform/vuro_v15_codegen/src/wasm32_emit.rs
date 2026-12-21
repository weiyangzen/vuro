// SPDX-License-Identifier: Apache-2.0
//! Tier C1: Genuinely Zero-LLVM Pure-Rust WebAssembly (`Wasm32` MVP) Binary Emitter.
//!
//! Lowers unified `Vuro v1.5` HIR directly to a dead-stripped, standard `\0asm\x01\x00\x00\x00`
//! binary with linear memory, bump allocator (`vuro_alloc`/`vuro_reset`), Auto-SoA columnar
//! `Table<T>` buffers, generational `Pool<T>` UAF traps, flat ADTs, lifted closures, and
//! `CheckReport`-driven bounds/divisor check elision.

use std::collections::{HashMap, HashSet};
use linear_contract_checker::CheckReport;
use vuro_v15_unified::{
    BinOp, HirExpr, HirExprKind, HirExternFn, HirFn, HirMatchArm, HirModule, HirPattern, HirStmt,
    HirType, MathOp, PrimType, ReduceOp, Span, UnaryOp,
};
use crate::layout::{
    hir_to_wasm_valtype, is_aggregate_type, is_container_type, is_scalar_type, CodegenStats,
    LayoutTable, ProofIndex, WasmValType,
};
use crate::wasm_math::{build_helper_body, collect_needed_helpers, MathHelper};

const HEAP_BASE: i32 = 4096; // [0..2048] reserved for 512 LIFO vuro_mark/vuro_rewind frames
const HDR_BUF_BYTES: i32 = 12;   // [data_ptr, len, cap]
const HDR_SLICE_BYTES: i32 = 8;  // [data_ptr, len]
const HDR_POOL_BYTES: i32 = 32;  // [val, gen, alive, free, slots_len, cap, free_len, alive_count]

#[derive(Debug, Clone)]
pub struct WasmEmitOptions { pub initial_memory_pages: u32, pub export_filter: Option<Vec<String>> }
impl Default for WasmEmitOptions {
    fn default() -> Self { Self { initial_memory_pages: 16, export_filter: None } }
}

#[derive(Debug, Clone)]
pub struct WasmArtifact { pub bytes: Vec<u8>, pub exported_fns: Vec<String>, pub stats: CodegenStats }

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FuncSig { params: Vec<WasmValType>, results: Vec<WasmValType> }

#[derive(Clone)]
struct LocalBind { idx: u32, ty: HirType, is_scalar_inout: bool }

#[derive(Clone, Copy)]
struct RtFns { alloc: u32, alloc_zero: u32, reset: u32, mark: u32, rewind: u32, memcpy: u32, buf_wrap: u32, slice_wrap: u32 }

/// Emit a valid, dead-stripped WebAssembly 1.0 binary directly from `HirModule`.
pub fn emit_wasm32(
    module: &HirModule,
    report: Option<&CheckReport>,
    opts: &WasmEmitOptions,
) -> Result<WasmArtifact, String> {
    let layouts = LayoutTable::build(module);
    let proof = ProofIndex::from_report(report);
    let (reach_fns, reach_externs, exported_names) = compute_reachable(module, opts);

    let (mut sigs, mut sig_map) = (Vec::new(), HashMap::new());
    let mut intern_sig = |params: Vec<WasmValType>, results: Vec<WasmValType>| -> u32 {
        let s = FuncSig { params, results };
        if let Some(&id) = sig_map.get(&s) { return id; }
        let id = sigs.len() as u32;
        sigs.push(s.clone()); sig_map.insert(s, id); id
    };

    let (mut fn_indices, mut import_sigs) = (HashMap::new(), Vec::new());
    for ex in &reach_externs {
        let idx = import_sigs.len() as u32;
        let tid = intern_sig(fn_wasm_params(&ex.params), hir_to_wasm_valtype(&ex.ret).into_iter().collect());
        fn_indices.insert(ex.name.clone(), idx);
        import_sigs.push((ex, tid));
    }

    let b = import_sigs.len() as u32;
    let rt = RtFns { alloc: b, alloc_zero: b + 1, reset: b + 2, mark: b + 3, rewind: b + 4, memcpy: b + 5, buf_wrap: b + 6, slice_wrap: b + 7 };
    let i32t = WasmValType::I32;
    let mut def_type_ids = vec![
        intern_sig(vec![i32t], vec![i32t]),             // vuro_alloc (16B aligned)
        intern_sig(vec![i32t], vec![i32t]),             // vuro_alloc_zero (memory.fill)
        intern_sig(vec![], vec![]),                     // vuro_reset
        intern_sig(vec![], vec![i32t]),                 // vuro_mark
        intern_sig(vec![], vec![]),                     // vuro_rewind
        intern_sig(vec![i32t, i32t, i32t], vec![]),     // vuro_memcpy (memory.copy)
        intern_sig(vec![i32t, i32t], vec![i32t]),       // vuro_buf_wrap
        intern_sig(vec![i32t, i32t], vec![i32t]),       // vuro_slice_wrap
    ];
    let needed_math = collect_needed_helpers(&reach_fns);
    let mut math_indices: HashMap<MathHelper, u32> = HashMap::new();
    for (i, &mh) in needed_math.iter().enumerate() {
        let idx = b + 8 + i as u32;
        math_indices.insert(mh, idx);
        let (ps, rs) = mh.sig();
        def_type_ids.push(intern_sig(ps, rs));
    }
    let user_base = b + 8 + needed_math.len() as u32;
    for (i, f) in reach_fns.iter().enumerate() {
        fn_indices.insert(f.name.clone(), user_base + i as u32);
        def_type_ids.push(intern_sig(fn_wasm_params(&f.params), hir_to_wasm_valtype(&f.ret).into_iter().collect()));
    }

    let mut bodies = vec![
        build_rt_alloc(), build_rt_alloc_zero(rt.alloc), build_rt_reset(),
        build_rt_mark(), build_rt_rewind(),
        build_rt_memcpy(), build_rt_buf_wrap(rt.alloc), build_rt_slice_wrap(rt.alloc),
    ];
    for &mh in &needed_math {
        bodies.push(build_helper_body(mh, math_indices.get(&MathHelper::SinF32).copied(), math_indices.get(&MathHelper::SinF64).copied()));
    }
    let mut stats = CodegenStats {
        emitted_functions: reach_fns.len(),
        stripped_functions: module.functions.len().saturating_sub(reach_fns.len()),
        ..CodegenStats::default()
    };
    for f in &reach_fns {
        bodies.push(FnCompiler::new(module, &layouts, &proof, &fn_indices, &math_indices, rt, f, &mut stats).compile(f)?);
    }

    let mut out = Vec::with_capacity(2048);
    out.extend_from_slice(b"\0asm\x01\x00\x00\x00");
    let mut sec = Vec::new();

    // Section 1: Type
    push_uleb(&mut sec, sigs.len() as u32);
    for s in &sigs {
        sec.push(0x60);
        push_uleb(&mut sec, s.params.len() as u32); for p in &s.params { sec.push(p.byte()); }
        push_uleb(&mut sec, s.results.len() as u32); for r in &s.results { sec.push(r.byte()); }
    }
    push_section(&mut out, 1, &sec);

    // Section 2: Import
    if !import_sigs.is_empty() {
        sec.clear(); push_uleb(&mut sec, import_sigs.len() as u32);
        for (ex, tid) in &import_sigs { push_str(&mut sec, "env"); push_str(&mut sec, &ex.name); sec.push(0x00); push_uleb(&mut sec, *tid); }
        push_section(&mut out, 2, &sec);
    }

    // Section 3: Function
    sec.clear(); push_uleb(&mut sec, def_type_ids.len() as u32);
    for &tid in &def_type_ids { push_uleb(&mut sec, tid); }
    push_section(&mut out, 3, &sec);

    // Section 5: Memory
    sec.clear(); push_uleb(&mut sec, 1); sec.push(0x00); push_uleb(&mut sec, opts.initial_memory_pages.max(1));
    push_section(&mut out, 5, &sec);

    // Section 6: Globals ($heap_ptr = HEAP_BASE, $mark_sp = 0)
    sec.clear(); push_uleb(&mut sec, 2);
    sec.extend_from_slice(&[i32t.byte(), 0x01, 0x41]); push_sleb32(&mut sec, HEAP_BASE); sec.push(0x0B);
    sec.extend_from_slice(&[i32t.byte(), 0x01, 0x41, 0x00, 0x0B]);
    push_section(&mut out, 6, &sec);

    // Section 7: Export
    let mut exports: Vec<(&str, u8, u32)> = vec![
        ("memory", 0x02, 0), ("vuro_alloc", 0x00, rt.alloc), ("vuro_reset", 0x00, rt.reset),
        ("vuro_mark", 0x00, rt.mark), ("vuro_rewind", 0x00, rt.rewind),
        ("vuro_buf_wrap", 0x00, rt.buf_wrap), ("vuro_slice_wrap", 0x00, rt.slice_wrap),
    ];
    for name in &exported_names { if let Some(&idx) = fn_indices.get(name) { exports.push((name.as_str(), 0x00, idx)); } }
    sec.clear(); push_uleb(&mut sec, exports.len() as u32);
    for (n, k, idx) in exports { push_str(&mut sec, n); sec.push(k); push_uleb(&mut sec, idx); }
    push_section(&mut out, 7, &sec);

    // Section 10: Code
    sec.clear(); push_uleb(&mut sec, bodies.len() as u32);
    for body in &bodies { push_uleb(&mut sec, body.len() as u32); sec.extend_from_slice(body); }
    push_section(&mut out, 10, &sec);

    Ok(WasmArtifact { bytes: out, exported_fns: exported_names, stats })
}

fn fn_wasm_params(params: &[vuro_v15_unified::HirParam]) -> Vec<WasmValType> {
    params.iter().filter_map(|p| {
        if p.is_inout && is_scalar_type(&p.ty) { Some(WasmValType::I32) } else { hir_to_wasm_valtype(&p.ty) }
    }).collect()
}

fn compute_reachable<'a>(module: &'a HirModule, opts: &WasmEmitOptions) -> (Vec<&'a HirFn>, Vec<&'a HirExternFn>, Vec<String>) {
    let fn_map: HashMap<&str, &'a HirFn> = module.functions.iter().map(|f| (f.name.as_str(), f)).collect();
    let roots: Vec<String> = match &opts.export_filter {
        Some(list) => list.iter().filter(|n| fn_map.contains_key(n.as_str())).cloned().collect(),
        None => module.functions.iter().filter(|f| !f.attrs.is_lifted_closure).map(|f| f.name.clone()).collect(),
    };
    let (mut vis_f, mut vis_e, mut stack) = (HashSet::new(), HashSet::new(), roots.clone());
    while let Some(name) = stack.pop() {
        if !vis_f.insert(name.clone()) { continue; }
        let Some(f) = fn_map.get(name.as_str()) else { continue };
        let mut callees = Vec::new();
        for p in &f.preconditions { collect_callees_expr(p, &mut callees); }
        collect_callees_stmts(&f.body, &mut callees);
        for (c, ext) in callees {
            if ext { vis_e.insert(c); } else if fn_map.contains_key(c.as_str()) && !vis_f.contains(&c) { stack.push(c); }
        }
    }
    (
        module.functions.iter().filter(|f| vis_f.contains(&f.name)).collect(),
        module.externs.iter().filter(|e| vis_e.contains(&e.name)).collect(),
        roots,
    )
}

fn collect_callees_stmts(stmts: &[HirStmt], out: &mut Vec<(String, bool)>) {
    for s in stmts {
        match s {
            HirStmt::Let { value, .. } | HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
            | HirStmt::Pre { cond: value, .. } | HirStmt::ExprStmt { expr: value, .. }
            | HirStmt::Return { value: Some(value), .. } | HirStmt::AwaitSlot { expr: Some(value), .. } => collect_callees_expr(value, out),
            HirStmt::IndexSet { index, value, .. } | HirStmt::TableColSet { index, value, .. }
            | HirStmt::TableRowSet { index, value, .. } => { collect_callees_expr(index, out); collect_callees_expr(value, out); }
            HirStmt::If { cond, then_body, else_body, .. } => { collect_callees_expr(cond, out); collect_callees_stmts(then_body, out); collect_callees_stmts(else_body, out); }
            HirStmt::ForRange { start, end, body, .. } => { collect_callees_expr(start, out); collect_callees_expr(end, out); collect_callees_stmts(body, out); }
            HirStmt::While { cond, body, .. } => { collect_callees_expr(cond, out); collect_callees_stmts(body, out); }
            HirStmt::Match { scrutinee, arms, .. } => { collect_callees_expr(scrutinee, out); for a in arms { collect_callees_stmts(&a.body, out); if let Some(v) = &a.value { collect_callees_expr(v, out); } } }
            HirStmt::Lease { body, .. } => collect_callees_stmts(body, out),
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
        }
    }
}

fn collect_callees_expr(expr: &HirExpr, out: &mut Vec<(String, bool)>) {
    match &expr.kind {
        HirExprKind::Call { callee, is_extern, .. } => out.push((callee.clone(), *is_extern)),
        HirExprKind::HigherOrderMap { lifted_fn, .. } | HirExprKind::HigherOrderFilter { lifted_fn, .. }
        | HirExprKind::HigherOrderReduce { lifted_fn, .. } => out.push((lifted_fn.clone(), false)),
        HirExprKind::MatchExpr { arms, .. } => for a in arms { collect_callees_stmts(&a.body, out); },
        HirExprKind::BlockExpr { stmts, .. } => collect_callees_stmts(stmts, out),
        _ => {}
    }
    expr.for_each_child(&mut |c| collect_callees_expr(c, out));
}

// --- Low-level LEB128 & Runtime Helper Builders ---

fn push_uleb(buf: &mut Vec<u8>, mut v: u32) {
    loop { let mut b = (v & 0x7F) as u8; v >>= 7; if v != 0 { b |= 0x80; } buf.push(b); if v == 0 { break; } }
}
fn push_sleb32(buf: &mut Vec<u8>, mut v: i32) {
    loop { let b = (v & 0x7F) as u8; v >>= 7; let d = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0); buf.push(if d { b } else { b | 0x80 }); if d { break; } }
}
fn push_sleb64(buf: &mut Vec<u8>, mut v: i64) {
    loop { let b = (v & 0x7F) as u8; v >>= 7; let d = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0); buf.push(if d { b } else { b | 0x80 }); if d { break; } }
}
fn push_str(buf: &mut Vec<u8>, s: &str) { push_uleb(buf, s.len() as u32); buf.extend_from_slice(s.as_bytes()); }
fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) { out.push(id); push_uleb(out, payload.len() as u32); out.extend_from_slice(payload); }

fn finish_body(extra_locals: &[WasmValType], code: &[u8]) -> Vec<u8> {
    let mut groups: Vec<(u32, WasmValType)> = Vec::new();
    for &vt in extra_locals {
        if let Some(last) = groups.last_mut().filter(|(_, t)| *t == vt) { last.0 += 1; } else { groups.push((1, vt)); }
    }
    let mut out = Vec::with_capacity(code.len() + 16);
    push_uleb(&mut out, groups.len() as u32);
    for (cnt, vt) in groups { push_uleb(&mut out, cnt); out.push(vt.byte()); }
    out.extend_from_slice(code); out.push(0x0B); out
}

fn build_rt_alloc() -> Vec<u8> {
    let mut c = Vec::new();
    // 16-byte alignment for SIMD128 v128.load/store safety: ($heap_ptr + 15) & -16
    c.extend_from_slice(&[0x23, 0x00, 0x41, 0x0F, 0x6A, 0x41, 0x70, 0x71, 0x22, 0x01]);
    c.extend_from_slice(&[0x20, 0x00, 0x41, 0x00, 0x4A, 0x04, 0x7F, 0x20, 0x00, 0x05, 0x41, 0x00, 0x0B, 0x6A, 0x21, 0x02]);
    c.extend_from_slice(&[0x3F, 0x00, 0x41, 0x10, 0x74, 0x21, 0x03]);
    c.extend_from_slice(&[0x20, 0x02, 0x20, 0x03, 0x4B, 0x04, 0x40, 0x20, 0x02, 0x20, 0x03, 0x6B, 0x41]);
    push_sleb32(&mut c, 65535);
    c.extend_from_slice(&[0x6A, 0x41, 0x10, 0x76, 0x40, 0x00, 0x41, 0x7F, 0x46, 0x04, 0x40, 0x00, 0x0B, 0x0B]);
    c.extend_from_slice(&[0x20, 0x02, 0x24, 0x00, 0x20, 0x01]);
    finish_body(&[WasmValType::I32; 3], &c)
}

fn build_rt_alloc_zero(alloc_fn: u32) -> Vec<u8> {
    let mut c = vec![0x20, 0x00, 0x10]; push_uleb(&mut c, alloc_fn);
    // memory.fill(ptr, 0, max(size, 0))
    c.extend_from_slice(&[0x22, 0x01, 0x41, 0x00, 0x20, 0x00, 0x41, 0x00, 0x4A, 0x04, 0x7F, 0x20, 0x00, 0x05, 0x41, 0x00, 0x0B, 0xFC, 0x0B, 0x00, 0x20, 0x01]);
    finish_body(&[WasmValType::I32], &c)
}

fn build_rt_reset() -> Vec<u8> {
    let mut c = vec![0x41]; push_sleb32(&mut c, HEAP_BASE); c.extend_from_slice(&[0x24, 0x00, 0x41, 0x00, 0x24, 0x01]);
    finish_body(&[], &c)
}

fn build_rt_mark() -> Vec<u8> {
    let mut c = Vec::new();
    c.extend_from_slice(&[0x23, 0x01, 0x41]); push_sleb32(&mut c, 512);
    c.extend_from_slice(&[0x4F, 0x04, 0x40, 0x00, 0x0B]);
    c.extend_from_slice(&[0x23, 0x01, 0x41, 0x02, 0x74, 0x23, 0x00, 0x36, 0x02, 0x00]);
    c.extend_from_slice(&[0x23, 0x01, 0x41, 0x01, 0x6A, 0x24, 0x01, 0x23, 0x00]);
    finish_body(&[], &c)
}

fn build_rt_rewind() -> Vec<u8> {
    let c = [
        0x23, 0x01, 0x45, 0x04, 0x40, 0x00, 0x0B,
        0x23, 0x01, 0x41, 0x01, 0x6B, 0x24, 0x01,
        0x23, 0x01, 0x41, 0x02, 0x74, 0x28, 0x02, 0x00, 0x24, 0x00,
    ];
    finish_body(&[], &c)
}

fn build_rt_memcpy() -> Vec<u8> {
    let c = [0x20, 0x00, 0x20, 0x01, 0x20, 0x02, 0xFC, 0x0A, 0x00, 0x00];
    finish_body(&[], &c)
}

fn build_rt_buf_wrap(alloc_fn: u32) -> Vec<u8> {
    let mut c = vec![0x41, HDR_BUF_BYTES as u8, 0x10]; push_uleb(&mut c, alloc_fn);
    c.extend_from_slice(&[0x22, 0x02, 0x20, 0x00, 0x36, 0x02, 0x00, 0x20, 0x02, 0x20, 0x01, 0x36, 0x02, 0x04, 0x20, 0x02, 0x20, 0x01, 0x36, 0x02, 0x08, 0x20, 0x02]);
    finish_body(&[WasmValType::I32], &c)
}

fn build_rt_slice_wrap(alloc_fn: u32) -> Vec<u8> {
    let mut c = vec![0x41, HDR_SLICE_BYTES as u8, 0x10]; push_uleb(&mut c, alloc_fn);
    c.extend_from_slice(&[0x22, 0x02, 0x20, 0x00, 0x36, 0x02, 0x00, 0x20, 0x02, 0x20, 0x01, 0x36, 0x02, 0x04, 0x20, 0x02]);
    finish_body(&[WasmValType::I32], &c)
}

// --- Per-Function HIR -> Wasm32 Compiler ---

struct FnCompiler<'a> {
    module: &'a HirModule, layouts: &'a LayoutTable, proof: &'a ProofIndex,
    fn_indices: &'a HashMap<String, u32>, math_indices: &'a HashMap<MathHelper, u32>, rt: RtFns, fn_name: String, ret_ty: HirType,
    param_count: u32, extra_locals: Vec<WasmValType>, scopes: Vec<HashMap<String, LocalBind>>,
    hoisted_slices: HashMap<String, (u32, u32)>,
    code: Vec<u8>, stats: &'a mut CodegenStats,
}

impl<'a> FnCompiler<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        module: &'a HirModule, layouts: &'a LayoutTable, proof: &'a ProofIndex,
        fn_indices: &'a HashMap<String, u32>, math_indices: &'a HashMap<MathHelper, u32>, rt: RtFns, f: &HirFn, stats: &'a mut CodegenStats,
    ) -> Self {
        let (mut pscope, mut pidx) = (HashMap::new(), 0u32);
        for p in &f.params {
            if p.is_inout && is_scalar_type(&p.ty) {
                pscope.insert(p.name.clone(), LocalBind { idx: pidx, ty: p.ty.clone(), is_scalar_inout: true }); pidx += 1;
            } else if hir_to_wasm_valtype(&p.ty).is_some() {
                pscope.insert(p.name.clone(), LocalBind { idx: pidx, ty: p.ty.clone(), is_scalar_inout: false }); pidx += 1;
            }
        }
        Self { module, layouts, proof, fn_indices, math_indices, rt, fn_name: f.name.clone(), ret_ty: f.ret.clone(), param_count: pidx, extra_locals: Vec::new(), scopes: vec![pscope], hoisted_slices: HashMap::new(), code: Vec::new(), stats }
    }

    fn alloc_local(&mut self, vt: WasmValType) -> u32 { let i = self.param_count + self.extra_locals.len() as u32; self.extra_locals.push(vt); i }
    fn i32_loc(&mut self) -> u32 { self.alloc_local(WasmValType::I32) }
    fn lookup(&self, n: &str) -> Result<LocalBind, String> {
        self.scopes.iter().rev().find_map(|s| s.get(n).cloned()).ok_or_else(|| format!("wasm32: unbound `{n}` in `{}`", self.fn_name))
    }
    fn push_scope(&mut self) { self.scopes.push(HashMap::new()); }
    fn pop_scope(&mut self) { self.scopes.pop(); }
    fn def_var(&mut self, n: String, b: LocalBind) { if let Some(t) = self.scopes.last_mut() { t.insert(n, b); } }

    fn op(&mut self, b: u8) { self.code.push(b); }
    fn i32_const(&mut self, v: i32) { self.op(0x41); push_sleb32(&mut self.code, v); }
    fn i64_const(&mut self, v: i64) { self.op(0x42); push_sleb64(&mut self.code, v); }
    fn f32_const(&mut self, v: f32) { self.op(0x43); self.code.extend_from_slice(&v.to_le_bytes()); }
    fn f64_const(&mut self, v: f64) { self.op(0x44); self.code.extend_from_slice(&v.to_le_bytes()); }
    fn lget(&mut self, i: u32) { self.op(0x20); push_uleb(&mut self.code, i); }
    fn lset(&mut self, i: u32) { self.op(0x21); push_uleb(&mut self.code, i); }
    fn ltee(&mut self, i: u32) { self.op(0x22); push_uleb(&mut self.code, i); }
    fn call_fn(&mut self, i: u32) { self.op(0x10); push_uleb(&mut self.code, i); }
    fn br(&mut self, d: u32) { self.op(0x0C); push_uleb(&mut self.code, d); }
    fn br_if(&mut self, d: u32) { self.op(0x0D); push_uleb(&mut self.code, d); }
    fn mem(&mut self, opc: u8, al: u32, off: u32) { self.op(opc); push_uleb(&mut self.code, al); push_uleb(&mut self.code, off); }
    fn trap_if(&mut self) { self.code.extend_from_slice(&[0x04, 0x40, 0x00, 0x0B]); }
    fn ld32(&mut self, ptr: u32, off: u32) { self.lget(ptr); self.mem(0x28, 2, off); }
    fn st32(&mut self, ptr: u32, off: u32, val: u32) { self.lget(ptr); self.lget(val); self.mem(0x36, 2, off); }
    fn alloc_const(&mut self, sz: i32) { self.i32_const(sz); self.call_fn(self.rt.alloc); }
    fn memcpy_const(&mut self, dst: u32, src: u32, len: i32) { self.lget(dst); self.lget(src); self.i32_const(len); self.call_fn(self.rt.memcpy); }

    /// Compute `*(base_hdr + ptr_off) + idx_loc * stride` into a fresh `i32` local.
    fn elem_addr_from_hdr(&mut self, base_hdr: u32, ptr_off: u32, idx_loc: u32, stride: i32) -> u32 {
        let addr = self.i32_loc();
        self.ld32(base_hdr, ptr_off); self.lget(idx_loc);
        if stride != 1 { self.i32_const(stride); self.op(0x6C); }
        self.op(0x6A); self.lset(addr); addr
    }

    /// Compute `data_ptr + idx_loc * stride` into a fresh `i32` local.
    fn elem_addr(&mut self, data_ptr: u32, idx_loc: u32, stride: i32) -> u32 {
        let addr = self.i32_loc();
        self.lget(data_ptr); self.lget(idx_loc);
        if stride != 1 { self.i32_const(stride); self.op(0x6C); }
        self.op(0x6A); self.lset(addr); addr
    }

    /// Emit `for i = start..len { body(i) }` loop.
    fn emit_u32_loop(&mut self, start: i32, len: u32, body: impl FnOnce(&mut Self, u32) -> Result<(), String>) -> Result<(), String> {
        let i = self.i32_loc();
        self.i32_const(start); self.lset(i);
        self.code.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
        self.lget(i); self.lget(len); self.op(0x4F); self.br_if(1);
        body(self, i)?;
        self.lget(i); self.i32_const(1); self.op(0x6A); self.lset(i);
        self.br(0); self.op(0x0B); self.op(0x0B);
        Ok(())
    }

    fn container_hdr_size(&self, ty: &HirType) -> i32 {
        match ty {
            HirType::Buffer => HDR_BUF_BYTES,
            HirType::Slice(_) | HirType::SharedSlice(_) => HDR_SLICE_BYTES,
            HirType::Pool(_) => HDR_POOL_BYTES,
            HirType::Table(sn) => 8 + 4 * self.module.soa_layout(sn).map(|l| l.columns.len()).unwrap_or(0) as i32,
            _ => 4,
        }
    }

    fn compile(&mut self, f: &HirFn) -> Result<Vec<u8>, String> {
        for p in &f.params {
            if !p.is_inout && p.is_mut {
                let b = self.lookup(&p.name)?;
                if is_aggregate_type(&p.ty) {
                    let sz = self.layouts.type_size(&p.ty) as i32;
                    let fr = self.i32_loc(); self.alloc_const(sz); self.lset(fr);
                    self.memcpy_const(fr, b.idx, sz); self.lget(fr); self.lset(b.idx);
                } else if matches!(p.ty, HirType::Buffer) {
                    self.clone_buffer(b.idx);
                } else if let HirType::Slice(el) = &p.ty {
                    self.clone_slice(b.idx, el);
                }
            }
        }
        for pre in &f.preconditions { self.emit_expr(pre)?; self.op(0x45); self.trap_if(); }
        self.emit_stmts(&f.body)?;
        if hir_to_wasm_valtype(&self.ret_ty).is_some() { self.op(0x00); }
        Ok(finish_body(&self.extra_locals, &self.code))
    }

    fn clone_buffer(&mut self, hdr: u32) {
        let (len, cap, nd, nh) = (self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc());
        self.ld32(hdr, 4); self.lset(len); self.ld32(hdr, 8); self.lset(cap);
        self.lget(cap); self.call_fn(self.rt.alloc); self.lset(nd);
        self.lget(nd); self.ld32(hdr, 0); self.lget(len); self.call_fn(self.rt.memcpy);
        self.alloc_const(HDR_BUF_BYTES); self.lset(nh);
        self.st32(nh, 0, nd); self.st32(nh, 4, len); self.st32(nh, 8, cap);
        self.lget(nh); self.lset(hdr);
    }

    fn clone_slice(&mut self, hdr: u32, el: &HirType) {
        let esz = self.layouts.type_size(el) as i32;
        let (len, bytes, nd, nh) = (self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc());
        self.ld32(hdr, 4); self.ltee(len); self.i32_const(esz); self.op(0x6C); self.ltee(bytes);
        self.call_fn(self.rt.alloc); self.lset(nd);
        self.lget(nd); self.ld32(hdr, 0); self.lget(bytes); self.call_fn(self.rt.memcpy);
        self.alloc_const(HDR_SLICE_BYTES); self.lset(nh);
        self.st32(nh, 0, nd); self.st32(nh, 4, len); self.lget(nh); self.lset(hdr);
    }

    fn emit_stmts(&mut self, stmts: &[HirStmt]) -> Result<(), String> { for s in stmts { self.emit_stmt(s)?; } Ok(()) }

    fn emit_stmt(&mut self, stmt: &HirStmt) -> Result<(), String> {
        match stmt {
            HirStmt::Let { name, ty, value, .. } => {
                self.emit_expr(value)?;
                if let Some(vt) = hir_to_wasm_valtype(ty) {
                    let loc = self.alloc_local(vt);
                    if is_aggregate_type(ty) {
                        let src = self.i32_loc(); let sz = self.layouts.type_size(ty) as i32;
                        self.lset(src); self.alloc_const(sz); self.lset(loc); self.memcpy_const(loc, src, sz);
                    } else { self.lset(loc); }
                    self.def_var(name.clone(), LocalBind { idx: loc, ty: ty.clone(), is_scalar_inout: false });
                }
            }
            HirStmt::Assign { name, value, .. } => {
                let b = self.lookup(name)?; self.emit_expr(value)?;
                if b.is_scalar_inout {
                    let vl = self.alloc_local(hir_to_wasm_valtype(&b.ty).unwrap()); self.lset(vl);
                    self.emit_store_at(b.idx, 0, vl, &b.ty);
                } else if is_aggregate_type(&b.ty) {
                    let src = self.i32_loc(); self.lset(src); self.memcpy_const(b.idx, src, self.layouts.type_size(&b.ty) as i32);
                } else if is_container_type(&b.ty) {
                    let src = self.i32_loc(); self.lset(src); self.memcpy_const(b.idx, src, self.container_hdr_size(&b.ty));
                } else if hir_to_wasm_valtype(&b.ty).is_some() { self.lset(b.idx); }
            }
            HirStmt::FieldSet { var, path, value, .. } => {
                let b = self.lookup(var)?;
                let HirType::Struct(sn) = &b.ty else { return Err("FieldSet on non-struct".into()); };
                let (off, lty) = self.layouts.nested_field(sn, path).ok_or("unknown field path")?;
                self.emit_expr(value)?;
                if let Some(vt) = hir_to_wasm_valtype(&lty) { let vl = self.alloc_local(vt); self.lset(vl); self.emit_store_at(b.idx, off, vl, &lty); }
            }
            HirStmt::IndexSet { target, target_ty, index, value, span } => {
                let ety = match target_ty { HirType::Slice(e) | HirType::SharedSlice(e) => (**e).clone(), HirType::Buffer => HirType::Prim(PrimType::U8), _ => return Err("bad IndexSet".into()) };
                let esz = self.layouts.type_size(&ety) as i32;
                let hoisted = self.hoisted_slices.get(target).copied();
                let (len, addr_base) = if let Some((dp, ln)) = hoisted { (ln, Some(dp)) } else {
                    let b = self.lookup(target)?;
                    let l = self.i32_loc(); self.ld32(b.idx, 4); self.lset(l); (l, None)
                };
                let idx = self.emit_checked_index(index, len, *span)?;
                self.emit_expr(value)?;
                let vl = self.alloc_local(hir_to_wasm_valtype(&ety).unwrap()); self.lset(vl);
                let addr = if let Some(dp) = addr_base { self.elem_addr(dp, idx, esz) } else {
                    let b = self.lookup(target)?; self.elem_addr_from_hdr(b.idx, 0, idx, esz)
                };
                self.emit_store_at(addr, 0, vl, &ety);
            }
            HirStmt::TableColSet { table, struct_name, col_index, index, value, span, .. } => {
                let b = self.lookup(table)?;
                let cty = self.module.soa_layout(struct_name).and_then(|l| l.columns.get(*col_index)).map(|c| c.ty.clone()).ok_or("missing SoA col")?;
                let len = self.i32_loc(); self.ld32(b.idx, 0); self.lset(len);
                let idx = self.emit_checked_index(index, len, *span)?;
                self.emit_expr(value)?;
                let vl = self.alloc_local(hir_to_wasm_valtype(&cty).unwrap()); self.lset(vl);
                let addr = self.elem_addr_from_hdr(b.idx, 8 + 4 * (*col_index as u32), idx, self.layouts.type_size(&cty) as i32);
                self.emit_store_at(addr, 0, vl, &cty);
            }
            HirStmt::TableRowSet { table, struct_name, index, value, span } => {
                let b = self.lookup(table)?;
                let len = self.i32_loc(); self.ld32(b.idx, 0); self.lset(len);
                let idx = self.emit_checked_index(index, len, *span)?;
                self.emit_expr(value)?; let vp = self.i32_loc(); self.lset(vp);
                self.emit_table_write_row(b.idx, struct_name, idx, vp)?;
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                self.emit_expr(cond)?; self.code.extend_from_slice(&[0x04, 0x40]);
                self.push_scope(); self.emit_stmts(then_body)?; self.pop_scope();
                if !else_body.is_empty() { self.op(0x05); self.push_scope(); self.emit_stmts(else_body)?; self.pop_scope(); }
                self.op(0x0B);
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let (is64, is_s) = (matches!(var_ty, PrimType::I64 | PrimType::U64), matches!(var_ty, PrimType::I32 | PrimType::I64));
                let vt = if is64 { WasmValType::I64 } else { WasmValType::I32 };
                let (cur, lim) = (self.alloc_local(vt), self.alloc_local(vt));
                self.emit_expr(start)?; self.lset(cur); self.emit_expr(end)?; self.lset(lim);
                // Hoist invariant Slice/SharedSlice headers (data_ptr + len) out of loop body
                let mut newly_hoisted = Vec::new();
                for sname in collect_hoistable_slices(body) {
                    if self.hoisted_slices.contains_key(&sname) || sname == *var { continue; }
                    if let Ok(b) = self.lookup(&sname) {
                        if matches!(b.ty, HirType::Slice(_) | HirType::SharedSlice(_)) {
                            let (dp, ln) = (self.i32_loc(), self.i32_loc());
                            self.ld32(b.idx, 0); self.lset(dp);
                            self.ld32(b.idx, 4); self.lset(ln);
                            self.hoisted_slices.insert(sname.clone(), (dp, ln));
                            newly_hoisted.push(sname);
                        }
                    }
                }
                let exit_cmp = match (is64, is_s, *inclusive) {
                    (false, true, false) => 0x4E, (false, true, true) => 0x4A, (false, false, false) => 0x4F, (false, false, true) => 0x4B,
                    (true, true, false) => 0x59, (true, true, true) => 0x55, (true, false, false) => 0x5A, (true, false, true) => 0x56,
                };
                self.code.extend_from_slice(&[0x02, 0x40]);
                self.lget(cur); self.lget(lim); self.op(exit_cmp); self.br_if(0);
                self.code.extend_from_slice(&[0x03, 0x40]);
                self.push_scope(); self.def_var(var.clone(), LocalBind { idx: cur, ty: HirType::Prim(*var_ty), is_scalar_inout: false });
                self.emit_stmts(body)?; self.pop_scope();
                if *inclusive { self.lget(cur); self.lget(lim); self.op(if is64 { 0x51 } else { 0x46 }); self.br_if(1); }
                self.lget(cur);
                if is64 { self.i64_const(1); self.op(0x7C); } else { self.i32_const(1); self.op(0x6A); }
                if *var_ty == PrimType::U8 { self.i32_const(0xFF); self.op(0x71); }
                self.ltee(cur);
                if !*inclusive { self.lget(lim); self.op(exit_cmp); self.br_if(1); } else { self.op(0x1A); }
                self.br(0); self.op(0x0B); self.op(0x0B);
                for sname in newly_hoisted { self.hoisted_slices.remove(&sname); }
            }
            HirStmt::While { cond, body, .. } => {
                self.code.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]);
                self.emit_expr(cond)?; self.op(0x45); self.br_if(1);
                self.push_scope(); self.emit_stmts(body)?; self.pop_scope();
                self.br(0); self.op(0x0B); self.op(0x0B);
            }
            HirStmt::Match { scrutinee, arms, .. } => self.emit_match(scrutinee, arms, &HirType::Prim(PrimType::Void))?,
            HirStmt::Return { value, .. } => { if let Some(e) = value { self.emit_expr(e)?; } self.op(0x0F); }
            HirStmt::Lease { body, .. } => { self.push_scope(); self.emit_stmts(body)?; self.pop_scope(); }
            HirStmt::Pre { cond, .. } => { self.emit_expr(cond)?; self.op(0x45); self.trap_if(); }
            HirStmt::AwaitSlot { .. } => self.op(0x00),
            HirStmt::ExprStmt { expr, .. } => { self.emit_expr(expr)?; if hir_to_wasm_valtype(&expr.ty).is_some() { self.op(0x1A); } }
        }
        Ok(())
    }

    fn emit_expr(&mut self, expr: &HirExpr) -> Result<(), String> {
        match &expr.kind {
            HirExprKind::IntLit(v) => self.emit_int_const(*v, &expr.ty),
            HirExprKind::UIntLit(v) => self.emit_int_const(*v as i64, &expr.ty),
            HirExprKind::FloatLit(v) => if expr.ty == HirType::Prim(PrimType::F32) { self.f32_const(*v as f32); } else { self.f64_const(*v); },
            HirExprKind::BoolLit(b) => self.i32_const(if *b { 1 } else { 0 }),
            HirExprKind::VoidLit => {}
            HirExprKind::Var(n) => { let b = self.lookup(n)?; if b.is_scalar_inout { self.emit_load_at(b.idx, 0, &b.ty); } else { self.lget(b.idx); } }
            HirExprKind::Unary { op, expr: inner } => self.emit_unary(*op, inner)?,
            HirExprKind::Binary { op, lhs, rhs } => self.emit_binary(*op, lhs, rhs, expr.span)?,
            HirExprKind::Cast { expr: inner, to } => self.emit_cast(inner, *to)?,
            HirExprKind::Call { callee, args, .. } => self.emit_call(callee, args)?,
            HirExprKind::Intrinsic { op, args } => self.emit_intrinsic(*op, args, &expr.ty)?,
            HirExprKind::StructInit { struct_name, fields } => {
                let sl = self.layouts.structs.get(struct_name).ok_or("unknown struct")?.clone();
                let ptr = self.i32_loc(); self.alloc_const(sl.size as i32); self.lset(ptr);
                for (fnm, fe) in fields {
                    let fl = sl.fields.iter().find(|f| f.name == *fnm).ok_or("missing field")?;
                    self.emit_expr(fe)?;
                    if let Some(vt) = hir_to_wasm_valtype(&fl.ty) { let vl = self.alloc_local(vt); self.lset(vl); self.emit_store_at(ptr, fl.offset, vl, &fl.ty); }
                }
                self.lget(ptr);
            }
            HirExprKind::FieldGet { base, field } => {
                let HirType::Struct(sn) = &base.ty else { return Err("FieldGet on non-struct".into()); };
                let (off, fty) = self.layouts.nested_field(sn, std::slice::from_ref(field)).ok_or("missing field")?;
                self.emit_expr(base)?; let bp = self.i32_loc(); self.lset(bp);
                self.emit_load_at(bp, off, &fty);
            }
            HirExprKind::EnumInit { enum_name, tag, payload, .. } => {
                let el = self.layouts.enums.get(enum_name).ok_or("unknown enum")?.clone();
                let vl = el.variants.iter().find(|v| v.tag == *tag).ok_or("unknown tag")?.clone();
                let ptr = self.i32_loc(); self.i32_const(el.size as i32); self.call_fn(self.rt.alloc_zero); self.lset(ptr);
                self.lget(ptr); self.i32_const(*tag as i32); self.mem(0x36, 2, 0);
                for (pe, (pty, poff, _)) in payload.iter().zip(vl.payload_fields.iter()) {
                    self.emit_expr(pe)?;
                    if let Some(vt) = hir_to_wasm_valtype(pty) { let t = self.alloc_local(vt); self.lset(t); self.emit_store_at(ptr, *poff, t, pty); }
                }
                self.lget(ptr);
            }
            HirExprKind::TableNew { struct_name, capacity } => self.emit_table_new(struct_name, capacity)?,
            HirExprKind::TablePush { table, value } => self.emit_table_push(table, value)?,
            HirExprKind::TableLen { table } => { let b = self.lookup(table)?; self.ld32(b.idx, 0); }
            HirExprKind::TableColGet { table, struct_name, col_index, index, .. } => {
                let b = self.lookup(table)?;
                let cty = self.module.soa_layout(struct_name).and_then(|l| l.columns.get(*col_index)).map(|c| c.ty.clone()).ok_or("missing col")?;
                let len = self.i32_loc(); self.ld32(b.idx, 0); self.lset(len);
                let idx = self.emit_checked_index(index, len, expr.span)?;
                let addr = self.elem_addr_from_hdr(b.idx, 8 + 4 * (*col_index as u32), idx, self.layouts.type_size(&cty) as i32);
                self.emit_load_at(addr, 0, &cty);
            }
            HirExprKind::TableRowGet { table, struct_name, index } => {
                let b = self.lookup(table)?;
                let len = self.i32_loc(); self.ld32(b.idx, 0); self.lset(len);
                let idx = self.emit_checked_index(index, len, expr.span)?;
                self.emit_table_read_row(b.idx, struct_name, idx, &expr.ty)?;
            }
            HirExprKind::TableColSlice { table, col_index, .. } => {
                let b = self.lookup(table)?; let sh = self.i32_loc(); self.alloc_const(HDR_SLICE_BYTES); self.lset(sh);
                self.lget(sh); self.ld32(b.idx, 8 + 4 * (*col_index as u32)); self.mem(0x36, 2, 0);
                self.lget(sh); self.ld32(b.idx, 0); self.mem(0x36, 2, 4); self.lget(sh);
            }
            HirExprKind::PoolNew { elem_ty, capacity } => self.emit_pool_new(elem_ty, capacity)?,
            HirExprKind::PoolAlloc { pool, value } => self.emit_pool_alloc(pool, value)?,
            HirExprKind::PoolGet { pool, handle } => {
                let b = self.lookup(pool)?; let (slot, _) = self.emit_pool_validate(b.idx, handle)?;
                let addr = self.elem_addr_from_hdr(b.idx, 0, slot, self.layouts.type_size(&expr.ty) as i32);
                self.emit_load_at(addr, 0, &expr.ty);
            }
            HirExprKind::PoolSet { pool, handle, value } => {
                let b = self.lookup(pool)?; let (slot, _) = self.emit_pool_validate(b.idx, handle)?;
                self.emit_expr(value)?; let vl = self.alloc_local(hir_to_wasm_valtype(&value.ty).unwrap()); self.lset(vl);
                let addr = self.elem_addr_from_hdr(b.idx, 0, slot, self.layouts.type_size(&value.ty) as i32);
                self.emit_store_at(addr, 0, vl, &value.ty);
            }
            HirExprKind::PoolFree { pool, handle } => self.emit_pool_free(pool, handle)?,
            HirExprKind::PoolLen { pool } => { let b = self.lookup(pool)?; self.ld32(b.idx, 28); }
            HirExprKind::SliceNew { elem_ty, len } | HirExprKind::SharedSliceNew { elem_ty, len } => {
                let (n, data, hdr) = (self.i32_loc(), self.i32_loc(), self.i32_loc());
                self.emit_as_u32_nonneg(len)?; self.lset(n);
                self.lget(n); self.i32_const(self.layouts.type_size(elem_ty) as i32); self.op(0x6C);
                self.call_fn(self.rt.alloc_zero); self.lset(data);
                self.alloc_const(HDR_SLICE_BYTES); self.lset(hdr);
                self.st32(hdr, 0, data); self.st32(hdr, 4, n); self.lget(hdr);
            }
            HirExprKind::SliceGet { slice, index } => {
                let hoisted = match &slice.kind { HirExprKind::Var(vn) => self.hoisted_slices.get(vn).copied(), _ => None };
                if let Some((dp, len)) = hoisted {
                    let idx = self.emit_checked_index(index, len, expr.span)?;
                    let addr = self.elem_addr(dp, idx, self.layouts.type_size(&expr.ty) as i32);
                    self.emit_load_at(addr, 0, &expr.ty);
                } else {
                    self.emit_expr(slice)?; let sh = self.i32_loc(); self.lset(sh);
                    let len = self.i32_loc(); self.ld32(sh, 4); self.lset(len);
                    let idx = self.emit_checked_index(index, len, expr.span)?;
                    let addr = self.elem_addr_from_hdr(sh, 0, idx, self.layouts.type_size(&expr.ty) as i32);
                    self.emit_load_at(addr, 0, &expr.ty);
                }
            }
            HirExprKind::SliceLen { slice } | HirExprKind::BufferLen { buffer: slice } => { self.emit_expr(slice)?; self.mem(0x28, 2, 4); }
            HirExprKind::BufferNew { capacity } => {
                let (cap, data, hdr) = (self.i32_loc(), self.i32_loc(), self.i32_loc());
                self.emit_as_u32_nonneg(capacity)?; self.lset(cap);
                self.lget(cap); self.call_fn(self.rt.alloc); self.lset(data);
                self.alloc_const(HDR_BUF_BYTES); self.lset(hdr);
                self.st32(hdr, 0, data); self.lget(hdr); self.i32_const(0); self.mem(0x36, 2, 4);
                self.st32(hdr, 8, cap); self.lget(hdr);
            }
            HirExprKind::BufferPush { buffer, byte } => self.emit_buffer_push(buffer, byte)?,
            HirExprKind::BufferGet { buffer, index } => {
                self.emit_expr(buffer)?; let bh = self.i32_loc(); self.lset(bh);
                let len = self.i32_loc(); self.ld32(bh, 4); self.lset(len);
                let idx = self.emit_checked_index(index, len, expr.span)?;
                self.ld32(bh, 0); self.lget(idx); self.op(0x6A); self.mem(0x2D, 0, 0);
            }
            HirExprKind::SharedAtomicLoad { target, index } => {
                let b = self.lookup(target)?; let len = self.i32_loc(); self.ld32(b.idx, 4); self.lset(len);
                let idx = self.emit_checked_index(index, len, expr.span)?;
                let addr = self.elem_addr_from_hdr(b.idx, 0, idx, self.layouts.type_size(&expr.ty) as i32);
                self.emit_load_at(addr, 0, &expr.ty);
            }
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let b = self.lookup(target)?; let len = self.i32_loc(); self.ld32(b.idx, 4); self.lset(len);
                let idx = self.emit_checked_index(index, len, expr.span)?;
                self.emit_expr(value)?; let vl = self.alloc_local(hir_to_wasm_valtype(&value.ty).unwrap()); self.lset(vl);
                let addr = self.elem_addr_from_hdr(b.idx, 0, idx, self.layouts.type_size(&value.ty) as i32);
                self.emit_store_at(addr, 0, vl, &value.ty);
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let b = self.lookup(target)?; let len = self.i32_loc(); self.ld32(b.idx, 4); self.lset(len);
                let idx = self.emit_checked_index(index, len, expr.span)?;
                let addr = self.elem_addr_from_hdr(b.idx, 0, idx, self.layouts.type_size(&expr.ty) as i32);
                let vt = hir_to_wasm_valtype(&expr.ty).unwrap();
                let (old, sum) = (self.alloc_local(vt), self.alloc_local(vt));
                self.emit_load_at(addr, 0, &expr.ty); self.lset(old);
                self.lget(old); self.emit_expr(value)?;
                self.op(match expr.ty { HirType::Prim(PrimType::I64 | PrimType::U64) => 0x7C, HirType::Prim(PrimType::F32) => 0x92, HirType::Prim(PrimType::F64) => 0xA0, _ => 0x6A });
                if expr.ty == HirType::Prim(PrimType::U8) { self.i32_const(0xFF); self.op(0x71); }
                self.lset(sum); self.emit_store_at(addr, 0, sum, &expr.ty); self.lget(old);
            }
            HirExprKind::SharedLen { target } => { let b = self.lookup(target)?; self.ld32(b.idx, 4); }
            HirExprKind::Reduce { op, source } => self.emit_reduce(*op, source, &expr.ty)?,
            HirExprKind::HigherOrderMap { source, lifted_fn, captures } => self.emit_hof_map(source, lifted_fn, captures, &expr.ty)?,
            HirExprKind::HigherOrderFilter { source, lifted_fn, captures } => self.emit_hof_filter(source, lifted_fn, captures, &expr.ty)?,
            HirExprKind::HigherOrderReduce { source, init, lifted_fn, captures } => self.emit_hof_reduce(source, init, lifted_fn, captures, &expr.ty)?,
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                self.emit_expr(cond)?; self.op(0x04); self.op(hir_to_wasm_valtype(&expr.ty).map(|t| t.byte()).unwrap_or(0x40));
                self.emit_expr(then_expr)?; self.op(0x05); self.emit_expr(else_expr)?; self.op(0x0B);
            }
            HirExprKind::MatchExpr { scrutinee, arms } => self.emit_match(scrutinee, arms, &expr.ty)?,
            HirExprKind::BlockExpr { stmts, tail } => {
                self.push_scope(); self.emit_stmts(stmts)?; if let Some(t) = tail { self.emit_expr(t)?; } self.pop_scope();
            }
        }
        Ok(())
    }

    fn emit_int_const(&mut self, v: i64, ty: &HirType) {
        match ty {
            HirType::Prim(PrimType::I64 | PrimType::U64) => self.i64_const(v),
            HirType::Prim(PrimType::U8) => self.i32_const((v as u8) as i32),
            _ => self.i32_const(v as i32),
        }
    }

    fn emit_load_at(&mut self, base: u32, off: u32, ty: &HirType) {
        match ty {
            HirType::Prim(PrimType::Void) => {}
            HirType::Prim(PrimType::U8 | PrimType::Bool) => { self.lget(base); self.mem(0x2D, 0, off); }
            HirType::Prim(PrimType::I64 | PrimType::U64) | HirType::Handle(_) => { self.lget(base); self.mem(0x29, 3, off); }
            HirType::Prim(PrimType::F32) => { self.lget(base); self.mem(0x2A, 2, off); }
            HirType::Prim(PrimType::F64) => { self.lget(base); self.mem(0x2B, 3, off); }
            HirType::Struct(_) | HirType::Enum(_) => {
                let sz = self.layouts.type_size(ty) as i32; let dst = self.i32_loc();
                self.alloc_const(sz); self.ltee(dst); self.lget(base);
                if off != 0 { self.i32_const(off as i32); self.op(0x6A); }
                self.i32_const(sz); self.call_fn(self.rt.memcpy); self.lget(dst);
            }
            _ => { self.lget(base); self.mem(0x28, 2, off); }
        }
    }

    fn emit_store_at(&mut self, base: u32, off: u32, val: u32, ty: &HirType) {
        match ty {
            HirType::Prim(PrimType::Void) => {}
            HirType::Prim(PrimType::U8 | PrimType::Bool) => { self.lget(base); self.lget(val); self.mem(0x3A, 0, off); }
            HirType::Prim(PrimType::I64 | PrimType::U64) | HirType::Handle(_) => { self.lget(base); self.lget(val); self.mem(0x37, 3, off); }
            HirType::Prim(PrimType::F32) => { self.lget(base); self.lget(val); self.mem(0x38, 2, off); }
            HirType::Prim(PrimType::F64) => { self.lget(base); self.lget(val); self.mem(0x39, 3, off); }
            HirType::Struct(_) | HirType::Enum(_) => {
                let sz = self.layouts.type_size(ty) as i32;
                self.lget(base); if off != 0 { self.i32_const(off as i32); self.op(0x6A); }
                self.lget(val); self.i32_const(sz); self.call_fn(self.rt.memcpy);
            }
            _ => { self.lget(base); self.lget(val); self.mem(0x36, 2, off); }
        }
    }

    fn emit_as_u32_nonneg(&mut self, expr: &HirExpr) -> Result<(), String> {
        self.emit_expr(expr)?;
        match expr.ty {
            HirType::Prim(PrimType::I32) => { let t = self.i32_loc(); self.ltee(t); self.i32_const(0); self.op(0x48); self.trap_if(); self.lget(t); }
            HirType::Prim(PrimType::I64) => { let t = self.alloc_local(WasmValType::I64); self.ltee(t); self.i64_const(0); self.op(0x53); self.trap_if(); self.lget(t); self.op(0xA7); }
            HirType::Prim(PrimType::U64) => self.op(0xA7),
            _ => {}
        }
        Ok(())
    }

    fn emit_checked_index(&mut self, index: &HirExpr, len: u32, span: Span) -> Result<u32, String> {
        let elide = self.proof.can_elide_bounds(&self.fn_name, span);
        if elide { self.stats.elided_bounds_checks += 1; } else { self.stats.runtime_bounds_checks += 1; }
        self.emit_expr(index)?;
        let out = self.i32_loc();
        if matches!(index.ty, HirType::Prim(PrimType::I64 | PrimType::U64)) {
            let i64v = self.alloc_local(WasmValType::I64); self.lset(i64v);
            if !elide { self.lget(i64v); self.lget(len); self.op(0xAD); self.op(0x5A); self.trap_if(); }
            self.lget(i64v); self.op(0xA7); self.lset(out);
        } else {
            self.lset(out);
            if !elide { self.lget(out); self.lget(len); self.op(0x4F); self.trap_if(); }
        }
        Ok(out)
    }

    fn emit_unary(&mut self, op: UnaryOp, inner: &HirExpr) -> Result<(), String> {
        match (op, &inner.ty) {
            (UnaryOp::Not, _) => { self.emit_expr(inner)?; self.op(0x45); }
            (UnaryOp::Neg, HirType::Prim(PrimType::I32)) => { self.i32_const(0); self.emit_expr(inner)?; self.op(0x6B); }
            (UnaryOp::Neg, HirType::Prim(PrimType::I64)) => { self.i64_const(0); self.emit_expr(inner)?; self.op(0x7D); }
            (UnaryOp::Neg, HirType::Prim(PrimType::F32)) => { self.emit_expr(inner)?; self.op(0x8C); }
            (UnaryOp::Neg, HirType::Prim(PrimType::F64)) => { self.emit_expr(inner)?; self.op(0x9A); }
            (UnaryOp::BitNot, HirType::Prim(PrimType::I64 | PrimType::U64)) => { self.emit_expr(inner)?; self.i64_const(-1); self.op(0x85); }
            (UnaryOp::BitNot, HirType::Prim(PrimType::U8)) => { self.emit_expr(inner)?; self.i32_const(0xFF); self.op(0x73); }
            (UnaryOp::BitNot, _) => { self.emit_expr(inner)?; self.i32_const(-1); self.op(0x73); }
            _ => return Err(format!("unsupported unary {:?}", op)),
        }
        Ok(())
    }

    fn emit_binary(&mut self, op: BinOp, lhs: &HirExpr, rhs: &HirExpr, span: Span) -> Result<(), String> {
        if op == BinOp::And {
            self.emit_expr(lhs)?; self.code.extend_from_slice(&[0x04, 0x7F]); self.emit_expr(rhs)?; self.op(0x05); self.i32_const(0); self.op(0x0B); return Ok(());
        }
        if op == BinOp::Or {
            self.emit_expr(lhs)?; self.code.extend_from_slice(&[0x04, 0x7F]); self.i32_const(1); self.op(0x05); self.emit_expr(rhs)?; self.op(0x0B); return Ok(());
        }
        let HirType::Prim(p) = lhs.ty else { return Err("non-prim binary".into()); };

        if matches!(op, BinOp::Div | BinOp::Rem) && p.is_int() {
            let elide = self.proof.can_elide_div(&self.fn_name, span);
            if elide { self.stats.elided_div_checks += 1; } else { self.stats.runtime_div_checks += 1; }
            let (is64, is_s) = (matches!(p, PrimType::I64 | PrimType::U64), matches!(p, PrimType::I32 | PrimType::I64));
            let vt = if is64 { WasmValType::I64 } else { WasmValType::I32 };
            let (a, b) = (self.alloc_local(vt), self.alloc_local(vt));
            self.emit_expr(lhs)?; self.lset(a); self.emit_expr(rhs)?; self.lset(b);
            if !elide { self.lget(b); self.op(if is64 { 0x50 } else { 0x45 }); self.trap_if(); }
            if is_s {
                self.lget(a); if is64 { self.i64_const(i64::MIN); self.op(0x51); } else { self.i32_const(i32::MIN); self.op(0x46); }
                self.lget(b); if is64 { self.i64_const(-1); self.op(0x51); } else { self.i32_const(-1); self.op(0x46); }
                self.op(0x71); self.op(0x04); self.op(vt.byte());
                if op == BinOp::Div { if is64 { self.i64_const(i64::MIN); } else { self.i32_const(i32::MIN); } }
                else if is64 { self.i64_const(0); } else { self.i32_const(0); }
                self.op(0x05); self.lget(a); self.lget(b);
                self.op(match (is64, op) { (false, BinOp::Div) => 0x6D, (false, BinOp::Rem) => 0x6F, (true, BinOp::Div) => 0x7F, _ => 0x81 });
                self.op(0x0B);
            } else {
                self.lget(a); self.lget(b);
                self.op(match (is64, op) { (false, BinOp::Div) => 0x6E, (false, BinOp::Rem) => 0x70, (true, BinOp::Div) => 0x80, _ => 0x82 });
            }
            return Ok(());
        }
        if op == BinOp::Rem && p.is_float() {
            let vt = if p == PrimType::F32 { WasmValType::F32 } else { WasmValType::F64 };
            let (a, b) = (self.alloc_local(vt), self.alloc_local(vt));
            self.emit_expr(lhs)?; self.lset(a); self.emit_expr(rhs)?; self.lset(b);
            self.lget(a); self.lget(a); self.lget(b);
            self.op(if p == PrimType::F32 { 0x95 } else { 0xA3 }); self.op(if p == PrimType::F32 { 0x8F } else { 0x9D });
            self.lget(b); self.op(if p == PrimType::F32 { 0x94 } else { 0xA2 }); self.op(if p == PrimType::F32 { 0x93 } else { 0xA1 });
            return Ok(());
        }

        self.emit_expr(lhs)?; self.emit_expr(rhs)?;
        if p == PrimType::U8 && matches!(op, BinOp::Shl | BinOp::Shr) { self.i32_const(7); self.op(0x71); }
        let opc = match (p, op) {
            (PrimType::I32 | PrimType::U32 | PrimType::U8, BinOp::Add) => 0x6A,
            (PrimType::I32 | PrimType::U32 | PrimType::U8, BinOp::Sub) => 0x6B,
            (PrimType::I32 | PrimType::U32 | PrimType::U8, BinOp::Mul) => 0x6C,
            (PrimType::I32 | PrimType::U32 | PrimType::U8, BinOp::BitAnd) => 0x71,
            (PrimType::I32 | PrimType::U32 | PrimType::U8, BinOp::BitOr) => 0x72,
            (PrimType::I32 | PrimType::U32 | PrimType::U8, BinOp::BitXor) => 0x73,
            (PrimType::I32 | PrimType::U32 | PrimType::U8, BinOp::Shl) => 0x74,
            (PrimType::I32, BinOp::Shr) => 0x75, (PrimType::U32 | PrimType::U8, BinOp::Shr) => 0x76,
            (PrimType::I32 | PrimType::U32 | PrimType::U8 | PrimType::Bool, BinOp::Eq) => 0x46,
            (PrimType::I32 | PrimType::U32 | PrimType::U8 | PrimType::Bool, BinOp::Ne) => 0x47,
            (PrimType::I32, BinOp::Lt) => 0x48, (PrimType::I32, BinOp::Le) => 0x4C, (PrimType::I32, BinOp::Gt) => 0x4A, (PrimType::I32, BinOp::Ge) => 0x4E,
            (PrimType::U32 | PrimType::U8, BinOp::Lt) => 0x49, (PrimType::U32 | PrimType::U8, BinOp::Le) => 0x4D, (PrimType::U32 | PrimType::U8, BinOp::Gt) => 0x4B, (PrimType::U32 | PrimType::U8, BinOp::Ge) => 0x4F,
            (PrimType::I64 | PrimType::U64, BinOp::Add) => 0x7C, (PrimType::I64 | PrimType::U64, BinOp::Sub) => 0x7D, (PrimType::I64 | PrimType::U64, BinOp::Mul) => 0x7E,
            (PrimType::I64 | PrimType::U64, BinOp::BitAnd) => 0x83, (PrimType::I64 | PrimType::U64, BinOp::BitOr) => 0x84, (PrimType::I64 | PrimType::U64, BinOp::BitXor) => 0x85,
            (PrimType::I64 | PrimType::U64, BinOp::Shl) => 0x86, (PrimType::I64, BinOp::Shr) => 0x87, (PrimType::U64, BinOp::Shr) => 0x88,
            (PrimType::I64 | PrimType::U64, BinOp::Eq) => 0x51, (PrimType::I64 | PrimType::U64, BinOp::Ne) => 0x52,
            (PrimType::I64, BinOp::Lt) => 0x53, (PrimType::I64, BinOp::Le) => 0x57, (PrimType::I64, BinOp::Gt) => 0x55, (PrimType::I64, BinOp::Ge) => 0x59,
            (PrimType::U64, BinOp::Lt) => 0x54, (PrimType::U64, BinOp::Le) => 0x58, (PrimType::U64, BinOp::Gt) => 0x56, (PrimType::U64, BinOp::Ge) => 0x5A,
            (PrimType::F32, BinOp::Add) => 0x92, (PrimType::F32, BinOp::Sub) => 0x93, (PrimType::F32, BinOp::Mul) => 0x94, (PrimType::F32, BinOp::Div) => 0x95,
            (PrimType::F32, BinOp::Eq) => 0x5B, (PrimType::F32, BinOp::Ne) => 0x5C, (PrimType::F32, BinOp::Lt) => 0x5D, (PrimType::F32, BinOp::Le) => 0x5F, (PrimType::F32, BinOp::Gt) => 0x5E, (PrimType::F32, BinOp::Ge) => 0x60,
            (PrimType::F64, BinOp::Add) => 0xA0, (PrimType::F64, BinOp::Sub) => 0xA1, (PrimType::F64, BinOp::Mul) => 0xA2, (PrimType::F64, BinOp::Div) => 0xA3,
            (PrimType::F64, BinOp::Eq) => 0x61, (PrimType::F64, BinOp::Ne) => 0x62, (PrimType::F64, BinOp::Lt) => 0x63, (PrimType::F64, BinOp::Le) => 0x65, (PrimType::F64, BinOp::Gt) => 0x64, (PrimType::F64, BinOp::Ge) => 0x66,
            _ => return Err(format!("bad binary {:?} on {:?}", op, p)),
        };
        self.op(opc);
        if p == PrimType::U8 && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl) { self.i32_const(0xFF); self.op(0x71); }
        Ok(())
    }

    fn emit_cast(&mut self, inner: &HirExpr, to: PrimType) -> Result<(), String> {
        let HirType::Prim(from) = inner.ty else { return Err("cast non-prim".into()); };
        self.emit_expr(inner)?;
        if from == to { return Ok(()); }
        match (from, to) {
            (_, PrimType::Void) => self.op(0x1A),
            (PrimType::I64 | PrimType::U64, PrimType::Bool) => { self.i64_const(0); self.op(0x52); }
            (PrimType::F32, PrimType::Bool) => { self.f32_const(0.0); self.op(0x5C); }
            (PrimType::F64, PrimType::Bool) => { self.f64_const(0.0); self.op(0x62); }
            (_, PrimType::Bool) => { self.i32_const(0); self.op(0x47); }
            (PrimType::I32, PrimType::I64 | PrimType::U64) => self.op(0xAC),
            (PrimType::U32 | PrimType::U8 | PrimType::Bool, PrimType::I64 | PrimType::U64) => self.op(0xAD),
            (PrimType::I64 | PrimType::U64, PrimType::I32 | PrimType::U32) => self.op(0xA7),
            (PrimType::I64 | PrimType::U64, PrimType::U8) => { self.op(0xA7); self.i32_const(0xFF); self.op(0x71); }
            (PrimType::I32 | PrimType::U32 | PrimType::Bool, PrimType::U8) => { self.i32_const(0xFF); self.op(0x71); }
            (PrimType::I32, PrimType::F32) => self.op(0xB2), (PrimType::U32 | PrimType::U8 | PrimType::Bool, PrimType::F32) => self.op(0xB3),
            (PrimType::I64, PrimType::F32) => self.op(0xB4), (PrimType::U64, PrimType::F32) => self.op(0xB5), (PrimType::F64, PrimType::F32) => self.op(0xB6),
            (PrimType::I32, PrimType::F64) => self.op(0xB7), (PrimType::U32 | PrimType::U8 | PrimType::Bool, PrimType::F64) => self.op(0xB8),
            (PrimType::I64, PrimType::F64) => self.op(0xB9), (PrimType::U64, PrimType::F64) => self.op(0xBA), (PrimType::F32, PrimType::F64) => self.op(0xBB),
            (PrimType::F32, PrimType::I32) => self.code.extend_from_slice(&[0xFC, 0x00]),
            (PrimType::F32, PrimType::U32) => self.code.extend_from_slice(&[0xFC, 0x01]),
            (PrimType::F32, PrimType::U8) => {
                self.code.extend_from_slice(&[0xFC, 0x01]);
                let t = self.i32_loc(); self.ltee(t); self.i32_const(255); self.lget(t); self.i32_const(255); self.op(0x49); self.op(0x1B);
            }
            (PrimType::F32, PrimType::I64) => self.code.extend_from_slice(&[0xFC, 0x04]),
            (PrimType::F32, PrimType::U64) => self.code.extend_from_slice(&[0xFC, 0x05]),
            (PrimType::F64, PrimType::I32) => self.code.extend_from_slice(&[0xFC, 0x02]),
            (PrimType::F64, PrimType::U32) => self.code.extend_from_slice(&[0xFC, 0x03]),
            (PrimType::F64, PrimType::U8) => {
                self.code.extend_from_slice(&[0xFC, 0x03]);
                let t = self.i32_loc(); self.ltee(t); self.i32_const(255); self.lget(t); self.i32_const(255); self.op(0x49); self.op(0x1B);
            }
            (PrimType::F64, PrimType::I64) => self.code.extend_from_slice(&[0xFC, 0x06]),
            (PrimType::F64, PrimType::U64) => self.code.extend_from_slice(&[0xFC, 0x07]),
            _ => {}
        }
        Ok(())
    }

    fn emit_intrinsic(&mut self, op: MathOp, args: &[HirExpr], rty: &HirType) -> Result<(), String> {
        if op == MathOp::PackRgba8 {
            let acc = self.i32_loc(); self.i32_const(0); self.lset(acc);
            for (i, a) in args.iter().enumerate() {
                self.emit_expr(a)?;
                self.f32_const(0.0); self.op(0x97); self.f32_const(1.0); self.op(0x96);
                self.f32_const(255.0); self.op(0x94); self.f32_const(0.5); self.op(0x92);
                self.code.extend_from_slice(&[0xFC, 0x01]); self.i32_const(0xFF); self.op(0x71);
                if i > 0 { self.i32_const((i * 8) as i32); self.op(0x74); }
                self.lget(acc); self.op(0x72); self.lset(acc);
            }
            self.lget(acc); return Ok(());
        }
        let HirType::Prim(p) = *rty else { return Err("intrinsic non-prim".into()); };
        if p.is_float() {
            let f64m = p == PrimType::F64;
            match op {
                MathOp::Sqrt => { self.emit_expr(&args[0])?; self.op(if f64m { 0x9F } else { 0x91 }); }
                MathOp::Abs => { self.emit_expr(&args[0])?; self.op(if f64m { 0x99 } else { 0x8B }); }
                MathOp::Floor => { self.emit_expr(&args[0])?; self.op(if f64m { 0x9C } else { 0x8E }); }
                MathOp::Ceil => { self.emit_expr(&args[0])?; self.op(if f64m { 0x9B } else { 0x8D }); }
                MathOp::Min => { self.emit_expr(&args[0])?; self.emit_expr(&args[1])?; self.op(if f64m { 0xA4 } else { 0x96 }); }
                MathOp::Max => { self.emit_expr(&args[0])?; self.emit_expr(&args[1])?; self.op(if f64m { 0xA5 } else { 0x97 }); }
                MathOp::Clamp => {
                    self.emit_expr(&args[0])?; self.emit_expr(&args[1])?; self.op(if f64m { 0xA5 } else { 0x97 });
                    self.emit_expr(&args[2])?; self.op(if f64m { 0xA4 } else { 0x96 });
                }
                MathOp::Fract => {
                    let t = self.alloc_local(if f64m { WasmValType::F64 } else { WasmValType::F32 });
                    self.emit_expr(&args[0])?; self.ltee(t); self.lget(t);
                    self.op(if f64m { 0x9C } else { 0x8E }); self.op(if f64m { 0xA1 } else { 0x93 });
                }
                MathOp::Mix => {
                    let a = self.alloc_local(if f64m { WasmValType::F64 } else { WasmValType::F32 });
                    self.emit_expr(&args[0])?; self.ltee(a);
                    self.emit_expr(&args[1])?; self.lget(a); self.op(if f64m { 0xA1 } else { 0x93 });
                    self.emit_expr(&args[2])?; self.op(if f64m { 0xA2 } else { 0x94 }); self.op(if f64m { 0xA0 } else { 0x92 });
                }
                MathOp::Smoothstep => {
                    let vt = if f64m { WasmValType::F64 } else { WasmValType::F32 };
                    let (e0, t) = (self.alloc_local(vt), self.alloc_local(vt));
                    self.emit_expr(&args[0])?; self.lset(e0);
                    self.emit_expr(&args[2])?; self.lget(e0); self.op(if f64m { 0xA1 } else { 0x93 });
                    self.emit_expr(&args[1])?; self.lget(e0); self.op(if f64m { 0xA1 } else { 0x93 });
                    self.op(if f64m { 0xA3 } else { 0x95 });
                    if f64m { self.f64_const(0.0); self.op(0xA5); self.f64_const(1.0); self.op(0xA4); }
                    else { self.f32_const(0.0); self.op(0x97); self.f32_const(1.0); self.op(0x96); }
                    self.ltee(t); self.lget(t); self.op(if f64m { 0xA2 } else { 0x94 });
                    if f64m { self.f64_const(3.0); self.f64_const(2.0); self.lget(t); self.op(0xA2); self.op(0xA1); self.op(0xA2); }
                    else { self.f32_const(3.0); self.f32_const(2.0); self.lget(t); self.op(0x94); self.op(0x93); self.op(0x94); }
                }
                MathOp::FastSin | MathOp::FastCos => {
                    let &fi = self.math_indices.get(&MathHelper::FastSinF32).ok_or("missing fast_sin helper")?;
                    self.emit_expr(&args[0])?; if f64m { self.op(0xB6); }
                    if op == MathOp::FastCos { self.f32_const(1.5707964); self.op(0x92); }
                    self.call_fn(fi); if f64m { self.op(0xBB); }
                }
                MathOp::Sin | MathOp::Cos | MathOp::Exp | MathOp::Atan2 => {
                    let mh = MathHelper::for_intrinsic(op, rty).ok_or("missing math helper")?;
                    let &fi = self.math_indices.get(&mh).ok_or("unregistered math helper")?;
                    for a in args { self.emit_expr(a)?; }
                    self.call_fn(fi);
                }
                MathOp::PackRgba8 => unreachable!(),
            }
            return Ok(());
        }
        // Integer abs/min/max/clamp
        let is64 = matches!(p, PrimType::I64 | PrimType::U64);
        let is_s = matches!(p, PrimType::I32 | PrimType::I64);
        let vt = if is64 { WasmValType::I64 } else { WasmValType::I32 };
        let (lt_op, gt_op) = match (is64, is_s) {
            (false, true) => (0x48, 0x4A), (false, false) => (0x49, 0x4B),
            (true, true) => (0x53, 0x55), (true, false) => (0x54, 0x56),
        };
        match op {
            MathOp::Abs => {
                let x = self.alloc_local(vt); self.emit_expr(&args[0])?; self.lset(x);
                if is64 { self.i64_const(0); self.lget(x); self.op(0x7D); self.lget(x); self.lget(x); self.i64_const(0); self.op(0x53); self.op(0x1B); }
                else { self.i32_const(0); self.lget(x); self.op(0x6B); self.lget(x); self.lget(x); self.i32_const(0); self.op(0x48); self.op(0x1B); }
            }
            MathOp::Min | MathOp::Max => {
                let (a, b) = (self.alloc_local(vt), self.alloc_local(vt));
                self.emit_expr(&args[0])?; self.lset(a); self.emit_expr(&args[1])?; self.lset(b);
                self.lget(a); self.lget(b); self.lget(a); self.lget(b); self.op(if op == MathOp::Min { lt_op } else { gt_op }); self.op(0x1B);
            }
            MathOp::Clamp => {
                let (x, lo, hi) = (self.alloc_local(vt), self.alloc_local(vt), self.alloc_local(vt));
                self.emit_expr(&args[0])?; self.lset(x); self.emit_expr(&args[1])?; self.lset(lo); self.emit_expr(&args[2])?; self.lset(hi);
                self.lget(lo); self.lget(x); self.lget(x); self.lget(lo); self.op(lt_op); self.op(0x1B); self.lset(x);
                self.lget(hi); self.lget(x); self.lget(x); self.lget(hi); self.op(gt_op); self.op(0x1B);
            }
            _ => return Err(format!("wasm32: unsupported int intrinsic `{}`", op.name())),
        }
        Ok(())
    }

    fn emit_call(&mut self, callee: &str, args: &[HirExpr]) -> Result<(), String> {
        let &fidx = self.fn_indices.get(callee).ok_or_else(|| format!("unknown callee `{callee}`"))?;
        let pmeta: Vec<(HirType, bool)> = if let Some(f) = self.module.find_fn(callee) {
            f.params.iter().map(|p| (p.ty.clone(), p.is_inout)).collect()
        } else if let Some(e) = self.module.externs.iter().find(|e| e.name == callee) {
            e.params.iter().map(|p| (p.ty.clone(), p.is_inout)).collect()
        } else { return Err(format!("missing sig `{callee}`")); };

        let mut writebacks = Vec::new();
        for (arg, (pty, is_io)) in args.iter().zip(pmeta.iter()) {
            if *is_io && is_scalar_type(pty) {
                let cell = self.i32_loc(); self.alloc_const(8); self.lset(cell);
                if let HirExprKind::Var(vn) = &arg.kind {
                    let b = self.lookup(vn)?;
                    if b.is_scalar_inout { self.lget(b.idx); }
                    else { self.emit_store_at(cell, 0, b.idx, pty); writebacks.push((b, cell)); self.lget(cell); }
                } else {
                    self.emit_expr(arg)?; let t = self.alloc_local(hir_to_wasm_valtype(pty).unwrap()); self.lset(t);
                    self.emit_store_at(cell, 0, t, pty); self.lget(cell);
                }
            } else { self.emit_expr(arg)?; }
        }
        self.call_fn(fidx);
        if !writebacks.is_empty() {
            let rty = self.module.find_fn(callee).map(|f| f.ret.clone()).unwrap_or(HirType::Prim(PrimType::Void));
            let rloc = hir_to_wasm_valtype(&rty).map(|vt| { let l = self.alloc_local(vt); self.lset(l); l });
            for (b, cell) in writebacks { self.emit_load_at(cell, 0, &b.ty); self.lset(b.idx); }
            if let Some(rl) = rloc { self.lget(rl); }
        }
        Ok(())
    }

    fn emit_table_new(&mut self, sn: &str, capacity: &HirExpr) -> Result<(), String> {
        let layout = self.module.soa_layout(sn).ok_or("missing SoA layout")?.clone();
        let (cap, hdr) = (self.i32_loc(), self.i32_loc());
        self.emit_as_u32_nonneg(capacity)?; self.lset(cap);
        self.alloc_const(8 + 4 * layout.columns.len() as i32); self.lset(hdr);
        self.lget(hdr); self.i32_const(0); self.mem(0x36, 2, 0); self.st32(hdr, 4, cap);
        for c in &layout.columns {
            self.lget(hdr); self.lget(cap); self.i32_const(self.layouts.type_size(&c.ty) as i32); self.op(0x6C);
            self.call_fn(self.rt.alloc_zero); self.mem(0x36, 2, 8 + 4 * c.col_index as u32);
        }
        self.lget(hdr); Ok(())
    }

    fn emit_table_push(&mut self, table: &str, value: &HirExpr) -> Result<(), String> {
        let b = self.lookup(table)?;
        let HirType::Table(sn) = &b.ty else { return Err("TablePush on non-Table".into()); };
        let layout = self.module.soa_layout(sn).ok_or("missing SoA")?.clone();
        self.emit_expr(value)?; let vp = self.i32_loc(); self.lset(vp);
        let (len, cap, nc, tmp) = (self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc());
        self.ld32(b.idx, 0); self.lset(len); self.ld32(b.idx, 4); self.lset(cap);
        self.lget(len); self.lget(cap); self.op(0x4F); self.code.extend_from_slice(&[0x04, 0x40]);
        self.lget(cap); self.op(0x45); self.code.extend_from_slice(&[0x04, 0x7F]); self.i32_const(4);
        self.op(0x05); self.lget(cap); self.i32_const(2); self.op(0x6C); self.op(0x0B); self.lset(nc);
        for c in &layout.columns {
            let (esz, coff) = (self.layouts.type_size(&c.ty) as i32, 8 + 4 * c.col_index as u32);
            self.lget(nc); self.i32_const(esz); self.op(0x6C); self.call_fn(self.rt.alloc); self.lset(tmp);
            self.lget(tmp); self.ld32(b.idx, coff); self.lget(len); self.i32_const(esz); self.op(0x6C); self.call_fn(self.rt.memcpy);
            self.st32(b.idx, coff, tmp);
        }
        self.st32(b.idx, 4, nc); self.op(0x0B);
        self.emit_table_write_row(b.idx, sn, len, vp)?;
        self.lget(b.idx); self.lget(len); self.i32_const(1); self.op(0x6A); self.mem(0x36, 2, 0);
        Ok(())
    }

    fn emit_table_write_row(&mut self, hdr: u32, sn: &str, idx: u32, vp: u32) -> Result<(), String> {
        let layout = self.module.soa_layout(sn).ok_or("missing SoA")?.clone();
        for c in &layout.columns {
            let dst = self.elem_addr_from_hdr(hdr, 8 + 4 * c.col_index as u32, idx, self.layouts.type_size(&c.ty) as i32);
            if c.segments.is_empty() { self.emit_store_at(dst, 0, vp, &c.ty); }
            else {
                let (foff, fty) = self.layouts.nested_field(sn, &c.segments).ok_or("missing nested")?;
                let t = self.alloc_local(hir_to_wasm_valtype(&fty).unwrap());
                self.emit_load_at(vp, foff, &fty); self.lset(t); self.emit_store_at(dst, 0, t, &fty);
            }
        }
        Ok(())
    }

    fn emit_table_read_row(&mut self, hdr: u32, sn: &str, idx: u32, rty: &HirType) -> Result<(), String> {
        let layout = self.module.soa_layout(sn).ok_or("missing SoA")?.clone();
        if layout.columns.len() == 1 && layout.columns[0].segments.is_empty() {
            let c = &layout.columns[0];
            let src = self.elem_addr_from_hdr(hdr, 8, idx, self.layouts.type_size(&c.ty) as i32);
            self.emit_load_at(src, 0, &c.ty); return Ok(());
        }
        let out = self.i32_loc(); self.i32_const(self.layouts.type_size(rty) as i32); self.call_fn(self.rt.alloc_zero); self.lset(out);
        for c in &layout.columns {
            let (foff, fty) = self.layouts.nested_field(sn, &c.segments).ok_or("missing nested")?;
            let src = self.elem_addr_from_hdr(hdr, 8 + 4 * c.col_index as u32, idx, self.layouts.type_size(&fty) as i32);
            let t = self.alloc_local(hir_to_wasm_valtype(&fty).unwrap());
            self.emit_load_at(src, 0, &fty); self.lset(t); self.emit_store_at(out, foff, t, &fty);
        }
        self.lget(out); Ok(())
    }

    fn emit_buffer_push(&mut self, buffer: &str, byte: &HirExpr) -> Result<(), String> {
        let b = self.lookup(buffer)?; self.emit_expr(byte)?;
        let (bv, len, cap, nc, nd) = (self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc());
        self.lset(bv); self.ld32(b.idx, 4); self.lset(len); self.ld32(b.idx, 8); self.lset(cap);
        self.lget(len); self.lget(cap); self.op(0x4F); self.code.extend_from_slice(&[0x04, 0x40]);
        self.lget(cap); self.op(0x45); self.code.extend_from_slice(&[0x04, 0x7F]); self.i32_const(16);
        self.op(0x05); self.lget(cap); self.i32_const(2); self.op(0x6C); self.op(0x0B);
        self.ltee(nc); self.call_fn(self.rt.alloc); self.lset(nd);
        self.lget(nd); self.ld32(b.idx, 0); self.lget(len); self.call_fn(self.rt.memcpy);
        self.st32(b.idx, 0, nd); self.st32(b.idx, 8, nc); self.op(0x0B);
        self.ld32(b.idx, 0); self.lget(len); self.op(0x6A); self.lget(bv); self.mem(0x3A, 0, 0);
        self.lget(b.idx); self.lget(len); self.i32_const(1); self.op(0x6A); self.mem(0x36, 2, 4);
        Ok(())
    }

    fn emit_pool_new(&mut self, el: &HirType, capacity: &HirExpr) -> Result<(), String> {
        let (cap, hdr) = (self.i32_loc(), self.i32_loc());
        self.emit_as_u32_nonneg(capacity)?; self.lset(cap);
        self.i32_const(HDR_POOL_BYTES); self.call_fn(self.rt.alloc_zero); self.lset(hdr);
        let esz = self.layouts.type_size(el) as i32;
        for (off, stride) in [(0u32, esz), (4, 4), (8, 1), (12, 4)] {
            self.lget(hdr); self.lget(cap); if stride != 1 { self.i32_const(stride); self.op(0x6C); }
            self.call_fn(self.rt.alloc_zero); self.mem(0x36, 2, off);
        }
        self.st32(hdr, 20, cap); self.lget(hdr); Ok(())
    }

    fn emit_pool_alloc(&mut self, pool: &str, value: &HirExpr) -> Result<(), String> {
        let b = self.lookup(pool)?;
        let HirType::Pool(el) = b.ty.clone() else { return Err("PoolAlloc non-Pool".into()); };
        let esz = self.layouts.type_size(&el) as i32;
        self.emit_expr(value)?; let vl = self.alloc_local(hir_to_wasm_valtype(&el).unwrap()); self.lset(vl);
        let (slot, gen, flen, slen, cap, nc, tmp) = (self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc());

        self.ld32(b.idx, 24); self.ltee(flen); self.i32_const(0); self.op(0x4B); self.code.extend_from_slice(&[0x04, 0x40]);
        self.lget(flen); self.i32_const(1); self.op(0x6B); self.lset(flen); self.st32(b.idx, 24, flen);
        let fa = self.elem_addr_from_hdr(b.idx, 12, flen, 4); self.ld32(fa, 0); self.lset(slot);
        let ga = self.elem_addr_from_hdr(b.idx, 4, slot, 4); self.ld32(ga, 0); self.lset(gen);
        self.op(0x05);
        self.ld32(b.idx, 16); self.lset(slen); self.ld32(b.idx, 20); self.lset(cap);
        self.lget(slen); self.lget(cap); self.op(0x4F); self.code.extend_from_slice(&[0x04, 0x40]);
        self.lget(cap); self.op(0x45); self.code.extend_from_slice(&[0x04, 0x7F]); self.i32_const(4);
        self.op(0x05); self.lget(cap); self.i32_const(2); self.op(0x6C); self.op(0x0B); self.lset(nc);
        for (off, stride) in [(0u32, esz), (4, 4), (8, 1), (12, 4)] {
            self.lget(nc); self.i32_const(stride); self.op(0x6C); self.call_fn(self.rt.alloc_zero); self.lset(tmp);
            self.lget(tmp); self.ld32(b.idx, off); self.lget(cap); self.i32_const(stride); self.op(0x6C); self.call_fn(self.rt.memcpy);
            self.st32(b.idx, off, tmp);
        }
        self.st32(b.idx, 20, nc); self.op(0x0B);
        self.lget(slen); self.lset(slot);
        self.lget(b.idx); self.lget(slen); self.i32_const(1); self.op(0x6A); self.mem(0x36, 2, 16);
        self.i32_const(1); self.lset(gen);
        let ga2 = self.elem_addr_from_hdr(b.idx, 4, slot, 4); self.st32(ga2, 0, gen);
        self.op(0x0B);

        self.ld32(b.idx, 8); self.lget(slot); self.op(0x6A); self.i32_const(1); self.mem(0x3A, 0, 0);
        let va = self.elem_addr_from_hdr(b.idx, 0, slot, esz); self.emit_store_at(va, 0, vl, &el);
        self.lget(b.idx); self.ld32(b.idx, 28); self.i32_const(1); self.op(0x6A); self.mem(0x36, 2, 28);
        self.lget(slot); self.op(0xAD); self.lget(gen); self.op(0xAD); self.i64_const(32); self.op(0x86); self.op(0x84);
        Ok(())
    }

    fn emit_pool_validate(&mut self, hdr: u32, handle: &HirExpr) -> Result<(u32, u32), String> {
        self.emit_expr(handle)?;
        let (h, slot, gen) = (self.alloc_local(WasmValType::I64), self.i32_loc(), self.i32_loc());
        self.lset(h); self.lget(h); self.op(0xA7); self.lset(slot);
        self.lget(h); self.i64_const(32); self.op(0x88); self.op(0xA7); self.lset(gen);
        self.lget(slot); self.ld32(hdr, 16); self.op(0x4F); self.trap_if();
        self.ld32(hdr, 8); self.lget(slot); self.op(0x6A); self.mem(0x2D, 0, 0); self.op(0x45); self.trap_if();
        let ga = self.elem_addr_from_hdr(hdr, 4, slot, 4); self.ld32(ga, 0); self.lget(gen); self.op(0x47); self.trap_if();
        Ok((slot, gen))
    }

    fn emit_pool_free(&mut self, pool: &str, handle: &HirExpr) -> Result<(), String> {
        let b = self.lookup(pool)?; let (slot, gen) = self.emit_pool_validate(b.idx, handle)?;
        self.ld32(b.idx, 8); self.lget(slot); self.op(0x6A); self.i32_const(0); self.mem(0x3A, 0, 0);
        let ng = self.i32_loc();
        self.lget(gen); self.i32_const(1); self.op(0x6A); self.ltee(ng);
        self.op(0x45); self.code.extend_from_slice(&[0x04, 0x40]); self.i32_const(1); self.lset(ng); self.op(0x0B);
        let ga = self.elem_addr_from_hdr(b.idx, 4, slot, 4); self.st32(ga, 0, ng);
        self.lget(b.idx); self.ld32(b.idx, 28); self.i32_const(1); self.op(0x6B); self.mem(0x36, 2, 28);
        let fl = self.i32_loc(); self.ld32(b.idx, 24); self.lset(fl);
        let fa = self.elem_addr_from_hdr(b.idx, 12, fl, 4); self.st32(fa, 0, slot);
        self.lget(b.idx); self.lget(fl); self.i32_const(1); self.op(0x6A); self.mem(0x36, 2, 24);
        Ok(())
    }

    fn emit_reduce(&mut self, op: ReduceOp, source: &HirExpr, rty: &HirType) -> Result<(), String> {
        self.emit_expr(source)?;
        let (hdr, data, len) = (self.i32_loc(), self.i32_loc(), self.i32_loc());
        self.lset(hdr); self.ld32(hdr, 0); self.lset(data); self.ld32(hdr, 4); self.lset(len);
        if source.ty == HirType::Buffer {
            match op {
                ReduceOp::Sum => {
                    let acc = self.alloc_local(WasmValType::I64); self.i64_const(0); self.lset(acc);
                    self.emit_u32_loop(0, len, |s, i| {
                        s.lget(acc); s.lget(data); s.lget(i); s.op(0x6A); s.mem(0x2D, 0, 0); s.op(0xAD); s.op(0x7C); s.lset(acc); Ok(())
                    })?;
                    self.lget(acc);
                }
                ReduceOp::Max => {
                    let (acc, cur) = (self.i32_loc(), self.i32_loc()); self.i32_const(0); self.lset(acc);
                    self.emit_u32_loop(0, len, |s, i| {
                        s.lget(data); s.lget(i); s.op(0x6A); s.mem(0x2D, 0, 0); s.ltee(cur);
                        s.lget(acc); s.op(0x4B); s.code.extend_from_slice(&[0x04, 0x40]); s.lget(cur); s.lset(acc); s.op(0x0B); Ok(())
                    })?;
                    self.lget(acc);
                }
            }
            return Ok(());
        }
        let HirType::Prim(p) = *rty else { return Err("reduce needs prim".into()); };
        let vt = hir_to_wasm_valtype(rty).unwrap();
        let (acc, cur, esz) = (self.alloc_local(vt), self.alloc_local(vt), self.layouts.type_size(rty) as i32);
        self.lget(len); self.op(0x45); self.op(0x04); self.op(vt.byte());
        match (op, p) {
            (ReduceOp::Sum, PrimType::I64 | PrimType::U64) => self.i64_const(0),
            (ReduceOp::Sum, PrimType::F32) => self.f32_const(0.0), (ReduceOp::Sum, PrimType::F64) => self.f64_const(0.0),
            (ReduceOp::Sum, _) | (ReduceOp::Max, PrimType::U32 | PrimType::U8) => self.i32_const(0),
            (ReduceOp::Max, PrimType::I32) => self.i32_const(i32::MIN), (ReduceOp::Max, PrimType::I64) => self.i64_const(i64::MIN),
            (ReduceOp::Max, PrimType::U64) => self.i64_const(0), (ReduceOp::Max, PrimType::F32) => self.f32_const(f32::NEG_INFINITY),
            (ReduceOp::Max, PrimType::F64) => self.f64_const(f64::NEG_INFINITY), _ => self.i32_const(0),
        }
        self.op(0x05);
        self.emit_load_at(data, 0, rty); self.lset(acc);
        self.emit_u32_loop(1, len, |s, i| {
            let addr = s.elem_addr(data, i, esz); s.emit_load_at(addr, 0, rty); s.lset(cur);
            if op == ReduceOp::Sum {
                s.lget(acc); s.lget(cur);
                s.op(match p { PrimType::I64 | PrimType::U64 => 0x7C, PrimType::F32 => 0x92, PrimType::F64 => 0xA0, _ => 0x6A });
                if p == PrimType::U8 { s.i32_const(0xFF); s.op(0x71); }
                s.lset(acc);
            } else {
                s.lget(cur); s.lget(acc);
                s.op(match p { PrimType::I32 => 0x4A, PrimType::U32 | PrimType::U8 => 0x4B, PrimType::I64 => 0x55, PrimType::U64 => 0x56, PrimType::F32 => 0x5E, PrimType::F64 => 0x64, _ => 0x4A });
                s.code.extend_from_slice(&[0x04, 0x40]); s.lget(cur); s.lset(acc); s.op(0x0B);
            }
            Ok(())
        })?;
        self.lget(acc); self.op(0x0B); Ok(())
    }

    fn eval_caps(&mut self, caps: &[HirExpr]) -> Result<Vec<u32>, String> {
        let mut out = Vec::with_capacity(caps.len());
        for c in caps { self.emit_expr(c)?; if let Some(vt) = hir_to_wasm_valtype(&c.ty) { let l = self.alloc_local(vt); self.lset(l); out.push(l); } }
        Ok(out)
    }

    fn emit_hof_map(&mut self, source: &HirExpr, lifted: &str, caps: &[HirExpr], rty: &HirType) -> Result<(), String> {
        let &fidx = self.fn_indices.get(lifted).ok_or("missing lifted fn")?;
        let (HirType::Slice(in_el), HirType::Slice(out_el)) = (&source.ty, rty) else { return Err("map needs Slice".into()); };
        let (in_sz, out_sz) = (self.layouts.type_size(in_el) as i32, self.layouts.type_size(out_el) as i32);
        self.emit_expr(source)?; let sh = self.i32_loc(); self.lset(sh);
        let cap_locs = self.eval_caps(caps)?;
        let (sd, len, od, oh) = (self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc());
        self.ld32(sh, 0); self.lset(sd); self.ld32(sh, 4); self.lset(len);
        self.lget(len); self.i32_const(out_sz); self.op(0x6C); self.call_fn(self.rt.alloc); self.lset(od);
        self.emit_u32_loop(0, len, |s, i| {
            for &c in &cap_locs { s.lget(c); }
            let sa = s.elem_addr(sd, i, in_sz); s.emit_load_at(sa, 0, in_el); s.call_fn(fidx);
            let rv = s.alloc_local(hir_to_wasm_valtype(out_el).unwrap()); s.lset(rv);
            let da = s.elem_addr(od, i, out_sz); s.emit_store_at(da, 0, rv, out_el); Ok(())
        })?;
        self.alloc_const(HDR_SLICE_BYTES); self.lset(oh); self.st32(oh, 0, od); self.st32(oh, 4, len); self.lget(oh); Ok(())
    }

    fn emit_hof_filter(&mut self, source: &HirExpr, lifted: &str, caps: &[HirExpr], rty: &HirType) -> Result<(), String> {
        let &fidx = self.fn_indices.get(lifted).ok_or("missing lifted fn")?;
        let HirType::Slice(el) = rty else { return Err("filter needs Slice".into()); };
        let esz = self.layouts.type_size(el) as i32;
        self.emit_expr(source)?; let sh = self.i32_loc(); self.lset(sh);
        let cap_locs = self.eval_caps(caps)?;
        let (sd, len, od, olen, oh) = (self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc(), self.i32_loc());
        let cur = self.alloc_local(hir_to_wasm_valtype(el).unwrap());
        self.ld32(sh, 0); self.lset(sd); self.ld32(sh, 4); self.lset(len);
        self.lget(len); self.i32_const(esz); self.op(0x6C); self.call_fn(self.rt.alloc); self.lset(od);
        self.i32_const(0); self.lset(olen);
        self.emit_u32_loop(0, len, |s, i| {
            let sa = s.elem_addr(sd, i, esz); s.emit_load_at(sa, 0, el); s.lset(cur);
            for &c in &cap_locs { s.lget(c); }
            s.lget(cur); s.call_fn(fidx); s.code.extend_from_slice(&[0x04, 0x40]);
            let da = s.elem_addr(od, olen, esz); s.emit_store_at(da, 0, cur, el);
            s.lget(olen); s.i32_const(1); s.op(0x6A); s.lset(olen); s.op(0x0B); Ok(())
        })?;
        self.alloc_const(HDR_SLICE_BYTES); self.lset(oh); self.st32(oh, 0, od); self.st32(oh, 4, olen); self.lget(oh); Ok(())
    }

    fn emit_hof_reduce(&mut self, source: &HirExpr, init: &HirExpr, lifted: &str, caps: &[HirExpr], rty: &HirType) -> Result<(), String> {
        let &fidx = self.fn_indices.get(lifted).ok_or("missing lifted fn")?;
        let HirType::Slice(el) = &source.ty else { return Err("reduce needs Slice".into()); };
        let esz = self.layouts.type_size(el) as i32;
        self.emit_expr(source)?; let sh = self.i32_loc(); self.lset(sh);
        self.emit_expr(init)?; let acc = self.alloc_local(hir_to_wasm_valtype(rty).unwrap()); self.lset(acc);
        let cap_locs = self.eval_caps(caps)?;
        let (sd, len) = (self.i32_loc(), self.i32_loc());
        self.ld32(sh, 0); self.lset(sd); self.ld32(sh, 4); self.lset(len);
        self.emit_u32_loop(0, len, |s, i| {
            for &c in &cap_locs { s.lget(c); }
            s.lget(acc); let sa = s.elem_addr(sd, i, esz); s.emit_load_at(sa, 0, el); s.call_fn(fidx); s.lset(acc); Ok(())
        })?;
        self.lget(acc); Ok(())
    }

    fn emit_match(&mut self, scrutinee: &HirExpr, arms: &[HirMatchArm], rty: &HirType) -> Result<(), String> {
        self.emit_expr(scrutinee)?;
        let scrut = self.alloc_local(hir_to_wasm_valtype(&scrutinee.ty).ok_or("void scrutinee")?); self.lset(scrut);
        let rloc = hir_to_wasm_valtype(rty).map(|vt| self.alloc_local(vt));
        self.code.extend_from_slice(&[0x02, 0x40]);
        for arm in arms {
            self.code.extend_from_slice(&[0x02, 0x40]);
            self.push_scope();
            self.emit_pat(&arm.pattern, scrut, &scrutinee.ty)?;
            self.emit_stmts(&arm.body)?;
            if let Some(ve) = &arm.value {
                self.emit_expr(ve)?;
                if let Some(rl) = rloc { self.lset(rl); } else if hir_to_wasm_valtype(&ve.ty).is_some() { self.op(0x1A); }
            }
            self.pop_scope(); self.br(1); self.op(0x0B);
        }
        self.op(0x00); self.op(0x0B);
        if let Some(rl) = rloc { self.lget(rl); }
        Ok(())
    }

    fn emit_pat(&mut self, pat: &HirPattern, vloc: u32, vty: &HirType) -> Result<(), String> {
        match pat {
            HirPattern::Wildcard => {}
            HirPattern::Binding(n) => self.def_var(n.clone(), LocalBind { idx: vloc, ty: vty.clone(), is_scalar_inout: false }),
            HirPattern::BoolLit(b) => { self.lget(vloc); self.i32_const(if *b { 1 } else { 0 }); self.op(0x47); self.br_if(0); }
            HirPattern::IntLit(k) => {
                self.lget(vloc);
                if matches!(vty, HirType::Prim(PrimType::I64 | PrimType::U64)) { self.i64_const(*k); self.op(0x52); }
                else { self.i32_const(*k as i32); self.op(0x47); }
                self.br_if(0);
            }
            HirPattern::Variant { tag, bindings, .. } => {
                let HirType::Enum(en) = vty else { return Err("variant on non-enum".into()); };
                let el = self.layouts.enums.get(en).ok_or("unknown enum")?.clone();
                let vl = el.variants.iter().find(|v| v.tag == *tag).ok_or("unknown tag")?.clone();
                self.ld32(vloc, 0); self.i32_const(*tag as i32); self.op(0x47); self.br_if(0);
                for (bp, (pty, poff, _)) in bindings.iter().zip(vl.payload_fields.iter()) {
                    if let Some(vt) = hir_to_wasm_valtype(pty) {
                        let pl = self.alloc_local(vt); self.emit_load_at(vloc, *poff, pty); self.lset(pl);
                        self.emit_pat(bp, pl, pty)?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn collect_hoistable_slices(stmts: &[HirStmt]) -> Vec<String> {
    let (mut used, mut dirty) = (Vec::new(), HashSet::new());
    scan_hoist_stmts(stmts, &mut used, &mut dirty);
    let mut seen = HashSet::new();
    used.into_iter().filter(|n| !dirty.contains(n) && seen.insert(n.clone())).collect()
}

fn scan_hoist_stmts(stmts: &[HirStmt], used: &mut Vec<String>, dirty: &mut HashSet<String>) {
    for s in stmts {
        match s {
            HirStmt::Let { name, value, .. } => { dirty.insert(name.clone()); scan_hoist_expr(value, used, dirty); }
            HirStmt::Assign { name, value, .. } => { dirty.insert(name.clone()); scan_hoist_expr(value, used, dirty); }
            HirStmt::FieldSet { var, value, .. } => { dirty.insert(var.clone()); scan_hoist_expr(value, used, dirty); }
            HirStmt::IndexSet { target, target_ty, index, value, .. } => {
                if matches!(target_ty, HirType::Slice(_) | HirType::SharedSlice(_)) { used.push(target.clone()); }
                scan_hoist_expr(index, used, dirty); scan_hoist_expr(value, used, dirty);
            }
            HirStmt::TableColSet { index, value, .. } | HirStmt::TableRowSet { index, value, .. } => {
                scan_hoist_expr(index, used, dirty); scan_hoist_expr(value, used, dirty);
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                scan_hoist_expr(cond, used, dirty); scan_hoist_stmts(then_body, used, dirty); scan_hoist_stmts(else_body, used, dirty);
            }
            HirStmt::ForRange { var, start, end, body, .. } => {
                dirty.insert(var.clone()); scan_hoist_expr(start, used, dirty); scan_hoist_expr(end, used, dirty); scan_hoist_stmts(body, used, dirty);
            }
            HirStmt::While { cond, body, .. } => { scan_hoist_expr(cond, used, dirty); scan_hoist_stmts(body, used, dirty); }
            HirStmt::Match { scrutinee, arms, .. } => {
                scan_hoist_expr(scrutinee, used, dirty);
                for a in arms { scan_hoist_stmts(&a.body, used, dirty); if let Some(v) = &a.value { scan_hoist_expr(v, used, dirty); } }
            }
            HirStmt::Lease { body, .. } => scan_hoist_stmts(body, used, dirty),
            HirStmt::Return { value: Some(v), .. } | HirStmt::Pre { cond: v, .. }
            | HirStmt::ExprStmt { expr: v, .. } | HirStmt::AwaitSlot { expr: Some(v), .. } => scan_hoist_expr(v, used, dirty),
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
        }
    }
}

fn scan_hoist_expr(e: &HirExpr, used: &mut Vec<String>, dirty: &mut HashSet<String>) {
    match &e.kind {
        HirExprKind::SliceGet { slice, .. } => if let HirExprKind::Var(vn) = &slice.kind { used.push(vn.clone()); }
        HirExprKind::Call { args, .. } => { for a in args { if let HirExprKind::Var(vn) = &a.kind { dirty.insert(vn.clone()); } } }
        HirExprKind::MatchExpr { arms, .. } => for a in arms { scan_hoist_stmts(&a.body, used, dirty); },
        HirExprKind::BlockExpr { stmts, .. } => scan_hoist_stmts(stmts, used, dirty),
        _ => {}
    }
    e.for_each_child(&mut |c| scan_hoist_expr(c, used, dirty));
}
