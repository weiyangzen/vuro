// SPDX-License-Identifier: Apache-2.0
//! Ring-0 Pure-Rust General `VuroHIR v1.5 -> WebGPU WGSL` Backend.
//!
//! Zero external crates.io dependencies (local `vuro_v15_unified` and
//! `linear_contract_checker` only), `< 50 ms` zero-LLVM compilation, and
//! `wasm32-unknown-unknown` portable for browser WebGPU compilation.

pub mod emit_wgsl;
pub mod validator;

pub use emit_wgsl::{
    emit_wgsl, emit_wgsl_for_fn, emit_wgsl_with_options, sanitize_wgsl_ident, EmitOptions,
    UniformValue, WgslAccess, WgslArtifact, WgslBindingDesc, WgslBindingKind, WgslEntryKind,
    WgslEntryPoint, WgslError, WgslScalarTy, WgslUniformField, MAX_WGSL_WORKGROUP_SIZE,
};
pub use validator::{
    eval_wgsl_bindings, finalize_reduce_partials, validate_artifact, validate_wgsl, SimValue,
    ValidationError, ValidationReport, WgslBufferData, WgslSimResult,
};

use vuro_v15_unified::{compile_source, Diagnostic};

/// Compile Vuro v1.5 `.vuro` source text through the unified frontend, linear contract checker,
/// general `VuroHIR -> WGSL` emitter, and strict WGSL structural/barrier validator.
pub fn compile_source_to_wgsl(src: &str) -> Result<WgslArtifact, Vec<WgslError>> {
    let hir = compile_source(src).map_err(map_frontend_diags)?;
    let artifact = emit_wgsl(&hir)?;
    validate_artifact(&artifact).map_err(|ves| {
        ves.into_iter()
            .map(|ve| WgslError::UnsupportedConstruct {
                fn_name: artifact.module_name.clone(),
                detail: format!("internal WGSL validation failed: {}", ve),
                line: 0,
                col: 0,
                fix_hint: "Report emitter validation mismatch.".into(),
            })
            .collect::<Vec<_>>()
    })?;
    Ok(artifact)
}

/// Compile a single named `@shader` entry point from Vuro v1.5 `.vuro` source text to WGSL.
pub fn compile_source_to_wgsl_for_fn(src: &str, entry_name: &str) -> Result<WgslArtifact, Vec<WgslError>> {
    let hir = compile_source(src).map_err(map_frontend_diags)?;
    let artifact = emit_wgsl_for_fn(&hir, entry_name)?;
    validate_artifact(&artifact).map_err(|ves| {
        ves.into_iter()
            .map(|ve| WgslError::UnsupportedConstruct {
                fn_name: entry_name.into(),
                detail: format!("internal WGSL validation failed: {}", ve),
                line: 0,
                col: 0,
                fix_hint: "Report emitter validation mismatch.".into(),
            })
            .collect::<Vec<_>>()
    })?;
    Ok(artifact)
}

fn map_frontend_diags(diags: Vec<Diagnostic>) -> Vec<WgslError> {
    diags
        .into_iter()
        .map(|d| {
            if d.code == "E_SHADER_FORBIDDEN_EFFECT" {
                if d.message.contains("allocate") || d.message.contains("resize") || d.message.contains("Pool") {
                    WgslError::HeapAllocInShader {
                        fn_name: "<shader>".into(),
                        detail: d.message,
                        line: d.line,
                        col: d.col,
                        fix_hint: d
                            .fix_hint
                            .unwrap_or_else(|| "Pre-allocate buffers on host and pass them to `@shader`.".into()),
                    }
                } else {
                    WgslError::ForbiddenEffectInShader {
                        fn_name: "<shader>".into(),
                        detail: d.message,
                        line: d.line,
                        col: d.col,
                        fix_hint: d
                            .fix_hint
                            .unwrap_or_else(|| "Use `effect(pure)` inside `@shader` kernels.".into()),
                    }
                }
            } else {
                WgslError::FrontendError {
                    code: d.code,
                    message: d.message,
                    line: d.line,
                    col: d.col,
                    fix_hint: d.fix_hint,
                }
            }
        })
        .collect()
}
