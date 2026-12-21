// SPDX-License-Identifier: Apache-2.0
//! Demand-driven pure-Wasm32 transcendental math helpers (0 host imports).

use std::collections::BTreeSet;
use vuro_v15_unified::{HirExpr, HirExprKind, HirFn, HirStmt, HirType, MathOp, PrimType};
use crate::layout::WasmValType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MathHelper { FastSinF32, SinF32, CosF32, ExpF32, Atan2F32, SinF64, CosF64, ExpF64, Atan2F64 }

impl MathHelper {
    pub fn for_intrinsic(op: MathOp, ty: &HirType) -> Option<Self> {
        match (op, *ty == HirType::Prim(PrimType::F64)) {
            (MathOp::FastSin | MathOp::FastCos, _) => Some(Self::FastSinF32),
            (MathOp::Sin, false) => Some(Self::SinF32), (MathOp::Cos, false) => Some(Self::CosF32),
            (MathOp::Exp, false) => Some(Self::ExpF32), (MathOp::Atan2, false) => Some(Self::Atan2F32),
            (MathOp::Sin, true) => Some(Self::SinF64), (MathOp::Cos, true) => Some(Self::CosF64),
            (MathOp::Exp, true) => Some(Self::ExpF64), (MathOp::Atan2, true) => Some(Self::Atan2F64),
            _ => None,
        }
    }
    pub fn sig(self) -> (Vec<WasmValType>, Vec<WasmValType>) {
        use WasmValType::{F32, F64};
        match self {
            Self::FastSinF32 | Self::SinF32 | Self::CosF32 | Self::ExpF32 => (vec![F32], vec![F32]),
            Self::Atan2F32 => (vec![F32, F32], vec![F32]),
            Self::SinF64 | Self::CosF64 | Self::ExpF64 => (vec![F64], vec![F64]),
            Self::Atan2F64 => (vec![F64, F64], vec![F64]),
        }
    }
}

pub fn collect_needed_helpers(fns: &[&HirFn]) -> Vec<MathHelper> {
    let mut set = BTreeSet::new();
    for f in fns { for p in &f.preconditions { scan_expr(p, &mut set); } scan_stmts(&f.body, &mut set); }
    if set.contains(&MathHelper::CosF32) { set.insert(MathHelper::SinF32); }
    if set.contains(&MathHelper::CosF64) { set.insert(MathHelper::SinF64); }
    set.into_iter().collect()
}

fn scan_stmts(stmts: &[HirStmt], out: &mut BTreeSet<MathHelper>) {
    for s in stmts {
        match s {
            HirStmt::Let { value, .. } | HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
            | HirStmt::Pre { cond: value, .. } | HirStmt::ExprStmt { expr: value, .. }
            | HirStmt::Return { value: Some(value), .. } | HirStmt::AwaitSlot { expr: Some(value), .. } => scan_expr(value, out),
            HirStmt::IndexSet { index, value, .. } | HirStmt::TableColSet { index, value, .. }
            | HirStmt::TableRowSet { index, value, .. } => { scan_expr(index, out); scan_expr(value, out); }
            HirStmt::If { cond, then_body, else_body, .. } => { scan_expr(cond, out); scan_stmts(then_body, out); scan_stmts(else_body, out); }
            HirStmt::ForRange { start, end, body, .. } => { scan_expr(start, out); scan_expr(end, out); scan_stmts(body, out); }
            HirStmt::While { cond, body, .. } => { scan_expr(cond, out); scan_stmts(body, out); }
            HirStmt::Match { scrutinee, arms, .. } => { scan_expr(scrutinee, out); for a in arms { scan_stmts(&a.body, out); if let Some(v) = &a.value { scan_expr(v, out); } } }
            HirStmt::Lease { body, .. } => scan_stmts(body, out),
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
        }
    }
}

fn scan_expr(e: &HirExpr, out: &mut BTreeSet<MathHelper>) {
    if let HirExprKind::Intrinsic { op, .. } = &e.kind { if let Some(h) = MathHelper::for_intrinsic(*op, &e.ty) { out.insert(h); } }
    match &e.kind {
        HirExprKind::MatchExpr { arms, .. } => for a in arms { scan_stmts(&a.body, out); },
        HirExprKind::BlockExpr { stmts, .. } => scan_stmts(stmts, out),
        _ => {}
    }
    e.for_each_child(&mut |c| scan_expr(c, out));
}

struct B(Vec<u8>);
impl B {
    fn new() -> Self { Self(Vec::with_capacity(128)) }
    fn op(&mut self, b: u8) -> &mut Self { self.0.push(b); self }
    fn raw(&mut self, s: &[u8]) -> &mut Self { self.0.extend_from_slice(s); self }
    fn uleb(&mut self, mut v: u32) -> &mut Self { loop { let mut b = (v & 0x7F) as u8; v >>= 7; if v != 0 { b |= 0x80; } self.0.push(b); if v == 0 { break; } } self }
    fn sleb(&mut self, mut v: i64) -> &mut Self { loop { let b = (v & 0x7F) as u8; v >>= 7; let d = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0); self.0.push(if d { b } else { b | 0x80 }); if d { break; } } self }
    fn lget(&mut self, i: u32) -> &mut Self { self.op(0x20).uleb(i) }
    fn lset(&mut self, i: u32) -> &mut Self { self.op(0x21).uleb(i) }
    fn ltee(&mut self, i: u32) -> &mut Self { self.op(0x22).uleb(i) }
    fn i32c(&mut self, v: i32) -> &mut Self { self.op(0x41).sleb(v as i64) }
    fn i64c(&mut self, v: i64) -> &mut Self { self.op(0x42).sleb(v) }
    fn f32c(&mut self, v: f32) -> &mut Self { self.op(0x43).raw(&v.to_le_bytes()) }
    fn f64c(&mut self, v: f64) -> &mut Self { self.op(0x44).raw(&v.to_le_bytes()) }
    fn call(&mut self, f: u32) -> &mut Self { self.op(0x10).uleb(f) }
    fn finish(self, locals: &[(u32, WasmValType)]) -> Vec<u8> {
        let mut out = B::new(); out.uleb(locals.len() as u32);
        for &(n, t) in locals { out.uleb(n).op(t.byte()); }
        out.raw(&self.0).op(0x0B); out.0
    }
}

pub fn build_helper_body(h: MathHelper, sin_f32_idx: Option<u32>, sin_f64_idx: Option<u32>) -> Vec<u8> {
    use WasmValType::{F32, F64};
    let mut b = B::new();
    match h {
        MathHelper::FastSinF32 => {
            b.lget(0).f32c(0.15915494).op(0x94).ltee(1).f32c(0.5).op(0x92).op(0x8E).lget(1).op(0x93).op(0x8C).f32c(6.2831855).op(0x94).lset(1);
            b.f32c(1.2732395).lget(1).op(0x94).f32c(0.40528473).lget(1).op(0x94).lget(1).op(0x8B).op(0x94).op(0x93).ltee(2);
            b.f32c(0.775).f32c(0.225).lget(2).op(0x8B).op(0x94).op(0x92).op(0x94); b.finish(&[(2, F32)])
        }
        MathHelper::SinF32 => {
            b.lget(0).f32c(0.15915494).op(0x94).ltee(1).f32c(0.5).op(0x92).op(0x8E).lget(1).op(0x93).op(0x8C).f32c(6.2831855).op(0x94).lset(1);
            b.lget(1).f32c(1.5707964).op(0x5E).raw(&[0x04, 0x40]).f32c(3.1415927).lget(1).op(0x93).lset(1).op(0x05).lget(1).f32c(-1.5707964).op(0x5D).raw(&[0x04, 0x40]).f32c(-3.1415927).lget(1).op(0x93).lset(1).op(0x0B).op(0x0B);
            b.lget(1).lget(1).op(0x94).lset(2);
            b.lget(1).f32c(1.0).lget(2).f32c(-0.16666657).lget(2).f32c(0.008333026).lget(2).f32c(-0.00019807418).lget(2).f32c(0.000002601903).raw(&[0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94]); b.finish(&[(2, F32)])
        }
        MathHelper::CosF32 => { b.lget(0).f32c(1.5707964).op(0x92).call(sin_f32_idx.unwrap()); b.finish(&[]) }
        MathHelper::ExpF32 => {
            b.lget(0).f32c(-88.0).op(0x5F).raw(&[0x04, 0x40]).f32c(0.0).op(0x0F).op(0x0B);
            b.lget(0).f32c(88.72284).op(0x60).raw(&[0x04, 0x40]).f32c(f32::INFINITY).op(0x0F).op(0x0B);
            b.lget(0).f32c(1.442695).op(0x94).f32c(0.5).op(0x92).op(0x8E).ltee(1).f32c(0.6931472).op(0x94).lget(0).op(0x93).op(0x8C).lset(2);
            b.lget(1).raw(&[0xFC, 0x00]).i32c(127).op(0x6A).i32c(23).op(0x74).op(0xBE);
            b.f32c(1.0).lget(2).f32c(1.0).lget(2).f32c(0.5).lget(2).f32c(0.16666667).lget(2).f32c(0.041666668).lget(2).f32c(0.008333334).lget(2).f32c(0.0013888889).raw(&[0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94]); b.finish(&[(2, F32)])
        }
        MathHelper::Atan2F32 => {
            b.lget(1).op(0x8B).lset(2).lget(0).op(0x8B).lset(3);
            b.lget(2).lget(3).op(0x97).f32c(0.0).op(0x5B).raw(&[0x04, 0x40]).f32c(0.0).op(0x0F).op(0x0B);
            b.lget(2).lget(3).op(0x96).lget(2).lget(3).op(0x97).op(0x95).ltee(4).lget(4).op(0x94).lset(5);
            b.lget(4).f32c(0.99999933).lget(5).f32c(-0.33329856).lget(5).f32c(0.19946536).lget(5).f32c(-0.13908534).lget(5).f32c(0.09642004).lget(5).f32c(-0.05590989).lget(5).f32c(0.02186123).lget(5).f32c(-0.00405406).raw(&[0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94,0x92,0x94]).lset(6);
            b.lget(3).lget(2).op(0x5E).raw(&[0x04, 0x40]).f32c(1.5707964).lget(6).op(0x93).lset(6).op(0x0B);
            b.lget(1).f32c(0.0).op(0x5D).raw(&[0x04, 0x40]).f32c(3.1415927).lget(6).op(0x93).lset(6).op(0x0B);
            b.lget(0).f32c(0.0).op(0x5D).raw(&[0x04, 0x40]).lget(6).op(0x8C).lset(6).op(0x0B).lget(6); b.finish(&[(5, F32)])
        }
        MathHelper::SinF64 => {
            b.lget(0).f64c(0.15915494309189535).op(0xA2).ltee(1).f64c(0.5).op(0xA0).op(0x9C).lget(1).op(0xA1).op(0x9A).f64c(6.283185307179586).op(0xA2).lset(1);
            b.lget(1).f64c(std::f64::consts::FRAC_PI_2).op(0x64).raw(&[0x04, 0x40]).f64c(std::f64::consts::PI).lget(1).op(0xA1).lset(1).op(0x05).lget(1).f64c(-std::f64::consts::FRAC_PI_2).op(0x63).raw(&[0x04, 0x40]).f64c(-std::f64::consts::PI).lget(1).op(0xA1).lset(1).op(0x0B).op(0x0B);
            b.lget(1).lget(1).op(0xA2).lset(2);
            b.lget(1).f64c(1.0).lget(2).f64c(-1.0/6.0).lget(2).f64c(1.0/120.0).lget(2).f64c(-1.0/5040.0).lget(2).f64c(1.0/362880.0).lget(2).f64c(-1.0/39916800.0).lget(2).f64c(1.0/6227020800.0).raw(&[0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2]); b.finish(&[(2, F64)])
        }
        MathHelper::CosF64 => { b.lget(0).f64c(std::f64::consts::FRAC_PI_2).op(0xA0).call(sin_f64_idx.unwrap()); b.finish(&[]) }
        MathHelper::ExpF64 => {
            b.lget(0).f64c(-708.0).op(0x65).raw(&[0x04, 0x40]).f64c(0.0).op(0x0F).op(0x0B);
            b.lget(0).f64c(709.78).op(0x66).raw(&[0x04, 0x40]).f64c(f64::INFINITY).op(0x0F).op(0x0B);
            b.lget(0).f64c(std::f64::consts::LOG2_E).op(0xA2).f64c(0.5).op(0xA0).op(0x9C).ltee(1).f64c(std::f64::consts::LN_2).op(0xA2).lget(0).op(0xA1).op(0x9A).lset(2);
            b.lget(1).raw(&[0xFC, 0x06]).i64c(1023).op(0x7C).i64c(52).op(0x86).op(0xBF);
            b.f64c(1.0).lget(2).f64c(1.0).lget(2).f64c(0.5).lget(2).f64c(1.0/6.0).lget(2).f64c(1.0/24.0).lget(2).f64c(1.0/120.0).lget(2).f64c(1.0/720.0).lget(2).f64c(1.0/5040.0).lget(2).f64c(1.0/40320.0).raw(&[0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2]); b.finish(&[(2, F64)])
        }
        MathHelper::Atan2F64 => {
            b.lget(1).op(0x99).lset(2).lget(0).op(0x99).lset(3);
            b.lget(2).lget(3).op(0xA5).f64c(0.0).op(0x61).raw(&[0x04, 0x40]).f64c(0.0).op(0x0F).op(0x0B);
            b.lget(2).lget(3).op(0xA4).lget(2).lget(3).op(0xA5).op(0xA3).ltee(4).lget(4).op(0xA2).lset(5);
            b.lget(4).f64c(1.0).f64c(1.0).lget(5).op(0xA0).op(0x9F).op(0xA0).op(0xA3).ltee(4).lget(4).op(0xA2).lset(5);
            b.f64c(2.0).lget(4).f64c(1.0).lget(5).f64c(-1.0/3.0).lget(5).f64c(1.0/5.0).lget(5).f64c(-1.0/7.0).lget(5).f64c(1.0/9.0).lget(5).f64c(-1.0/11.0).lget(5).f64c(1.0/13.0).raw(&[0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA0,0xA2,0xA2]).lset(6);
            b.lget(3).lget(2).op(0x64).raw(&[0x04, 0x40]).f64c(std::f64::consts::FRAC_PI_2).lget(6).op(0xA1).lset(6).op(0x0B);
            b.lget(1).f64c(0.0).op(0x63).raw(&[0x04, 0x40]).f64c(std::f64::consts::PI).lget(6).op(0xA1).lset(6).op(0x0B);
            b.lget(0).f64c(0.0).op(0x63).raw(&[0x04, 0x40]).lget(6).op(0x9A).lset(6).op(0x0B).lget(6); b.finish(&[(5, F64)])
        }
    }
}
