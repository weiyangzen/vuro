// SPDX-License-Identifier: Apache-2.0
//! Ring-0 Pure-Rust Direct Vulkan **SPIR-V 1.6** Binary Shader Emitter (`VUR-Z-008`).
//!
//! Zero external crates (`vuro_v15_unified` & `linear_contract_checker` path deps only).
//! Emits little-endian SPIR-V 1.6 (`magic=0x07230203`, `version=0x00010600`) for:
//! - `Vertex` (64B-aligned `std430` `VUROSOA2` instanced UI quads + OLED cutout/AOD push constants)
//! - `Fragment` (sampled 2D textures, alpha blending, analytical rounded-rect UI SDF)
//! - `GLCompute` (general VuroHIR `@shader` Auto-SoA/Slice/SharedSlice/PushConstant + `GroupNonUniform` subgroups)

pub mod graphics;
pub mod hir_lower;
pub mod spv;
pub mod subgroup_coalesce;
pub mod verify;

pub use graphics::{
    emit_rounded_rect_sdf_fragment, emit_subgroup_reduce_compute, emit_textured_alpha_fragment,
    emit_vurosoa2_instanced_vertex, emit_vurosoa2_std430_compute, VUROSOA2_GPU_NODE_STRIDE,
};
pub use hir_lower::{
    emit_spirv16_fn, emit_spirv16_for_name, emit_spirv16_module, PushConstantField, SpirvArtifact,
    SpirvBindingDesc, SpirvError, SpirvScalarTy, MAX_SPIRV_WORKGROUP_SIZE,
};
pub use spv::{
    BuiltIn, Capability, Decoration, ExecutionMode, ExecutionModel, FunctionBuilder, GlslStd450,
    GroupOperation, Op, Scope, SpvModuleBuilder, StorageClass, SPIRV_MAGIC, SPIRV_VERSION_1_6,
};
pub use subgroup_coalesce::emit_vurosoa2_subgroup_batch_coalesce_compute;
pub use verify::{run_spirv_val, validate_spirv16_binary, SpirvHeaderSummary};

use vuro_v15_unified::compile_source;

/// Compile Vuro `.vuro` source text directly into validated SPIR-V 1.6 `GLCompute` binary artifacts.
pub fn compile_source_to_spirv16(src: &str) -> Result<Vec<SpirvArtifact>, Vec<SpirvError>> {
    let hir = compile_source(src).map_err(|diags| {
        diags
            .into_iter()
            .map(|d| {
                if d.code == "E_SHADER_FORBIDDEN_EFFECT" || d.code == "E_SHARED_NON_ATOMIC_WRITE" {
                    SpirvError::ForbiddenEffect {
                        fn_name: "<shader>".into(),
                        detail: d.message,
                    }
                } else {
                    SpirvError::UnsupportedConstruct {
                        fn_name: "<frontend>".into(),
                        detail: format!("{}: {}", d.code, d.message),
                    }
                }
            })
            .collect::<Vec<_>>()
    })?;
    let arts = emit_spirv16_module(&hir)?;
    for art in &arts {
        validate_spirv16_binary(&art.bytes).map_err(|e| {
            vec![SpirvError::UnsupportedConstruct {
                fn_name: art.name.clone(),
                detail: format!("internal SPIR-V 1.6 binary validation failed: {e}"),
            }]
        })?;
    }
    Ok(arts)
}
