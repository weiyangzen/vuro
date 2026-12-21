// SPDX-License-Identifier: Apache-2.0
//! Ring-0 Unified Two-Tier Codegen Backends for `Vuro v1.6`:
//! - Tier C1: Zero-LLVM Pure-Rust `Wasm32` & `Wasm32-SIMD128` Binary Emitter (`\0asm\x01\x00\x00\x00`) + `.d.ts`
//! - Tier C2: Portable Zero-UB ISO C11 Emitter + Perceus Drop + Inline Zero-`node-gyp` N-API v8 Linker
//! - Reconciled `112B VRB2` + `148B` Ed25519-Signed `VEAT` `.zpk` Packager & `SubpageCage` Verifier (`VUR-Z-015`)
//!
//! `0` external crates.io dependencies; `rlib` compiles cleanly to `wasm32-unknown-unknown`.

pub mod c11_emit;
pub mod dts_emit;
pub mod layout;
pub mod napi_link;
pub mod perceus_drop;
pub mod vrb2;
pub mod vrb2_veat;
pub mod wasm32_emit;
pub mod wasm32_simd128;
pub mod wasm_math;
pub mod zpk_cli;

pub use c11_emit::{c_fn_name, c_type, emit_c11, C11Artifact};
pub use dts_emit::{emit_napi_dts, emit_wasm_dts};
pub use layout::{CodegenStats, EnumLayout, FieldLayout, LayoutTable, ProofIndex, StructLayout, VariantLayout, WasmValType};
pub use napi_link::{emit_napi_c11_source, emit_windows_napi_def, C11BuildProfile, NapiSourceArtifact, VURO_NAPI_MIN_H};
#[cfg(not(target_arch = "wasm32"))]
pub use napi_link::{compile_c11_executable, compile_napi_addon, compile_napi_addon_with_options, NapiLinkOptions, NativeBuildReceipt};
pub use perceus_drop::{analyze_module_perceus, emit_c11_with_perceus, ModulePerceusPlan, PerceusC11Artifact};
pub use vrb2::{
    derive_capabilities, pack_vrb2, sha256, sha256_slices, to_hex, unpack_and_verify_vrb2,
    Vrb2Error, Vrb2Verified, CAP_EXTERN_IMPORT, CAP_IO, CAP_NAPI_EXPORT, CAP_PURE, CAP_SHADER,
    LEGACY_VMOD_MAGIC, TARGET_ISA_WASM32_MVP, VRB2_HEADER_LEN, VRB2_MAGIC, VRB2_VERSION,
    WASM_MAGIC_VERSION,
};
pub use vrb2_veat::{
    ct_eq, ed25519_public_key, ed25519_sign, ed25519_verify, format_sri_sha384,
    pack_reconciled_vrb2, unpack_and_verify_reconciled_vrb2, HostcallError, PackSpec,
    PooledSandboxInstance, TargetIsa, TierS2HostPool, VeatRecord, VerifiedVrb2Veat,
    Vrb2Header112, Vrb2VeatError, ZBusHostcallOp, ZBusRingDesc64, ED25519_PUBKEY_LEN,
    ED25519_SIG_LEN, TIER_S2_MAX_MEMORY_BYTES, TIER_S2_MIN_MEMORY_BYTES, VEAT_FIXED_LEN,
    VEAT_MAGIC, VEAT_MIN_TRAILER_LEN_148, VRB2_HEADER_LEN_112, VRB2_SIGNING_DOMAIN,
    VRB_FLAG_CAPABILITY_SIGNED, VRB_FLAG_HAS_DWARF, VRB_FLAG_HAS_SOURCEMAP, VRB_FLAG_ZCAP32_EXT,
    ZBUS_SLOT_ALIGN, ZCAP32_VALID_MASK, ZCAP_ALLOC, ZCAP_AUDIO, ZCAP_CAMERA, ZCAP_CLOCK,
    ZCAP_GPU_SPIRV, ZCAP_IO, ZCAP_NET, ZCAP_UI_VUROSOA2, ZCAP_ZBUS_MEMFD, ZCAP_ZBUS_RECV,
    ZCAP_ZBUS_SEND,
};
pub use wasm32_emit::{emit_wasm32, WasmArtifact, WasmEmitOptions};
pub use wasm32_simd128::{emit_wasm32_simd128, FreelistConfig, WasmSimd128Artifact};
pub use zpk_cli::{
    derive_zpk_pubkey_hex, pack_zpk, run_zpk_cli, verify_zpk, ZpkPackReport, ZpkPackRequest,
    ZpkVerifyReport, ZpkVerifyRequest,
};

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
pub struct WasmSimd128CompileOutput {
    pub module: HirModule,
    pub report: CheckReport,
    pub wasm: WasmSimd128Artifact,
    pub vrb2_veat: Vec<u8>,
    pub emit_us: u64,
}

impl WasmSimd128CompileOutput {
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

/// Compile Vuro v1.6 source end-to-end into Tier-S2 `Wasm32-SIMD128` (`VUR-Z-009`) wrapped in
/// a reconciled `112B VRB2` + `148B` Ed25519-signed `VEAT` envelope (`VUR-Z-007`).
pub fn compile_to_wasm_simd128(
    src: &str,
    cfg: FreelistConfig,
    zcap_mask: u32,
    ed25519_seed: Option<&[u8; 32]>,
) -> Result<WasmSimd128CompileOutput, String> {
    let module = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let report = check_module(&module);
    if !report.is_ok() {
        return Err(report.to_json());
    }
    let t0 = start_timer();
    let wasm = emit_wasm32_simd128(Some(&module), cfg)?;
    let emit_us = elapsed_us(t0);
    let meta = format!(
        "{{\"module\":\"{}\",\"tier\":\"wasm32-simd128\",\"simd128_ops\":{},\"min_pages\":{},\"max_pages\":{}}}",
        module.name, wasm.simd128_ops_emitted, wasm.min_pages, wasm.max_pages
    );
    let vrb2_veat = pack_reconciled_vrb2(&PackSpec {
        target_isa: TargetIsa::Wasm32MvpSimd,
        zcap_mask,
        payload: &wasm.bytes,
        metadata: meta.as_bytes(),
        sourcemap: b"",
        has_dwarf: false,
        canonical_veat_text: "",
        ed25519_seed,
    })
    .map_err(|e| e.to_string())?;
    Ok(WasmSimd128CompileOutput { module, report, wasm, vrb2_veat, emit_us })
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
