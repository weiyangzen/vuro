// SPDX-License-Identifier: Apache-2.0
//! End-to-end Khronos `spirv-val --target-env vulkan1.3` conformance & adversarial tests
//! for `vuro_spirv16` (`VUR-Z-008`).

use vuro_spirv16::{
    compile_source_to_spirv16, emit_rounded_rect_sdf_fragment, emit_subgroup_reduce_compute,
    emit_textured_alpha_fragment, emit_vurosoa2_instanced_vertex, emit_vurosoa2_std430_compute,
    run_spirv_val, validate_spirv16_binary, Capability, ExecutionModel, SpirvError, SpirvScalarTy,
    SPIRV_MAGIC, SPIRV_VERSION_1_6, VUROSOA2_GPU_NODE_STRIDE,
};
use vuro_v15_unified::ReduceOp;

fn assert_valid_spv16(bytes: &[u8], tag: &str, expected_model: ExecutionModel) {
    let summary = validate_spirv16_binary(bytes).expect("structural SPIR-V 1.6 check");
    assert_eq!(summary.magic, SPIRV_MAGIC);
    assert_eq!(summary.version, SPIRV_VERSION_1_6);
    assert!(summary.capabilities.contains(&(Capability::Shader as u32)));
    assert!(summary.entry_models.contains(&(expected_model as u32)));
    run_spirv_val(bytes, tag, "vulkan1.3").expect("Khronos spirv-val --target-env vulkan1.3");
}

#[test]
fn test_vertex_vurosoa2_instanced_ui_quad() {
    let art = emit_vurosoa2_instanced_vertex();
    assert_eq!(art.execution_model, ExecutionModel::Vertex);
    assert_eq!(art.push_constant_bytes, 32);
    assert_eq!(art.bindings.len(), 1);
    assert_eq!(art.bindings[0].array_stride, VUROSOA2_GPU_NODE_STRIDE);
    assert_valid_spv16(&art.bytes, "vertex_vurosoa2", ExecutionModel::Vertex);
}

#[test]
fn test_fragment_textured_alpha_blending() {
    let art = emit_textured_alpha_fragment();
    assert_eq!(art.execution_model, ExecutionModel::Fragment);
    assert!(art.uses_sampled_image);
    assert!(art.uses_push_constants);
    assert_valid_spv16(&art.bytes, "frag_textured_alpha", ExecutionModel::Fragment);
}

#[test]
fn test_fragment_rounded_rect_ui_sdf() {
    let art = emit_rounded_rect_sdf_fragment();
    assert_eq!(art.execution_model, ExecutionModel::Fragment);
    assert!(art.uses_sampled_image);
    assert_eq!(art.push_constant_bytes, 16);
    assert_valid_spv16(&art.bytes, "frag_rounded_rect_sdf", ExecutionModel::Fragment);
}

#[test]
fn test_compute_vurosoa2_std430_64b_cull() {
    let art = emit_vurosoa2_std430_compute(64);
    assert_eq!(art.execution_model, ExecutionModel::GLCompute);
    assert_eq!(art.local_size, [64, 1, 1]);
    assert_eq!(art.bindings[0].array_stride, 64);
    assert_eq!(art.bindings[1].array_stride, 64);
    assert_valid_spv16(&art.bytes, "compute_vurosoa2_cull", ExecutionModel::GLCompute);
}

#[test]
fn test_compute_group_non_uniform_subgroup_reductions() {
    for (op, ty, tag) in [
        (ReduceOp::Sum, SpirvScalarTy::F32, "sg_sum_f32"),
        (ReduceOp::Max, SpirvScalarTy::F32, "sg_max_f32"),
        (ReduceOp::Sum, SpirvScalarTy::I32, "sg_sum_i32"),
        (ReduceOp::Max, SpirvScalarTy::I32, "sg_max_i32"),
        (ReduceOp::Sum, SpirvScalarTy::U32, "sg_sum_u32"),
        (ReduceOp::Max, SpirvScalarTy::U32, "sg_max_u32"),
    ] {
        let art = emit_subgroup_reduce_compute(op, ty, 64);
        assert!(art.uses_subgroups);
        let summary = validate_spirv16_binary(&art.bytes).unwrap();
        assert!(summary.capabilities.contains(&(Capability::GroupNonUniform as u32)));
        assert!(summary.capabilities.contains(&(Capability::GroupNonUniformArithmetic as u32)));
        assert_valid_spv16(&art.bytes, tag, ExecutionModel::GLCompute);
    }
}

#[test]
fn test_vuro_hir_auto_soa_particles_to_spirv16() {
    let src = r#"
module gpu::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }

@shader(workgroup = 64)
fn integrate_particles(inout particles: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {
    for i in 0..particles.len() {
        particles.pos.x[i] = particles.pos.x[i] + particles.vel.x[i] * dt;
        particles.pos.y[i] = particles.pos.y[i] + particles.vel.y[i] * dt;
        particles.pos.z[i] = particles.pos.z[i] + particles.vel.z[i] * dt;
        particles.vel.z[i] = particles.vel.z[i] * damping;
    }
}
"#;
    let arts = compile_source_to_spirv16(src).expect("particle HIR -> SPIR-V 1.6");
    assert_eq!(arts.len(), 1);
    assert_eq!(arts[0].bindings.len(), 7);
    assert_valid_spv16(&arts[0].bytes, "hir_particles", ExecutionModel::GLCompute);
}

#[test]
fn test_vuro_hir_axpy_branch_and_math_intrinsics_to_spirv16() {
    let src = r#"
module gpu::math_axpy;
@shader(workgroup = 128)
fn axpy_math(a: f32, lo: f32, hi: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) {
    for i in 0..x.len() {
        let mut v = a * x[i] + y[i];
        let s = sin(v) + cos(v) + sqrt(abs(v) + 1.0);
        if s < lo {
            v = lo;
        } else {
            v = clamp(s, lo, hi);
        }
        y[i] = mix(v, smoothstep(lo, hi, v), 0.5);
    }
}
"#;
    let arts = compile_source_to_spirv16(src).expect("axpy math HIR -> SPIR-V 1.6");
    assert_eq!(arts.len(), 1);
    assert_valid_spv16(&arts[0].bytes, "hir_axpy_math", ExecutionModel::GLCompute);
}

#[test]
fn test_vuro_hir_shared_atomic_and_nested_loop_to_spirv16() {
    let src = r#"
module gpu::atomic_hist;
@shader(workgroup = 64)
fn atomic_bin(xs: Slice<u32>, bins: SharedSlice<u32>, passes: u32) -> void effect(pure) {
    for i in 0..xs.len() {
        let b = xs[i] & 15;
        let mut p: u32 = 0;
        while p < passes {
            let _old = bins.atomic_add(b, 1);
            p = p + 1;
        }
    }
}
"#;
    let arts = compile_source_to_spirv16(src).expect("atomic HIR -> SPIR-V 1.6");
    assert_eq!(arts.len(), 1);
    assert_valid_spv16(&arts[0].bytes, "hir_atomic_hist", ExecutionModel::GLCompute);
}

#[test]
fn test_vuro_hir_reduce_uses_subgroup_ops() {
    let src = r#"
module gpu::reduce_sg;
@shader(workgroup = 64)
fn sum_energy(xs: Slice<f32>) -> f32 effect(pure) {
    return reduce_sum(xs);
}
"#;
    let arts = compile_source_to_spirv16(src).expect("reduce HIR -> SPIR-V 1.6");
    assert_eq!(arts.len(), 1);
    assert!(arts[0].uses_subgroups);
    assert_valid_spv16(&arts[0].bytes, "hir_reduce_sum", ExecutionModel::GLCompute);
}

#[test]
fn test_negative_shader_forbids_heap_alloc_and_corrupt_binary_rejected() {
    let bad_src = r#"
module gpu::bad;
@shader(workgroup = 64)
fn bad_alloc(n: i64) -> void effect(pure) {
    let _p = Pool<i32>::new(n);
}
"#;
    let errs = compile_source_to_spirv16(bad_src).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, SpirvError::ForbiddenEffect { .. })));

    // Corrupt magic word must fail both built-in structural validator and Khronos spirv-val
    let mut bad_spv = emit_vurosoa2_instanced_vertex().bytes;
    bad_spv[0] ^= 0xFF;
    assert!(validate_spirv16_binary(&bad_spv).is_err());
    assert!(run_spirv_val(&bad_spv, "corrupt_magic", "vulkan1.3").is_err());
}
