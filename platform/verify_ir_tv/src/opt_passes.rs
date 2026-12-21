// SPDX-License-Identifier: Apache-2.0
//! Real Ring-0 HIR Optimization Pipeline over Unified Vuro v1.5 `HirModule`.
//!
//! Passes:
//! 1. `const_fold`: exact-width wrapping constant folding + straight-line immutable `let` propagation
//! 2. `algebraic_simplify`: additive/multiplicative/bitwise/shift/boolean identity rewrites
//! 3. `strength_reduce`: power-of-two multiply -> shift (`x * 2^k -> x << k`), unsigned div/rem -> shift/mask
//! 4. `dce`: dead-branch elimination, post-return unreachable code removal, zero-trip loop removal
//! 5. `static_proven_elision`: `ProofIndex`-audited `StaticProven` bounds & divisor check elision

use std::collections::HashMap;
use linear_contract_checker::CheckReport;
use vuro_v15_codegen::ProofIndex;
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::{
    BinOp, HirExpr, HirExprKind, HirFn, HirModule, HirStmt, HirType, PrimType, Span, UnaryOp,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptPassTrace {
    pub pass_name: String,
    pub fn_name: String,
    pub rewrites: usize,
    pub details: Vec<String>,
}

impl OptPassTrace {
    pub fn to_json(&self) -> String {
        let ds: Vec<String> = self.details.iter().map(|d| format!("\"{}\"", json_escape(d))).collect();
        format!(
            "{{\"pass\":\"{}\",\"fn_name\":\"{}\",\"rewrites\":{},\"details\":[{}]}}",
            json_escape(&self.pass_name), json_escape(&self.fn_name), self.rewrites, ds.join(",")
        )
    }
}

#[derive(Debug, Clone)]
pub struct OptResult {
    pub post_hir: HirModule,
    pub traces: Vec<OptPassTrace>,
    pub elided_bounds_sites: Vec<(String, u32, u32)>,
    pub elided_div_sites: Vec<(String, u32, u32)>,
}

/// Optimize a real `HirModule` with a `ProofIndex`, returning `(post_hir, traces)`.
pub fn optimize_hir(hir: &HirModule, proof_index: &ProofIndex) -> (HirModule, Vec<OptPassTrace>) {
    let res = optimize_hir_detailed(hir, proof_index);
    (res.post_hir, res.traces)
}

/// Optimize a `HirModule` using an optional `CheckReport` for `StaticProven` elision.
pub fn optimize_hir_with_report(hir: &HirModule, report: Option<&CheckReport>) -> OptResult {
    let proof_index = ProofIndex::from_report(report);
    optimize_hir_detailed(hir, &proof_index)
}

pub fn optimize_hir_detailed(hir: &HirModule, proof_index: &ProofIndex) -> OptResult {
    let mut post = hir.clone();
    let mut traces = Vec::new();
    let mut elided_bounds_sites = Vec::new();
    let mut elided_div_sites = Vec::new();

    for f in &mut post.functions {
        let mut cf = OptPassTrace { pass_name: "const_fold".into(), fn_name: f.name.clone(), rewrites: 0, details: vec![] };
        let mut alg = OptPassTrace { pass_name: "algebraic_simplify".into(), fn_name: f.name.clone(), rewrites: 0, details: vec![] };
        let mut sr = OptPassTrace { pass_name: "strength_reduce".into(), fn_name: f.name.clone(), rewrites: 0, details: vec![] };
        let mut dce = OptPassTrace { pass_name: "dce".into(), fn_name: f.name.clone(), rewrites: 0, details: vec![] };
        let mut elide = OptPassTrace { pass_name: "static_proven_elision".into(), fn_name: f.name.clone(), rewrites: 0, details: vec![] };

        // Fixpoint up to 3 iterations so const-prop -> fold -> strength-reduce -> dce cascade cleanly.
        for _ in 0..3 {
            let before = cf.rewrites + alg.rewrites + sr.rewrites + dce.rewrites;
            let mut env = HashMap::new();
            f.body = opt_stmts(&f.body, &mut env, &mut cf, &mut alg, &mut sr, &mut dce);
            if cf.rewrites + alg.rewrites + sr.rewrites + dce.rewrites == before {
                break;
            }
        }
        audit_static_elision(f, proof_index, &mut elide, &mut elided_bounds_sites, &mut elided_div_sites);
        for t in [cf, alg, sr, dce, elide] {
            if t.rewrites > 0 { traces.push(t); }
        }
    }

    OptResult { post_hir: post, traces, elided_bounds_sites, elided_div_sites }
}

/// True iff two expressions are structurally identical (ignoring source `Span`).
pub fn expr_struct_eq(a: &HirExpr, b: &HirExpr) -> bool {
    if a.ty != b.ty { return false; }
    match (&a.kind, &b.kind) {
        (HirExprKind::IntLit(x), HirExprKind::IntLit(y)) => x == y,
        (HirExprKind::UIntLit(x), HirExprKind::UIntLit(y)) => x == y,
        (HirExprKind::BoolLit(x), HirExprKind::BoolLit(y)) => x == y,
        (HirExprKind::VoidLit, HirExprKind::VoidLit) => true,
        (HirExprKind::Var(x), HirExprKind::Var(y)) => x == y,
        (HirExprKind::Unary { op: o1, expr: e1 }, HirExprKind::Unary { op: o2, expr: e2 }) => o1 == o2 && expr_struct_eq(e1, e2),
        (HirExprKind::Binary { op: o1, lhs: l1, rhs: r1 }, HirExprKind::Binary { op: o2, lhs: l2, rhs: r2 }) => {
            o1 == o2 && expr_struct_eq(l1, l2) && expr_struct_eq(r1, r2)
        }
        (HirExprKind::Cast { expr: e1, to: t1 }, HirExprKind::Cast { expr: e2, to: t2 }) => t1 == t2 && expr_struct_eq(e1, e2),
        (HirExprKind::Intrinsic { op: o1, args: a1 }, HirExprKind::Intrinsic { op: o2, args: a2 }) => {
            o1 == o2 && a1.len() == a2.len() && a1.iter().zip(a2.iter()).all(|(x, y)| expr_struct_eq(x, y))
        }
        (HirExprKind::FieldGet { base: b1, field: f1 }, HirExprKind::FieldGet { base: b2, field: f2 }) => f1 == f2 && expr_struct_eq(b1, b2),
        _ => false,
    }
}

/// True iff an expression cannot trap, allocate, mutate state, or call functions.
pub fn is_pure_expr(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::IntLit(_) | HirExprKind::UIntLit(_) | HirExprKind::FloatLit(_)
        | HirExprKind::BoolLit(_) | HirExprKind::VoidLit | HirExprKind::Var(_) => true,
        HirExprKind::Unary { expr, .. } | HirExprKind::Cast { expr, .. }
        | HirExprKind::FieldGet { base: expr, .. } => is_pure_expr(expr),
        HirExprKind::Intrinsic { args, .. } => args.iter().all(is_pure_expr),
        HirExprKind::Binary { op, lhs, rhs } => {
            !matches!(op, BinOp::Div | BinOp::Rem) && is_pure_expr(lhs) && is_pure_expr(rhs)
        }
        HirExprKind::IfExpr { cond, then_expr, else_expr } => {
            is_pure_expr(cond) && is_pure_expr(then_expr) && is_pure_expr(else_expr)
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConstVal {
    Int(i64, PrimType),
    UInt(u64, PrimType),
    Bool(bool),
}

impl ConstVal {
    fn from_expr(e: &HirExpr) -> Option<Self> {
        match (&e.kind, &e.ty) {
            (HirExprKind::IntLit(v), HirType::Prim(p)) if p.is_int() => Some(Self::Int(trunc_signed(*v, *p), *p)),
            (HirExprKind::UIntLit(v), HirType::Prim(p)) if p.is_int() => Some(Self::UInt(trunc_unsigned(*v, *p), *p)),
            (HirExprKind::BoolLit(b), _) => Some(Self::Bool(*b)),
            _ => None,
        }
    }

    fn as_u64_bits(self) -> Option<u64> {
        match self {
            Self::Int(v, p) => Some(trunc_unsigned(v as u64, p)),
            Self::UInt(v, p) => Some(trunc_unsigned(v, p)),
            Self::Bool(_) => None,
        }
    }

    fn is_zero(self) -> bool { matches!(self.as_u64_bits(), Some(0)) }
    fn is_one(self) -> bool { matches!(self.as_u64_bits(), Some(1)) }

    fn to_expr(self, span: Span) -> HirExpr {
        match self {
            Self::Int(v, p) => HirExpr::new(HirExprKind::IntLit(trunc_signed(v, p)), HirType::Prim(p), span),
            Self::UInt(v, p) => HirExpr::new(HirExprKind::UIntLit(trunc_unsigned(v, p)), HirType::Prim(p), span),
            Self::Bool(b) => HirExpr::new(HirExprKind::BoolLit(b), HirType::Prim(PrimType::Bool), span),
        }
    }
}

fn trunc_signed(v: i64, p: PrimType) -> i64 {
    match p {
        PrimType::I32 => (v as i32) as i64,
        PrimType::U32 => (v as u32) as i64,
        PrimType::U8 => (v as u8) as i64,
        _ => v,
    }
}

fn trunc_unsigned(v: u64, p: PrimType) -> u64 {
    match p {
        PrimType::I32 | PrimType::U32 => (v as u32) as u64,
        PrimType::U8 => (v as u8) as u64,
        _ => v,
    }
}

fn prim_lit(bits: u64, p: PrimType, span: Span) -> HirExpr {
    match p {
        PrimType::I32 => HirExpr::new(HirExprKind::IntLit((bits as i32) as i64), HirType::Prim(p), span),
        PrimType::I64 => HirExpr::new(HirExprKind::IntLit(bits as i64), HirType::Prim(p), span),
        PrimType::U32 => HirExpr::new(HirExprKind::UIntLit((bits as u32) as u64), HirType::Prim(p), span),
        PrimType::U64 => HirExpr::new(HirExprKind::UIntLit(bits), HirType::Prim(p), span),
        PrimType::U8 => HirExpr::new(HirExprKind::UIntLit((bits as u8) as u64), HirType::Prim(p), span),
        _ => HirExpr::new(HirExprKind::IntLit(bits as i64), HirType::Prim(p), span),
    }
}

fn eval_const_unary(op: UnaryOp, cv: ConstVal, ty: &HirType, span: Span) -> Option<HirExpr> {
    match (op, cv, ty) {
        (UnaryOp::Not, ConstVal::Bool(b), _) => Some(ConstVal::Bool(!b).to_expr(span)),
        (UnaryOp::Neg, c, HirType::Prim(PrimType::I32)) => {
            let v = (c.as_u64_bits()? as i32).wrapping_neg();
            Some(HirExpr::new(HirExprKind::IntLit(v as i64), HirType::Prim(PrimType::I32), span))
        }
        (UnaryOp::Neg, c, HirType::Prim(PrimType::I64)) => {
            let v = (c.as_u64_bits()? as i64).wrapping_neg();
            Some(HirExpr::new(HirExprKind::IntLit(v), HirType::Prim(PrimType::I64), span))
        }
        (UnaryOp::BitNot, c, HirType::Prim(p)) if p.is_int() => {
            let bits = !c.as_u64_bits()?;
            Some(prim_lit(bits, *p, span))
        }
        _ => None,
    }
}

fn eval_const_binary(op: BinOp, lc: ConstVal, rc: ConstVal, operand_ty: PrimType, span: Span) -> Option<HirExpr> {
    if let (ConstVal::Bool(a), ConstVal::Bool(b)) = (lc, rc) {
        let r = match op {
            BinOp::And => a && b, BinOp::Or => a || b, BinOp::Eq => a == b, BinOp::Ne => a != b,
            _ => return None,
        };
        return Some(ConstVal::Bool(r).to_expr(span));
    }
    let (lb, rb) = (lc.as_u64_bits()?, rc.as_u64_bits()?);
    macro_rules! eval_int {
        ($t:ty, $a:expr, $b:expr, $p:expr) => {{
            let (a, b): ($t, $t) = ($a, $b);
            match op {
                BinOp::Add => Some(prim_lit(a.wrapping_add(b) as u64, $p, span)),
                BinOp::Sub => Some(prim_lit(a.wrapping_sub(b) as u64, $p, span)),
                BinOp::Mul => Some(prim_lit(a.wrapping_mul(b) as u64, $p, span)),
                BinOp::Div => if b == 0 { None } else { Some(prim_lit(a.wrapping_div(b) as u64, $p, span)) },
                BinOp::Rem => if b == 0 { None } else { Some(prim_lit(a.wrapping_rem(b) as u64, $p, span)) },
                BinOp::BitAnd => Some(prim_lit((a & b) as u64, $p, span)),
                BinOp::BitOr => Some(prim_lit((a | b) as u64, $p, span)),
                BinOp::BitXor => Some(prim_lit((a ^ b) as u64, $p, span)),
                BinOp::Shl => Some(prim_lit(a.wrapping_shl(b as u32) as u64, $p, span)),
                BinOp::Shr => Some(prim_lit(a.wrapping_shr(b as u32) as u64, $p, span)),
                BinOp::Eq => Some(ConstVal::Bool(a == b).to_expr(span)),
                BinOp::Ne => Some(ConstVal::Bool(a != b).to_expr(span)),
                BinOp::Lt => Some(ConstVal::Bool(a < b).to_expr(span)),
                BinOp::Le => Some(ConstVal::Bool(a <= b).to_expr(span)),
                BinOp::Gt => Some(ConstVal::Bool(a > b).to_expr(span)),
                BinOp::Ge => Some(ConstVal::Bool(a >= b).to_expr(span)),
                _ => None,
            }
        }};
    }
    match operand_ty {
        PrimType::I32 => eval_int!(i32, lb as i32, rb as i32, PrimType::I32),
        PrimType::U32 => eval_int!(u32, lb as u32, rb as u32, PrimType::U32),
        PrimType::I64 => eval_int!(i64, lb as i64, rb as i64, PrimType::I64),
        PrimType::U64 => eval_int!(u64, lb, rb, PrimType::U64),
        PrimType::U8 => eval_int!(u8, lb as u8, rb as u8, PrimType::U8),
        _ => None,
    }
}

fn pow2_exp(v: u64, p: PrimType) -> Option<u32> {
    let max_shift = match p { PrimType::U8 => 7, PrimType::I32 | PrimType::U32 => 31, PrimType::I64 | PrimType::U64 => 63, _ => return None };
    if v >= 2 && v.is_power_of_two() {
        let k = v.trailing_zeros();
        if k <= max_shift { return Some(k); }
    }
    None
}

fn opt_stmts(
    stmts: &[HirStmt],
    env: &mut HashMap<String, ConstVal>,
    cf: &mut OptPassTrace,
    alg: &mut OptPassTrace,
    sr: &mut OptPassTrace,
    dce: &mut OptPassTrace,
) -> Vec<HirStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for (idx, stmt) in stmts.iter().enumerate() {
        match stmt {
            HirStmt::Let { name, is_mut, ty, value, span } => {
                let v = opt_expr(value, env, cf, alg, sr, dce);
                if !is_mut {
                    if let Some(cv) = ConstVal::from_expr(&v) { env.insert(name.clone(), cv); }
                    else { env.remove(name); }
                } else { env.remove(name); }
                out.push(HirStmt::Let { name: name.clone(), is_mut: *is_mut, ty: ty.clone(), value: v, span: *span });
            }
            HirStmt::Assign { name, value, span } => {
                let v = opt_expr(value, env, cf, alg, sr, dce);
                env.remove(name);
                out.push(HirStmt::Assign { name: name.clone(), value: v, span: *span });
            }
            HirStmt::FieldSet { var, path, value, span } => {
                let v = opt_expr(value, env, cf, alg, sr, dce);
                out.push(HirStmt::FieldSet { var: var.clone(), path: path.clone(), value: v, span: *span });
            }
            HirStmt::IndexSet { target, target_ty, index, value, span } => {
                let i = opt_expr(index, env, cf, alg, sr, dce);
                let v = opt_expr(value, env, cf, alg, sr, dce);
                out.push(HirStmt::IndexSet { target: target.clone(), target_ty: target_ty.clone(), index: i, value: v, span: *span });
            }
            HirStmt::TableColSet { table, struct_name, col_path, col_index, index, value, span } => {
                let i = opt_expr(index, env, cf, alg, sr, dce);
                let v = opt_expr(value, env, cf, alg, sr, dce);
                out.push(HirStmt::TableColSet {
                    table: table.clone(), struct_name: struct_name.clone(), col_path: col_path.clone(),
                    col_index: *col_index, index: i, value: v, span: *span,
                });
            }
            HirStmt::TableRowSet { table, struct_name, index, value, span } => {
                let i = opt_expr(index, env, cf, alg, sr, dce);
                let v = opt_expr(value, env, cf, alg, sr, dce);
                out.push(HirStmt::TableRowSet { table: table.clone(), struct_name: struct_name.clone(), index: i, value: v, span: *span });
            }
            HirStmt::If { cond, then_body, else_body, span } => {
                let c = opt_expr(cond, env, cf, alg, sr, dce);
                if let HirExprKind::BoolLit(b) = c.kind {
                    dce.rewrites += 1;
                    dce.details.push(format!("eliminated dead `{}` branch at {}:{}", if b { "else" } else { "then" }, span.line, span.col));
                    let chosen = if b { then_body } else { else_body };
                    let mut branch_env = env.clone();
                    let opt_chosen = opt_stmts(chosen, &mut branch_env, cf, alg, sr, dce);
                    let ends_ret = matches!(opt_chosen.last(), Some(HirStmt::Return { .. }));
                    out.extend(opt_chosen);
                    env.clear();
                    if ends_ret && idx + 1 < stmts.len() {
                        dce.rewrites += 1;
                        dce.details.push(format!("removed {} unreachable stmt(s) after dead-branch return", stmts.len() - idx - 1));
                        break;
                    }
                    continue;
                }
                let mut t_env = env.clone();
                let mut e_env = env.clone();
                let tb = opt_stmts(then_body, &mut t_env, cf, alg, sr, dce);
                let eb = opt_stmts(else_body, &mut e_env, cf, alg, sr, dce);
                env.clear();
                out.push(HirStmt::If { cond: c, then_body: tb, else_body: eb, span: *span });
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, span } => {
                let s = opt_expr(start, env, cf, alg, sr, dce);
                let e = opt_expr(end, env, cf, alg, sr, dce);
                if let (Some(sc), Some(ec)) = (ConstVal::from_expr(&s), ConstVal::from_expr(&e)) {
                    let empty = match var_ty {
                        PrimType::I32 | PrimType::I64 => {
                            let (a, b) = (sc.as_u64_bits().unwrap() as i64, ec.as_u64_bits().unwrap() as i64);
                            if *inclusive { a > b } else { a >= b }
                        }
                        _ => {
                            let (a, b) = (sc.as_u64_bits().unwrap(), ec.as_u64_bits().unwrap());
                            if *inclusive { a > b } else { a >= b }
                        }
                    };
                    if empty {
                        dce.rewrites += 1;
                        dce.details.push(format!("eliminated zero-trip loop at {}:{}", span.line, span.col));
                        continue;
                    }
                }
                let mut b_env = HashMap::new();
                let nb = opt_stmts(body, &mut b_env, cf, alg, sr, dce);
                env.clear();
                out.push(HirStmt::ForRange { var: var.clone(), var_ty: *var_ty, start: s, end: e, inclusive: *inclusive, body: nb, span: *span });
            }
            HirStmt::While { cond, body, span } => {
                let mut empty_env = HashMap::new();
                let c = opt_expr(cond, &mut empty_env, cf, alg, sr, dce);
                if matches!(c.kind, HirExprKind::BoolLit(false)) {
                    dce.rewrites += 1;
                    dce.details.push(format!("eliminated dead `while false` at {}:{}", span.line, span.col));
                    continue;
                }
                let mut b_env = HashMap::new();
                let nb = opt_stmts(body, &mut b_env, cf, alg, sr, dce);
                env.clear();
                out.push(HirStmt::While { cond: c, body: nb, span: *span });
            }
            HirStmt::Match { scrutinee, arms, span } => {
                let sc = opt_expr(scrutinee, env, cf, alg, sr, dce);
                let mut new_arms = Vec::with_capacity(arms.len());
                for a in arms {
                    let mut a_env = HashMap::new();
                    let nb = opt_stmts(&a.body, &mut a_env, cf, alg, sr, dce);
                    let nv = a.value.as_ref().map(|ve| opt_expr(ve, &mut a_env, cf, alg, sr, dce));
                    new_arms.push(vuro_v15_unified::HirMatchArm { pattern: a.pattern.clone(), body: nb, value: nv, span: a.span });
                }
                env.clear();
                out.push(HirStmt::Match { scrutinee: sc, arms: new_arms, span: *span });
            }
            HirStmt::Return { value, span } => {
                let v = value.as_ref().map(|e| opt_expr(e, env, cf, alg, sr, dce));
                out.push(HirStmt::Return { value: v, span: *span });
                if idx + 1 < stmts.len() {
                    dce.rewrites += 1;
                    dce.details.push(format!("removed {} unreachable stmt(s) after return at {}:{}", stmts.len() - idx - 1, span.line, span.col));
                    break;
                }
            }
            HirStmt::Lease { targets, body, span } => {
                let nb = opt_stmts(body, env, cf, alg, sr, dce);
                out.push(HirStmt::Lease { targets: targets.clone(), body: nb, span: *span });
            }
            HirStmt::Pre { cond, span } => {
                let c = opt_expr(cond, env, cf, alg, sr, dce);
                out.push(HirStmt::Pre { cond: c, span: *span });
            }
            HirStmt::AwaitSlot { expr, span } => {
                let e = expr.as_ref().map(|x| opt_expr(x, env, cf, alg, sr, dce));
                out.push(HirStmt::AwaitSlot { expr: e, span: *span });
            }
            HirStmt::ExprStmt { expr, span } => {
                let e = opt_expr(expr, env, cf, alg, sr, dce);
                out.push(HirStmt::ExprStmt { expr: e, span: *span });
            }
        }
    }
    out
}

fn opt_expr(
    expr: &HirExpr,
    env: &HashMap<String, ConstVal>,
    cf: &mut OptPassTrace,
    alg: &mut OptPassTrace,
    sr: &mut OptPassTrace,
    dce: &mut OptPassTrace,
) -> HirExpr {
    let mut e = expr.clone();
    match &mut e.kind {
        HirExprKind::Var(name) => {
            if let Some(&cv) = env.get(name) {
                cf.rewrites += 1;
                cf.details.push(format!("propagated const `{name}`"));
                return cv.to_expr(e.span);
            }
            return e;
        }
        HirExprKind::Unary { op, expr: inner } => {
            let ni = opt_expr(inner, env, cf, alg, sr, dce);
            if let Some(cv) = ConstVal::from_expr(&ni) {
                if let Some(folded) = eval_const_unary(*op, cv, &e.ty, e.span) {
                    cf.rewrites += 1;
                    cf.details.push(format!("folded unary {:?} at {}:{}", op, e.span.line, e.span.col));
                    return folded;
                }
            }
            if *op == UnaryOp::Not {
                if let HirExprKind::Unary { op: UnaryOp::Not, expr: double_inner } = &ni.kind {
                    alg.rewrites += 1;
                    alg.details.push("simplified `!!b -> b`".into());
                    return (**double_inner).clone();
                }
            }
            *inner = Box::new(ni);
            return e;
        }
        HirExprKind::Binary { op, lhs, rhs } => {
            let nl = opt_expr(lhs, env, cf, alg, sr, dce);
            let nr = opt_expr(rhs, env, cf, alg, sr, dce);
            let op_val = *op;
            let op_prim = match nl.ty { HirType::Prim(p) => Some(p), _ => None };
            if let (Some(lc), Some(rc), Some(p)) = (ConstVal::from_expr(&nl), ConstVal::from_expr(&nr), op_prim) {
                if let Some(folded) = eval_const_binary(op_val, lc, rc, p, e.span) {
                    cf.rewrites += 1;
                    cf.details.push(format!("folded const {:?} at {}:{}", op_val, e.span.line, e.span.col));
                    return folded;
                }
            }
            // Algebraic simplification + strength reduction on integer / bool expressions.
            if let Some(p) = op_prim {
                let lc = ConstVal::from_expr(&nl);
                let rc = ConstVal::from_expr(&nr);
                if p.is_int() {
                    match op_val {
                        BinOp::Add if rc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("x + 0 -> x".into()); return nl;
                        }
                        BinOp::Add if lc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("0 + x -> x".into()); return nr;
                        }
                        BinOp::Sub if rc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("x - 0 -> x".into()); return nl;
                        }
                        BinOp::Sub if expr_struct_eq(&nl, &nr) && is_pure_expr(&nl) => {
                            alg.rewrites += 1; alg.details.push("x - x -> 0".into()); return prim_lit(0, p, e.span);
                        }
                        BinOp::Mul if rc.is_some_and(ConstVal::is_one) => {
                            alg.rewrites += 1; alg.details.push("x * 1 -> x".into()); return nl;
                        }
                        BinOp::Mul if lc.is_some_and(ConstVal::is_one) => {
                            alg.rewrites += 1; alg.details.push("1 * x -> x".into()); return nr;
                        }
                        BinOp::Mul if rc.is_some_and(ConstVal::is_zero) && is_pure_expr(&nl) => {
                            alg.rewrites += 1; alg.details.push("x * 0 -> 0".into()); return prim_lit(0, p, e.span);
                        }
                        BinOp::Mul if lc.is_some_and(ConstVal::is_zero) && is_pure_expr(&nr) => {
                            alg.rewrites += 1; alg.details.push("0 * x -> 0".into()); return prim_lit(0, p, e.span);
                        }
                        BinOp::Mul => {
                            if let Some(k) = rc.and_then(|c| c.as_u64_bits()).and_then(|v| pow2_exp(v, p)) {
                                sr.rewrites += 1;
                                sr.details.push(format!("strength-reduced `x * {} -> x << {}`", 1u64 << k, k));
                                return HirExpr::new(
                                    HirExprKind::Binary { op: BinOp::Shl, lhs: Box::new(nl), rhs: Box::new(prim_lit(k as u64, p, nr.span)) },
                                    e.ty, e.span,
                                );
                            }
                            if let Some(k) = lc.and_then(|c| c.as_u64_bits()).and_then(|v| pow2_exp(v, p)) {
                                sr.rewrites += 1;
                                sr.details.push(format!("strength-reduced `{} * x -> x << {}`", 1u64 << k, k));
                                return HirExpr::new(
                                    HirExprKind::Binary { op: BinOp::Shl, lhs: Box::new(nr), rhs: Box::new(prim_lit(k as u64, p, nl.span)) },
                                    e.ty, e.span,
                                );
                            }
                        }
                        BinOp::Div if matches!(p, PrimType::U32 | PrimType::U64 | PrimType::U8) => {
                            if rc.is_some_and(ConstVal::is_one) {
                                alg.rewrites += 1; alg.details.push("x / 1 -> x".into()); return nl;
                            }
                            if let Some(k) = rc.and_then(|c| c.as_u64_bits()).and_then(|v| pow2_exp(v, p)) {
                                sr.rewrites += 1;
                                sr.details.push(format!("strength-reduced unsigned `x / {} -> x >> {}`", 1u64 << k, k));
                                return HirExpr::new(
                                    HirExprKind::Binary { op: BinOp::Shr, lhs: Box::new(nl), rhs: Box::new(prim_lit(k as u64, p, nr.span)) },
                                    e.ty, e.span,
                                );
                            }
                        }
                        BinOp::Rem if matches!(p, PrimType::U32 | PrimType::U64 | PrimType::U8) => {
                            if let Some(k) = rc.and_then(|c| c.as_u64_bits()).and_then(|v| pow2_exp(v, p)) {
                                let mask = (1u64 << k) - 1;
                                sr.rewrites += 1;
                                sr.details.push(format!("strength-reduced unsigned `x % {} -> x & {}`", 1u64 << k, mask));
                                return HirExpr::new(
                                    HirExprKind::Binary { op: BinOp::BitAnd, lhs: Box::new(nl), rhs: Box::new(prim_lit(mask, p, nr.span)) },
                                    e.ty, e.span,
                                );
                            }
                        }
                        BinOp::BitAnd if (rc.is_some_and(ConstVal::is_zero) && is_pure_expr(&nl))
                            || (lc.is_some_and(ConstVal::is_zero) && is_pure_expr(&nr)) => {
                            alg.rewrites += 1; alg.details.push("x & 0 -> 0".into()); return prim_lit(0, p, e.span);
                        }
                        BinOp::BitOr if rc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("x | 0 -> x".into()); return nl;
                        }
                        BinOp::BitOr if lc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("0 | x -> x".into()); return nr;
                        }
                        BinOp::BitXor if rc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("x ^ 0 -> x".into()); return nl;
                        }
                        BinOp::BitXor if lc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("0 ^ x -> x".into()); return nr;
                        }
                        BinOp::BitXor if expr_struct_eq(&nl, &nr) && is_pure_expr(&nl) => {
                            alg.rewrites += 1; alg.details.push("x ^ x -> 0".into()); return prim_lit(0, p, e.span);
                        }
                        BinOp::Shl | BinOp::Shr if rc.is_some_and(ConstVal::is_zero) => {
                            alg.rewrites += 1; alg.details.push("x << 0 / x >> 0 -> x".into()); return nl;
                        }
                        _ => {}
                    }
                } else if p == PrimType::Bool {
                    match (op_val, lc, rc) {
                        (BinOp::And, _, Some(ConstVal::Bool(true))) => { alg.rewrites += 1; alg.details.push("b && true -> b".into()); return nl; }
                        (BinOp::And, Some(ConstVal::Bool(true)), _) => { alg.rewrites += 1; alg.details.push("true && b -> b".into()); return nr; }
                        (BinOp::Or, _, Some(ConstVal::Bool(false))) => { alg.rewrites += 1; alg.details.push("b || false -> b".into()); return nl; }
                        (BinOp::Or, Some(ConstVal::Bool(false)), _) => { alg.rewrites += 1; alg.details.push("false || b -> b".into()); return nr; }
                        _ => {}
                    }
                }
            }
            *lhs = Box::new(nl);
            *rhs = Box::new(nr);
            return e;
        }
        HirExprKind::IfExpr { cond, then_expr, else_expr } => {
            let nc = opt_expr(cond, env, cf, alg, sr, dce);
            let nt = opt_expr(then_expr, env, cf, alg, sr, dce);
            let ne = opt_expr(else_expr, env, cf, alg, sr, dce);
            if let HirExprKind::BoolLit(b) = nc.kind {
                dce.rewrites += 1;
                dce.details.push("folded dead `if` expr".into());
                return if b { nt } else { ne };
            }
            if expr_struct_eq(&nt, &ne) && is_pure_expr(&nc) {
                alg.rewrites += 1;
                alg.details.push("simplified `if c { x } else { x } -> x`".into());
                return nt;
            }
            *cond = Box::new(nc); *then_expr = Box::new(nt); *else_expr = Box::new(ne);
            return e;
        }
        HirExprKind::BlockExpr { stmts, tail } => {
            let mut b_env = env.clone();
            *stmts = opt_stmts(stmts, &mut b_env, cf, alg, sr, dce);
            if let Some(t) = tail { **t = opt_expr(t, &b_env, cf, alg, sr, dce); }
            return e;
        }
        _ => {}
    }
    e.for_each_child_mut(&mut |child| {
        *child = opt_expr(child, env, cf, alg, sr, dce);
    });
    e
}

fn audit_static_elision(
    f: &HirFn,
    proof: &ProofIndex,
    trace: &mut OptPassTrace,
    elided_bounds: &mut Vec<(String, u32, u32)>,
    elided_div: &mut Vec<(String, u32, u32)>,
) {
    fn walk_stmts(
        fn_name: &str, stmts: &[HirStmt], proof: &ProofIndex,
        trace: &mut OptPassTrace, eb: &mut Vec<(String, u32, u32)>, ed: &mut Vec<(String, u32, u32)>,
    ) {
        for s in stmts {
            match s {
                HirStmt::IndexSet { index, value, span, .. }
                | HirStmt::TableColSet { index, value, span, .. }
                | HirStmt::TableRowSet { index, value, span, .. } => {
                    if proof.can_elide_bounds(fn_name, *span) {
                        trace.rewrites += 1;
                        trace.details.push(format!("elided StaticProven bounds check at {}:{}", span.line, span.col));
                        eb.push((fn_name.into(), span.line, span.col));
                    }
                    walk_expr(fn_name, index, proof, trace, eb, ed);
                    walk_expr(fn_name, value, proof, trace, eb, ed);
                }
                HirStmt::Let { value, .. } | HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
                | HirStmt::Pre { cond: value, .. } | HirStmt::ExprStmt { expr: value, .. }
                | HirStmt::Return { value: Some(value), .. } | HirStmt::AwaitSlot { expr: Some(value), .. } => {
                    walk_expr(fn_name, value, proof, trace, eb, ed);
                }
                HirStmt::If { cond, then_body, else_body, .. } => {
                    walk_expr(fn_name, cond, proof, trace, eb, ed);
                    walk_stmts(fn_name, then_body, proof, trace, eb, ed);
                    walk_stmts(fn_name, else_body, proof, trace, eb, ed);
                }
                HirStmt::ForRange { start, end, body, .. } => {
                    walk_expr(fn_name, start, proof, trace, eb, ed);
                    walk_expr(fn_name, end, proof, trace, eb, ed);
                    walk_stmts(fn_name, body, proof, trace, eb, ed);
                }
                HirStmt::While { cond, body, .. } => {
                    walk_expr(fn_name, cond, proof, trace, eb, ed);
                    walk_stmts(fn_name, body, proof, trace, eb, ed);
                }
                HirStmt::Lease { body, .. } => walk_stmts(fn_name, body, proof, trace, eb, ed),
                HirStmt::Match { scrutinee, arms, .. } => {
                    walk_expr(fn_name, scrutinee, proof, trace, eb, ed);
                    for a in arms {
                        walk_stmts(fn_name, &a.body, proof, trace, eb, ed);
                        if let Some(v) = &a.value { walk_expr(fn_name, v, proof, trace, eb, ed); }
                    }
                }
                HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
            }
        }
    }

    fn walk_expr(
        fn_name: &str, expr: &HirExpr, proof: &ProofIndex,
        trace: &mut OptPassTrace, eb: &mut Vec<(String, u32, u32)>, ed: &mut Vec<(String, u32, u32)>,
    ) {
        match &expr.kind {
            HirExprKind::TableColGet { .. } | HirExprKind::TableRowGet { .. }
            | HirExprKind::SliceGet { .. } | HirExprKind::BufferGet { .. } => {
                if proof.can_elide_bounds(fn_name, expr.span) {
                    trace.rewrites += 1;
                    trace.details.push(format!("elided StaticProven read bounds check at {}:{}", expr.span.line, expr.span.col));
                    eb.push((fn_name.into(), expr.span.line, expr.span.col));
                }
            }
            HirExprKind::Binary { op: BinOp::Div | BinOp::Rem, .. } => {
                if proof.can_elide_div(fn_name, expr.span) {
                    trace.rewrites += 1;
                    trace.details.push(format!("elided StaticProven div-by-zero check at {}:{}", expr.span.line, expr.span.col));
                    ed.push((fn_name.into(), expr.span.line, expr.span.col));
                }
            }
            HirExprKind::BlockExpr { stmts, .. } => walk_stmts(fn_name, stmts, proof, trace, eb, ed),
            HirExprKind::MatchExpr { arms, .. } => {
                for a in arms { walk_stmts(fn_name, &a.body, proof, trace, eb, ed); }
            }
            _ => {}
        }
        expr.for_each_child(&mut |c| walk_expr(fn_name, c, proof, trace, eb, ed));
    }

    walk_stmts(&f.name, &f.body, proof, trace, elided_bounds, elided_div);
}
