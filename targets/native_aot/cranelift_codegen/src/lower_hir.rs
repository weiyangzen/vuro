// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complete Cranelift CLIF IR lowering for monomorphized Vuro v2.0 HIR (`HirModule`).

use std::collections::HashMap;

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::{
    types, AbiParam, AtomicRmwOp, InstBuilder, MemFlags, Signature, SourceLoc,
    StackSlotData, StackSlotKind, TrapCode, Value as ClVal,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::ObjectModule;
use linear_contract_checker::CheckReport;
use vuro_v15_codegen::layout::{is_aggregate_type, is_scalar_type};
use vuro_v15_codegen::{CodegenStats, LayoutTable, ProofIndex};
use vuro_v15_unified::{
    BinOp, HirExpr, HirExprKind, HirFn, HirMatchArm, HirModule, HirParam, HirPattern, HirStmt,
    HirType, MathOp, PrimType, ReduceOp, Span, UnaryOp,
};

use crate::runtime::{
    RuntimeFns, TRAP_BOUNDS, TRAP_DIV_ZERO, TRAP_NEG_SIZE, TRAP_NON_EXHAUSTIVE, TRAP_PRECOND,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompiledLineMapping {
    pub start_offset: u32,
    pub end_offset: u32,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct CompiledFnMeta {
    pub vuro_name: String,
    pub symbol_name: String,
    pub func_id: FuncId,
    pub code_size: u32,
    pub def_line: u32,
    pub params: Vec<(String, HirType, bool)>,
    pub ret: HirType,
    pub line_map: Vec<CompiledLineMapping>,
}

#[derive(Debug, Clone)]
pub enum EntryHarness {
    None,
    SinglePrint { fn_name: String },
    BatchPrint { fn_names: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolStyle {
    Prefixed,
    CAbiDirect,
}

pub fn native_symbol_name(f: &HirFn, style: SymbolStyle) -> String {
    match style {
        SymbolStyle::Prefixed => format!("vf_{}", f.name),
        SymbolStyle::CAbiDirect => f.attrs.export.clone().unwrap_or_else(|| f.name.clone()),
    }
}

pub fn hir_to_cl_type(ty: &HirType, ptr_ty: types::Type) -> Option<types::Type> {
    match ty {
        HirType::Prim(PrimType::Void) => None,
        HirType::Prim(PrimType::I32 | PrimType::U32 | PrimType::U8 | PrimType::Bool) => Some(types::I32),
        HirType::Prim(PrimType::I64 | PrimType::U64) | HirType::Handle(_) => Some(types::I64),
        HirType::Prim(PrimType::F32) => Some(types::F32),
        HirType::Prim(PrimType::F64) => Some(types::F64),
        _ => Some(ptr_ty),
    }
}

fn fn_cl_sig(m: &ObjectModule, params: &[HirParam], ret: &HirType, ptr_ty: types::Type) -> Signature {
    let mut sig = m.make_signature();
    for p in params {
        if p.ty == HirType::Prim(PrimType::Void) { continue; }
        let ty = if p.is_inout && is_scalar_type(&p.ty) { ptr_ty } else { hir_to_cl_type(&p.ty, ptr_ty).unwrap_or(ptr_ty) };
        sig.params.push(AbiParam::new(ty));
    }
    if let Some(rt) = hir_to_cl_type(ret, ptr_ty) { sig.returns.push(AbiParam::new(rt)); }
    sig
}

fn store_ty_size(ty: &HirType, layouts: &LayoutTable) -> u32 {
    match ty {
        HirType::Prim(p) => p.byte_size(),
        HirType::Handle(_) => 8,
        HirType::Struct(_) | HirType::Enum(_) => layouts.type_size(ty),
        _ => 8,
    }
}

#[derive(Debug, Clone)]
pub struct LoweredObjectStats {
    pub codegen_stats: CodegenStats,
    pub compiled_fns: Vec<CompiledFnMeta>,
}

#[allow(clippy::too_many_arguments)]
pub fn lower_hir_module(
    obj_module: &mut ObjectModule, hir: &HirModule, rt: &RuntimeFns, report: Option<&CheckReport>,
    symbol_style: SymbolStyle, verify_ir: bool, harness: &EntryHarness,
) -> Result<LoweredObjectStats, String> {
    let (layouts, proof, ptr_ty) = (LayoutTable::build(hir), ProofIndex::from_report(report), rt.ptr_ty);
    let (mut fn_ids, mut fn_syms) = (HashMap::new(), HashMap::new());
    for ex in &hir.externs {
        let sig = fn_cl_sig(obj_module, &ex.params, &ex.ret, ptr_ty);
        let id = obj_module.declare_function(&ex.name, Linkage::Import, &sig).map_err(|e| format!("declare extern `{}`: {e}", ex.name))?;
        fn_ids.insert(ex.name.clone(), id);
        fn_syms.insert(ex.name.clone(), ex.name.clone());
    }
    for f in &hir.functions {
        let sym = native_symbol_name(f, symbol_style);
        let sig = fn_cl_sig(obj_module, &f.params, &f.ret, ptr_ty);
        let lk = if f.attrs.is_lifted_closure { Linkage::Local } else { Linkage::Export };
        let id = obj_module.declare_function(&sym, lk, &sig).map_err(|e| format!("declare fn `{}`: {e}", f.name))?;
        fn_ids.insert(f.name.clone(), id);
        fn_syms.insert(f.name.clone(), sym);
    }

    let mut stats = CodegenStats { emitted_functions: hir.functions.len(), ..CodegenStats::default() };
    let mut compiled_fns = Vec::with_capacity(hir.functions.len());
    let (mut ctx, mut fb_ctx) = (obj_module.make_context(), FunctionBuilderContext::new());

    for f in &hir.functions {
        ctx.clear();
        ctx.func.signature = fn_cl_sig(obj_module, &f.params, &f.ret, ptr_ty);
        let fid = fn_ids[&f.name];
        let mut loc_table = vec![(0u32, 0u32)];
        {
            let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
            let mut l = FnLowerer {
                obj_module, hir, layouts: &layouts, proof: &proof, rt, fn_ids: &fn_ids, cur_fn: f,
                fb: &mut fb, scopes: vec![HashMap::new()], next_var: 0, terminated: false,
                stats: &mut stats, loc_table: &mut loc_table,
            };
            l.compile_fn()?;
            fb.finalize();
        }
        if verify_ir {
            cranelift_codegen::verify_function(&ctx.func, obj_module.isa())
                .map_err(|e| format!("CLIF verify failed for `{}`: {e}", f.name))?;
        }
        obj_module.define_function(fid, &mut ctx).map_err(|e| format!("define fn `{}`: {e}", f.name))?;
        let compiled = ctx.compiled_code().ok_or_else(|| format!("missing code `{}`", f.name))?;
        let mut line_map = Vec::new();
        for sl in compiled.buffer.get_srclocs_sorted() {
            let idx = sl.loc.bits() as usize;
            if idx > 0 && idx < loc_table.len() && loc_table[idx].0 > 0 {
                line_map.push(CompiledLineMapping {
                    start_offset: sl.start, end_offset: sl.end, line: loc_table[idx].0, col: loc_table[idx].1,
                });
            }
        }
        compiled_fns.push(CompiledFnMeta {
            vuro_name: f.name.clone(), symbol_name: fn_syms[&f.name].clone(), func_id: fid,
            code_size: compiled.code_buffer().len() as u32, def_line: f.span.line.max(1),
            params: f.params.iter().map(|p| (p.name.clone(), p.ty.clone(), p.is_inout)).collect(),
            ret: f.ret.clone(), line_map,
        });
    }

    match harness {
        EntryHarness::None => {}
        EntryHarness::SinglePrint { fn_name } => emit_main_harness(obj_module, hir, rt, &fn_ids, &[fn_name.clone()], verify_ir)?,
        EntryHarness::BatchPrint { fn_names } => emit_main_harness(obj_module, hir, rt, &fn_ids, fn_names, verify_ir)?,
    }
    Ok(LoweredObjectStats { codegen_stats: stats, compiled_fns })
}

fn emit_main_harness(
    obj_module: &mut ObjectModule, hir: &HirModule, rt: &RuntimeFns,
    fn_ids: &HashMap<String, FuncId>, fn_names: &[String], verify_ir: bool,
) -> Result<(), String> {
    let mut sig = obj_module.make_signature();
    sig.returns.push(AbiParam::new(types::I32));
    let main_id = obj_module.declare_function("main", Linkage::Export, &sig).map_err(|e| format!("declare main: {e}"))?;
    let (mut ctx, mut fb_ctx) = (obj_module.make_context(), FunctionBuilderContext::new());
    ctx.func.signature = sig;
    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
        let entry = fb.create_block();
        fb.switch_to_block(entry); fb.seal_block(entry);
        let wi64 = obj_module.declare_func_in_func(rt.rt_write_i64, fb.func);
        let wu64 = obj_module.declare_func_in_func(rt.rt_write_u64, fb.func);
        for name in fn_names {
            let func = hir.find_fn(name).ok_or_else(|| format!("entry `{name}` not found"))?;
            let fid = *fn_ids.get(name).ok_or_else(|| format!("entry `{name}` undeclared"))?;
            let fref = obj_module.declare_func_in_func(fid, fb.func);
            let call = fb.ins().call(fref, &[]);
            match &func.ret {
                HirType::Prim(PrimType::I32) => { let v = fb.inst_results(call)[0]; let x = fb.ins().sextend(types::I64, v); fb.ins().call(wi64, &[x]); }
                HirType::Prim(PrimType::I64) => { let v = fb.inst_results(call)[0]; fb.ins().call(wi64, &[v]); }
                HirType::Prim(PrimType::U32 | PrimType::U8 | PrimType::Bool) => { let v = fb.inst_results(call)[0]; let x = fb.ins().uextend(types::I64, v); fb.ins().call(wu64, &[x]); }
                HirType::Prim(PrimType::U64) | HirType::Handle(_) => { let v = fb.inst_results(call)[0]; fb.ins().call(wu64, &[v]); }
                HirType::Prim(PrimType::F32) => { let v = fb.inst_results(call)[0]; let b = fb.ins().bitcast(types::I32, MemFlags::new(), v); let x = fb.ins().uextend(types::I64, b); fb.ins().call(wu64, &[x]); }
                HirType::Prim(PrimType::F64) => { let v = fb.inst_results(call)[0]; let x = fb.ins().bitcast(types::I64, MemFlags::new(), v); fb.ins().call(wu64, &[x]); }
                _ => { let z = fb.ins().iconst(types::I64, 0); fb.ins().call(wi64, &[z]); }
            }
        }
        let z = fb.ins().iconst(types::I32, 0);
        fb.ins().return_(&[z]);
        fb.finalize();
    }
    if verify_ir {
        cranelift_codegen::verify_function(&ctx.func, obj_module.isa()).map_err(|e| format!("verify main: {e}"))?;
    }
    obj_module.define_function(main_id, &mut ctx).map_err(|e| format!("define main: {e}"))
}

#[derive(Clone)]
struct LocalBind { var: Variable, ty: HirType, is_scalar_inout: bool }

struct FnLowerer<'a, 'b> {
    obj_module: &'a mut ObjectModule,
    hir: &'a HirModule,
    layouts: &'a LayoutTable,
    proof: &'a ProofIndex,
    rt: &'a RuntimeFns,
    fn_ids: &'a HashMap<String, FuncId>,
    cur_fn: &'a HirFn,
    fb: &'a mut FunctionBuilder<'b>,
    scopes: Vec<HashMap<String, LocalBind>>,
    next_var: u32,
    terminated: bool,
    stats: &'a mut CodegenStats,
    loc_table: &'a mut Vec<(u32, u32)>,
}

impl<'a, 'b> FnLowerer<'a, 'b> {
    fn set_span(&mut self, span: Span) {
        if span.line > 0 {
            let id = self.loc_table.len() as u32;
            self.loc_table.push((span.line, span.col));
            self.fb.set_srcloc(SourceLoc::new(id));
        }
    }

    fn fresh_var(&mut self, ty: types::Type) -> Variable {
        let v = Variable::from_u32(self.next_var);
        self.next_var += 1;
        self.fb.declare_var(v, ty);
        v
    }

    fn push_scope(&mut self) { self.scopes.push(HashMap::new()); }
    fn pop_scope(&mut self) { self.scopes.pop(); }

    fn lookup(&self, name: &str) -> Result<LocalBind, String> {
        self.scopes.iter().rev().find_map(|s| s.get(name).cloned())
            .ok_or_else(|| format!("fn `{}`: unbound `{name}`", self.cur_fn.name))
    }

    fn define_local(&mut self, name: &str, ty: HirType, is_scalar_inout: bool, val: ClVal) {
        let cl = if is_scalar_inout { self.rt.ptr_ty } else { hir_to_cl_type(&ty, self.rt.ptr_ty).unwrap_or(self.rt.ptr_ty) };
        let var = self.fresh_var(cl);
        self.fb.def_var(var, val);
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name.to_string(), LocalBind { var, ty, is_scalar_inout });
        }
    }

    fn call_rt(&mut self, id: FuncId, args: &[ClVal]) -> Vec<ClVal> {
        let fr = self.obj_module.declare_func_in_func(id, self.fb.func);
        let inst = self.fb.ins().call(fr, args);
        self.fb.inst_results(inst).to_vec()
    }

    fn alloc_bytes(&mut self, bytes: u32) -> ClVal {
        let sz = self.fb.ins().iconst(self.rt.ptr_ty, bytes.max(1) as i64);
        self.call_rt(self.rt.rt_alloc, &[sz])[0]
    }

    fn memcpy_bytes(&mut self, dst: ClVal, src: ClVal, bytes: u32) {
        let sz = self.fb.ins().iconst(self.rt.ptr_ty, bytes as i64);
        self.call_rt(self.rt.rt_memcpy, &[dst, src, sz]);
    }

    fn clone_value(&mut self, ty: &HirType, val: ClVal) -> Result<ClVal, String> {
        match ty {
            HirType::Struct(_) | HirType::Enum(_) => {
                let sz = self.layouts.type_size(ty);
                let dst = self.alloc_bytes(sz);
                self.memcpy_bytes(dst, val, sz);
                Ok(dst)
            }
            HirType::Buffer => Ok(self.call_rt(self.rt.rt_buf_clone, &[val])[0]),
            HirType::Slice(_) => Ok(self.call_rt(self.rt.rt_slice_clone, &[val])[0]),
            HirType::Table(sn) => self.clone_table(sn, val),
            _ => Ok(val),
        }
    }

    fn clone_table(&mut self, sn: &str, src: ClVal) -> Result<ClVal, String> {
        let layout = self.hir.soa_layout(sn).ok_or_else(|| format!("missing SoA `{sn}`"))?;
        let (p, mf, ncols) = (self.rt.ptr_ty, MemFlags::trusted(), layout.columns.len());
        let (len, cap) = (self.fb.ins().load(types::I32, mf, src, 0), self.fb.ins().load(types::I32, mf, src, 4));
        let nh = self.alloc_bytes(16 + (ncols as u32) * 8);
        self.fb.ins().store(mf, len, nh, 0);
        self.fb.ins().store(mf, cap, nh, 4);
        let ncv = self.fb.ins().iconst(types::I32, ncols as i64);
        self.fb.ins().store(mf, ncv, nh, 8);
        let (cp, lp) = (self.fb.ins().uextend(p, cap), self.fb.ins().uextend(p, len));
        for (ci, col) in layout.columns.iter().enumerate() {
            let (esz, off) = (store_ty_size(&col.ty, self.layouts) as i64, 16 + (ci as i32) * 8);
            let sc = self.fb.ins().load(p, mf, src, off);
            let asz = self.fb.ins().imul_imm(cp, esz);
            let dc = self.call_rt(self.rt.rt_alloc, &[asz])[0];
            let csz = self.fb.ins().imul_imm(lp, esz);
            self.call_rt(self.rt.rt_memcpy, &[dc, sc, csz]);
            self.fb.ins().store(mf, dc, nh, off);
        }
        Ok(nh)
    }

    fn default_val(&mut self, ty: &HirType) -> Result<Option<ClVal>, String> {
        Ok(match ty {
            HirType::Prim(PrimType::Void) => None,
            HirType::Prim(PrimType::I32 | PrimType::U32 | PrimType::U8 | PrimType::Bool) => Some(self.fb.ins().iconst(types::I32, 0)),
            HirType::Prim(PrimType::I64 | PrimType::U64) | HirType::Handle(_) => Some(self.fb.ins().iconst(types::I64, 0)),
            HirType::Prim(PrimType::F32) => Some(self.fb.ins().f32const(0.0)),
            HirType::Prim(PrimType::F64) => Some(self.fb.ins().f64const(0.0)),
            HirType::Struct(_) | HirType::Enum(_) => Some(self.alloc_bytes(self.layouts.type_size(ty))),
            HirType::Table(sn) => { let z = self.fb.ins().iconst(types::I32, 0); Some(self.emit_table_new(sn, z)?) }
            HirType::Pool(el) => { let z = self.fb.ins().iconst(types::I32, 0); let e = self.fb.ins().iconst(types::I32, store_ty_size(el, self.layouts) as i64); Some(self.call_rt(self.rt.rt_pool_new, &[z, e])[0]) }
            HirType::Slice(el) | HirType::SharedSlice(el) => { let z = self.fb.ins().iconst(types::I32, 0); let e = self.fb.ins().iconst(types::I32, store_ty_size(el, self.layouts) as i64); Some(self.call_rt(self.rt.rt_slice_new, &[z, e])[0]) }
            HirType::Buffer => { let z = self.fb.ins().iconst(types::I32, 0); Some(self.call_rt(self.rt.rt_buf_new, &[z])[0]) }
        })
    }

    fn load_typed(&mut self, addr: ClVal, off: i32, ty: &HirType) -> Result<Option<ClVal>, String> {
        let mf = MemFlags::trusted();
        Ok(match ty {
            HirType::Prim(PrimType::Void) => None,
            HirType::Prim(PrimType::U8 | PrimType::Bool) => Some(self.fb.ins().uload8(types::I32, mf, addr, off)),
            HirType::Prim(PrimType::I32 | PrimType::U32) => Some(self.fb.ins().load(types::I32, mf, addr, off)),
            HirType::Prim(PrimType::I64 | PrimType::U64) | HirType::Handle(_) => Some(self.fb.ins().load(types::I64, mf, addr, off)),
            HirType::Prim(PrimType::F32) => Some(self.fb.ins().load(types::F32, mf, addr, off)),
            HirType::Prim(PrimType::F64) => Some(self.fb.ins().load(types::F64, mf, addr, off)),
            HirType::Struct(_) | HirType::Enum(_) => {
                let sz = self.layouts.type_size(ty);
                let dst = self.alloc_bytes(sz);
                let src = if off == 0 { addr } else { self.fb.ins().iadd_imm(addr, off as i64) };
                self.memcpy_bytes(dst, src, sz);
                Some(dst)
            }
            _ => Some(self.fb.ins().load(self.rt.ptr_ty, mf, addr, off)),
        })
    }

    fn store_typed(&mut self, addr: ClVal, off: i32, ty: &HirType, val: ClVal) {
        let mf = MemFlags::trusted();
        match ty {
            HirType::Prim(PrimType::Void) => {}
            HirType::Prim(PrimType::U8 | PrimType::Bool) => { self.fb.ins().istore8(mf, val, addr, off); }
            HirType::Struct(_) | HirType::Enum(_) => {
                let sz = self.layouts.type_size(ty);
                let dst = if off == 0 { addr } else { self.fb.ins().iadd_imm(addr, off as i64) };
                self.memcpy_bytes(dst, val, sz);
            }
            _ => { self.fb.ins().store(mf, val, addr, off); }
        }
    }

    fn compile_fn(&mut self) -> Result<(), String> {
        let entry = self.fb.create_block();
        self.fb.append_block_params_for_function_params(entry);
        self.fb.switch_to_block(entry); self.fb.seal_block(entry);
        self.set_span(self.cur_fn.span);
        let raw_params: Vec<ClVal> = self.fb.block_params(entry).to_vec();
        let mut pi = 0usize;
        for p in &self.cur_fn.params {
            if p.ty == HirType::Prim(PrimType::Void) { continue; }
            let pv = raw_params[pi]; pi += 1;
            let sc_io = p.is_inout && is_scalar_type(&p.ty);
            let stored = if !p.is_inout && !is_scalar_type(&p.ty) { self.clone_value(&p.ty, pv)? } else { pv };
            self.define_local(&p.name, p.ty.clone(), sc_io, stored);
        }
        for pre in &self.cur_fn.preconditions {
            let c = self.lower_expr(pre)?.ok_or("pre void")?;
            self.fb.ins().trapz(c, TrapCode::unwrap_user(TRAP_PRECOND));
        }
        self.lower_stmts(&self.cur_fn.body)?;
        if !self.terminated {
            if let Some(dv) = self.default_val(&self.cur_fn.ret)? { self.fb.ins().return_(&[dv]); } else { self.fb.ins().return_(&[]); }
            self.terminated = true;
        }
        Ok(())
    }

    fn lower_stmts(&mut self, stmts: &[HirStmt]) -> Result<(), String> {
        for s in stmts {
            if self.terminated { break; }
            self.lower_stmt(s)?;
        }
        Ok(())
    }

    fn lower_stmt(&mut self, stmt: &HirStmt) -> Result<(), String> {
        let mf = MemFlags::trusted();
        match stmt {
            HirStmt::Let { name, ty, value, span, .. } => {
                self.set_span(*span);
                if let Some(v) = self.lower_expr(value)? {
                    let owned = if matches!(value.kind, HirExprKind::Var(_))
                        && (is_aggregate_type(ty) || matches!(ty, HirType::Buffer | HirType::Slice(_) | HirType::Table(_)))
                    { self.clone_value(ty, v)? } else { v };
                    self.define_local(name, ty.clone(), false, owned);
                }
            }
            HirStmt::Assign { name, value, span } => {
                self.set_span(*span);
                let b = self.lookup(name)?;
                if let Some(v) = self.lower_expr(value)? {
                    if b.is_scalar_inout { let ptr = self.fb.use_var(b.var); self.store_typed(ptr, 0, &b.ty, v); }
                    else {
                        let ow = if matches!(value.kind, HirExprKind::Var(_)) && !is_scalar_type(&b.ty) { self.clone_value(&b.ty, v)? } else { v };
                        self.fb.def_var(b.var, ow);
                    }
                }
            }
            HirStmt::FieldSet { var, path, value, span } => {
                self.set_span(*span);
                let b = self.lookup(var)?;
                let HirType::Struct(sn) = &b.ty else { return Err("FieldSet non-struct".into()); };
                let (off, fty) = self.layouts.nested_field(sn, path).ok_or("unknown field")?;
                let v = self.lower_expr(value)?.ok_or("FieldSet void")?;
                let base = self.fb.use_var(b.var);
                self.store_typed(base, off as i32, &fty, v);
            }
            HirStmt::IndexSet { target, target_ty, index, value, span } => {
                self.set_span(*span);
                let hdr = self.fb.use_var(self.lookup(target)?.var);
                let len = self.fb.ins().load(types::I32, mf, hdr, 8);
                let idx = self.emit_bounds_index(index, len, *span)?;
                let val = self.lower_expr(value)?.ok_or("IndexSet void")?;
                let data = self.fb.ins().load(self.rt.ptr_ty, mf, hdr, 0);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                match target_ty {
                    HirType::Buffer => { let a = self.fb.ins().iadd(data, ip); self.fb.ins().istore8(mf, val, a, 0); }
                    HirType::Slice(el) => {
                        let off = self.fb.ins().imul_imm(ip, store_ty_size(el, self.layouts) as i64);
                        let a = self.fb.ins().iadd(data, off);
                        self.store_typed(a, 0, el, val);
                    }
                    _ => return Err("bad IndexSet".into()),
                }
            }
            HirStmt::TableColSet { table, struct_name, col_index, index, value, span, .. } => {
                self.set_span(*span);
                let hdr = self.fb.use_var(self.lookup(table)?.var);
                let len = self.fb.ins().load(types::I32, mf, hdr, 0);
                let idx = self.emit_bounds_index(index, len, *span)?;
                let val = self.lower_expr(value)?.ok_or("TableColSet void")?;
                let col = &self.hir.soa_layout(struct_name).ok_or("missing SoA")?.columns[*col_index];
                let cp = self.fb.ins().load(self.rt.ptr_ty, mf, hdr, 16 + (*col_index as i32) * 8);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                let off = self.fb.ins().imul_imm(ip, store_ty_size(&col.ty, self.layouts) as i64);
                let addr = self.fb.ins().iadd(cp, off);
                self.store_typed(addr, 0, &col.ty, val);
            }
            HirStmt::TableRowSet { table, struct_name, index, value, span } => {
                self.set_span(*span);
                let hdr = self.fb.use_var(self.lookup(table)?.var);
                let len = self.fb.ins().load(types::I32, mf, hdr, 0);
                let idx = self.emit_bounds_index(index, len, *span)?;
                let rp = self.lower_expr(value)?.ok_or("TableRowSet void")?;
                self.emit_table_write_row(hdr, struct_name, idx, rp)?;
            }
            HirStmt::If { cond, then_body, else_body, span } => {
                self.set_span(*span);
                let cv = self.lower_expr(cond)?.ok_or("if void")?;
                let (tb, eb, mb) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
                self.fb.ins().brif(cv, tb, &[], eb, &[]);
                self.fb.switch_to_block(tb); self.fb.seal_block(tb);
                self.terminated = false; self.push_scope(); self.lower_stmts(then_body)?; self.pop_scope();
                let tt = self.terminated; if !tt { self.fb.ins().jump(mb, &[]); }
                self.fb.switch_to_block(eb); self.fb.seal_block(eb);
                self.terminated = false; self.push_scope(); self.lower_stmts(else_body)?; self.pop_scope();
                let et = self.terminated; if !et { self.fb.ins().jump(mb, &[]); }
                if !tt || !et { self.fb.switch_to_block(mb); self.fb.seal_block(mb); self.terminated = false; }
                else { self.fb.seal_block(mb); self.terminated = true; }
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, span } => {
                self.set_span(*span);
                let (sv, ev) = (self.lower_expr(start)?.ok_or("for start")?, self.lower_expr(end)?.ok_or("for end")?);
                let is_s = matches!(var_ty, PrimType::I32 | PrimType::I64);
                let (s64, e64) = (self.to_loop_i64(sv, *var_ty), self.to_loop_i64(ev, *var_ty));
                let (hdr, bb, sb, ex) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
                self.fb.append_block_param(hdr, types::I64);
                self.fb.ins().jump(hdr, &[s64]);
                self.fb.switch_to_block(hdr);
                let cur = self.fb.block_params(hdr)[0];
                let cc = match (is_s, *inclusive) {
                    (true, false) => IntCC::SignedLessThan, (true, true) => IntCC::SignedLessThanOrEqual,
                    (false, false) => IntCC::UnsignedLessThan, (false, true) => IntCC::UnsignedLessThanOrEqual,
                };
                let ok = self.fb.ins().icmp(cc, cur, e64);
                self.fb.ins().brif(ok, bb, &[], ex, &[]);
                self.fb.switch_to_block(bb); self.fb.seal_block(bb);
                self.terminated = false; self.push_scope();
                let lv = self.from_loop_i64(cur, *var_ty);
                self.define_local(var, HirType::Prim(*var_ty), false, lv);
                self.lower_stmts(body)?; self.pop_scope();
                if !self.terminated { self.fb.ins().jump(sb, &[]); }
                self.fb.switch_to_block(sb); self.fb.seal_block(sb);
                if *inclusive {
                    let at_end = self.fb.ins().icmp(IntCC::Equal, cur, e64);
                    let ib = self.fb.create_block();
                    self.fb.ins().brif(at_end, ex, &[], ib, &[]);
                    self.fb.switch_to_block(ib); self.fb.seal_block(ib);
                    let nxt = self.fb.ins().iadd_imm(cur, 1);
                    self.fb.ins().jump(hdr, &[nxt]);
                } else {
                    let nxt = self.fb.ins().iadd_imm(cur, 1);
                    self.fb.ins().jump(hdr, &[nxt]);
                }
                self.fb.seal_block(hdr);
                self.fb.switch_to_block(ex); self.fb.seal_block(ex);
                self.terminated = false;
            }
            HirStmt::While { cond, body, span } => {
                self.set_span(*span);
                let (hdr, bb, ex) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
                self.fb.ins().jump(hdr, &[]);
                self.fb.switch_to_block(hdr); self.terminated = false;
                let cv = self.lower_expr(cond)?.ok_or("while cond")?;
                self.fb.ins().brif(cv, bb, &[], ex, &[]);
                self.fb.switch_to_block(bb); self.fb.seal_block(bb);
                self.terminated = false; self.push_scope(); self.lower_stmts(body)?; self.pop_scope();
                if !self.terminated { self.fb.ins().jump(hdr, &[]); }
                self.fb.seal_block(hdr);
                self.fb.switch_to_block(ex); self.fb.seal_block(ex);
                self.terminated = false;
            }
            HirStmt::Match { scrutinee, arms, span } => { self.set_span(*span); let _ = self.lower_match(scrutinee, arms, &HirType::Prim(PrimType::Void))?; }
            HirStmt::Return { value, span } => {
                self.set_span(*span);
                if let Some(ve) = value { if let Some(v) = self.lower_expr(ve)? { self.fb.ins().return_(&[v]); } else { self.fb.ins().return_(&[]); } }
                else { self.fb.ins().return_(&[]); }
                self.terminated = true;
            }
            HirStmt::Lease { body, span, .. } => { self.set_span(*span); self.push_scope(); self.lower_stmts(body)?; self.pop_scope(); }
            HirStmt::Pre { cond, span } => { self.set_span(*span); let c = self.lower_expr(cond)?.ok_or("pre void")?; self.fb.ins().trapz(c, TrapCode::unwrap_user(TRAP_PRECOND)); }
            HirStmt::AwaitSlot { .. } => return Err("AwaitSlot requires async FSM lowering".into()),
            HirStmt::ExprStmt { expr, span } => { self.set_span(*span); let _ = self.lower_expr(expr)?; }
        }
        Ok(())
    }

    fn to_loop_i64(&mut self, v: ClVal, ty: PrimType) -> ClVal {
        match ty { PrimType::I32 => self.fb.ins().sextend(types::I64, v), PrimType::U32 | PrimType::U8 => self.fb.ins().uextend(types::I64, v), _ => v }
    }
    fn from_loop_i64(&mut self, v: ClVal, ty: PrimType) -> ClVal {
        match ty { PrimType::I32 | PrimType::U32 => self.fb.ins().ireduce(types::I32, v), PrimType::U8 => { let x = self.fb.ins().ireduce(types::I32, v); self.fb.ins().band_imm(x, 0xFF) }, _ => v }
    }

    fn emit_nonneg_u32(&mut self, expr: &HirExpr) -> Result<ClVal, String> {
        let v = self.lower_expr(expr)?.ok_or("size void")?;
        match expr.ty {
            HirType::Prim(PrimType::I32) => { let z = self.fb.ins().iconst(types::I32, 0); let ng = self.fb.ins().icmp(IntCC::SignedLessThan, v, z); self.fb.ins().trapnz(ng, TrapCode::unwrap_user(TRAP_NEG_SIZE)); Ok(v) }
            HirType::Prim(PrimType::I64) => { let z = self.fb.ins().iconst(types::I64, 0); let ng = self.fb.ins().icmp(IntCC::SignedLessThan, v, z); self.fb.ins().trapnz(ng, TrapCode::unwrap_user(TRAP_NEG_SIZE)); Ok(self.fb.ins().ireduce(types::I32, v)) }
            HirType::Prim(PrimType::U64) => Ok(self.fb.ins().ireduce(types::I32, v)),
            _ => Ok(v),
        }
    }

    fn emit_bounds_index(&mut self, idx_expr: &HirExpr, len: ClVal, span: Span) -> Result<ClVal, String> {
        let v = self.lower_expr(idx_expr)?.ok_or("idx void")?;
        let elided = self.proof.can_elide_bounds(&self.cur_fn.name, span);
        if elided { self.stats.elided_bounds_checks += 1; } else { self.stats.runtime_bounds_checks += 1; }
        match idx_expr.ty {
            HirType::Prim(PrimType::I32) => {
                if !elided {
                    let z = self.fb.ins().iconst(types::I32, 0);
                    let (ng, ge) = (self.fb.ins().icmp(IntCC::SignedLessThan, v, z), self.fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, v, len));
                    let oob = self.fb.ins().bor(ng, ge);
                    self.fb.ins().trapnz(oob, TrapCode::unwrap_user(TRAP_BOUNDS));
                }
                Ok(v)
            }
            HirType::Prim(PrimType::I64) => {
                if !elided {
                    let (z, l64) = (self.fb.ins().iconst(types::I64, 0), self.fb.ins().uextend(types::I64, len));
                    let (ng, ge) = (self.fb.ins().icmp(IntCC::SignedLessThan, v, z), self.fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, v, l64));
                    let oob = self.fb.ins().bor(ng, ge);
                    self.fb.ins().trapnz(oob, TrapCode::unwrap_user(TRAP_BOUNDS));
                }
                Ok(self.fb.ins().ireduce(types::I32, v))
            }
            HirType::Prim(PrimType::U64) => {
                if !elided { let l64 = self.fb.ins().uextend(types::I64, len); let ge = self.fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, v, l64); self.fb.ins().trapnz(ge, TrapCode::unwrap_user(TRAP_BOUNDS)); }
                Ok(self.fb.ins().ireduce(types::I32, v))
            }
            _ => {
                if !elided { let ge = self.fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, v, len); self.fb.ins().trapnz(ge, TrapCode::unwrap_user(TRAP_BOUNDS)); }
                Ok(v)
            }
        }
    }

    fn lower_expr(&mut self, expr: &HirExpr) -> Result<Option<ClVal>, String> {
        let mf = MemFlags::trusted();
        match &expr.kind {
            HirExprKind::IntLit(v) => Ok(Some(match expr.ty {
                HirType::Prim(PrimType::I64 | PrimType::U64) => self.fb.ins().iconst(types::I64, *v),
                HirType::Prim(PrimType::U8) => self.fb.ins().iconst(types::I32, (*v as u8) as i64),
                HirType::Prim(PrimType::U32) => self.fb.ins().iconst(types::I32, (*v as u32) as i64),
                _ => self.fb.ins().iconst(types::I32, (*v as i32) as i64),
            })),
            HirExprKind::UIntLit(v) => Ok(Some(match expr.ty {
                HirType::Prim(PrimType::U64 | PrimType::I64) => self.fb.ins().iconst(types::I64, *v as i64),
                HirType::Prim(PrimType::U8) => self.fb.ins().iconst(types::I32, (*v as u8) as i64),
                _ => self.fb.ins().iconst(types::I32, (*v as u32) as i64),
            })),
            HirExprKind::FloatLit(v) => Ok(Some(if expr.ty == HirType::Prim(PrimType::F32) { self.fb.ins().f32const(*v as f32) } else { self.fb.ins().f64const(*v) })),
            HirExprKind::BoolLit(b) => Ok(Some(self.fb.ins().iconst(types::I32, i64::from(*b)))),
            HirExprKind::VoidLit => Ok(None),
            HirExprKind::Var(n) => {
                let b = self.lookup(n)?;
                if b.is_scalar_inout { let p = self.fb.use_var(b.var); self.load_typed(p, 0, &b.ty) } else { Ok(Some(self.fb.use_var(b.var))) }
            }
            HirExprKind::Unary { op, expr: inner } => {
                let v = self.lower_expr(inner)?.ok_or("unary void")?;
                Ok(Some(match (op, &inner.ty) {
                    (UnaryOp::Not, _) => self.fb.ins().bxor_imm(v, 1),
                    (UnaryOp::Neg, HirType::Prim(PrimType::I32 | PrimType::I64)) => self.fb.ins().ineg(v),
                    (UnaryOp::Neg, HirType::Prim(PrimType::F32 | PrimType::F64)) => self.fb.ins().fneg(v),
                    (UnaryOp::BitNot, HirType::Prim(PrimType::U8)) => { let r = self.fb.ins().bnot(v); self.fb.ins().band_imm(r, 0xFF) }
                    (UnaryOp::BitNot, _) => self.fb.ins().bnot(v),
                    _ => return Err("bad unary".into()),
                }))
            }
            HirExprKind::Binary { op: BinOp::And, lhs, rhs } => self.lower_short_circuit(lhs, rhs, true),
            HirExprKind::Binary { op: BinOp::Or, lhs, rhs } => self.lower_short_circuit(lhs, rhs, false),
            HirExprKind::Binary { op, lhs, rhs } => {
                let (lv, rv) = (self.lower_expr(lhs)?.ok_or("lhs void")?, self.lower_expr(rhs)?.ok_or("rhs void")?);
                self.lower_binary(*op, &lhs.ty, lv, rv, expr.span).map(Some)
            }
            HirExprKind::Cast { expr: inner, to } => { let iv = self.lower_expr(inner)?; self.lower_cast(&inner.ty, iv, *to) }
            HirExprKind::Intrinsic { op, args } => self.lower_intrinsic(*op, args, &expr.ty),
            HirExprKind::Call { callee, args, .. } => self.lower_call(callee, args, &expr.ty),
            HirExprKind::StructInit { struct_name, fields } => {
                let sl = self.layouts.structs.get(struct_name).ok_or("unknown struct")?.clone();
                let ptr = self.alloc_bytes(sl.size);
                for (fnm, fe) in fields {
                    if let Some(fv) = self.lower_expr(fe)? {
                        if let Some(fl) = sl.fields.iter().find(|x| x.name == *fnm) { self.store_typed(ptr, fl.offset as i32, &fl.ty, fv); }
                    }
                }
                Ok(Some(ptr))
            }
            HirExprKind::FieldGet { base, field } => {
                let bp = self.lower_expr(base)?.ok_or("FieldGet void")?;
                let HirType::Struct(sn) = &base.ty else { return Err("FieldGet non-struct".into()); };
                let (off, fty) = self.layouts.nested_field(sn, &[field.clone()]).ok_or("missing field")?;
                self.load_typed(bp, off as i32, &fty)
            }
            HirExprKind::EnumInit { enum_name, tag, payload, .. } => {
                let el = self.layouts.enums.get(enum_name).ok_or("unknown enum")?.clone();
                let ptr = self.alloc_bytes(el.size);
                let tv = self.fb.ins().iconst(types::I32, *tag as i64);
                self.fb.ins().store(mf, tv, ptr, 0);
                if let Some(vl) = el.variants.iter().find(|v| v.tag == *tag) {
                    for (pe, (pty, poff, _)) in payload.iter().zip(vl.payload_fields.iter()) {
                        if let Some(pv) = self.lower_expr(pe)? { self.store_typed(ptr, *poff as i32, pty, pv); }
                    }
                }
                Ok(Some(ptr))
            }
            HirExprKind::TableNew { struct_name, capacity } => { let c = self.emit_nonneg_u32(capacity)?; self.emit_table_new(struct_name, c).map(Some) }
            HirExprKind::TablePush { table, value } => {
                let b = self.lookup(table)?;
                let HirType::Table(sn) = b.ty else { return Err("TablePush non-table".into()); };
                let hdr = self.fb.use_var(b.var);
                let vp = self.lower_expr(value)?.ok_or("TablePush void")?;
                self.emit_table_push(hdr, &sn, vp)?;
                Ok(None)
            }
            HirExprKind::TableLen { table } => { let h = self.fb.use_var(self.lookup(table)?.var); Ok(Some(self.fb.ins().load(types::I32, mf, h, 0))) }
            HirExprKind::TableColGet { table, struct_name, col_index, index, .. } => {
                let hdr = self.fb.use_var(self.lookup(table)?.var);
                let len = self.fb.ins().load(types::I32, mf, hdr, 0);
                let idx = self.emit_bounds_index(index, len, expr.span)?;
                let col = &self.hir.soa_layout(struct_name).ok_or("missing SoA")?.columns[*col_index];
                let cp = self.fb.ins().load(self.rt.ptr_ty, mf, hdr, 16 + (*col_index as i32) * 8);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                let off = self.fb.ins().imul_imm(ip, store_ty_size(&col.ty, self.layouts) as i64);
                let addr = self.fb.ins().iadd(cp, off);
                self.load_typed(addr, 0, &col.ty)
            }
            HirExprKind::TableRowGet { table, struct_name, index } => {
                let hdr = self.fb.use_var(self.lookup(table)?.var);
                let len = self.fb.ins().load(types::I32, mf, hdr, 0);
                let idx = self.emit_bounds_index(index, len, expr.span)?;
                self.emit_table_read_row(hdr, struct_name, idx).map(Some)
            }
            HirExprKind::TableColSlice { table, col_index, elem_ty, .. } => {
                let hdr = self.fb.use_var(self.lookup(table)?.var);
                let len = self.fb.ins().load(types::I32, mf, hdr, 0);
                let cp = self.fb.ins().load(self.rt.ptr_ty, mf, hdr, 16 + (*col_index as i32) * 8);
                let sh = self.alloc_bytes(16);
                let esz = self.fb.ins().iconst(types::I32, store_ty_size(elem_ty, self.layouts) as i64);
                self.fb.ins().store(mf, cp, sh, 0); self.fb.ins().store(mf, len, sh, 8); self.fb.ins().store(mf, esz, sh, 12);
                Ok(Some(sh))
            }
            HirExprKind::PoolNew { elem_ty, capacity } => {
                let c = self.emit_nonneg_u32(capacity)?;
                let e = self.fb.ins().iconst(types::I32, store_ty_size(elem_ty, self.layouts) as i64);
                Ok(Some(self.call_rt(self.rt.rt_pool_new, &[c, e])[0]))
            }
            HirExprKind::PoolAlloc { pool, value } => {
                let hdr = self.fb.use_var(self.lookup(pool)?.var);
                let val = self.lower_expr(value)?.ok_or("PoolAlloc void")?;
                let vp = if !is_aggregate_type(&value.ty) {
                    let ss = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 0));
                    let sp = self.fb.ins().stack_addr(self.rt.ptr_ty, ss, 0);
                    self.store_typed(sp, 0, &value.ty, val);
                    sp
                } else { val };
                Ok(Some(self.call_rt(self.rt.rt_pool_alloc, &[hdr, vp])[0]))
            }
            HirExprKind::PoolGet { pool, handle } => {
                let hdr = self.fb.use_var(self.lookup(pool)?.var);
                let h = self.lower_expr(handle)?.ok_or("PoolGet handle")?;
                let sp = self.call_rt(self.rt.rt_pool_check_slot, &[hdr, h])[0];
                self.load_typed(sp, 0, &expr.ty)
            }
            HirExprKind::PoolSet { pool, handle, value } => {
                let hdr = self.fb.use_var(self.lookup(pool)?.var);
                let (h, v) = (self.lower_expr(handle)?.ok_or("PoolSet h")?, self.lower_expr(value)?.ok_or("PoolSet v")?);
                let sp = self.call_rt(self.rt.rt_pool_check_slot, &[hdr, h])[0];
                self.store_typed(sp, 0, &value.ty, v);
                Ok(None)
            }
            HirExprKind::PoolFree { pool, handle } => {
                let hdr = self.fb.use_var(self.lookup(pool)?.var);
                let h = self.lower_expr(handle)?.ok_or("PoolFree h")?;
                self.call_rt(self.rt.rt_pool_free, &[hdr, h]);
                Ok(None)
            }
            HirExprKind::PoolLen { pool } => { let h = self.fb.use_var(self.lookup(pool)?.var); Ok(Some(self.fb.ins().load(types::I32, mf, h, 44))) }
            HirExprKind::SliceNew { elem_ty, len } | HirExprKind::SharedSliceNew { elem_ty, len } => {
                let n = self.emit_nonneg_u32(len)?;
                let e = self.fb.ins().iconst(types::I32, store_ty_size(elem_ty, self.layouts) as i64);
                Ok(Some(self.call_rt(self.rt.rt_slice_new, &[n, e])[0]))
            }
            HirExprKind::SliceGet { slice, index } => {
                let hdr = self.lower_expr(slice)?.ok_or("SliceGet void")?;
                let len = self.fb.ins().load(types::I32, mf, hdr, 8);
                let idx = self.emit_bounds_index(index, len, expr.span)?;
                let data = self.fb.ins().load(self.rt.ptr_ty, mf, hdr, 0);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                let off = self.fb.ins().imul_imm(ip, store_ty_size(&expr.ty, self.layouts) as i64);
                let addr = self.fb.ins().iadd(data, off);
                self.load_typed(addr, 0, &expr.ty)
            }
            HirExprKind::SliceLen { slice } | HirExprKind::BufferLen { buffer: slice } => {
                let h = self.lower_expr(slice)?.ok_or("len void")?;
                Ok(Some(self.fb.ins().load(types::I32, mf, h, 8)))
            }
            HirExprKind::BufferNew { capacity } => { let c = self.emit_nonneg_u32(capacity)?; Ok(Some(self.call_rt(self.rt.rt_buf_new, &[c])[0])) }
            HirExprKind::BufferPush { buffer, byte } => {
                let h = self.fb.use_var(self.lookup(buffer)?.var);
                let b = self.lower_expr(byte)?.ok_or("BufferPush void")?;
                self.call_rt(self.rt.rt_buf_push, &[h, b]);
                Ok(None)
            }
            HirExprKind::BufferGet { buffer, index } => {
                let h = self.lower_expr(buffer)?.ok_or("BufferGet void")?;
                let len = self.fb.ins().load(types::I32, mf, h, 8);
                let idx = self.emit_bounds_index(index, len, expr.span)?;
                let data = self.fb.ins().load(self.rt.ptr_ty, mf, h, 0);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                let addr = self.fb.ins().iadd(data, ip);
                Ok(Some(self.fb.ins().uload8(types::I32, mf, addr, 0)))
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let h = self.fb.use_var(self.lookup(target)?.var);
                let len = self.fb.ins().load(types::I32, mf, h, 8);
                let idx = self.emit_bounds_index(index, len, expr.span)?;
                let val = self.lower_expr(value)?.ok_or("atomic_add val")?;
                let data = self.fb.ins().load(self.rt.ptr_ty, mf, h, 0);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                let off = self.fb.ins().imul_imm(ip, store_ty_size(&expr.ty, self.layouts) as i64);
                let addr = self.fb.ins().iadd(data, off);
                let old = match expr.ty {
                    HirType::Prim(PrimType::I32 | PrimType::U32) => self.fb.ins().atomic_rmw(types::I32, mf, AtomicRmwOp::Add, addr, val),
                    HirType::Prim(PrimType::I64 | PrimType::U64) => self.fb.ins().atomic_rmw(types::I64, mf, AtomicRmwOp::Add, addr, val),
                    _ => { let p = self.load_typed(addr, 0, &expr.ty)?.unwrap(); let s = self.lower_binary(BinOp::Add, &expr.ty, p, val, expr.span)?; self.store_typed(addr, 0, &expr.ty, s); p }
                };
                Ok(Some(old))
            }
            HirExprKind::SharedAtomicLoad { target, index } => {
                let h = self.fb.use_var(self.lookup(target)?.var);
                let len = self.fb.ins().load(types::I32, mf, h, 8);
                let idx = self.emit_bounds_index(index, len, expr.span)?;
                let data = self.fb.ins().load(self.rt.ptr_ty, mf, h, 0);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                let off = self.fb.ins().imul_imm(ip, store_ty_size(&expr.ty, self.layouts) as i64);
                let addr = self.fb.ins().iadd(data, off);
                Ok(Some(match expr.ty {
                    HirType::Prim(PrimType::I32 | PrimType::U32) => self.fb.ins().atomic_load(types::I32, mf, addr),
                    HirType::Prim(PrimType::I64 | PrimType::U64) => self.fb.ins().atomic_load(types::I64, mf, addr),
                    _ => self.load_typed(addr, 0, &expr.ty)?.unwrap(),
                }))
            }
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let h = self.fb.use_var(self.lookup(target)?.var);
                let len = self.fb.ins().load(types::I32, mf, h, 8);
                let idx = self.emit_bounds_index(index, len, expr.span)?;
                let val = self.lower_expr(value)?.ok_or("atomic_store val")?;
                let data = self.fb.ins().load(self.rt.ptr_ty, mf, h, 0);
                let ip = self.fb.ins().uextend(self.rt.ptr_ty, idx);
                let off = self.fb.ins().imul_imm(ip, store_ty_size(&value.ty, self.layouts) as i64);
                let addr = self.fb.ins().iadd(data, off);
                match value.ty {
                    HirType::Prim(PrimType::I32 | PrimType::U32 | PrimType::I64 | PrimType::U64) => { self.fb.ins().atomic_store(mf, val, addr); }
                    _ => self.store_typed(addr, 0, &value.ty, val),
                }
                Ok(None)
            }
            HirExprKind::SharedLen { target } => { let h = self.fb.use_var(self.lookup(target)?.var); Ok(Some(self.fb.ins().load(types::I32, mf, h, 8))) }
            HirExprKind::Reduce { op, source } => self.lower_reduce(*op, source, &expr.ty),
            HirExprKind::HigherOrderMap { source, lifted_fn, captures } => self.lower_ho_map(source, lifted_fn, captures, &expr.ty),
            HirExprKind::HigherOrderFilter { source, lifted_fn, captures } => self.lower_ho_filter(source, lifted_fn, captures, &expr.ty),
            HirExprKind::HigherOrderReduce { source, init, lifted_fn, captures } => self.lower_ho_reduce(source, init, lifted_fn, captures, &expr.ty),
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                let cv = self.lower_expr(cond)?.ok_or("if_expr cond")?;
                let (tb, eb, mb) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
                let rty = hir_to_cl_type(&expr.ty, self.rt.ptr_ty);
                if let Some(t) = rty { self.fb.append_block_param(mb, t); }
                self.fb.ins().brif(cv, tb, &[], eb, &[]);
                self.fb.switch_to_block(tb); self.fb.seal_block(tb); self.terminated = false;
                let tv = self.lower_expr(then_expr)?;
                if !self.terminated { if let Some(v) = tv { self.fb.ins().jump(mb, &[v]); } else { self.fb.ins().jump(mb, &[]); } }
                self.fb.switch_to_block(eb); self.fb.seal_block(eb); self.terminated = false;
                let ev = self.lower_expr(else_expr)?;
                if !self.terminated { if let Some(v) = ev { self.fb.ins().jump(mb, &[v]); } else { self.fb.ins().jump(mb, &[]); } }
                self.fb.switch_to_block(mb); self.fb.seal_block(mb); self.terminated = false;
                Ok(rty.map(|_| self.fb.block_params(mb)[0]))
            }
            HirExprKind::MatchExpr { scrutinee, arms } => self.lower_match(scrutinee, arms, &expr.ty),
            HirExprKind::BlockExpr { stmts, tail } => {
                self.push_scope(); self.lower_stmts(stmts)?;
                let out = if !self.terminated { if let Some(t) = tail { self.lower_expr(t)? } else { None } } else { None };
                self.pop_scope(); Ok(out)
            }
        }
    }

    fn lower_short_circuit(&mut self, lhs: &HirExpr, rhs: &HirExpr, is_and: bool) -> Result<Option<ClVal>, String> {
        let lv = self.lower_expr(lhs)?.ok_or("sc lhs")?;
        let (rb, mb) = (self.fb.create_block(), self.fb.create_block());
        self.fb.append_block_param(mb, types::I32);
        if is_and { let f0 = self.fb.ins().iconst(types::I32, 0); self.fb.ins().brif(lv, rb, &[], mb, &[f0]); }
        else { let t1 = self.fb.ins().iconst(types::I32, 1); self.fb.ins().brif(lv, mb, &[t1], rb, &[]); }
        self.fb.switch_to_block(rb); self.fb.seal_block(rb); self.terminated = false;
        let rv = self.lower_expr(rhs)?.ok_or("sc rhs")?;
        if !self.terminated { self.fb.ins().jump(mb, &[rv]); }
        self.fb.switch_to_block(mb); self.fb.seal_block(mb); self.terminated = false;
        Ok(Some(self.fb.block_params(mb)[0]))
    }

    fn lower_binary(&mut self, op: BinOp, ty: &HirType, a: ClVal, b: ClVal, span: Span) -> Result<ClVal, String> {
        let HirType::Prim(pt) = *ty else { return Err("binary non-prim".into()); };
        if pt.is_float() {
            return Ok(match op {
                BinOp::Add => self.fb.ins().fadd(a, b), BinOp::Sub => self.fb.ins().fsub(a, b),
                BinOp::Mul => self.fb.ins().fmul(a, b), BinOp::Div => self.fb.ins().fdiv(a, b),
                BinOp::Rem => self.call_rt(if pt == PrimType::F32 { self.rt.fmodf } else { self.rt.fmod }, &[a, b])[0],
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    let cc = match op { BinOp::Eq => FloatCC::Equal, BinOp::Ne => FloatCC::NotEqual, BinOp::Lt => FloatCC::LessThan, BinOp::Le => FloatCC::LessThanOrEqual, BinOp::Gt => FloatCC::GreaterThan, _ => FloatCC::GreaterThanOrEqual };
                    let b1 = self.fb.ins().fcmp(cc, a, b); self.fb.ins().uextend(types::I32, b1)
                }
                _ => return Err("bad float binop".into()),
            });
        }
        if pt == PrimType::Bool {
            let cc = if op == BinOp::Eq { IntCC::Equal } else { IntCC::NotEqual };
            let b1 = self.fb.ins().icmp(cc, a, b);
            return Ok(self.fb.ins().uextend(types::I32, b1));
        }
        let (is_s, is_u8) = (matches!(pt, PrimType::I32 | PrimType::I64), pt == PrimType::U8);
        let m8 = |fb: &mut FunctionBuilder, x: ClVal| if is_u8 { fb.ins().band_imm(x, 0xFF) } else { x };
        Ok(match op {
            BinOp::Add => { let r = self.fb.ins().iadd(a, b); m8(self.fb, r) }
            BinOp::Sub => { let r = self.fb.ins().isub(a, b); m8(self.fb, r) }
            BinOp::Mul => { let r = self.fb.ins().imul(a, b); m8(self.fb, r) }
            BinOp::Div | BinOp::Rem => self.lower_int_div_rem(op == BinOp::Rem, pt, a, b, span),
            BinOp::BitAnd => self.fb.ins().band(a, b), BinOp::BitOr => self.fb.ins().bor(a, b), BinOp::BitXor => self.fb.ins().bxor(a, b),
            BinOp::Shl => { let sh = if is_u8 { self.fb.ins().band_imm(b, 7) } else { b }; let r = self.fb.ins().ishl(a, sh); m8(self.fb, r) }
            BinOp::Shr => { let sh = if is_u8 { self.fb.ins().band_imm(b, 7) } else { b }; if is_s { self.fb.ins().sshr(a, sh) } else { self.fb.ins().ushr(a, sh) } }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let cc = match (op, is_s) {
                    (BinOp::Eq, _) => IntCC::Equal, (BinOp::Ne, _) => IntCC::NotEqual,
                    (BinOp::Lt, true) => IntCC::SignedLessThan, (BinOp::Le, true) => IntCC::SignedLessThanOrEqual,
                    (BinOp::Gt, true) => IntCC::SignedGreaterThan, (BinOp::Ge, true) => IntCC::SignedGreaterThanOrEqual,
                    (BinOp::Lt, false) => IntCC::UnsignedLessThan, (BinOp::Le, false) => IntCC::UnsignedLessThanOrEqual,
                    (BinOp::Gt, false) => IntCC::UnsignedGreaterThan, _ => IntCC::UnsignedGreaterThanOrEqual,
                };
                let b1 = self.fb.ins().icmp(cc, a, b); self.fb.ins().uextend(types::I32, b1)
            }
            _ => return Err("bad int binop".into()),
        })
    }

    fn lower_int_div_rem(&mut self, is_rem: bool, pt: PrimType, a: ClVal, b: ClVal, span: Span) -> ClVal {
        if self.proof.can_elide_div(&self.cur_fn.name, span) { self.stats.elided_div_checks += 1; }
        else { self.stats.runtime_div_checks += 1; self.fb.ins().trapz(b, TrapCode::unwrap_user(TRAP_DIV_ZERO)); }
        match pt {
            PrimType::I32 | PrimType::I64 => {
                let cl = if pt == PrimType::I32 { types::I32 } else { types::I64 };
                let min_v = self.fb.ins().iconst(cl, if pt == PrimType::I32 { i32::MIN as i64 } else { i64::MIN });
                let neg1 = self.fb.ins().iconst(cl, -1);
                let (m, n) = (self.fb.ins().icmp(IntCC::Equal, a, min_v), self.fb.ins().icmp(IntCC::Equal, b, neg1));
                let ovf = self.fb.ins().band(m, n);
                let (ob, nb, db) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
                self.fb.append_block_param(db, cl);
                self.fb.ins().brif(ovf, ob, &[], nb, &[]);
                self.fb.switch_to_block(ob); self.fb.seal_block(ob);
                let ores = if is_rem { self.fb.ins().iconst(cl, 0) } else { min_v };
                self.fb.ins().jump(db, &[ores]);
                self.fb.switch_to_block(nb); self.fb.seal_block(nb);
                let nres = if is_rem { self.fb.ins().srem(a, b) } else { self.fb.ins().sdiv(a, b) };
                self.fb.ins().jump(db, &[nres]);
                self.fb.switch_to_block(db); self.fb.seal_block(db);
                self.fb.block_params(db)[0]
            }
            PrimType::U8 => { let r = if is_rem { self.fb.ins().urem(a, b) } else { self.fb.ins().udiv(a, b) }; self.fb.ins().band_imm(r, 0xFF) }
            _ => if is_rem { self.fb.ins().urem(a, b) } else { self.fb.ins().udiv(a, b) },
        }
    }

    fn lower_cast(&mut self, from: &HirType, val: Option<ClVal>, to: PrimType) -> Result<Option<ClVal>, String> {
        if to == PrimType::Void { return Ok(None); }
        let v = val.ok_or("cast void")?;
        let HirType::Prim(fp) = *from else { return Err("cast non-prim".into()); };
        if fp == to { return Ok(Some(v)); }
        Ok(Some(match (fp, to) {
            (_, PrimType::Bool) => {
                let b1 = if fp == PrimType::F32 { let z = self.fb.ins().f32const(0.0); self.fb.ins().fcmp(FloatCC::NotEqual, v, z) }
                    else if fp == PrimType::F64 { let z = self.fb.ins().f64const(0.0); self.fb.ins().fcmp(FloatCC::NotEqual, v, z) }
                    else { let z = self.fb.ins().iconst(if matches!(fp, PrimType::I64 | PrimType::U64) { types::I64 } else { types::I32 }, 0); self.fb.ins().icmp(IntCC::NotEqual, v, z) };
                self.fb.ins().uextend(types::I32, b1)
            }
            (PrimType::F32 | PrimType::F64, PrimType::I32) => self.fb.ins().fcvt_to_sint_sat(types::I32, v),
            (PrimType::F32 | PrimType::F64, PrimType::U32) => self.fb.ins().fcvt_to_uint_sat(types::I32, v),
            (PrimType::F32 | PrimType::F64, PrimType::I64) => self.fb.ins().fcvt_to_sint_sat(types::I64, v),
            (PrimType::F32 | PrimType::F64, PrimType::U64) => self.fb.ins().fcvt_to_uint_sat(types::I64, v),
            (PrimType::F32 | PrimType::F64, PrimType::U8) => {
                let u = self.fb.ins().fcvt_to_uint_sat(types::I32, v);
                let m = self.fb.ins().iconst(types::I32, 255);
                let gt = self.fb.ins().icmp(IntCC::UnsignedGreaterThan, u, m);
                self.fb.ins().select(gt, m, u)
            }
            (PrimType::F32, PrimType::F64) => self.fb.ins().fpromote(types::F64, v),
            (PrimType::F64, PrimType::F32) => self.fb.ins().fdemote(types::F32, v),
            (PrimType::I32 | PrimType::I64, PrimType::F32) => self.fb.ins().fcvt_from_sint(types::F32, v),
            (PrimType::I32 | PrimType::I64, PrimType::F64) => self.fb.ins().fcvt_from_sint(types::F64, v),
            (PrimType::U32 | PrimType::U64 | PrimType::U8 | PrimType::Bool, PrimType::F32) => self.fb.ins().fcvt_from_uint(types::F32, v),
            (PrimType::U32 | PrimType::U64 | PrimType::U8 | PrimType::Bool, PrimType::F64) => self.fb.ins().fcvt_from_uint(types::F64, v),
            (PrimType::I32, PrimType::I64 | PrimType::U64) => self.fb.ins().sextend(types::I64, v),
            (PrimType::U32 | PrimType::U8 | PrimType::Bool, PrimType::I64 | PrimType::U64) => self.fb.ins().uextend(types::I64, v),
            (PrimType::I64 | PrimType::U64, PrimType::I32 | PrimType::U32) => self.fb.ins().ireduce(types::I32, v),
            (PrimType::I64 | PrimType::U64, PrimType::U8) => { let x = self.fb.ins().ireduce(types::I32, v); self.fb.ins().band_imm(x, 0xFF) }
            (PrimType::I32 | PrimType::U32 | PrimType::Bool, PrimType::U8) => self.fb.ins().band_imm(v, 0xFF),
            _ => v,
        }))
    }

    fn lower_fast_sin_f32(&mut self, x: ClVal) -> ClVal {
        let c1 = self.fb.ins().f32const(0.15915494); let t = self.fb.ins().fmul(x, c1);
        let h = self.fb.ins().f32const(0.5); let th = self.fb.ins().fadd(t, h);
        let fl = self.fb.ins().floor(th); let df = self.fb.ins().fsub(t, fl);
        let tau = self.fb.ins().f32const(6.2831855); let r = self.fb.ins().fmul(df, tau);
        let (bc, cc) = (self.fb.ins().f32const(1.2732395), self.fb.ins().f32const(0.40528473));
        let ar = self.fb.ins().fabs(r); let rar = self.fb.ins().fmul(r, ar);
        let (t1, t2) = (self.fb.ins().fmul(bc, r), self.fb.ins().fmul(cc, rar));
        let y = self.fb.ins().fsub(t1, t2); let ay = self.fb.ins().fabs(y);
        let (k1, k2) = (self.fb.ins().f32const(0.775), self.fb.ins().f32const(0.225));
        let p = self.fb.ins().fmul(k2, ay); let s = self.fb.ins().fadd(k1, p);
        self.fb.ins().fmul(y, s)
    }

    fn lower_intrinsic(&mut self, op: MathOp, args: &[HirExpr], ret_ty: &HirType) -> Result<Option<ClVal>, String> {
        let mut vs = Vec::with_capacity(args.len());
        for a in args { vs.push(self.lower_expr(a)?.ok_or("intrinsic void")?); }
        if op == MathOp::PackRgba8 {
            let (z, o, s255, h) = (self.fb.ins().f32const(0.0), self.fb.ins().f32const(1.0), self.fb.ins().f32const(255.0), self.fb.ins().f32const(0.5));
            let mut l = [vs[0]; 4];
            for i in 0..4 {
                let c0 = self.fb.ins().fmax(vs[i], z); let c1 = self.fb.ins().fmin(c0, o);
                let sc = self.fb.ins().fmul(c1, s255); let sh = self.fb.ins().fadd(sc, h);
                let u = self.fb.ins().fcvt_to_uint_sat(types::I32, sh); l[i] = self.fb.ins().band_imm(u, 0xFF);
            }
            let (g, b, a) = (self.fb.ins().ishl_imm(l[1], 8), self.fb.ins().ishl_imm(l[2], 16), self.fb.ins().ishl_imm(l[3], 24));
            let rg = self.fb.ins().bor(l[0], g); let rgb = self.fb.ins().bor(rg, b);
            return Ok(Some(self.fb.ins().bor(rgb, a)));
        }
        let HirType::Prim(pt) = *ret_ty else { return Err("intrinsic non-prim".into()); };
        let v = match (op, pt) {
            (MathOp::Sqrt, PrimType::F32 | PrimType::F64) => self.fb.ins().sqrt(vs[0]),
            (MathOp::Abs, PrimType::F32 | PrimType::F64) => self.fb.ins().fabs(vs[0]),
            (MathOp::Abs, PrimType::I32 | PrimType::I64) => self.fb.ins().iabs(vs[0]),
            (MathOp::Floor, PrimType::F32 | PrimType::F64) => self.fb.ins().floor(vs[0]),
            (MathOp::Ceil, PrimType::F32 | PrimType::F64) => self.fb.ins().ceil(vs[0]),
            (MathOp::Fract, PrimType::F32 | PrimType::F64) => { let fl = self.fb.ins().floor(vs[0]); self.fb.ins().fsub(vs[0], fl) }
            (MathOp::Sin, PrimType::F32) => self.call_rt(self.rt.sinf, &[vs[0]])[0],
            (MathOp::Sin, PrimType::F64) => self.call_rt(self.rt.sin, &[vs[0]])[0],
            (MathOp::Cos, PrimType::F32) => self.call_rt(self.rt.cosf, &[vs[0]])[0],
            (MathOp::Cos, PrimType::F64) => self.call_rt(self.rt.cos, &[vs[0]])[0],
            (MathOp::Exp, PrimType::F32) => self.call_rt(self.rt.expf, &[vs[0]])[0],
            (MathOp::Exp, PrimType::F64) => self.call_rt(self.rt.exp, &[vs[0]])[0],
            (MathOp::Atan2, PrimType::F32) => self.call_rt(self.rt.atan2f, &[vs[0], vs[1]])[0],
            (MathOp::Atan2, PrimType::F64) => self.call_rt(self.rt.atan2, &[vs[0], vs[1]])[0],
            (MathOp::FastSin, PrimType::F32) => self.lower_fast_sin_f32(vs[0]),
            (MathOp::FastSin, PrimType::F64) => { let f = self.fb.ins().fdemote(types::F32, vs[0]); let s = self.lower_fast_sin_f32(f); self.fb.ins().fpromote(types::F64, s) }
            (MathOp::FastCos, PrimType::F32) => { let hp = self.fb.ins().f32const(1.5707964); let x = self.fb.ins().fadd(vs[0], hp); self.lower_fast_sin_f32(x) }
            (MathOp::FastCos, PrimType::F64) => { let f = self.fb.ins().fdemote(types::F32, vs[0]); let hp = self.fb.ins().f32const(1.5707964); let x = self.fb.ins().fadd(f, hp); let s = self.lower_fast_sin_f32(x); self.fb.ins().fpromote(types::F64, s) }
            (MathOp::Min, PrimType::F32 | PrimType::F64) => self.fb.ins().fmin(vs[0], vs[1]),
            (MathOp::Max, PrimType::F32 | PrimType::F64) => self.fb.ins().fmax(vs[0], vs[1]),
            (MathOp::Min, PrimType::I32 | PrimType::I64) => self.fb.ins().smin(vs[0], vs[1]),
            (MathOp::Max, PrimType::I32 | PrimType::I64) => self.fb.ins().smax(vs[0], vs[1]),
            (MathOp::Min, PrimType::U32 | PrimType::U64 | PrimType::U8) => self.fb.ins().umin(vs[0], vs[1]),
            (MathOp::Max, PrimType::U32 | PrimType::U64 | PrimType::U8) => self.fb.ins().umax(vs[0], vs[1]),
            (MathOp::Clamp, PrimType::F32 | PrimType::F64) => { let a = self.fb.ins().fmax(vs[0], vs[1]); self.fb.ins().fmin(a, vs[2]) }
            (MathOp::Clamp, PrimType::I32 | PrimType::I64) => { let a = self.fb.ins().smax(vs[0], vs[1]); self.fb.ins().smin(a, vs[2]) }
            (MathOp::Clamp, PrimType::U32 | PrimType::U64 | PrimType::U8) => { let a = self.fb.ins().umax(vs[0], vs[1]); self.fb.ins().umin(a, vs[2]) }
            (MathOp::Mix, PrimType::F32 | PrimType::F64) => { let d = self.fb.ins().fsub(vs[1], vs[0]); let p = self.fb.ins().fmul(d, vs[2]); self.fb.ins().fadd(vs[0], p) }
            (MathOp::Smoothstep, PrimType::F32 | PrimType::F64) => {
                let (num, den) = (self.fb.ins().fsub(vs[2], vs[0]), self.fb.ins().fsub(vs[1], vs[0]));
                let q = self.fb.ins().fdiv(num, den);
                let (z, o, c3, c2) = if pt == PrimType::F32 {
                    (self.fb.ins().f32const(0.0), self.fb.ins().f32const(1.0), self.fb.ins().f32const(3.0), self.fb.ins().f32const(2.0))
                } else {
                    (self.fb.ins().f64const(0.0), self.fb.ins().f64const(1.0), self.fb.ins().f64const(3.0), self.fb.ins().f64const(2.0))
                };
                let t0 = self.fb.ins().fmax(q, z); let t = self.fb.ins().fmin(t0, o);
                let t2 = self.fb.ins().fmul(c2, t); let s = self.fb.ins().fsub(c3, t2);
                let tt = self.fb.ins().fmul(t, t); self.fb.ins().fmul(tt, s)
            }
            _ => return Err(format!("unsupported intrinsic `{}`", op.name())),
        };
        Ok(Some(v))
    }

    fn lower_call(&mut self, callee: &str, args: &[HirExpr], ret_ty: &HirType) -> Result<Option<ClVal>, String> {
        let fid = *self.fn_ids.get(callee).ok_or_else(|| format!("unknown callee `{callee}`"))?;
        let pmeta: Vec<(bool, HirType)> = self.hir.find_fn(callee).map(|f| f.params.iter().map(|p| (p.is_inout, p.ty.clone())).collect())
            .or_else(|| self.hir.externs.iter().find(|e| e.name == callee).map(|e| e.params.iter().map(|p| (p.is_inout, p.ty.clone())).collect()))
            .unwrap_or_default();
        let (mut cargs, mut wbs) = (Vec::with_capacity(args.len()), Vec::new());
        for (arg, (io, pty)) in args.iter().zip(pmeta.iter()) {
            if *pty == HirType::Prim(PrimType::Void) { let _ = self.lower_expr(arg)?; continue; }
            if *io && is_scalar_type(pty) {
                if let HirExprKind::Var(vn) = &arg.kind {
                    let b = self.lookup(vn)?;
                    if b.is_scalar_inout { cargs.push(self.fb.use_var(b.var)); }
                    else {
                        let ss = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 0));
                        let sp = self.fb.ins().stack_addr(self.rt.ptr_ty, ss, 0);
                        let cur = self.fb.use_var(b.var);
                        self.store_typed(sp, 0, pty, cur);
                        cargs.push(sp); wbs.push((b, sp));
                    }
                } else {
                    let v = self.lower_expr(arg)?.ok_or("io void")?;
                    let ss = self.fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 0));
                    let sp = self.fb.ins().stack_addr(self.rt.ptr_ty, ss, 0);
                    self.store_typed(sp, 0, pty, v);
                    cargs.push(sp);
                }
            } else if let Some(v) = self.lower_expr(arg)? { cargs.push(v); }
        }
        let fr = self.obj_module.declare_func_in_func(fid, self.fb.func);
        let inst = self.fb.ins().call(fr, &cargs);
        let res = self.fb.inst_results(inst).first().copied();
        for (b, sp) in wbs { if let Some(u) = self.load_typed(sp, 0, &b.ty)? { self.fb.def_var(b.var, u); } }
        Ok(if *ret_ty == HirType::Prim(PrimType::Void) { None } else { res })
    }

    fn emit_table_new(&mut self, sn: &str, cap: ClVal) -> Result<ClVal, String> {
        let layout = self.hir.soa_layout(sn).ok_or_else(|| format!("missing SoA `{sn}`"))?;
        let (p, mf, nc) = (self.rt.ptr_ty, MemFlags::trusted(), layout.columns.len());
        let hdr = self.alloc_bytes(16 + (nc as u32) * 8);
        let (z, ncv) = (self.fb.ins().iconst(types::I32, 0), self.fb.ins().iconst(types::I32, nc as i64));
        self.fb.ins().store(mf, z, hdr, 0); self.fb.ins().store(mf, cap, hdr, 4); self.fb.ins().store(mf, ncv, hdr, 8);
        let cp = self.fb.ins().uextend(p, cap);
        for (ci, col) in layout.columns.iter().enumerate() {
            let bytes = self.fb.ins().imul_imm(cp, store_ty_size(&col.ty, self.layouts) as i64);
            let ptr = self.call_rt(self.rt.rt_alloc, &[bytes])[0];
            self.fb.ins().store(mf, ptr, hdr, 16 + (ci as i32) * 8);
        }
        Ok(hdr)
    }

    fn emit_table_push(&mut self, hdr: ClVal, sn: &str, vp: ClVal) -> Result<(), String> {
        let layout = self.hir.soa_layout(sn).ok_or("missing SoA")?.clone();
        let (p, mf) = (self.rt.ptr_ty, MemFlags::trusted());
        let (len, cap) = (self.fb.ins().load(types::I32, mf, hdr, 0), self.fb.ins().load(types::I32, mf, hdr, 4));
        let (gb, wb) = (self.fb.create_block(), self.fb.create_block());
        let ng = self.fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, len, cap);
        self.fb.ins().brif(ng, gb, &[], wb, &[]);
        self.fb.switch_to_block(gb); self.fb.seal_block(gb);
        let (z, f4) = (self.fb.ins().iconst(types::I32, 0), self.fb.ins().iconst(types::I32, 4));
        let iz = self.fb.ins().icmp(IntCC::Equal, cap, z);
        let dbl = self.fb.ins().imul_imm(cap, 2);
        let ncap = self.fb.ins().select(iz, f4, dbl);
        let ncp = self.fb.ins().uextend(p, ncap);
        for (ci, col) in layout.columns.iter().enumerate() {
            let off = 16 + (ci as i32) * 8;
            let old = self.fb.ins().load(p, mf, hdr, off);
            let nb = self.fb.ins().imul_imm(ncp, store_ty_size(&col.ty, self.layouts) as i64);
            let nc = self.call_rt(self.rt.rt_realloc, &[old, nb])[0];
            self.fb.ins().store(mf, nc, hdr, off);
        }
        self.fb.ins().store(mf, ncap, hdr, 4);
        self.fb.ins().jump(wb, &[]);
        self.fb.switch_to_block(wb); self.fb.seal_block(wb);
        self.emit_table_write_row(hdr, sn, len, vp)?;
        let nlen = self.fb.ins().iadd_imm(len, 1);
        self.fb.ins().store(mf, nlen, hdr, 0);
        Ok(())
    }

    fn emit_table_write_row(&mut self, hdr: ClVal, sn: &str, idx: ClVal, rp: ClVal) -> Result<(), String> {
        let layout = self.hir.soa_layout(sn).ok_or("missing SoA")?.clone();
        let (p, mf) = (self.rt.ptr_ty, MemFlags::trusted());
        let ip = self.fb.ins().uextend(p, idx);
        for (ci, col) in layout.columns.iter().enumerate() {
            let cp = self.fb.ins().load(p, mf, hdr, 16 + (ci as i32) * 8);
            let esz = store_ty_size(&col.ty, self.layouts) as i64;
            let off = self.fb.ins().imul_imm(ip, esz);
            let dst = self.fb.ins().iadd(cp, off);
            if col.segments.is_empty() { self.memcpy_bytes(dst, rp, esz as u32); }
            else {
                let (foff, fty) = self.layouts.nested_field(sn, &col.segments).ok_or("missing SoA field")?;
                if let Some(fv) = self.load_typed(rp, foff as i32, &fty)? { self.store_typed(dst, 0, &col.ty, fv); }
            }
        }
        Ok(())
    }

    fn emit_table_read_row(&mut self, hdr: ClVal, sn: &str, idx: ClVal) -> Result<ClVal, String> {
        let layout = self.hir.soa_layout(sn).ok_or("missing SoA")?.clone();
        let (p, mf) = (self.rt.ptr_ty, MemFlags::trusted());
        let ip = self.fb.ins().uextend(p, idx);
        if layout.columns.len() == 1 && layout.columns[0].segments.is_empty() {
            let col = &layout.columns[0];
            let cp = self.fb.ins().load(p, mf, hdr, 16);
            let off = self.fb.ins().imul_imm(ip, store_ty_size(&col.ty, self.layouts) as i64);
            let src = self.fb.ins().iadd(cp, off);
            return Ok(self.load_typed(src, 0, &col.ty)?.unwrap());
        }
        let row = self.alloc_bytes(self.layouts.type_size(&HirType::Struct(sn.to_string())));
        for (ci, col) in layout.columns.iter().enumerate() {
            let cp = self.fb.ins().load(p, mf, hdr, 16 + (ci as i32) * 8);
            let off = self.fb.ins().imul_imm(ip, store_ty_size(&col.ty, self.layouts) as i64);
            let src = self.fb.ins().iadd(cp, off);
            let (foff, fty) = self.layouts.nested_field(sn, &col.segments).ok_or("missing SoA field")?;
            if let Some(fv) = self.load_typed(src, 0, &col.ty)? { self.store_typed(row, foff as i32, &fty, fv); }
        }
        Ok(row)
    }

    fn lower_reduce(&mut self, op: ReduceOp, source: &HirExpr, ret_ty: &HirType) -> Result<Option<ClVal>, String> {
        let hdr = self.lower_expr(source)?.ok_or("reduce void")?;
        let (p, mf) = (self.rt.ptr_ty, MemFlags::trusted());
        let (data, len) = (self.fb.ins().load(p, mf, hdr, 0), self.fb.ins().load(types::I32, mf, hdr, 8));
        let HirType::Prim(rpt) = *ret_ty else { return Err("reduce non-prim".into()); };
        let is_buf = source.ty == HirType::Buffer;
        let ety = if is_buf { HirType::Prim(PrimType::U8) } else if let HirType::Slice(el) = &source.ty { (**el).clone() } else { ret_ty.clone() };
        let cl_r = hir_to_cl_type(ret_ty, p).unwrap();
        let emp = match (op, rpt) {
            (ReduceOp::Sum, PrimType::I32 | PrimType::U32 | PrimType::U8) | (ReduceOp::Max, PrimType::U32 | PrimType::U8) => self.fb.ins().iconst(types::I32, 0),
            (ReduceOp::Sum, PrimType::I64 | PrimType::U64) | (ReduceOp::Max, PrimType::U64) => self.fb.ins().iconst(types::I64, 0),
            (ReduceOp::Sum, PrimType::F32) => self.fb.ins().f32const(0.0), (ReduceOp::Sum, PrimType::F64) => self.fb.ins().f64const(0.0),
            (ReduceOp::Max, PrimType::I32) => self.fb.ins().iconst(types::I32, i32::MIN as i64),
            (ReduceOp::Max, PrimType::I64) => self.fb.ins().iconst(types::I64, i64::MIN),
            (ReduceOp::Max, PrimType::F32) => self.fb.ins().f32const(f32::NEG_INFINITY),
            (ReduceOp::Max, PrimType::F64) => self.fb.ins().f64const(f64::NEG_INFINITY),
            _ => self.fb.ins().iconst(types::I32, 0),
        };
        let z = self.fb.ins().iconst(types::I32, 0);
        let ie = self.fb.ins().icmp(IntCC::Equal, len, z);
        let (ne, lp, bb, dn) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
        self.fb.append_block_param(lp, types::I32); self.fb.append_block_param(lp, cl_r);
        self.fb.append_block_param(dn, cl_r);
        self.fb.ins().brif(ie, dn, &[emp], ne, &[]);
        self.fb.switch_to_block(ne); self.fb.seal_block(ne);
        let f0 = self.load_typed(data, 0, &ety)?.unwrap();
        let first = if is_buf && rpt == PrimType::U64 { self.fb.ins().uextend(types::I64, f0) } else { f0 };
        let one = self.fb.ins().iconst(types::I32, 1);
        self.fb.ins().jump(lp, &[one, first]);
        self.fb.switch_to_block(lp);
        let (i, acc) = (self.fb.block_params(lp)[0], self.fb.block_params(lp)[1]);
        let cont = self.fb.ins().icmp(IntCC::UnsignedLessThan, i, len);
        self.fb.ins().brif(cont, bb, &[], dn, &[acc]);
        self.fb.switch_to_block(bb); self.fb.seal_block(bb);
        let ip = self.fb.ins().uextend(p, i);
        let off = self.fb.ins().imul_imm(ip, store_ty_size(&ety, self.layouts) as i64);
        let addr = self.fb.ins().iadd(data, off);
        let er = self.load_typed(addr, 0, &ety)?.unwrap();
        let el = if is_buf && rpt == PrimType::U64 { self.fb.ins().uextend(types::I64, er) } else { er };
        let nacc = match op {
            ReduceOp::Sum => self.lower_binary(BinOp::Add, ret_ty, acc, el, source.span)?,
            ReduceOp::Max => { let gt = self.lower_binary(BinOp::Gt, ret_ty, el, acc, source.span)?; self.fb.ins().select(gt, el, acc) }
        };
        let ni = self.fb.ins().iadd_imm(i, 1);
        self.fb.ins().jump(lp, &[ni, nacc]);
        self.fb.seal_block(lp);
        self.fb.switch_to_block(dn); self.fb.seal_block(dn);
        Ok(Some(self.fb.block_params(dn)[0]))
    }

    fn lower_ho_map(&mut self, source: &HirExpr, lifted: &str, captures: &[HirExpr], ret_ty: &HirType) -> Result<Option<ClVal>, String> {
        let sh = self.lower_expr(source)?.ok_or("map src")?;
        let (HirType::Slice(in_el), HirType::Slice(out_el)) = (&source.ty, ret_ty) else { return Err("map slice".into()); };
        let mut caps = Vec::with_capacity(captures.len());
        for c in captures { if let Some(v) = self.lower_expr(c)? { caps.push(v); } }
        let (fid, p, mf) = (self.fn_ids[lifted], self.rt.ptr_ty, MemFlags::trusted());
        let (sd, len) = (self.fb.ins().load(p, mf, sh, 0), self.fb.ins().load(types::I32, mf, sh, 8));
        let oesz = store_ty_size(out_el, self.layouts) as i64;
        let oev = self.fb.ins().iconst(types::I32, oesz);
        let oh = self.call_rt(self.rt.rt_slice_new, &[len, oev])[0];
        let od = self.fb.ins().load(p, mf, oh, 0);
        let (lp, bb, dn) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
        self.fb.append_block_param(lp, types::I32);
        let z = self.fb.ins().iconst(types::I32, 0);
        self.fb.ins().jump(lp, &[z]);
        self.fb.switch_to_block(lp);
        let i = self.fb.block_params(lp)[0];
        let ok = self.fb.ins().icmp(IntCC::UnsignedLessThan, i, len);
        self.fb.ins().brif(ok, bb, &[], dn, &[]);
        self.fb.switch_to_block(bb); self.fb.seal_block(bb);
        let ip = self.fb.ins().uextend(p, i);
        let ioff = self.fb.ins().imul_imm(ip, store_ty_size(in_el, self.layouts) as i64);
        let ia = self.fb.ins().iadd(sd, ioff);
        let el = self.load_typed(ia, 0, in_el)?.unwrap();
        let mut args = caps; args.push(el);
        let fr = self.obj_module.declare_func_in_func(fid, self.fb.func);
        let inst = self.fb.ins().call(fr, &args);
        let mv = self.fb.inst_results(inst)[0];
        let ooff = self.fb.ins().imul_imm(ip, oesz);
        let oa = self.fb.ins().iadd(od, ooff);
        self.store_typed(oa, 0, out_el, mv);
        let ni = self.fb.ins().iadd_imm(i, 1);
        self.fb.ins().jump(lp, &[ni]); self.fb.seal_block(lp);
        self.fb.switch_to_block(dn); self.fb.seal_block(dn);
        Ok(Some(oh))
    }

    fn lower_ho_filter(&mut self, source: &HirExpr, lifted: &str, captures: &[HirExpr], ret_ty: &HirType) -> Result<Option<ClVal>, String> {
        let sh = self.lower_expr(source)?.ok_or("filter src")?;
        let HirType::Slice(ety) = ret_ty else { return Err("filter slice".into()); };
        let mut caps = Vec::with_capacity(captures.len());
        for c in captures { if let Some(v) = self.lower_expr(c)? { caps.push(v); } }
        let (fid, p, mf) = (self.fn_ids[lifted], self.rt.ptr_ty, MemFlags::trusted());
        let (sd, len) = (self.fb.ins().load(p, mf, sh, 0), self.fb.ins().load(types::I32, mf, sh, 8));
        let esz = store_ty_size(ety, self.layouts) as i64;
        let ev = self.fb.ins().iconst(types::I32, esz);
        let oh = self.call_rt(self.rt.rt_slice_new, &[len, ev])[0];
        let od = self.fb.ins().load(p, mf, oh, 0);
        let (lp, bb, kb, nb, dn) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
        self.fb.append_block_param(lp, types::I32); self.fb.append_block_param(lp, types::I32);
        self.fb.append_block_param(nb, types::I32);
        let z = self.fb.ins().iconst(types::I32, 0);
        self.fb.ins().jump(lp, &[z, z]);
        self.fb.switch_to_block(lp);
        let (i, cnt) = (self.fb.block_params(lp)[0], self.fb.block_params(lp)[1]);
        let ok = self.fb.ins().icmp(IntCC::UnsignedLessThan, i, len);
        self.fb.ins().brif(ok, bb, &[], dn, &[]);
        self.fb.switch_to_block(bb); self.fb.seal_block(bb);
        let ip = self.fb.ins().uextend(p, i);
        let ioff = self.fb.ins().imul_imm(ip, esz);
        let ia = self.fb.ins().iadd(sd, ioff);
        let el = self.load_typed(ia, 0, ety)?.unwrap();
        let mut args = caps; args.push(el);
        let fr = self.obj_module.declare_func_in_func(fid, self.fb.func);
        let inst = self.fb.ins().call(fr, &args);
        let pr = self.fb.inst_results(inst)[0];
        self.fb.ins().brif(pr, kb, &[], nb, &[cnt]);
        self.fb.switch_to_block(kb); self.fb.seal_block(kb);
        let cp = self.fb.ins().uextend(p, cnt);
        let ooff = self.fb.ins().imul_imm(cp, esz);
        let oa = self.fb.ins().iadd(od, ooff);
        self.store_typed(oa, 0, ety, el);
        let nc = self.fb.ins().iadd_imm(cnt, 1);
        self.fb.ins().jump(nb, &[nc]);
        self.fb.switch_to_block(nb); self.fb.seal_block(nb);
        let cnt2 = self.fb.block_params(nb)[0];
        let ni = self.fb.ins().iadd_imm(i, 1);
        self.fb.ins().jump(lp, &[ni, cnt2]); self.fb.seal_block(lp);
        self.fb.switch_to_block(dn); self.fb.seal_block(dn);
        self.fb.ins().store(mf, cnt, oh, 8);
        Ok(Some(oh))
    }

    fn lower_ho_reduce(&mut self, source: &HirExpr, init: &HirExpr, lifted: &str, captures: &[HirExpr], ret_ty: &HirType) -> Result<Option<ClVal>, String> {
        let (sh, iv) = (self.lower_expr(source)?.ok_or("red src")?, self.lower_expr(init)?.ok_or("red init")?);
        let HirType::Slice(ety) = &source.ty else { return Err("red slice".into()); };
        let mut caps = Vec::with_capacity(captures.len());
        for c in captures { if let Some(v) = self.lower_expr(c)? { caps.push(v); } }
        let (fid, p, mf) = (self.fn_ids[lifted], self.rt.ptr_ty, MemFlags::trusted());
        let (sd, len) = (self.fb.ins().load(p, mf, sh, 0), self.fb.ins().load(types::I32, mf, sh, 8));
        let esz = store_ty_size(ety, self.layouts) as i64;
        let cl_r = hir_to_cl_type(ret_ty, p).unwrap();
        let (lp, bb, dn) = (self.fb.create_block(), self.fb.create_block(), self.fb.create_block());
        self.fb.append_block_param(lp, types::I32); self.fb.append_block_param(lp, cl_r);
        self.fb.append_block_param(dn, cl_r);
        let z = self.fb.ins().iconst(types::I32, 0);
        self.fb.ins().jump(lp, &[z, iv]);
        self.fb.switch_to_block(lp);
        let (i, acc) = (self.fb.block_params(lp)[0], self.fb.block_params(lp)[1]);
        let ok = self.fb.ins().icmp(IntCC::UnsignedLessThan, i, len);
        self.fb.ins().brif(ok, bb, &[], dn, &[acc]);
        self.fb.switch_to_block(bb); self.fb.seal_block(bb);
        let ip = self.fb.ins().uextend(p, i);
        let off = self.fb.ins().imul_imm(ip, esz);
        let ia = self.fb.ins().iadd(sd, off);
        let el = self.load_typed(ia, 0, ety)?.unwrap();
        let mut args = caps; args.push(acc); args.push(el);
        let fr = self.obj_module.declare_func_in_func(fid, self.fb.func);
        let inst = self.fb.ins().call(fr, &args);
        let nacc = self.fb.inst_results(inst)[0];
        let ni = self.fb.ins().iadd_imm(i, 1);
        self.fb.ins().jump(lp, &[ni, nacc]); self.fb.seal_block(lp);
        self.fb.switch_to_block(dn); self.fb.seal_block(dn);
        Ok(Some(self.fb.block_params(dn)[0]))
    }

    fn lower_match(&mut self, scrutinee: &HirExpr, arms: &[HirMatchArm], res_ty: &HirType) -> Result<Option<ClVal>, String> {
        let sv = self.lower_expr(scrutinee)?.ok_or("match scrutinee")?;
        let (sty, r_cl) = (scrutinee.ty.clone(), hir_to_cl_type(res_ty, self.rt.ptr_ty));
        let mb = self.fb.create_block();
        if let Some(t) = r_cl { self.fb.append_block_param(mb, t); }
        let mut reach = false;
        for arm in arms {
            let (hit, nxt) = (self.fb.create_block(), self.fb.create_block());
            let cond = self.emit_pat_cond(&arm.pattern, sv, &sty)?;
            self.fb.ins().brif(cond, hit, &[], nxt, &[]);
            self.fb.switch_to_block(hit); self.fb.seal_block(hit); self.terminated = false;
            self.push_scope();
            self.bind_pat(&arm.pattern, sv, &sty)?;
            if !arm.body.is_empty() { self.lower_stmts(&arm.body)?; }
            let av = if !self.terminated { if let Some(ve) = &arm.value { self.lower_expr(ve)? } else { None } } else { None };
            self.pop_scope();
            if !self.terminated {
                reach = true;
                if let Some(v) = av { if r_cl.is_some() { self.fb.ins().jump(mb, &[v]); } else { self.fb.ins().jump(mb, &[]); } }
                else if let Some(dv) = self.default_val(res_ty)? { self.fb.ins().jump(mb, &[dv]); }
                else { self.fb.ins().jump(mb, &[]); }
            }
            self.fb.switch_to_block(nxt); self.fb.seal_block(nxt); self.terminated = false;
        }
        self.fb.ins().trap(TrapCode::unwrap_user(TRAP_NON_EXHAUSTIVE));
        if reach { self.fb.switch_to_block(mb); self.fb.seal_block(mb); self.terminated = false; Ok(r_cl.map(|_| self.fb.block_params(mb)[0])) }
        else { self.fb.seal_block(mb); self.terminated = true; Ok(None) }
    }

    fn emit_pat_cond(&mut self, pat: &HirPattern, val: ClVal, ty: &HirType) -> Result<ClVal, String> {
        match pat {
            HirPattern::Wildcard | HirPattern::Binding(_) => Ok(self.fb.ins().iconst(types::I32, 1)),
            HirPattern::BoolLit(b) => { let c = self.fb.ins().iconst(types::I32, i64::from(*b)); let e = self.fb.ins().icmp(IntCC::Equal, val, c); Ok(self.fb.ins().uextend(types::I32, e)) }
            HirPattern::IntLit(k) => {
                let c = if matches!(ty, HirType::Prim(PrimType::I64 | PrimType::U64)) { self.fb.ins().iconst(types::I64, *k) } else { self.fb.ins().iconst(types::I32, (*k as i32) as i64) };
                let e = self.fb.ins().icmp(IntCC::Equal, val, c); Ok(self.fb.ins().uextend(types::I32, e))
            }
            HirPattern::Variant { tag, bindings, .. } => {
                let HirType::Enum(en) = ty else { return Err("variant non-enum".into()); };
                let vl = self.layouts.enums.get(en).and_then(|e| e.variants.iter().find(|v| v.tag == *tag)).ok_or("unknown variant")?.clone();
                let ct = self.fb.ins().load(types::I32, MemFlags::trusted(), val, 0);
                let et = self.fb.ins().iconst(types::I32, *tag as i64);
                let ok = self.fb.ins().icmp(IntCC::Equal, ct, et);
                let mut acc = self.fb.ins().uextend(types::I32, ok);
                let needs_sub = bindings.iter().any(|b| !matches!(b, HirPattern::Wildcard | HirPattern::Binding(_)));
                if needs_sub {
                    let (cp, dp) = (self.fb.create_block(), self.fb.create_block());
                    self.fb.append_block_param(dp, types::I32);
                    let f0 = self.fb.ins().iconst(types::I32, 0);
                    self.fb.ins().brif(acc, cp, &[], dp, &[f0]);
                    self.fb.switch_to_block(cp); self.fb.seal_block(cp);
                    let mut sok = self.fb.ins().iconst(types::I32, 1);
                    for (bp, (pty, poff, _)) in bindings.iter().zip(vl.payload_fields.iter()) {
                        if let Some(pv) = self.load_typed(val, *poff as i32, pty)? { let c = self.emit_pat_cond(bp, pv, pty)?; sok = self.fb.ins().band(sok, c); }
                    }
                    self.fb.ins().jump(dp, &[sok]);
                    self.fb.switch_to_block(dp); self.fb.seal_block(dp);
                    acc = self.fb.block_params(dp)[0];
                }
                Ok(acc)
            }
        }
    }

    fn bind_pat(&mut self, pat: &HirPattern, val: ClVal, ty: &HirType) -> Result<(), String> {
        match pat {
            HirPattern::Binding(n) => self.define_local(n, ty.clone(), false, val),
            HirPattern::Variant { tag, bindings, .. } => {
                let HirType::Enum(en) = ty else { return Err("variant non-enum".into()); };
                let vl = self.layouts.enums.get(en).and_then(|e| e.variants.iter().find(|v| v.tag == *tag)).ok_or("unknown variant")?.clone();
                for (bp, (pty, poff, _)) in bindings.iter().zip(vl.payload_fields.iter()) {
                    if let Some(pv) = self.load_typed(val, *poff as i32, pty)? {
                        self.bind_pat(bp, pv, pty)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
