// SPDX-License-Identifier: Apache-2.0
//! Shared Ring-0 compiler pipeline used by both the native `vuro` CLI and the
//! `wasm32-unknown-unknown` browser compiler (`vuro_web_compiler.wasm`).

use linear_contract_checker::{check_module, check_source};
use vuro_v15_codegen::{
    compile_to_c11, compile_to_wasm, C11CompileOutput, WasmCompileOutput, WasmEmitOptions,
};
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::{
    compile_source, diagnostics_to_json, verify_hir_module, EffectKind, EvalConfig, HirModule,
    RefEval, Value,
};
use wgsl_backend::{compile_source_to_wgsl, WgslArtifact};

/// Run unified frontend + linear contract checker and return `(is_ok, json_report)`.
pub fn check_vuro_json(src: &str) -> (bool, String) {
    match check_source(src) {
        Ok(report) => (report.is_ok(), report.to_json()),
        Err(diags) => {
            let json = format!(
                "{{\"status\":\"frontend_error\",\"summary\":{{\"functions_checked\":0,\"total_sites\":0,\"static_proven\":0,\"checked_at_runtime\":0,\"errors\":{}}},\"sites\":[],\"diagnostics\":{}}}",
                diags.len(),
                diagnostics_to_json(&diags),
            );
            (false, json)
        }
    }
}

/// Run full HIR lowering, Auto-SoA inspection, Anti-Cartesian law verification, and linear
/// contract checking; return `(is_ok, structured_json)`.
pub fn verify_ir_json(src: &str) -> (bool, String) {
    let hir = match compile_source(src) {
        Ok(m) => m,
        Err(diags) => {
            let json = format!(
                "{{\"status\":\"frontend_error\",\"anti_cartesian_verified\":false,\"diagnostics\":{}}}",
                diagnostics_to_json(&diags),
            );
            return (false, json);
        }
    };
    let ir_diags = verify_hir_module(&hir).err().unwrap_or_default();
    let anti_cartesian_ok = ir_diags.is_empty();
    let report = check_module(&hir);
    let ok = anti_cartesian_ok && report.is_ok();

    let structs_json: Vec<String> = hir
        .structs
        .iter()
        .map(|s| {
            let cols: Vec<String> = s
                .soa_layout
                .as_ref()
                .map(|l| l.columns.iter().map(|c| format!("\"{}\"", json_escape(&c.path))).collect())
                .unwrap_or_default();
            let row_bytes = s.soa_layout.as_ref().map(|l| l.total_row_bytes).unwrap_or(0);
            format!(
                "{{\"name\":\"{}\",\"soa_columns\":[{}],\"row_bytes\":{}}}",
                json_escape(&s.name),
                cols.join(","),
                row_bytes,
            )
        })
        .collect();

    let fns_json: Vec<String> = hir
        .functions
        .iter()
        .filter(|f| !f.attrs.is_lifted_closure)
        .map(|f| {
            let eff = match f.effect { EffectKind::Pure => "pure", EffectKind::Io => "io" };
            let wg = f.attrs.shader_workgroup.map(|w| w.to_string()).unwrap_or_else(|| "null".into());
            let exp = f
                .attrs
                .export
                .as_ref()
                .map(|e| format!("\"{}\"", json_escape(e)))
                .unwrap_or_else(|| "null".into());
            format!(
                "{{\"name\":\"{}\",\"effect\":\"{}\",\"shader_workgroup\":{},\"export\":{}}}",
                json_escape(&f.name),
                eff,
                wg,
                exp,
            )
        })
        .collect();

    let contract_diags: Vec<String> = report.diagnostics.iter().map(|d| d.to_json()).collect();
    let ir_diags_json: Vec<String> = ir_diags.iter().map(|d| d.to_json()).collect();
    let mut all_diags = ir_diags_json;
    all_diags.extend(contract_diags);

    let json = format!(
        "{{\"status\":\"{}\",\"module\":\"{}\",\"anti_cartesian_verified\":{},\"structs\":[{}],\"functions\":[{}],\"contract_summary\":{},\"diagnostics\":[{}]}}",
        if ok { "ok" } else { "error" },
        json_escape(&hir.name),
        anti_cartesian_ok,
        structs_json.join(","),
        fns_json.join(","),
        report.summary.to_json(),
        all_diags.join(","),
    );
    (ok, json)
}

/// Compile Vuro v1.5 source to Tier C1 Wasm32 + `.d.ts` + executable `\0asm` `VRB2`.
pub fn compile_wasm_bundle(src: &str) -> Result<WasmCompileOutput, String> {
    compile_to_wasm(src, &WasmEmitOptions::default())
}

/// Serialize metadata for a compiled Tier C1 Wasm32 bundle.
pub fn wasm_meta_json(out: &WasmCompileOutput) -> String {
    let exports: Vec<String> = out
        .wasm
        .exported_fns
        .iter()
        .map(|e| format!("\"{}\"", json_escape(e)))
        .collect();
    format!(
        "{{\"status\":\"ok\",\"module\":\"{}\",\"wasm_bytes\":{},\"dts_bytes\":{},\"vrb2_bytes\":{},\"emit_us\":{},\"elided_bounds\":{},\"runtime_bounds\":{},\"static_proven\":{},\"checked_at_runtime\":{},\"exports\":[{}]}}",
        json_escape(&out.module.name),
        out.wasm.bytes.len(),
        out.dts.len(),
        out.vrb2.len(),
        out.emit_us,
        out.wasm.stats.elided_bounds_checks,
        out.wasm.stats.runtime_bounds_checks,
        out.report.summary.static_proven,
        out.report.summary.checked_at_runtime,
        exports.join(","),
    )
}

/// Compile Vuro v1.5 `@shader` source into validated WebGPU WGSL.
pub fn compile_wgsl_source(src: &str) -> Result<WgslArtifact, String> {
    compile_source_to_wgsl(src).map_err(|errs| {
        let items: Vec<String> = errs.iter().map(|e| e.to_json()).collect();
        format!("{{\"status\":\"error\",\"errors\":[{}]}}", items.join(","))
    })
}

/// Compile Vuro v1.6 source into Tier C2 ISO C11.
pub fn compile_c11_source(src: &str) -> Result<C11CompileOutput, String> {
    compile_to_c11(src)
}

/// Compile Vuro v1.6 row-map / `@shader` kernel to Wasm32 SIMD128 or Scalar (auto-infers `wasm-kernel` when interface omitted).
#[cfg(feature = "webgl2-simd")]
pub fn compile_simd_wasm(
    src: &str,
    interface_json: Option<&str>,
    entry_fn: Option<&str>,
    simd: bool,
) -> Result<(Vec<u8>, usize), String> {
    let kernels = vuro_web_ir::compile_auto(src, interface_json, entry_fn)?;
    let k = kernels
        .iter()
        .find(|k| k.stage().is_map())
        .ok_or_else(|| "no `wasm-kernel` or `tf-map` stage found in module/interface".to_string())?;
    let target = if simd { vuro_wasm_simd_opt::Target::Simd128 } else { vuro_wasm_simd_opt::Target::Scalar };
    let art = vuro_wasm_simd_opt::emit(k, target)?;
    Ok((art.wasm, 1))
}

/// Compile Vuro v1.6 graphics stage(s) to validated GLSL ES 3.00 (`#version 300 es`).
#[cfg(feature = "webgl2-simd")]
pub fn compile_glsl300_source(src: &str, interface_json: &str) -> Result<Vec<(String, String, String)>, String> {
    let kernels = vuro_web_ir::compile(src, interface_json)?;
    let mut out = Vec::new();
    let vert = kernels.iter().find(|k| k.stage() == vuro_web_ir::Stage::Vertex);
    let frag = kernels.iter().find(|k| k.stage() == vuro_web_ir::Stage::Fragment);
    if let (Some(v), Some(f)) = (vert, frag) {
        let prog = glsl300_backend::emit_graphics(v, f)?;
        out.push((v.entry().to_string(), "vertex".into(), prog.vertex));
        out.push((f.entry().to_string(), "fragment".into(), prog.fragment));
    }
    for k in &kernels {
        match k.stage() {
            vuro_web_ir::Stage::TfMap => {
                let prog = glsl300_backend::emit_tf(k)?;
                out.push((k.entry().to_string(), "tf-map".into(), prog.vertex));
            }
            vuro_web_ir::Stage::Vertex if frag.is_none() => {
                let (gl, _) = glsl300_backend::emit_stage(k)?;
                out.push((k.entry().to_string(), "vertex".into(), gl));
            }
            vuro_web_ir::Stage::Fragment if vert.is_none() => {
                let (gl, _) = glsl300_backend::emit_stage(k)?;
                out.push((k.entry().to_string(), "fragment".into(), gl));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        return Err("no GLSL ES 3.00 stages (`tf-map`/`vertex`/`fragment`) found in interface".into());
    }
    Ok(out)
}

/// Structured result of evaluating a zero-argument Vuro v1.5 entry function via `RefEval`.
#[derive(Debug, Clone, PartialEq)]
pub struct EvalSummary {
    pub fn_name: String,
    pub value_text: String,
    pub bits_hex: Option<String>,
    pub steps: u64,
}

impl EvalSummary {
    pub fn display_line(&self) -> String {
        match &self.bits_hex {
            Some(hex) => format!("{} {}", self.value_text, hex),
            None => self.value_text.clone(),
        }
    }

    pub fn to_json(&self) -> String {
        let bits = self
            .bits_hex
            .as_ref()
            .map(|h| format!("\"{}\"", json_escape(h)))
            .unwrap_or_else(|| "null".into());
        format!(
            "{{\"status\":\"ok\",\"backend\":\"ref\",\"fn\":\"{}\",\"value\":\"{}\",\"bits_hex\":{},\"steps\":{}}}",
            json_escape(&self.fn_name),
            json_escape(&self.value_text),
            bits,
            self.steps,
        )
    }
}

/// Pick the entry function name for `vuro run` / `vuro build --target native`.
pub fn resolve_entry_fn(hir: &HirModule, requested: Option<&str>) -> Result<String, String> {
    if let Some(name) = requested {
        if hir.find_fn(name).is_some() {
            return Ok(name.to_string());
        }
        return Err(format!("entry function `{}` not found in module `{}`", name, hir.name));
    }
    for candidate in ["main", "run_sim"] {
        if let Some(f) = hir.find_fn(candidate) {
            if f.params.is_empty() {
                return Ok(candidate.to_string());
            }
        }
    }
    if let Some(f) = hir.functions.iter().find(|f| !f.attrs.is_lifted_closure && f.params.is_empty()) {
        return Ok(f.name.clone());
    }
    Err(format!(
        "no zero-argument entry function found in module `{}`; specify `--fn <name>`",
        hir.name
    ))
}

/// Compile, statically verify contracts, and evaluate a zero-argument function using `RefEval`.
pub fn eval_ref_fn(src: &str, requested_fn: Option<&str>) -> Result<EvalSummary, String> {
    let hir = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let report = check_module(&hir);
    if !report.is_ok() {
        return Err(report.to_json());
    }
    let fn_name = resolve_entry_fn(&hir, requested_fn)?;
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let res = ev.call(&fn_name, vec![]).map_err(|e| e.to_string())?;
    let (value_text, bits_hex) = format_value_with_bits(&res.value);
    Ok(EvalSummary { fn_name, value_text, bits_hex, steps: res.steps_used })
}

pub fn format_value_with_bits(v: &Value) -> (String, Option<String>) {
    match v {
        Value::I32(x) => (x.to_string(), None),
        Value::I64(x) => (x.to_string(), None),
        Value::U32(x) => (x.to_string(), None),
        Value::U64(x) => (x.to_string(), None),
        Value::U8(x) => (x.to_string(), None),
        Value::Bool(b) => (if *b { "true".into() } else { "false".into() }, None),
        Value::Void => ("void".into(), None),
        Value::F32(f) => (format!("{}", f), Some(format!("0x{:08x}", f.to_bits()))),
        Value::F64(f) => (format!("{}", f), Some(format!("0x{:016x}", f.to_bits()))),
        Value::Handle { slot, gen } => (format!("Handle(slot={}, gen={})", slot, gen), None),
        Value::Struct { name, fields } => {
            let fs: Vec<String> = fields
                .iter()
                .map(|(k, fv)| format!("{}: {}", k, format_value_with_bits(fv).0))
                .collect();
            (format!("{} {{ {} }}", name, fs.join(", ")), None)
        }
        Value::Enum { name, variant, payload, .. } => {
            if payload.is_empty() {
                (format!("{}::{}", name, variant), None)
            } else {
                let ps: Vec<String> = payload.iter().map(|p| format_value_with_bits(p).0).collect();
                (format!("{}::{}({})", name, variant, ps.join(", ")), None)
            }
        }
        Value::Table(t) => (format!("Table<{}>(len={})", t.struct_name, t.len), None),
        Value::Pool(p) => (format!("Pool(alive={})", p.alive_count), None),
        Value::Slice(xs) => (format!("Slice(len={})", xs.len()), None),
        Value::Buffer(bs) => (format!("Buffer(len={})", bs.len()), None),
        Value::SharedSlice(xs) => (format!("SharedSlice(len={})", xs.len()), None),
    }
}
