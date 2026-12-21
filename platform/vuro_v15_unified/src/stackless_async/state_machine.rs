// SPDX-License-Identifier: Apache-2.0
//! Stackless coroutine state-machine lowering (`async fn` -> flat resumable Poll state struct
//! `<= 256 B`/task) + zero-heap ISO C11 emitter + synchronous Poll HIR emitter (`VUR-Z-003`).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::ast::{BinOp, UnaryOp};
use crate::diag::Diagnostic;
use crate::hir::{HirExpr, HirExprKind, HirFn, HirModule, HirParam, HirStmt, HirStruct, HirField, HirType, PrimType};
use crate::mod_effect::ZCapRow;
use crate::stackless_async::frame_layout::{compute_async_frame_layout, AsyncFrameLayout, MAX_ASYNC_FRAME_BYTES};
use crate::stackless_async::lease_check::verify_async_laws;

/// Terminal state sentinel guarding against polling a completed coroutine (`VURO_POLL_PANIC_REPOLL`).
pub const ASYNC_STATE_DONE: u32 = 0xFFFF_FFFF;

/// Transition at the end of a coroutine state block.
#[derive(Debug, Clone, PartialEq)]
pub enum StateTransition {
    /// Suspend waiting for external `zbus` / `io_uring` completion of `await_expr`,
    /// then resume at `next_state` (binding the delivered ready value into `resume_binding` if any).
    Suspend {
        await_expr: Option<HirExpr>,
        next_state: u32,
        slot_id: u32,
    },
    /// Complete coroutine and return `ret_expr` (or void).
    Complete {
        ret_expr: Option<HirExpr>,
    },
}

/// One discrete resume state in a lowered stackless poll state machine.
#[derive(Debug, Clone, PartialEq)]
pub struct PollStateBlock {
    pub state_id: u32,
    pub stmts: Vec<HirStmt>,
    pub transition: StateTransition,
}

/// Complete zero-heap stackless `async fn` state machine (`frame.total_bytes <= 256`).
#[derive(Debug, Clone, PartialEq)]
pub struct AsyncStateMachine {
    pub fn_name: String,
    pub params: Vec<HirParam>,
    pub ret_ty: HirType,
    pub effect_mask: u32,
    pub frame: AsyncFrameLayout,
    pub states: Vec<PollStateBlock>,
}

impl AsyncStateMachine {
    pub fn state_count(&self) -> usize {
        self.states.len()
    }

    /// Lower this state machine into pure synchronous HIR:
    /// `(FrameStruct, init_fn_name)` descriptor for downstream backends (`VuroHIR -> RaisinMIR` / C11 / Wasm).
    pub fn to_frame_hir_struct(&self) -> HirStruct {
        let u32_ty = HirType::Prim(PrimType::U32);
        let mut fields = vec![
            HirField { name: "__state".into(), ty: u32_ty.clone() },
            HirField { name: "__wait_token".into(), ty: u32_ty.clone() },
            HirField { name: "__flags".into(), ty: u32_ty },
        ];
        for f in &self.frame.fields {
            fields.push(HirField { name: f.name.clone(), ty: f.ty.clone() });
        }
        HirStruct {
            name: format!("{}Frame", self.fn_name),
            fields,
            soa_layout: None,
            is_recursive: false,
            span: crate::diag::Span::default(),
        }
    }
}

/// Lower every `async fn` in `module` into verified zero-heap `AsyncStateMachine`s.
/// Enforces Anti-Cartesian Law 2 (`E_LEASE_ACROSS_AWAIT`), Law 3 (`@shader`),
/// and `<= 256 B` per-task static frame cap (`E_ASYNC_FRAME_TOO_LARGE`).
pub fn lower_async_module(module: &HirModule) -> Result<Vec<AsyncStateMachine>, Vec<Diagnostic>> {
    verify_async_laws(module)?;
    let mut machines = Vec::new();
    let mut diags = Vec::new();

    for f in &module.functions {
        if !module.async_fns.contains(&f.name) {
            continue;
        }
        match lower_single_async_fn(f, module) {
            Ok(m) => machines.push(m),
            Err(d) => diags.push(d),
        }
    }

    if diags.is_empty() {
        Ok(machines)
    } else {
        Err(diags)
    }
}

fn lower_single_async_fn(func: &HirFn, module: &HirModule) -> Result<AsyncStateMachine, Diagnostic> {
    let frame = compute_async_frame_layout(func, module)?;
    let effect_mask = module
        .fn_effect_masks
        .get(&func.name)
        .copied()
        .unwrap_or_else(|| ZCapRow::from_effect_kind(func.effect).bits());

    let mut states = Vec::new();
    let mut cur_stmts = Vec::new();
    let mut cur_state_id = 0u32;
    let mut slot_id = 0u32;

    for stmt in &func.body {
        match stmt {
            HirStmt::AwaitSlot { expr, .. } => {
                let next_state = cur_state_id + 1;
                states.push(PollStateBlock {
                    state_id: cur_state_id,
                    stmts: std::mem::take(&mut cur_stmts),
                    transition: StateTransition::Suspend {
                        await_expr: expr.clone(),
                        next_state,
                        slot_id,
                    },
                });
                cur_state_id = next_state;
                slot_id += 1;
            }
            HirStmt::Return { value, .. } => {
                states.push(PollStateBlock {
                    state_id: cur_state_id,
                    stmts: std::mem::take(&mut cur_stmts),
                    transition: StateTransition::Complete { ret_expr: value.clone() },
                });
                cur_state_id += 1;
            }
            other => cur_stmts.push(other.clone()),
        }
    }

    // If trailing statements didn't end with an explicit `return`, emit implicit void completion.
    let ends_with_complete = states
        .last()
        .map(|s| matches!(s.transition, StateTransition::Complete { .. }))
        .unwrap_or(false);
    if !cur_stmts.is_empty() || !ends_with_complete {
        states.push(PollStateBlock {
            state_id: cur_state_id,
            stmts: cur_stmts,
            transition: StateTransition::Complete { ret_expr: None },
        });
    }

    Ok(AsyncStateMachine {
        fn_name: func.name.clone(),
        params: func.params.clone(),
        ret_ty: func.ret.clone(),
        effect_mask,
        frame,
        states,
    })
}

fn c_prim(ty: &HirType) -> &'static str {
    match ty {
        HirType::Prim(PrimType::I32) => "int32_t",
        HirType::Prim(PrimType::I64) => "int64_t",
        HirType::Prim(PrimType::U32) => "uint32_t",
        HirType::Prim(PrimType::U64) => "uint64_t",
        HirType::Prim(PrimType::U8) => "uint8_t",
        HirType::Prim(PrimType::F32) => "float",
        HirType::Prim(PrimType::F64) => "double",
        HirType::Prim(PrimType::Bool) => "bool",
        HirType::Prim(PrimType::Void) => "void",
        _ => "uint64_t",
    }
}

/// Emit portable zero-heap ISO C11 (`-std=c11 -Wall -Wextra -Werror`) stackless coroutine
/// state machines with compile-time `_Static_assert(sizeof(...) <= 256)` enforcement.
pub fn emit_async_c11(machines: &[AsyncStateMachine], module: &HirModule) -> String {
    let mut out = String::new();
    out.push_str("// SPDX-License-Identifier: Apache-2.0\n");
    out.push_str("// Generated by Vuro v1.6 Stackless Async State-Machine Lowering (VUR-Z-003)\n");
    out.push_str("#include <stdint.h>\n#include <stdbool.h>\n#include <stddef.h>\n#include <string.h>\n\n");
    out.push_str("typedef enum {\n");
    out.push_str("    VURO_POLL_PENDING = 0,\n");
    out.push_str("    VURO_POLL_READY = 1,\n");
    out.push_str("    VURO_POLL_PANIC_REPOLL = 2\n");
    out.push_str("} VuroPollTag;\n\n");
    out.push_str("#define VURO_ASYNC_STATE_DONE 0xFFFFFFFFu\n\n");

    // Emit pure synchronous helper functions from the module if needed by async bodies.
    for f in &module.functions {
        if module.async_fns.contains(&f.name) {
            continue;
        }
        let ret_c = c_prim(&f.ret);
        let ps: Vec<String> = f
            .params
            .iter()
            .map(|p| format!("{} p_{}", c_prim(&p.ty), p.name))
            .collect();
        let pstr = if ps.is_empty() { "void".into() } else { ps.join(", ") };
        let _ = writeln!(out, "static {ret_c} vuro_sync_{}({pstr}) {{", f.name);
        let empty_frame: BTreeSet<String> = BTreeSet::new();
        for s in &f.body {
            emit_c_stmt(s, &empty_frame, "    ", &mut out, false);
        }
        if f.ret == HirType::Prim(PrimType::Void) {
            out.push_str("    return;\n");
        }
        out.push_str("}\n\n");
    }

    for m in machines {
        let fname = &m.fn_name;
        let frame_ty = format!("VuroAsync_{fname}");
        let res_ty = format!("VuroPollResult_{fname}");
        let ret_c = if m.ret_ty == HirType::Prim(PrimType::Void) {
            "int32_t"
        } else {
            c_prim(&m.ret_ty)
        };

        // 1. Flat static coroutine frame struct (zero heap allocation, <= 256B!)
        let _ = writeln!(out, "typedef struct {{");
        out.push_str("    uint32_t state;\n");
        out.push_str("    uint32_t wait_token;\n");
        out.push_str("    uint32_t flags;\n");
        let mut frame_vars: BTreeSet<String> = BTreeSet::new();
        for f in &m.frame.fields {
            frame_vars.insert(f.name.clone());
            let _ = writeln!(out, "    {} v_{};", c_prim(&f.ty), f.name);
        }
        let _ = writeln!(out, "}} {frame_ty};");
        let _ = writeln!(
            out,
            "_Static_assert(sizeof({frame_ty}) <= {}, \"Vuro async frame exceeds 256B zero-heap limit\");\n",
            MAX_ASYNC_FRAME_BYTES
        );

        let _ = writeln!(out, "typedef struct {{");
        out.push_str("    VuroPollTag tag;\n");
        out.push_str("    uint32_t wait_token;\n");
        let _ = writeln!(out, "    {ret_c} value;");
        let _ = writeln!(out, "}} {res_ty};\n");

        // 2. Constructor `vuro_async_init_<name>`
        let init_params: Vec<String> = m
            .params
            .iter()
            .map(|p| format!("{} p_{}", c_prim(&p.ty), p.name))
            .collect();
        let init_pstr = if init_params.is_empty() {
            "void".into()
        } else {
            init_params.join(", ")
        };
        let _ = writeln!(out, "static {frame_ty} vuro_async_init_{fname}({init_pstr}) {{");
        let _ = writeln!(out, "    {frame_ty} f;");
        out.push_str("    memset(&f, 0, sizeof(f));\n");
        out.push_str("    f.state = 0u;\n");
        for p in &m.params {
            if frame_vars.contains(&p.name) {
                let _ = writeln!(out, "    f.v_{0} = p_{0};", p.name);
            }
        }
        out.push_str("    return f;\n}\n\n");

        // 3. Poll state machine `vuro_async_poll_<name>(frame, ready_val, has_ready)`
        let _ = writeln!(
            out,
            "static {res_ty} vuro_async_poll_{fname}({frame_ty} *frame, int64_t ready_val, bool has_ready) {{"
        );
        let _ = writeln!(out, "    {res_ty} res;");
        out.push_str("    memset(&res, 0, sizeof(res));\n");
        out.push_str("    (void)ready_val;\n    (void)has_ready;\n");
        out.push_str("    switch (frame->state) {\n");

        for st in &m.states {
            let _ = writeln!(out, "    case {}u: {{", st.state_id);
            if st.state_id > 0 {
                // If caller polls without readiness delivery, remain pending on the saved wait_token.
                out.push_str("        if (!has_ready) {\n");
                out.push_str("            res.tag = VURO_POLL_PENDING;\n");
                out.push_str("            res.wait_token = frame->wait_token;\n");
                out.push_str("            return res;\n");
                out.push_str("        }\n");
            }
            for s in &st.stmts {
                emit_c_stmt(s, &frame_vars, "        ", &mut out, true);
            }
            match &st.transition {
                StateTransition::Suspend { await_expr, next_state, .. } => {
                    let tok = match await_expr {
                        Some(e) => emit_c_expr(e, &frame_vars, true),
                        None => "0u".into(),
                    };
                    let _ = writeln!(out, "        frame->wait_token = (uint32_t)({tok});");
                    let _ = writeln!(out, "        frame->state = {next_state}u;");
                    out.push_str("        res.tag = VURO_POLL_PENDING;\n");
                    out.push_str("        res.wait_token = frame->wait_token;\n");
                    out.push_str("        return res;\n");
                }
                StateTransition::Complete { ret_expr } => {
                    out.push_str("        frame->state = VURO_ASYNC_STATE_DONE;\n");
                    out.push_str("        res.tag = VURO_POLL_READY;\n");
                    if let Some(re) = ret_expr {
                        let expr_c = emit_c_expr(re, &frame_vars, true);
                        let _ = writeln!(out, "        res.value = ({ret_c})({expr_c});");
                    }
                    out.push_str("        return res;\n");
                }
            }
            out.push_str("    }\n");
        }

        out.push_str("    default:\n");
        out.push_str("        res.tag = VURO_POLL_PANIC_REPOLL;\n");
        out.push_str("        return res;\n");
        out.push_str("    }\n}\n\n");
    }

    out
}

fn emit_c_stmt(
    stmt: &HirStmt,
    frame_vars: &BTreeSet<String>,
    ind: &str,
    out: &mut String,
    in_async: bool,
) {
    match stmt {
        HirStmt::Let { name, ty, value, .. } => {
            let rhs = emit_c_expr(value, frame_vars, in_async);
            if in_async && frame_vars.contains(name) {
                let _ = writeln!(out, "{ind}frame->v_{name} = ({})({rhs});", c_prim(ty));
            } else {
                let _ = writeln!(out, "{ind}{} l_{name} = ({})({rhs});", c_prim(ty), c_prim(ty));
            }
        }
        HirStmt::Assign { name, value, .. } => {
            let rhs = emit_c_expr(value, frame_vars, in_async);
            if in_async && frame_vars.contains(name) {
                let _ = writeln!(out, "{ind}frame->v_{name} = ({rhs});");
            } else {
                let _ = writeln!(out, "{ind}l_{name} = ({rhs});");
            }
        }
        HirStmt::If { cond, then_body, else_body, .. } => {
            let cc = emit_c_expr(cond, frame_vars, in_async);
            let _ = writeln!(out, "{ind}if ({cc}) {{");
            for s in then_body {
                emit_c_stmt(s, frame_vars, &format!("{ind}    "), out, in_async);
            }
            if !else_body.is_empty() {
                let _ = writeln!(out, "{ind}}} else {{");
                for s in else_body {
                    emit_c_stmt(s, frame_vars, &format!("{ind}    "), out, in_async);
                }
            }
            let _ = writeln!(out, "{ind}}}");
        }
        HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
            let sc = emit_c_expr(start, frame_vars, in_async);
            let ec = emit_c_expr(end, frame_vars, in_async);
            let cmp = if *inclusive { "<=" } else { "<" };
            let ct = c_prim(&HirType::Prim(*var_ty));
            let _ = writeln!(
                out,
                "{ind}for ({ct} l_{var} = ({ct})({sc}); l_{var} {cmp} ({ct})({ec}); l_{var}++) {{"
            );
            for s in body {
                emit_c_stmt(s, frame_vars, &format!("{ind}    "), out, in_async);
            }
            let _ = writeln!(out, "{ind}}}");
        }
        HirStmt::While { cond, body, .. } => {
            let cc = emit_c_expr(cond, frame_vars, in_async);
            let _ = writeln!(out, "{ind}while ({cc}) {{");
            for s in body {
                emit_c_stmt(s, frame_vars, &format!("{ind}    "), out, in_async);
            }
            let _ = writeln!(out, "{ind}}}");
        }
        HirStmt::Return { value: Some(v), .. } if !in_async => {
            let vc = emit_c_expr(v, frame_vars, false);
            let _ = writeln!(out, "{ind}return ({vc});");
        }
        HirStmt::Return { value: None, .. } if !in_async => {
            let _ = writeln!(out, "{ind}return;");
        }
        HirStmt::ExprStmt { expr, .. } => {
            let ec = emit_c_expr(expr, frame_vars, in_async);
            if !ec.is_empty() {
                let _ = writeln!(out, "{ind}(void)({ec});");
            }
        }
        _ => {}
    }
}

fn emit_c_expr(expr: &HirExpr, frame_vars: &BTreeSet<String>, in_async: bool) -> String {
    match &expr.kind {
        HirExprKind::IntLit(v) => format!("({}LL)", v),
        HirExprKind::UIntLit(v) => format!("({}ULL)", v),
        HirExprKind::FloatLit(v) => format!("({:?})", v),
        HirExprKind::BoolLit(b) => if *b { "true".into() } else { "false".into() },
        HirExprKind::VoidLit => "0".into(),
        HirExprKind::Var(n) => {
            if in_async && frame_vars.contains(n) {
                format!("frame->v_{n}")
            } else if in_async {
                format!("l_{n}")
            } else {
                format!("p_{n}")
            }
        }
        HirExprKind::Unary { op, expr: inner } => {
            let ic = emit_c_expr(inner, frame_vars, in_async);
            match op {
                UnaryOp::Neg => format!("(-({ic}))"),
                UnaryOp::Not => format!("(!({ic}))"),
                UnaryOp::BitNot => format!("(~({ic}))"),
            }
        }
        HirExprKind::Binary { op, lhs, rhs } => {
            let lc = emit_c_expr(lhs, frame_vars, in_async);
            let rc = emit_c_expr(rhs, frame_vars, in_async);
            let sym = match op {
                BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*", BinOp::Div => "/", BinOp::Rem => "%",
                BinOp::BitAnd => "&", BinOp::BitOr => "|", BinOp::BitXor => "^", BinOp::Shl => "<<", BinOp::Shr => ">>",
                BinOp::Eq => "==", BinOp::Ne => "!=", BinOp::Lt => "<", BinOp::Le => "<=", BinOp::Gt => ">", BinOp::Ge => ">=",
                BinOp::And => "&&", BinOp::Or => "||",
            };
            format!("(({lc}) {sym} ({rc}))")
        }
        HirExprKind::Cast { expr: inner, to } => {
            format!("(({})({}))", c_prim(&HirType::Prim(*to)), emit_c_expr(inner, frame_vars, in_async))
        }
        HirExprKind::Call { callee, args, .. } => {
            if callee == "__vuro_async_take_ready" {
                return format!("(({})ready_val)", c_prim(&expr.ty));
            }
            let ac: Vec<String> = args.iter().map(|a| emit_c_expr(a, frame_vars, in_async)).collect();
            format!("vuro_sync_{}({})", callee, ac.join(", "))
        }
        _ => "0".into(),
    }
}
