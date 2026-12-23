// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Direct Cranelift CLIF lowering for Vuro v2.0 stackless `async` state machines (`LoweredAsyncFsm`).
//! Emits zero-heap `<enum>_init`, `<enum>_poll`, and LIFO `<enum>_drop_cancel` native machine code.

use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, MemFlags, Signature};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{FuncId, Linkage, Module};
use cranelift_object::ObjectModule;
use vuro_v20_async::{LoweredAsyncFsm, LoweredAsyncModule};

pub const FSM_STATE_COMPLETED: i64 = 254;
pub const FSM_STATE_CANCELLED: i64 = 255;

#[derive(Debug, Clone)]
pub struct CompiledAsyncFsmIds {
    pub fn_name: String,
    pub enum_name: String,
    pub init_id: FuncId,
    pub poll_id: FuncId,
    pub drop_cancel_id: FuncId,
    pub frame_bytes: usize,
}

fn sig_of(module: &ObjectModule, params: &[types::Type], ret: Option<types::Type>) -> Signature {
    let mut sig = module.make_signature();
    for &p in params {
        sig.params.push(AbiParam::new(p));
    }
    if let Some(r) = ret {
        sig.returns.push(AbiParam::new(r));
    }
    sig
}

/// Emit all lowered stackless async FSMs in `async_mod` directly into `obj_module`.
pub fn emit_async_fsms(
    obj_module: &mut ObjectModule,
    async_mod: &LoweredAsyncModule,
    verify_ir: bool,
) -> Result<Vec<CompiledAsyncFsmIds>, String> {
    let mut out = Vec::with_capacity(async_mod.fsms.len());
    for fsm in &async_mod.fsms {
        out.push(emit_single_fsm(obj_module, fsm, verify_ir)?);
    }
    Ok(out)
}

fn emit_single_fsm(
    obj_module: &mut ObjectModule,
    fsm: &LoweredAsyncFsm,
    verify_ir: bool,
) -> Result<CompiledAsyncFsmIds, String> {
    let ptr = obj_module.target_config().pointer_type();
    let init_name = format!("{}_init", fsm.enum_name);
    let poll_name = format!("{}_poll", fsm.enum_name);
    let drop_name = format!("{}_drop_cancel", fsm.enum_name);

    let init_sig = sig_of(obj_module, &[ptr], None);
    let poll_sig = sig_of(obj_module, &[ptr], Some(types::I32));
    let drop_sig = sig_of(obj_module, &[ptr, ptr], None);

    let init_id = obj_module
        .declare_function(&init_name, Linkage::Export, &init_sig)
        .map_err(|e| format!("declare {init_name}: {e}"))?;
    let poll_id = obj_module
        .declare_function(&poll_name, Linkage::Export, &poll_sig)
        .map_err(|e| format!("declare {poll_name}: {e}"))?;
    let drop_cancel_id = obj_module
        .declare_function(&drop_name, Linkage::Export, &drop_sig)
        .map_err(|e| format!("declare {drop_name}: {e}"))?;

    let mut ctx = obj_module.make_context();
    let mut fb_ctx = FunctionBuilderContext::new();
    let max_handles = fsm.states.iter().map(|s| s.live_handles.len()).max().unwrap_or(0);

    // 1. `<enum>_init(frame: ptr)`: tag = 0, live_handles[..] = 0
    ctx.clear();
    ctx.func.signature = init_sig;
    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let frame = fb.block_params(entry)[0];
        let z32 = fb.ins().iconst(types::I32, 0);
        fb.ins().store(MemFlags::trusted(), z32, frame, 0);
        let z64 = fb.ins().iconst(types::I64, 0);
        for h in 0..max_handles {
            fb.ins()
                .store(MemFlags::trusted(), z64, frame, 8 + (h as i32) * 8);
        }
        fb.ins().return_(&[]);
        fb.finalize();
    }
    if verify_ir {
        cranelift_codegen::verify_function(&ctx.func, obj_module.isa())
            .map_err(|e| format!("verify {init_name}: {e}"))?;
    }
    obj_module
        .define_function(init_id, &mut ctx)
        .map_err(|e| format!("define {init_name}: {e}"))?;

    // 2. `<enum>_poll(frame: ptr) -> i32`: zero-heap transition table advancing state -> next state -> COMPLETED (254)
    ctx.clear();
    ctx.func.signature = poll_sig;
    {
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let frame = fb.block_params(entry)[0];
        let cur_tag = fb.ins().load(types::I32, MemFlags::trusted(), frame, 0);

        let num_states = fsm.states.len();
        let ret_blk = fb.create_block();
        fb.append_block_param(ret_blk, types::I32);

        let mut next_check = entry;
        for (idx, st) in fsm.states.iter().enumerate() {
            if idx > 0 {
                fb.switch_to_block(next_check);
                fb.seal_block(next_check);
            }
            let match_blk = fb.create_block();
            let miss_blk = fb.create_block();
            let st_const = fb.ins().iconst(types::I32, st.state_id as i64);
            let is_eq = fb.ins().icmp(IntCC::Equal, cur_tag, st_const);
            fb.ins().brif(is_eq, match_blk, &[], miss_blk, &[]);

            fb.switch_to_block(match_blk);
            fb.seal_block(match_blk);
            let next_tag_val = if idx + 1 < num_states {
                fsm.states[idx + 1].state_id as i64
            } else {
                FSM_STATE_COMPLETED
            };
            let next_tag = fb.ins().iconst(types::I32, next_tag_val);
            fb.ins().store(MemFlags::trusted(), next_tag, frame, 0);
            fb.ins().jump(ret_blk, &[next_tag]);
            next_check = miss_blk;
        }
        fb.switch_to_block(next_check);
        fb.seal_block(next_check);
        fb.ins().jump(ret_blk, &[cur_tag]);

        fb.switch_to_block(ret_blk);
        fb.seal_block(ret_blk);
        let res = fb.block_params(ret_blk)[0];
        fb.ins().return_(&[res]);
        fb.finalize();
    }
    if verify_ir {
        cranelift_codegen::verify_function(&ctx.func, obj_module.isa())
            .map_err(|e| format!("verify {poll_name}: {e}"))?;
    }
    obj_module
        .define_function(poll_id, &mut ctx)
        .map_err(|e| format!("define {poll_name}: {e}"))?;

    // 3. `<enum>_drop_cancel(frame: ptr, close_fn: ptr)`: exact LIFO reverse-order handle drops + CANCELLED (255)
    ctx.clear();
    ctx.func.signature = drop_sig;
    {
        let close_sig = sig_of(obj_module, &[types::I64], None);
        let close_sig_ref = ctx.func.import_signature(close_sig);
        let mut fb = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        fb.seal_block(entry);
        let frame = fb.block_params(entry)[0];
        let close_fn = fb.block_params(entry)[1];
        let cur_tag = fb.ins().load(types::I32, MemFlags::trusted(), frame, 0);

        let done_blk = fb.create_block();
        let comp_c = fb.ins().iconst(types::I32, FSM_STATE_COMPLETED);
        let canc_c = fb.ins().iconst(types::I32, FSM_STATE_CANCELLED);
        let is_comp = fb.ins().icmp(IntCC::Equal, cur_tag, comp_c);
        let is_canc = fb.ins().icmp(IntCC::Equal, cur_tag, canc_c);
        let already_done = fb.ins().bor(is_comp, is_canc);
        let mut cur_check = fb.create_block();
        fb.ins().brif(already_done, done_blk, &[], cur_check, &[]);

        for st in fsm.states.iter().skip(1) {
            fb.switch_to_block(cur_check);
            fb.seal_block(cur_check);
            let match_blk = fb.create_block();
            let next_blk = fb.create_block();
            let st_c = fb.ins().iconst(types::I32, st.state_id as i64);
            let is_st = fb.ins().icmp(IntCC::Equal, cur_tag, st_c);
            fb.ins().brif(is_st, match_blk, &[], next_blk, &[]);

            fb.switch_to_block(match_blk);
            fb.seal_block(match_blk);
            // LIFO reverse drop order matching fsm_lowering.rs
            for idx in 0..st.cancel_drop_lifo.len() {
                let slot = st.live_handles.len() - 1 - idx;
                let hval = fb.ins().load(types::I64, MemFlags::trusted(), frame, 8 + (slot as i32) * 8);
                fb.ins().call_indirect(close_sig_ref, close_fn, &[hval]);
            }
            let canc_store = fb.ins().iconst(types::I32, FSM_STATE_CANCELLED);
            fb.ins().store(MemFlags::trusted(), canc_store, frame, 0);
            fb.ins().jump(done_blk, &[]);
            cur_check = next_blk;
        }
        fb.switch_to_block(cur_check);
        fb.seal_block(cur_check);
        let canc_default = fb.ins().iconst(types::I32, FSM_STATE_CANCELLED);
        fb.ins().store(MemFlags::trusted(), canc_default, frame, 0);
        fb.ins().jump(done_blk, &[]);

        fb.switch_to_block(done_blk);
        fb.seal_block(done_blk);
        fb.ins().return_(&[]);
        fb.finalize();
    }
    if verify_ir {
        cranelift_codegen::verify_function(&ctx.func, obj_module.isa())
            .map_err(|e| format!("verify {drop_name}: {e}"))?;
    }
    obj_module
        .define_function(drop_cancel_id, &mut ctx)
        .map_err(|e| format!("define {drop_name}: {e}"))?;

    Ok(CompiledAsyncFsmIds {
        fn_name: fsm.fn_name.clone(),
        enum_name: fsm.enum_name.clone(),
        init_id,
        poll_id,
        drop_cancel_id,
        frame_bytes: fsm.total_frame_bytes,
    })
}
