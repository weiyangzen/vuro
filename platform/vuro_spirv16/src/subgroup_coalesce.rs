// SPDX-License-Identifier: Apache-2.0
//! Wave-3 Harvest #2 (`VUR-Z-011` / `plt#PLT-024`): Direct Vulkan 1.4 / **SPIR-V 1.6**
//! `VUROSOA2` Subgroup Draw-Batch Coalescer (`GroupNonUniform` + `ExclusiveScan` / `Reduce`).

use std::time::Instant;

use crate::hir_lower::{PushConstantField, SpirvArtifact, SpirvBindingDesc, SpirvScalarTy};
use crate::spv::{
    BuiltIn, Capability, ExecutionMode, ExecutionModel, FunctionBuilder, GroupOperation, Op, Scope,
    SpvModuleBuilder, StorageClass,
};

/// Emit a validated Vulkan 1.4 / SPIR-V 1.6 `GLCompute` subgroup draw-batch coalescer shader.
///
/// Each invocation reads `in_pipeline_keys[gid]` (sorted painter-order Z/pipeline key),
/// marks `is_head = (gid == 0 || key != prev_key) ? 1u : 0u`, runs `OpGroupNonUniformIAdd`
/// (`ExclusiveScan` + `Reduce`) across the subgroup to assign coalesced batch indices without
/// serial host loops, and stores per-node batch IDs + per-subgroup batch counts.
pub fn emit_vurosoa2_subgroup_batch_coalesce_compute(wg_size: u32) -> SpirvArtifact {
    let started = Instant::now();
    let mut m = SpvModuleBuilder::new();
    m.capability(Capability::GroupNonUniform);
    m.capability(Capability::GroupNonUniformArithmetic);

    let u32_ty = m.ty_u32();
    let bool_ty = m.ty_bool();
    let uvec3_ty = m.ty_uvec3();

    let (keys_var, _) = m.add_storage_buffer_runtime_array(0, 0, u32_ty, 4, true, "in_pipeline_keys");
    let (batch_var, _) = m.add_storage_buffer_runtime_array(0, 1, u32_ty, 4, false, "out_batch_ids");
    let (count_var, _) = m.add_storage_buffer_runtime_array(0, 2, u32_ty, 4, false, "out_sg_counts");
    let (push_var, _) = m.add_push_constant_block("CoalescePush", &[("node_count", u32_ty, 0)]);

    let gid_var = m.add_builtin_input(uvec3_ty, BuiltIn::GlobalInvocationId, "gl_GlobalInvocationID");
    let lid_var = m.add_builtin_input(u32_ty, BuiltIn::LocalInvocationIndex, "gl_LocalInvocationIndex");
    let wid_var = m.add_builtin_input(uvec3_ty, BuiltIn::WorkgroupId, "gl_WorkGroupID");
    let sgs_var = m.add_builtin_input(u32_ty, BuiltIn::SubgroupSize, "gl_SubgroupSize");
    let sgl_var = m.add_builtin_input(u32_ty, BuiltIn::SubgroupLocalInvocationId, "gl_SubgroupInvocationID");

    let ep_name = "cs_vurosoa2_subgroup_batch_coalesce".to_string();
    let void_ty = m.ty_void();
    let mut fb = FunctionBuilder::new(&mut m, void_ty, &[], &ep_name);

    let c0 = m.const_u32(0);
    let c1 = m.const_u32(1);

    let gid_v = fb.load(&mut m, uvec3_ty, gid_var);
    let gid_x = fb.composite_extract(&mut m, u32_ty, gid_v, 0);
    let len_p = fb.access_chain(&mut m, StorageClass::PushConstant, u32_ty, push_var, &[c0]);
    let node_count = fb.load(&mut m, u32_ty, len_p);

    // Compute per-lane `is_head` (1 if new batch starts at gid_x, else 0) in uniform control flow
    let head_slot = fb.local_var(&mut m, u32_ty, "is_head");
    fb.store(head_slot, c0);

    let in_bounds = fb.emit_res(&mut m, Op::ULessThan, bool_ty, &[gid_x, node_count]);
    let in_lbl = m.alloc_id();
    let after_in_lbl = m.alloc_id();
    fb.selection_merge(after_in_lbl);
    fb.branch_cond(in_bounds, in_lbl, after_in_lbl);

    fb.begin_block(in_lbl);
    let is_zero = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[gid_x, c0]);
    let z_lbl = m.alloc_id();
    let nz_lbl = m.alloc_id();
    let z_merge = m.alloc_id();
    fb.selection_merge(z_merge);
    fb.branch_cond(is_zero, z_lbl, nz_lbl);

    fb.begin_block(z_lbl);
    fb.store(head_slot, c1);
    fb.branch(z_merge);

    fb.begin_block(nz_lbl);
    let cur_p = fb.access_chain(&mut m, StorageClass::StorageBuffer, u32_ty, keys_var, &[c0, gid_x]);
    let cur_k = fb.load(&mut m, u32_ty, cur_p);
    let prev_idx = fb.emit_res(&mut m, Op::ISub, u32_ty, &[gid_x, c1]);
    let prev_p = fb.access_chain(&mut m, StorageClass::StorageBuffer, u32_ty, keys_var, &[c0, prev_idx]);
    let prev_k = fb.load(&mut m, u32_ty, prev_p);
    let diff = fb.emit_res(&mut m, Op::INotEqual, bool_ty, &[cur_k, prev_k]);
    let sel = fb.emit_res(&mut m, Op::Select, u32_ty, &[diff, c1, c0]);
    fb.store(head_slot, sel);
    fb.branch(z_merge);

    fb.begin_block(z_merge);
    fb.branch(after_in_lbl);

    // Uniform subgroup prefix sum & reduction across all lanes in subgroup
    fb.begin_block(after_in_lbl);
    let head_v = fb.load(&mut m, u32_ty, head_slot);
    let sg_scope = m.const_u32(Scope::Subgroup as u32);
    let batch_prefix = fb.emit_res(
        &mut m,
        Op::GroupNonUniformIAdd,
        u32_ty,
        &[sg_scope, GroupOperation::ExclusiveScan as u32, head_v],
    );
    let batch_total = fb.emit_res(
        &mut m,
        Op::GroupNonUniformIAdd,
        u32_ty,
        &[sg_scope, GroupOperation::Reduce as u32, head_v],
    );

    // Write per-node coalesced batch ID for in-bounds lanes
    let wr_lbl = m.alloc_id();
    let wr_merge = m.alloc_id();
    fb.selection_merge(wr_merge);
    fb.branch_cond(in_bounds, wr_lbl, wr_merge);
    fb.begin_block(wr_lbl);
    let out_p = fb.access_chain(&mut m, StorageClass::StorageBuffer, u32_ty, batch_var, &[c0, gid_x]);
    fb.store(out_p, batch_prefix);
    fb.branch(wr_merge);
    fb.begin_block(wr_merge);

    // Lane 0 of each subgroup writes subgroup's coalesced batch count
    let sg_lid = fb.load(&mut m, u32_ty, sgl_var);
    let is_sg0 = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[sg_lid, c0]);
    let c_lbl = m.alloc_id();
    let c_merge = m.alloc_id();
    fb.selection_merge(c_merge);
    fb.branch_cond(is_sg0, c_lbl, c_merge);
    fb.begin_block(c_lbl);
    let lid = fb.load(&mut m, u32_ty, lid_var);
    let sgs = fb.load(&mut m, u32_ty, sgs_var);
    let wid_v = fb.load(&mut m, uvec3_ty, wid_var);
    let wid_x = fb.composite_extract(&mut m, u32_ty, wid_v, 0);
    let wg_c = m.const_u32(wg_size);
    let sg_per_wg = fb.emit_res(&mut m, Op::UDiv, u32_ty, &[wg_c, sgs]);
    let sg_in_wg = fb.emit_res(&mut m, Op::UDiv, u32_ty, &[lid, sgs]);
    let base_sg = fb.emit_res(&mut m, Op::IMul, u32_ty, &[wid_x, sg_per_wg]);
    let global_sg = fb.emit_res(&mut m, Op::IAdd, u32_ty, &[base_sg, sg_in_wg]);
    let cnt_p = fb.access_chain(&mut m, StorageClass::StorageBuffer, u32_ty, count_var, &[c0, global_sg]);
    fb.store(cnt_p, batch_total);
    fb.branch(c_merge);
    fb.begin_block(c_merge);

    fb.ret_void();

    let ep = m.push_function(fb);
    let iface = m.global_vars().to_vec();
    m.entry_point(ExecutionModel::GLCompute, ep, &ep_name, iface);
    m.execution_mode(ep, ExecutionMode::LocalSize, &[wg_size, 1, 1]);

    SpirvArtifact::from_builder(
        ep_name.clone(),
        ExecutionModel::GLCompute,
        ep_name,
        [wg_size, 1, 1],
        true,
        false,
        vec![PushConstantField {
            name: "node_count".into(),
            ty: SpirvScalarTy::U32,
            offset: 0,
        }],
        4,
        vec![
            SpirvBindingDesc {
                set: 0,
                binding: 0,
                name: "in_pipeline_keys".into(),
                kind: "storage_buffer:u32".into(),
                read_only: true,
                array_stride: 4,
            },
            SpirvBindingDesc {
                set: 0,
                binding: 1,
                name: "out_batch_ids".into(),
                kind: "storage_buffer:u32".into(),
                read_only: false,
                array_stride: 4,
            },
            SpirvBindingDesc {
                set: 0,
                binding: 2,
                name: "out_sg_counts".into(),
                kind: "storage_buffer:u32".into(),
                read_only: false,
                array_stride: 4,
            },
        ],
        &m,
        started,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::{run_spirv_val, validate_spirv16_binary};

    #[test]
    fn vur_z_011_subgroup_batch_coalesce_spirv16_passes_khronos_spirv_val() {
        let art = emit_vurosoa2_subgroup_batch_coalesce_compute(64);
        let summary = validate_spirv16_binary(&art.bytes).expect("internal SPIR-V 1.6 check");
        assert_eq!(summary.version, crate::spv::SPIRV_VERSION_1_6);
        assert!(art.bytes.len() / 4 >= 120);
        // Live Khronos spirv-val --target-env vulkan1.4 verification
        if let Err(e) = run_spirv_val(&art.bytes, "vur_z_011_subgroup_coalesce", "vulkan1.4") {
            panic!("Khronos spirv-val rejected subgroup batch coalescer SPIR-V 1.6: {}", e);
        }
    }
}
