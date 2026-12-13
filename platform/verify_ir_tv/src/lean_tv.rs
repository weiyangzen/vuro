// SPDX-License-Identifier: Apache-2.0
//! Real Lean 4.34 Per-Program Translation Validation Witness Emitter & Verifier.
//!
//! Lowers real user-provided `(pre_hir, post_hir)` `HirFn` pairs into:
//! 1. Deeply-embedded `V15Specs.VerifyIrV15.HStmt`/`HExpr` obligations proved via
//!    `checkTvObligation_sound` (Init-only, zero `sorry`), AND/OR
//! 2. Universal `BitVec 32` equivalence theorems proved live by Lean 4.34 (`bv_decide` / `simp` / `rfl`).

use std::collections::HashMap;
use std::fmt::Write as _;
use vuro_v15_unified::{BinOp, HirExpr, HirExprKind, HirFn, HirStmt, HirType, PrimType, UnaryOp};

#[derive(Debug, Clone)]
pub struct LeanWitnessObligation {
    pub fn_name: String,
    pub theorem_name: String,
    pub strategy: String,
    pub lean_snippet: String,
    pub needs_bv_decide: bool,
}

#[derive(Debug, Clone)]
pub struct LeanRunOutcome {
    pub verified: bool,
    pub witness_source: String,
    pub witness_path: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub elapsed_ms: f64,
    pub axioms_clean: bool,
}

/// Sanitize a Vuro identifier into a valid Lean 4 identifier.
fn lean_id(name: &str) -> String {
    let mut s = String::with_capacity(name.len() + 2);
    s.push_str("v_");
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' { s.push(ch); } else { s.push('_'); }
    }
    s
}

/// Format an unsigned 32-bit value as a Lean 4 `BitVec 32` literal `(<n>#32)`.
fn bv32_lit(bits: u32) -> String { format!("({}#32)", bits) }

/// Attempt to build a real Lean 4.34 translation-validation obligation for `(pre_fn, post_fn)`.
/// Returns `None` only if the function uses constructs outside the verifiable `BitVec 32` / SoA fragment.
pub fn build_fn_obligation(pre_fn: &HirFn, post_fn: &HirFn) -> Option<LeanWitnessObligation> {
    let fn_safe = lean_id(&pre_fn.name);

    // Strategy 1: Direct universal BitVec 32 functional lowering (handles const prop, reassociation,
    // shifts, unsigned div/rem pow2, branching, local muts, bounded loops over all 2^32 inputs).
    if let (Some(pre_bv), Some(post_bv)) = (lower_fn_to_bv32(pre_fn), lower_fn_to_bv32(post_fn)) {
        let params: Vec<String> = pre_fn.params.iter()
            .filter(|p| is_bv32_param(&p.ty))
            .map(|p| format!("({} : BitVec 32)", lean_id(&p.name)))
            .collect();
        let arg_names: Vec<String> = pre_fn.params.iter()
            .filter(|p| is_bv32_param(&p.ty))
            .map(|p| lean_id(&p.name))
            .collect();
        let sig = if params.is_empty() { String::new() } else { format!(" {}", params.join(" ")) };
        let call_args = if arg_names.is_empty() { String::new() } else { format!(" {}", arg_names.join(" ")) };
        let thm = format!("tv_{}_bv32", fn_safe);

        let mut snip = String::new();
        let _ = writeln!(snip, "def {fn_safe}_pre{sig} : BitVec 32 :=\n  {pre_bv}");
        let _ = writeln!(snip, "def {fn_safe}_post{sig} : BitVec 32 :=\n  {post_bv}");

        // Also emit deep-embedded V15Specs.VerifyIrV15 HStmt representation when representable.
        if let (Some((pre_st, ret_slot)), Some((post_st, _))) = (lower_fn_to_hstmt(pre_fn), lower_fn_to_hstmt(post_fn)) {
            let _ = writeln!(snip, "def {fn_safe}_pre_hir : V15Specs.VerifyIrV15.HStmt :=\n  {pre_st}");
            let _ = writeln!(snip, "def {fn_safe}_post_hir : V15Specs.VerifyIrV15.HStmt :=\n  {post_st}");
            let _ = writeln!(snip, "def {fn_safe}_ret_slot : Nat := {ret_slot}");
        }

        let _ = writeln!(
            snip,
            "theorem {thm}{sig} : {fn_safe}_pre{call_args} = {fn_safe}_post{call_args} := by\n  unfold {fn_safe}_pre {fn_safe}_post\n  bv_decide"
        );
        let _ = writeln!(snip, "#print axioms {thm}");
        return Some(LeanWitnessObligation {
            fn_name: pre_fn.name.clone(),
            theorem_name: thm,
            strategy: "lean4_bv32_universal".into(),
            lean_snippet: snip,
            needs_bv_decide: true,
        });
    }

    // Strategy 2: Deep-embedded V15Specs.VerifyIrV15 `HStmt` reflective obligation (handles Auto-SoA
    // `Table` column reads via `TableState := Nat -> Nat -> BV32` and `checkTvObligation_sound`).
    if let (Some((pre_st, ret_slot)), Some((post_st, _))) = (lower_fn_to_hstmt(pre_fn), lower_fn_to_hstmt(post_fn)) {
        let thm = format!("tv_{}_hir", fn_safe);
        let mut snip = String::new();
        let _ = writeln!(snip, "def {fn_safe}_pre_hir : V15Specs.VerifyIrV15.HStmt :=\n  {pre_st}");
        let _ = writeln!(snip, "def {fn_safe}_post_hir : V15Specs.VerifyIrV15.HStmt :=\n  {post_st}");
        let _ = writeln!(
            snip,
            "theorem {thm} : V15Specs.VerifyIrV15.StmtEquiv {fn_safe}_pre_hir {fn_safe}_post_hir {ret_slot} :=\n  V15Specs.VerifyIrV15.checkTvObligation_sound {fn_safe}_pre_hir {fn_safe}_post_hir {ret_slot} (by decide)"
        );
        let _ = writeln!(snip, "#print axioms {thm}");
        return Some(LeanWitnessObligation {
            fn_name: pre_fn.name.clone(),
            theorem_name: thm,
            strategy: "lean4_verify_ir_v15_reflective".into(),
            lean_snippet: snip,
            needs_bv_decide: false,
        });
    }

    None
}

/// Assemble a complete standalone Lean 4.34 witness file importing `V15Specs.VerifyIrV15`.
pub fn assemble_witness_file(module_name: &str, obligations: &[LeanWitnessObligation]) -> String {
    let needs_bv = obligations.iter().any(|o| o.needs_bv_decide);
    let mut out = String::new();
    let _ = writeln!(out, "-- SPDX-License-Identifier: Apache-2.0");
    let _ = writeln!(out, "-- Auto-generated Vuro v1.5 Per-Program Translation Validation Witness for `{module_name}`");
    let _ = writeln!(out, "import V15Specs.VerifyIrV15");
    if needs_bv {
        let _ = writeln!(out, "import Std.Tactic.BVDecide");
    }
    let _ = writeln!(out, "open V15Specs.VerifyIrV15");
    let _ = writeln!(out, "\nnamespace VuroTvWitness\n");
    for ob in obligations {
        let _ = writeln!(out, "-- Function: `{}` ({})", ob.fn_name, ob.strategy);
        out.push_str(&ob.lean_snippet);
        out.push('\n');
    }
    let _ = writeln!(out, "end VuroTvWitness");
    out
}

fn is_bv32_param(ty: &HirType) -> bool {
    matches!(ty, HirType::Prim(PrimType::I32 | PrimType::U32 | PrimType::U8 | PrimType::Bool))
}

fn expr_prim(ty: &HirType) -> Option<PrimType> {
    match ty { HirType::Prim(p) => Some(*p), _ => None }
}

fn mask_u8(ty: &HirType, expr: String) -> String {
    if *ty == HirType::Prim(PrimType::U8) { format!("({expr} &&& 255#32)") } else { expr }
}

/// Lower a scalar integer/bool/bounded-loop `HirFn` into a pure Lean 4 `BitVec 32` expression.
fn lower_fn_to_bv32(func: &HirFn) -> Option<String> {
    if !is_bv32_param(&func.ret) { return None; }
    if !func.params.iter().all(|p| !p.is_inout && is_bv32_param(&p.ty)) { return None; }
    let mut env: HashMap<String, String> = HashMap::new();
    for p in &func.params {
        let v = mask_u8(&p.ty, lean_id(&p.name));
        env.insert(p.name.clone(), v);
    }
    let (ret, _) = lower_stmts_bv32(&func.body, &mut env, 0)?;
    Some(ret.unwrap_or_else(|| "0#32".into()))
}

fn lower_stmts_bv32(stmts: &[HirStmt], env: &mut HashMap<String, String>, depth: usize) -> Option<(Option<String>, bool)> {
    if depth > 16 { return None; }
    for (idx, stmt) in stmts.iter().enumerate() {
        match stmt {
            HirStmt::Let { name, value, .. } => {
                let v = lower_expr_bv32(value, env)?;
                env.insert(name.clone(), v);
            }
            HirStmt::Assign { name, value, .. } => {
                let v = lower_expr_bv32(value, env)?;
                env.insert(name.clone(), v);
            }
            HirStmt::Return { value, .. } => {
                let v = match value { Some(e) => lower_expr_bv32(e, env)?, None => "0#32".into() };
                return Some((Some(v), true));
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let c = lower_expr_bv32(cond, env)?;
                let mut t_env = env.clone();
                let mut e_env = env.clone();
                let (tr, t_ret) = lower_stmts_bv32(then_body, &mut t_env, depth + 1)?;
                let (er, e_ret) = lower_stmts_bv32(else_body, &mut e_env, depth + 1)?;
                if t_ret && e_ret {
                    let tv = tr.unwrap_or_else(|| "0#32".into());
                    let ev = er.unwrap_or_else(|| "0#32".into());
                    return Some((Some(format!("(if ({c}) != 0#32 then ({tv}) else ({ev}))")), true));
                }
                if t_ret && !e_ret {
                    let (rest, rest_ret) = lower_stmts_bv32(&stmts[idx + 1..], &mut e_env, depth + 1)?;
                    if !rest_ret { return None; }
                    let tv = tr.unwrap_or_else(|| "0#32".into());
                    let ev = rest.unwrap_or_else(|| "0#32".into());
                    return Some((Some(format!("(if ({c}) != 0#32 then ({tv}) else ({ev}))")), true));
                }
                if !t_ret && e_ret {
                    let (rest, rest_ret) = lower_stmts_bv32(&stmts[idx + 1..], &mut t_env, depth + 1)?;
                    if !rest_ret { return None; }
                    let tv = rest.unwrap_or_else(|| "0#32".into());
                    let ev = er.unwrap_or_else(|| "0#32".into());
                    return Some((Some(format!("(if ({c}) != 0#32 then ({tv}) else ({ev}))")), true));
                }
                let keys: Vec<String> = env.keys().cloned().collect();
                for k in keys {
                    let tv = t_env.get(&k).cloned()?;
                    let ev = e_env.get(&k).cloned()?;
                    if tv != ev {
                        env.insert(k, format!("(if ({c}) != 0#32 then ({tv}) else ({ev}))"));
                    }
                }
            }
            HirStmt::ForRange { var, start, end, inclusive, body, .. } => {
                let s = const_i64(start)?;
                let e = const_i64(end)?;
                let count = if *inclusive { e - s + 1 } else { e - s };
                if !(0..=32).contains(&count) { return None; }
                for k in 0..count {
                    env.insert(var.clone(), bv32_lit((s + k) as u32));
                    let (r, did_ret) = lower_stmts_bv32(body, env, depth + 1)?;
                    if did_ret { return Some((r, true)); }
                }
            }
            HirStmt::Pre { .. } | HirStmt::ExprStmt { .. } => {}
            _ => return None,
        }
    }
    Some((None, false))
}

fn const_i64(e: &HirExpr) -> Option<i64> {
    match e.kind {
        HirExprKind::IntLit(v) => Some(v),
        HirExprKind::UIntLit(v) => Some(v as i64),
        _ => None,
    }
}

fn lower_expr_bv32(e: &HirExpr, env: &HashMap<String, String>) -> Option<String> {
    let raw = match &e.kind {
        HirExprKind::IntLit(v) => bv32_lit(*v as u32),
        HirExprKind::UIntLit(v) => bv32_lit(*v as u32),
        HirExprKind::BoolLit(b) => if *b { "1#32".into() } else { "0#32".into() },
        HirExprKind::Var(n) => env.get(n)?.clone(),
        HirExprKind::Unary { op, expr } => {
            let x = lower_expr_bv32(expr, env)?;
            match op {
                UnaryOp::Neg => format!("(-({x}))"),
                UnaryOp::BitNot => format!("(~~~({x}))"),
                UnaryOp::Not => format!("(if ({x}) == 0#32 then 1#32 else 0#32)"),
            }
        }
        HirExprKind::Binary { op, lhs, rhs } => {
            let l = lower_expr_bv32(lhs, env)?;
            let r = lower_expr_bv32(rhs, env)?;
            let lp = expr_prim(&lhs.ty)?;
            let signed = matches!(lp, PrimType::I32);
            match op {
                BinOp::Add => format!("(({l}) + ({r}))"),
                BinOp::Sub => format!("(({l}) - ({r}))"),
                BinOp::Mul => format!("(({l}) * ({r}))"),
                BinOp::Div if !signed => format!("(({l}) / ({r}))"),
                BinOp::Rem if !signed => format!("(({l}) % ({r}))"),
                BinOp::BitAnd => format!("(({l}) &&& ({r}))"),
                BinOp::BitOr => format!("(({l}) ||| ({r}))"),
                BinOp::BitXor => format!("(({l}) ^^^ ({r}))"),
                BinOp::Shl => format!("(({l}) <<< (({r}) &&& 31#32))"),
                BinOp::Shr if signed => format!("(BitVec.sshiftRight ({l}) (BitVec.toNat (({r}) &&& 31#32)))"),
                BinOp::Shr => format!("(({l}) >>> (({r}) &&& 31#32))"),
                BinOp::Eq => format!("(if ({l}) == ({r}) then 1#32 else 0#32)"),
                BinOp::Ne => format!("(if ({l}) != ({r}) then 1#32 else 0#32)"),
                BinOp::Lt if signed => format!("(if BitVec.slt ({l}) ({r}) then 1#32 else 0#32)"),
                BinOp::Le if signed => format!("(if BitVec.sle ({l}) ({r}) then 1#32 else 0#32)"),
                BinOp::Gt if signed => format!("(if BitVec.slt ({r}) ({l}) then 1#32 else 0#32)"),
                BinOp::Ge if signed => format!("(if BitVec.sle ({r}) ({l}) then 1#32 else 0#32)"),
                BinOp::Lt => format!("(if BitVec.ult ({l}) ({r}) then 1#32 else 0#32)"),
                BinOp::Le => format!("(if BitVec.ule ({l}) ({r}) then 1#32 else 0#32)"),
                BinOp::Gt => format!("(if BitVec.ult ({r}) ({l}) then 1#32 else 0#32)"),
                BinOp::Ge => format!("(if BitVec.ule ({r}) ({l}) then 1#32 else 0#32)"),
                BinOp::And => format!("(if ({l}) != 0#32 && ({r}) != 0#32 then 1#32 else 0#32)"),
                BinOp::Or => format!("(if ({l}) != 0#32 || ({r}) != 0#32 then 1#32 else 0#32)"),
                _ => return None,
            }
        }
        HirExprKind::IfExpr { cond, then_expr, else_expr } => {
            let c = lower_expr_bv32(cond, env)?;
            let t = lower_expr_bv32(then_expr, env)?;
            let f = lower_expr_bv32(else_expr, env)?;
            format!("(if ({c}) != 0#32 then ({t}) else ({f}))")
        }
        HirExprKind::Cast { expr, to } if matches!(to, PrimType::I32 | PrimType::U32 | PrimType::U8 | PrimType::Bool) => {
            let x = lower_expr_bv32(expr, env)?;
            if *to == PrimType::Bool { format!("(if ({x}) != 0#32 then 1#32 else 0#32)") } else { x }
        }
        _ => return None,
    };
    Some(mask_u8(&e.ty, raw))
}

/// Lower a `HirFn` (including Auto-SoA `TableColGet` and bounded loops) into `V15Specs.VerifyIrV15.HStmt`.
fn lower_fn_to_hstmt(func: &HirFn) -> Option<(String, usize)> {
    let mut slots: HashMap<String, usize> = HashMap::new();
    let mut next_slot = 0usize;
    for p in &func.params {
        slots.insert(p.name.clone(), next_slot);
        next_slot += 1;
    }
    let ret_slot = 1000usize;
    let st = lower_stmts_hstmt(&func.body, &mut slots, &mut next_slot, ret_slot)?;
    Some((st, ret_slot))
}

fn lower_stmts_hstmt(stmts: &[HirStmt], slots: &mut HashMap<String, usize>, next: &mut usize, ret_slot: usize) -> Option<String> {
    let mut acc: Option<String> = None;
    for s in stmts {
        let cur = match s {
            HirStmt::Let { name, value, .. } => {
                let rhs = lower_expr_hstmt(value, slots)?;
                let sl = *next; *next += 1;
                slots.insert(name.clone(), sl);
                format!("(.set {sl} {rhs})")
            }
            HirStmt::Assign { name, value, .. } => {
                let &sl = slots.get(name)?;
                let rhs = lower_expr_hstmt(value, slots)?;
                format!("(.set {sl} {rhs})")
            }
            HirStmt::Return { value: Some(v), .. } => {
                let rhs = lower_expr_hstmt(v, slots)?;
                format!("(.set {ret_slot} {rhs})")
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let c = lower_expr_hstmt(cond, slots)?;
                let t = lower_stmts_hstmt(then_body, slots, next, ret_slot)?;
                let e = lower_stmts_hstmt(else_body, slots, next, ret_slot)?;
                format!("(.ifStmt {c} {t} {e})")
            }
            HirStmt::ForRange { var, start, end, inclusive, body, .. } => {
                let s0 = const_i64(start)?;
                let e0 = const_i64(end)?;
                let steps = (if *inclusive { e0 - s0 + 1 } else { e0 - s0 }).max(0) as usize;
                let sl = *next; *next += 1;
                slots.insert(var.clone(), sl);
                let b = lower_stmts_hstmt(body, slots, next, ret_slot)?;
                format!("(.forBounded {sl} {} {steps} {b})", bv32_lit(s0 as u32))
            }
            HirStmt::Pre { .. } | HirStmt::Return { value: None, .. } => ".nop".into(),
            _ => return None,
        };
        acc = Some(match acc {
            None => cur,
            Some(prev) => format!("(.seq {prev} {cur})"),
        });
    }
    Some(acc.unwrap_or_else(|| ".nop".into()))
}

fn lower_expr_hstmt(e: &HirExpr, slots: &HashMap<String, usize>) -> Option<String> {
    match &e.kind {
        HirExprKind::IntLit(v) => Some(format!("(.const {})", bv32_lit(*v as u32))),
        HirExprKind::UIntLit(v) => Some(format!("(.const {})", bv32_lit(*v as u32))),
        HirExprKind::BoolLit(b) => Some(format!("(.const {})", if *b { "1#32" } else { "0#32" })),
        HirExprKind::Var(n) => Some(format!("(.var {})", *slots.get(n)?)),
        HirExprKind::Unary { op, expr } => {
            let x = lower_expr_hstmt(expr, slots)?;
            let o = match op { UnaryOp::Neg => ".neg", UnaryOp::BitNot => ".bitNot", UnaryOp::Not => ".boolNot" };
            Some(format!("(.un {o} {x})"))
        }
        HirExprKind::Binary { op, lhs, rhs } => {
            let l = lower_expr_hstmt(lhs, slots)?;
            let r = lower_expr_hstmt(rhs, slots)?;
            let signed = expr_prim(&lhs.ty) == Some(PrimType::I32);
            let o = match op {
                BinOp::Add => ".add", BinOp::Sub => ".sub", BinOp::Mul => ".mul",
                BinOp::BitAnd => ".bitAnd", BinOp::BitOr => ".bitOr", BinOp::BitXor => ".bitXor",
                BinOp::Shl => ".shl", BinOp::Shr if signed => ".shrS", BinOp::Shr => ".shrU",
                BinOp::Eq => ".eq", BinOp::Ne => ".ne",
                BinOp::Lt if signed => ".ltS", BinOp::Le if signed => ".leS",
                BinOp::Lt => ".ltU", BinOp::Le => ".leU",
                BinOp::And => ".boolAnd", BinOp::Or => ".boolOr",
                _ => return None,
            };
            Some(format!("(.bin {o} {l} {r})"))
        }
        HirExprKind::IfExpr { cond, then_expr, else_expr } => {
            Some(format!("(.ite {} {} {})", lower_expr_hstmt(cond, slots)?, lower_expr_hstmt(then_expr, slots)?, lower_expr_hstmt(else_expr, slots)?))
        }
        HirExprKind::TableColGet { col_index, index, .. } => {
            Some(format!("(.colGet {col_index} {})", lower_expr_hstmt(index, slots)?))
        }
        _ => None,
    }
}

/// Execute Lean 4.34 live against an assembled witness file (compiling `V15Specs/VerifyIrV15.olean` once).
#[cfg(not(target_arch = "wasm32"))]
pub fn verify_witness_with_lean(witness_source: &str, save_path: Option<&std::path::Path>) -> LeanRunOutcome {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::OnceLock;
    use std::time::Instant;

    static OLEAN_CACHE: OnceLock<Result<(PathBuf, String, String), String>> = OnceLock::new();
    static WITNESS_SEQ: AtomicU64 = AtomicU64::new(0);

    let t0 = Instant::now();
    let formal_dir = find_formal_dir();
    let Some(formal_dir) = formal_dir else {
        return LeanRunOutcome {
            verified: false, witness_source: witness_source.into(), witness_path: None,
            stdout: String::new(), stderr: "formal/V15Specs/VerifyIrV15.lean not found".into(),
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0, axioms_clean: false,
        };
    };

    let lake_bin = find_lake_bin();
    let cache = OLEAN_CACHE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("vuro_tv_olean_{}", std::process::id()));
        fs::create_dir_all(dir.join("V15Specs")).map_err(|e| e.to_string())?;
        let olean = dir.join("V15Specs").join("VerifyIrV15.olean");
        let build = Command::new(&lake_bin)
            .current_dir(&formal_dir)
            .args(["env", "lean", "-DwarningAsError=true", "-o"])
            .arg(&olean)
            .arg("V15Specs/VerifyIrV15.lean")
            .output()
            .map_err(|e| format!("failed to run lake: {e}"))?;
        if !build.status.success() {
            return Err(format!(
                "VerifyIrV15.lean compile failed:\n{}\n{}",
                String::from_utf8_lossy(&build.stdout),
                String::from_utf8_lossy(&build.stderr)
            ));
        }
        let lp_out = Command::new(&lake_bin)
            .current_dir(&formal_dir)
            .args(["env", "printenv", "LEAN_PATH"])
            .output()
            .map_err(|e| format!("failed to query LEAN_PATH: {e}"))?;
        let base_lp = String::from_utf8_lossy(&lp_out.stdout).trim().to_string();
        let lean_which = Command::new(&lake_bin)
            .current_dir(&formal_dir)
            .args(["env", "which", "lean"])
            .output()
            .map_err(|e| format!("failed to locate lean: {e}"))?;
        let lean_bin = String::from_utf8_lossy(&lean_which.stdout).trim().to_string();
        let lean_bin = if lean_bin.is_empty() { "lean".into() } else { lean_bin };
        Ok((dir, base_lp, lean_bin))
    });

    let (olean_dir, base_lp, lean_bin) = match cache {
        Ok(triple) => triple,
        Err(msg) => {
            return LeanRunOutcome {
                verified: false, witness_source: witness_source.into(), witness_path: None,
                stdout: String::new(), stderr: msg.clone(),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0, axioms_clean: false,
            };
        }
    };

    let wpath = match save_path {
        Some(p) => p.to_path_buf(),
        None => {
            let seq = WITNESS_SEQ.fetch_add(1, Ordering::Relaxed);
            std::env::temp_dir().join(format!("vuro_tv_witness_{}_{}.lean", std::process::id(), seq))
        }
    };
    if let Err(e) = fs::write(&wpath, witness_source) {
        return LeanRunOutcome {
            verified: false, witness_source: witness_source.into(), witness_path: None,
            stdout: String::new(), stderr: format!("write witness failed: {e}"),
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0, axioms_clean: false,
        };
    }

    let lean_path = if base_lp.is_empty() {
        olean_dir.display().to_string()
    } else {
        format!("{}:{base_lp}", olean_dir.display())
    };
    let out = Command::new(lean_bin)
        .current_dir(&formal_dir)
        .env("LEAN_PATH", &lean_path)
        .args(["-DwarningAsError=true"])
        .arg(&wpath)
        .output();

    let (ok, stdout, stderr) = match out {
        Ok(o) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        ),
        Err(e) => (false, String::new(), format!("failed to invoke lake env lean: {e}")),
    };
    if save_path.is_none() {
        let _ = fs::remove_file(&wpath);
    }
    let axioms_clean = ok && !stdout.contains("sorryAx") && !stderr.contains("sorryAx");
    LeanRunOutcome {
        verified: ok && axioms_clean,
        witness_source: witness_source.into(),
        witness_path: save_path.map(|p| p.display().to_string()),
        stdout, stderr,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        axioms_clean,
    }
}

#[cfg(target_arch = "wasm32")]
pub fn verify_witness_with_lean(witness_source: &str, _save_path: Option<&std::path::Path>) -> LeanRunOutcome {
    LeanRunOutcome {
        verified: false, witness_source: witness_source.into(), witness_path: None,
        stdout: String::new(), stderr: "Lean CLI execution unavailable on wasm32".into(),
        elapsed_ms: 0.0, axioms_clean: false,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn find_formal_dir() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    if let Ok(env_dir) = std::env::var("VURO_FORMAL_DIR") {
        let p = PathBuf::from(env_dir);
        if p.join("V15Specs/VerifyIrV15.lean").is_file() { return Some(p); }
    }
    let manifest_rel = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../formal");
    if manifest_rel.join("V15Specs/VerifyIrV15.lean").is_file() { return Some(manifest_rel); }
    let cwd_rel = PathBuf::from("formal");
    if cwd_rel.join("V15Specs/VerifyIrV15.lean").is_file() { return Some(cwd_rel); }
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn find_lake_bin() -> String {
    let elan_lake = format!("{}/.elan/bin/lake", std::env::var("HOME").unwrap_or_default());
    if std::path::Path::new(&elan_lake).is_file() { elan_lake } else { "lake".into() }
}
