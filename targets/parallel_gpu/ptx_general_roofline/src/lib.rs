// SPDX-License-Identifier: Apache-2.0
//! Ring-0 100% General `VuroHIR v1.5 -> CUDA PTX ISA 7.8 (sm_86)` Compiler,
//! `PTX == RefEval` Differential Oracle Generator, and Live RTX 3090 vs CUDA C++
//! Roofline & PCIe H2D/D2H Break-Even Harness (`GPU-006`).
//!
//! Zero external crates.io dependencies (`std` + local Ring-0 workspace crates only),
//! zero `nvcc` invocations for `.vuro -> .ptx`, and zero hardcoded kernel templates.

pub mod emit_ptx;
pub mod rtx3090_bridge;
pub mod workloads;

pub use emit_ptx::{
    emit_ptx, emit_ptx_for_fn, emit_ptx_with_options, EmitOptions, PtxAccess, PtxArtifact,
    PtxEntryKind, PtxEntryPoint, PtxError, PtxParamDesc, PtxParamKind, PtxScalarTy,
    MAX_PTX_WORKGROUP_SIZE, PTX_ISA_VERSION, PTX_TARGET_ARCH,
};
pub use rtx3090_bridge::{
    build_where_vuro_loses_json, run_live_sansha249, stage_rtx3090_bundle, StageManifest,
};
pub use workloads::{
    build_benchmark_suite, build_oracle_suite, eval_workload_ref, finalize_reduce_f32,
    finalize_reduce_i32, finalize_reduce_u32, BenchKernelSpec, KernelArg, RefExpected,
    SplitMix64, WorkloadCategory, WorkloadSpec,
};

use vuro_v15_unified::compile_source;

/// Compile Vuro v1.5 source text directly into CUDA PTX ISA 7.8 (`sm_86`).
pub fn compile_source_to_ptx(src: &str) -> Result<PtxArtifact, Vec<PtxError>> {
    compile_source_to_ptx_with_options(src, None, EmitOptions::default())
}

/// Compile a specific `@shader` entry point from Vuro v1.5 source text into CUDA `sm_86` PTX.
pub fn compile_source_to_ptx_for_fn(
    src: &str,
    entry_name: &str,
) -> Result<PtxArtifact, Vec<PtxError>> {
    compile_source_to_ptx_with_options(src, Some(entry_name), EmitOptions::default())
}

/// Compile Vuro v1.5 source text with explicit compiler / contract / TV options into `sm_86` PTX.
pub fn compile_source_to_ptx_with_options(
    src: &str,
    only_entry: Option<&str>,
    opts: EmitOptions,
) -> Result<PtxArtifact, Vec<PtxError>> {
    let hir = compile_source(src).map_err(|ds| {
        ds.into_iter()
            .map(|d| PtxError::FrontendError {
                code: d.code,
                message: d.message,
                line: d.line,
                col: d.col,
                fix_hint: d.fix_hint,
            })
            .collect::<Vec<_>>()
    })?;
    emit_ptx_with_options(&hir, only_entry, opts)
}
