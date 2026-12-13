// SPDX-License-Identifier: Apache-2.0
//! Ring-1 Honest Profiling-Driven `vuro profile` (V8 `--cpu-prof`) +
//! `oxc_parser` (MIT) Hot-Kernel `vuro adapt` + Zero-`node-gyp` N-API v8 Pipeline.
//!
//! Permanently retires comment-stub transpilation:
//! 1. `v8_profiler`: Executes real `node --cpu-prof` (or parses `.cpuprofile`),
//!    ranks real self/total CPU hotspots (`% self CPU`, `ms`, `file:line`), and
//!    emits honest FFI break-even verdicts (`< 1 KB` / DOM -> `KEEP_IN_JS`;
//!    pure numeric / `Buffer` / `Uint8Array` / `Float32Array` loop `>= 8 KB` with
//!    `>= 5%` self-CPU -> `RECOMMEND_VURO_KERNEL`).
//! 2. `oxc_adapt`: Uses real `oxc_parser` (`SourceType::ts()`) to extract typed TS
//!    signatures, honestly reject dynamic JS (`SKIP_DYNAMIC_JS`), emit compiling
//!    `Vuro v1.5` `@export(napi)` kernels verified via `vuro_v15_unified` +
//!    `vuro_v15_codegen`, compile live `.node` addons (zero `node-gyp`), and
//!    auto-generate `diff_harness.mjs` for bit-exact parity + FFI crossover testing.

pub mod oxc_adapt;
pub mod v8_profiler;

use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

pub use oxc_adapt::{
    adapt_typescript_source, generate_diff_harness_mjs, infer_script_callsite_payloads,
    inspect_source_workloads, AdaptDisposition, AdaptOptions, AdaptReport, AdaptedFunctionReport,
    ExtractedParam, SkipReason, VuroKernelType,
};
pub use v8_profiler::{
    analyze_cpuprofile, analyze_cpuprofile_file, analyze_cpuprofile_json, classify_ffi_breakeven,
    format_profile_table, normalize_v8_url, profile_node_script, resolve_node_binary,
    FfiBreakEvenGuidance, FfiRecommendation, HotspotEntry, HotspotHint, ProfileOptions,
    ProfileReport, V8CallFrame, V8CpuProfile, V8ProfileNode, WorkloadKind,
    FFI_KEEP_JS_MAX_BYTES, FFI_RECOMMEND_MIN_BYTES, HOTSPOT_MIN_SELF_CPU_PCT,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffTierMeasurement {
    pub payload_bytes: usize,
    pub iters: usize,
    pub js_ns_per_call: f64,
    pub napi_ns_per_call: f64,
    pub speedup_x: f64,
    pub parity_sample: String,
    pub verdict: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffKernelMeasurement {
    pub name: String,
    pub body_lowered: bool,
    pub parity_checks: usize,
    pub tiers: Vec<DiffTierMeasurement>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffHarnessResult {
    pub source: String,
    pub addon: String,
    pub parity_ok: bool,
    pub kernels: Vec<DiffKernelMeasurement>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndToEndReceipt {
    pub profile: ProfileReport,
    pub adapt: AdaptReport,
    pub diff_harness: DiffHarnessResult,
    pub output_dir: String,
}

/// Write adapted `.vuro`, `.d.ts`, and `diff_harness.mjs` into `out_dir`, compile the
/// `.node` addon (if not already built), and execute `diff_harness.mjs` live in Node.js!
pub fn materialize_and_verify_harness(
    ts_source_path: &Path,
    out_dir: &Path,
    profile: Option<&ProfileReport>,
    mut opts: AdaptOptions,
    node_bin: Option<&str>,
) -> Result<(AdaptReport, DiffHarnessResult), String> {
    fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let ts_src = fs::read_to_string(ts_source_path)
        .map_err(|e| format!("read {}: {e}", ts_source_path.display()))?;
    let addon_path = out_dir.join("hot_kernels.node");
    let vuro_path = out_dir.join("hot_kernels.vuro");
    let dts_path = out_dir.join("hot_kernels.d.ts");
    let harness_path = out_dir.join("diff_harness.mjs");

    opts.compile_napi_to = Some(addon_path.display().to_string());
    opts.source_file_for_harness = Some(ts_source_path.display().to_string());

    let report = adapt_typescript_source(&ts_src, ts_source_path, profile, &opts)?;
    fs::write(&vuro_path, &report.vuro_source)
        .map_err(|e| format!("write {}: {e}", vuro_path.display()))?;
    fs::write(&dts_path, &report.napi_dts)
        .map_err(|e| format!("write {}: {e}", dts_path.display()))?;
    fs::write(&harness_path, &report.diff_harness_mjs)
        .map_err(|e| format!("write {}: {e}", harness_path.display()))?;

    let diff = run_diff_harness(&harness_path, ts_source_path, &addon_path, node_bin)?;
    Ok((report, diff))
}

/// Execute a generated `diff_harness.mjs` live in Node.js and parse its parity + timing JSON.
pub fn run_diff_harness(
    harness_path: &Path,
    source_path: &Path,
    addon_path: &Path,
    node_bin: Option<&str>,
) -> Result<DiffHarnessResult, String> {
    let node = resolve_node_binary(node_bin);
    let out = Command::new(&node)
        .arg("--no-warnings")
        .arg(harness_path)
        .arg(source_path)
        .arg(addon_path)
        .output()
        .map_err(|e| format!("spawn `{node}` for diff_harness.mjs: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "diff_harness.mjs failed ({}):\nstdout: {}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str::<DiffHarnessResult>(stdout.trim())
        .map_err(|e| format!("parse diff_harness.mjs JSON: {e}\nraw output:\n{stdout}"))
}
