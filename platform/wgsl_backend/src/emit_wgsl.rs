// SPDX-License-Identifier: Apache-2.0
//! General Ring-0 `VuroHIR v1.5 -> WebGPU WGSL` Compute Shader Compiler.
//! Lowers arbitrary `@shader(workgroup = N)` Vuro v1.5 HIR functions, pure helpers,
//! Auto-SoA `Table<T>` columns, `Slice<T>`, `SharedSlice<T>`, and associative
//! workgroup reductions (`reduce_sum`, `reduce_max`) directly to `.wgsl` (`0` templates).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::{self, Write as _};

use linear_contract_checker::{check_module, Severity};
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::{
    BinOp, EffectKind, HirExpr, HirExprKind, HirFn, HirMatchArm, HirModule, HirParam, HirPattern,
    HirStmt, HirType, MathOp, PrimType, ReduceOp, Span, UnaryOp,
};

pub const MAX_WGSL_WORKGROUP_SIZE: u32 = 256;
const F64_HINT: &str = "Use f32 inside @shader kernels for universal WebGPU compatibility";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WgslScalarTy { F32, I32, U32, Bool }

impl WgslScalarTy {
    pub fn from_prim(p: PrimType) -> Option<Self> {
        match p { PrimType::F32 => Some(Self::F32), PrimType::I32 => Some(Self::I32), PrimType::U32 => Some(Self::U32), PrimType::Bool => Some(Self::Bool), _ => None }
    }
    pub const fn wgsl_name(self) -> &'static str {
        match self { Self::F32 => "f32", Self::I32 => "i32", Self::U32 => "u32", Self::Bool => "bool" }
    }
    pub const fn wgsl_storage_name(self) -> &'static str {
        match self { Self::F32 => "f32", Self::I32 => "i32", Self::U32 | Self::Bool => "u32" }
    }
    pub const fn byte_size(self) -> u32 { 4 }
    pub const fn is_numeric(self) -> bool { !matches!(self, Self::Bool) }
    pub fn reduce_identity_wgsl(self, op: ReduceOp) -> Option<&'static str> {
        match (self, op) {
            (Self::F32, ReduceOp::Sum) => Some("0.0f"), (Self::I32, ReduceOp::Sum) => Some("0i"), (Self::U32, ReduceOp::Sum) => Some("0u"),
            (Self::F32, ReduceOp::Max) => Some("(-3.40282347e+38f)"), (Self::I32, ReduceOp::Max) => Some("(-2147483647i - 1i)"),
            (Self::U32, ReduceOp::Max) => Some("0u"), (Self::Bool, _) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UniformValue { F32(f32), I32(i32), U32(u32), Bool(bool) }
impl UniformValue {
    pub fn to_le_bytes(self) -> [u8; 4] {
        match self { Self::F32(v) => v.to_le_bytes(), Self::I32(v) => v.to_le_bytes(), Self::U32(v) => v.to_le_bytes(), Self::Bool(b) => u32::from(b).to_le_bytes() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WgslAccess { Read, ReadWrite, Uniform }
impl WgslAccess {
    pub const fn as_str(self) -> &'static str { match self { Self::Read => "read", Self::ReadWrite => "read_write", Self::Uniform => "uniform" } }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgslUniformField { pub vuro_param: Option<String>, pub wgsl_name: String, pub ty: WgslScalarTy, pub byte_offset: u32 }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WgslBindingKind {
    Slice { param_name: String, elem_ty: WgslScalarTy },
    TableColumn { param_name: String, struct_name: String, col_path: String, col_index: usize, elem_ty: WgslScalarTy },
    SharedAtomic { param_name: String, elem_ty: WgslScalarTy },
    UniformParams { struct_name: String, fields: Vec<WgslUniformField>, total_bytes: u32 },
    ReducePartials { op: ReduceOp, source_desc: String, elem_ty: WgslScalarTy, reduce_index: usize },
    ScalarReturn { elem_ty: WgslScalarTy },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgslBindingDesc {
    pub group: u32, pub binding: u32, pub wgsl_var: String,
    pub access: WgslAccess, pub kind: WgslBindingKind, pub entry_point: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WgslEntryKind {
    ElementWise, WorkgroupReduce { op: ReduceOp, elem_ty: WgslScalarTy },
    FusedElementWiseAndReduce { op: ReduceOp, elem_ty: WgslScalarTy }, SingleInvocation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgslEntryPoint {
    pub name: String, pub workgroup_size: u32, pub kind: WgslEntryKind,
    pub binding_indices: Vec<usize>, pub uses_workgroup_barrier: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgslArtifact {
    pub module_name: String, pub wgsl_source: String, pub entry_points: Vec<WgslEntryPoint>,
    pub bindings: Vec<WgslBindingDesc>, pub workgroup_size: u32, pub emit_us: u64,
}

impl WgslArtifact {
    pub fn find_entry(&self, name: &str) -> Option<&WgslEntryPoint> { self.entry_points.iter().find(|e| e.name == name) }
    pub fn bindings_for_entry(&self, ep: &str) -> Vec<&WgslBindingDesc> { self.bindings.iter().filter(|b| b.entry_point == ep).collect() }

    pub fn pack_uniform_bytes(&self, entry_point: &str, len: u32, scalar_args: &[(&str, UniformValue)]) -> Result<Vec<u8>, String> {
        let udesc = self.bindings.iter()
            .find(|b| b.entry_point == entry_point && matches!(b.kind, WgslBindingKind::UniformParams { .. }))
            .ok_or_else(|| format!("no uniform binding for `{entry_point}`"))?;
        let WgslBindingKind::UniformParams { fields, total_bytes, .. } = &udesc.kind else { unreachable!() };
        let mut bytes = vec![0u8; *total_bytes as usize];
        for f in fields {
            let off = f.byte_offset as usize;
            let raw = if f.wgsl_name == "len" && f.vuro_param.is_none() {
                len.to_le_bytes()
            } else if let Some(pname) = &f.vuro_param {
                let (_, val) = scalar_args.iter().find(|(k, _)| k == pname).ok_or_else(|| format!("missing uniform `{pname}`"))?;
                match (f.ty, *val) {
                    (WgslScalarTy::F32, UniformValue::F32(_)) | (WgslScalarTy::I32, UniformValue::I32(_))
                    | (WgslScalarTy::U32, UniformValue::U32(_)) | (WgslScalarTy::Bool, UniformValue::Bool(_)) => val.to_le_bytes(),
                    _ => return Err(format!("uniform `{pname}` type mismatch: expected {:?}, got {:?}", f.ty, val)),
                }
            } else { 0u32.to_le_bytes() };
            bytes[off..off + 4].copy_from_slice(&raw);
        }
        Ok(bytes)
    }

    pub fn to_manifest_json(&self) -> String {
        let eps: Vec<String> = self.entry_points.iter().map(|e| {
            let k = match e.kind {
                WgslEntryKind::ElementWise => "element_wise",
                WgslEntryKind::WorkgroupReduce { op: ReduceOp::Sum, .. } => "workgroup_reduce_sum",
                WgslEntryKind::WorkgroupReduce { op: ReduceOp::Max, .. } => "workgroup_reduce_max",
                WgslEntryKind::FusedElementWiseAndReduce { op: ReduceOp::Sum, .. } => "fused_reduce_sum",
                WgslEntryKind::FusedElementWiseAndReduce { op: ReduceOp::Max, .. } => "fused_reduce_max",
                WgslEntryKind::SingleInvocation => "single_invocation",
            };
            format!("{{\"name\":\"{}\",\"workgroup_size\":{},\"kind\":\"{}\",\"uses_workgroup_barrier\":{}}}",
                json_escape(&e.name), e.workgroup_size, k, e.uses_workgroup_barrier)
        }).collect();
        let bds: Vec<String> = self.bindings.iter().map(|b| {
            let ks = match &b.kind {
                WgslBindingKind::Slice { param_name, elem_ty } => format!("{{\"type\":\"slice\",\"param\":\"{}\",\"elem_ty\":\"{}\"}}", json_escape(param_name), elem_ty.wgsl_name()),
                WgslBindingKind::TableColumn { param_name, struct_name, col_path, col_index, elem_ty } => format!(
                    "{{\"type\":\"table_column\",\"param\":\"{}\",\"struct\":\"{}\",\"col_path\":\"{}\",\"col_index\":{},\"elem_ty\":\"{}\"}}",
                    json_escape(param_name), json_escape(struct_name), json_escape(col_path), col_index, elem_ty.wgsl_name()),
                WgslBindingKind::SharedAtomic { param_name, elem_ty } => format!("{{\"type\":\"shared_atomic\",\"param\":\"{}\",\"elem_ty\":\"{}\"}}", json_escape(param_name), elem_ty.wgsl_name()),
                WgslBindingKind::UniformParams { struct_name, fields, total_bytes } => {
                    let fs: Vec<String> = fields.iter().map(|f| format!("{{\"wgsl_name\":\"{}\",\"vuro_param\":{},\"ty\":\"{}\",\"byte_offset\":{}}}",
                        json_escape(&f.wgsl_name), f.vuro_param.as_ref().map(|p| format!("\"{}\"", json_escape(p))).unwrap_or_else(|| "null".into()),
                        f.ty.wgsl_name(), f.byte_offset)).collect();
                    format!("{{\"type\":\"uniform_params\",\"struct\":\"{}\",\"total_bytes\":{},\"fields\":[{}]}}", json_escape(struct_name), total_bytes, fs.join(","))
                }
                WgslBindingKind::ReducePartials { op, source_desc, elem_ty, reduce_index } => format!(
                    "{{\"type\":\"reduce_partials\",\"op\":\"{}\",\"source\":\"{}\",\"elem_ty\":\"{}\",\"reduce_index\":{}}}",
                    if *op == ReduceOp::Sum { "sum" } else { "max" }, json_escape(source_desc), elem_ty.wgsl_name(), reduce_index),
                WgslBindingKind::ScalarReturn { elem_ty } => format!("{{\"type\":\"scalar_return\",\"elem_ty\":\"{}\"}}", elem_ty.wgsl_name()),
            };
            format!("{{\"group\":{},\"binding\":{},\"wgsl_var\":\"{}\",\"access\":\"{}\",\"entry_point\":\"{}\",\"kind\":{}}}",
                b.group, b.binding, json_escape(&b.wgsl_var), b.access.as_str(), json_escape(&b.entry_point), ks)
        }).collect();
        format!("{{\"module\":\"{}\",\"workgroup_size\":{},\"emit_us\":{},\"entry_points\":[{}],\"bindings\":[{}]}}",
            json_escape(&self.module_name), self.workgroup_size, self.emit_us, eps.join(","), bds.join(","))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WgslError {
    NoShaderEntryPoints { module_name: String, fix_hint: String },
    InvalidWorkgroupSize { fn_name: String, workgroup_size: u32, reason: String, fix_hint: String },
    UnsupportedF64InWgsl { fn_name: String, context: String, line: u32, col: u32, fix_hint: String },
    UnsupportedTypeInWgsl { fn_name: String, ty_name: String, line: u32, col: u32, fix_hint: String },
    ForbiddenEffectInShader { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
    HeapAllocInShader { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
    RecursionUnsupportedInWgsl { fn_name: String, cycle: Vec<String>, fix_hint: String },
    NonUniformBarrierOrReduce { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
    ContractViolation { fn_name: String, code: String, detail: String, line: u32, col: u32, fix_hint: String },
    FrontendError { code: String, message: String, line: u32, col: u32, fix_hint: Option<String> },
    UnsupportedConstruct { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
}

impl WgslError {
    fn f64(fn_name: &str, ctx: impl Into<String>, sp: Span) -> Self {
        Self::UnsupportedF64InWgsl { fn_name: fn_name.into(), context: ctx.into(), line: sp.line, col: sp.col, fix_hint: F64_HINT.into() }
    }
    fn bad_ty(fn_name: &str, ty: impl Into<String>, sp: Span, hint: &str) -> Self {
        Self::UnsupportedTypeInWgsl { fn_name: fn_name.into(), ty_name: ty.into(), line: sp.line, col: sp.col, fix_hint: hint.into() }
    }
    fn io(fn_name: &str, detail: impl Into<String>, sp: Span, hint: impl Into<String>) -> Self {
        Self::ForbiddenEffectInShader { fn_name: fn_name.into(), detail: detail.into(), line: sp.line, col: sp.col, fix_hint: hint.into() }
    }
    fn heap(fn_name: &str, detail: impl Into<String>, sp: Span, hint: &str) -> Self {
        Self::HeapAllocInShader { fn_name: fn_name.into(), detail: detail.into(), line: sp.line, col: sp.col, fix_hint: hint.into() }
    }
    fn non_unif(fn_name: &str, detail: &str, sp: Span, hint: &str) -> Self {
        Self::NonUniformBarrierOrReduce { fn_name: fn_name.into(), detail: detail.into(), line: sp.line, col: sp.col, fix_hint: hint.into() }
    }
    fn unsup(fn_name: &str, detail: impl Into<String>, sp: Span, hint: &str) -> Self {
        Self::UnsupportedConstruct { fn_name: fn_name.into(), detail: detail.into(), line: sp.line, col: sp.col, fix_hint: hint.into() }
    }
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoShaderEntryPoints { .. } => "E_WGSL_NO_SHADER", Self::InvalidWorkgroupSize { .. } => "E_WGSL_INVALID_WORKGROUP",
            Self::UnsupportedF64InWgsl { .. } => "E_WGSL_UNSUPPORTED_F64", Self::UnsupportedTypeInWgsl { .. } => "E_WGSL_UNSUPPORTED_TYPE",
            Self::ForbiddenEffectInShader { .. } => "E_SHADER_FORBIDDEN_EFFECT", Self::HeapAllocInShader { .. } => "E_WGSL_HEAP_ALLOC",
            Self::RecursionUnsupportedInWgsl { .. } => "E_WGSL_RECURSION", Self::NonUniformBarrierOrReduce { .. } => "E_WGSL_NON_UNIFORM_BARRIER",
            Self::ContractViolation { .. } => "E_WGSL_CONTRACT", Self::FrontendError { .. } => "E_FRONTEND", Self::UnsupportedConstruct { .. } => "E_WGSL_UNSUPPORTED",
        }
    }
    pub fn fix_hint(&self) -> &str {
        match self {
            Self::NoShaderEntryPoints { fix_hint, .. } | Self::InvalidWorkgroupSize { fix_hint, .. }
            | Self::UnsupportedF64InWgsl { fix_hint, .. } | Self::UnsupportedTypeInWgsl { fix_hint, .. }
            | Self::ForbiddenEffectInShader { fix_hint, .. } | Self::HeapAllocInShader { fix_hint, .. }
            | Self::RecursionUnsupportedInWgsl { fix_hint, .. } | Self::NonUniformBarrierOrReduce { fix_hint, .. }
            | Self::ContractViolation { fix_hint, .. } | Self::UnsupportedConstruct { fix_hint, .. } => fix_hint,
            Self::FrontendError { fix_hint, .. } => fix_hint.as_deref().unwrap_or(""),
        }
    }
    pub fn to_json(&self) -> String {
        format!("{{\"code\":\"{}\",\"message\":\"{}\",\"fix_hint\":\"{}\"}}",
            json_escape(self.code()), json_escape(&self.to_string()), json_escape(self.fix_hint()))
    }
}

impl fmt::Display for WgslError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoShaderEntryPoints { module_name, fix_hint } => write!(f, "[{}] module `{module_name}` has no `@shader` (hint: {fix_hint})", self.code()),
            Self::InvalidWorkgroupSize { fn_name, workgroup_size, reason, fix_hint } => write!(f, "[{}] `{fn_name}` workgroup_size={workgroup_size}: {reason} (hint: {fix_hint})", self.code()),
            Self::UnsupportedF64InWgsl { fn_name, context, line, col, fix_hint } => write!(f, "[{}] `{fn_name}` ({line}:{col}): unsupported f64 ({context}) (hint: {fix_hint})", self.code()),
            Self::UnsupportedTypeInWgsl { fn_name, ty_name, line, col, fix_hint } => write!(f, "[{}] `{fn_name}` ({line}:{col}): unsupported `{ty_name}` (hint: {fix_hint})", self.code()),
            Self::ForbiddenEffectInShader { fn_name, detail, line, col, fix_hint } | Self::HeapAllocInShader { fn_name, detail, line, col, fix_hint }
            | Self::NonUniformBarrierOrReduce { fn_name, detail, line, col, fix_hint } | Self::UnsupportedConstruct { fn_name, detail, line, col, fix_hint } =>
                write!(f, "[{}] `{fn_name}` ({line}:{col}): {detail} (hint: {fix_hint})", self.code()),
            Self::RecursionUnsupportedInWgsl { fn_name, cycle, fix_hint } => write!(f, "[{}] `{fn_name}` recursion `{}` (hint: {fix_hint})", self.code(), cycle.join(" -> ")),
            Self::ContractViolation { fn_name, code, detail, line, col, fix_hint } => write!(f, "[{}/{code}] `{fn_name}` ({line}:{col}): {detail} (hint: {fix_hint})", self.code()),
            Self::FrontendError { code, message, line, col, fix_hint } => {
                write!(f, "[{code}] {line}:{col}: {message}")?;
                if let Some(h) = fix_hint { write!(f, " (hint: {h})")?; }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EmitOptions { pub run_contract_checker: bool }
impl Default for EmitOptions { fn default() -> Self { Self { run_contract_checker: true } } }

pub fn emit_wgsl(module: &HirModule) -> Result<WgslArtifact, Vec<WgslError>> { emit_wgsl_with_options(module, None, EmitOptions::default()) }
pub fn emit_wgsl_for_fn(module: &HirModule, entry_name: &str) -> Result<WgslArtifact, Vec<WgslError>> { emit_wgsl_with_options(module, Some(entry_name), EmitOptions::default()) }

pub fn emit_wgsl_with_options(module: &HirModule, only_entry: Option<&str>, opts: EmitOptions) -> Result<WgslArtifact, Vec<WgslError>> {
    #[cfg(not(target_arch = "wasm32"))]
    let t0 = std::time::Instant::now();
    let shader_fns: Vec<&HirFn> = module.functions.iter().filter(|f| {
        f.attrs.shader_workgroup.is_some() && !f.attrs.is_lifted_closure && only_entry.map(|n| n == f.name).unwrap_or(true)
    }).collect();
    if shader_fns.is_empty() {
        return Err(vec![WgslError::NoShaderEntryPoints {
            module_name: module.name.clone(), fix_hint: "Annotate a compute entry with `@shader(workgroup = 64)` or `256`.".into(),
        }]);
    }
    let mut compiler = WgslCompiler::new(module, &shader_fns, opts);
    compiler.run()?;
    #[cfg(not(target_arch = "wasm32"))]
    let emit_us = t0.elapsed().as_micros() as u64;
    #[cfg(target_arch = "wasm32")]
    let emit_us = 0u64;
    let workgroup_size = compiler.entry_points.first().map(|e| e.workgroup_size).unwrap_or(64);
    Ok(WgslArtifact {
        module_name: module.name.clone(), wgsl_source: compiler.out,
        entry_points: compiler.entry_points, bindings: compiler.bindings, workgroup_size, emit_us,
    })
}

const WGSL_RESERVED: &[&str] = &[
    "alias", "array", "atomic", "bitcast", "bool", "break", "case", "const", "const_assert",
    "continue", "continuing", "default", "diagnostic", "discard", "else", "enable", "f16", "f32",
    "f64", "false", "fn", "for", "function", "i32", "i64", "if", "let", "loop", "override",
    "private", "ptr", "read", "read_write", "requires", "return", "sampler", "storage", "struct",
    "switch", "true", "u32", "u64", "uniform", "var", "vec2", "vec3", "vec4", "while", "workgroup",
    "write", "abstract", "active", "alignas", "alignof", "as", "asm", "assert", "auto", "await",
    "become", "cast", "catch", "class", "coherent", "common", "compile", "crate", "debugger",
    "delete", "do", "enum", "extern", "external", "fallthrough", "filter", "final", "fixed",
    "flat", "from", "goto", "groupshared", "impl", "import", "in", "inline", "interface", "layout",
    "macro", "match", "meta", "mod", "module", "move", "mutable", "namespace", "new", "null",
    "nullptr", "of", "operator", "out", "package", "partition", "pass", "patch", "precise",
    "priv", "protected", "pub", "public", "readonly", "ref", "register", "require", "resource",
    "restrict", "self", "set", "shared", "sizeof", "smooth", "static", "std", "subroutine",
    "super", "target", "template", "this", "throw", "trait", "try", "type", "typedef", "typeid",
    "typename", "typeof", "union", "unless", "unsafe", "unsized", "use", "using", "varying",
    "virtual", "void", "volatile", "wgsl", "where", "with", "writeonly", "yield",
];

pub fn sanitize_wgsl_ident(name: &str) -> String {
    if name == "_" { "v_unused".into() }
    else if let Some(rest) = name.strip_prefix("__") { format!("v_{rest}") }
    else if WGSL_RESERVED.contains(&name) { format!("v_{name}") }
    else { name.into() }
}

fn fmt_wgsl_f32(v: f64) -> Result<String, &'static str> {
    let f = v as f32;
    if !f.is_finite() { return Err("non-finite float literal unsupported in WGSL"); }
    if f == 0.0 { return Ok(if f.is_sign_negative() { "(-0.0f)".into() } else { "0.0f".into() }); }
    let a = f.abs();
    let s = if a.fract() == 0.0 && a < 1e7 { format!("{a:.1}f") } else { format!("{a:?}f") };
    Ok(if f.is_sign_negative() { format!("(-{s})") } else { s })
}
fn fmt_wgsl_i32(v: i64) -> String {
    let iv = v as i32;
    if iv == i32::MIN { "(-2147483647i - 1i)".into() } else if iv < 0 { format!("({iv}i)") } else { format!("{iv}i") }
}
fn fmt_wgsl_u32(v: u64) -> String { format!("{}u", v as u32) }
fn load_buf(b: &str, idx: &str, et: WgslScalarTy) -> String {
    if et == WgslScalarTy::Bool { format!("({b}[{idx}] != 0u)") } else { format!("{b}[{idx}]") }
}
fn store_scalar(val: String, et: WgslScalarTy) -> String {
    if et == WgslScalarTy::Bool { format!("select(0u, 1u, {val})") } else { val }
}

#[derive(Debug, Clone)]
struct ReduceSpec { op: ReduceOp, source_buf_var: String, elem_ty: WgslScalarTy, wg_buf_var: String, out_partials_var: String }
#[derive(Debug, Clone)]
struct ParallelLoopInfo<'a> {
    stmt_index: usize, var: String, var_ty: PrimType,
    start: &'a HirExpr, end: &'a HirExpr, inclusive: bool, body: &'a [HirStmt], uses_primary_len: bool,
}
#[derive(Debug, Clone)]
struct EntryPlan<'a> {
    func: &'a HirFn, workgroup_size: u32, uniform_struct: String, uniform_var: String,
    uniform_fields: Vec<WgslUniformField>, scalar_params: HashMap<String, (String, WgslScalarTy)>,
    slice_bufs: HashMap<String, (String, WgslScalarTy, bool, WgslAccess)>,
    table_col_bufs: HashMap<(String, usize), (String, WgslScalarTy, WgslAccess)>,
    table_first_col: HashMap<String, String>, primary_container: Option<String>,
    parallel_loop: Option<ParallelLoopInfo<'a>>, reduction: Option<ReduceSpec>,
    scalar_ret_buf: Option<(String, WgslScalarTy)>, entry_kind: WgslEntryKind, binding_indices: Vec<usize>,
}

struct WgslCompiler<'a> {
    module: &'a HirModule, shader_fns: Vec<&'a HirFn>, opts: EmitOptions,
    errors: Vec<WgslError>, helper_order: Vec<&'a HirFn>, reachable_names: HashSet<String>,
    needed_structs: Vec<String>, fn_map: HashMap<&'a str, &'a HirFn>, extern_set: HashSet<&'a str>,
    next_binding: u32, bindings: Vec<WgslBindingDesc>, entry_points: Vec<WgslEntryPoint>,
    out: String, tmp_counter: usize,
}

impl<'a> WgslCompiler<'a> {
    fn new(module: &'a HirModule, shader_fns: &[&'a HirFn], opts: EmitOptions) -> Self {
        Self {
            module, shader_fns: shader_fns.to_vec(), opts, errors: Vec::new(),
            helper_order: Vec::new(), reachable_names: HashSet::new(), needed_structs: Vec::new(),
            fn_map: module.functions.iter().map(|f| (f.name.as_str(), f)).collect(),
            extern_set: module.externs.iter().map(|e| e.name.as_str()).collect(),
            next_binding: 0, bindings: Vec::new(), entry_points: Vec::new(), out: String::with_capacity(4096), tmp_counter: 0,
        }
    }
    fn fresh_tmp(&mut self, p: &str) -> String { let id = self.tmp_counter; self.tmp_counter += 1; format!("v_{p}_{id}") }

    fn run(&mut self) -> Result<(), Vec<WgslError>> {
        self.collect_reachable_helpers();
        if !self.errors.is_empty() { return Err(std::mem::take(&mut self.errors)); }
        self.validate_all_reachable();
        if !self.errors.is_empty() { return Err(std::mem::take(&mut self.errors)); }
        let multi = self.shader_fns.len() > 1;
        let plans: Vec<EntryPlan<'a>> = self.shader_fns.clone().into_iter().enumerate()
            .filter_map(|(i, sf)| self.plan_entry_point(sf, i, multi)).collect();
        if !self.errors.is_empty() { return Err(std::mem::take(&mut self.errors)); }
        self.collect_needed_structs(&plans);
        if !self.errors.is_empty() { return Err(std::mem::take(&mut self.errors)); }

        writeln!(self.out, "// Generated by vuro wgsl_backend (Ring-0 pure-Rust VuroHIR v1.5 -> WebGPU WGSL)\n// Module: {}\n", self.module.name).unwrap();
        self.emit_structs();
        self.emit_bindings_and_workgroup_vars(&plans);
        self.emit_helpers();
        for plan in &plans { self.emit_entry_point(plan); }
        if !self.errors.is_empty() { Err(std::mem::take(&mut self.errors)) } else { Ok(()) }
    }

    fn collect_reachable_helpers(&mut self) {
        let sfs = self.shader_fns.clone();
        let snames: HashSet<&str> = sfs.iter().map(|f| f.name.as_str()).collect();
        let (mut state, mut stack, mut topo) = (HashMap::new(), Vec::new(), Vec::new());
        for sf in sfs { self.reachable_names.insert(sf.name.clone()); self.dfs_calls(sf, &snames, &mut state, &mut stack, &mut topo); }
        self.helper_order = topo;
    }

    fn dfs_calls(&mut self, func: &'a HirFn, snames: &HashSet<&str>, state: &mut HashMap<&'a str, u8>, stack: &mut Vec<String>, topo: &mut Vec<&'a HirFn>) {
        state.insert(func.name.as_str(), 1); stack.push(func.name.clone());
        let mut callees = Vec::new();
        walk_hir_stmts(&func.body, &mut |n| if let HirNode::Expr(e) = n { if let HirExprKind::Call { callee, .. } = &e.kind { callees.push(callee.clone()); } });
        for callee in callees {
            if self.extern_set.contains(callee.as_str()) { continue; }
            if let Some(&cf) = self.fn_map.get(callee.as_str()) {
                match state.get(cf.name.as_str()).copied().unwrap_or(0) {
                    1 => {
                        let pos = stack.iter().position(|n| n == &cf.name).unwrap_or(0);
                        let mut cycle = stack[pos..].to_vec(); cycle.push(cf.name.clone());
                        self.errors.push(WgslError::RecursionUnsupportedInWgsl {
                            fn_name: func.name.clone(), cycle, fix_hint: "Replace recursion with a for/while loop inside `@shader`.".into(),
                        });
                    }
                    0 => { self.reachable_names.insert(cf.name.clone()); self.dfs_calls(cf, snames, state, stack, topo); }
                    _ => {}
                }
            }
        }
        stack.pop(); state.insert(func.name.as_str(), 2);
        if !snames.contains(func.name.as_str()) { topo.push(func); }
    }

    fn validate_all_reachable(&mut self) {
        if self.opts.run_contract_checker {
            for d in check_module(self.module).diagnostics {
                if d.severity == Severity::Error && self.reachable_names.contains(&d.fn_name) {
                    if matches!(d.code.as_str(), "E_TRANSITIVE_IMPURE_CALL" | "E_SHADER_FORBIDDEN_EFFECT" | "E_SHARED_NON_ATOMIC_WRITE") {
                        self.errors.push(WgslError::ForbiddenEffectInShader { fn_name: d.fn_name, detail: d.message, line: d.line, col: d.col, fix_hint: d.fix_hint });
                    } else {
                        self.errors.push(WgslError::ContractViolation { fn_name: d.fn_name, code: d.code, detail: d.message, line: d.line, col: d.col, fix_hint: d.fix_hint });
                    }
                }
            }
        }
        let fns: Vec<(&'a HirFn, bool)> = self.helper_order.iter().map(|&f| (f, false)).chain(self.shader_fns.iter().map(|&f| (f, true))).collect();
        for (f, is_entry) in fns { self.validate_fn(f, is_entry); }
    }

    fn validate_fn(&mut self, func: &HirFn, is_entry: bool) {
        let fnm = func.name.as_str();
        if func.effect == EffectKind::Io {
            self.errors.push(WgslError::io(fnm, format!("`@shader` kernel/helper `{fnm}` cannot have `effect(io)` (Law 3)"), func.span, "Mark `@shader` functions and helpers with `effect(pure)`."));
        }
        for p in &func.params { self.validate_type(&p.ty, fnm, &format!("parameter `{}`", p.name), func.span, is_entry); }
        if func.ret != HirType::Prim(PrimType::Void) { self.validate_type(&func.ret, fnm, "return type", func.span, is_entry); }
        let (mut errs, mut check_tys) = (Vec::new(), Vec::new());
        walk_hir_stmts(&func.body, &mut |node| match node {
            HirNode::Stmt(HirStmt::Let { name, ty, span, .. }) => check_tys.push((ty.clone(), format!("local `{name}`"), *span)),
            HirNode::Stmt(HirStmt::ForRange { var_ty, span, .. }) => check_tys.push((HirType::Prim(*var_ty), "for loop variable".into(), *span)),
            HirNode::Stmt(HirStmt::IndexSet { target, target_ty: HirType::SharedSlice(_), span, .. }) =>
                errs.push(WgslError::io(fnm, format!("non-atomic write to SharedSlice `{target}` (Law 4)"), *span, format!("Use `{target}.atomic_store(i, v)` or `{target}.atomic_add(i, v)`."))),
            HirNode::Stmt(HirStmt::AwaitSlot { span, .. }) =>
                errs.push(WgslError::io(fnm, "`await` is forbidden inside `@shader` (Law 3)", *span, "Remove `await` from `@shader`.")),
            HirNode::Expr(e) => {
                if e.ty == HirType::Prim(PrimType::F64) { errs.push(WgslError::f64(fnm, "f64 expression", e.span)); }
                else if matches!(e.ty, HirType::Prim(PrimType::I64 | PrimType::U64 | PrimType::U8)) {
                    errs.push(WgslError::bad_ty(fnm, e.ty.display_name(), e.span, "Use f32, i32, u32, or bool inside @shader kernels."));
                }
                match &e.kind {
                    HirExprKind::Call { callee, is_extern, .. } if *is_extern || self.extern_set.contains(callee.as_str()) =>
                        errs.push(WgslError::io(fnm, format!("`@shader` cannot call extern `{callee}` (Law 3)"), e.span, "Use `effect(pure)` helpers only.")),
                    HirExprKind::Call { callee, .. } if self.fn_map.get(callee.as_str()).map(|c| c.effect == EffectKind::Io).unwrap_or(false) =>
                        errs.push(WgslError::io(fnm, format!("`@shader` cannot call `effect(io)` `{callee}` (Law 3)"), e.span, "Mark helper `effect(pure)` and remove I/O.")),
                    HirExprKind::PoolNew { .. } | HirExprKind::PoolAlloc { .. } | HirExprKind::PoolGet { .. }
                    | HirExprKind::PoolSet { .. } | HirExprKind::PoolFree { .. } | HirExprKind::PoolLen { .. }
                    | HirExprKind::TableNew { .. } | HirExprKind::TablePush { .. } | HirExprKind::BufferNew { .. }
                    | HirExprKind::BufferPush { .. } | HirExprKind::SliceNew { .. } | HirExprKind::SharedSliceNew { .. }
                    | HirExprKind::HigherOrderMap { .. } | HirExprKind::HigherOrderFilter { .. } =>
                        errs.push(WgslError::heap(fnm, "heap/Pool/container alloc or push forbidden in `@shader` (Law 3)", e.span, "Pre-allocate `Slice<T>`/`Table<T>` on host.")),
                    HirExprKind::HigherOrderReduce { .. } =>
                        errs.push(WgslError::unsup(fnm, "closure `.reduce(...)` is not statically associative", e.span, "Use built-in `reduce_sum(...)` or `reduce_max(...)`.")),
                    HirExprKind::Cast { to: PrimType::F64, .. } => errs.push(WgslError::f64(fnm, "cast to f64", e.span)),
                    _ => {}
                }
            }
            _ => {}
        });
        for (ty, ctx, sp) in check_tys { self.validate_type(&ty, fnm, &ctx, sp, false); }
        self.errors.extend(errs);
    }

    fn validate_type(&mut self, ty: &HirType, fnm: &str, ctx: &str, sp: Span, allow_storage: bool) {
        match ty {
            HirType::Prim(PrimType::F64) => self.errors.push(WgslError::f64(fnm, ctx, sp)),
            HirType::Prim(PrimType::F32 | PrimType::I32 | PrimType::U32 | PrimType::Bool | PrimType::Void) => {}
            HirType::Prim(o) => self.errors.push(WgslError::bad_ty(fnm, o.name(), sp, "Use f32, i32, u32, or bool inside @shader kernels.")),
            HirType::Slice(el) => {
                if !allow_storage { self.errors.push(WgslError::unsup(fnm, format!("`Slice<{}>` must be a top-level `@shader` param", el.display_name()), sp, "Pass scalars/structs to helper fns.")); }
                self.validate_type(el, fnm, ctx, sp, false);
            }
            HirType::SharedSlice(el) => {
                if !allow_storage { self.errors.push(WgslError::unsup(fnm, "SharedSlice<T> must be a top-level `@shader` param", sp, "Bind SharedSlice directly on `@shader`.")); }
                if !matches!(el.as_ref(), HirType::Prim(PrimType::U32 | PrimType::I32)) {
                    self.errors.push(WgslError::bad_ty(fnm, ty.display_name(), sp, "WebGPU atomics only support `SharedSlice<u32>` or `SharedSlice<i32>`."));
                }
            }
            HirType::Table(sn) => {
                if !allow_storage { self.errors.push(WgslError::unsup(fnm, format!("`Table<{sn}>` must be a top-level `@shader` param"), sp, "Keep `Table<T>` on `@shader` entry.")); }
                if let Some(l) = self.module.soa_layout(sn) {
                    for c in &l.columns { self.validate_type(&c.ty, fnm, &format!("Table<{sn}>.{}", c.path), sp, false); }
                } else { self.errors.push(WgslError::bad_ty(fnm, format!("Table<{sn}>"), sp, "Ensure Table<T> has a flat Auto-SoA layout.")); }
            }
            HirType::Struct(sn) => if let Some(st) = self.module.find_struct(sn) {
                for f in &st.fields { self.validate_type(&f.ty, fnm, &format!("{sn}.{}", f.name), sp, false); }
            },
            HirType::Pool(_) | HirType::Handle(_) => self.errors.push(WgslError::heap(fnm, format!("`{}` forbidden in `@shader` (Law 3)", ty.display_name()), sp, "Use `Table<T>` or `Slice<T>`.")),
            HirType::Buffer | HirType::Enum(_) => self.errors.push(WgslError::bad_ty(fnm, ty.display_name(), sp, "Use `Slice<u32|i32|f32>` or flat structs inside `@shader`.")),
        }
    }

    fn plan_entry_point(&mut self, func: &'a HirFn, ep_idx: usize, multi: bool) -> Option<EntryPlan<'a>> {
        let wg_size = func.attrs.shader_workgroup.unwrap_or(64);
        if wg_size == 0 || wg_size > MAX_WGSL_WORKGROUP_SIZE {
            self.errors.push(WgslError::InvalidWorkgroupSize {
                fn_name: func.name.clone(), workgroup_size: wg_size,
                reason: format!("must be in 1..={MAX_WGSL_WORKGROUP_SIZE}"), fix_hint: "Set `@shader(workgroup = 64)` or `256`.".into(),
            });
            return None;
        }
        let (mut w_slices, mut w_tcols, mut w_trows) = (HashSet::new(), HashSet::new(), HashSet::new());
        walk_hir_stmts(&func.body, &mut |n| if let HirNode::Stmt(s) = n { match s {
            HirStmt::IndexSet { target, .. } => { w_slices.insert(target.clone()); }
            HirStmt::TableColSet { table, col_index, .. } => { w_tcols.insert((table.clone(), *col_index)); }
            HirStmt::TableRowSet { table, .. } => { w_trows.insert(table.clone()); }
            _ => {}
        }});
        let (parallel_loop, reduce_node) = self.analyze_entry_structure(func)?;
        if reduce_node.is_some() && !wg_size.is_power_of_two() {
            self.errors.push(WgslError::InvalidWorkgroupSize {
                fn_name: func.name.clone(), workgroup_size: wg_size, reason: "workgroup tree reduction requires power-of-two size".into(),
                fix_hint: "Use a power-of-two workgroup size in 1..=256 (e.g., 64 or 256).".into(),
            });
            return None;
        }

        let prefix = if multi { format!("{}_", sanitize_wgsl_ident(&func.name)) } else { String::new() };
        let (mut binding_indices, mut slice_bufs, mut table_col_bufs, mut table_first_col) = (Vec::new(), HashMap::new(), HashMap::new(), HashMap::new());
        let (mut scalar_params, mut uniform_fields, mut u_offset) = (HashMap::new(), vec![WgslUniformField { vuro_param: None, wgsl_name: "len".into(), ty: WgslScalarTy::U32, byte_offset: 0 }], 4u32);
        let mut primary_container: Option<String> = None;

        for p in &func.params {
            match &p.ty {
                HirType::Slice(el) => {
                    primary_container.get_or_insert_with(|| p.name.clone());
                    let HirType::Prim(pr) = el.as_ref() else { return None };
                    let elem_ty = WgslScalarTy::from_prim(*pr)?;
                    let access = if w_slices.contains(&p.name) { WgslAccess::ReadWrite } else { WgslAccess::Read };
                    let var = sanitize_wgsl_ident(&format!("{prefix}{}", p.name));
                    self.push_binding(&mut binding_indices, &func.name, var.clone(), access, WgslBindingKind::Slice { param_name: p.name.clone(), elem_ty });
                    slice_bufs.insert(p.name.clone(), (var, elem_ty, false, access));
                }
                HirType::SharedSlice(el) => {
                    primary_container.get_or_insert_with(|| p.name.clone());
                    let HirType::Prim(pr) = el.as_ref() else { return None };
                    let elem_ty = WgslScalarTy::from_prim(*pr)?;
                    let var = sanitize_wgsl_ident(&format!("{prefix}{}", p.name));
                    self.push_binding(&mut binding_indices, &func.name, var.clone(), WgslAccess::ReadWrite, WgslBindingKind::SharedAtomic { param_name: p.name.clone(), elem_ty });
                    slice_bufs.insert(p.name.clone(), (var, elem_ty, true, WgslAccess::ReadWrite));
                }
                HirType::Table(sn) => {
                    primary_container.get_or_insert_with(|| p.name.clone());
                    let layout = self.module.soa_layout(sn)?;
                    let all_w = w_trows.contains(&p.name);
                    for c in &layout.columns {
                        let HirType::Prim(pr) = &c.ty else { return None };
                        let elem_ty = WgslScalarTy::from_prim(*pr)?;
                        let access = if all_w || w_tcols.contains(&(p.name.clone(), c.col_index)) { WgslAccess::ReadWrite } else { WgslAccess::Read };
                        let var = sanitize_wgsl_ident(&format!("{prefix}{}_{}", p.name, c.path.replace('.', "_")));
                        if c.col_index == 0 { table_first_col.insert(p.name.clone(), var.clone()); }
                        self.push_binding(&mut binding_indices, &func.name, var.clone(), access, WgslBindingKind::TableColumn {
                            param_name: p.name.clone(), struct_name: sn.clone(), col_path: c.path.clone(), col_index: c.col_index, elem_ty,
                        });
                        table_col_bufs.insert((p.name.clone(), c.col_index), (var, elem_ty, access));
                    }
                }
                HirType::Prim(pr) => {
                    let st = WgslScalarTy::from_prim(*pr)?;
                    let fnm = if p.name == "len" || p.name.starts_with("_pad") { format!("arg_{}", sanitize_wgsl_ident(&p.name)) } else { sanitize_wgsl_ident(&p.name) };
                    uniform_fields.push(WgslUniformField { vuro_param: Some(p.name.clone()), wgsl_name: fnm.clone(), ty: st, byte_offset: u_offset });
                    u_offset += 4;
                    scalar_params.insert(p.name.clone(), (fnm, st));
                }
                _ => return None,
            }
        }
        if let Some(c) = parallel_loop.as_ref().and_then(|pl| extract_len_container(pl.end)) { primary_container = Some(c); }

        let mut reduction = None;
        if let Some((op, src_e, ret_ty)) = reduce_node {
            let Some(elem_ty) = (match ret_ty { HirType::Prim(pr) => WgslScalarTy::from_prim(pr), _ => None }).filter(|t| t.is_numeric()) else {
                self.errors.push(WgslError::bad_ty(&func.name, ret_ty.display_name(), src_e.span, "Use `reduce_sum`/`reduce_max` over f32/i32/u32."));
                return None;
            };
            let (src_desc, src_var) = match &src_e.kind {
                HirExprKind::Var(sn) => {
                    primary_container = Some(sn.clone());
                    let (bv, _, is_at, _) = slice_bufs.get(sn)?.clone();
                    if is_at { self.errors.push(WgslError::unsup(&func.name, "cannot reduce SharedSlice directly", src_e.span, "Reduce a Slice or Table column.")); return None; }
                    (sn.clone(), bv)
                }
                HirExprKind::TableColSlice { table, col_path, col_index, .. } => {
                    primary_container = Some(table.clone());
                    (format!("{table}.{col_path}"), table_col_bufs.get(&(table.clone(), *col_index))?.0.clone())
                }
                _ => { self.errors.push(WgslError::unsup(&func.name, "reduction source must be Slice or Table column", src_e.span, "Pass `xs` or `table.col` directly.")); return None; }
            };
            let wg_buf = if multi { format!("vuro_wg_buf_{ep_idx}") } else { "vuro_wg_buf".into() };
            let outp = if multi { format!("out_partials_{ep_idx}") } else { "out_partials".into() };
            self.push_binding(&mut binding_indices, &func.name, outp.clone(), WgslAccess::ReadWrite,
                WgslBindingKind::ReducePartials { op, source_desc: src_desc, elem_ty, reduce_index: 0 });
            reduction = Some(ReduceSpec { op, source_buf_var: src_var, elem_ty, wg_buf_var: wg_buf, out_partials_var: outp });
        }

        let mut scalar_ret_buf = None;
        if reduction.is_none() && func.ret != HirType::Prim(PrimType::Void) {
            if let HirType::Prim(pr) = func.ret {
                if let Some(elem_ty) = WgslScalarTy::from_prim(pr) {
                    let rvar = if multi { format!("out_result_{ep_idx}") } else { "out_result".into() };
                    self.push_binding(&mut binding_indices, &func.name, rvar.clone(), WgslAccess::ReadWrite, WgslBindingKind::ScalarReturn { elem_ty });
                    scalar_ret_buf = Some((rvar, elem_ty));
                }
            }
        }

        let mut pad_i = 0u32;
        while u_offset % 16 != 0 {
            uniform_fields.push(WgslUniformField { vuro_param: None, wgsl_name: format!("_pad{pad_i}"), ty: WgslScalarTy::U32, byte_offset: u_offset });
            u_offset += 4; pad_i += 1;
        }
        let uniform_struct = if ep_idx == 0 { "VuroParams".into() } else { format!("VuroParams_{}", sanitize_wgsl_ident(&func.name)) };
        let uniform_var = if ep_idx == 0 { "params".into() } else { format!("params_{}", sanitize_wgsl_ident(&func.name)) };
        self.push_binding(&mut binding_indices, &func.name, uniform_var.clone(), WgslAccess::Uniform,
            WgslBindingKind::UniformParams { struct_name: uniform_struct.clone(), fields: uniform_fields.clone(), total_bytes: u_offset });

        let entry_kind = match (&parallel_loop, &reduction) {
            (Some(_), Some(r)) => WgslEntryKind::FusedElementWiseAndReduce { op: r.op, elem_ty: r.elem_ty },
            (None, Some(r)) => WgslEntryKind::WorkgroupReduce { op: r.op, elem_ty: r.elem_ty },
            (Some(_), None) => WgslEntryKind::ElementWise,
            (None, None) => WgslEntryKind::SingleInvocation,
        };
        self.entry_points.push(WgslEntryPoint {
            name: func.name.clone(), workgroup_size: wg_size, kind: entry_kind,
            binding_indices: binding_indices.clone(), uses_workgroup_barrier: reduction.is_some(),
        });
        Some(EntryPlan {
            func, workgroup_size: wg_size, uniform_struct, uniform_var, uniform_fields,
            scalar_params, slice_bufs, table_col_bufs, table_first_col, primary_container,
            parallel_loop, reduction, scalar_ret_buf, entry_kind, binding_indices,
        })
    }

    fn push_binding(&mut self, ep_indices: &mut Vec<usize>, ep: &str, wgsl_var: String, access: WgslAccess, kind: WgslBindingKind) {
        let b = self.next_binding; self.next_binding += 1;
        ep_indices.push(self.bindings.len());
        self.bindings.push(WgslBindingDesc { group: 0, binding: b, wgsl_var, access, kind, entry_point: ep.into() });
    }

    fn analyze_entry_structure(&mut self, func: &'a HirFn) -> Option<(Option<ParallelLoopInfo<'a>>, Option<(ReduceOp, &'a HirExpr, HirType)>)> {
        let (mut parallel_loop, mut reduce_node, mut reduce_local, mut outer_locals) = (None, None, None::<String>, HashSet::new());
        let fnm = func.name.as_str();
        for (idx, stmt) in func.body.iter().enumerate() {
            match stmt {
                HirStmt::Let { name, value, .. } => {
                    if let HirExprKind::Reduce { op, source } = &value.kind {
                        if reduce_node.is_some() { self.errors.push(WgslError::unsup(fnm, "multiple reductions in one shader", value.span, "Split reductions into separate `@shader` kernels.")); return None; }
                        reduce_node = Some((*op, source.as_ref(), value.ty.clone())); reduce_local = Some(name.clone());
                    } else if expr_has_reduce(value) {
                        self.errors.push(WgslError::non_unif(fnm, "reduction must be at top-level uniform scope", value.span, "Write `return reduce_sum(xs);`.")); return None;
                    } else { outer_locals.insert(name.clone()); }
                }
                HirStmt::ForRange { var, var_ty, start, end, inclusive, body, span } => {
                    if stmts_have_reduce(body) { self.errors.push(WgslError::non_unif(fnm, "reduction cannot be inside a `for` loop", *span, "Move reduction after the loop.")); return None; }
                    let mut mut_outer = false;
                    walk_hir_stmts(body, &mut |n| if let HirNode::Stmt(HirStmt::Assign { name, .. } | HirStmt::FieldSet { var: name, .. }) = n { if outer_locals.contains(name) { mut_outer = true; } });
                    if parallel_loop.is_none() && !mut_outer {
                        parallel_loop = Some(ParallelLoopInfo {
                            stmt_index: idx, var: var.clone(), var_ty: *var_ty, start, end, inclusive: *inclusive, body,
                            uses_primary_len: !*inclusive && is_zero_lit(start) && extract_len_container(end).is_some(),
                        });
                    }
                }
                HirStmt::Return { value: Some(val), span } => {
                    if let HirExprKind::Reduce { op, source } = &val.kind {
                        if reduce_node.is_some() { self.errors.push(WgslError::unsup(fnm, "multiple reductions in one shader", *span, "Use one reduction per `@shader`.")); return None; }
                        reduce_node = Some((*op, source.as_ref(), val.ty.clone()));
                    } else if matches!(&val.kind, HirExprKind::Var(v) if reduce_local.as_deref() == Some(v.as_str())) {
                    } else if expr_has_reduce(val) {
                        self.errors.push(WgslError::non_unif(fnm, "compound expression around reduction is invalid across workgroups", *span, "Return `reduce_sum`/`reduce_max` directly.")); return None;
                    }
                }
                other if stmts_have_reduce(std::slice::from_ref(other)) => {
                    self.errors.push(WgslError::non_unif(fnm, "reduction must execute in uniform top-level control flow", func.span, "Move reduction out of branches/loops.")); return None;
                }
                _ => {}
            }
        }
        if let Some(pl) = &parallel_loop {
            let pre_pure = func.body[..pl.stmt_index].iter().all(|s| matches!(s, HirStmt::Let { .. } | HirStmt::Pre { .. }));
            let post_ok = func.body[pl.stmt_index + 1..].iter().all(|s| match s {
                HirStmt::Return { value: None, .. } | HirStmt::Pre { .. } => true,
                HirStmt::Let { value, .. } => matches!(value.kind, HirExprKind::Reduce { .. }),
                HirStmt::Return { value: Some(v), .. } => matches!(v.kind, HirExprKind::Reduce { .. }) || matches!(&v.kind, HirExprKind::Var(n) if reduce_local.as_deref() == Some(n.as_str())),
                _ => false,
            });
            if !pre_pure || !post_ok { parallel_loop = None; }
        }
        if let (Some(pl), Some(_)) = (&parallel_loop, &reduce_node) {
            let mut has_ret = false;
            walk_hir_stmts(pl.body, &mut |n| if matches!(n, HirNode::Stmt(HirStmt::Return { .. })) { has_ret = true; });
            if has_ret { self.errors.push(WgslError::non_unif(fnm, "early `return` before workgroup reduction breaks uniformity", func.span, "Use `if/else` instead of early `return`.")); return None; }
        }
        Some((parallel_loop, reduce_node))
    }

    fn collect_needed_structs(&mut self, plans: &[EntryPlan<'a>]) {
        let mut raw = BTreeSet::new();
        let scan = |f: &HirFn, out: &mut BTreeSet<String>| {
            for p in &f.params { if let HirType::Struct(s) = &p.ty { out.insert(s.clone()); } }
            if let HirType::Struct(s) = &f.ret { out.insert(s.clone()); }
            walk_hir_stmts(&f.body, &mut |n| match n {
                HirNode::Stmt(HirStmt::Let { ty: HirType::Struct(s), .. } | HirStmt::TableRowSet { struct_name: s, .. }) => { out.insert(s.clone()); }
                HirNode::Expr(e) => {
                    if let HirType::Struct(s) = &e.ty { out.insert(s.clone()); }
                    if let HirExprKind::StructInit { struct_name: s, .. } | HirExprKind::TableRowGet { struct_name: s, .. } = &e.kind { out.insert(s.clone()); }
                }
                _ => {}
            });
        };
        for &hf in &self.helper_order { scan(hf, &mut raw); }
        for p in plans { scan(p.func, &mut raw); }
        let (mut visited, mut ordered) = (HashSet::new(), Vec::new());
        for name in raw { self.visit_struct(&name, &mut visited, &mut ordered); }
        self.needed_structs = ordered;
    }

    fn visit_struct(&self, name: &str, visited: &mut HashSet<String>, ordered: &mut Vec<String>) {
        if !visited.insert(name.into()) { return; }
        if let Some(st) = self.module.find_struct(name) {
            for f in &st.fields { if let HirType::Struct(sub) = &f.ty { self.visit_struct(sub, visited, ordered); } }
            ordered.push(name.into());
        }
    }

    fn emit_structs(&mut self) {
        for sname in self.needed_structs.clone() {
            if let Some(st) = self.module.find_struct(&sname) {
                writeln!(self.out, "struct {} {{", sanitize_wgsl_ident(&st.name)).unwrap();
                for f in &st.fields { writeln!(self.out, "    {}: {},", sanitize_wgsl_ident(&f.name), self.wgsl_type_str(&f.ty)).unwrap(); }
                writeln!(self.out, "}}\n").unwrap();
            }
        }
    }

    fn emit_bindings_and_workgroup_vars(&mut self, plans: &[EntryPlan<'a>]) {
        for plan in plans {
            writeln!(self.out, "struct {} {{", plan.uniform_struct).unwrap();
            for f in &plan.uniform_fields { writeln!(self.out, "    {}: {},", f.wgsl_name, f.ty.wgsl_storage_name()).unwrap(); }
            writeln!(self.out, "}}").unwrap();
            for &bi in &plan.binding_indices {
                let b = &self.bindings[bi];
                match &b.kind {
                    WgslBindingKind::Slice { elem_ty, .. } | WgslBindingKind::TableColumn { elem_ty, .. }
                    | WgslBindingKind::ReducePartials { elem_ty, .. } | WgslBindingKind::ScalarReturn { elem_ty } =>
                        writeln!(self.out, "@group({}) @binding({}) var<storage, {}> {}: array<{}>;", b.group, b.binding, b.access.as_str(), b.wgsl_var, elem_ty.wgsl_storage_name()).unwrap(),
                    WgslBindingKind::SharedAtomic { elem_ty, .. } =>
                        writeln!(self.out, "@group({}) @binding({}) var<storage, read_write> {}: array<atomic<{}>>;", b.group, b.binding, b.wgsl_var, elem_ty.wgsl_storage_name()).unwrap(),
                    WgslBindingKind::UniformParams { struct_name, .. } =>
                        writeln!(self.out, "@group({}) @binding({}) var<uniform> {}: {};", b.group, b.binding, b.wgsl_var, struct_name).unwrap(),
                }
            }
            if let Some(r) = &plan.reduction {
                writeln!(self.out, "var<workgroup> {}: array<{}, {}>;", r.wg_buf_var, r.elem_ty.wgsl_name(), plan.workgroup_size).unwrap();
            }
            writeln!(self.out).unwrap();
        }
    }

    fn emit_helpers(&mut self) {
        for &hf in &self.helper_order.clone() {
            let (mut ctx, mut sig, mut mcopies) = (EmitCtx::for_helper(hf), Vec::with_capacity(hf.params.len()), Vec::new());
            for p in &hf.params {
                let (sn, wt) = (sanitize_wgsl_ident(&p.name), self.wgsl_type_str(&p.ty));
                if p.is_inout { ctx.inout_params.insert(p.name.clone()); sig.push(format!("{sn}: ptr<function, {wt}>")); }
                else if p.is_mut { let raw = format!("v_in_{sn}"); sig.push(format!("{raw}: {wt}")); mcopies.push((sn, wt, raw)); }
                else { sig.push(format!("{sn}: {wt}")); }
            }
            let ret = if hf.ret == HirType::Prim(PrimType::Void) { String::new() } else { format!(" -> {}", self.wgsl_type_str(&hf.ret)) };
            writeln!(self.out, "fn {}({}){ret} {{", sanitize_wgsl_ident(&hf.name), sig.join(", ")).unwrap();
            for (sn, wt, raw) in mcopies { writeln!(self.out, "    var {sn}: {wt} = {raw};").unwrap(); }
            self.emit_stmts(&hf.body, &mut ctx, "    ");
            writeln!(self.out, "}}\n").unwrap();
        }
    }

    fn emit_entry_point(&mut self, plan: &EntryPlan<'a>) {
        let (mut ctx, wg, ep) = (EmitCtx::for_entry(plan), plan.workgroup_size, sanitize_wgsl_ident(&plan.func.name));
        let extra = if plan.reduction.is_some() { ",\n    @builtin(num_workgroups) num_wg: vec3<u32>" } else { "" };
        writeln!(self.out, "@compute @workgroup_size({wg}, 1, 1)\nfn {ep}(\n    @builtin(global_invocation_id) gid: vec3<u32>,\n    @builtin(local_invocation_id) lid: vec3<u32>,\n    @builtin(workgroup_id) wid: vec3<u32>{extra}\n) {{").unwrap();
        match plan.entry_kind {
            WgslEntryKind::ElementWise => {
                let pl = plan.parallel_loop.as_ref().unwrap();
                writeln!(self.out, "    let idx: u32 = gid.x;\n    if (idx >= {}.len) {{ return; }}", plan.uniform_var).unwrap();
                for s in &plan.func.body[..pl.stmt_index] { self.emit_stmt(s, &mut ctx, "    "); }
                if !pl.uses_primary_len {
                    let (se, ee) = (self.emit_expr(pl.start, &mut ctx, "    "), self.emit_expr(pl.end, &mut ctx, "    "));
                    writeln!(self.out, "    let v_pstart: u32 = {};\n    let v_pend: u32 = {};\n    if (idx < v_pstart || idx {} v_pend) {{ return; }}",
                        ensure_u32(&se, &pl.start.ty), ensure_u32(&ee, &pl.end.ty), if pl.inclusive { ">" } else { ">=" }).unwrap();
                }
                let (ivar, ity) = (sanitize_wgsl_ident(&pl.var), self.wgsl_type_str(&HirType::Prim(pl.var_ty)));
                writeln!(self.out, "    let {ivar}: {ity} = {};", if pl.var_ty == PrimType::U32 { "idx".into() } else { format!("{ity}(idx)") }).unwrap();
                self.emit_stmts(pl.body, &mut ctx, "    ");
                for s in &plan.func.body[pl.stmt_index + 1..] { if !matches!(s, HirStmt::Return { value: None, .. }) { self.emit_stmt(s, &mut ctx, "    "); } }
            }
            WgslEntryKind::WorkgroupReduce { .. } => self.emit_workgroup_reduction(plan, plan.reduction.as_ref().unwrap()),
            WgslEntryKind::FusedElementWiseAndReduce { .. } => {
                let (pl, red) = (plan.parallel_loop.as_ref().unwrap(), plan.reduction.as_ref().unwrap());
                for s in &plan.func.body[..pl.stmt_index] { self.emit_stmt(s, &mut ctx, "    "); }
                writeln!(self.out, "    let v_total_t: u32 = num_wg.x * {wg}u;\n    let v_iters: u32 = ({u}.len + v_total_t - 1u) / v_total_t;", u = plan.uniform_var).unwrap();
                let rguard = if !pl.uses_primary_len {
                    let (se, ee) = (self.emit_expr(pl.start, &mut ctx, "    "), self.emit_expr(pl.end, &mut ctx, "    "));
                    writeln!(self.out, "    let v_pstart: u32 = {};\n    let v_pend: u32 = {};", ensure_u32(&se, &pl.start.ty), ensure_u32(&ee, &pl.end.ty)).unwrap();
                    format!("idx < {}.len && idx >= v_pstart && idx {} v_pend", plan.uniform_var, if pl.inclusive { "<=" } else { "<" })
                } else { format!("idx < {}.len", plan.uniform_var) };
                let (ivar, ity) = (sanitize_wgsl_ident(&pl.var), self.wgsl_type_str(&HirType::Prim(pl.var_ty)));
                writeln!(self.out, "    for (var v_it: u32 = 0u; v_it < v_iters; v_it += 1u) {{\n        let idx: u32 = gid.x + v_it * v_total_t;\n        if ({rguard}) {{\n            let {ivar}: {ity} = {};",
                    if pl.var_ty == PrimType::U32 { "idx".into() } else { format!("{ity}(idx)") }).unwrap();
                self.emit_stmts(pl.body, &mut ctx, "            ");
                writeln!(self.out, "        }}\n    }}").unwrap();
                self.emit_workgroup_reduction(plan, red);
            }
            WgslEntryKind::SingleInvocation => {
                writeln!(self.out, "    let idx: u32 = gid.x;\n    if (idx != 0u) {{ return; }}").unwrap();
                self.emit_stmts(&plan.func.body, &mut ctx, "    ");
            }
        }
        writeln!(self.out, "}}\n").unwrap();
    }

    fn emit_workgroup_reduction(&mut self, plan: &EntryPlan<'a>, red: &ReduceSpec) {
        let (wg, ty, ident) = (plan.workgroup_size, red.elem_ty.wgsl_name(), red.elem_ty.reduce_identity_wgsl(red.op).unwrap());
        let (u, src, wgb, outp) = (&plan.uniform_var, &red.source_buf_var, &red.wg_buf_var, &red.out_partials_var);
        let c_acc = if red.op == ReduceOp::Sum { format!("v_acc = v_acc + {src}[v_gidx];") } else { format!("v_acc = max(v_acc, {src}[v_gidx]);") };
        let c_tree = if red.op == ReduceOp::Sum { format!("{wgb}[v_tid] = {wgb}[v_tid] + {wgb}[v_tid + v_stride];") } else { format!("{wgb}[v_tid] = max({wgb}[v_tid], {wgb}[v_tid + v_stride]);") };
        writeln!(self.out, "    let v_tid: u32 = lid.x;\n    let v_red_threads: u32 = num_wg.x * {wg}u;\n    let v_red_iters: u32 = ({u}.len + v_red_threads - 1u) / v_red_threads;\n    var v_acc: {ty} = {ident};\n    for (var v_ri: u32 = 0u; v_ri < v_red_iters; v_ri += 1u) {{\n        let v_gidx: u32 = gid.x + v_ri * v_red_threads;\n        if (v_gidx < {u}.len) {{ {c_acc} }}\n    }}\n    {wgb}[v_tid] = v_acc;\n    workgroupBarrier();\n    var v_stride: u32 = {}u;\n    while (v_stride > 0u) {{\n        if (v_tid < v_stride) {{ {c_tree} }}\n        workgroupBarrier();\n        v_stride = v_stride >> 1u;\n    }}\n    if (v_tid == 0u) {{ {outp}[wid.x] = {wgb}[0u]; }}", wg >> 1).unwrap();
    }

    fn emit_stmts<'p>(&mut self, stmts: &[HirStmt], ctx: &mut EmitCtx<'p, 'a>, ind: &str) {
        for s in stmts { self.emit_stmt(s, ctx, ind); }
    }

    fn emit_stmt<'p>(&mut self, stmt: &HirStmt, ctx: &mut EmitCtx<'p, 'a>, ind: &str) {
        match stmt {
            HirStmt::Let { name, is_mut, ty, value, .. } => {
                let rhs = self.emit_expr(value, ctx, ind);
                if *ty == HirType::Prim(PrimType::Void) { writeln!(self.out, "{ind}{rhs};").unwrap(); return; }
                writeln!(self.out, "{ind}{} {}: {} = {rhs};", if *is_mut { "var" } else { "let" }, sanitize_wgsl_ident(name), self.wgsl_type_str(ty)).unwrap();
                ctx.shadowed.insert(name.clone());
            }
            HirStmt::Assign { name, value, .. } => {
                let (rhs, sn) = (self.emit_expr(value, ctx, ind), sanitize_wgsl_ident(name));
                writeln!(self.out, "{ind}{}{sn} = {rhs};", if ctx.inout_params.contains(name) { "*" } else { "" }).unwrap();
            }
            HirStmt::FieldSet { var, path, value, .. } => {
                let (rhs, sn) = (self.emit_expr(value, ctx, ind), sanitize_wgsl_ident(var));
                let fp = path.iter().map(|s| sanitize_wgsl_ident(s)).collect::<Vec<_>>().join(".");
                if ctx.inout_params.contains(var) { writeln!(self.out, "{ind}(*{sn}).{fp} = {rhs};").unwrap(); }
                else { writeln!(self.out, "{ind}{sn}.{fp} = {rhs};").unwrap(); }
            }
            HirStmt::IndexSet { target, index, value, .. } => {
                let (is, vs) = (self.emit_expr(index, ctx, ind), self.emit_expr(value, ctx, ind));
                if let Some((b, et, _, _)) = ctx.entry.and_then(|p| p.slice_bufs.get(target)) {
                    writeln!(self.out, "{ind}{b}[{}] = {};", ensure_u32(&is, &index.ty), store_scalar(vs, *et)).unwrap();
                }
            }
            HirStmt::TableColSet { table, col_index, index, value, .. } => {
                let (is, vs) = (self.emit_expr(index, ctx, ind), self.emit_expr(value, ctx, ind));
                if let Some((b, et, _)) = ctx.entry.and_then(|p| p.table_col_bufs.get(&(table.clone(), *col_index))) {
                    writeln!(self.out, "{ind}{b}[{}] = {};", ensure_u32(&is, &index.ty), store_scalar(vs, *et)).unwrap();
                }
            }
            HirStmt::TableRowSet { table, struct_name, index, value, .. } => {
                let (is, vs, trow, tidx) = (self.emit_expr(index, ctx, ind), self.emit_expr(value, ctx, ind), self.fresh_tmp("row"), self.fresh_tmp("ridx"));
                writeln!(self.out, "{ind}let {tidx}: u32 = {};\n{ind}let {trow}: {} = {vs};", ensure_u32(&is, &index.ty), sanitize_wgsl_ident(struct_name)).unwrap();
                if let Some(layout) = self.module.soa_layout(struct_name).cloned() {
                    for c in &layout.columns {
                        if let Some((b, et, _)) = ctx.entry.and_then(|p| p.table_col_bufs.get(&(table.clone(), c.col_index))) {
                            let fp = c.segments.iter().map(|s| sanitize_wgsl_ident(s)).collect::<Vec<_>>().join(".");
                            writeln!(self.out, "{ind}{b}[{tidx}] = {};", store_scalar(format!("{trow}.{fp}"), *et)).unwrap();
                        }
                    }
                }
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let c = self.emit_expr(cond, ctx, ind);
                writeln!(self.out, "{ind}if ({c}) {{").unwrap();
                self.emit_stmts(then_body, &mut ctx.clone(), &format!("{ind}    "));
                if else_body.is_empty() { writeln!(self.out, "{ind}}}").unwrap(); }
                else { writeln!(self.out, "{ind}}} else {{").unwrap(); self.emit_stmts(else_body, &mut ctx.clone(), &format!("{ind}    ")); writeln!(self.out, "{ind}}}").unwrap(); }
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let (s, e, etmp) = (self.emit_expr(start, ctx, ind), self.emit_expr(end, ctx, ind), self.fresh_tmp("end"));
                let (wt, sn) = (self.wgsl_type_str(&HirType::Prim(*var_ty)), sanitize_wgsl_ident(var));
                writeln!(self.out, "{ind}let {etmp}: {wt} = {e};\n{ind}for (var {sn}: {wt} = {s}; {sn} {} {etmp}; {sn} += {}) {{",
                    if *inclusive { "<=" } else { "<" }, if *var_ty == PrimType::U32 { "1u" } else { "1i" }).unwrap();
                let mut bctx = ctx.clone(); bctx.shadowed.insert(var.clone());
                self.emit_stmts(body, &mut bctx, &format!("{ind}    "));
                writeln!(self.out, "{ind}}}").unwrap();
            }
            HirStmt::While { cond, body, .. } => {
                let c = self.emit_expr(cond, ctx, ind);
                writeln!(self.out, "{ind}while ({c}) {{").unwrap();
                self.emit_stmts(body, &mut ctx.clone(), &format!("{ind}    "));
                writeln!(self.out, "{ind}}}").unwrap();
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                let (sc, tmp) = (self.emit_expr(scrutinee, ctx, ind), self.fresh_tmp("match"));
                writeln!(self.out, "{ind}let {tmp}: {} = {sc};", self.wgsl_type_str(&scrutinee.ty)).unwrap();
                self.emit_match_arms(&tmp, &scrutinee.ty, arms, None, ctx, ind);
            }
            HirStmt::Return { value, .. } => {
                if let Some(plan) = ctx.entry {
                    if let (Some(val), Some((rv, et))) = (value, &plan.scalar_ret_buf) {
                        let v = self.emit_expr(val, ctx, ind);
                        writeln!(self.out, "{ind}{rv}[0u] = {};", store_scalar(v, *et)).unwrap();
                    }
                    writeln!(self.out, "{ind}return;").unwrap();
                } else if let Some(val) = value {
                    let v = self.emit_expr(val, ctx, ind);
                    writeln!(self.out, "{ind}return {v};").unwrap();
                } else { writeln!(self.out, "{ind}return;").unwrap(); }
            }
            HirStmt::Lease { body, .. } => { writeln!(self.out, "{ind}{{").unwrap(); self.emit_stmts(body, &mut ctx.clone(), &format!("{ind}    ")); writeln!(self.out, "{ind}}}").unwrap(); }
            HirStmt::Pre { .. } => writeln!(self.out, "{ind}// precondition verified statically").unwrap(),
            HirStmt::AwaitSlot { .. } => {}
            HirStmt::ExprStmt { expr, .. } => {
                let s = self.emit_expr(expr, ctx, ind);
                writeln!(self.out, "{ind}{}{s};", if expr.ty == HirType::Prim(PrimType::Void) { "" } else { "_ = " }).unwrap();
            }
        }
    }

    fn emit_match_arms<'p>(&mut self, sc: &str, sc_ty: &HirType, arms: &[HirMatchArm], dst: Option<&str>, ctx: &mut EmitCtx<'p, 'a>, ind: &str) {
        for (i, arm) in arms.iter().enumerate() {
            let (mut actx, mut bind) = (ctx.clone(), None);
            let cond = match &arm.pattern {
                HirPattern::Wildcard => None,
                HirPattern::Binding(b) => { actx.shadowed.insert(b.clone()); bind = Some(format!("{ind}    let {}: {} = {sc};", sanitize_wgsl_ident(b), self.wgsl_type_str(sc_ty))); None }
                HirPattern::IntLit(v) => Some(format!("({sc} == {})", if *sc_ty == HirType::Prim(PrimType::U32) { fmt_wgsl_u32(*v as u64) } else { fmt_wgsl_i32(*v) })),
                HirPattern::BoolLit(b) => Some(format!("({sc} == {})", if *b { "true" } else { "false" })),
                HirPattern::Variant { tag, .. } => Some(format!("({sc} == {tag}u)")),
            };
            match (i == 0, cond) {
                (true, Some(c)) => writeln!(self.out, "{ind}if ({c}) {{").unwrap(),
                (true, None) => writeln!(self.out, "{ind}{{").unwrap(),
                (false, Some(c)) => writeln!(self.out, "{ind}}} else if ({c}) {{").unwrap(),
                (false, None) => writeln!(self.out, "{ind}}} else {{").unwrap(),
            }
            if let Some(d) = bind { writeln!(self.out, "{d}").unwrap(); }
            let inner = format!("{ind}    ");
            self.emit_stmts(&arm.body, &mut actx, &inner);
            if let Some(val) = &arm.value { let v = self.emit_expr(val, &mut actx, &inner); if let Some(d) = dst { writeln!(self.out, "{inner}{d} = {v};").unwrap(); } }
            if i + 1 == arms.len() { writeln!(self.out, "{ind}}}").unwrap(); }
        }
    }

    fn emit_expr<'p>(&mut self, expr: &HirExpr, ctx: &mut EmitCtx<'p, 'a>, ind: &str) -> String {
        match &expr.kind {
            HirExprKind::IntLit(v) => if expr.ty == HirType::Prim(PrimType::U32) { fmt_wgsl_u32(*v as u64) } else { fmt_wgsl_i32(*v) },
            HirExprKind::UIntLit(v) => if expr.ty == HirType::Prim(PrimType::I32) { fmt_wgsl_i32(*v as i64) } else { fmt_wgsl_u32(*v) },
            HirExprKind::FloatLit(v) => fmt_wgsl_f32(*v).unwrap_or_else(|m| { self.errors.push(WgslError::unsup(ctx.fn_name, m, expr.span, "Use finite f32 literals.")); "0.0f".into() }),
            HirExprKind::BoolLit(b) => if *b { "true".into() } else { "false".into() },
            HirExprKind::VoidLit => String::new(),
            HirExprKind::Var(n) => {
                if !ctx.shadowed.contains(n) {
                    if let Some(p) = ctx.entry {
                        if let Some((uf, st)) = p.scalar_params.get(n) {
                            let a = format!("{}.{uf}", p.uniform_var);
                            return if *st == WgslScalarTy::Bool { format!("({a} != 0u)") } else { a };
                        }
                    }
                    if ctx.inout_params.contains(n) { return format!("(*{})", sanitize_wgsl_ident(n)); }
                }
                sanitize_wgsl_ident(n)
            }
            HirExprKind::Unary { op, expr: inner } => {
                let sym = match op { UnaryOp::Neg => "-", UnaryOp::Not => "!", UnaryOp::BitNot => "~" };
                format!("({sym}({}))", self.emit_expr(inner, ctx, ind))
            }
            HirExprKind::Binary { op, lhs, rhs } => {
                let (l, r) = (self.emit_expr(lhs, ctx, ind), self.emit_expr(rhs, ctx, ind));
                match op {
                    BinOp::Shl => format!("({l} << ({} & 31u))", ensure_u32(&r, &rhs.ty)),
                    BinOp::Shr => format!("({l} >> ({} & 31u))", ensure_u32(&r, &rhs.ty)),
                    _ => {
                        let sym = match op {
                            BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*", BinOp::Div => "/", BinOp::Rem => "%",
                            BinOp::BitAnd => "&", BinOp::BitOr => "|", BinOp::BitXor => "^", BinOp::Eq => "==", BinOp::Ne => "!=",
                            BinOp::Lt => "<", BinOp::Le => "<=", BinOp::Gt => ">", BinOp::Ge => ">=", BinOp::And => "&&", BinOp::Or => "||",
                            BinOp::Shl | BinOp::Shr => unreachable!(),
                        };
                        format!("({l} {sym} {r})")
                    }
                }
            }
            HirExprKind::Cast { expr: inner, to } => {
                let ie = self.emit_expr(inner, ctx, ind);
                match (&inner.ty, to) {
                    (HirType::Prim(PrimType::F32), PrimType::I32) => format!("i32(clamp({ie}, -2147483648.0f, 2147483520.0f))"),
                    (HirType::Prim(PrimType::F32), PrimType::U32) => format!("u32(clamp({ie}, 0.0f, 4294967040.0f))"),
                    _ => format!("{}({ie})", WgslScalarTy::from_prim(*to).map(|t| t.wgsl_name()).unwrap_or("f32")),
                }
            }
            HirExprKind::Intrinsic { op, args } => {
                let fa: Vec<String> = args.iter().map(|a| self.emit_expr(a, ctx, ind)).collect();
                match op {
                    MathOp::Sqrt | MathOp::Abs | MathOp::Min | MathOp::Max | MathOp::Floor | MathOp::Ceil
                    | MathOp::Clamp | MathOp::Sin | MathOp::Cos | MathOp::Atan2 | MathOp::Exp
                    | MathOp::Fract | MathOp::Mix | MathOp::Smoothstep => format!("{}({})", op.name(), fa.join(", ")),
                    MathOp::FastSin => format!("sin({})", fa[0]),
                    MathOp::FastCos => format!("cos({})", fa[0]),
                    MathOp::PackRgba8 => format!(
                        "(u32(clamp({}, 0.0f, 1.0f) * 255.0f + 0.5f) | (u32(clamp({}, 0.0f, 1.0f) * 255.0f + 0.5f) << 8u) | (u32(clamp({}, 0.0f, 1.0f) * 255.0f + 0.5f) << 16u) | (u32(clamp({}, 0.0f, 1.0f) * 255.0f + 0.5f) << 24u))",
                        fa[0], fa[1], fa[2], fa[3]
                    ),
                }
            }
            HirExprKind::Call { callee, args, .. } => {
                let ps: Vec<HirParam> = self.fn_map.get(callee.as_str()).map(|f| f.params.clone()).unwrap_or_default();
                let fa: Vec<String> = args.iter().enumerate().map(|(i, a)| {
                    if ps.get(i).map(|p| p.is_inout).unwrap_or(false) {
                        if let HirExprKind::Var(vn) = &a.kind {
                            return if ctx.inout_params.contains(vn) { sanitize_wgsl_ident(vn) } else { format!("&{}", sanitize_wgsl_ident(vn)) };
                        }
                    }
                    self.emit_expr(a, ctx, ind)
                }).collect();
                format!("{}({})", sanitize_wgsl_ident(callee), fa.join(", "))
            }
            HirExprKind::StructInit { struct_name, fields } => {
                let names: Vec<String> = self.module.find_struct(struct_name).map(|st| st.fields.iter().map(|f| f.name.clone()).collect())
                    .unwrap_or_else(|| fields.iter().map(|(n, _)| n.clone()).collect());
                let vals: Vec<String> = names.into_iter().filter_map(|fnm| fields.iter().find(|(n, _)| n == &fnm).map(|(_, fe)| self.emit_expr(fe, ctx, ind))).collect();
                format!("{}({})", sanitize_wgsl_ident(struct_name), vals.join(", "))
            }
            HirExprKind::FieldGet { base, field } => format!("({}).{}", self.emit_expr(base, ctx, ind), sanitize_wgsl_ident(field)),
            HirExprKind::TableLen { table } => ctx.entry.map(|p| {
                if p.primary_container.as_deref() == Some(table.as_str()) { format!("{}.len", p.uniform_var) }
                else { p.table_first_col.get(table).map(|fc| format!("arrayLength(&{fc})")).unwrap_or_else(|| "0u".into()) }
            }).unwrap_or_else(|| "0u".into()),
            HirExprKind::SliceLen { slice } => ctx.entry.map(|p| match &slice.kind {
                HirExprKind::Var(s) if p.primary_container.as_deref() == Some(s.as_str()) => format!("{}.len", p.uniform_var),
                HirExprKind::Var(s) => p.slice_bufs.get(s).map(|(b, ..)| format!("arrayLength(&{b})")).unwrap_or_else(|| "0u".into()),
                HirExprKind::TableColSlice { table, .. } if p.primary_container.as_deref() == Some(table.as_str()) => format!("{}.len", p.uniform_var),
                HirExprKind::TableColSlice { table, col_index, .. } => p.table_col_bufs.get(&(table.clone(), *col_index)).map(|(b, ..)| format!("arrayLength(&{b})")).unwrap_or_else(|| "0u".into()),
                _ => "0u".into(),
            }).unwrap_or_else(|| "0u".into()),
            HirExprKind::SharedLen { target } => ctx.entry.map(|p| {
                if p.primary_container.as_deref() == Some(target.as_str()) { format!("{}.len", p.uniform_var) }
                else { p.slice_bufs.get(target).map(|(b, ..)| format!("arrayLength(&{b})")).unwrap_or_else(|| "0u".into()) }
            }).unwrap_or_else(|| "0u".into()),
            HirExprKind::TableColGet { table, col_index, index, .. } => {
                let iu = ensure_u32(&self.emit_expr(index, ctx, ind), &index.ty);
                ctx.entry.and_then(|p| p.table_col_bufs.get(&(table.clone(), *col_index))).map(|(b, et, _)| load_buf(b, &iu, *et)).unwrap_or_else(|| "0u".into())
            }
            HirExprKind::TableRowGet { table, struct_name, index } => {
                let (is, ti) = (self.emit_expr(index, ctx, ind), self.fresh_tmp("ridx"));
                writeln!(self.out, "{ind}let {ti}: u32 = {};", ensure_u32(&is, &index.ty)).unwrap();
                self.reconstruct_soa_struct(table, struct_name, &[], &ti, ctx)
            }
            HirExprKind::SliceGet { slice, index } => {
                let iu = ensure_u32(&self.emit_expr(index, ctx, ind), &index.ty);
                ctx.entry.and_then(|p| match &slice.kind {
                    HirExprKind::Var(s) => p.slice_bufs.get(s).map(|(b, et, ..)| load_buf(b, &iu, *et)),
                    HirExprKind::TableColSlice { table, col_index, .. } => p.table_col_bufs.get(&(table.clone(), *col_index)).map(|(b, et, _)| load_buf(b, &iu, *et)),
                    _ => None,
                }).unwrap_or_else(|| "0u".into())
            }
            HirExprKind::SharedAtomicLoad { target, index } => {
                let iu = ensure_u32(&self.emit_expr(index, ctx, ind), &index.ty);
                let bv = ctx.entry.and_then(|p| p.slice_bufs.get(target)).map(|(b, ..)| b.as_str()).unwrap_or(target);
                format!("atomicLoad(&{bv}[{iu}])")
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let (iu, vs) = (ensure_u32(&self.emit_expr(index, ctx, ind), &index.ty), self.emit_expr(value, ctx, ind));
                let bv = ctx.entry.and_then(|p| p.slice_bufs.get(target)).map(|(b, ..)| b.as_str()).unwrap_or(target);
                format!("atomicAdd(&{bv}[{iu}], {vs})")
            }
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let (iu, vs) = (ensure_u32(&self.emit_expr(index, ctx, ind), &index.ty), self.emit_expr(value, ctx, ind));
                let bv = ctx.entry.and_then(|p| p.slice_bufs.get(target)).map(|(b, ..)| b.as_str()).unwrap_or(target);
                format!("atomicStore(&{bv}[{iu}], {vs})")
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                let (tmp, wt, c, inner) = (self.fresh_tmp("if"), self.wgsl_type_str(&expr.ty), self.emit_expr(cond, ctx, ind), format!("{ind}    "));
                writeln!(self.out, "{ind}var {tmp}: {wt};\n{ind}if ({c}) {{").unwrap();
                let tv = self.emit_expr(then_expr, ctx, &inner);
                writeln!(self.out, "{inner}{tmp} = {tv};\n{ind}}} else {{").unwrap();
                let ev = self.emit_expr(else_expr, ctx, &inner);
                writeln!(self.out, "{inner}{tmp} = {ev};\n{ind}}}").unwrap();
                tmp
            }
            HirExprKind::MatchExpr { scrutinee, arms } => {
                let (tmp, sc_t) = (self.fresh_tmp("mres"), self.fresh_tmp("match"));
                let (wt, st, sc) = (self.wgsl_type_str(&expr.ty), self.wgsl_type_str(&scrutinee.ty), self.emit_expr(scrutinee, ctx, ind));
                writeln!(self.out, "{ind}var {tmp}: {wt};\n{ind}let {sc_t}: {st} = {sc};").unwrap();
                self.emit_match_arms(&sc_t, &scrutinee.ty, arms, Some(&tmp), ctx, ind);
                tmp
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                let inner = format!("{ind}    ");
                if let Some(t) = tail {
                    let tmp = self.fresh_tmp("blk");
                    writeln!(self.out, "{ind}var {tmp}: {};\n{ind}{{", self.wgsl_type_str(&expr.ty)).unwrap();
                    let mut bctx = ctx.clone(); self.emit_stmts(stmts, &mut bctx, &inner);
                    let tv = self.emit_expr(t, &mut bctx, &inner);
                    writeln!(self.out, "{inner}{tmp} = {tv};\n{ind}}}").unwrap();
                    tmp
                } else { writeln!(self.out, "{ind}{{").unwrap(); self.emit_stmts(stmts, &mut ctx.clone(), &inner); writeln!(self.out, "{ind}}}").unwrap(); String::new() }
            }
            _ => "0u".into(),
        }
    }

    fn reconstruct_soa_struct<'p>(&self, table: &str, sname: &str, prefix: &[String], iv: &str, ctx: &EmitCtx<'p, 'a>) -> String {
        let Some(st) = self.module.find_struct(sname) else { return format!("{}()", sanitize_wgsl_ident(sname)); };
        let layout = ctx.entry.and_then(|p| p.func.params.iter().find(|pr| pr.name == table)).and_then(|pr| match &pr.ty {
            HirType::Table(sn) => self.module.soa_layout(sn), _ => None,
        });
        let args: Vec<String> = st.fields.iter().filter_map(|f| {
            let mut next = prefix.to_vec(); next.push(f.name.clone());
            match &f.ty {
                HirType::Struct(sub) => Some(self.reconstruct_soa_struct(table, sub, &next, iv, ctx)),
                HirType::Prim(_) => {
                    let c = layout?.find_column(&next.join("."))?;
                    let (b, et, _) = ctx.entry?.table_col_bufs.get(&(table.to_string(), c.col_index))?;
                    Some(load_buf(b, iv, *et))
                }
                _ => None,
            }
        }).collect();
        format!("{}({})", sanitize_wgsl_ident(sname), args.join(", "))
    }

    fn wgsl_type_str(&self, ty: &HirType) -> String {
        match ty {
            HirType::Prim(p) => WgslScalarTy::from_prim(*p).map(|s| s.wgsl_name()).unwrap_or("u32").into(),
            HirType::Struct(s) => sanitize_wgsl_ident(s),
            _ => "u32".into(),
        }
    }
}

#[derive(Clone)]
struct EmitCtx<'p, 'a> { fn_name: &'a str, entry: Option<&'p EntryPlan<'a>>, inout_params: HashSet<String>, shadowed: HashSet<String> }
impl<'p, 'a> EmitCtx<'p, 'a> {
    fn for_helper(f: &'a HirFn) -> Self { Self { fn_name: &f.name, entry: None, inout_params: HashSet::new(), shadowed: HashSet::new() } }
    fn for_entry(p: &'p EntryPlan<'a>) -> Self { Self { fn_name: &p.func.name, entry: Some(p), inout_params: HashSet::new(), shadowed: HashSet::new() } }
}

fn ensure_u32(s: &str, ty: &HirType) -> String { if *ty == HirType::Prim(PrimType::U32) { s.into() } else { format!("u32({s})") } }
fn is_zero_lit(e: &HirExpr) -> bool { matches!(e.kind, HirExprKind::IntLit(0) | HirExprKind::UIntLit(0)) }
fn extract_len_container(e: &HirExpr) -> Option<String> {
    match &e.kind {
        HirExprKind::TableLen { table } => Some(table.clone()),
        HirExprKind::SharedLen { target } => Some(target.clone()),
        HirExprKind::SliceLen { slice } => match &slice.kind {
            HirExprKind::Var(v) => Some(v.clone()), HirExprKind::TableColSlice { table, .. } => Some(table.clone()), _ => None,
        },
        _ => None,
    }
}

enum HirNode<'a> { Stmt(&'a HirStmt), Expr(&'a HirExpr) }

fn walk_hir_stmts<'a>(stmts: &'a [HirStmt], f: &mut impl FnMut(HirNode<'a>)) {
    for s in stmts {
        f(HirNode::Stmt(s));
        match s {
            HirStmt::Let { value, .. } | HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
            | HirStmt::Return { value: Some(value), .. } | HirStmt::Pre { cond: value, .. } | HirStmt::ExprStmt { expr: value, .. } => walk_hir_expr(value, f),
            HirStmt::IndexSet { index, value, .. } | HirStmt::TableColSet { index, value, .. } | HirStmt::TableRowSet { index, value, .. } => { walk_hir_expr(index, f); walk_hir_expr(value, f); }
            HirStmt::If { cond, then_body, else_body, .. } => { walk_hir_expr(cond, f); walk_hir_stmts(then_body, f); walk_hir_stmts(else_body, f); }
            HirStmt::ForRange { start, end, body, .. } => { walk_hir_expr(start, f); walk_hir_expr(end, f); walk_hir_stmts(body, f); }
            HirStmt::While { cond, body, .. } => { walk_hir_expr(cond, f); walk_hir_stmts(body, f); }
            HirStmt::Match { scrutinee, arms, .. } => {
                walk_hir_expr(scrutinee, f);
                for a in arms { walk_hir_stmts(&a.body, f); if let Some(v) = &a.value { walk_hir_expr(v, f); } }
            }
            HirStmt::Lease { body, .. } => walk_hir_stmts(body, f),
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { .. } => {}
        }
    }
}

fn walk_hir_expr<'a>(expr: &'a HirExpr, f: &mut impl FnMut(HirNode<'a>)) {
    f(HirNode::Expr(expr));
    match &expr.kind {
        HirExprKind::MatchExpr { arms, .. } => { for a in arms { walk_hir_stmts(&a.body, f); } }
        HirExprKind::BlockExpr { stmts, .. } => walk_hir_stmts(stmts, f),
        _ => {}
    }
    expr.for_each_child(&mut |c| walk_hir_expr(c, f));
}

fn stmts_have_reduce(stmts: &[HirStmt]) -> bool {
    let mut found = false;
    walk_hir_stmts(stmts, &mut |n| if matches!(n, HirNode::Expr(e) if matches!(e.kind, HirExprKind::Reduce { .. })) { found = true; });
    found
}
fn expr_has_reduce(expr: &HirExpr) -> bool {
    let mut found = false;
    walk_hir_expr(expr, &mut |n| if matches!(n, HirNode::Expr(e) if matches!(e.kind, HirExprKind::Reduce { .. })) { found = true; });
    found
}
