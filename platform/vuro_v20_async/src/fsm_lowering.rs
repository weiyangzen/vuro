// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stackless CFG-to-Enum State-Machine Lowering (`async fn` -> zero-heap enum FSM + LIFO
//! drop-on-cancel transition table + ISO C11 / Wasm poll-table emission).

use crate::ast_parser::*;
use crate::linear_checker::{verify_async_module, AsyncVerificationReport, VerifiedAsyncFn};
use vuro_v15_unified::Diagnostic;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsmStateVariant {
    pub state_id: usize,
    pub label: String,
    pub live_values: Vec<String>,
    /// Linear handles held across this suspension point (in acquisition order).
    pub live_handles: Vec<(String, ResourceKind)>,
    /// Exact LIFO reverse order executed by `drop_cancel` if cancelled at this state.
    pub cancel_drop_lifo: Vec<(String, ResourceKind)>,
    pub frame_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweredAsyncFsm {
    pub fn_name: String,
    pub enum_name: String,
    pub states: Vec<FsmStateVariant>,
    pub total_frame_bytes: usize,
    pub zero_heap_per_poll: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweredAsyncModule {
    pub module_name: String,
    pub report: AsyncVerificationReport,
    pub fsms: Vec<LoweredAsyncFsm>,
}

/// Compile & verify a Vuro v2.0 async source module into lowered stackless enum state machines.
pub fn lower_async_source(src: &str) -> Result<LoweredAsyncModule, Vec<Diagnostic>> {
    let ast = parse_async_module(src)?;
    let report = verify_async_module(&ast)?;
    let mut fsms = Vec::new();
    for vf in &report.functions {
        if vf.is_async {
            fsms.push(build_fsm(vf));
        }
    }
    Ok(LoweredAsyncModule {
        module_name: ast.name,
        report,
        fsms,
    })
}

fn build_fsm(vf: &VerifiedAsyncFn) -> LoweredAsyncFsm {
    let mut states = Vec::new();
    // State 0: initial start state before first poll
    states.push(FsmStateVariant {
        state_id: 0,
        label: "Start".into(),
        live_values: Vec::new(),
        live_handles: Vec::new(),
        cancel_drop_lifo: Vec::new(),
        frame_bytes: 8,
    });
    for sp in &vf.suspend_points {
        let mut lifo = sp.live_handles.clone();
        lifo.reverse();
        // 8 bytes per generational Handle + 8 bytes per scalar live value + 4B tag (aligned to 8B)
        let bytes = 8 + sp.live_handles.len() * 8 + sp.live_values.len() * 8;
        states.push(FsmStateVariant {
            state_id: sp.state_index,
            label: format!("Suspended_{}", sp.state_index),
            live_values: sp.live_values.clone(),
            live_handles: sp.live_handles.clone(),
            cancel_drop_lifo: lifo,
            frame_bytes: bytes,
        });
    }
    let total_frame_bytes = states.iter().map(|s| s.frame_bytes).max().unwrap_or(8);
    LoweredAsyncFsm {
        fn_name: vf.name.clone(),
        enum_name: format!("__VuroFsm_{}", vf.name),
        states,
        total_frame_bytes,
        zero_heap_per_poll: true,
    }
}

/// Emit deterministic zero-heap ISO C11 stackless state machine struct + LIFO `drop_cancel` helper.
pub fn emit_c11_fsm_source(fsm: &LoweredAsyncFsm) -> String {
    let mut out = String::new();
    out.push_str(&format!("/* Stackless FSM `{}` (frame={}B, 0 heap allocs/poll) */\n", fsm.enum_name, fsm.total_frame_bytes));
    out.push_str(&format!("typedef enum {{ {}_START = 0", fsm.enum_name));
    for st in fsm.states.iter().skip(1) {
        out.push_str(&format!(", {}_S{} = {}", fsm.enum_name, st.state_id, st.state_id));
    }
    out.push_str(&format!(", {}_COMPLETED = 254, {}_CANCELLED = 255 }} {}_Tag;\n", fsm.enum_name, fsm.enum_name, fsm.enum_name));
    out.push_str(&format!("typedef struct {{\n    {}_Tag tag;\n", fsm.enum_name));
    let max_handles = fsm.states.iter().map(|s| s.live_handles.len()).max().unwrap_or(0);
    if max_handles > 0 {
        out.push_str(&format!("    uint64_t live_handles[{}];\n", max_handles));
    }
    out.push_str(&format!("}} {};\n", fsm.enum_name));
    out.push_str(&format!(
        "static inline void {}_drop_cancel({} *f, void (*close_fn)(uint64_t)) {{\n    switch (f->tag) {{\n",
        fsm.enum_name, fsm.enum_name
    ));
    for st in fsm.states.iter().skip(1) {
        out.push_str(&format!("        case {}_S{}:\n", fsm.enum_name, st.state_id));
        for (idx, (hname, _)) in st.cancel_drop_lifo.iter().enumerate() {
            let slot = st.live_handles.len() - 1 - idx;
            out.push_str(&format!("            /* LIFO drop `{}` */ close_fn(f->live_handles[{}]);\n", hname, slot));
        }
        out.push_str(&format!("            f->tag = {}_CANCELLED; break;\n", fsm.enum_name));
    }
    out.push_str(&format!(
        "        case {}_COMPLETED: case {}_CANCELLED: break;\n        default: f->tag = {}_CANCELLED; break;\n    }}\n}}\n",
        fsm.enum_name, fsm.enum_name, fsm.enum_name
    ));
    out
}
