// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Direct Cranelift Native Machine-Code AOT Backend (`V2-AOT-01`).
//!
//! Lowers monomorphized Vuro `v2.0` HIR (`vuro_v20_generics`) and stackless `async` FSMs
//! (`vuro_v20_async`) directly into Cranelift CLIF IR -> real Mach-O / PE-COFF / ELF64
//! object files and host executables with ZERO `cc`/`clang` compiler invocations.

pub mod linker;
pub mod lower_async;
pub mod lower_hir;
pub mod runtime;
pub mod target;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use cranelift_object::{ObjectBuilder, ObjectModule, ObjectProduct};
use linear_contract_checker::{check_module, CheckReport};
use vuro_v15_codegen::CodegenStats;
use vuro_v15_unified::{compile_source, diagnostics_to_json, verify_hir_module, HirModule};
use vuro_v20_async::{lower_async_source, LoweredAsyncModule};
use vuro_v20_generics::{compile_v2_generics, MonomorphOutput};

pub use linker::{
    archive_static_library, cc_invocations_total, link_executable, link_shared_library, LinkReceipt,
};
pub use lower_async::{emit_async_fsms, CompiledAsyncFsmIds, FSM_STATE_CANCELLED, FSM_STATE_COMPLETED};
pub use lower_hir::{
    hir_to_cl_type, lower_hir_module, native_symbol_name, CompiledFnMeta, CompiledLineMapping,
    EntryHarness, LoweredObjectStats, SymbolStyle,
};
pub use runtime::RuntimeFns;
pub use target::{build_isa, verify_object_header, NativeTarget, OptLevel, VerifiedObjectHeader};

/// Options controlling Cranelift native AOT compilation.
#[derive(Debug, Clone)]
pub struct NativeCompileOptions {
    pub target: NativeTarget,
    pub opt_level: OptLevel,
    pub enable_avx2: bool,
    pub symbol_style: SymbolStyle,
    pub verify_ir: bool,
    pub emit_io_writers: bool,
    pub harness: EntryHarness,
}

impl Default for NativeCompileOptions {
    fn default() -> Self {
        Self {
            target: NativeTarget::host(),
            opt_level: OptLevel::Speed,
            enable_avx2: true,
            symbol_style: SymbolStyle::Prefixed,
            verify_ir: true,
            emit_io_writers: true,
            harness: EntryHarness::None,
        }
    }
}

/// Complete compiled object product prior to serialization (allows attaching DWARF/CodeView sections).
pub struct CompiledObjectProduct {
    pub product: ObjectProduct,
    pub target: NativeTarget,
    pub stats: LoweredObjectStats,
    pub report: CheckReport,
    pub compile_ms: f64,
    pub async_fsms: Vec<CompiledAsyncFsmIds>,
}

/// Serialized native object bytes + verified header + telemetry.
#[derive(Debug, Clone)]
pub struct NativeObjectArtifact {
    pub bytes: Vec<u8>,
    pub header: VerifiedObjectHeader,
    pub stats: CodegenStats,
    pub compiled_fns: Vec<CompiledFnMeta>,
    pub compile_ms: f64,
    pub cc_invocations: usize,
}

/// End-to-end native executable build artifact (0 `cc`/`clang` invocations).
#[derive(Debug, Clone)]
pub struct NativeExecutableArtifact {
    pub exe_path: PathBuf,
    pub obj_path: PathBuf,
    pub object: NativeObjectArtifact,
    pub link: LinkReceipt,
    pub total_ms: f64,
}

/// Parse & lower Vuro source (supporting both v2.0 generics/traits/associated types and v1.5/v1.6 HIR).
pub fn parse_and_lower_vuro_hir(src: &str) -> Result<(HirModule, Option<MonomorphOutput>), String> {
    if let Ok(mono) = compile_v2_generics(src) {
        verify_hir_module(&mono.hir).map_err(|ds| diagnostics_to_json(&ds))?;
        let hir = mono.hir.clone();
        return Ok((hir, Some(mono)));
    }
    let hir = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    verify_hir_module(&hir).map_err(|ds| diagnostics_to_json(&ds))?;
    Ok((hir, None))
}

/// Lower a typed `HirModule` (plus optional lowered async FSMs) into a Cranelift `ObjectProduct`.
pub fn compile_hir_to_product(
    module_name: &str,
    hir: &HirModule,
    async_mod: Option<&LoweredAsyncModule>,
    opts: &NativeCompileOptions,
) -> Result<CompiledObjectProduct, String> {
    let t0 = Instant::now();
    let report = check_module(hir);
    if !report.is_ok() {
        return Err(report.to_json());
    }
    let isa = build_isa(opts.target, opts.opt_level, opts.enable_avx2)?;
    let builder = ObjectBuilder::new(isa, module_name, cranelift_module::default_libcall_names())
        .map_err(|e| format!("ObjectBuilder::new: {e}"))?;
    let mut obj_module = ObjectModule::new(builder);
    let rt = RuntimeFns::declare_and_emit(&mut obj_module, opts.target, opts.emit_io_writers)?;
    let stats = lower_hir_module(
        &mut obj_module,
        hir,
        &rt,
        Some(&report),
        opts.symbol_style,
        opts.verify_ir,
        &opts.harness,
    )?;
    let async_fsms = if let Some(am) = async_mod {
        emit_async_fsms(&mut obj_module, am, opts.verify_ir)?
    } else {
        Vec::new()
    };
    let product = obj_module.finish();
    let compile_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(CompiledObjectProduct {
        product,
        target: opts.target,
        stats,
        report,
        compile_ms,
        async_fsms,
    })
}

/// Compile Vuro v2.0 source directly to verified Mach-O / PE-COFF / ELF64 object bytes.
pub fn compile_v2_to_object(
    src: &str,
    opts: &NativeCompileOptions,
) -> Result<NativeObjectArtifact, String> {
    let (hir, _) = parse_and_lower_vuro_hir(src)?;
    compile_hir_to_object(&hir, None, opts)
}

/// Compile `HirModule` (and optional `LoweredAsyncModule`) directly to verified object bytes.
pub fn compile_hir_to_object(
    hir: &HirModule,
    async_mod: Option<&LoweredAsyncModule>,
    opts: &NativeCompileOptions,
) -> Result<NativeObjectArtifact, String> {
    let compiled = compile_hir_to_product(&hir.name, hir, async_mod, opts)?;
    let bytes = compiled
        .product
        .emit()
        .map_err(|e| format!("emit object {}: {e}", opts.target.triple_str()))?;
    let header = verify_object_header(opts.target, &bytes)?;
    Ok(NativeObjectArtifact {
        bytes,
        header,
        stats: compiled.stats.codegen_stats,
        compiled_fns: compiled.stats.compiled_fns,
        compile_ms: compiled.compile_ms,
        cc_invocations: 0,
    })
}

/// Compile a standalone stackless `async` Vuro source module directly to a verified native `.o`.
pub fn compile_async_source_to_object(
    async_src: &str,
    target: NativeTarget,
    verify_ir: bool,
) -> Result<(NativeObjectArtifact, Vec<CompiledAsyncFsmIds>), String> {
    let t0 = Instant::now();
    let lowered = lower_async_source(async_src).map_err(|ds| diagnostics_to_json(&ds))?;
    let isa = build_isa(target, OptLevel::Speed, true)?;
    let builder = ObjectBuilder::new(isa, lowered.module_name.as_str(), cranelift_module::default_libcall_names())
        .map_err(|e| format!("ObjectBuilder: {e}"))?;
    let mut obj_module = ObjectModule::new(builder);
    let fsms = emit_async_fsms(&mut obj_module, &lowered, verify_ir)?;
    let product = obj_module.finish();
    let bytes = product.emit().map_err(|e| format!("emit async obj: {e}"))?;
    let header = verify_object_header(target, &bytes)?;
    let compile_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok((
        NativeObjectArtifact {
            bytes,
            header,
            stats: CodegenStats {
                emitted_functions: fsms.len() * 3,
                ..CodegenStats::default()
            },
            compiled_fns: Vec::new(),
            compile_ms,
            cc_invocations: 0,
        },
        fsms,
    ))
}

/// Compile Vuro v2.0 source directly to a runnable native host executable with ZERO `cc`/`clang` calls.
pub fn compile_v2_to_executable(
    src: &str,
    entry_fn: &str,
    out_exe: &Path,
    target: NativeTarget,
) -> Result<NativeExecutableArtifact, String> {
    let t0 = Instant::now();
    let opts = NativeCompileOptions {
        target,
        opt_level: OptLevel::Speed,
        enable_avx2: true,
        symbol_style: SymbolStyle::Prefixed,
        verify_ir: true,
        emit_io_writers: true,
        harness: EntryHarness::SinglePrint {
            fn_name: entry_fn.to_string(),
        },
    };
    let obj_art = compile_v2_to_object(src, &opts)?;
    let obj_path = out_exe.with_extension("o");
    if let Some(parent) = obj_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    fs::write(&obj_path, &obj_art.bytes)
        .map_err(|e| format!("write {}: {e}", obj_path.display()))?;
    let link = link_executable(&[obj_path.as_path()], out_exe, target)?;
    let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(NativeExecutableArtifact {
        exe_path: out_exe.to_path_buf(),
        obj_path,
        object: obj_art,
        link,
        total_ms,
    })
}

/// 50-module native compilation benchmark (`< 200 ms` SLO in V2-AOT-01).
#[derive(Debug, Clone)]
pub struct Bench50Receipt {
    pub modules_compiled: usize,
    pub total_functions: usize,
    pub total_object_bytes: usize,
    pub total_ms: f64,
    pub cc_invocations: usize,
}

pub fn run_50_module_native_benchmark(target: NativeTarget) -> Result<Bench50Receipt, String> {
    let mut modules = Vec::with_capacity(50);
    for i in 0..50usize {
        let src = format!(
            "module bench::m{i};\n\
             struct Vec2_{i} {{ x: f32, y: f32 }}\n\
             fn step_{i}(a: i32, b: i32) -> i32 effect(pure) {{\n\
                 let mut acc = a + {k};\n\
                 for j in 0..8 {{\n\
                     acc = acc + (b ^ j);\n\
                 }}\n\
                 return acc;\n\
             }}\n\
             fn dot_{i}(v: Vec2_{i}, s: f32) -> f32 effect(pure) {{\n\
                 return v.x * s + v.y * s;\n\
             }}\n",
            i = i,
            k = (i as i32) + 1
        );
        let (hir, _) = parse_and_lower_vuro_hir(&src)?;
        modules.push(hir);
    }

    let isa = build_isa(target, OptLevel::Speed, false)?;
    let t0 = Instant::now();
    let mut total_bytes = 0usize;
    let mut total_fns = 0usize;
    for (idx, hir) in modules.iter().enumerate() {
        let builder = ObjectBuilder::new(
            isa.clone(),
            format!("bench_m{idx}"),
            cranelift_module::default_libcall_names(),
        )
        .map_err(|e| format!("ObjectBuilder: {e}"))?;
        let mut obj_module = ObjectModule::new(builder);
        let rt = RuntimeFns::declare_and_emit(&mut obj_module, target, false)?;
        let st = lower_hir_module(
            &mut obj_module,
            hir,
            &rt,
            None,
            SymbolStyle::Prefixed,
            false,
            &EntryHarness::None,
        )?;
        let bytes = obj_module
            .finish()
            .emit()
            .map_err(|e| format!("emit m{idx}: {e}"))?;
        total_bytes += bytes.len();
        total_fns += st.codegen_stats.emitted_functions;
    }
    let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(Bench50Receipt {
        modules_compiled: modules.len(),
        total_functions: total_fns,
        total_object_bytes: total_bytes,
        total_ms,
        cc_invocations: 0,
    })
}
