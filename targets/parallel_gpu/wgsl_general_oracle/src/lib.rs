// SPDX-License-Identifier: Apache-2.0
//! Ring-1 Headless WebGPU (`wgpu` / Metal) Differential Oracle & Fair WGSL Benchmark (`GPU-005`).
//!
//! Executes general `.vuro -> .wgsl` compute shaders dynamically emitted by `wgsl_backend`
//! (`PLT-033`, zero hardcoded templates) on real Apple Metal / WebGPU hardware, certifies
//! `WGSL_GPU == RefEval` differential parity across 30+ randomized pure-array Auto-SoA,
//! reduction, fused, stencil, and atomic workloads, and benchmarks `.vuro -> WGSL` strictly
//! against idiomatic hand-written WGSL using ABBA/BAAB interleaved ordering.

pub mod diff_oracle;
pub mod fair_bench;
pub mod wgpu_runner;

use serde::{Deserialize, Serialize};
use wgsl_backend::{compile_source_to_wgsl, WgslError};

use crate::diff_oracle::{verify_tamper_detection, OracleSummary};
use crate::fair_bench::FairBenchSuiteReport;
use crate::wgpu_runner::{GpuAdapterInfo, GpuContext};

pub const DEFAULT_ORACLE_SEED: u64 = 0x5655_524F_0000_0005;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NegativeProbesReport {
    pub tamper_detected: bool,
    pub tamper_detail: String,
    pub invalid_wgsl_rejected: bool,
    pub invalid_wgsl_detail: String,
    pub f64_shader_rejected: bool,
    pub io_shader_rejected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullOracleReceipt {
    pub schema: String,
    pub blueprint_item: String,
    pub host_os: String,
    pub host_arch: String,
    pub adapter: GpuAdapterInfo,
    pub negative_probes: NegativeProbesReport,
    pub differential_oracle: Option<OracleSummary>,
    pub fair_benchmark: Option<FairBenchSuiteReport>,
}

/// Run adversarial negative probes proving live GPU validation, tamper detection, and compiler guards.
pub fn run_negative_probes(ctx: &GpuContext) -> Result<NegativeProbesReport, String> {
    let tamper_detail = verify_tamper_detection(ctx)?;
    let bad_wgsl = "@compute @workgroup_size(64, 1, 1) fn broken() { let x: f64 = 1.0; }";
    let invalid_wgsl_detail = ctx.verify_wgsl_rejected(bad_wgsl, "broken")?;

    let f64_src = "module neg::f64; @shader(workgroup = 64) fn k(inout xs: Slice<f64>) -> void effect(pure) { for i in 0..xs.len() { xs[i] = xs[i] + 1.0; } }";
    let f64_rejected = compile_source_to_wgsl(f64_src)
        .err()
        .map(|es| es.iter().any(|e| matches!(e, WgslError::UnsupportedF64InWgsl { .. })))
        .unwrap_or(false);

    let io_src = "module neg::io; @shader(workgroup = 64) fn k(inout xs: Slice<f32>) -> void effect(io) { for i in 0..xs.len() { xs[i] = 0.0f32; } }";
    let io_rejected = compile_source_to_wgsl(io_src)
        .err()
        .map(|es| es.iter().any(|e| matches!(e, WgslError::ForbiddenEffectInShader { .. })))
        .unwrap_or(false);

    if !f64_rejected || !io_rejected {
        return Err(format!(
            "compiler negative guards failed: f64_rejected={f64_rejected}, io_rejected={io_rejected}"
        ));
    }

    Ok(NegativeProbesReport {
        tamper_detected: true,
        tamper_detail,
        invalid_wgsl_rejected: true,
        invalid_wgsl_detail,
        f64_shader_rejected: f64_rejected,
        io_shader_rejected: io_rejected,
    })
}
