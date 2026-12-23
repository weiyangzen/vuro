// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Embedded `vuro_rt_v1` static runtime glue emitted directly in Cranelift CLIF IR
//! (zero C compiler invocations required).

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    types, AbiParam, FuncRef, InstBuilder, MemFlags, Signature, StackSlotData, StackSlotKind,
    TrapCode, Value,
};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::ObjectModule;

use crate::target::NativeTarget;

pub const TRAP_OOM: u8 = 1;
pub const TRAP_DIV_ZERO: u8 = 2;
pub const TRAP_BOUNDS: u8 = 3;
pub const TRAP_UAF: u8 = 4;
pub const TRAP_PRECOND: u8 = 5;
pub const TRAP_NON_EXHAUSTIVE: u8 = 6;
pub const TRAP_NEG_SIZE: u8 = 7;

#[derive(Debug, Clone, Copy)]
pub struct RuntimeFns {
    pub ptr_ty: types::Type,
    pub calloc: FuncId,
    pub realloc: FuncId,
    pub memcpy: FuncId,
    pub memset: FuncId,
    pub posix_write: FuncId,
    pub sinf: FuncId,
    pub cosf: FuncId,
    pub atan2f: FuncId,
    pub expf: FuncId,
    pub fmodf: FuncId,
    pub sin: FuncId,
    pub cos: FuncId,
    pub atan2: FuncId,
    pub exp: FuncId,
    pub fmod: FuncId,
    pub rt_alloc: FuncId,
    pub rt_realloc: FuncId,
    pub rt_memcpy: FuncId,
    pub rt_write_u64: FuncId,
    pub rt_write_i64: FuncId,
    pub rt_buf_new: FuncId,
    pub rt_buf_push: FuncId,
    pub rt_buf_clone: FuncId,
    pub rt_slice_new: FuncId,
    pub rt_slice_clone: FuncId,
    pub rt_pool_new: FuncId,
    pub rt_pool_alloc: FuncId,
    pub rt_pool_check_slot: FuncId,
    pub rt_pool_free: FuncId,
}

fn call1(fb: &mut FunctionBuilder, fref: FuncRef, args: &[Value]) -> Value {
    let inst = fb.ins().call(fref, args);
    fb.inst_results(inst)[0]
}

fn make_sig(module: &ObjectModule, params: &[types::Type], ret: Option<types::Type>) -> Signature {
    let mut sig = module.make_signature();
    for &p in params { sig.params.push(AbiParam::new(p)); }
    if let Some(r) = ret { sig.returns.push(AbiParam::new(r)); }
    sig
}

fn decl(m: &mut ObjectModule, name: &str, lk: Linkage, ps: &[types::Type], ret: Option<types::Type>) -> Result<FuncId, String> {
    let sig = make_sig(m, ps, ret);
    m.declare_function(name, lk, &sig).map_err(|e| format!("declare `{name}`: {e}"))
}

impl RuntimeFns {
    pub fn declare_and_emit(module: &mut ObjectModule, target: NativeTarget, emit_io: bool) -> Result<Self, String> {
        let p = module.target_config().pointer_type();
        let (imp, loc) = (Linkage::Import, Linkage::Local);
        let (i32t, i64t, f32t, f64t) = (types::I32, types::I64, types::F32, types::F64);
        let rt = Self {
            ptr_ty: p,
            calloc: decl(module, "calloc", imp, &[p, p], Some(p))?,
            realloc: decl(module, "realloc", imp, &[p, p], Some(p))?,
            memcpy: decl(module, "memcpy", imp, &[p, p, p], Some(p))?,
            memset: decl(module, "memset", imp, &[p, i32t, p], Some(p))?,
            posix_write: decl(module, target.posix_write_symbol(), imp, &[i32t, p, p], Some(p))?,
            sinf: decl(module, "sinf", imp, &[f32t], Some(f32t))?,
            cosf: decl(module, "cosf", imp, &[f32t], Some(f32t))?,
            atan2f: decl(module, "atan2f", imp, &[f32t, f32t], Some(f32t))?,
            expf: decl(module, "expf", imp, &[f32t], Some(f32t))?,
            fmodf: decl(module, "fmodf", imp, &[f32t, f32t], Some(f32t))?,
            sin: decl(module, "sin", imp, &[f64t], Some(f64t))?,
            cos: decl(module, "cos", imp, &[f64t], Some(f64t))?,
            atan2: decl(module, "atan2", imp, &[f64t, f64t], Some(f64t))?,
            exp: decl(module, "exp", imp, &[f64t], Some(f64t))?,
            fmod: decl(module, "fmod", imp, &[f64t, f64t], Some(f64t))?,
            rt_alloc: decl(module, "__vuro_rt_alloc", loc, &[p], Some(p))?,
            rt_realloc: decl(module, "__vuro_rt_realloc", loc, &[p, p], Some(p))?,
            rt_memcpy: decl(module, "__vuro_rt_memcpy", loc, &[p, p, p], None)?,
            rt_write_u64: decl(module, "__vuro_rt_write_u64", loc, &[i64t], None)?,
            rt_write_i64: decl(module, "__vuro_rt_write_i64", loc, &[i64t], None)?,
            rt_buf_new: decl(module, "__vuro_rt_buf_new", loc, &[i32t], Some(p))?,
            rt_buf_push: decl(module, "__vuro_rt_buf_push", loc, &[p, i32t], None)?,
            rt_buf_clone: decl(module, "__vuro_rt_buf_clone", loc, &[p], Some(p))?,
            rt_slice_new: decl(module, "__vuro_rt_slice_new", loc, &[i32t, i32t], Some(p))?,
            rt_slice_clone: decl(module, "__vuro_rt_slice_clone", loc, &[p], Some(p))?,
            rt_pool_new: decl(module, "__vuro_rt_pool_new", loc, &[i32t, i32t], Some(p))?,
            rt_pool_alloc: decl(module, "__vuro_rt_pool_alloc", loc, &[p, p], Some(i64t))?,
            rt_pool_check_slot: decl(module, "__vuro_rt_pool_check_slot", loc, &[p, i64t], Some(p))?,
            rt_pool_free: decl(module, "__vuro_rt_pool_free", loc, &[p, i64t], None)?,
        };
        let (mut ctx, mut fbc) = (module.make_context(), FunctionBuilderContext::new());
        rt.emit_alloc_and_mem(module, &mut ctx, &mut fbc)?;
        if emit_io { rt.emit_writers(module, &mut ctx, &mut fbc)?; }
        rt.emit_buf_and_slice(module, &mut ctx, &mut fbc)?;
        rt.emit_pool(module, &mut ctx, &mut fbc)?;
        Ok(rt)
    }

    fn def<F: FnOnce(&mut FunctionBuilder, &mut ObjectModule)>(
        &self, m: &mut ObjectModule, ctx: &mut Context, fbc: &mut FunctionBuilderContext,
        id: FuncId, ps: &[types::Type], ret: Option<types::Type>, f: F,
    ) -> Result<(), String> {
        ctx.clear();
        ctx.func.signature = make_sig(m, ps, ret);
        let mut fb = FunctionBuilder::new(&mut ctx.func, fbc);
        let e = fb.create_block();
        fb.append_block_params_for_function_params(e);
        fb.switch_to_block(e);
        fb.seal_block(e);
        f(&mut fb, m);
        fb.finalize();
        m.define_function(id, ctx).map_err(|e| format!("define rt {id:?}: {e}"))
    }

    fn emit_alloc_and_mem(&self, m: &mut ObjectModule, ctx: &mut Context, fbc: &mut FunctionBuilderContext) -> Result<(), String> {
        let (p, calloc_id, realloc_id, memcpy_id) = (self.ptr_ty, self.calloc, self.realloc, self.memcpy);
        self.def(m, ctx, fbc, self.rt_alloc, &[p], Some(p), |fb, mo| {
            let sz = fb.block_params(fb.current_block().unwrap())[0];
            let min16 = fb.ins().iconst(p, 16);
            let small = fb.ins().icmp(IntCC::UnsignedLessThan, sz, min16);
            let req = fb.ins().select(small, min16, sz);
            let one = fb.ins().iconst(p, 1);
            let fr = mo.declare_func_in_func(calloc_id, fb.func);
            let res = call1(fb, fr, &[one, req]);
            let z = fb.ins().iconst(p, 0);
            let is_null = fb.ins().icmp(IntCC::Equal, res, z);
            fb.ins().trapnz(is_null, TrapCode::unwrap_user(TRAP_OOM));
            fb.ins().return_(&[res]);
        })?;
        self.def(m, ctx, fbc, self.rt_realloc, &[p, p], Some(p), |fb, mo| {
            let b = fb.current_block().unwrap();
            let (old, sz) = (fb.block_params(b)[0], fb.block_params(b)[1]);
            let min16 = fb.ins().iconst(p, 16);
            let small = fb.ins().icmp(IntCC::UnsignedLessThan, sz, min16);
            let req = fb.ins().select(small, min16, sz);
            let fr = mo.declare_func_in_func(realloc_id, fb.func);
            let res = call1(fb, fr, &[old, req]);
            let z = fb.ins().iconst(p, 0);
            let is_null = fb.ins().icmp(IntCC::Equal, res, z);
            fb.ins().trapnz(is_null, TrapCode::unwrap_user(TRAP_OOM));
            fb.ins().return_(&[res]);
        })?;
        self.def(m, ctx, fbc, self.rt_memcpy, &[p, p, p], None, |fb, mo| {
            let b = fb.current_block().unwrap();
            let (dst, src, len) = (fb.block_params(b)[0], fb.block_params(b)[1], fb.block_params(b)[2]);
            let (cp, done) = (fb.create_block(), fb.create_block());
            let z = fb.ins().iconst(p, 0);
            let nz = fb.ins().icmp(IntCC::NotEqual, len, z);
            fb.ins().brif(nz, cp, &[], done, &[]);
            fb.switch_to_block(cp); fb.seal_block(cp);
            let fr = mo.declare_func_in_func(memcpy_id, fb.func);
            fb.ins().call(fr, &[dst, src, len]);
            fb.ins().jump(done, &[]);
            fb.switch_to_block(done); fb.seal_block(done);
            fb.ins().return_(&[]);
        })
    }

    fn emit_writers(&self, m: &mut ObjectModule, ctx: &mut Context, fbc: &mut FunctionBuilderContext) -> Result<(), String> {
        let (p, wid) = (self.ptr_ty, self.posix_write);
        for &(fid, signed) in &[(self.rt_write_u64, false), (self.rt_write_i64, true)] {
            self.def(m, ctx, fbc, fid, &[types::I64], None, |fb, mo| {
                let vin = fb.block_params(fb.current_block().unwrap())[0];
                let ss = fb.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 32, 0));
                let base = fb.ins().stack_addr(p, ss, 0);
                let idx0 = fb.ins().iconst(p, 31);
                let nl = fb.ins().iconst(types::I8, 10);
                let nla = fb.ins().iadd(base, idx0);
                fb.ins().store(MemFlags::trusted(), nl, nla, 0);
                let z64 = fb.ins().iconst(types::I64, 0);
                let (is_neg, start_v) = if signed {
                    let ng = fb.ins().icmp(IntCC::SignedLessThan, vin, z64);
                    let nv = fb.ins().ineg(vin);
                    (Some(ng), fb.ins().select(ng, nv, vin))
                } else { (None, vin) };
                let lp = fb.create_block(); fb.append_block_param(lp, types::I64); fb.append_block_param(lp, p);
                let after = fb.create_block(); fb.append_block_param(after, p);
                fb.ins().jump(lp, &[start_v, idx0]);
                fb.switch_to_block(lp);
                let (v, idx) = (fb.block_params(lp)[0], fb.block_params(lp)[1]);
                let nidx = fb.ins().iadd_imm(idx, -1);
                let ten = fb.ins().iconst(types::I64, 10);
                let (q, r) = (fb.ins().udiv(v, ten), fb.ins().urem(v, ten));
                let ch = fb.ins().iadd_imm(r, 48);
                let ch8 = fb.ins().ireduce(types::I8, ch);
                let pw = fb.ins().iadd(base, nidx);
                fb.ins().store(MemFlags::trusted(), ch8, pw, 0);
                let cont = fb.ins().icmp(IntCC::NotEqual, q, z64);
                fb.ins().brif(cont, lp, &[q, nidx], after, &[nidx]);
                fb.seal_block(lp);
                fb.switch_to_block(after); fb.seal_block(after);
                let mut fidx = fb.block_params(after)[0];
                if let Some(ng) = is_neg {
                    let (add_m, dw) = (fb.create_block(), fb.create_block());
                    fb.append_block_param(dw, p);
                    fb.ins().brif(ng, add_m, &[], dw, &[fidx]);
                    fb.switch_to_block(add_m); fb.seal_block(add_m);
                    let midx = fb.ins().iadd_imm(fidx, -1);
                    let mch = fb.ins().iconst(types::I8, 45);
                    let mp = fb.ins().iadd(base, midx);
                    fb.ins().store(MemFlags::trusted(), mch, mp, 0);
                    fb.ins().jump(dw, &[midx]);
                    fb.switch_to_block(dw); fb.seal_block(dw);
                    fidx = fb.block_params(dw)[0];
                }
                let sptr = fb.ins().iadd(base, fidx);
                let endp = fb.ins().iconst(p, 32);
                let len = fb.ins().isub(endp, fidx);
                let fd1 = fb.ins().iconst(types::I32, 1);
                let wr = mo.declare_func_in_func(wid, fb.func);
                fb.ins().call(wr, &[fd1, sptr, len]);
                fb.ins().return_(&[]);
            })?;
        }
        Ok(())
    }

    fn emit_buf_and_slice(&self, m: &mut ObjectModule, ctx: &mut Context, fbc: &mut FunctionBuilderContext) -> Result<(), String> {
        let (p, aid, rid, cid) = (self.ptr_ty, self.rt_alloc, self.rt_realloc, self.rt_memcpy);
        let mf = MemFlags::trusted();
        self.def(m, ctx, fbc, self.rt_buf_new, &[types::I32], Some(p), |fb, mo| {
            let cap = fb.block_params(fb.current_block().unwrap())[0];
            let ar = mo.declare_func_in_func(aid, fb.func);
            let hsz = fb.ins().iconst(p, 16);
            let hdr = call1(fb, ar, &[hsz]);
            let cp = fb.ins().uextend(p, cap);
            let data = call1(fb, ar, &[cp]);
            let z = fb.ins().iconst(types::I32, 0);
            fb.ins().store(mf, data, hdr, 0); fb.ins().store(mf, z, hdr, 8); fb.ins().store(mf, cap, hdr, 12);
            fb.ins().return_(&[hdr]);
        })?;
        self.def(m, ctx, fbc, self.rt_buf_push, &[p, types::I32], None, |fb, mo| {
            let b = fb.current_block().unwrap();
            let (hdr, byte) = (fb.block_params(b)[0], fb.block_params(b)[1]);
            let (len, cap) = (fb.ins().load(types::I32, mf, hdr, 8), fb.ins().load(types::I32, mf, hdr, 12));
            let (gb, wb) = (fb.create_block(), fb.create_block());
            let grow = fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, len, cap);
            fb.ins().brif(grow, gb, &[], wb, &[]);
            fb.switch_to_block(gb); fb.seal_block(gb);
            let (z, s16) = (fb.ins().iconst(types::I32, 0), fb.ins().iconst(types::I32, 16));
            let is_z = fb.ins().icmp(IntCC::Equal, cap, z);
            let dbl = fb.ins().imul_imm(cap, 2);
            let ncap = fb.ins().select(is_z, s16, dbl);
            let old = fb.ins().load(p, mf, hdr, 0);
            let ncp = fb.ins().uextend(p, ncap);
            let rr = mo.declare_func_in_func(rid, fb.func);
            let nd = call1(fb, rr, &[old, ncp]);
            fb.ins().store(mf, nd, hdr, 0); fb.ins().store(mf, ncap, hdr, 12);
            fb.ins().jump(wb, &[]);
            fb.switch_to_block(wb); fb.seal_block(wb);
            let data = fb.ins().load(p, mf, hdr, 0);
            let lp = fb.ins().uextend(p, len);
            let dst = fb.ins().iadd(data, lp);
            let b8 = fb.ins().ireduce(types::I8, byte);
            fb.ins().store(mf, b8, dst, 0);
            let nlen = fb.ins().iadd_imm(len, 1);
            fb.ins().store(mf, nlen, hdr, 8);
            fb.ins().return_(&[]);
        })?;
        self.def(m, ctx, fbc, self.rt_buf_clone, &[p], Some(p), |fb, mo| {
            let src = fb.block_params(fb.current_block().unwrap())[0];
            let (sd, len, cap) = (fb.ins().load(p, mf, src, 0), fb.ins().load(types::I32, mf, src, 8), fb.ins().load(types::I32, mf, src, 12));
            let gt = fb.ins().icmp(IntCC::UnsignedGreaterThan, cap, len);
            let ncap = fb.ins().select(gt, cap, len);
            let (ar, cr) = (mo.declare_func_in_func(aid, fb.func), mo.declare_func_in_func(cid, fb.func));
            let hsz = fb.ins().iconst(p, 16);
            let nh = call1(fb, ar, &[hsz]);
            let ncp = fb.ins().uextend(p, ncap);
            let nd = call1(fb, ar, &[ncp]);
            let lp = fb.ins().uextend(p, len);
            fb.ins().call(cr, &[nd, sd, lp]);
            fb.ins().store(mf, nd, nh, 0); fb.ins().store(mf, len, nh, 8); fb.ins().store(mf, ncap, nh, 12);
            fb.ins().return_(&[nh]);
        })?;
        self.def(m, ctx, fbc, self.rt_slice_new, &[types::I32, types::I32], Some(p), |fb, mo| {
            let b = fb.current_block().unwrap();
            let (len, esz) = (fb.block_params(b)[0], fb.block_params(b)[1]);
            let ar = mo.declare_func_in_func(aid, fb.func);
            let hsz = fb.ins().iconst(p, 16);
            let hdr = call1(fb, ar, &[hsz]);
            let (lp, ep) = (fb.ins().uextend(p, len), fb.ins().uextend(p, esz));
            let bytes = fb.ins().imul(lp, ep);
            let data = call1(fb, ar, &[bytes]);
            fb.ins().store(mf, data, hdr, 0); fb.ins().store(mf, len, hdr, 8); fb.ins().store(mf, esz, hdr, 12);
            fb.ins().return_(&[hdr]);
        })?;
        self.def(m, ctx, fbc, self.rt_slice_clone, &[p], Some(p), |fb, mo| {
            let src = fb.block_params(fb.current_block().unwrap())[0];
            let (sd, len, esz) = (fb.ins().load(p, mf, src, 0), fb.ins().load(types::I32, mf, src, 8), fb.ins().load(types::I32, mf, src, 12));
            let (lp, ep) = (fb.ins().uextend(p, len), fb.ins().uextend(p, esz));
            let bytes = fb.ins().imul(lp, ep);
            let (ar, cr) = (mo.declare_func_in_func(aid, fb.func), mo.declare_func_in_func(cid, fb.func));
            let hsz = fb.ins().iconst(p, 16);
            let nh = call1(fb, ar, &[hsz]);
            let nd = call1(fb, ar, &[bytes]);
            fb.ins().call(cr, &[nd, sd, bytes]);
            fb.ins().store(mf, nd, nh, 0); fb.ins().store(mf, len, nh, 8); fb.ins().store(mf, esz, nh, 12);
            fb.ins().return_(&[nh]);
        })
    }

    fn emit_pool(&self, m: &mut ObjectModule, ctx: &mut Context, fbc: &mut FunctionBuilderContext) -> Result<(), String> {
        let (p, aid, rid, cid, chk) = (self.ptr_ty, self.rt_alloc, self.rt_realloc, self.rt_memcpy, self.rt_pool_check_slot);
        let mf = MemFlags::trusted();
        self.def(m, ctx, fbc, self.rt_pool_new, &[types::I32, types::I32], Some(p), |fb, mo| {
            let b = fb.current_block().unwrap();
            let (ci, esz) = (fb.block_params(b)[0], fb.block_params(b)[1]);
            let (z, f4) = (fb.ins().iconst(types::I32, 0), fb.ins().iconst(types::I32, 4));
            let is_z = fb.ins().icmp(IntCC::Equal, ci, z);
            let cap = fb.ins().select(is_z, f4, ci);
            let ar = mo.declare_func_in_func(aid, fb.func);
            let hsz = fb.ins().iconst(p, 64);
            let hdr = call1(fb, ar, &[hsz]);
            let (cp, ep) = (fb.ins().uextend(p, cap), fb.ins().uextend(p, esz));
            let vsz = fb.ins().imul(cp, ep);
            let u4 = fb.ins().imul_imm(cp, 4);
            let (vals, gens, alive, fl) = (call1(fb, ar, &[vsz]), call1(fb, ar, &[u4]), call1(fb, ar, &[cp]), call1(fb, ar, &[u4]));
            fb.ins().store(mf, vals, hdr, 0); fb.ins().store(mf, gens, hdr, 8);
            fb.ins().store(mf, alive, hdr, 16); fb.ins().store(mf, fl, hdr, 24);
            fb.ins().store(mf, z, hdr, 32); fb.ins().store(mf, cap, hdr, 36);
            fb.ins().store(mf, z, hdr, 40); fb.ins().store(mf, z, hdr, 44); fb.ins().store(mf, esz, hdr, 48);
            fb.ins().return_(&[hdr]);
        })?;
        self.def(m, ctx, fbc, self.rt_pool_alloc, &[p, p], Some(types::I64), |fb, mo| {
            let b = fb.current_block().unwrap();
            let (hdr, vp) = (fb.block_params(b)[0], fb.block_params(b)[1]);
            let flen = fb.ins().load(types::I32, mf, hdr, 40);
            let z = fb.ins().iconst(types::I32, 0);
            let has_f = fb.ins().icmp(IntCC::UnsignedGreaterThan, flen, z);
            let (rb, fb2, gb, anb, sb) = (fb.create_block(), fb.create_block(), fb.create_block(), fb.create_block(), fb.create_block());
            fb.append_block_param(sb, types::I32); fb.append_block_param(sb, types::I32);
            fb.ins().brif(has_f, rb, &[], fb2, &[]);
            fb.switch_to_block(rb); fb.seal_block(rb);
            let nfl = fb.ins().iadd_imm(flen, -1);
            fb.ins().store(mf, nfl, hdr, 40);
            let fl = fb.ins().load(p, mf, hdr, 24);
            let nfl_p = fb.ins().uextend(p, nfl);
            let fo = fb.ins().imul_imm(nfl_p, 4);
            let fa = fb.ins().iadd(fl, fo);
            let rs = fb.ins().load(types::I32, mf, fa, 0);
            let gens = fb.ins().load(p, mf, hdr, 8);
            let rsp = fb.ins().uextend(p, rs);
            let go = fb.ins().imul_imm(rsp, 4);
            let ga = fb.ins().iadd(gens, go);
            let rg = fb.ins().load(types::I32, mf, ga, 0);
            fb.ins().jump(sb, &[rs, rg]);
            fb.switch_to_block(fb2); fb.seal_block(fb2);
            let (sl, cap) = (fb.ins().load(types::I32, mf, hdr, 32), fb.ins().load(types::I32, mf, hdr, 36));
            let ng = fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, sl, cap);
            fb.ins().brif(ng, gb, &[], anb, &[]);
            fb.switch_to_block(gb); fb.seal_block(gb);
            let ncap = fb.ins().imul_imm(cap, 2);
            let ncp = fb.ins().uextend(p, ncap);
            let esz = fb.ins().load(types::I32, mf, hdr, 48);
            let ep = fb.ins().uextend(p, esz);
            let (nvsz, nu4) = (fb.ins().imul(ncp, ep), fb.ins().imul_imm(ncp, 4));
            let rr = mo.declare_func_in_func(rid, fb.func);
            let (ov, og, oa, ofl) = (fb.ins().load(p, mf, hdr, 0), fb.ins().load(p, mf, hdr, 8), fb.ins().load(p, mf, hdr, 16), fb.ins().load(p, mf, hdr, 24));
            let (nv, ng2, na, nfl2) = (call1(fb, rr, &[ov, nvsz]), call1(fb, rr, &[og, nu4]), call1(fb, rr, &[oa, ncp]), call1(fb, rr, &[ofl, nu4]));
            fb.ins().store(mf, nv, hdr, 0); fb.ins().store(mf, ng2, hdr, 8);
            fb.ins().store(mf, na, hdr, 16); fb.ins().store(mf, nfl2, hdr, 24); fb.ins().store(mf, ncap, hdr, 36);
            fb.ins().jump(anb, &[]);
            fb.switch_to_block(anb); fb.seal_block(anb);
            let nsl = fb.ins().iadd_imm(sl, 1);
            fb.ins().store(mf, nsl, hdr, 32);
            let g2 = fb.ins().load(p, mf, hdr, 8);
            let slp = fb.ins().uextend(p, sl);
            let go2 = fb.ins().imul_imm(slp, 4);
            let ga2 = fb.ins().iadd(g2, go2);
            let one = fb.ins().iconst(types::I32, 1);
            fb.ins().store(mf, one, ga2, 0);
            fb.ins().jump(sb, &[sl, one]);
            fb.switch_to_block(sb); fb.seal_block(sb);
            let (slot, gen) = (fb.block_params(sb)[0], fb.block_params(sb)[1]);
            let sp = fb.ins().uextend(p, slot);
            let aa = fb.ins().load(p, mf, hdr, 16);
            let ap = fb.ins().iadd(aa, sp);
            let one8 = fb.ins().iconst(types::I8, 1);
            fb.ins().store(mf, one8, ap, 0);
            let esz2 = fb.ins().load(types::I32, mf, hdr, 48);
            let ep2 = fb.ins().uextend(p, esz2);
            let vo = fb.ins().imul(sp, ep2);
            let va = fb.ins().load(p, mf, hdr, 0);
            let dst = fb.ins().iadd(va, vo);
            let cr = mo.declare_func_in_func(cid, fb.func);
            fb.ins().call(cr, &[dst, vp, ep2]);
            let ac = fb.ins().load(types::I32, mf, hdr, 44);
            let nac = fb.ins().iadd_imm(ac, 1);
            fb.ins().store(mf, nac, hdr, 44);
            let (s64, g64) = (fb.ins().uextend(types::I64, slot), fb.ins().uextend(types::I64, gen));
            let sh = fb.ins().ishl_imm(g64, 32);
            let pk = fb.ins().bor(sh, s64);
            fb.ins().return_(&[pk]);
        })?;
        self.def(m, ctx, fbc, self.rt_pool_check_slot, &[p, types::I64], Some(p), |fb, _| {
            let b = fb.current_block().unwrap();
            let (hdr, h) = (fb.block_params(b)[0], fb.block_params(b)[1]);
            let slot = fb.ins().ireduce(types::I32, h);
            let g64 = fb.ins().ushr_imm(h, 32);
            let gen = fb.ins().ireduce(types::I32, g64);
            let sl = fb.ins().load(types::I32, mf, hdr, 32);
            let oob = fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, slot, sl);
            fb.ins().trapnz(oob, TrapCode::unwrap_user(TRAP_UAF));
            let sp = fb.ins().uextend(p, slot);
            let aa = fb.ins().load(p, mf, hdr, 16);
            let ap = fb.ins().iadd(aa, sp);
            let alv = fb.ins().uload8(types::I32, mf, ap, 0);
            fb.ins().trapz(alv, TrapCode::unwrap_user(TRAP_UAF));
            let ga = fb.ins().load(p, mf, hdr, 8);
            let go = fb.ins().imul_imm(sp, 4);
            let gp = fb.ins().iadd(ga, go);
            let cg = fb.ins().load(types::I32, mf, gp, 0);
            let bg = fb.ins().icmp(IntCC::NotEqual, cg, gen);
            fb.ins().trapnz(bg, TrapCode::unwrap_user(TRAP_UAF));
            let esz = fb.ins().load(types::I32, mf, hdr, 48);
            let ep = fb.ins().uextend(p, esz);
            let vo = fb.ins().imul(sp, ep);
            let va = fb.ins().load(p, mf, hdr, 0);
            let ptr = fb.ins().iadd(va, vo);
            fb.ins().return_(&[ptr]);
        })?;
        self.def(m, ctx, fbc, self.rt_pool_free, &[p, types::I64], None, |fb, mo| {
            let b = fb.current_block().unwrap();
            let (hdr, h) = (fb.block_params(b)[0], fb.block_params(b)[1]);
            let cr = mo.declare_func_in_func(chk, fb.func);
            fb.ins().call(cr, &[hdr, h]);
            let slot = fb.ins().ireduce(types::I32, h);
            let sp = fb.ins().uextend(p, slot);
            let aa = fb.ins().load(p, mf, hdr, 16);
            let ap = fb.ins().iadd(aa, sp);
            let z8 = fb.ins().iconst(types::I8, 0);
            fb.ins().store(mf, z8, ap, 0);
            let ga = fb.ins().load(p, mf, hdr, 8);
            let go = fb.ins().imul_imm(sp, 4);
            let gp = fb.ins().iadd(ga, go);
            let cg = fb.ins().load(types::I32, mf, gp, 0);
            let ng = fb.ins().iadd_imm(cg, 1);
            let (z, one) = (fb.ins().iconst(types::I32, 0), fb.ins().iconst(types::I32, 1));
            let wz = fb.ins().icmp(IntCC::Equal, ng, z);
            let ng2 = fb.ins().select(wz, one, ng);
            fb.ins().store(mf, ng2, gp, 0);
            let ac = fb.ins().load(types::I32, mf, hdr, 44);
            let nac = fb.ins().iadd_imm(ac, -1);
            fb.ins().store(mf, nac, hdr, 44);
            let fl = fb.ins().load(types::I32, mf, hdr, 40);
            let flp = fb.ins().uextend(p, fl);
            let fo = fb.ins().imul_imm(flp, 4);
            let fla = fb.ins().load(p, mf, hdr, 24);
            let fp = fb.ins().iadd(fla, fo);
            fb.ins().store(mf, slot, fp, 0);
            let nfl = fb.ins().iadd_imm(fl, 1);
            fb.ins().store(mf, nfl, hdr, 40);
            fb.ins().return_(&[]);
        })
    }
}
