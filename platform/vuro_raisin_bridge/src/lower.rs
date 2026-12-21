// SPDX-License-Identifier: Apache-2.0
//! Direct Zero-LLVM `VuroHIR -> RaisinMIR` SSA lowering pass preserving Auto-SoA layouts,
//! `linear_contract_checker` bounds/div proofs, Perceus lexical drops, UTF-8 `.rodata`,
//! stackless `async` poll state machines, and 32-bit mobile `effect(...)` rows (`VUR-Z-005`).

use std::collections::BTreeMap;
use std::time::Instant;

use linear_contract_checker::CheckReport;
use vuro_v15_unified::{
    EffectKind, HirExpr, HirExprKind, HirFn, HirModule, HirStmt, HirType, PrimType,
};

use crate::mir_ir::{
    verify_bridge_invariants, AliasClass, AlignProof, AsyncPollFrame, BlockId, BoundsProof,
    BridgeError, BridgeVerifyReport, EffectRow32, PerceusDropPoint, Provenance, RaisinMirBlock,
    RaisinMirFn, RaisinMirInst, RaisinMirModule, RaisinMirParam, RaisinMirTerm, RaisinMirType,
    RaisinPrim, RaisinSoaLayout, RegionId, RodataUtf8Entry, VReg,
};

fn lower_type(ty: &HirType, region_id: RegionId) -> RaisinMirType {
    match ty {
        HirType::Prim(p) => RaisinMirType::Prim(RaisinPrim::from_vuro(*p)),
        HirType::Struct(s) => RaisinMirType::Struct(s.clone()),
        HirType::Enum(e) => RaisinMirType::Enum(e.clone()),
        HirType::Table(s) => RaisinMirType::Table {
            struct_name: s.clone(),
            prov: Provenance::Owned(region_id),
        },
        HirType::Pool(inner) => RaisinMirType::Pool {
            elem: Box::new(lower_type(inner, region_id)),
            prov: Provenance::Owned(region_id),
        },
        HirType::Handle(inner) => RaisinMirType::Handle {
            elem: Box::new(lower_type(inner, region_id)),
        },
        HirType::Slice(inner) | HirType::SharedSlice(inner) => {
            let p = match inner.as_ref() {
                HirType::Prim(pr) => RaisinPrim::from_vuro(*pr),
                _ => RaisinPrim::U64,
            };
            RaisinMirType::MutSlice {
                elem: p,
                prov: Provenance::Owned(region_id),
            }
        }
        HirType::Buffer => RaisinMirType::MutSlice {
            elem: RaisinPrim::U8,
            prov: Provenance::Owned(region_id),
        },
    }
}

fn prim_of(ty: &HirType) -> RaisinPrim {
    match ty {
        HirType::Prim(p) => RaisinPrim::from_vuro(*p),
        _ => RaisinPrim::U64,
    }
}

struct FnLowerCtx<'a> {
    fn_name: &'a str,
    fn_effects: &'a BTreeMap<String, EffectKind>,
    static_bounds_elided: bool,
    next_vreg: VReg,
    next_bb: BlockId,
    next_region: RegionId,
    cur_bb: BlockId,
    blocks: Vec<RaisinMirBlock>,
    vars: BTreeMap<String, (VReg, RaisinMirType)>,
    owned_regions: Vec<(RegionId, VReg, String, &'static str)>,
    drops: Vec<PerceusDropPoint>,
    active_leases: Vec<String>,
    yield_points: Vec<u32>,
}

impl<'a> FnLowerCtx<'a> {
    fn new(fn_name: &'a str, fn_effects: &'a BTreeMap<String, EffectKind>, static_bounds_elided: bool) -> Self {
        Self {
            fn_name,
            fn_effects,
            static_bounds_elided,
            next_vreg: 1,
            next_bb: 1,
            next_region: 1,
            cur_bb: 0,
            blocks: vec![RaisinMirBlock {
                id: 0,
                insts: Vec::new(),
                term: RaisinMirTerm::Return(None),
            }],
            vars: BTreeMap::new(),
            owned_regions: Vec::new(),
            drops: Vec::new(),
            active_leases: Vec::new(),
            yield_points: Vec::new(),
        }
    }

    fn vreg(&mut self) -> VReg {
        let r = self.next_vreg;
        self.next_vreg += 1;
        r
    }

    fn new_bb(&mut self) -> BlockId {
        let id = self.next_bb;
        self.next_bb += 1;
        self.blocks.push(RaisinMirBlock {
            id,
            insts: Vec::new(),
            term: RaisinMirTerm::Return(None),
        });
        id
    }

    fn switch_bb(&mut self, id: BlockId) {
        self.cur_bb = id;
    }

    fn emit(&mut self, inst: RaisinMirInst) {
        self.blocks[self.cur_bb as usize].insts.push(inst);
    }

    fn set_term(&mut self, term: RaisinMirTerm) {
        self.blocks[self.cur_bb as usize].term = term;
    }

    fn alloc_region(&mut self, var_name: &str, kind: &'static str) -> (RegionId, VReg) {
        let rid = self.next_region;
        self.next_region += 1;
        let cap_v = self.vreg();
        self.emit(RaisinMirInst::ConstInt { dst: cap_v, ty: RaisinPrim::U64, val: 65_536 });
        let arena_v = self.vreg();
        self.emit(RaisinMirInst::ArenaInit { dst: arena_v, cap_bytes: cap_v, region_id: rid });
        self.owned_regions.push((rid, arena_v, var_name.to_string(), kind));
        (rid, arena_v)
    }

    fn emit_scope_drops(&mut self, from_len: usize) {
        let start = from_len.min(self.owned_regions.len());
        let to_drop: Vec<_> = self.owned_regions.drain(start..).collect();
        for (rid, arena_v, vname, kind) in to_drop.into_iter().rev() {
            self.emit(RaisinMirInst::PerceusDrop {
                region_id: rid,
                var_name: vname.clone(),
            });
            self.emit(RaisinMirInst::ArenaReset {
                arena: arena_v,
                region_id: rid,
            });
            self.drops.push(PerceusDropPoint {
                region_id: rid,
                var_name: vname,
                block_id: self.cur_bb,
                kind: kind.into(),
            });
        }
    }

    fn emit_return_drops(&mut self) {
        let snapshot: Vec<_> = self.owned_regions.clone();
        for (rid, arena_v, vname, kind) in snapshot.into_iter().rev() {
            self.emit(RaisinMirInst::PerceusDrop {
                region_id: rid,
                var_name: vname.clone(),
            });
            self.emit(RaisinMirInst::ArenaReset {
                arena: arena_v,
                region_id: rid,
            });
            self.drops.push(PerceusDropPoint {
                region_id: rid,
                var_name: vname,
                block_id: self.cur_bb,
                kind: kind.into(),
            });
        }
    }

    fn bounds_proof(&self) -> BoundsProof {
        if self.static_bounds_elided {
            BoundsProof::StaticProven
        } else {
            BoundsProof::RuntimeChecked
        }
    }

    fn lower_stmts(&mut self, stmts: &[HirStmt]) -> Result<(), BridgeError> {
        let mark = self.owned_regions.len();
        for st in stmts {
            self.lower_stmt(st)?;
        }
        self.emit_scope_drops(mark);
        Ok(())
    }

    fn lower_stmt(&mut self, st: &HirStmt) -> Result<(), BridgeError> {
        match st {
            HirStmt::Let { name, ty, value, .. } => {
                let v = self.lower_expr(value, Some(name))?;
                let mty = lower_type(ty, 0);
                self.vars.insert(name.clone(), (v, mty));
            }
            HirStmt::Assign { name, value, .. } => {
                let v = self.lower_expr(value, Some(name))?;
                let (dst, mty) = self
                    .vars
                    .get(name)
                    .cloned()
                    .unwrap_or((v, lower_type(&value.ty, 0)));
                self.emit(RaisinMirInst::Copy { dst, src: v, ty: mty });
            }
            HirStmt::FieldSet { var, value, .. } => {
                let v = self.lower_expr(value, None)?;
                if let Some((dst, mty)) = self.vars.get(var).cloned() {
                    self.emit(RaisinMirInst::Copy { dst, src: v, ty: mty });
                }
            }
            HirStmt::IndexSet { target, target_ty, index, value, .. } => {
                let idx = self.lower_expr(index, None)?;
                let val = self.lower_expr(value, None)?;
                let base = self.vars.get(target).map(|(r, _)| *r).unwrap_or(0);
                let elem = match target_ty {
                    HirType::Slice(e) | HirType::SharedSlice(e) => prim_of(e),
                    HirType::Buffer => RaisinPrim::U8,
                    _ => prim_of(&value.ty),
                };
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Store {
                    base,
                    index: idx,
                    val,
                    elem,
                    col: None,
                    bounds: bp,
                    align: AlignProof::Aligned64,
                    alias: AliasClass::NoAlias(0),
                });
            }
            HirStmt::TableColSet { table, col_index, index, value, .. } => {
                let idx = self.lower_expr(index, None)?;
                let val = self.lower_expr(value, None)?;
                let base = self.vars.get(table).map(|(r, _)| *r).unwrap_or(0);
                let bp = self.bounds_proof();
                let ci = *col_index as u32;
                self.emit(RaisinMirInst::Store {
                    base,
                    index: idx,
                    val,
                    elem: prim_of(&value.ty),
                    col: Some(ci),
                    bounds: bp,
                    align: AlignProof::Aligned64,
                    alias: AliasClass::NoAlias(ci + 1),
                });
            }
            HirStmt::TableRowSet { table, index, value, .. } => {
                let idx = self.lower_expr(index, None)?;
                let val = self.lower_expr(value, None)?;
                let base = self.vars.get(table).map(|(r, _)| *r).unwrap_or(0);
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Store {
                    base,
                    index: idx,
                    val,
                    elem: RaisinPrim::U64,
                    col: Some(0),
                    bounds: bp,
                    align: AlignProof::Aligned64,
                    alias: AliasClass::NoAlias(1),
                });
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let c = self.lower_expr(cond, None)?;
                let then_bb = self.new_bb();
                let else_bb = self.new_bb();
                let merge_bb = self.new_bb();
                self.set_term(RaisinMirTerm::Branch { cond: c, then_bb, else_bb });

                self.switch_bb(then_bb);
                self.lower_stmts(then_body)?;
                if matches!(self.blocks[self.cur_bb as usize].term, RaisinMirTerm::Return(None)) {
                    self.set_term(RaisinMirTerm::Goto(merge_bb));
                }

                self.switch_bb(else_bb);
                self.lower_stmts(else_body)?;
                if matches!(self.blocks[self.cur_bb as usize].term, RaisinMirTerm::Return(None)) {
                    self.set_term(RaisinMirTerm::Goto(merge_bb));
                }

                self.switch_bb(merge_bb);
            }
            HirStmt::ForRange { var, var_ty, start, end, body, .. } => {
                let sv = self.lower_expr(start, None)?;
                let ev = self.lower_expr(end, None)?;
                let iv = self.vreg();
                let pty = RaisinPrim::from_vuro(*var_ty);
                self.emit(RaisinMirInst::Copy { dst: iv, src: sv, ty: RaisinMirType::Prim(pty) });
                let prev = self.vars.insert(var.clone(), (iv, RaisinMirType::Prim(pty)));

                let hdr = self.new_bb();
                let bdy = self.new_bb();
                let exit = self.new_bb();
                self.set_term(RaisinMirTerm::Goto(hdr));

                self.switch_bb(hdr);
                let cond = self.vreg();
                self.emit(RaisinMirInst::Binary {
                    dst: cond,
                    op: vuro_v15_unified::BinOp::Lt,
                    lhs: iv,
                    rhs: ev,
                    ty: pty,
                    checked_trap: false,
                });
                self.set_term(RaisinMirTerm::Branch { cond, then_bb: bdy, else_bb: exit });

                self.switch_bb(bdy);
                self.lower_stmts(body)?;
                let one = self.vreg();
                self.emit(RaisinMirInst::ConstInt { dst: one, ty: pty, val: 1 });
                let next_iv = self.vreg();
                self.emit(RaisinMirInst::Binary {
                    dst: next_iv,
                    op: vuro_v15_unified::BinOp::Add,
                    lhs: iv,
                    rhs: one,
                    ty: pty,
                    checked_trap: false,
                });
                self.emit(RaisinMirInst::Copy { dst: iv, src: next_iv, ty: RaisinMirType::Prim(pty) });
                self.set_term(RaisinMirTerm::Goto(hdr));

                self.switch_bb(exit);
                if let Some(p) = prev {
                    self.vars.insert(var.clone(), p);
                } else {
                    self.vars.remove(var);
                }
            }
            HirStmt::While { cond, body, .. } => {
                let hdr = self.new_bb();
                let bdy = self.new_bb();
                let exit = self.new_bb();
                self.set_term(RaisinMirTerm::Goto(hdr));
                self.switch_bb(hdr);
                let c = self.lower_expr(cond, None)?;
                self.set_term(RaisinMirTerm::Branch { cond: c, then_bb: bdy, else_bb: exit });
                self.switch_bb(bdy);
                self.lower_stmts(body)?;
                self.set_term(RaisinMirTerm::Goto(hdr));
                self.switch_bb(exit);
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                let _sv = self.lower_expr(scrutinee, None)?;
                let merge_bb = self.new_bb();
                for arm in arms {
                    let arm_bb = self.new_bb();
                    self.set_term(RaisinMirTerm::Goto(arm_bb));
                    self.switch_bb(arm_bb);
                    self.lower_stmts(&arm.body)?;
                    if let Some(v) = &arm.value {
                        let _ = self.lower_expr(v, None)?;
                    }
                    self.set_term(RaisinMirTerm::Goto(merge_bb));
                }
                self.switch_bb(merge_bb);
            }
            HirStmt::Lease { targets, body, .. } => {
                let vregs: Vec<VReg> = targets
                    .iter()
                    .filter_map(|t| self.vars.get(t).map(|(r, _)| *r))
                    .collect();
                self.emit(RaisinMirInst::LeaseEnter { targets: vregs.clone() });
                let prev_len = self.active_leases.len();
                self.active_leases.extend(targets.iter().cloned());
                let res = self.lower_stmts(body);
                self.active_leases.truncate(prev_len);
                self.emit(RaisinMirInst::LeaseExit { targets: vregs });
                res?;
            }
            HirStmt::AwaitSlot { expr, .. } => {
                if !self.active_leases.is_empty() {
                    return Err(BridgeError::LeaseAcrossAwait {
                        fn_name: self.fn_name.into(),
                        leased: self.active_leases.clone(),
                    });
                }
                let val = match expr {
                    Some(e) => Some(self.lower_expr(e, None)?),
                    None => None,
                };
                let sid = self.yield_points.len() as u32 + 1;
                self.yield_points.push(sid);
                self.emit(RaisinMirInst::AsyncYield { state_idx: sid, value: val });
            }
            HirStmt::Return { value, .. } => {
                let rv = match value {
                    Some(v) => Some(self.lower_expr(v, None)?),
                    None => None,
                };
                self.emit_return_drops();
                self.set_term(RaisinMirTerm::Return(rv));
            }
            HirStmt::Pre { cond, .. } => {
                let _ = self.lower_expr(cond, None)?;
            }
            HirStmt::ExprStmt { expr, .. } => {
                let _ = self.lower_expr(expr, None)?;
            }
        }
        Ok(())
    }

    fn lower_expr(&mut self, expr: &HirExpr, bind_name: Option<&str>) -> Result<VReg, BridgeError> {
        let pty = prim_of(&expr.ty);
        match &expr.kind {
            HirExprKind::IntLit(v) => {
                let dst = self.vreg();
                self.emit(RaisinMirInst::ConstInt { dst, ty: pty, val: *v as u64 });
                Ok(dst)
            }
            HirExprKind::UIntLit(v) => {
                let dst = self.vreg();
                self.emit(RaisinMirInst::ConstInt { dst, ty: pty, val: *v });
                Ok(dst)
            }
            HirExprKind::FloatLit(v) => {
                let dst = self.vreg();
                let bits = if pty == RaisinPrim::F32 {
                    (*v as f32).to_bits() as u64
                } else {
                    v.to_bits()
                };
                self.emit(RaisinMirInst::ConstFloat { dst, ty: pty, bits });
                Ok(dst)
            }
            HirExprKind::BoolLit(b) => {
                let dst = self.vreg();
                self.emit(RaisinMirInst::ConstBool { dst, val: *b });
                Ok(dst)
            }
            HirExprKind::VoidLit => {
                let dst = self.vreg();
                self.emit(RaisinMirInst::ConstInt { dst, ty: RaisinPrim::U64, val: 0 });
                Ok(dst)
            }
            HirExprKind::Var(name) => {
                Ok(self.vars.get(name).map(|(r, _)| *r).unwrap_or(0))
            }
            HirExprKind::Unary { op, expr: inner } => {
                let s = self.lower_expr(inner, None)?;
                let dst = self.vreg();
                self.emit(RaisinMirInst::Unary { dst, op: *op, src: s, ty: pty });
                Ok(dst)
            }
            HirExprKind::Binary { op, lhs, rhs } => {
                let l = self.lower_expr(lhs, None)?;
                let r = self.lower_expr(rhs, None)?;
                let dst = self.vreg();
                let lty = prim_of(&lhs.ty);
                self.emit(RaisinMirInst::Binary {
                    dst,
                    op: *op,
                    lhs: l,
                    rhs: r,
                    ty: lty,
                    checked_trap: lty.is_int(),
                });
                Ok(dst)
            }
            HirExprKind::Cast { expr: inner, to } => {
                let s = self.lower_expr(inner, None)?;
                let dst = self.vreg();
                self.emit(RaisinMirInst::Cast {
                    dst,
                    src: s,
                    from: prim_of(&inner.ty),
                    to: RaisinPrim::from_vuro(*to),
                });
                Ok(dst)
            }
            HirExprKind::Call { callee, args, .. } => {
                let mut av = Vec::with_capacity(args.len());
                for a in args {
                    av.push(self.lower_expr(a, None)?);
                }
                let eff = EffectRow32::from_kind(
                    self.fn_effects.get(callee).copied().unwrap_or(EffectKind::Pure),
                );
                let ret_ty = lower_type(&expr.ty, 0);
                let dst = if matches!(expr.ty, HirType::Prim(PrimType::Void)) {
                    None
                } else {
                    Some(self.vreg())
                };
                self.emit(RaisinMirInst::Call {
                    dst,
                    callee: callee.clone(),
                    args: av,
                    ret_ty,
                    callee_effect: eff,
                });
                Ok(dst.unwrap_or(0))
            }
            HirExprKind::Intrinsic { op, args } => {
                let mut av = Vec::with_capacity(args.len());
                for a in args {
                    av.push(self.lower_expr(a, None)?);
                }
                let dst = self.vreg();
                self.emit(RaisinMirInst::Call {
                    dst: Some(dst),
                    callee: format!("vuro_math_{}", op.name()),
                    args: av,
                    ret_ty: lower_type(&expr.ty, 0),
                    callee_effect: EffectRow32::from_kind(EffectKind::Pure),
                });
                Ok(dst)
            }
            HirExprKind::StructInit { fields, .. } => {
                let mut fvs = Vec::with_capacity(fields.len());
                for (_, fe) in fields {
                    fvs.push(self.lower_expr(fe, None)?);
                }
                let dst = self.vreg();
                self.emit(RaisinMirInst::AggregateMake {
                    dst,
                    fields: fvs,
                    ty: lower_type(&expr.ty, 0),
                });
                Ok(dst)
            }
            HirExprKind::FieldGet { base, .. } => {
                let bv = self.lower_expr(base, None)?;
                let dst = self.vreg();
                self.emit(RaisinMirInst::AggregateGet {
                    dst,
                    agg: bv,
                    field_idx: 0,
                    ty: lower_type(&expr.ty, 0),
                });
                Ok(dst)
            }
            HirExprKind::EnumInit { tag, payload, .. } => {
                let mut fvs = Vec::with_capacity(1 + payload.len());
                let tv = self.vreg();
                self.emit(RaisinMirInst::ConstInt { dst: tv, ty: RaisinPrim::U32, val: *tag as u64 });
                fvs.push(tv);
                for p in payload {
                    fvs.push(self.lower_expr(p, None)?);
                }
                let dst = self.vreg();
                self.emit(RaisinMirInst::AggregateMake {
                    dst,
                    fields: fvs,
                    ty: lower_type(&expr.ty, 0),
                });
                Ok(dst)
            }
            HirExprKind::TableNew { struct_name, capacity } => {
                let cap = self.lower_expr(capacity, None)?;
                let (rid, arena_v) = self.alloc_region(bind_name.unwrap_or("_table"), "Table");
                let dst = self.vreg();
                self.emit(RaisinMirInst::ArenaAllocTable {
                    dst,
                    arena: arena_v,
                    struct_name: struct_name.clone(),
                    len: cap,
                    col_count: 1,
                    region_id: rid,
                });
                Ok(dst)
            }
            HirExprKind::TablePush { table, value } => {
                let v = self.lower_expr(value, None)?;
                let base = self.vars.get(table).map(|(r, _)| *r).unwrap_or(0);
                let idx = self.vreg();
                self.emit(RaisinMirInst::SliceLen { dst: idx, slice: base });
                self.emit(RaisinMirInst::Store {
                    base,
                    index: idx,
                    val: v,
                    elem: RaisinPrim::U64,
                    col: Some(0),
                    bounds: BoundsProof::RuntimeChecked,
                    align: AlignProof::Aligned64,
                    alias: AliasClass::NoAlias(1),
                });
                Ok(idx)
            }
            HirExprKind::TableLen { table } => {
                let base = self.vars.get(table).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                self.emit(RaisinMirInst::SliceLen { dst, slice: base });
                Ok(dst)
            }
            HirExprKind::TableColGet { table, col_index, index, .. } => {
                let idx = self.lower_expr(index, None)?;
                let base = self.vars.get(table).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                let ci = *col_index as u32;
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Load {
                    dst,
                    base,
                    index: idx,
                    elem: pty,
                    col: Some(ci),
                    bounds: bp,
                    align: AlignProof::Aligned64,
                    alias: AliasClass::NoAlias(ci + 1),
                });
                Ok(dst)
            }
            HirExprKind::TableRowGet { table, index, .. } => {
                let idx = self.lower_expr(index, None)?;
                let base = self.vars.get(table).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Load {
                    dst,
                    base,
                    index: idx,
                    elem: RaisinPrim::U64,
                    col: Some(0),
                    bounds: bp,
                    align: AlignProof::Aligned64,
                    alias: AliasClass::NoAlias(1),
                });
                Ok(dst)
            }
            HirExprKind::PoolNew { elem_ty, capacity } => {
                let cap = self.lower_expr(capacity, None)?;
                let (rid, arena_v) = self.alloc_region(bind_name.unwrap_or("_pool"), "Pool");
                let dst = self.vreg();
                self.emit(RaisinMirInst::ArenaAllocSlice {
                    dst,
                    arena: arena_v,
                    elem: prim_of(elem_ty),
                    len: cap,
                    region_id: rid,
                });
                Ok(dst)
            }
            HirExprKind::PoolAlloc { pool, value } => {
                let v = self.lower_expr(value, None)?;
                let pv = self.vars.get(pool).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                self.emit(RaisinMirInst::PoolAlloc { dst, pool: pv, val: v, region_id: 0 });
                Ok(dst)
            }
            HirExprKind::PoolGet { pool, handle } => {
                let hv = self.lower_expr(handle, None)?;
                let pv = self.vars.get(pool).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                self.emit(RaisinMirInst::PoolGet {
                    dst,
                    pool: pv,
                    handle: hv,
                    bounds: BoundsProof::RuntimeChecked,
                });
                Ok(dst)
            }
            HirExprKind::PoolSet { pool, handle, value } => {
                let hv = self.lower_expr(handle, None)?;
                let vv = self.lower_expr(value, None)?;
                let pv = self.vars.get(pool).map(|(r, _)| *r).unwrap_or(0);
                self.emit(RaisinMirInst::PoolSet {
                    pool: pv,
                    handle: hv,
                    val: vv,
                    bounds: BoundsProof::RuntimeChecked,
                });
                Ok(hv)
            }
            HirExprKind::PoolFree { pool, handle } => {
                let hv = self.lower_expr(handle, None)?;
                let pv = self.vars.get(pool).map(|(r, _)| *r).unwrap_or(0);
                self.emit(RaisinMirInst::PoolFree { pool: pv, handle: hv });
                Ok(hv)
            }
            HirExprKind::PoolLen { pool } => {
                let pv = self.vars.get(pool).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                self.emit(RaisinMirInst::SliceLen { dst, slice: pv });
                Ok(dst)
            }
            HirExprKind::SliceNew { elem_ty, len } => {
                let lv = self.lower_expr(len, None)?;
                let (rid, arena_v) = self.alloc_region(bind_name.unwrap_or("_slice"), "Slice");
                let dst = self.vreg();
                self.emit(RaisinMirInst::ArenaAllocSlice {
                    dst,
                    arena: arena_v,
                    elem: prim_of(elem_ty),
                    len: lv,
                    region_id: rid,
                });
                Ok(dst)
            }
            HirExprKind::BufferNew { capacity } => {
                let lv = self.lower_expr(capacity, None)?;
                let (rid, arena_v) = self.alloc_region(bind_name.unwrap_or("_buf"), "Buffer");
                let dst = self.vreg();
                self.emit(RaisinMirInst::ArenaAllocSlice {
                    dst,
                    arena: arena_v,
                    elem: RaisinPrim::U8,
                    len: lv,
                    region_id: rid,
                });
                Ok(dst)
            }
            HirExprKind::SliceGet { slice, index } | HirExprKind::BufferGet { buffer: slice, index } => {
                let bv = self.lower_expr(slice, None)?;
                let iv = self.lower_expr(index, None)?;
                let dst = self.vreg();
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Load {
                    dst,
                    base: bv,
                    index: iv,
                    elem: pty,
                    col: None,
                    bounds: bp,
                    align: AlignProof::Aligned64,
                    alias: AliasClass::NoAlias(0),
                });
                Ok(dst)
            }
            HirExprKind::SliceLen { slice } | HirExprKind::BufferLen { buffer: slice } => {
                let bv = self.lower_expr(slice, None)?;
                let dst = self.vreg();
                self.emit(RaisinMirInst::SliceLen { dst, slice: bv });
                Ok(dst)
            }
            HirExprKind::BufferPush { buffer, byte } => {
                let bv = self.lower_expr(byte, None)?;
                let base = self.vars.get(buffer).map(|(r, _)| *r).unwrap_or(0);
                let idx = self.vreg();
                self.emit(RaisinMirInst::SliceLen { dst: idx, slice: base });
                self.emit(RaisinMirInst::Store {
                    base,
                    index: idx,
                    val: bv,
                    elem: RaisinPrim::U8,
                    col: None,
                    bounds: BoundsProof::RuntimeChecked,
                    align: AlignProof::Unaligned,
                    alias: AliasClass::NoAlias(0),
                });
                Ok(idx)
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                let _c = self.lower_expr(cond, None)?;
                let tv = self.lower_expr(then_expr, None)?;
                let _ev = self.lower_expr(else_expr, None)?;
                Ok(tv)
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                self.lower_stmts(stmts)?;
                if let Some(t) = tail {
                    self.lower_expr(t, None)
                } else {
                    Ok(0)
                }
            }
            HirExprKind::MatchExpr { scrutinee, arms } => {
                let _sv = self.lower_expr(scrutinee, None)?;
                let dst = self.vreg();
                let mut last_v = dst;
                for arm in arms {
                    self.lower_stmts(&arm.body)?;
                    if let Some(v) = &arm.value {
                        last_v = self.lower_expr(v, None)?;
                    }
                }
                Ok(last_v)
            }
            HirExprKind::TableColSlice { table, .. } => {
                Ok(self.vars.get(table).map(|(r, _)| *r).unwrap_or(0))
            }
            HirExprKind::SharedSliceNew { elem_ty, len } => {
                let lv = self.lower_expr(len, None)?;
                let (rid, arena_v) = self.alloc_region(bind_name.unwrap_or("_shared"), "SharedSlice");
                let dst = self.vreg();
                self.emit(RaisinMirInst::ArenaAllocSlice {
                    dst,
                    arena: arena_v,
                    elem: prim_of(elem_ty),
                    len: lv,
                    region_id: rid,
                });
                Ok(dst)
            }
            HirExprKind::SharedAtomicLoad { target, index } => {
                let iv = self.lower_expr(index, None)?;
                let bv = self.vars.get(target).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Load {
                    dst, base: bv, index: iv, elem: pty, col: None,
                    bounds: bp, align: AlignProof::Aligned64, alias: AliasClass::MayAlias,
                });
                Ok(dst)
            }
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let iv = self.lower_expr(index, None)?;
                let vv = self.lower_expr(value, None)?;
                let bv = self.vars.get(target).map(|(r, _)| *r).unwrap_or(0);
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Store {
                    base: bv, index: iv, val: vv, elem: prim_of(&value.ty), col: None,
                    bounds: bp, align: AlignProof::Aligned64, alias: AliasClass::MayAlias,
                });
                Ok(0)
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let iv = self.lower_expr(index, None)?;
                let vv = self.lower_expr(value, None)?;
                let bv = self.vars.get(target).map(|(r, _)| *r).unwrap_or(0);
                let old_v = self.vreg();
                let bp = self.bounds_proof();
                self.emit(RaisinMirInst::Load {
                    dst: old_v, base: bv, index: iv, elem: pty, col: None,
                    bounds: bp, align: AlignProof::Aligned64, alias: AliasClass::MayAlias,
                });
                let sum_v = self.vreg();
                self.emit(RaisinMirInst::Binary {
                    dst: sum_v, op: vuro_v15_unified::BinOp::Add, lhs: old_v, rhs: vv,
                    ty: pty, checked_trap: false,
                });
                self.emit(RaisinMirInst::Store {
                    base: bv, index: iv, val: sum_v, elem: pty, col: None,
                    bounds: bp, align: AlignProof::Aligned64, alias: AliasClass::MayAlias,
                });
                Ok(old_v)
            }
            HirExprKind::SharedLen { target } => {
                let bv = self.vars.get(target).map(|(r, _)| *r).unwrap_or(0);
                let dst = self.vreg();
                self.emit(RaisinMirInst::SliceLen { dst, slice: bv });
                Ok(dst)
            }
            HirExprKind::Reduce { op, source } => {
                let sv = self.lower_expr(source, None)?;
                let dst = self.vreg();
                let cname = match op {
                    vuro_v15_unified::ReduceOp::Sum => "__vuro_reduce_sum",
                    vuro_v15_unified::ReduceOp::Max => "__vuro_reduce_max",
                };
                self.emit(RaisinMirInst::Call {
                    dst: Some(dst), callee: cname.into(), args: vec![sv],
                    ret_ty: lower_type(&expr.ty, 0),
                    callee_effect: EffectRow32::from_kind(EffectKind::Pure),
                });
                Ok(dst)
            }
            HirExprKind::HigherOrderMap { source, lifted_fn, captures }
            | HirExprKind::HigherOrderFilter { source, lifted_fn, captures } => {
                let sv = self.lower_expr(source, None)?;
                let mut av = vec![sv];
                for c in captures {
                    av.push(self.lower_expr(c, None)?);
                }
                let dst = self.vreg();
                self.emit(RaisinMirInst::Call {
                    dst: Some(dst), callee: lifted_fn.clone(), args: av,
                    ret_ty: lower_type(&expr.ty, 0),
                    callee_effect: EffectRow32::from_kind(EffectKind::Pure),
                });
                Ok(dst)
            }
            HirExprKind::HigherOrderReduce { source, init, lifted_fn, captures } => {
                let sv = self.lower_expr(source, None)?;
                let iv = self.lower_expr(init, None)?;
                let mut av = vec![sv, iv];
                for c in captures {
                    av.push(self.lower_expr(c, None)?);
                }
                let dst = self.vreg();
                self.emit(RaisinMirInst::Call {
                    dst: Some(dst), callee: lifted_fn.clone(), args: av,
                    ret_ty: lower_type(&expr.ty, 0),
                    callee_effect: EffectRow32::from_kind(EffectKind::Pure),
                });
                Ok(dst)
            }
        }
    }
}

/// Directly lower a verified `HirModule` into `RaisinMirModule` and certify all bridge invariants.
pub fn lower_hir_to_raisin_mir(
    hir: &HirModule,
    report: Option<&CheckReport>,
    utf8_literals: &[&str],
) -> Result<(RaisinMirModule, BridgeVerifyReport), BridgeError> {
    let t0 = Instant::now();
    let mut fn_effects = BTreeMap::new();
    for f in &hir.functions {
        fn_effects.insert(f.name.clone(), f.effect);
    }
    for e in &hir.externs {
        fn_effects.insert(e.name.clone(), e.effect);
    }

    let mut soa_layouts = BTreeMap::new();
    for (sname, lay) in &hir.soa_layouts {
        let cols = lay
            .columns
            .iter()
            .map(|c| (c.path.clone(), prim_of(&c.ty), c.col_index as u32))
            .collect();
        soa_layouts.insert(
            sname.clone(),
            RaisinSoaLayout {
                struct_name: sname.clone(),
                columns: cols,
            },
        );
    }

    let mut rodata_utf8 = Vec::with_capacity(hir.rodata_strings.len() + utf8_literals.len());
    for entry in hir.rodata_strings.entries() {
        rodata_utf8.push(RodataUtf8Entry {
            id: entry.id,
            text: hir.rodata_strings.get_str(entry.id).unwrap_or("").to_string(),
            byte_len: entry.byte_len as usize,
        });
    }
    let mut next_id = rodata_utf8.len() as u32;
    for &s in utf8_literals {
        if !rodata_utf8.iter().any(|e| e.text == s) {
            rodata_utf8.push(RodataUtf8Entry {
                id: next_id,
                text: s.to_string(),
                byte_len: s.len(),
            });
            next_id += 1;
        }
    }

    let static_elided = report.map(|r| r.is_ok() && r.summary.static_proven > 0).unwrap_or(false);
    let mut functions = Vec::with_capacity(hir.functions.len());

    for f in &hir.functions {
        functions.push(lower_single_fn(f, &fn_effects, static_elided)?);
    }

    let mir = RaisinMirModule {
        name: hir.name.clone(),
        soa_layouts,
        rodata_utf8,
        functions,
        lower_us: t0.elapsed().as_micros() as u64,
    };
    let verify = verify_bridge_invariants(hir, &mir)?;
    Ok((mir, verify))
}

fn lower_single_fn(
    f: &HirFn,
    fn_effects: &BTreeMap<String, EffectKind>,
    static_elided: bool,
) -> Result<RaisinMirFn, BridgeError> {
    let mut ctx = FnLowerCtx::new(&f.name, fn_effects, static_elided);
    let mut params = Vec::with_capacity(f.params.len());
    for (idx, p) in f.params.iter().enumerate() {
        let vr = ctx.vreg();
        let mty = lower_type(&p.ty, 0);
        let alias_class = if p.is_inout || matches!(p.ty, HirType::Table(_) | HirType::Slice(_)) {
            AliasClass::NoAlias((idx as u32) + 1)
        } else {
            AliasClass::MayAlias
        };
        ctx.vars.insert(p.name.clone(), (vr, mty.clone()));
        params.push(RaisinMirParam {
            name: p.name.clone(),
            vreg: vr,
            ty: mty,
            is_inout: p.is_inout,
            alias_class,
        });
    }
    ctx.lower_stmts(&f.body)?;
    let async_frame = if !ctx.yield_points.is_empty() {
        let sc = (ctx.yield_points.len() as u32) + 2;
        Some(AsyncPollFrame {
            fn_name: f.name.clone(),
            state_count: sc,
            yield_points: ctx.yield_points.clone(),
            frame_bytes: 16 + sc * 8,
            lease_checked: true,
        })
    } else {
        None
    };

    Ok(RaisinMirFn {
        name: f.name.clone(),
        params,
        ret_ty: lower_type(&f.ret, 0),
        effect: EffectRow32::from_kind(f.effect),
        blocks: ctx.blocks,
        drops: ctx.drops,
        async_frame,
        vreg_count: ctx.next_vreg,
    })
}
