// SPDX-License-Identifier: Apache-2.0
//! Ring-0 Unified `Vuro v1.5` CLI & `<1.5 MiB` Gzipped `wasm32-unknown-unknown` Browser Compiler.
//!
//! Links the real `vuro_v15_unified` frontend, `linear_contract_checker`,
//! `vuro_v15_codegen` (Tier C1 Wasm32 + `.d.ts` + `VRB2`, Tier C2 ISO C11 / N-API v8),
//! and `wgsl_backend` (`VuroHIR -> WebGPU WGSL`) with `0` external crates.io dependencies.

pub mod fmt;
pub mod pipeline;
pub mod wasm_abi;

/// Unified compiler & CLI semantic version.
pub const VURO_VERSION: &str = "1.6.0";

pub use fmt::format_source;
#[cfg(feature = "webgl2-simd")]
pub use pipeline::{compile_glsl300_source, compile_simd_wasm};
pub use pipeline::{
    check_vuro_json, compile_c11_source, compile_wasm_bundle, compile_wgsl_source, eval_ref_fn,
    verify_ir_json, EvalSummary,
};
