// SPDX-License-Identifier: Apache-2.0
//! Ring-0 Unified Two-Tier Codegen Backends for `Vuro v1.5`:
//! - Tier C1: Zero-LLVM Pure-Rust `Wasm32` Binary Emitter (`\0asm\x01\x00\x00\x00`) + `.d.ts`
//! - Tier C2: Portable Zero-UB ISO C11 Emitter + Inline Zero-`node-gyp` N-API v8 Linker
//! - Real Executable `\0asm` `VRB2` Capability Envelope Packer & Verifier
//!
//! `0` external crates.io dependencies; `rlib` compiles cleanly to `wasm32-unknown-unknown`.

pub mod c11_emit;
pub mod dts_emit;
pub mod layout;
pub mod napi_link;
pub mod vrb2;
pub mod vrb2_veat;
pub mod wasm32_emit;
pub mod perceus_drop;
pub mod wasm32_simd128;
pub mod wasm_math;

pub use c11_emit::{c_fn_name, c_type, emit_c11, C11Artifact};
pub use dts_emit::{emit_napi_dts, emit_wasm_dts};
pub use layout::{CodegenStats, EnumLayout, FieldLayout, LayoutTable, ProofIndex, StructLayout, VariantLayout, WasmValType};
pub use napi_link::{emit_napi_c11_source, emit_windows_napi_def, C11BuildProfile, NapiSourceArtifact, VURO_NAPI_MIN_H};
#[cfg(not(target_arch = "wasm32"))]
pub use napi_link::{compile_c11_executable, compile_napi_addon, compile_napi_addon_with_options, NapiLinkOptions, NativeBuildReceipt};
pub use vrb2::{
    derive_capabilities, pack_vrb2, sha256, sha256_slices, to_hex, unpack_and_verify_vrb2,
    Vrb2Error, Vrb2Verified, CAP_EXTERN_IMPORT, CAP_IO, CAP_NAPI_EXPORT, CAP_PURE, CAP_SHADER,
    LEGACY_VMOD_MAGIC, TARGET_ISA_WASM32_MVP, VRB2_HEADER_LEN, VRB2_MAGIC, VRB2_VERSION,
    WASM_MAGIC_VERSION,
};
pub use perceus_drop::{analyze_module_perceus, emit_c11_with_perceus, ModulePerceusPlan, PerceusC11Artifact};
pub use wasm32_emit::{emit_wasm32, WasmArtifact, WasmEmitOptions};
pub use wasm32_simd128::{emit_wasm32_simd128, FreelistConfig, WasmSimd128Artifact};

use linear_contract_checker::{check_module, CheckReport};
use vuro_v15_unified::{compile_source, diagnostics_to_json, HirModule};

#[cfg(not(target_arch = "wasm32"))]
fn start_timer() -> std::time::Instant { std::time::Instant::now() }
#[cfg(not(target_arch = "wasm32"))]
fn elapsed_us(t: std::time::Instant) -> u64 { t.elapsed().as_micros() as u64 }
#[cfg(target_arch = "wasm32")]
fn start_timer() -> () {}
#[cfg(target_arch = "wasm32")]
fn elapsed_us(_t: ()) -> u64 { 0 }

#[derive(Debug, Clone)]
pub struct WasmCompileOutput {
    pub module: HirModule,
    pub report: CheckReport,
    pub wasm: WasmArtifact,
    pub dts: String,
    pub vrb2: Vec<u8>,
    pub emit_us: u64,
}

impl WasmCompileOutput {
    pub fn emit_ms(&self) -> f64 { self.emit_us as f64 / 1000.0 }
}

#[derive(Debug, Clone)]
pub struct C11CompileOutput {
    pub module: HirModule,
    pub report: CheckReport,
    pub c11: C11Artifact,
    pub emit_us: u64,
}

impl C11CompileOutput {
    pub fn emit_ms(&self) -> f64 { self.emit_us as f64 / 1000.0 }
}

/// Compile Vuro v1.5 source end-to-end: frontend -> linear contract checker -> Tier C1 Wasm32 + `.d.ts` + `VRB2`.
pub fn compile_to_wasm(src: &str, opts: &WasmEmitOptions) -> Result<WasmCompileOutput, String> {
    let module = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let report = check_module(&module);
    if !report.is_ok() {
        return Err(report.to_json());
    }
    let t0 = start_timer();
    let wasm = emit_wasm32(&module, Some(&report), opts)?;
    let emit_us = elapsed_us(t0);
    let dts = emit_wasm_dts(&module, &wasm.exported_fns);
    let vrb2 = pack_vrb2(&module, &wasm).map_err(|e| e.to_string())?;
    Ok(WasmCompileOutput { module, report, wasm, dts, vrb2, emit_us })
}

/// Compile Vuro v1.5 source end-to-end: frontend -> linear contract checker -> Tier C2 ISO C11.
pub fn compile_to_c11(src: &str) -> Result<C11CompileOutput, String> {
    let module = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let report = check_module(&module);
    if !report.is_ok() {
        return Err(report.to_json());
    }
    let t0 = start_timer();
    let c11 = emit_c11(&module, Some(&report))?;
    let emit_us = elapsed_us(t0);
    Ok(C11CompileOutput { module, report, c11, emit_us })
}
