// SPDX-License-Identifier: Apache-2.0
//! 100% General Ring-0 `VuroHIR v1.5 -> CUDA PTX ISA 7.8 (sm_86)` Compiler.
//! Lowers arbitrary `@shader(workgroup = N)` Vuro v1.5 modules (Auto-SoA `Table<T>`,
//! `Slice<T>`, `SharedSlice<u32|i32>`, flat structs via SROA, pure helpers via register
//! inlining with `inout`, `fma.rn.f32`, branches/loops/matches, and associative
//! `reduce_sum`/`reduce_max` via `shfl.sync.bfly.b32` + `.shared` + `bar.sync 0`)
//! directly to CUDA `sm_86` PTX with zero `nvcc` calls and zero templates.

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write as _};
use std::time::Instant;

use linear_contract_checker::{check_module, CheckReport, Severity};
use verify_ir_tv::{optimize_hir_with_report, verify_hir_pair};
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::{
    BinOp, EffectKind, HirExpr, HirExprKind, HirFn, HirMatchArm, HirModule, HirPattern, HirStmt,
    HirType, PrimType, ReduceOp, Span, UnaryOp,
};

pub const PTX_ISA_VERSION: &str = "7.8";
pub const PTX_TARGET_ARCH: &str = "sm_86";
pub const MAX_PTX_WORKGROUP_SIZE: u32 = 1024;
const WARP_SIZE: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PtxScalarTy { F32, I32, U32, Bool }

impl PtxScalarTy {
    pub fn from_prim(p: PrimType) -> Option<Self> {
        match p { PrimType::F32 => Some(Self::F32), PrimType::I32 => Some(Self::I32), PrimType::U32 => Some(Self::U32), PrimType::Bool => Some(Self::Bool), _ => None }
    }
    pub const fn name(self) -> &'static str { match self { Self::F32 => "f32", Self::I32 => "i32", Self::U32 => "u32", Self::Bool => "bool" } }
    pub const fn ptx_reg_ty(self) -> &'static str { match self { Self::F32 => "f32", Self::I32 => "s32", Self::U32 => "u32", Self::Bool => "pred" } }
    pub const fn ptx_mem_ty(self) -> &'static str { match self { Self::F32 => "f32", Self::I32 => "s32", Self::U32 | Self::Bool => "u32" } }
    pub const fn is_numeric(self) -> bool { !matches!(self, Self::Bool) }
    pub const fn byte_size(self) -> u32 { 4 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtxAccess { Read, ReadWrite, ScalarParam }
impl PtxAccess {
    pub const fn as_str(self) -> &'static str { match self { Self::Read => "read", Self::ReadWrite => "read_write", Self::ScalarParam => "scalar" } }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtxParamKind {
    Slice { param_name: String, elem_ty: PtxScalarTy },
    TableColumn { param_name: String, struct_name: String, col_path: String, col_index: usize, elem_ty: PtxScalarTy },
    SharedAtomic { param_name: String, elem_ty: PtxScalarTy },
    Len { container: Option<String> },
    Scalar { param_name: String, ty: PtxScalarTy },
    ReducePartials { op: ReduceOp, source_desc: String, elem_ty: PtxScalarTy },
    ScalarReturn { elem_ty: PtxScalarTy },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtxParamDesc { pub index: usize, pub ptx_name: String, pub ptx_ty: String, pub access: PtxAccess, pub kind: PtxParamKind }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtxEntryKind {
    ElementWise,
    WorkgroupReduce { op: ReduceOp, elem_ty: PtxScalarTy },
    FusedElementWiseAndReduce { op: ReduceOp, elem_ty: PtxScalarTy },
    SingleInvocation,
}
impl PtxEntryKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ElementWise => "element_wise",
            Self::WorkgroupReduce { op: ReduceOp::Sum, .. } => "warp_reduce_sum",
            Self::WorkgroupReduce { op: ReduceOp::Max, .. } => "warp_reduce_max",
            Self::FusedElementWiseAndReduce { op: ReduceOp::Sum, .. } => "fused_warp_reduce_sum",
            Self::FusedElementWiseAndReduce { op: ReduceOp::Max, .. } => "fused_warp_reduce_max",
            Self::SingleInvocation => "single_invocation",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtxEntryPoint {
    pub name: String, pub ptx_name: String, pub workgroup_size: u32, pub kind: PtxEntryKind,
    pub params: Vec<PtxParamDesc>, pub uses_warp_shfl: bool, pub uses_shared_barrier: bool, pub fast_math: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtxArtifact {
    pub module_name: String, pub ptx_source: String, pub isa_version: String, pub target_arch: String,
    pub entry_points: Vec<PtxEntryPoint>, pub workgroup_size: u32, pub emit_us: u64,
    pub tv_verified_fns: usize, pub tv_opt_rewrites: usize,
}

impl PtxArtifact {
    pub fn find_entry(&self, name: &str) -> Option<&PtxEntryPoint> { self.entry_points.iter().find(|e| e.name == name) }
    pub fn to_manifest_json(&self) -> String {
        let eps: Vec<String> = self.entry_points.iter().map(|e| {
            let ps: Vec<String> = e.params.iter().map(|p| {
                let ks = match &p.kind {
                    PtxParamKind::Slice { param_name, elem_ty } => format!("{{\"type\":\"slice\",\"param\":\"{}\",\"elem_ty\":\"{}\"}}", json_escape(param_name), elem_ty.name()),
                    PtxParamKind::TableColumn { param_name, struct_name, col_path, col_index, elem_ty } => format!(
                        "{{\"type\":\"table_column\",\"param\":\"{}\",\"struct\":\"{}\",\"col_path\":\"{}\",\"col_index\":{},\"elem_ty\":\"{}\"}}",
                        json_escape(param_name), json_escape(struct_name), json_escape(col_path), col_index, elem_ty.name()),
                    PtxParamKind::SharedAtomic { param_name, elem_ty } => format!("{{\"type\":\"shared_atomic\",\"param\":\"{}\",\"elem_ty\":\"{}\"}}", json_escape(param_name), elem_ty.name()),
                    PtxParamKind::Len { container } => format!("{{\"type\":\"len\",\"container\":{}}}", container.as_ref().map(|c| format!("\"{}\"", json_escape(c))).unwrap_or_else(|| "null".into())),
                    PtxParamKind::Scalar { param_name, ty } => format!("{{\"type\":\"scalar\",\"param\":\"{}\",\"ty\":\"{}\"}}", json_escape(param_name), ty.name()),
                    PtxParamKind::ReducePartials { op, source_desc, elem_ty } => format!("{{\"type\":\"reduce_partials\",\"op\":\"{}\",\"source\":\"{}\",\"elem_ty\":\"{}\"}}", if *op == ReduceOp::Sum { "sum" } else { "max" }, json_escape(source_desc), elem_ty.name()),
                    PtxParamKind::ScalarReturn { elem_ty } => format!("{{\"type\":\"scalar_return\",\"elem_ty\":\"{}\"}}", elem_ty.name()),
                };
                format!("{{\"index\":{},\"ptx_name\":\"{}\",\"ptx_ty\":\"{}\",\"access\":\"{}\",\"kind\":{}}}", p.index, json_escape(&p.ptx_name), json_escape(&p.ptx_ty), p.access.as_str(), ks)
            }).collect();
            format!("{{\"name\":\"{}\",\"ptx_name\":\"{}\",\"workgroup_size\":{},\"kind\":\"{}\",\"uses_warp_shfl\":{},\"uses_shared_barrier\":{},\"fast_math\":{},\"params\":[{}]}}",
                json_escape(&e.name), json_escape(&e.ptx_name), e.workgroup_size, e.kind.as_str(), e.uses_warp_shfl, e.uses_shared_barrier, e.fast_math, ps.join(","))
        }).collect();
        format!("{{\"module\":\"{}\",\"isa_version\":\"{}\",\"target_arch\":\"{}\",\"workgroup_size\":{},\"emit_us\":{},\"tv_verified_fns\":{},\"tv_opt_rewrites\":{},\"entry_points\":[{}]}}",
            json_escape(&self.module_name), self.isa_version, self.target_arch, self.workgroup_size, self.emit_us, self.tv_verified_fns, self.tv_opt_rewrites, eps.join(","))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtxError {
    NoShaderEntryPoints { module_name: String, fix_hint: String },
    InvalidWorkgroupSize { fn_name: String, workgroup_size: u32, reason: String, fix_hint: String },
    UnsupportedType { fn_name: String, ty_name: String, line: u32, col: u32, fix_hint: String },
    ForbiddenEffect { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
    HeapAllocInShader { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
    RecursionUnsupported { fn_name: String, cycle: Vec<String>, fix_hint: String },
    NonUniformReduce { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
    ContractViolation { fn_name: String, code: String, detail: String, line: u32, col: u32, fix_hint: String },
    TvRefuted { module_name: String, detail: String, fix_hint: String },
    FrontendError { code: String, message: String, line: u32, col: u32, fix_hint: Option<String> },
    UnsupportedConstruct { fn_name: String, detail: String, line: u32, col: u32, fix_hint: String },
}

impl PtxError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoShaderEntryPoints { .. } => "E_PTX_NO_SHADER", Self::InvalidWorkgroupSize { .. } => "E_PTX_INVALID_WORKGROUP",
            Self::UnsupportedType { .. } => "E_PTX_UNSUPPORTED_TYPE", Self::ForbiddenEffect { .. } => "E_SHADER_FORBIDDEN_EFFECT",
            Self::HeapAllocInShader { .. } => "E_PTX_HEAP_ALLOC", Self::RecursionUnsupported { .. } => "E_PTX_RECURSION",
            Self::NonUniformReduce { .. } => "E_PTX_NON_UNIFORM_REDUCE", Self::ContractViolation { .. } => "E_PTX_CONTRACT",
            Self::TvRefuted { .. } => "E_PTX_TV_REFUTED", Self::FrontendError { .. } => "E_FRONTEND", Self::UnsupportedConstruct { .. } => "E_PTX_UNSUPPORTED",
        }
    }
    pub fn fix_hint(&self) -> &str {
        match self {
            Self::NoShaderEntryPoints { fix_hint, .. } | Self::InvalidWorkgroupSize { fix_hint, .. } | Self::UnsupportedType { fix_hint, .. }
            | Self::ForbiddenEffect { fix_hint, .. } | Self::HeapAllocInShader { fix_hint, .. } | Self::RecursionUnsupported { fix_hint, .. }
            | Self::NonUniformReduce { fix_hint, .. } | Self::ContractViolation { fix_hint, .. } | Self::TvRefuted { fix_hint, .. }
            | Self::UnsupportedConstruct { fix_hint, .. } => fix_hint,
            Self::FrontendError { fix_hint, .. } => fix_hint.as_deref().unwrap_or(""),
        }
    }
    fn bad_ty(fnm: &str, ty: impl Into<String>, sp: Span, hint: &str) -> Self { Self::UnsupportedType { fn_name: fnm.into(), ty_name: ty.into(), line: sp.line, col: sp.col, fix_hint: hint.into() } }
    fn io(fnm: &str, d: impl Into<String>, sp: Span, hint: impl Into<String>) -> Self { Self::ForbiddenEffect { fn_name: fnm.into(), detail: d.into(), line: sp.line, col: sp.col, fix_hint: hint.into() } }
    fn heap(fnm: &str, d: impl Into<String>, sp: Span, hint: &str) -> Self { Self::HeapAllocInShader { fn_name: fnm.into(), detail: d.into(), line: sp.line, col: sp.col, fix_hint: hint.into() } }
    fn non_unif(fnm: &str, d: &str, sp: Span, hint: &str) -> Self { Self::NonUniformReduce { fn_name: fnm.into(), detail: d.into(), line: sp.line, col: sp.col, fix_hint: hint.into() } }
    fn unsup(fnm: &str, d: impl Into<String>, sp: Span, hint: &str) -> Self { Self::UnsupportedConstruct { fn_name: fnm.into(), detail: d.into(), line: sp.line, col: sp.col, fix_hint: hint.into() } }
}

impl fmt::Display for PtxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoShaderEntryPoints { module_name, fix_hint } => write!(f, "[{}] module `{module_name}` has no `@shader` (hint: {fix_hint})", self.code()),
            Self::InvalidWorkgroupSize { fn_name, workgroup_size, reason, fix_hint } => write!(f, "[{}] `{fn_name}` wg={workgroup_size}: {reason} (hint: {fix_hint})", self.code()),
            Self::UnsupportedType { fn_name, ty_name, line, col, fix_hint } => write!(f, "[{}] `{fn_name}` ({line}:{col}): unsupported `{ty_name}` (hint: {fix_hint})", self.code()),
            Self::ForbiddenEffect { fn_name, detail, line, col, fix_hint } | Self::HeapAllocInShader { fn_name, detail, line, col, fix_hint }
            | Self::NonUniformReduce { fn_name, detail, line, col, fix_hint } | Self::UnsupportedConstruct { fn_name, detail, line, col, fix_hint } =>
                write!(f, "[{}] `{fn_name}` ({line}:{col}): {detail} (hint: {fix_hint})", self.code()),
            Self::RecursionUnsupported { fn_name, cycle, fix_hint } => write!(f, "[{}] `{fn_name}` recursion `{}` (hint: {fix_hint})", self.code(), cycle.join(" -> ")),
            Self::ContractViolation { fn_name, code, detail, line, col, fix_hint } => write!(f, "[{}/{code}] `{fn_name}` ({line}:{col}): {detail} (hint: {fix_hint})", self.code()),
            Self::TvRefuted { module_name, detail, fix_hint } => write!(f, "[{}] `{module_name}`: {detail} (hint: {fix_hint})", self.code()),
            Self::FrontendError { code, message, line, col, fix_hint } => {
                write!(f, "[{code}] {line}:{col}: {message}")?;
                if let Some(h) = fix_hint { write!(f, " (hint: {h})")?; }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EmitOptions { pub run_contract_checker: bool, pub optimize_and_verify_tv: bool, pub emit_fma: bool }
impl Default for EmitOptions {
    fn default() -> Self { Self { run_contract_checker: true, optimize_and_verify_tv: false, emit_fma: true } }
}

pub fn emit_ptx(module: &HirModule) -> Result<PtxArtifact, Vec<PtxError>> { emit_ptx_with_options(module, None, EmitOptions::default()) }
pub fn emit_ptx_for_fn(module: &HirModule, entry_name: &str) -> Result<PtxArtifact, Vec<PtxError>> { emit_ptx_with_options(module, Some(entry_name), EmitOptions::default()) }

pub fn emit_ptx_with_options(module: &HirModule, only_entry: Option<&str>, opts: EmitOptions) -> Result<PtxArtifact, Vec<PtxError>> {
    let t0 = Instant::now();
    let check_report = if opts.run_contract_checker { Some(check_module(module)) } else { None };
    let (working_owned, tv_verified_fns, tv_opt_rewrites) = if opts.optimize_and_verify_tv {
        let opt = optimize_hir_with_report(module, check_report.as_ref());
        let cert = verify_hir_pair(module, &opt.post_hir, check_report.as_ref(), false, None);
        if cert.refuted_fns > 0 {
            return Err(vec![PtxError::TvRefuted {
                module_name: module.name.clone(), detail: format!("TV refuted {} function(s)", cert.refuted_fns),
                fix_hint: "Disable --verify-ir optimization or inspect refuted pass.".into(),
            }]);
        }
        (Some(opt.post_hir), cert.verified_fns, opt.traces.iter().map(|t| t.rewrites).sum())
    } else { (None, 0, 0) };
    let active_mod = working_owned.as_ref().unwrap_or(module);

    let shader_fns: Vec<&HirFn> = active_mod.functions.iter()
        .filter(|f| f.attrs.shader_workgroup.is_some() && !f.attrs.is_lifted_closure && only_entry.map(|n| n == f.name).unwrap_or(true))
        .collect();
    if shader_fns.is_empty() {
        return Err(vec![PtxError::NoShaderEntryPoints { module_name: active_mod.name.clone(), fix_hint: "Annotate a compute entry with `@shader(workgroup = 256)`.".into() }]);
    }
    let mut compiler = PtxCompiler::new(active_mod, &shader_fns, opts, check_report.as_ref());
    compiler.run()?;
    let workgroup_size = compiler.entry_points.first().map(|e| e.workgroup_size).unwrap_or(256);
    Ok(PtxArtifact {
        module_name: active_mod.name.clone(), ptx_source: compiler.out, isa_version: PTX_ISA_VERSION.into(),
        target_arch: PTX_TARGET_ARCH.into(), entry_points: compiler.entry_points, workgroup_size,
        emit_us: t0.elapsed().as_micros() as u64, tv_verified_fns, tv_opt_rewrites,
    })
}

const PTX_RESERVED: &[&str] = &[
    "add", "and", "atom", "bar", "bra", "call", "cvt", "div", "entry", "fma", "func", "global", "ld", "local", "mad",
    "max", "min", "mov", "mul", "neg", "not", "or", "param", "pred", "reg", "rem", "ret", "selp", "setp", "shared",
    "shfl", "shl", "shr", "st", "sub", "target", "version", "visible", "xor",
];

fn sanitize_ptx_ident(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if clean.is_empty() || clean == "_" || PTX_RESERVED.contains(&clean.as_str()) || clean.starts_with(|c: char| c.is_ascii_digit()) {
        format!("v_{clean}")
    } else { clean }
}

fn fmt_ptx_f32(v: f32) -> Result<String, &'static str> {
    if v.is_nan() { Err("NaN float literal unsupported in PTX shader") } else { Ok(format!("0f{:08X}", v.to_bits())) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegClass { F32, S32, U32, U64, B32, Pred }
#[derive(Debug, Clone, PartialEq, Eq)]
struct PtxReg { name: String, ty: PtxScalarTy }
#[derive(Debug, Clone)]
enum PtxVal { Void, Scalar(PtxReg), Struct { fields: Vec<(String, PtxVal)> } }
impl PtxVal { fn as_scalar(&self) -> Option<&PtxReg> { match self { Self::Scalar(r) => Some(r), _ => None } } }

#[derive(Debug, Default)]
struct RegPool { n_f: usize, n_s: usize, n_r: usize, n_rd: usize, n_b: usize, n_p: usize, n_lbl: usize }
impl RegPool {
    fn alloc_class(&mut self, cls: RegClass) -> String {
        match cls {
            RegClass::F32 => { let i = self.n_f; self.n_f += 1; format!("%f{i}") }
            RegClass::S32 => { let i = self.n_s; self.n_s += 1; format!("%s{i}") }
            RegClass::U32 => { let i = self.n_r; self.n_r += 1; format!("%r{i}") }
            RegClass::U64 => { let i = self.n_rd; self.n_rd += 1; format!("%rd{i}") }
            RegClass::B32 => { let i = self.n_b; self.n_b += 1; format!("%b{i}") }
            RegClass::Pred => { let i = self.n_p; self.n_p += 1; format!("%p{i}") }
        }
    }
    fn alloc_scalar(&mut self, ty: PtxScalarTy) -> PtxReg {
        let cls = match ty { PtxScalarTy::F32 => RegClass::F32, PtxScalarTy::I32 => RegClass::S32, PtxScalarTy::U32 => RegClass::U32, PtxScalarTy::Bool => RegClass::Pred };
        PtxReg { name: self.alloc_class(cls), ty }
    }
    fn fresh_label(&mut self, p: &str) -> String { let i = self.n_lbl; self.n_lbl += 1; format!("L_{p}_{i}") }
    fn emit_decls(&self, out: &mut String) {
        if self.n_p > 0 { writeln!(out, "    .reg .pred %p<{}>;", self.n_p).unwrap(); }
        if self.n_r > 0 { writeln!(out, "    .reg .u32 %r<{}>;", self.n_r).unwrap(); }
        if self.n_s > 0 { writeln!(out, "    .reg .s32 %s<{}>;", self.n_s).unwrap(); }
        if self.n_f > 0 { writeln!(out, "    .reg .f32 %f<{}>;", self.n_f).unwrap(); }
        if self.n_b > 0 { writeln!(out, "    .reg .b32 %b<{}>;", self.n_b).unwrap(); }
        if self.n_rd > 0 { writeln!(out, "    .reg .u64 %rd<{}>;", self.n_rd).unwrap(); }
    }
}

#[derive(Debug, Clone)]
struct ParallelLoopInfo<'a> { stmt_index: usize, var: String, var_ty: PrimType, start: &'a HirExpr, end: &'a HirExpr, inclusive: bool, body: &'a [HirStmt], uses_primary_len: bool }
#[derive(Debug, Clone)]
struct ReduceSpec { op: ReduceOp, source_buf_key: String, elem_ty: PtxScalarTy, out_partials_param: String }
#[derive(Debug, Clone)]
struct BufInfo { param_name: String, elem_ty: PtxScalarTy, is_atomic: bool, access: PtxAccess }
#[derive(Debug, Clone)]
struct EntryPlan<'a> {
    func: &'a HirFn, ptx_name: String, workgroup_size: u32, params: Vec<PtxParamDesc>,
    bufs: HashMap<String, BufInfo>, table_cols: HashMap<(String, usize), String>,
    scalar_params: HashMap<String, (String, PtxScalarTy)>, primary_container: Option<String>,
    extra_len_params: HashMap<String, String>, parallel_loop: Option<ParallelLoopInfo<'a>>,
    reduction: Option<ReduceSpec>, scalar_ret_param: Option<(String, PtxScalarTy)>, entry_kind: PtxEntryKind,
}

struct PtxCompiler<'a> {
    module: &'a HirModule, shader_fns: Vec<&'a HirFn>, opts: EmitOptions, check_report: Option<&'a CheckReport>,
    errors: Vec<PtxError>, helper_order: Vec<&'a HirFn>, reachable_names: HashSet<String>,
    fn_map: HashMap<&'a str, &'a HirFn>, extern_set: HashSet<&'a str>, entry_points: Vec<PtxEntryPoint>, out: String,
}

impl<'a> PtxCompiler<'a> {
    fn new(module: &'a HirModule, shader_fns: &[&'a HirFn], opts: EmitOptions, check_report: Option<&'a CheckReport>) -> Self {
        Self {
            module, shader_fns: shader_fns.to_vec(), opts, check_report, errors: Vec::new(), helper_order: Vec::new(),
            reachable_names: HashSet::new(), fn_map: module.functions.iter().map(|f| (f.name.as_str(), f)).collect(),
            extern_set: module.externs.iter().map(|e| e.name.as_str()).collect(), entry_points: Vec::new(), out: String::with_capacity(4096),
        }
    }

    fn run(&mut self) -> Result<(), Vec<PtxError>> {
        self.collect_reachable_helpers();
        if !self.errors.is_empty() { return Err(std::mem::take(&mut self.errors)); }
        self.validate_all_reachable();
        if !self.errors.is_empty() { return Err(std::mem::take(&mut self.errors)); }
        let plans: Vec<EntryPlan<'a>> = self.shader_fns.clone().into_iter().filter_map(|sf| self.plan_entry_point(sf)).collect();
        if !self.errors.is_empty() { return Err(std::mem::take(&mut self.errors)); }

        writeln!(self.out, "// Generated by vuro ptx_general_roofline (Ring-0 VuroHIR v1.5 -> CUDA sm_86 PTX)\n// Module: {}\n.version {PTX_ISA_VERSION}\n.target {PTX_TARGET_ARCH}\n.address_size 64\n", self.module.name).unwrap();
        for (i, plan) in plans.iter().enumerate() { self.emit_entry_point(plan, i); }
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
                        self.errors.push(PtxError::RecursionUnsupported { fn_name: func.name.clone(), cycle, fix_hint: "Replace recursion with a `for`/`while` loop.".into() });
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
        if let Some(rep) = self.check_report {
            for d in &rep.diagnostics {
                if d.severity == Severity::Error && self.reachable_names.contains(&d.fn_name) {
                    if matches!(d.code.as_str(), "E_TRANSITIVE_IMPURE_CALL" | "E_SHADER_FORBIDDEN_EFFECT" | "E_SHARED_NON_ATOMIC_WRITE") {
                        self.errors.push(PtxError::ForbiddenEffect { fn_name: d.fn_name.clone(), detail: d.message.clone(), line: d.line, col: d.col, fix_hint: d.fix_hint.clone() });
                    } else {
                        self.errors.push(PtxError::ContractViolation { fn_name: d.fn_name.clone(), code: d.code.clone(), detail: d.message.clone(), line: d.line, col: d.col, fix_hint: d.fix_hint.clone() });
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
            self.errors.push(PtxError::io(fnm, format!("`@shader` kernel/helper `{fnm}` cannot have `effect(io)` (Law 3)"), func.span, "Mark `@shader` and helpers `effect(pure)`."));
        }
        for p in &func.params { self.validate_type(&p.ty, fnm, func.span, is_entry); }
        if func.ret != HirType::Prim(PrimType::Void) { self.validate_type(&func.ret, fnm, func.span, is_entry); }
        let (mut errs, mut check_tys) = (Vec::new(), Vec::new());
        walk_hir_stmts(&func.body, &mut |node| match node {
            HirNode::Stmt(HirStmt::Let { ty, span, .. }) => check_tys.push((ty.clone(), *span)),
            HirNode::Stmt(HirStmt::ForRange { var_ty, span, .. }) => check_tys.push((HirType::Prim(*var_ty), *span)),
            HirNode::Stmt(HirStmt::IndexSet { target, target_ty: HirType::SharedSlice(_), span, .. }) =>
                errs.push(PtxError::io(fnm, format!("non-atomic write to SharedSlice `{target}` (Law 4)"), *span, format!("Use `{target}.atomic_store`/`atomic_add`."))),
            HirNode::Stmt(HirStmt::AwaitSlot { span, .. }) => errs.push(PtxError::io(fnm, "`await` forbidden in `@shader` (Law 3)", *span, "Remove `await`.")),
            HirNode::Expr(e) => {
                if matches!(e.ty, HirType::Prim(PrimType::F64 | PrimType::I64 | PrimType::U64 | PrimType::U8)) {
                    errs.push(PtxError::bad_ty(fnm, e.ty.display_name(), e.span, "Use f32, i32, u32, or bool in `@shader`."));
                }
                match &e.kind {
                    HirExprKind::Call { callee, is_extern, .. } if *is_extern || self.extern_set.contains(callee.as_str()) =>
                        errs.push(PtxError::io(fnm, format!("`@shader` cannot call extern `{callee}` (Law 3)"), e.span, "Use `effect(pure)` helpers only.")),
                    HirExprKind::Call { callee, .. } if self.fn_map.get(callee.as_str()).map(|c| c.effect == EffectKind::Io).unwrap_or(false) =>
                        errs.push(PtxError::io(fnm, format!("`@shader` cannot call `effect(io)` `{callee}` (Law 3)"), e.span, "Mark helper `effect(pure)`.")),
                    HirExprKind::PoolNew { .. } | HirExprKind::PoolAlloc { .. } | HirExprKind::PoolGet { .. } | HirExprKind::PoolSet { .. }
                    | HirExprKind::PoolFree { .. } | HirExprKind::PoolLen { .. } | HirExprKind::TableNew { .. } | HirExprKind::TablePush { .. }
                    | HirExprKind::BufferNew { .. } | HirExprKind::BufferPush { .. } | HirExprKind::SliceNew { .. } | HirExprKind::SharedSliceNew { .. }
                    | HirExprKind::HigherOrderMap { .. } | HirExprKind::HigherOrderFilter { .. } =>
                        errs.push(PtxError::heap(fnm, "heap/Pool/container alloc or push forbidden in `@shader` (Law 3)", e.span, "Pre-allocate on host.")),
                    HirExprKind::HigherOrderReduce { .. } => errs.push(PtxError::unsup(fnm, "closure `.reduce(...)` is not statically associative", e.span, "Use `reduce_sum` or `reduce_max`.")),
                    HirExprKind::Cast { to: PrimType::F64 | PrimType::I64 | PrimType::U64 | PrimType::U8, .. } =>
                        errs.push(PtxError::bad_ty(fnm, "64-bit/u8 cast", e.span, "Cast to f32, i32, u32, or bool.")),
                    _ => {}
                }
            }
            _ => {}
        });
        for (ty, sp) in check_tys { self.validate_type(&ty, fnm, sp, false); }
        self.errors.extend(errs);
    }

    fn validate_type(&mut self, ty: &HirType, fnm: &str, sp: Span, allow_storage: bool) {
        match ty {
            HirType::Prim(PrimType::F32 | PrimType::I32 | PrimType::U32 | PrimType::Bool | PrimType::Void) => {}
            HirType::Prim(o) => self.errors.push(PtxError::bad_ty(fnm, o.name(), sp, "Use f32, i32, u32, or bool inside `@shader`.")),
            HirType::Slice(el) => {
                if !allow_storage { self.errors.push(PtxError::unsup(fnm, format!("`Slice<{}>` must be a top-level `@shader` param", el.display_name()), sp, "Pass scalars/structs to helpers.")); }
                self.validate_type(el, fnm, sp, false);
            }
            HirType::SharedSlice(el) => {
                if !allow_storage { self.errors.push(PtxError::unsup(fnm, "SharedSlice<T> must be a top-level `@shader` param", sp, "Bind SharedSlice directly on `@shader`.")); }
                if !matches!(el.as_ref(), HirType::Prim(PrimType::U32 | PrimType::I32)) {
                    self.errors.push(PtxError::bad_ty(fnm, ty.display_name(), sp, "GPU global atomics support `SharedSlice<u32>` or `SharedSlice<i32>`."));
                }
            }
            HirType::Table(sn) => {
                if !allow_storage { self.errors.push(PtxError::unsup(fnm, format!("`Table<{sn}>` must be a top-level `@shader` param"), sp, "Keep `Table<T>` on `@shader` entry.")); }
                if let Some(l) = self.module.soa_layout(sn) { for c in &l.columns { self.validate_type(&c.ty, fnm, sp, false); } }
                else { self.errors.push(PtxError::bad_ty(fnm, format!("Table<{sn}>"), sp, "Ensure flat Auto-SoA layout.")); }
            }
            HirType::Struct(sn) => if let Some(st) = self.module.find_struct(sn) { for f in &st.fields { self.validate_type(&f.ty, fnm, sp, false); } },
            HirType::Pool(_) | HirType::Handle(_) => self.errors.push(PtxError::heap(fnm, format!("`{}` forbidden in `@shader` (Law 3)", ty.display_name()), sp, "Use `Table<T>` or `Slice<T>`.")),
            HirType::Buffer | HirType::Enum(_) => self.errors.push(PtxError::bad_ty(fnm, ty.display_name(), sp, "Use `Slice<u32|i32|f32>` or flat structs inside `@shader`.")),
        }
    }

    fn plan_entry_point(&mut self, func: &'a HirFn) -> Option<EntryPlan<'a>> {
        let wg = func.attrs.shader_workgroup.unwrap_or(256);
        if wg == 0 || wg > MAX_PTX_WORKGROUP_SIZE {
            self.errors.push(PtxError::InvalidWorkgroupSize { fn_name: func.name.clone(), workgroup_size: wg, reason: format!("must be in 1..={MAX_PTX_WORKGROUP_SIZE}"), fix_hint: "Set `@shader(workgroup = 64)` or `256`.".into() });
            return None;
        }
        let (mut w_slices, mut w_tcols, mut w_trows, mut len_queries) = (HashSet::new(), HashSet::new(), HashSet::new(), HashSet::new());
        walk_hir_stmts(&func.body, &mut |n| match n {
            HirNode::Stmt(HirStmt::IndexSet { target, .. }) => { w_slices.insert(target.clone()); }
            HirNode::Stmt(HirStmt::TableColSet { table, col_index, .. }) => { w_tcols.insert((table.clone(), *col_index)); }
            HirNode::Stmt(HirStmt::TableRowSet { table, .. }) => { w_trows.insert(table.clone()); }
            HirNode::Expr(e) => { if let Some(c) = extract_len_container(e) { len_queries.insert(c); } }
            _ => {}
        });
        let (parallel_loop, reduce_node) = self.analyze_entry_structure(func)?;
        if reduce_node.is_some() && (!wg.is_power_of_two() || wg < WARP_SIZE) {
            self.errors.push(PtxError::InvalidWorkgroupSize { fn_name: func.name.clone(), workgroup_size: wg, reason: "warp-shuffle reduction requires power-of-two workgroup in 32..=1024".into(), fix_hint: "Use workgroup 32, 64, 128, or 256.".into() });
            return None;
        }

        let (mut params, mut bufs, mut table_cols, mut scalar_params) = (Vec::new(), HashMap::new(), HashMap::new(), HashMap::new());
        let mut primary_container: Option<String> = None;
        for p in &func.params {
            match &p.ty {
                HirType::Slice(el) => {
                    primary_container.get_or_insert_with(|| p.name.clone());
                    let HirType::Prim(pr) = el.as_ref() else { return None };
                    let elem_ty = PtxScalarTy::from_prim(*pr)?;
                    let access = if w_slices.contains(&p.name) { PtxAccess::ReadWrite } else { PtxAccess::Read };
                    let pname = format!("p_{}", sanitize_ptx_ident(&p.name));
                    params.push(PtxParamDesc { index: params.len(), ptx_name: pname.clone(), ptx_ty: ".u64".into(), access, kind: PtxParamKind::Slice { param_name: p.name.clone(), elem_ty } });
                    bufs.insert(p.name.clone(), BufInfo { param_name: pname, elem_ty, is_atomic: false, access });
                }
                HirType::SharedSlice(el) => {
                    primary_container.get_or_insert_with(|| p.name.clone());
                    let HirType::Prim(pr) = el.as_ref() else { return None };
                    let elem_ty = PtxScalarTy::from_prim(*pr)?;
                    let pname = format!("p_{}", sanitize_ptx_ident(&p.name));
                    params.push(PtxParamDesc { index: params.len(), ptx_name: pname.clone(), ptx_ty: ".u64".into(), access: PtxAccess::ReadWrite, kind: PtxParamKind::SharedAtomic { param_name: p.name.clone(), elem_ty } });
                    bufs.insert(p.name.clone(), BufInfo { param_name: pname, elem_ty, is_atomic: true, access: PtxAccess::ReadWrite });
                }
                HirType::Table(sn) => {
                    primary_container.get_or_insert_with(|| p.name.clone());
                    let layout = self.module.soa_layout(sn)?;
                    let all_w = w_trows.contains(&p.name);
                    for c in &layout.columns {
                        let HirType::Prim(pr) = &c.ty else { return None };
                        let elem_ty = PtxScalarTy::from_prim(*pr)?;
                        let access = if all_w || w_tcols.contains(&(p.name.clone(), c.col_index)) { PtxAccess::ReadWrite } else { PtxAccess::Read };
                        let key = format!("{}_{}", p.name, c.path.replace('.', "_"));
                        let pname = format!("p_{}", sanitize_ptx_ident(&key));
                        params.push(PtxParamDesc { index: params.len(), ptx_name: pname.clone(), ptx_ty: ".u64".into(), access, kind: PtxParamKind::TableColumn { param_name: p.name.clone(), struct_name: sn.clone(), col_path: c.path.clone(), col_index: c.col_index, elem_ty } });
                        bufs.insert(key.clone(), BufInfo { param_name: pname, elem_ty, is_atomic: false, access });
                        table_cols.insert((p.name.clone(), c.col_index), key);
                    }
                }
                HirType::Prim(_) => {}
                _ => return None,
            }
        }
        if let Some(c) = parallel_loop.as_ref().and_then(|pl| extract_len_container(pl.end)) { primary_container = Some(c); }
        params.push(PtxParamDesc { index: params.len(), ptx_name: "p_len".into(), ptx_ty: ".u32".into(), access: PtxAccess::ScalarParam, kind: PtxParamKind::Len { container: primary_container.clone() } });

        let mut extra_len_params = HashMap::new();
        let mut extra: Vec<String> = len_queries.into_iter().filter(|c| primary_container.as_deref() != Some(c.as_str())).collect();
        extra.sort();
        for c in extra {
            let lp = format!("p_len_{}", sanitize_ptx_ident(&c));
            params.push(PtxParamDesc { index: params.len(), ptx_name: lp.clone(), ptx_ty: ".u32".into(), access: PtxAccess::ScalarParam, kind: PtxParamKind::Len { container: Some(c.clone()) } });
            extra_len_params.insert(c, lp);
        }
        for p in &func.params {
            if let HirType::Prim(pr) = &p.ty {
                let st = PtxScalarTy::from_prim(*pr)?;
                let pname = format!("p_arg_{}", sanitize_ptx_ident(&p.name));
                params.push(PtxParamDesc { index: params.len(), ptx_name: pname.clone(), ptx_ty: format!(".{}", st.ptx_mem_ty()), access: PtxAccess::ScalarParam, kind: PtxParamKind::Scalar { param_name: p.name.clone(), ty: st } });
                scalar_params.insert(p.name.clone(), (pname, st));
            }
        }

        let mut reduction = None;
        if let Some((op, src_e, ret_ty)) = reduce_node {
            let Some(elem_ty) = (match ret_ty { HirType::Prim(pr) => PtxScalarTy::from_prim(pr), _ => None }).filter(|t| t.is_numeric()) else {
                self.errors.push(PtxError::bad_ty(&func.name, ret_ty.display_name(), src_e.span, "Use `reduce_sum`/`reduce_max` over f32/i32/u32."));
                return None;
            };
            let (src_desc, src_key) = match &src_e.kind {
                HirExprKind::Var(sn) => {
                    primary_container = Some(sn.clone());
                    if bufs.get(sn)?.is_atomic { self.errors.push(PtxError::unsup(&func.name, "cannot reduce SharedSlice directly", src_e.span, "Reduce a Slice or Table column.")); return None; }
                    (sn.clone(), sn.clone())
                }
                HirExprKind::TableColSlice { table, col_path, col_index, .. } => {
                    primary_container = Some(table.clone());
                    (format!("{table}.{col_path}"), table_cols.get(&(table.clone(), *col_index))?.clone())
                }
                _ => { self.errors.push(PtxError::unsup(&func.name, "reduction source must be Slice or Table column", src_e.span, "Pass `xs` or `table.col` directly.")); return None; }
            };
            params.push(PtxParamDesc { index: params.len(), ptx_name: "p_out_partials".into(), ptx_ty: ".u64".into(), access: PtxAccess::ReadWrite, kind: PtxParamKind::ReducePartials { op, source_desc: src_desc, elem_ty } });
            reduction = Some(ReduceSpec { op, source_buf_key: src_key, elem_ty, out_partials_param: "p_out_partials".into() });
        }

        let mut scalar_ret_param = None;
        if reduction.is_none() && func.ret != HirType::Prim(PrimType::Void) {
            if let HirType::Prim(pr) = func.ret {
                if let Some(elem_ty) = PtxScalarTy::from_prim(pr) {
                    params.push(PtxParamDesc { index: params.len(), ptx_name: "p_out_result".into(), ptx_ty: ".u64".into(), access: PtxAccess::ReadWrite, kind: PtxParamKind::ScalarReturn { elem_ty } });
                    scalar_ret_param = Some(("p_out_result".into(), elem_ty));
                }
            }
        }
        let entry_kind = match (&parallel_loop, &reduction) {
            (Some(_), Some(r)) => PtxEntryKind::FusedElementWiseAndReduce { op: r.op, elem_ty: r.elem_ty },
            (None, Some(r)) => PtxEntryKind::WorkgroupReduce { op: r.op, elem_ty: r.elem_ty },
            (Some(_), None) => PtxEntryKind::ElementWise,
            (None, None) => PtxEntryKind::SingleInvocation,
        };
        let ptx_name = sanitize_ptx_ident(&func.name);
        self.entry_points.push(PtxEntryPoint {
            name: func.name.clone(), ptx_name: ptx_name.clone(), workgroup_size: wg, kind: entry_kind, params: params.clone(),
            uses_warp_shfl: reduction.is_some(), uses_shared_barrier: reduction.is_some() && (wg > WARP_SIZE || parallel_loop.is_some()), fast_math: func.attrs.fast_math,
        });
        Some(EntryPlan { func, ptx_name, workgroup_size: wg, params, bufs, table_cols, scalar_params, primary_container, extra_len_params, parallel_loop, reduction, scalar_ret_param, entry_kind })
    }

    fn analyze_entry_structure(&mut self, func: &'a HirFn) -> Option<(Option<ParallelLoopInfo<'a>>, Option<(ReduceOp, &'a HirExpr, HirType)>)> {
        let (mut parallel_loop, mut reduce_node, mut reduce_local, mut outer_locals) = (None, None, None::<String>, HashSet::new());
        let fnm = func.name.as_str();
        for (idx, stmt) in func.body.iter().enumerate() {
            match stmt {
                HirStmt::Let { name, value, .. } => {
                    if let HirExprKind::Reduce { op, source } = &value.kind {
                        if reduce_node.is_some() { self.errors.push(PtxError::unsup(fnm, "multiple reductions in one shader", value.span, "Split into separate `@shader`s.")); return None; }
                        reduce_node = Some((*op, source.as_ref(), value.ty.clone())); reduce_local = Some(name.clone());
                    } else if expr_has_reduce(value) { self.errors.push(PtxError::non_unif(fnm, "reduction must be at top-level uniform scope", value.span, "Write `return reduce_sum(xs);`.")); return None; }
                    else { outer_locals.insert(name.clone()); }
                }
                HirStmt::ForRange { var, var_ty, start, end, inclusive, body, span } => {
                    if stmts_have_reduce(body) { self.errors.push(PtxError::non_unif(fnm, "reduction cannot be inside a `for` loop", *span, "Move reduction after the loop.")); return None; }
                    let mut mut_outer = false;
                    walk_hir_stmts(body, &mut |n| if let HirNode::Stmt(HirStmt::Assign { name, .. } | HirStmt::FieldSet { var: name, .. }) = n { if outer_locals.contains(name) { mut_outer = true; } });
                    if parallel_loop.is_none() && !mut_outer {
                        parallel_loop = Some(ParallelLoopInfo { stmt_index: idx, var: var.clone(), var_ty: *var_ty, start, end, inclusive: *inclusive, body, uses_primary_len: !*inclusive && is_zero_lit(start) && extract_len_container(end).is_some() });
                    }
                }
                HirStmt::Return { value: Some(val), span } => {
                    if let HirExprKind::Reduce { op, source } = &val.kind {
                        if reduce_node.is_some() { self.errors.push(PtxError::unsup(fnm, "multiple reductions in one shader", *span, "Use one reduction per `@shader`.")); return None; }
                        reduce_node = Some((*op, source.as_ref(), val.ty.clone()));
                    } else if matches!(&val.kind, HirExprKind::Var(v) if reduce_local.as_deref() == Some(v.as_str())) {
                    } else if expr_has_reduce(val) { self.errors.push(PtxError::non_unif(fnm, "compound expression around reduction invalid across blocks", *span, "Return `reduce_sum`/`reduce_max` directly.")); return None; }
                }
                other if stmts_have_reduce(std::slice::from_ref(other)) => { self.errors.push(PtxError::non_unif(fnm, "reduction must execute in uniform top-level flow", func.span, "Move reduction out of branches/loops.")); return None; }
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
            if has_ret { self.errors.push(PtxError::non_unif(fnm, "early `return` before warp reduction breaks CTA uniformity", func.span, "Use `if`/`else`.")); return None; }
        }
        Some((parallel_loop, reduce_node))
    }

    fn emit_entry_point(&mut self, plan: &EntryPlan<'a>, ep_idx: usize) {
        let mut kc = KernelCodegen::new(self.module, &self.fn_map, plan, self.opts, ep_idx);
        kc.emit_kernel();
        self.errors.extend(kc.errors);
        writeln!(self.out, ".visible .entry {}(", plan.ptx_name).unwrap();
        for (i, p) in plan.params.iter().enumerate() {
            writeln!(self.out, "    .param {} {}{}", p.ptx_ty, p.ptx_name, if i + 1 == plan.params.len() { "" } else { "," }).unwrap();
        }
        writeln!(self.out, ")\n.reqntid {}, 1, 1\n{{", plan.workgroup_size).unwrap();
        kc.regs.emit_decls(&mut self.out);
        if let Some((sm, nw)) = kc.smem_decl { writeln!(self.out, "    .shared .align 4 .b32 {sm}[{nw}];").unwrap(); }
        writeln!(self.out).unwrap();
        self.out.push_str(&kc.body);
        writeln!(self.out, "}}\n").unwrap();
    }
}

struct InlineFrame { ret_val: Option<PtxVal>, exit_label: String }
struct KernelCodegen<'a, 'p> {
    module: &'a HirModule, fn_map: &'p HashMap<&'a str, &'a HirFn>, plan: &'p EntryPlan<'a>, opts: EmitOptions,
    ep_idx: usize, fast_math: bool, regs: RegPool, body: String, errors: Vec<PtxError>, smem_decl: Option<(String, u32)>,
    buf_ptrs: HashMap<String, String>, len_reg: String, extra_len_regs: HashMap<String, String>,
    out_partials_ptr: Option<String>, out_result_ptr: Option<(String, PtxScalarTy)>,
    tid_reg: String, ctaid_reg: String, ntid_reg: String, nctaid_reg: String, gid_reg: String,
    scopes: Vec<HashMap<String, PtxVal>>, inline_stack: Vec<InlineFrame>,
    bb_cache: HashMap<(String, String), PtxReg>, immut_vars: HashSet<String>,
}

impl<'a, 'p> KernelCodegen<'a, 'p> {
    fn new(module: &'a HirModule, fn_map: &'p HashMap<&'a str, &'a HirFn>, plan: &'p EntryPlan<'a>, opts: EmitOptions, ep_idx: usize) -> Self {
        Self {
            module, fn_map, plan, opts, ep_idx, fast_math: plan.func.attrs.fast_math, regs: RegPool::default(),
            body: String::with_capacity(2048), errors: Vec::new(), smem_decl: None, buf_ptrs: HashMap::new(),
            len_reg: String::new(), extra_len_regs: HashMap::new(), out_partials_ptr: None, out_result_ptr: None,
            tid_reg: String::new(), ctaid_reg: String::new(), ntid_reg: String::new(), nctaid_reg: String::new(), gid_reg: String::new(),
            scopes: vec![HashMap::new()], inline_stack: Vec::new(), bb_cache: HashMap::new(), immut_vars: HashSet::new(),
        }
    }

    fn emit_kernel(&mut self) {
        self.load_params_and_coords();
        match self.plan.entry_kind {
            PtxEntryKind::ElementWise => {
                let pl = self.plan.parallel_loop.as_ref().unwrap();
                let p_oob = self.regs.alloc_class(RegClass::Pred);
                writeln!(self.body, "    setp.ge.u32 {p_oob}, {}, {};\n    @{p_oob} ret;", self.gid_reg, self.len_reg).unwrap();
                for s in &self.plan.func.body[..pl.stmt_index] { self.emit_stmt(s); }
                if !pl.uses_primary_len {
                    let (sr, er, p_lo, p_hi) = (self.eval_as_u32(pl.start), self.eval_as_u32(pl.end), self.regs.alloc_class(RegClass::Pred), self.regs.alloc_class(RegClass::Pred));
                    writeln!(self.body, "    setp.lt.u32 {p_lo}, {}, {sr};\n    @{p_lo} ret;\n    setp.{}.u32 {p_hi}, {}, {er};\n    @{p_hi} ret;",
                        self.gid_reg, if pl.inclusive { "gt" } else { "ge" }, self.gid_reg).unwrap();
                }
                let iv = self.cast_u32_to_prim(&self.gid_reg.clone(), pl.var_ty);
                self.define_var(&pl.var, PtxVal::Scalar(iv), false);
                self.emit_stmts(pl.body);
                for s in &self.plan.func.body[pl.stmt_index + 1..] { if !matches!(s, HirStmt::Return { value: None, .. }) { self.emit_stmt(s); } }
                writeln!(self.body, "    ret;").unwrap();
            }
            PtxEntryKind::WorkgroupReduce { .. } => {
                let red = self.plan.reduction.as_ref().unwrap().clone();
                self.emit_warp_reduction(&red);
                writeln!(self.body, "    ret;").unwrap();
            }
            PtxEntryKind::FusedElementWiseAndReduce { .. } => {
                let (pl, red) = (self.plan.parallel_loop.as_ref().unwrap(), self.plan.reduction.as_ref().unwrap().clone());
                for s in &self.plan.func.body[..pl.stmt_index] { self.emit_stmt(s); }
                let (r_stride, r_idx) = (self.regs.alloc_class(RegClass::U32), self.regs.alloc_class(RegClass::U32));
                writeln!(self.body, "    mul.lo.u32 {r_stride}, {}, {};\n    mov.u32 {r_idx}, {};", self.nctaid_reg, self.ntid_reg, self.gid_reg).unwrap();
                let bounds = if !pl.uses_primary_len { Some((self.eval_as_u32(pl.start), self.eval_as_u32(pl.end))) } else { None };
                let (l_loop, l_done, l_skip) = (self.regs.fresh_label("fl"), self.regs.fresh_label("fd"), self.regs.fresh_label("fs"));
                self.bb_cache.clear();
                let p_end = self.regs.alloc_class(RegClass::Pred);
                writeln!(self.body, "{l_loop}:\n    setp.ge.u32 {p_end}, {r_idx}, {};\n    @{p_end} bra {l_done};", self.len_reg).unwrap();
                if let Some((ref sr, ref er)) = bounds {
                    let (p_lo, p_hi) = (self.regs.alloc_class(RegClass::Pred), self.regs.alloc_class(RegClass::Pred));
                    writeln!(self.body, "    setp.lt.u32 {p_lo}, {r_idx}, {sr};\n    @{p_lo} bra {l_skip};\n    setp.{}.u32 {p_hi}, {r_idx}, {er};\n    @{p_hi} bra {l_skip};", if pl.inclusive { "gt" } else { "ge" }).unwrap();
                }
                self.scopes.push(HashMap::new());
                let iv = self.cast_u32_to_prim(&r_idx, pl.var_ty);
                self.define_var(&pl.var, PtxVal::Scalar(iv), false);
                self.emit_stmts(pl.body);
                self.scopes.pop(); self.bb_cache.clear();
                writeln!(self.body, "{l_skip}:\n    add.u32 {r_idx}, {r_idx}, {r_stride};\n    bra {l_loop};\n{l_done}:\n    bar.sync 0;").unwrap();
                self.emit_warp_reduction(&red);
                writeln!(self.body, "    ret;").unwrap();
            }
            PtxEntryKind::SingleInvocation => {
                let p_nz = self.regs.alloc_class(RegClass::Pred);
                writeln!(self.body, "    setp.ne.u32 {p_nz}, {}, 0;\n    @{p_nz} ret;", self.gid_reg).unwrap();
                self.emit_stmts(&self.plan.func.body);
                writeln!(self.body, "    ret;").unwrap();
            }
        }
    }

    fn load_params_and_coords(&mut self) {
        self.tid_reg = self.regs.alloc_class(RegClass::U32); self.ctaid_reg = self.regs.alloc_class(RegClass::U32);
        self.ntid_reg = self.regs.alloc_class(RegClass::U32); self.nctaid_reg = self.regs.alloc_class(RegClass::U32);
        self.gid_reg = self.regs.alloc_class(RegClass::U32); self.len_reg = self.regs.alloc_class(RegClass::U32);
        writeln!(self.body, "    mov.u32 {}, %tid.x;\n    mov.u32 {}, %ctaid.x;\n    mov.u32 {}, %ntid.x;\n    mov.u32 {}, %nctaid.x;\n    mad.lo.u32 {}, {}, {}, {};\n    ld.param.u32 {}, [p_len];",
            self.tid_reg, self.ctaid_reg, self.ntid_reg, self.nctaid_reg, self.gid_reg, self.ctaid_reg, self.ntid_reg, self.tid_reg, self.len_reg).unwrap();

        let mut extra: Vec<_> = self.plan.extra_len_params.iter().map(|(k, v)| (k.clone(), v.clone())).collect(); extra.sort();
        for (k, pn) in extra { let r = self.regs.alloc_class(RegClass::U32); writeln!(self.body, "    ld.param.u32 {r}, [{pn}];").unwrap(); self.extra_len_regs.insert(k, r); }
        let mut be: Vec<_> = self.plan.bufs.iter().map(|(k, v)| (k.clone(), v.clone())).collect(); be.sort_by(|a, b| a.0.cmp(&b.0));
        for (k, b) in be { let rd = self.regs.alloc_class(RegClass::U64); writeln!(self.body, "    ld.param.u64 {rd}, [{}];", b.param_name).unwrap(); self.buf_ptrs.insert(k, rd); }
        let mut se: Vec<_> = self.plan.scalar_params.iter().map(|(k, v)| (k.clone(), v.clone())).collect(); se.sort_by(|a, b| a.0.cmp(&b.0));
        for (vn, (pn, st)) in se {
            let reg = if st == PtxScalarTy::Bool {
                let (ru, rp) = (self.regs.alloc_class(RegClass::U32), self.regs.alloc_scalar(PtxScalarTy::Bool));
                writeln!(self.body, "    ld.param.u32 {ru}, [{pn}];\n    setp.ne.u32 {}, {ru}, 0;", rp.name).unwrap();
                rp
            } else {
                let r = self.regs.alloc_scalar(st); writeln!(self.body, "    ld.param.{} {}, [{pn}];", st.ptx_mem_ty(), r.name).unwrap(); r
            };
            self.define_var(&vn, PtxVal::Scalar(reg), false);
        }
        if let Some(red) = &self.plan.reduction {
            let rd = self.regs.alloc_class(RegClass::U64); writeln!(self.body, "    ld.param.u64 {rd}, [{}];", red.out_partials_param).unwrap(); self.out_partials_ptr = Some(rd);
        }
        if let Some((pn, st)) = &self.plan.scalar_ret_param {
            let rd = self.regs.alloc_class(RegClass::U64); writeln!(self.body, "    ld.param.u64 {rd}, [{pn}];").unwrap(); self.out_result_ptr = Some((rd, *st));
        }
    }

    fn emit_warp_reduction(&mut self, red: &ReduceSpec) {
        let (num_warps, ty) = (self.plan.workgroup_size / WARP_SIZE, red.elem_ty);
        let ld_op = if self.plan.bufs.get(&red.source_buf_key).unwrap().access == PtxAccess::Read { "ld.global.nc" } else { "ld.global" };
        let (src_base, out_base) = (self.buf_ptrs.get(&red.source_buf_key).unwrap().clone(), self.out_partials_ptr.clone().unwrap());
        let (r_stride, r_idx, rd_off, rd_ptr, rd_bstride) = (
            self.regs.alloc_class(RegClass::U32), self.regs.alloc_class(RegClass::U32),
            self.regs.alloc_class(RegClass::U64), self.regs.alloc_class(RegClass::U64), self.regs.alloc_class(RegClass::U64),
        );
        let (acc, val) = (self.regs.alloc_scalar(ty), self.regs.alloc_scalar(ty));
        writeln!(self.body, "    mul.lo.u32 {r_stride}, {}, {};\n    mov.u32 {r_idx}, {};\n    mul.wide.u32 {rd_off}, {r_idx}, 4;\n    add.u64 {rd_ptr}, {src_base}, {rd_off};\n    mul.wide.u32 {rd_bstride}, {r_stride}, 4;",
            self.nctaid_reg, self.ntid_reg, self.gid_reg).unwrap();
        self.emit_reduce_identity(&acc, red.op);
        let (l_loop, l_done, p_ge) = (self.regs.fresh_label("rl"), self.regs.fresh_label("rd"), self.regs.alloc_class(RegClass::Pred));
        writeln!(self.body, "{l_loop}:\n    setp.ge.u32 {p_ge}, {r_idx}, {};\n    @{p_ge} bra {l_done};\n    {ld_op}.{} {}, [{rd_ptr}];", self.len_reg, ty.ptx_mem_ty(), val.name).unwrap();
        self.emit_reduce_combine(&acc, &val, red.op);
        writeln!(self.body, "    add.u32 {r_idx}, {r_idx}, {r_stride};\n    add.u64 {rd_ptr}, {rd_ptr}, {rd_bstride};\n    bra {l_loop};\n{l_done}:").unwrap();

        self.emit_warp_butterfly(&acc, red.op);
        if num_warps == 1 {
            let (p_nz, l_end, rd_oo, rd_oa) = (self.regs.alloc_class(RegClass::Pred), self.regs.fresh_label("re"), self.regs.alloc_class(RegClass::U64), self.regs.alloc_class(RegClass::U64));
            writeln!(self.body, "    setp.ne.u32 {p_nz}, {}, 0;\n    @{p_nz} bra {l_end};\n    mul.wide.u32 {rd_oo}, {}, 4;\n    add.u64 {rd_oa}, {out_base}, {rd_oo};\n    st.global.{} [{rd_oa}], {};\n{l_end}:",
                self.tid_reg, self.ctaid_reg, ty.ptx_mem_ty(), acc.name).unwrap();
            return;
        }
        let sm = format!("smem_red_{}", self.ep_idx);
        self.smem_decl = Some((sm.clone(), num_warps));
        let (r_lane, r_warp, rd_sb) = (self.regs.alloc_class(RegClass::U32), self.regs.alloc_class(RegClass::U32), self.regs.alloc_class(RegClass::U64));
        let (p_nl0, l_ast, rd_wo, rd_sa) = (self.regs.alloc_class(RegClass::Pred), self.regs.fresh_label("wst"), self.regs.alloc_class(RegClass::U64), self.regs.alloc_class(RegClass::U64));
        writeln!(self.body, "    and.b32 {r_lane}, {}, 31;\n    shr.u32 {r_warp}, {}, 5;\n    mov.u64 {rd_sb}, {sm};\n    setp.ne.u32 {p_nl0}, {r_lane}, 0;\n    @{p_nl0} bra {l_ast};\n    mul.wide.u32 {rd_wo}, {r_warp}, 4;\n    add.u64 {rd_sa}, {rd_sb}, {rd_wo};\n    st.shared.{} [{rd_sa}], {};\n{l_ast}:\n    bar.sync 0;",
            self.tid_reg, self.tid_reg, ty.ptx_mem_ty(), acc.name).unwrap();
        let (p_nw0, l_fin, p_iw, l_sld) = (self.regs.alloc_class(RegClass::Pred), self.regs.fresh_label("rf"), self.regs.alloc_class(RegClass::Pred), self.regs.fresh_label("sld"));
        writeln!(self.body, "    setp.ne.u32 {p_nw0}, {r_warp}, 0;\n    @{p_nw0} bra {l_fin};").unwrap();
        self.emit_reduce_identity(&acc, red.op);
        let (rd_lo, rd_la) = (self.regs.alloc_class(RegClass::U64), self.regs.alloc_class(RegClass::U64));
        writeln!(self.body, "    setp.ge.u32 {p_iw}, {r_lane}, {num_warps};\n    @{p_iw} bra {l_sld};\n    mul.wide.u32 {rd_lo}, {r_lane}, 4;\n    add.u64 {rd_la}, {rd_sb}, {rd_lo};\n    ld.shared.{} {}, [{rd_la}];\n{l_sld}:",
            ty.ptx_mem_ty(), acc.name).unwrap();
        self.emit_warp_butterfly(&acc, red.op);
        let (p_nt0, rd_oo, rd_oa) = (self.regs.alloc_class(RegClass::Pred), self.regs.alloc_class(RegClass::U64), self.regs.alloc_class(RegClass::U64));
        writeln!(self.body, "    setp.ne.u32 {p_nt0}, {}, 0;\n    @{p_nt0} bra {l_fin};\n    mul.wide.u32 {rd_oo}, {}, 4;\n    add.u64 {rd_oa}, {out_base}, {rd_oo};\n    st.global.{} [{rd_oa}], {};\n{l_fin}:",
            self.tid_reg, self.ctaid_reg, ty.ptx_mem_ty(), acc.name).unwrap();
    }

    fn emit_reduce_identity(&mut self, dst: &PtxReg, op: ReduceOp) {
        match (dst.ty, op) {
            (PtxScalarTy::F32, ReduceOp::Sum) => writeln!(self.body, "    mov.f32 {}, 0f00000000;", dst.name).unwrap(),
            (PtxScalarTy::F32, ReduceOp::Max) => writeln!(self.body, "    mov.f32 {}, 0fFF800000;", dst.name).unwrap(),
            (PtxScalarTy::I32, ReduceOp::Sum) => writeln!(self.body, "    mov.s32 {}, 0;", dst.name).unwrap(),
            (PtxScalarTy::I32, ReduceOp::Max) => writeln!(self.body, "    mov.b32 {}, 0x80000000;", dst.name).unwrap(),
            (PtxScalarTy::U32, _) => writeln!(self.body, "    mov.u32 {}, 0;", dst.name).unwrap(),
            (PtxScalarTy::Bool, _) => {}
        }
    }

    fn emit_reduce_combine(&mut self, acc: &PtxReg, peer: &PtxReg, op: ReduceOp) {
        let instr = match (acc.ty, op) {
            (PtxScalarTy::F32, ReduceOp::Sum) => "add.rn.f32", (PtxScalarTy::F32, ReduceOp::Max) => "max.f32",
            (PtxScalarTy::I32, ReduceOp::Sum) => "add.s32",    (PtxScalarTy::I32, ReduceOp::Max) => "max.s32",
            (PtxScalarTy::U32, ReduceOp::Sum) => "add.u32",    (PtxScalarTy::U32, ReduceOp::Max) => "max.u32",
            (PtxScalarTy::Bool, _) => return,
        };
        writeln!(self.body, "    {instr} {}, {}, {};", acc.name, acc.name, peer.name).unwrap();
    }

    fn emit_warp_butterfly(&mut self, acc: &PtxReg, op: ReduceOp) {
        let (bi, bo, peer) = (self.regs.alloc_class(RegClass::B32), self.regs.alloc_class(RegClass::B32), self.regs.alloc_scalar(acc.ty));
        for d in [16u32, 8, 4, 2, 1] {
            writeln!(self.body, "    mov.b32 {bi}, {};\n    shfl.sync.bfly.b32 {bo}, {bi}, {d}, 0x1f, 0xffffffff;\n    mov.b32 {}, {bo};", acc.name, peer.name).unwrap();
            self.emit_reduce_combine(acc, &peer, op);
        }
    }

    fn define_var(&mut self, name: &str, val: PtxVal, is_mut: bool) {
        if let Some(sc) = self.scopes.last_mut() { sc.insert(name.to_string(), val); }
        if is_mut { self.immut_vars.remove(name); self.bb_cache.retain(|(_, iv), _| iv != name); } else { self.immut_vars.insert(name.to_string()); }
    }
    fn lookup_var(&self, name: &str) -> Option<&PtxVal> { self.scopes.iter().rev().find_map(|sc| sc.get(name)) }

    fn alloc_val_for_type(&mut self, ty: &HirType) -> PtxVal {
        match ty {
            HirType::Prim(PrimType::Void) => PtxVal::Void,
            HirType::Prim(p) => PtxVal::Scalar(self.regs.alloc_scalar(PtxScalarTy::from_prim(*p).unwrap_or(PtxScalarTy::U32))),
            HirType::Struct(sn) => PtxVal::Struct {
                fields: self.module.find_struct(sn).map(|st| st.fields.iter().map(|f| (f.name.clone(), self.alloc_val_for_type(&f.ty))).collect()).unwrap_or_default(),
            },
            _ => PtxVal::Scalar(self.regs.alloc_scalar(PtxScalarTy::U32)),
        }
    }

    fn emit_copy_val(&mut self, dst: &PtxVal, src: &PtxVal) {
        match (dst, src) {
            (PtxVal::Scalar(dr), PtxVal::Scalar(sr)) if dr.name != sr.name => writeln!(self.body, "    mov.{} {}, {};", dr.ty.ptx_reg_ty(), dr.name, sr.name).unwrap(),
            (PtxVal::Struct { fields: df }, PtxVal::Struct { fields: sf }) => for ((_, dv), (_, sv)) in df.iter().zip(sf.iter()) { self.emit_copy_val(dv, sv); },
            _ => {}
        }
    }

    fn emit_stmts(&mut self, stmts: &[HirStmt]) { for s in stmts { self.emit_stmt(s); } }

    fn emit_stmt(&mut self, stmt: &HirStmt) {
        match stmt {
            HirStmt::Let { name, is_mut, ty, value, .. } => {
                let val = self.emit_expr(value);
                if *ty == HirType::Prim(PrimType::Void) { return; }
                let slot = if *is_mut || matches!(value.kind, HirExprKind::Var(_) | HirExprKind::FieldGet { .. } | HirExprKind::StructInit { .. }) {
                    let s = self.alloc_val_for_type(ty); self.emit_copy_val(&s, &val); s
                } else { val };
                self.define_var(name, slot, *is_mut);
            }
            HirStmt::Assign { name, value, .. } => {
                let val = self.emit_expr(value);
                self.bb_cache.retain(|(_, iv), _| iv != name);
                if let Some(dst) = self.lookup_var(name).cloned() { self.emit_copy_val(&dst, &val); }
            }
            HirStmt::FieldSet { var, path, value, .. } => {
                let val = self.emit_expr(value);
                if let Some(root) = self.lookup_var(var).cloned() { if let Some(t) = get_nested_val(&root, path) { self.emit_copy_val(t, &val); } }
            }
            HirStmt::IndexSet { target, index, value, .. } => {
                let (ik, ir, v) = (self.cacheable_idx_var(index), self.eval_as_u32(index), self.emit_expr(value));
                if let Some(sr) = v.as_scalar() { self.emit_buf_store(target, &ir, sr, ik.as_deref()); }
            }
            HirStmt::TableColSet { table, col_index, index, value, .. } => {
                let (ik, ir, v) = (self.cacheable_idx_var(index), self.eval_as_u32(index), self.emit_expr(value));
                if let (Some(bk), Some(sr)) = (self.plan.table_cols.get(&(table.clone(), *col_index)).cloned(), v.as_scalar()) {
                    self.emit_buf_store(&bk, &ir, sr, ik.as_deref());
                }
            }
            HirStmt::TableRowSet { table, struct_name, index, value, .. } => {
                let (ik, ir, v) = (self.cacheable_idx_var(index), self.eval_as_u32(index), self.emit_expr(value));
                if let Some(layout) = self.module.soa_layout(struct_name).cloned() {
                    for c in &layout.columns {
                        if let (Some(bk), Some(fv)) = (self.plan.table_cols.get(&(table.clone(), c.col_index)).cloned(), get_nested_val(&v, &c.segments)) {
                            if let Some(sr) = fv.as_scalar() { self.emit_buf_store(&bk, &ir, sr, ik.as_deref()); }
                        }
                    }
                }
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let p_c = self.eval_as_pred(cond); self.bb_cache.clear();
                let (l_el, l_en) = (self.regs.fresh_label("el"), self.regs.fresh_label("ei"));
                writeln!(self.body, "    @!{p_c} bra {};", if else_body.is_empty() { &l_en } else { &l_el }).unwrap();
                self.scopes.push(HashMap::new()); self.emit_stmts(then_body); self.scopes.pop(); self.bb_cache.clear();
                if !else_body.is_empty() {
                    writeln!(self.body, "    bra {l_en};\n{l_el}:").unwrap();
                    self.scopes.push(HashMap::new()); self.emit_stmts(else_body); self.scopes.pop(); self.bb_cache.clear();
                }
                writeln!(self.body, "{l_en}:").unwrap();
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let st = PtxScalarTy::from_prim(*var_ty).unwrap_or(PtxScalarTy::U32);
                let (sv, ev, iv, er) = (self.emit_expr(start), self.emit_expr(end), self.regs.alloc_scalar(st), self.regs.alloc_scalar(st));
                if let Some(sr) = sv.as_scalar() { self.emit_copy_val(&PtxVal::Scalar(iv.clone()), &PtxVal::Scalar(sr.clone())); }
                if let Some(rr) = ev.as_scalar() { self.emit_copy_val(&PtxVal::Scalar(er.clone()), &PtxVal::Scalar(rr.clone())); }
                self.bb_cache.clear();
                let (lh, le, pd) = (self.regs.fresh_label("fh"), self.regs.fresh_label("fe"), self.regs.alloc_class(RegClass::Pred));
                writeln!(self.body, "{lh}:\n    setp.{}.{} {pd}, {}, {};\n    @{pd} bra {le};", if *inclusive { "gt" } else { "ge" }, st.ptx_reg_ty(), iv.name, er.name).unwrap();
                self.scopes.push(HashMap::new()); self.define_var(var, PtxVal::Scalar(iv.clone()), true); self.emit_stmts(body); self.scopes.pop(); self.bb_cache.clear();
                writeln!(self.body, "    add.{} {}, {}, 1;\n    bra {lh};\n{le}:", st.ptx_reg_ty(), iv.name, iv.name).unwrap();
            }
            HirStmt::While { cond, body, .. } => {
                self.bb_cache.clear();
                let (lh, le) = (self.regs.fresh_label("wh"), self.regs.fresh_label("we"));
                writeln!(self.body, "{lh}:").unwrap();
                let pc = self.eval_as_pred(cond);
                writeln!(self.body, "    @!{pc} bra {le};").unwrap();
                self.scopes.push(HashMap::new()); self.emit_stmts(body); self.scopes.pop(); self.bb_cache.clear();
                writeln!(self.body, "    bra {lh};\n{le}:").unwrap();
            }
            HirStmt::Match { scrutinee, arms, .. } => { let sv = self.emit_expr(scrutinee); self.bb_cache.clear(); self.emit_match_arms(&sv, &scrutinee.ty, arms, None); self.bb_cache.clear(); }
            HirStmt::Return { value, .. } => {
                if let Some(fr) = self.inline_stack.last() {
                    let (dst, lbl) = (fr.ret_val.clone(), fr.exit_label.clone());
                    if let (Some(ve), Some(d)) = (value, dst) { let v = self.emit_expr(ve); self.emit_copy_val(&d, &v); }
                    writeln!(self.body, "    bra {lbl};").unwrap();
                } else {
                    if let (Some(ve), Some((rp, rt))) = (value, self.out_result_ptr.clone()) {
                        if let Some(sr) = self.emit_expr(ve).as_scalar() { self.emit_store_at(&rp, sr, rt); }
                    }
                    writeln!(self.body, "    ret;").unwrap();
                }
                self.bb_cache.clear();
            }
            HirStmt::Lease { body, .. } => { self.scopes.push(HashMap::new()); self.emit_stmts(body); self.scopes.pop(); }
            HirStmt::Pre { .. } | HirStmt::AwaitSlot { .. } => {}
            HirStmt::ExprStmt { expr, .. } => { let _ = self.emit_expr(expr); }
        }
    }

    fn emit_match_arms(&mut self, sv: &PtxVal, sc_ty: &HirType, arms: &[HirMatchArm], dst: Option<&PtxVal>) {
        let l_end = self.regs.fresh_label("me");
        for (i, arm) in arms.iter().enumerate() {
            let (l_next, mut bound) = (self.regs.fresh_label("mn"), None);
            let has_guard = match &arm.pattern {
                HirPattern::Wildcard => false,
                HirPattern::Binding(b) => { bound = Some(b.clone()); false }
                HirPattern::IntLit(v) => {
                    if let Some(sr) = sv.as_scalar() {
                        let p = self.regs.alloc_class(RegClass::Pred);
                        if *sc_ty == HirType::Prim(PrimType::U32) { writeln!(self.body, "    setp.ne.u32 {p}, {}, {};", sr.name, *v as u32).unwrap(); }
                        else if (*v as i32) == i32::MIN { let sm = self.regs.alloc_class(RegClass::S32); writeln!(self.body, "    mov.b32 {sm}, 0x80000000;\n    setp.ne.s32 {p}, {}, {sm};", sr.name).unwrap(); }
                        else { writeln!(self.body, "    setp.ne.s32 {p}, {}, {};", sr.name, *v as i32).unwrap(); }
                        writeln!(self.body, "    @{p} bra {l_next};").unwrap();
                    }
                    true
                }
                HirPattern::BoolLit(b) => { if let Some(sr) = sv.as_scalar() { writeln!(self.body, "    @{} bra {l_next};", if *b { format!("!{}", sr.name) } else { sr.name.clone() }).unwrap(); } true }
                HirPattern::Variant { tag, .. } => { if let Some(sr) = sv.as_scalar() { let p = self.regs.alloc_class(RegClass::Pred); writeln!(self.body, "    setp.ne.u32 {p}, {}, {tag};\n    @{p} bra {l_next};", sr.name).unwrap(); } true }
            };
            self.scopes.push(HashMap::new());
            if let Some(b) = bound { self.define_var(&b, sv.clone(), false); }
            self.emit_stmts(&arm.body);
            if let Some(ve) = &arm.value { let v = self.emit_expr(ve); if let Some(d) = dst { self.emit_copy_val(d, &v); } }
            self.scopes.pop();
            if i + 1 < arms.len() { writeln!(self.body, "    bra {l_end};").unwrap(); }
            if has_guard { writeln!(self.body, "{l_next}:").unwrap(); }
        }
        writeln!(self.body, "{l_end}:").unwrap();
    }

    fn emit_expr(&mut self, expr: &HirExpr) -> PtxVal {
        match &expr.kind {
            HirExprKind::VoidLit => PtxVal::Void,
            HirExprKind::IntLit(v) => {
                let st = if expr.ty == HirType::Prim(PrimType::U32) { PtxScalarTy::U32 } else { PtxScalarTy::I32 };
                let r = self.regs.alloc_scalar(st);
                if st == PtxScalarTy::U32 { writeln!(self.body, "    mov.u32 {}, {};", r.name, *v as u32).unwrap(); }
                else if (*v as i32) == i32::MIN { writeln!(self.body, "    mov.b32 {}, 0x80000000;", r.name).unwrap(); }
                else { writeln!(self.body, "    mov.s32 {}, {};", r.name, *v as i32).unwrap(); }
                PtxVal::Scalar(r)
            }
            HirExprKind::UIntLit(v) => {
                let st = if expr.ty == HirType::Prim(PrimType::I32) { PtxScalarTy::I32 } else { PtxScalarTy::U32 };
                let r = self.regs.alloc_scalar(st);
                if st == PtxScalarTy::I32 {
                    if (*v as i32) == i32::MIN { writeln!(self.body, "    mov.b32 {}, 0x80000000;", r.name).unwrap(); }
                    else { writeln!(self.body, "    mov.s32 {}, {};", r.name, *v as i32).unwrap(); }
                } else { writeln!(self.body, "    mov.u32 {}, {};", r.name, *v as u32).unwrap(); }
                PtxVal::Scalar(r)
            }
            HirExprKind::FloatLit(v) => {
                let r = self.regs.alloc_scalar(PtxScalarTy::F32);
                match fmt_ptx_f32(*v as f32) {
                    Ok(lit) => writeln!(self.body, "    mov.f32 {}, {lit};", r.name).unwrap(),
                    Err(m) => { self.errors.push(PtxError::unsup(&self.plan.func.name, m, expr.span, "Use finite f32 literals.")); writeln!(self.body, "    mov.f32 {}, 0f00000000;", r.name).unwrap(); }
                }
                PtxVal::Scalar(r)
            }
            HirExprKind::BoolLit(b) => { let r = self.regs.alloc_scalar(PtxScalarTy::Bool); writeln!(self.body, "    setp.eq.u32 {}, {}, 1;", r.name, usize::from(*b)).unwrap(); PtxVal::Scalar(r) }
            HirExprKind::Var(n) => self.lookup_var(n).cloned().unwrap_or(PtxVal::Void),
            HirExprKind::Unary { op, expr: inner } => {
                let Some(sr) = self.emit_expr(inner).as_scalar().cloned() else { return PtxVal::Void; };
                let dr = self.regs.alloc_scalar(sr.ty);
                match (op, sr.ty) {
                    (UnaryOp::Neg, PtxScalarTy::F32) => writeln!(self.body, "    neg.f32 {}, {};", dr.name, sr.name).unwrap(),
                    (UnaryOp::Neg, PtxScalarTy::I32) => writeln!(self.body, "    neg.s32 {}, {};", dr.name, sr.name).unwrap(),
                    (UnaryOp::Not, PtxScalarTy::Bool) => writeln!(self.body, "    not.pred {}, {};", dr.name, sr.name).unwrap(),
                    (UnaryOp::BitNot, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    not.b32 {}, {};", dr.name, sr.name).unwrap(),
                    _ => {}
                }
                PtxVal::Scalar(dr)
            }
            HirExprKind::Binary { op, lhs, rhs } => self.emit_binary(*op, lhs, rhs, &expr.ty),
            HirExprKind::Cast { expr: inner, to } => {
                let Some(sr) = self.emit_expr(inner).as_scalar().cloned() else { return PtxVal::Void; };
                PtxScalarTy::from_prim(*to).map(|dt| PtxVal::Scalar(self.emit_cast(&sr, dt))).unwrap_or(PtxVal::Void)
            }
            HirExprKind::Call { callee, args, .. } => self.emit_inlined_call(callee, args),
            HirExprKind::StructInit { struct_name, fields } => {
                let names: Vec<String> = self.module.find_struct(struct_name).map(|st| st.fields.iter().map(|f| f.name.clone()).collect())
                    .unwrap_or_else(|| fields.iter().map(|(n, _)| n.clone()).collect());
                PtxVal::Struct { fields: names.into_iter().filter_map(|fnm| fields.iter().find(|(n, _)| n == &fnm).map(|(_, fe)| (fnm, self.emit_expr(fe)))).collect() }
            }
            HirExprKind::FieldGet { base, field } => get_nested_val(&self.emit_expr(base), std::slice::from_ref(field)).cloned().unwrap_or(PtxVal::Void),
            HirExprKind::TableLen { table } => PtxVal::Scalar(self.container_len_reg(table)),
            HirExprKind::SharedLen { target } => PtxVal::Scalar(self.container_len_reg(target)),
            HirExprKind::SliceLen { slice } => PtxVal::Scalar(self.container_len_reg(match &slice.kind {
                HirExprKind::Var(s) => s.as_str(), HirExprKind::TableColSlice { table, .. } => table.as_str(), _ => "",
            })),
            HirExprKind::TableColGet { table, col_index, index, .. } => {
                let (ik, ir) = (self.cacheable_idx_var(index), self.eval_as_u32(index));
                self.plan.table_cols.get(&(table.clone(), *col_index)).cloned().map(|bk| PtxVal::Scalar(self.emit_buf_load(&bk, &ir, ik.as_deref()))).unwrap_or(PtxVal::Void)
            }
            HirExprKind::TableRowGet { table, struct_name, index } => {
                let (ik, ir) = (self.cacheable_idx_var(index), self.eval_as_u32(index));
                self.reconstruct_soa_struct(table, struct_name, &[], &ir, ik.as_deref())
            }
            HirExprKind::SliceGet { slice, index } => {
                let (ik, ir) = (self.cacheable_idx_var(index), self.eval_as_u32(index));
                let bk = match &slice.kind { HirExprKind::Var(s) => Some(s.clone()), HirExprKind::TableColSlice { table, col_index, .. } => self.plan.table_cols.get(&(table.clone(), *col_index)).cloned(), _ => None };
                bk.map(|k| PtxVal::Scalar(self.emit_buf_load(&k, &ir, ik.as_deref()))).unwrap_or(PtxVal::Void)
            }
            HirExprKind::SharedAtomicLoad { target, index } => {
                let (ir, info) = (self.eval_as_u32(index), self.plan.bufs.get(target).unwrap().clone());
                let (addr, dst) = (self.emit_elem_addr(target, &ir), self.regs.alloc_scalar(info.elem_ty));
                writeln!(self.body, "    ld.global.relaxed.gpu.{} {}, [{addr}];", info.elem_ty.ptx_mem_ty(), dst.name).unwrap();
                PtxVal::Scalar(dst)
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let (ir, v, info) = (self.eval_as_u32(index), self.emit_expr(value), self.plan.bufs.get(target).unwrap().clone());
                let (addr, old) = (self.emit_elem_addr(target, &ir), self.regs.alloc_scalar(info.elem_ty));
                if let Some(vr) = v.as_scalar() { writeln!(self.body, "    atom.global.add.{} {}, [{addr}], {};", info.elem_ty.ptx_mem_ty(), old.name, vr.name).unwrap(); }
                PtxVal::Scalar(old)
            }
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let (ir, v, info) = (self.eval_as_u32(index), self.emit_expr(value), self.plan.bufs.get(target).unwrap().clone());
                let addr = self.emit_elem_addr(target, &ir);
                if let Some(vr) = v.as_scalar() { writeln!(self.body, "    st.global.relaxed.gpu.{} [{addr}], {};", info.elem_ty.ptx_mem_ty(), vr.name).unwrap(); }
                PtxVal::Void
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                let (res, pc) = (self.alloc_val_for_type(&expr.ty), self.eval_as_pred(cond));
                self.bb_cache.clear();
                let (le, lf) = (self.regs.fresh_label("ie"), self.regs.fresh_label("if"));
                writeln!(self.body, "    @!{pc} bra {le};").unwrap();
                let tv = self.emit_expr(then_expr); self.emit_copy_val(&res, &tv); self.bb_cache.clear();
                writeln!(self.body, "    bra {lf};\n{le}:").unwrap();
                let ev = self.emit_expr(else_expr); self.emit_copy_val(&res, &ev); self.bb_cache.clear();
                writeln!(self.body, "{lf}:").unwrap();
                res
            }
            HirExprKind::MatchExpr { scrutinee, arms } => {
                let (res, sv) = (self.alloc_val_for_type(&expr.ty), self.emit_expr(scrutinee));
                self.bb_cache.clear(); self.emit_match_arms(&sv, &scrutinee.ty, arms, Some(&res)); self.bb_cache.clear(); res
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                self.scopes.push(HashMap::new()); self.emit_stmts(stmts);
                let v = tail.as_ref().map(|t| self.emit_expr(t)).unwrap_or(PtxVal::Void);
                self.scopes.pop(); v
            }
            _ => PtxVal::Void,
        }
    }

    fn emit_binary(&mut self, op: BinOp, lhs: &HirExpr, rhs: &HirExpr, res_ty: &HirType) -> PtxVal {
        if matches!(op, BinOp::And | BinOp::Or) {
            let (pr, pl) = (self.regs.alloc_scalar(PtxScalarTy::Bool), self.eval_as_pred(lhs));
            self.bb_cache.clear();
            let ld = self.regs.fresh_label("sc");
            writeln!(self.body, "    mov.pred {}, {pl};\n    @{} bra {ld};", pr.name, if op == BinOp::And { format!("!{pl}") } else { pl.clone() }).unwrap();
            let prh = self.eval_as_pred(rhs);
            writeln!(self.body, "    mov.pred {}, {prh};\n{ld}:", pr.name).unwrap();
            self.bb_cache.clear();
            return PtxVal::Scalar(pr);
        }
        if self.opts.emit_fma && *res_ty == HirType::Prim(PrimType::F32) {
            if let Some(r) = self.try_emit_fma(op, lhs, rhs) { return PtxVal::Scalar(r); }
        }
        let (lv, rv) = (self.emit_expr(lhs), self.emit_expr(rhs));
        let (Some(lr), Some(rr)) = (lv.as_scalar(), rv.as_scalar()) else { return PtxVal::Void; };
        if matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge) {
            let p = self.regs.alloc_scalar(PtxScalarTy::Bool);
            if lr.ty == PtxScalarTy::Bool {
                let pt = self.regs.alloc_class(RegClass::Pred);
                writeln!(self.body, "    xor.pred {pt}, {}, {};\n    {} {}, {pt};", lr.name, rr.name, if op == BinOp::Eq { "not.pred" } else { "mov.pred" }, p.name).unwrap();
            } else {
                let cmp = match op { BinOp::Eq => "eq", BinOp::Ne => if lr.ty == PtxScalarTy::F32 { "neu" } else { "ne" }, BinOp::Lt => "lt", BinOp::Le => "le", BinOp::Gt => "gt", BinOp::Ge => "ge", _ => unreachable!() };
                writeln!(self.body, "    setp.{cmp}.{} {}, {}, {};", lr.ty.ptx_reg_ty(), p.name, lr.name, rr.name).unwrap();
            }
            return PtxVal::Scalar(p);
        }
        let dr = self.regs.alloc_scalar(lr.ty);
        match (op, lr.ty) {
            (BinOp::Add, PtxScalarTy::F32) => writeln!(self.body, "    add.rn.f32 {}, {}, {};", dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Sub, PtxScalarTy::F32) => writeln!(self.body, "    sub.rn.f32 {}, {}, {};", dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Mul, PtxScalarTy::F32) => writeln!(self.body, "    mul.rn.f32 {}, {}, {};", dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Div, PtxScalarTy::F32) => writeln!(self.body, "    {} {}, {}, {};", if self.fast_math { "div.approx.f32" } else { "div.rn.f32" }, dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Rem, PtxScalarTy::F32) => {
                let (q, tq, ntq) = (self.regs.alloc_class(RegClass::F32), self.regs.alloc_class(RegClass::F32), self.regs.alloc_class(RegClass::F32));
                writeln!(self.body, "    div.rn.f32 {q}, {}, {};\n    cvt.rzi.f32.f32 {tq}, {q};\n    neg.f32 {ntq}, {tq};\n    fma.rn.f32 {}, {ntq}, {}, {};", lr.name, rr.name, dr.name, rr.name, lr.name).unwrap();
            }
            (BinOp::Add, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    add.{} {}, {}, {};", lr.ty.ptx_reg_ty(), dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Sub, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    sub.{} {}, {}, {};", lr.ty.ptx_reg_ty(), dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Mul, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    mul.lo.{} {}, {}, {};", lr.ty.ptx_reg_ty(), dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Div, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    div.{} {}, {}, {};", lr.ty.ptx_reg_ty(), dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Rem, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    rem.{} {}, {}, {};", lr.ty.ptx_reg_ty(), dr.name, lr.name, rr.name).unwrap(),
            (BinOp::BitAnd, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    and.b32 {}, {}, {};", dr.name, lr.name, rr.name).unwrap(),
            (BinOp::BitOr, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    or.b32 {}, {}, {};", dr.name, lr.name, rr.name).unwrap(),
            (BinOp::BitXor, PtxScalarTy::I32 | PtxScalarTy::U32) => writeln!(self.body, "    xor.b32 {}, {}, {};", dr.name, lr.name, rr.name).unwrap(),
            (BinOp::Shl, PtxScalarTy::I32 | PtxScalarTy::U32) => {
                let sh = self.regs.alloc_class(RegClass::U32);
                writeln!(self.body, "    mov.b32 {sh}, {};\n    and.b32 {sh}, {sh}, 31;\n    shl.b32 {}, {}, {sh};", rr.name, dr.name, lr.name).unwrap();
            }
            (BinOp::Shr, PtxScalarTy::I32 | PtxScalarTy::U32) => {
                let sh = self.regs.alloc_class(RegClass::U32);
                writeln!(self.body, "    mov.b32 {sh}, {};\n    and.b32 {sh}, {sh}, 31;\n    shr.{} {}, {}, {sh};", rr.name, lr.ty.ptx_reg_ty(), dr.name, lr.name).unwrap();
            }
            _ => {}
        }
        PtxVal::Scalar(dr)
    }

    fn try_emit_fma(&mut self, op: BinOp, lhs: &HirExpr, rhs: &HirExpr) -> Option<PtxReg> {
        match op {
            BinOp::Add => {
                if let HirExprKind::Binary { op: BinOp::Mul, lhs: a, rhs: b } = &lhs.kind {
                    let (ra, rb, rc, d) = (self.emit_expr(a), self.emit_expr(b), self.emit_expr(rhs), self.regs.alloc_scalar(PtxScalarTy::F32));
                    writeln!(self.body, "    fma.rn.f32 {}, {}, {}, {};", d.name, ra.as_scalar()?.name, rb.as_scalar()?.name, rc.as_scalar()?.name).unwrap();
                    return Some(d);
                }
                if let HirExprKind::Binary { op: BinOp::Mul, lhs: a, rhs: b } = &rhs.kind {
                    let (rc, ra, rb, d) = (self.emit_expr(lhs), self.emit_expr(a), self.emit_expr(b), self.regs.alloc_scalar(PtxScalarTy::F32));
                    writeln!(self.body, "    fma.rn.f32 {}, {}, {}, {};", d.name, ra.as_scalar()?.name, rb.as_scalar()?.name, rc.as_scalar()?.name).unwrap();
                    return Some(d);
                }
            }
            BinOp::Sub => {
                if let HirExprKind::Binary { op: BinOp::Mul, lhs: a, rhs: b } = &lhs.kind {
                    let (ra, rb, rc, nc, d) = (self.emit_expr(a), self.emit_expr(b), self.emit_expr(rhs), self.regs.alloc_class(RegClass::F32), self.regs.alloc_scalar(PtxScalarTy::F32));
                    writeln!(self.body, "    neg.f32 {nc}, {};\n    fma.rn.f32 {}, {}, {}, {nc};", rc.as_scalar()?.name, d.name, ra.as_scalar()?.name, rb.as_scalar()?.name).unwrap();
                    return Some(d);
                }
                if let HirExprKind::Binary { op: BinOp::Mul, lhs: a, rhs: b } = &rhs.kind {
                    let (rc, ra, rb, na, d) = (self.emit_expr(lhs), self.emit_expr(a), self.emit_expr(b), self.regs.alloc_class(RegClass::F32), self.regs.alloc_scalar(PtxScalarTy::F32));
                    writeln!(self.body, "    neg.f32 {na}, {};\n    fma.rn.f32 {}, {na}, {}, {};", ra.as_scalar()?.name, d.name, rb.as_scalar()?.name, rc.as_scalar()?.name).unwrap();
                    return Some(d);
                }
            }
            _ => {}
        }
        None
    }

    fn emit_inlined_call(&mut self, callee: &str, args: &[HirExpr]) -> PtxVal {
        let Some(&hf) = self.fn_map.get(callee) else { return PtxVal::Void; };
        let mut bound = Vec::with_capacity(args.len());
        for (p, a) in hf.params.iter().zip(args.iter()) {
            if p.is_inout { if let HirExprKind::Var(vn) = &a.kind { if let Some(s) = self.lookup_var(vn).cloned() { bound.push((p.name.clone(), s, true)); continue; } } }
            let av = self.emit_expr(a);
            let slot = if p.is_mut { let s = self.alloc_val_for_type(&p.ty); self.emit_copy_val(&s, &av); s } else { av };
            bound.push((p.name.clone(), slot, p.is_mut));
        }
        self.bb_cache.clear();
        let ret_slot = if hf.ret == HirType::Prim(PrimType::Void) { None } else { Some(self.alloc_val_for_type(&hf.ret)) };
        let exit_label = self.regs.fresh_label(&format!("ret_{}", sanitize_ptx_ident(callee)));
        let (saved_sc, saved_im) = (std::mem::take(&mut self.scopes), std::mem::take(&mut self.immut_vars));
        let mut hsc = HashMap::new();
        for (pn, v, ism) in bound { hsc.insert(pn.clone(), v); if !ism { self.immut_vars.insert(pn); } }
        self.scopes.push(hsc);
        self.inline_stack.push(InlineFrame { ret_val: ret_slot.clone(), exit_label: exit_label.clone() });
        self.emit_stmts(&hf.body);
        self.inline_stack.pop();
        self.scopes = saved_sc; self.immut_vars = saved_im; self.bb_cache.clear();
        writeln!(self.body, "{exit_label}:").unwrap();
        ret_slot.unwrap_or(PtxVal::Void)
    }

    fn emit_cast(&mut self, sr: &PtxReg, dst_ty: PtxScalarTy) -> PtxReg {
        if sr.ty == dst_ty { return sr.clone(); }
        let dr = self.regs.alloc_scalar(dst_ty);
        match (sr.ty, dst_ty) {
            (PtxScalarTy::I32, PtxScalarTy::F32) => writeln!(self.body, "    cvt.rn.f32.s32 {}, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::U32, PtxScalarTy::F32) => writeln!(self.body, "    cvt.rn.f32.u32 {}, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::F32, PtxScalarTy::I32) => writeln!(self.body, "    cvt.rzi.s32.f32 {}, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::F32, PtxScalarTy::U32) => writeln!(self.body, "    cvt.rzi.u32.f32 {}, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::I32, PtxScalarTy::U32) | (PtxScalarTy::U32, PtxScalarTy::I32) => writeln!(self.body, "    mov.b32 {}, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::Bool, PtxScalarTy::U32) => writeln!(self.body, "    selp.u32 {}, 1, 0, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::Bool, PtxScalarTy::I32) => writeln!(self.body, "    selp.s32 {}, 1, 0, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::Bool, PtxScalarTy::F32) => writeln!(self.body, "    selp.f32 {}, 0f3F800000, 0f00000000, {};", dr.name, sr.name).unwrap(),
            (PtxScalarTy::U32, PtxScalarTy::Bool) => writeln!(self.body, "    setp.ne.u32 {}, {}, 0;", dr.name, sr.name).unwrap(),
            (PtxScalarTy::I32, PtxScalarTy::Bool) => writeln!(self.body, "    setp.ne.s32 {}, {}, 0;", dr.name, sr.name).unwrap(),
            (PtxScalarTy::F32, PtxScalarTy::Bool) => writeln!(self.body, "    setp.ne.f32 {}, {}, 0f00000000;", dr.name, sr.name).unwrap(),
            _ => {}
        }
        dr
    }

    fn eval_as_u32(&mut self, expr: &HirExpr) -> String {
        match self.emit_expr(expr).as_scalar() {
            Some(r) if r.ty == PtxScalarTy::U32 => r.name.clone(),
            Some(r) => self.emit_cast(r, PtxScalarTy::U32).name,
            None => { let z = self.regs.alloc_class(RegClass::U32); writeln!(self.body, "    mov.u32 {z}, 0;").unwrap(); z }
        }
    }
    fn eval_as_pred(&mut self, expr: &HirExpr) -> String {
        match self.emit_expr(expr).as_scalar() {
            Some(r) if r.ty == PtxScalarTy::Bool => r.name.clone(),
            Some(r) => self.emit_cast(r, PtxScalarTy::Bool).name,
            None => { let p = self.regs.alloc_class(RegClass::Pred); writeln!(self.body, "    setp.eq.u32 {p}, 0, 1;").unwrap(); p }
        }
    }
    fn cast_u32_to_prim(&mut self, r_u32: &str, ty: PrimType) -> PtxReg {
        let st = PtxScalarTy::from_prim(ty).unwrap_or(PtxScalarTy::U32);
        if st == PtxScalarTy::U32 { let d = self.regs.alloc_scalar(PtxScalarTy::U32); writeln!(self.body, "    mov.u32 {}, {r_u32};", d.name).unwrap(); d }
        else { self.emit_cast(&PtxReg { name: r_u32.into(), ty: PtxScalarTy::U32 }, st) }
    }
    fn container_len_reg(&self, name: &str) -> PtxReg {
        let r = if self.plan.primary_container.as_deref() == Some(name) { self.len_reg.clone() }
        else { self.extra_len_regs.get(name).cloned().unwrap_or_else(|| self.len_reg.clone()) };
        PtxReg { name: r, ty: PtxScalarTy::U32 }
    }
    fn cacheable_idx_var(&self, idx: &HirExpr) -> Option<String> {
        if let HirExprKind::Var(vn) = &idx.kind { if self.immut_vars.contains(vn) { return Some(vn.clone()); } }
        None
    }
    fn emit_elem_addr(&mut self, buf_key: &str, idx_u32: &str) -> String {
        let (base, off, addr) = (self.buf_ptrs.get(buf_key).unwrap().clone(), self.regs.alloc_class(RegClass::U64), self.regs.alloc_class(RegClass::U64));
        writeln!(self.body, "    mul.wide.u32 {off}, {idx_u32}, 4;\n    add.u64 {addr}, {base}, {off};").unwrap();
        addr
    }
    fn emit_buf_load(&mut self, buf_key: &str, idx_u32: &str, idx_var: Option<&str>) -> PtxReg {
        let info = self.plan.bufs.get(buf_key).unwrap().clone();
        if !info.is_atomic { if let Some(iv) = idx_var { if let Some(c) = self.bb_cache.get(&(buf_key.into(), iv.into())) { return c.clone(); } } }
        let (addr, ld) = (self.emit_elem_addr(buf_key, idx_u32), if info.access == PtxAccess::Read { "ld.global.nc" } else { "ld.global" });
        let res = if info.elem_ty == PtxScalarTy::Bool {
            let (ru, rp) = (self.regs.alloc_class(RegClass::U32), self.regs.alloc_scalar(PtxScalarTy::Bool));
            writeln!(self.body, "    {ld}.u32 {ru}, [{addr}];\n    setp.ne.u32 {}, {ru}, 0;", rp.name).unwrap(); rp
        } else {
            let d = self.regs.alloc_scalar(info.elem_ty); writeln!(self.body, "    {ld}.{} {}, [{addr}];", info.elem_ty.ptx_mem_ty(), d.name).unwrap(); d
        };
        if !info.is_atomic { if let Some(iv) = idx_var { self.bb_cache.insert((buf_key.into(), iv.into()), res.clone()); } }
        res
    }
    fn emit_buf_store(&mut self, buf_key: &str, idx_u32: &str, val: &PtxReg, idx_var: Option<&str>) {
        let info = self.plan.bufs.get(buf_key).unwrap().clone();
        let addr = self.emit_elem_addr(buf_key, idx_u32);
        self.emit_store_at(&addr, val, info.elem_ty);
        self.bb_cache.retain(|(bk, _), _| bk != buf_key);
        if !info.is_atomic { if let Some(iv) = idx_var { self.bb_cache.insert((buf_key.into(), iv.into()), val.clone()); } }
    }
    fn emit_store_at(&mut self, addr: &str, val: &PtxReg, elem_ty: PtxScalarTy) {
        if elem_ty == PtxScalarTy::Bool {
            let ru = self.regs.alloc_class(RegClass::U32); writeln!(self.body, "    selp.u32 {ru}, 1, 0, {};\n    st.global.u32 [{addr}], {ru};", val.name).unwrap();
        } else { writeln!(self.body, "    st.global.{} [{addr}], {};", elem_ty.ptx_mem_ty(), val.name).unwrap(); }
    }
    fn reconstruct_soa_struct(&mut self, table: &str, sname: &str, prefix: &[String], idx_u32: &str, idx_var: Option<&str>) -> PtxVal {
        let Some(st) = self.module.find_struct(sname).cloned() else { return PtxVal::Void; };
        let layout = self.plan.func.params.iter().find(|p| p.name == table).and_then(|p| match &p.ty { HirType::Table(tn) => self.module.soa_layout(tn).cloned(), _ => None });
        let fields = st.fields.iter().map(|f| {
            let mut next = prefix.to_vec(); next.push(f.name.clone());
            let fv = match &f.ty {
                HirType::Struct(sub) => self.reconstruct_soa_struct(table, sub, &next, idx_u32, idx_var),
                HirType::Prim(_) => layout.as_ref().and_then(|l| l.find_column(&next.join("."))).and_then(|c| self.plan.table_cols.get(&(table.into(), c.col_index)).cloned())
                    .map(|bk| PtxVal::Scalar(self.emit_buf_load(&bk, idx_u32, idx_var))).unwrap_or(PtxVal::Void),
                _ => PtxVal::Void,
            };
            (f.name.clone(), fv)
        }).collect();
        PtxVal::Struct { fields }
    }
}

fn get_nested_val<'a>(root: &'a PtxVal, path: &[String]) -> Option<&'a PtxVal> {
    let mut cur = root;
    for seg in path { match cur { PtxVal::Struct { fields } => cur = &fields.iter().find(|(n, _)| n == seg)?.1, _ => return None } }
    Some(cur)
}
fn is_zero_lit(e: &HirExpr) -> bool { matches!(e.kind, HirExprKind::IntLit(0) | HirExprKind::UIntLit(0)) }
fn extract_len_container(e: &HirExpr) -> Option<String> {
    match &e.kind {
        HirExprKind::TableLen { table } => Some(table.clone()), HirExprKind::SharedLen { target } => Some(target.clone()),
        HirExprKind::SliceLen { slice } => match &slice.kind { HirExprKind::Var(v) => Some(v.clone()), HirExprKind::TableColSlice { table, .. } => Some(table.clone()), _ => None },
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
            HirStmt::Match { scrutinee, arms, .. } => { walk_hir_expr(scrutinee, f); for a in arms { walk_hir_stmts(&a.body, f); if let Some(v) = &a.value { walk_hir_expr(v, f); } } }
            HirStmt::Lease { body, .. } => walk_hir_stmts(body, f),
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { .. } => {}
        }
    }
}
fn walk_hir_expr<'a>(expr: &'a HirExpr, f: &mut impl FnMut(HirNode<'a>)) {
    f(HirNode::Expr(expr));
    match &expr.kind {
        HirExprKind::MatchExpr { arms, .. } => for a in arms { walk_hir_stmts(&a.body, f); },
        HirExprKind::BlockExpr { stmts, .. } => walk_hir_stmts(stmts, f),
        _ => {}
    }
    expr.for_each_child(&mut |c| walk_hir_expr(c, f));
}
fn stmts_have_reduce(stmts: &[HirStmt]) -> bool { let mut f = false; walk_hir_stmts(stmts, &mut |n| if matches!(n, HirNode::Expr(e) if matches!(e.kind, HirExprKind::Reduce { .. })) { f = true; }); f }
fn expr_has_reduce(expr: &HirExpr) -> bool { let mut f = false; walk_hir_expr(expr, &mut |n| if matches!(n, HirNode::Expr(e) if matches!(e.kind, HirExprKind::Reduce { .. })) { f = true; }); f }
