// SPDX-License-Identifier: Apache-2.0
//! Module 2: Real `oxc_parser` (MIT) TypeScript AST Signature Extractor,
//! Dynamic-JS Rejector, Vuro v1.5 `@export(napi)` Kernel Emitter & Differential
//! Parity + FFI Break-Even Benchmark Harness Generator (`diff_harness.mjs`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionBody, AssignmentExpression, AssignmentOperator, AssignmentTarget,
    BinaryOperator, BindingPattern, Declaration, Expression, ForStatement, ForStatementInit,
    FormalParameters, FunctionBody, LogicalOperator, MemberExpression, SimpleAssignmentTarget,
    Statement, TSType, TSTypeName, UnaryOperator, UpdateOperator, VariableDeclarationKind,
};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use serde::{Deserialize, Serialize};
use vuro_v15_codegen::{compile_napi_addon, compile_to_c11, emit_napi_dts, C11BuildProfile, NativeBuildReceipt};
use vuro_v15_unified::KEYWORDS as VURO_KEYWORDS;

use crate::v8_profiler::{FfiRecommendation, ProfileReport, WorkloadKind};

const DOM_GLOBALS: &[&str] = &[
    "document", "window", "globalThis", "self", "navigator", "location", "localStorage",
    "sessionStorage", "HTMLElement", "Element", "Node", "fetch", "XMLHttpRequest",
    "console", "setTimeout", "setInterval",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VuroKernelType {
    U8, I32, U32, I64, U64, F32, F64, Bool, Void,
    BufferU8, SliceF32, SliceF64, SliceI32, SliceU32, SliceI64, SliceU64,
}

impl VuroKernelType {
    pub const fn vuro_syntax(self) -> &'static str {
        match self {
            Self::U8 => "u8", Self::I32 => "i32", Self::U32 => "u32", Self::I64 => "i64",
            Self::U64 => "u64", Self::F32 => "f32", Self::F64 => "f64", Self::Bool => "bool",
            Self::Void => "void", Self::BufferU8 => "Buffer<u8>", Self::SliceF32 => "Slice<f32>",
            Self::SliceF64 => "Slice<f64>", Self::SliceI32 => "Slice<i32>", Self::SliceU32 => "Slice<u32>",
            Self::SliceI64 => "Slice<i64>", Self::SliceU64 => "Slice<u64>",
        }
    }
    pub const fn is_bulk_buffer(self) -> bool {
        matches!(self, Self::BufferU8 | Self::SliceF32 | Self::SliceF64 | Self::SliceI32 | Self::SliceU32 | Self::SliceI64 | Self::SliceU64)
    }
    pub const fn elem_type(self) -> Option<Self> {
        match self {
            Self::BufferU8 => Some(Self::U8), Self::SliceF32 => Some(Self::F32), Self::SliceF64 => Some(Self::F64),
            Self::SliceI32 => Some(Self::I32), Self::SliceU32 => Some(Self::U32), Self::SliceI64 => Some(Self::I64),
            Self::SliceU64 => Some(Self::U64), _ => None,
        }
    }
    pub const fn default_literal(self) -> &'static str {
        match self {
            Self::U8 => "0u8", Self::I32 => "0i32", Self::U32 => "0u32", Self::I64 => "0i64",
            Self::U64 => "0u64", Self::F32 => "0.0f32", Self::F64 => "0.0", Self::Bool => "false",
            Self::Void => "", Self::BufferU8 => "Buffer::<u8>::with_capacity(0u32)",
            Self::SliceF32 => "Slice::<f32>::new(0u32)", Self::SliceF64 => "Slice::<f64>::new(0u32)",
            Self::SliceI32 => "Slice::<i32>::new(0u32)", Self::SliceU32 => "Slice::<u32>::new(0u32)",
            Self::SliceI64 => "Slice::<i64>::new(0u32)", Self::SliceU64 => "Slice::<u64>::new(0u32)",
        }
    }
    pub const fn one_literal(self) -> &'static str {
        match self {
            Self::U8 => "1u8", Self::I32 => "1i32", Self::U32 => "1u32", Self::I64 => "1i64",
            Self::U64 => "1u64", Self::F32 => "1.0f32", Self::F64 => "1.0", _ => "1u32",
        }
    }
    pub const fn is_int(self) -> bool { matches!(self, Self::U8 | Self::I32 | Self::U32 | Self::I64 | Self::U64) }
    pub const fn is_float(self) -> bool { matches!(self, Self::F32 | Self::F64) }
    pub const fn is_numeric(self) -> bool { self.is_int() || self.is_float() }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedParam { pub name: String, pub vuro_name: String, pub ts_type: String, pub vuro_type: Option<VuroKernelType> }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkipReason { pub code: String, pub message: String, pub line: u32, pub column: u32 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AdaptDisposition { AdaptedKernel, AdaptedStub, SkipDynamicJs, KeepInJs }

impl AdaptDisposition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AdaptedKernel => "ADAPTED_KERNEL", Self::AdaptedStub => "ADAPTED_STUB",
            Self::SkipDynamicJs => "SKIP_DYNAMIC_JS", Self::KeepInJs => "KEEP_IN_JS",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdaptedFunctionReport {
    pub name: String, pub line: u32, pub column: u32, pub is_exported: bool,
    pub params: Vec<ExtractedParam>, pub ts_return_type: String, pub vuro_return_type: Option<VuroKernelType>,
    pub has_loop: bool, pub has_bulk_buffer: bool, pub body_lowered: bool,
    pub disposition: AdaptDisposition, pub skip_reasons: Vec<SkipReason>, pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdaptOptions {
    pub module_name: String,
    pub include_unexported: bool,
    pub target_functions: Option<Vec<String>>,
    pub respect_profile: bool,
    pub compile_napi_to: Option<String>,
    pub source_file_for_harness: Option<String>,
}

impl Default for AdaptOptions {
    fn default() -> Self {
        Self {
            module_name: "adapt::hot_kernels".into(), include_unexported: false,
            target_functions: None, respect_profile: true,
            compile_napi_to: None, source_file_for_harness: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdaptReport {
    pub source_file: String, pub module_name: String, pub parser: String,
    pub functions: Vec<AdaptedFunctionReport>,
    pub adapted_count: usize, pub lowered_kernel_count: usize, pub stub_count: usize,
    pub skipped_dynamic_count: usize, pub kept_in_js_count: usize,
    pub vuro_source: String, pub napi_dts: String, pub diff_harness_mjs: String,
    pub verified_vuro_v15: bool, pub elided_bounds_checks: usize, pub runtime_bounds_checks: usize,
    pub napi_addon_path: Option<String>, pub napi_addon_bytes: Option<u64>,
    pub napi_compile_ms: Option<f64>, pub zero_node_gyp: bool,
}

struct LineIndex { starts: Vec<u32> }
impl LineIndex {
    fn new(src: &str) -> Self {
        let mut starts = vec![0u32];
        for (idx, b) in src.bytes().enumerate() { if b == b'\n' { starts.push((idx + 1) as u32); } }
        Self { starts }
    }
    fn line_col(&self, offset: u32) -> (u32, u32) {
        let li = match self.starts.binary_search(&offset) { Ok(i) => i, Err(i) => i.saturating_sub(1) };
        ((li + 1) as u32, offset.saturating_sub(self.starts[li]) + 1)
    }
}

fn source_type_for_path(path: &Path) -> SourceType {
    match path.extension().and_then(|e| e.to_str()) {
        Some("tsx") => SourceType::tsx(), Some("jsx") => SourceType::jsx(),
        Some("js") | Some("mjs") | Some("cjs") => SourceType::mjs(), _ => SourceType::ts(),
    }
}

// ---------------------------------------------------------------------------
// Public Workload & Callsite Payload Inspection (for Module 1: v8_profiler.rs)
// ---------------------------------------------------------------------------

pub fn inspect_source_workloads(src: &str, path: &Path) -> BTreeMap<String, WorkloadKind> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, src, source_type_for_path(path)).parse();
    let mut out = BTreeMap::new();
    if ret.fatal_error { return out; }
    let lines = LineIndex::new(src);
    for stmt in &ret.program.body {
        for fn_view in collect_stmt_functions(stmt) {
            let sig = analyze_function_ast(&fn_view, src, &lines);
            let dom_or_dyn = sig.dynamic_reasons.iter().any(|r| matches!(
                r.code.as_str(), "DOM_CLOSURE_CAPTURE" | "DYNAMIC_EVAL" | "DYNAMIC_PROXY" | "PROTOTYPE_MUTATION" | "DYNAMIC_HEAP_OBJECT"
            ));
            let wk = if dom_or_dyn { WorkloadKind::DomOrObjectHeavy }
                else if sig.has_loop && (sig.has_bulk_buffer || sig.has_indexed_read) && sig.dynamic_reasons.is_empty() { WorkloadKind::PureNumericOrBufferLoop }
                else if !sig.has_loop && !sig.has_bulk_buffer && !sig.has_indexed_read { WorkloadKind::ScalarOrTiny }
                else if !sig.dynamic_reasons.is_empty() { WorkloadKind::DomOrObjectHeavy }
                else { WorkloadKind::Unknown };
            out.insert(sig.name, wk);
        }
    }
    out
}

pub fn infer_script_callsite_payloads(src: &str, path: &Path) -> BTreeMap<String, usize> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, src, source_type_for_path(path)).parse();
    let mut out = BTreeMap::new();
    if ret.fatal_error { return out; }
    let mut var_bytes = HashMap::new();
    collect_payload_stmts(&ret.program.body, &mut var_bytes, &mut out);
    out
}

fn collect_payload_stmts(stmts: &[Statement<'_>], vars: &mut HashMap<String, usize>, calls: &mut BTreeMap<String, usize>) {
    for stmt in stmts {
        match stmt {
            Statement::VariableDeclaration(vd) => for d in &vd.declarations {
                if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
                    if let Some(sz) = eval_alloc_bytes(init, vars) { vars.insert(id.name.to_string(), sz); }
                    scan_expr_calls(init, vars, calls);
                }
            },
            Statement::ExpressionStatement(es) => scan_expr_calls(&es.expression, vars, calls),
            Statement::BlockStatement(b) => collect_payload_stmts(&b.body, vars, calls),
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(vd)) = &f.init {
                    for d in &vd.declarations {
                        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) {
                            if let Some(sz) = eval_alloc_bytes(init, vars) { vars.insert(id.name.to_string(), sz); }
                            scan_expr_calls(init, vars, calls);
                        }
                    }
                }
                collect_payload_stmts(std::slice::from_ref(&f.body), vars, calls);
            }
            Statement::WhileStatement(w) => collect_payload_stmts(std::slice::from_ref(&w.body), vars, calls),
            Statement::IfStatement(i) => {
                collect_payload_stmts(std::slice::from_ref(&i.consequent), vars, calls);
                if let Some(alt) = &i.alternate { collect_payload_stmts(std::slice::from_ref(alt), vars, calls); }
            }
            Statement::FunctionDeclaration(fd) => if let Some(b) = &fd.body { collect_payload_stmts(&b.statements, vars, calls); },
            Statement::ExportDeclaration(ex) => if let Declaration::FunctionDeclaration(fd) = &ex.declaration {
                if let Some(b) = &fd.body { collect_payload_stmts(&b.statements, vars, calls); }
            },
            _ => {}
        }
    }
}

fn eval_alloc_bytes(expr: &Expression<'_>, vars: &HashMap<String, usize>) -> Option<usize> {
    match expr {
        Expression::Identifier(id) => vars.get(id.name.as_str()).copied(),
        Expression::NewExpression(ne) => {
            let Expression::Identifier(id) = &ne.callee else { return None };
            let stride = match id.name.as_str() {
                "Uint8Array" | "Int8Array" | "Uint8ClampedArray" => 1usize,
                "Uint16Array" | "Int16Array" => 2,
                "Float32Array" | "Int32Array" | "Uint32Array" => 4,
                "Float64Array" | "BigInt64Array" | "BigUint64Array" => 8,
                _ => return None,
            };
            eval_const_usize(ne.arguments.first()?.as_expression()?).map(|n| n.saturating_mul(stride))
        }
        Expression::CallExpression(ce) => {
            if let Some(MemberExpression::StaticMemberExpression(sm)) = ce.callee.as_member_expression() {
                if matches!(&sm.object, Expression::Identifier(id) if id.name == "Buffer")
                    && matches!(sm.property.name.as_str(), "alloc" | "allocUnsafe")
                {
                    return eval_const_usize(ce.arguments.first()?.as_expression()?);
                }
            }
            None
        }
        Expression::ParenthesizedExpression(p) => eval_alloc_bytes(&p.expression, vars),
        _ => None,
    }
}

fn eval_const_usize(expr: &Expression<'_>) -> Option<usize> {
    match expr {
        Expression::NumericLiteral(n) if n.value >= 0.0 => Some(n.value as usize),
        Expression::BinaryExpression(b) => {
            let (l, r) = (eval_const_usize(&b.left)?, eval_const_usize(&b.right)?);
            match b.operator {
                BinaryOperator::Multiplication => Some(l.saturating_mul(r)),
                BinaryOperator::Addition => Some(l.saturating_add(r)),
                BinaryOperator::Subtraction => Some(l.saturating_sub(r)),
                BinaryOperator::ShiftLeft => l.checked_shl(r as u32),
                _ => None,
            }
        }
        Expression::ParenthesizedExpression(p) => eval_const_usize(&p.expression),
        _ => None,
    }
}

fn scan_expr_calls(expr: &Expression<'_>, vars: &HashMap<String, usize>, calls: &mut BTreeMap<String, usize>) {
    match expr {
        Expression::CallExpression(ce) => {
            let cname = match &ce.callee {
                Expression::Identifier(id) => Some(id.name.to_string()),
                _ => ce.callee.as_member_expression().and_then(|m| match m {
                    MemberExpression::StaticMemberExpression(sm) => Some(sm.property.name.to_string()),
                    _ => None,
                }),
            };
            if let Some(fnm) = cname {
                for arg in &ce.arguments {
                    if let Some(ae) = arg.as_expression() {
                        if let Some(sz) = eval_alloc_bytes(ae, vars) {
                            calls.entry(fnm.clone()).and_modify(|p| *p = (*p).max(sz)).or_insert(sz);
                        }
                        scan_expr_calls(ae, vars, calls);
                    }
                }
            }
            scan_expr_calls(&ce.callee, vars, calls);
        }
        Expression::BinaryExpression(b) => { scan_expr_calls(&b.left, vars, calls); scan_expr_calls(&b.right, vars, calls); }
        Expression::AssignmentExpression(a) => scan_expr_calls(&a.right, vars, calls),
        Expression::ParenthesizedExpression(p) => scan_expr_calls(&p.expression, vars, calls),
        Expression::SequenceExpression(s) => for e in &s.expressions { scan_expr_calls(e, vars, calls); },
        Expression::ConditionalExpression(c) => {
            scan_expr_calls(&c.test, vars, calls); scan_expr_calls(&c.consequent, vars, calls); scan_expr_calls(&c.alternate, vars, calls);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Main Public TypeScript Adaptation Pipeline (`oxc_parser` -> Vuro v1.5)
// ---------------------------------------------------------------------------

pub fn adapt_typescript_source(
    ts_source: &str,
    file_path: &Path,
    profile: Option<&ProfileReport>,
    opts: &AdaptOptions,
) -> Result<AdaptReport, String> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, ts_source, source_type_for_path(file_path)).parse();
    if ret.fatal_error || !ret.diagnostics.is_empty() {
        let errs: Vec<String> = ret.diagnostics.iter().map(|e| e.to_string()).collect();
        return Err(format!("oxc_parser failed on {}: {}", file_path.display(), errs.join("; ")));
    }

    let lines = LineIndex::new(ts_source);
    let profile_map: HashMap<&str, FfiRecommendation> = profile
        .map(|p| p.hotspots.iter().map(|h| (h.function_name.as_str(), h.recommendation)).collect())
        .unwrap_or_default();
    let target_set: Option<HashSet<&str>> = opts.target_functions.as_ref().map(|xs| xs.iter().map(|s| s.as_str()).collect());

    let mut fn_views = Vec::new();
    for stmt in &ret.program.body {
        for view in collect_stmt_functions(stmt) {
            if !view.is_exported && !opts.include_unexported { continue; }
            if target_set.as_ref().is_some_and(|ts| !ts.contains(view.name.as_str())) { continue; }
            fn_views.push(view);
        }
    }

    let (mut fn_reports, mut emitted_vuro_fns, mut harness_kernels) = (Vec::new(), Vec::new(), Vec::new());

    for view in &fn_views {
        let mut analysis = analyze_function_ast(view, ts_source, &lines);

        // 1. Dynamic JS or unsupported type signature -> honest SKIP_DYNAMIC_JS (zero fake stubs!)
        if !analysis.dynamic_reasons.is_empty() {
            fn_reports.push(analysis.into_report(false, AdaptDisposition::SkipDynamicJs,
                vec!["Rejected honestly via oxc_parser AST inspection: zero fake comment stubs emitted.".into()]));
            continue;
        }

        // 2. Respect V8 --cpu-prof verdict: both explicit KEEP_IN_JS and 0%-sampled cold helpers stay in JS!
        if opts.respect_profile {
            if let Some(prof) = profile {
                match profile_map.get(analysis.name.as_str()).copied() {
                    Some(FfiRecommendation::KeepInJs) => {
                        let rat = prof.hotspots.iter().find(|h| h.function_name == analysis.name)
                            .map(|h| h.rationale.clone()).unwrap_or_else(|| "V8 --cpu-prof marked function KEEP_IN_JS.".into());
                        fn_reports.push(analysis.into_report(false, AdaptDisposition::KeepInJs, vec![rat]));
                        continue;
                    }
                    None => {
                        fn_reports.push(analysis.into_report(false, AdaptDisposition::KeepInJs,
                            vec!["0.00% sampled self-CPU in V8 --cpu-prof (cold or V8-inlined helper below 5.0% threshold); keep in JS.".into()]));
                        continue;
                    }
                    Some(FfiRecommendation::RecommendVuroKernel | FfiRecommendation::BorderlineMeasure) => {}
                }
            }
        }

        // 3. Refine TS `number` params/return from AST semantics & lower body to compiling Vuro v1.5
        refine_numeric_signature(&mut analysis);
        let ret_ty = analysis.vuro_return_type.unwrap_or(VuroKernelType::F64);
        let (vuro_fn_code, disposition, body_lowered, notes) = match try_lower_fn_body(view, &analysis, ret_ty) {
            Ok(body_src) => {
                let candidate = format_vuro_fn(&analysis.name, &analysis.params, ret_ty, &body_src);
                match compile_to_c11(&format!("module check::single;\n{candidate}\n")) {
                    Ok(c11) => (candidate, AdaptDisposition::AdaptedKernel, true, vec![format!(
                        "AST body lowered cleanly to Vuro v1.5 @export(napi) (elided_bounds={}, runtime_bounds={}).",
                        c11.c11.stats.elided_bounds_checks, c11.c11.stats.runtime_bounds_checks
                    )]),
                    Err(err) => (format_vuro_stub(&analysis.name, &analysis.params, ret_ty, &err),
                        AdaptDisposition::AdaptedStub, false, vec![format!("Compiling @export(napi) stub ({err}).")]),
                }
            }
            Err(reason) => (format_vuro_stub(&analysis.name, &analysis.params, ret_ty, &reason),
                AdaptDisposition::AdaptedStub, false, vec![format!("Compiling @export(napi) stub ({reason}).")]),
        };

        emitted_vuro_fns.push(vuro_fn_code);
        analysis.vuro_return_type = Some(ret_ty);
        let rep = analysis.into_report(body_lowered, disposition, notes);
        harness_kernels.push(rep.clone());
        fn_reports.push(rep);
    }

    let mut vuro_source = format!(
        "// Generated by vuro-adapt (Ring-1 oxc_parser AST extractor)\n// Source: {}\nmodule {};\n\n",
        file_path.display(), opts.module_name
    );
    for fcode in &emitted_vuro_fns { vuro_source.push_str(fcode); vuro_source.push('\n'); }

    let (mut verified_vuro_v15, mut elided_bounds_checks, mut runtime_bounds_checks) = (false, 0, 0);
    let (mut napi_dts, mut napi_addon_path, mut napi_addon_bytes, mut napi_compile_ms, mut zero_node_gyp) =
        (String::new(), None, None, None, false);

    if !emitted_vuro_fns.is_empty() {
        let c11_out = compile_to_c11(&vuro_source).map_err(|e| format!("generated Vuro v1.5 failed verification: {e}"))?;
        verified_vuro_v15 = true;
        elided_bounds_checks = c11_out.c11.stats.elided_bounds_checks;
        runtime_bounds_checks = c11_out.c11.stats.runtime_bounds_checks;
        napi_dts = emit_napi_dts(&c11_out.module);
        if let Some(out_node_str) = &opts.compile_napi_to {
            let (rec, _): (NativeBuildReceipt, _) = compile_napi_addon(&c11_out.module, Some(&c11_out.report), Path::new(out_node_str), C11BuildProfile::ReleaseO3)?;
            napi_addon_path = Some(rec.output_path);
            napi_addon_bytes = Some(rec.artifact_bytes);
            napi_compile_ms = Some((rec.elapsed_ms * 1000.0).round() / 1000.0);
            zero_node_gyp = rec.zero_node_gyp;
        }
    }

    let h_src = opts.source_file_for_harness.clone().unwrap_or_else(|| file_path.display().to_string());
    let h_addon = opts.compile_napi_to.clone().unwrap_or_else(|| "./hot_kernels.node".into());
    let diff_harness_mjs = generate_diff_harness_mjs(&h_src, &h_addon, &harness_kernels);

    let lowered_kernel_count = fn_reports.iter().filter(|f| f.disposition == AdaptDisposition::AdaptedKernel).count();
    let stub_count = fn_reports.iter().filter(|f| f.disposition == AdaptDisposition::AdaptedStub).count();
    let skipped_dynamic_count = fn_reports.iter().filter(|f| f.disposition == AdaptDisposition::SkipDynamicJs).count();
    let kept_in_js_count = fn_reports.iter().filter(|f| f.disposition == AdaptDisposition::KeepInJs).count();

    Ok(AdaptReport {
        source_file: file_path.display().to_string(), module_name: opts.module_name.clone(),
        parser: "oxc_parser 0.162 (MIT)".into(), functions: fn_reports,
        adapted_count: lowered_kernel_count + stub_count, lowered_kernel_count, stub_count,
        skipped_dynamic_count, kept_in_js_count, vuro_source, napi_dts, diff_harness_mjs,
        verified_vuro_v15, elided_bounds_checks, runtime_bounds_checks,
        napi_addon_path, napi_addon_bytes, napi_compile_ms, zero_node_gyp,
    })
}

// ---------------------------------------------------------------------------
// AST Collection & Dynamic-JS Purity Analyzer (Real `oxc_ast`)
// ---------------------------------------------------------------------------

enum BodyKind<'a> { Block(&'a FunctionBody<'a>), Expr(&'a Expression<'a>) }

struct FnView<'a> {
    name: String, span: Span, is_exported: bool, is_async: bool, is_generator: bool,
    params: &'a FormalParameters<'a>, return_type: Option<&'a TSType<'a>>, body: Option<BodyKind<'a>>,
}

fn collect_stmt_functions<'a>(stmt: &'a Statement<'a>) -> Vec<FnView<'a>> {
    let mut out = Vec::new();
    match stmt {
        Statement::ExportDeclaration(ex) => collect_decl_functions(&ex.declaration, true, &mut out),
        Statement::FunctionDeclaration(fd) => if let Some(id) = &fd.id {
            out.push(FnView {
                name: id.name.to_string(), span: fd.span, is_exported: false, is_async: fd.r#async,
                is_generator: fd.generator, params: &fd.params,
                return_type: fd.return_type.as_ref().map(|r| &r.type_annotation),
                body: fd.body.as_deref().map(BodyKind::Block),
            });
        },
        Statement::VariableDeclaration(vd) => collect_var_decl_functions(vd, false, &mut out),
        _ => {}
    }
    out
}

fn collect_decl_functions<'a>(decl: &'a Declaration<'a>, is_exported: bool, out: &mut Vec<FnView<'a>>) {
    match decl {
        Declaration::FunctionDeclaration(fd) => if let Some(id) = &fd.id {
            out.push(FnView {
                name: id.name.to_string(), span: fd.span, is_exported, is_async: fd.r#async,
                is_generator: fd.generator, params: &fd.params,
                return_type: fd.return_type.as_ref().map(|r| &r.type_annotation),
                body: fd.body.as_deref().map(BodyKind::Block),
            });
        },
        Declaration::VariableDeclaration(vd) => collect_var_decl_functions(vd, is_exported, out),
        _ => {}
    }
}

fn collect_var_decl_functions<'a>(vd: &'a oxc_ast::ast::VariableDeclaration<'a>, is_exported: bool, out: &mut Vec<FnView<'a>>) {
    for d in &vd.declarations {
        let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else { continue };
        match init {
            Expression::ArrowFunctionExpression(af) => {
                let body = match &af.body { ArrowFunctionBody::FunctionBody(fb) => Some(BodyKind::Block(fb)), o => o.as_expression().map(BodyKind::Expr) };
                out.push(FnView {
                    name: id.name.to_string(), span: af.span, is_exported, is_async: af.r#async,
                    is_generator: false, params: &af.params, return_type: af.return_type.as_ref().map(|r| &r.type_annotation), body,
                });
            }
            Expression::FunctionExpression(fe) => out.push(FnView {
                name: id.name.to_string(), span: fe.span, is_exported, is_async: fe.r#async,
                is_generator: fe.generator, params: &fe.params, return_type: fe.return_type.as_ref().map(|r| &r.type_annotation),
                body: fe.body.as_deref().map(BodyKind::Block),
            }),
            _ => {}
        }
    }
}

struct FnAnalysis {
    name: String, line: u32, column: u32, is_exported: bool,
    params: Vec<ExtractedParam>, ts_return_type: String, vuro_return_type: Option<VuroKernelType>,
    has_loop: bool, has_bulk_buffer: bool, has_indexed_read: bool,
    uses_u32_bitwise: bool, uses_i32_bitwise: bool, uses_float_literal: bool, uses_int_counter: bool,
    dynamic_reasons: Vec<SkipReason>,
}

impl FnAnalysis {
    fn into_report(self, body_lowered: bool, disposition: AdaptDisposition, notes: Vec<String>) -> AdaptedFunctionReport {
        AdaptedFunctionReport {
            name: self.name, line: self.line, column: self.column, is_exported: self.is_exported,
            params: self.params, ts_return_type: self.ts_return_type, vuro_return_type: self.vuro_return_type,
            has_loop: self.has_loop, has_bulk_buffer: self.has_bulk_buffer, body_lowered, disposition,
            skip_reasons: self.dynamic_reasons, notes,
        }
    }
}

fn analyze_function_ast(view: &FnView<'_>, src: &str, lines: &LineIndex) -> FnAnalysis {
    let (line, column) = lines.line_col(view.span.start);
    let mut a = FnAnalysis {
        name: view.name.clone(), line, column, is_exported: view.is_exported,
        params: Vec::new(), ts_return_type: String::new(), vuro_return_type: None,
        has_loop: false, has_bulk_buffer: false, has_indexed_read: false,
        uses_u32_bitwise: false, uses_i32_bitwise: false, uses_float_literal: false, uses_int_counter: false,
        dynamic_reasons: Vec::new(),
    };

    if view.is_async { push_skip(&mut a.dynamic_reasons, "DYNAMIC_ASYNC", "async functions cannot be lowered to synchronous pure N-API kernels", view.span, lines); }
    if view.is_generator { push_skip(&mut a.dynamic_reasons, "DYNAMIC_GENERATOR", "generator functions are not pure numeric kernels", view.span, lines); }
    if view.params.rest.is_some() { push_skip(&mut a.dynamic_reasons, "DYNAMIC_REST_PARAMS", "variadic rest parameters (...args) are unsupported", view.span, lines); }

    let mut scope = HashSet::new();
    for p in &view.params.items {
        let pname = match &p.pattern {
            BindingPattern::BindingIdentifier(id) => id.name.to_string(),
            _ => { push_skip(&mut a.dynamic_reasons, "DYNAMIC_DESTRUCTURING", "destructured parameter unsupported", p.span, lines); "_".into() }
        };
        scope.insert(pname.clone());
        let (ts_ty, vuro_ty, err) = match &p.type_annotation {
            Some(ta) => map_ts_type(&ta.type_annotation, src, lines),
            None => {
                let (l, c) = lines.line_col(p.span.start);
                ("implicit any".into(), None, Some(SkipReason { code: "MISSING_TYPE_ANNOTATION".into(), message: format!("parameter `{pname}` lacks an explicit TypeScript type annotation"), line: l, column: c }))
            }
        };
        if let Some(e) = err { a.dynamic_reasons.push(e); }
        if vuro_ty.is_some_and(VuroKernelType::is_bulk_buffer) { a.has_bulk_buffer = true; }
        a.params.push(ExtractedParam { vuro_name: sanitize_vuro_ident(&pname), name: pname, ts_type: ts_ty, vuro_type: vuro_ty });
    }

    let (ret_ts, ret_vuro, ret_err) = match view.return_type {
        Some(rt) => map_ts_type(rt, src, lines),
        None => ("inferred".into(), None, Some(SkipReason { code: "MISSING_RETURN_TYPE".into(), message: format!("function `{}` lacks an explicit return type annotation", view.name), line, column })),
    };
    a.ts_return_type = ret_ts; a.vuro_return_type = ret_vuro;
    if let Some(e) = ret_err { a.dynamic_reasons.push(e); }

    if let Some(body) = &view.body {
        match body {
            BodyKind::Block(fb) => for st in &fb.statements { scan_stmt_purity(st, &mut a, &mut scope, false, lines); },
            BodyKind::Expr(e) => scan_expr_purity(e, &mut a, &scope, false, lines),
        }
    }
    a
}

fn map_ts_type(ty: &TSType<'_>, src: &str, lines: &LineIndex) -> (String, Option<VuroKernelType>, Option<SkipReason>) {
    let span = ty.span();
    let raw = src.get(span.start as usize..span.end as usize).unwrap_or("unknown").trim().to_string();
    let (line, column) = lines.line_col(span.start);
    let err = |code: &str, msg: String| Some(SkipReason { code: code.into(), message: msg, line, column });
    match ty {
        TSType::TSNumberKeyword(_) => ("number".into(), Some(VuroKernelType::F64), None),
        TSType::TSBigIntKeyword(_) => ("bigint".into(), Some(VuroKernelType::I64), None),
        TSType::TSBooleanKeyword(_) => ("boolean".into(), Some(VuroKernelType::Bool), None),
        TSType::TSVoidKeyword(_) => ("void".into(), Some(VuroKernelType::Void), None),
        TSType::TSAnyKeyword(_) => ("any".into(), None, err("UNTYPED_ANY", "TypeScript `any` is dynamic and rejected (`SKIP_DYNAMIC_JS`)".into())),
        TSType::TSUnknownKeyword(_) => ("unknown".into(), None, err("UNTYPED_UNKNOWN", "TypeScript `unknown` is dynamic and rejected (`SKIP_DYNAMIC_JS`)".into())),
        TSType::TSObjectKeyword(_) => ("object".into(), None, err("DYNAMIC_OBJECT_TYPE", "TypeScript `object` requires dynamic V8 heap inspection".into())),
        TSType::TSTypeReference(tr) => {
            let tname: String = match &tr.type_name { TSTypeName::IdentifierReference(id) => id.name.to_string(), _ => raw.clone() };
            match tname.as_str() {
                "Buffer" | "Uint8Array" => (tname, Some(VuroKernelType::BufferU8), None),
                "Float32Array" => ("Float32Array".into(), Some(VuroKernelType::SliceF32), None),
                "Float64Array" => ("Float64Array".into(), Some(VuroKernelType::SliceF64), None),
                "Int32Array" => ("Int32Array".into(), Some(VuroKernelType::SliceI32), None),
                "Uint32Array" => ("Uint32Array".into(), Some(VuroKernelType::SliceU32), None),
                "BigInt64Array" => ("BigInt64Array".into(), Some(VuroKernelType::SliceI64), None),
                "BigUint64Array" => ("BigUint64Array".into(), Some(VuroKernelType::SliceU64), None),
                other if DOM_GLOBALS.contains(&other) || other.ends_with("Element") => (raw, None, err("DOM_CLOSURE_CAPTURE", format!("DOM type `{other}` belongs in JS"))),
                other => (raw, None, err("UNSUPPORTED_TYPE", format!("type `{other}` is not a zero-copy numeric/Buffer/TypedArray kernel type"))),
            }
        }
        _ => (raw.clone(), None, err("UNSUPPORTED_TYPE", format!("type `{raw}` is outside the pure typed N-API kernel subset"))),
    }
}

fn scan_stmt_purity(stmt: &Statement<'_>, a: &mut FnAnalysis, scope: &mut HashSet<String>, in_cl: bool, lines: &LineIndex) {
    match stmt {
        Statement::VariableDeclaration(vd) => for d in &vd.declarations {
            if let Some(ta) = &d.type_annotation {
                if matches!(ta.type_annotation, TSType::TSAnyKeyword(_) | TSType::TSUnknownKeyword(_)) {
                    push_skip(&mut a.dynamic_reasons, "UNTYPED_ANY", "local variable annotated as `any`/`unknown`", ta.span, lines);
                }
            }
            match &d.id {
                BindingPattern::BindingIdentifier(id) => { scope.insert(id.name.to_string()); }
                _ => push_skip(&mut a.dynamic_reasons, "DYNAMIC_DESTRUCTURING", "destructuring declaration unsupported", d.span, lines),
            }
            if let Some(init) = &d.init { scan_expr_purity(init, a, scope, in_cl, lines); }
        },
        Statement::ExpressionStatement(es) => scan_expr_purity(&es.expression, a, scope, in_cl, lines),
        Statement::ReturnStatement(rs) => if let Some(arg) = &rs.argument { scan_expr_purity(arg, a, scope, in_cl, lines); },
        Statement::BlockStatement(b) => for s in &b.body { scan_stmt_purity(s, a, scope, in_cl, lines); },
        Statement::IfStatement(i) => {
            scan_expr_purity(&i.test, a, scope, in_cl, lines); scan_stmt_purity(&i.consequent, a, scope, in_cl, lines);
            if let Some(alt) = &i.alternate { scan_stmt_purity(alt, a, scope, in_cl, lines); }
        }
        Statement::ForStatement(f) => {
            a.has_loop = true;
            if let Some(init) = &f.init {
                match init {
                    ForStatementInit::VariableDeclaration(vd) => for d in &vd.declarations {
                        if let BindingPattern::BindingIdentifier(id) = &d.id { scope.insert(id.name.to_string()); }
                        if let Some(e) = &d.init { scan_expr_purity(e, a, scope, in_cl, lines); }
                    },
                    o => if let Some(e) = o.as_expression() { scan_expr_purity(e, a, scope, in_cl, lines); },
                }
            }
            if let Some(t) = &f.test { scan_expr_purity(t, a, scope, in_cl, lines); }
            if let Some(u) = &f.update { scan_expr_purity(u, a, scope, in_cl, lines); }
            scan_stmt_purity(&f.body, a, scope, in_cl, lines);
        }
        Statement::WhileStatement(w) => { a.has_loop = true; scan_expr_purity(&w.test, a, scope, in_cl, lines); scan_stmt_purity(&w.body, a, scope, in_cl, lines); }
        Statement::DoWhileStatement(dw) => { a.has_loop = true; scan_expr_purity(&dw.test, a, scope, in_cl, lines); scan_stmt_purity(&dw.body, a, scope, in_cl, lines); }
        Statement::ForInStatement(fi) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_FOR_IN", "`for..in` enumerates prototype properties dynamically", fi.span, lines),
        Statement::ForOfStatement(fo) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_FOR_OF", "`for..of` uses dynamic iterator protocol", fo.span, lines),
        Statement::WithStatement(w) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_WITH", "`with` mutates lexical scope dynamically", w.span, lines),
        Statement::TryStatement(t) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_EXCEPTIONS", "`try/catch` dynamic JS exceptions belong in JS", t.span, lines),
        Statement::ThrowStatement(t) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_EXCEPTIONS", "`throw` dynamic JS exception belongs in JS", t.span, lines),
        Statement::SwitchStatement(sw) => {
            scan_expr_purity(&sw.discriminant, a, scope, in_cl, lines);
            for case in &sw.cases {
                if let Some(t) = &case.test { scan_expr_purity(t, a, scope, in_cl, lines); }
                for cs in &case.consequent { scan_stmt_purity(cs, a, scope, in_cl, lines); }
            }
        }
        Statement::EmptyStatement(_) | Statement::BreakStatement(_) | Statement::ContinueStatement(_) => {}
        other => push_skip(&mut a.dynamic_reasons, "DYNAMIC_CONTROL", "dynamic JS statement outside pure kernel subset", other.span(), lines),
    }
}

fn scan_expr_purity(expr: &Expression<'_>, a: &mut FnAnalysis, scope: &HashSet<String>, in_cl: bool, lines: &LineIndex) {
    match expr {
        Expression::Identifier(id) => match id.name.as_str() {
            "eval" => push_skip(&mut a.dynamic_reasons, "DYNAMIC_EVAL", "`eval` executes arbitrary dynamic JS", id.span, lines),
            n @ ("Proxy" | "Reflect") => push_skip(&mut a.dynamic_reasons, "DYNAMIC_PROXY", format!("`{n}` meta-programming is dynamic JS"), id.span, lines),
            "arguments" => push_skip(&mut a.dynamic_reasons, "DYNAMIC_ARGUMENTS", "dynamic `arguments` object is unsupported", id.span, lines),
            "__proto__" => push_skip(&mut a.dynamic_reasons, "PROTOTYPE_MUTATION", "accesses `__proto__` prototype chain", id.span, lines),
            n if DOM_GLOBALS.contains(&n) => push_skip(&mut a.dynamic_reasons, "DOM_CLOSURE_CAPTURE", if in_cl { format!("closure captures DOM global `{n}`") } else { format!("references DOM global `{n}`") }, id.span, lines),
            n if in_cl && !scope.contains(n) && n != "Math" => push_skip(&mut a.dynamic_reasons, "DOM_CLOSURE_CAPTURE", format!("nested closure captures outer binding `{n}`"), id.span, lines),
            _ => {}
        },
        Expression::NumericLiteral(n) => if n.value.fract() != 0.0 { a.uses_float_literal = true; },
        Expression::BigIntLiteral(_) | Expression::BooleanLiteral(_) => {}
        Expression::StringLiteral(s) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_HEAP_OBJECT", "JS string allocation belongs in JS", s.span, lines),
        Expression::TemplateLiteral(t) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_HEAP_OBJECT", "template string allocation belongs in JS", t.span, lines),
        Expression::RegExpLiteral(r) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_REGEX", "RegExp literal belongs in V8 JS", r.span, lines),
        Expression::ObjectExpression(o) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_HEAP_OBJECT", "JS object literal belongs in V8 JS", o.span, lines),
        Expression::ArrayExpression(arr) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_HEAP_OBJECT", "JS Array allocation belongs in V8 JS", arr.span, lines),
        Expression::NewExpression(ne) => match &ne.callee {
            Expression::Identifier(id) if id.name == "Proxy" => push_skip(&mut a.dynamic_reasons, "DYNAMIC_PROXY", "`new Proxy(...)` meta-programming cannot be compiled to native Vuro", ne.span, lines),
            Expression::Identifier(id) if id.name == "Function" => push_skip(&mut a.dynamic_reasons, "DYNAMIC_EVAL", "`new Function(...)` dynamically compiles JS code", ne.span, lines),
            _ => push_skip(&mut a.dynamic_reasons, "DYNAMIC_HEAP_OBJECT", "dynamic `new` heap allocation belongs in JS", ne.span, lines),
        },
        Expression::CallExpression(ce) => {
            if matches!(&ce.callee, Expression::Identifier(id) if id.name == "eval") {
                push_skip(&mut a.dynamic_reasons, "DYNAMIC_EVAL", "direct `eval(...)` call rejected (`SKIP_DYNAMIC_JS`)", ce.span, lines);
            } else if let Some(MemberExpression::StaticMemberExpression(sm)) = ce.callee.as_member_expression() {
                let obj = match &sm.object { Expression::Identifier(id) => id.name.as_str(), _ => "" };
                let prop = sm.property.name.as_str();
                if obj == "Object" && matches!(prop, "setPrototypeOf" | "defineProperty" | "defineProperties" | "assign") {
                    push_skip(&mut a.dynamic_reasons, "PROTOTYPE_MUTATION", format!("`Object.{prop}(...)` mutates JS prototype/object dynamically"), ce.span, lines);
                } else if obj == "Reflect" {
                    push_skip(&mut a.dynamic_reasons, "DYNAMIC_PROXY", format!("`Reflect.{prop}(...)` dynamic reflection"), ce.span, lines);
                } else if obj == "Math" && prop == "imul" {
                    a.uses_u32_bitwise = true;
                } else if DOM_GLOBALS.contains(&obj) {
                    push_skip(&mut a.dynamic_reasons, "DOM_CLOSURE_CAPTURE", format!("DOM/host call `{obj}.{prop}(...)`"), ce.span, lines);
                }
            } else { scan_expr_purity(&ce.callee, a, scope, in_cl, lines); }
            for arg in &ce.arguments {
                match arg {
                    Argument::SpreadElement(sp) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_SPREAD", "spread call argument is dynamic JS", sp.span, lines),
                    o => if let Some(ae) = o.as_expression() { scan_expr_purity(ae, a, scope, in_cl, lines); },
                }
            }
        }
        Expression::StaticMemberExpression(sm) => {
            if matches!(sm.property.name.as_str(), "__proto__" | "prototype") {
                push_skip(&mut a.dynamic_reasons, "PROTOTYPE_MUTATION", format!("accesses `.{}` prototype chain", sm.property.name), sm.span, lines);
            }
            scan_expr_purity(&sm.object, a, scope, in_cl, lines);
        }
        Expression::ComputedMemberExpression(cm) => {
            a.has_indexed_read = true;
            scan_expr_purity(&cm.object, a, scope, in_cl, lines);
            scan_expr_purity(&cm.expression, a, scope, in_cl, lines);
        }
        Expression::BinaryExpression(b) => {
            match b.operator {
                BinaryOperator::ShiftRightZeroFill => a.uses_u32_bitwise = true,
                BinaryOperator::BitwiseOR if matches!(&b.right, Expression::NumericLiteral(n) if n.value == 0.0) => a.uses_i32_bitwise = true,
                BinaryOperator::BitwiseXOR | BinaryOperator::BitwiseAnd | BinaryOperator::BitwiseOR | BinaryOperator::ShiftLeft | BinaryOperator::ShiftRight => a.uses_u32_bitwise = true,
                BinaryOperator::In | BinaryOperator::Instanceof => push_skip(&mut a.dynamic_reasons, "PROTOTYPE_MUTATION", "dynamic `in`/`instanceof` prototype lookup", b.span, lines),
                _ => {}
            }
            scan_expr_purity(&b.left, a, scope, in_cl, lines); scan_expr_purity(&b.right, a, scope, in_cl, lines);
        }
        Expression::LogicalExpression(l) => { scan_expr_purity(&l.left, a, scope, in_cl, lines); scan_expr_purity(&l.right, a, scope, in_cl, lines); }
        Expression::UnaryExpression(u) => {
            if matches!(u.operator, UnaryOperator::Delete | UnaryOperator::Typeof) {
                push_skip(&mut a.dynamic_reasons, "PROTOTYPE_MUTATION", "dynamic `delete`/`typeof` belongs in JS", u.span, lines);
            }
            scan_expr_purity(&u.argument, a, scope, in_cl, lines);
        }
        Expression::UpdateExpression(u) => {
            a.uses_int_counter = true;
            if let Some(m) = u.argument.as_member_expression() { scan_member_purity(m, a, scope, in_cl, lines); }
        }
        Expression::AssignmentExpression(ae) => {
            if let Some(m) = ae.left.as_member_expression() { scan_member_purity(m, a, scope, in_cl, lines); }
            if matches!(ae.operator, AssignmentOperator::BitwiseXOR | AssignmentOperator::BitwiseAnd | AssignmentOperator::BitwiseOR | AssignmentOperator::ShiftLeft | AssignmentOperator::ShiftRight | AssignmentOperator::ShiftRightZeroFill) {
                a.uses_u32_bitwise = true;
            }
            scan_expr_purity(&ae.right, a, scope, in_cl, lines);
        }
        Expression::ConditionalExpression(c) => {
            scan_expr_purity(&c.test, a, scope, in_cl, lines); scan_expr_purity(&c.consequent, a, scope, in_cl, lines); scan_expr_purity(&c.alternate, a, scope, in_cl, lines);
        }
        Expression::ParenthesizedExpression(p) => scan_expr_purity(&p.expression, a, scope, in_cl, lines),
        Expression::ArrowFunctionExpression(af) => {
            let mut inner = HashSet::new();
            for p in &af.params.items { if let BindingPattern::BindingIdentifier(id) = &p.pattern { inner.insert(id.name.to_string()); } }
            match &af.body {
                ArrowFunctionBody::FunctionBody(fb) => for st in &fb.statements { scan_stmt_purity(st, a, &mut inner, true, lines); },
                o => if let Some(e) = o.as_expression() { scan_expr_purity(e, a, &inner, true, lines); },
            }
            if !a.dynamic_reasons.iter().any(|r| r.code == "DOM_CLOSURE_CAPTURE") {
                push_skip(&mut a.dynamic_reasons, "DOM_CLOSURE_CAPTURE", "nested JS closure captures runtime environment", af.span, lines);
            }
        }
        Expression::FunctionExpression(fe) => push_skip(&mut a.dynamic_reasons, "DOM_CLOSURE_CAPTURE", "nested function expression closure belongs in JS", fe.span, lines),
        Expression::ThisExpression(t) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_THIS", "dynamic `this` binding belongs in JS", t.span, lines),
        Expression::AwaitExpression(aw) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_ASYNC", "`await` asynchronous suspension belongs in JS", aw.span, lines),
        Expression::TSAsExpression(ts_as) => {
            if matches!(ts_as.type_annotation, TSType::TSAnyKeyword(_)) { push_skip(&mut a.dynamic_reasons, "UNTYPED_ANY", "`as any` type-erasure cast rejected", ts_as.span, lines); }
            scan_expr_purity(&ts_as.expression, a, scope, in_cl, lines);
        }
        Expression::SequenceExpression(seq) => for e in &seq.expressions { scan_expr_purity(e, a, scope, in_cl, lines); },
        _ => {}
    }
}

fn scan_member_purity(m: &MemberExpression<'_>, a: &mut FnAnalysis, scope: &HashSet<String>, in_cl: bool, lines: &LineIndex) {
    match m {
        MemberExpression::StaticMemberExpression(sm) => {
            if matches!(sm.property.name.as_str(), "__proto__" | "prototype") {
                push_skip(&mut a.dynamic_reasons, "PROTOTYPE_MUTATION", format!("mutates `.{}` prototype property", sm.property.name), sm.span, lines);
            }
            scan_expr_purity(&sm.object, a, scope, in_cl, lines);
        }
        MemberExpression::ComputedMemberExpression(cm) => { scan_expr_purity(&cm.object, a, scope, in_cl, lines); scan_expr_purity(&cm.expression, a, scope, in_cl, lines); }
        MemberExpression::PrivateFieldExpression(pf) => push_skip(&mut a.dynamic_reasons, "DYNAMIC_HEAP_OBJECT", "private JS class field belongs in JS", pf.span, lines),
    }
}

fn push_skip(out: &mut Vec<SkipReason>, code: &str, message: impl Into<String>, span: Span, lines: &LineIndex) {
    let (line, column) = lines.line_col(span.start);
    let msg = message.into();
    if !out.iter().any(|r| r.code == code && r.line == line && r.message == msg) {
        out.push(SkipReason { code: code.into(), message: msg, line, column });
    }
}

// ---------------------------------------------------------------------------
// Numeric Refinement & Real `oxc_ast` -> Vuro v1.5 Kernel Body Lowerer
// ---------------------------------------------------------------------------

fn refine_numeric_signature(a: &mut FnAnalysis) {
    let has_float = a.params.iter().any(|p| matches!(p.vuro_type, Some(VuroKernelType::SliceF32 | VuroKernelType::SliceF64)));
    let has_i32 = a.params.iter().any(|p| p.vuro_type == Some(VuroKernelType::SliceI32));
    let has_u8_u32 = a.params.iter().any(|p| matches!(p.vuro_type, Some(VuroKernelType::BufferU8 | VuroKernelType::SliceU32)));
    if a.uses_float_literal || has_float { return; }
    let refined = if a.uses_u32_bitwise || (has_u8_u32 && a.uses_int_counter) { Some(VuroKernelType::U32) }
        else if a.uses_i32_bitwise || has_i32 { Some(VuroKernelType::I32) } else { None };
    if let Some(nt) = refined {
        if a.vuro_return_type == Some(VuroKernelType::F64) { a.vuro_return_type = Some(nt); }
        for p in &mut a.params { if p.vuro_type == Some(VuroKernelType::F64) { p.vuro_type = Some(nt); } }
    }
}

struct LowerCtx { vars: HashMap<String, VuroKernelType>, ret_ty: VuroKernelType, out: String, indent: usize }

impl LowerCtx {
    fn line(&mut self, s: &str) {
        for _ in 0..self.indent { self.out.push_str("    "); }
        self.out.push_str(s); self.out.push('\n');
    }
    fn lower_stmts(&mut self, stmts: &[Statement<'_>]) -> Result<(), String> {
        for st in stmts { self.lower_stmt(st)?; }
        Ok(())
    }
    fn lower_stmt(&mut self, stmt: &Statement<'_>) -> Result<(), String> {
        match stmt {
            Statement::VariableDeclaration(vd) => {
                let kw = if vd.kind != VariableDeclarationKind::Const { "let mut" } else { "let" };
                for d in &vd.declarations {
                    let BindingPattern::BindingIdentifier(id) = &d.id else { return Err("destructuring let".into()); };
                    let init = d.init.as_ref().ok_or("uninitialized let")?;
                    let hint = self.infer_local_type(init);
                    let (es, aty) = self.lower_expr(init, Some(hint))?;
                    self.vars.insert(id.name.to_string(), hint);
                    self.line(&format!("{kw} {}: {} = {};", sanitize_vuro_ident(id.name.as_str()), hint.vuro_syntax(), coerce_expr(es, aty, hint)));
                }
                Ok(())
            }
            Statement::ReturnStatement(rs) => {
                if let Some(arg) = &rs.argument {
                    let (es, ety) = self.lower_expr(arg, Some(self.ret_ty))?;
                    self.line(&format!("return {};", coerce_expr(es, ety, self.ret_ty)));
                } else { self.line("return;"); }
                Ok(())
            }
            Statement::ExpressionStatement(es) => self.lower_expr_stmt(&es.expression),
            Statement::BlockStatement(b) => self.lower_stmts(&b.body),
            Statement::IfStatement(i) => {
                let (cs, cty) = self.lower_expr(&i.test, Some(VuroKernelType::Bool))?;
                let cond = if cty == VuroKernelType::Bool { cs } else { format!("({cs} != {})", cty.default_literal()) };
                self.line(&format!("if {cond} {{")); self.indent += 1; self.lower_stmt(&i.consequent)?; self.indent -= 1;
                if let Some(alt) = &i.alternate { self.line("} else {"); self.indent += 1; self.lower_stmt(alt)?; self.indent -= 1; }
                self.line("}"); Ok(())
            }
            Statement::ForStatement(f) => self.lower_for(f),
            Statement::WhileStatement(w) => {
                let (cs, _) = self.lower_expr(&w.test, Some(VuroKernelType::Bool))?;
                self.line(&format!("while {cs} {{")); self.indent += 1; self.lower_stmt(&w.body)?; self.indent -= 1; self.line("}"); Ok(())
            }
            Statement::EmptyStatement(_) => Ok(()),
            _ => Err("statement outside direct AST-to-Vuro kernel lowering".into()),
        }
    }
    fn lower_for(&mut self, f: &ForStatement<'_>) -> Result<(), String> {
        if let Some((var_orig, start_e, end_e, inclusive)) = match_counted_for(f) {
            let (ss, sty) = self.lower_expr(start_e, Some(VuroKernelType::U32))?;
            let (es, ety) = self.lower_expr(end_e, Some(VuroKernelType::U32))?;
            let prev = self.vars.insert(var_orig.clone(), VuroKernelType::U32);
            self.line(&format!("for {} in {}{}{} {{", sanitize_vuro_ident(&var_orig),
                coerce_expr(ss, sty, VuroKernelType::U32), if inclusive { "..=" } else { ".." }, coerce_expr(es, ety, VuroKernelType::U32)));
            self.indent += 1; self.lower_stmt(&f.body)?; self.indent -= 1; self.line("}");
            match prev { Some(old) => { self.vars.insert(var_orig, old); } None => { self.vars.remove(&var_orig); } }
            return Ok(());
        }
        if let Some(init) = &f.init {
            match init {
                ForStatementInit::VariableDeclaration(vd) => for d in &vd.declarations {
                    let (BindingPattern::BindingIdentifier(id), Some(ie)) = (&d.id, &d.init) else { return Err("complex for-init".into()); };
                    let hint = self.infer_local_type(ie);
                    let (es, ety) = self.lower_expr(ie, Some(hint))?;
                    self.vars.insert(id.name.to_string(), hint);
                    self.line(&format!("let mut {}: {} = {};", sanitize_vuro_ident(id.name.as_str()), hint.vuro_syntax(), coerce_expr(es, ety, hint)));
                },
                o => if let Some(e) = o.as_expression() { self.lower_expr_stmt(e)?; },
            }
        }
        let cond = self.lower_expr(f.test.as_ref().ok_or("unbounded for")?, Some(VuroKernelType::Bool))?.0;
        self.line(&format!("while {cond} {{")); self.indent += 1; self.lower_stmt(&f.body)?;
        if let Some(u) = &f.update { self.lower_expr_stmt(u)?; }
        self.indent -= 1; self.line("}"); Ok(())
    }
    fn lower_expr_stmt(&mut self, expr: &Expression<'_>) -> Result<(), String> {
        match expr {
            Expression::AssignmentExpression(ae) => self.lower_assignment(ae),
            Expression::UpdateExpression(ue) => {
                let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &ue.argument else { return Err("complex update".into()); };
                let ty = self.vars.get(id.name.as_str()).copied().unwrap_or(VuroKernelType::U32);
                let op = if ue.operator == UpdateOperator::Increment { "+=" } else { "-=" };
                self.line(&format!("{} {op} {};", sanitize_vuro_ident(id.name.as_str()), ty.one_literal())); Ok(())
            }
            Expression::ParenthesizedExpression(p) => self.lower_expr_stmt(&p.expression),
            _ => Err("unsupported expression statement".into()),
        }
    }
    fn lower_assignment(&mut self, ae: &AssignmentExpression<'_>) -> Result<(), String> {
        let (lhs_s, lhs_ty) = match &ae.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => (sanitize_vuro_ident(id.name.as_str()), *self.vars.get(id.name.as_str()).ok_or("unbound target")?),
            AssignmentTarget::ComputedMemberExpression(cm) => {
                let Expression::Identifier(obj) = &cm.object else { return Err("complex index target".into()); };
                let el = self.vars.get(obj.name.as_str()).copied().and_then(VuroKernelType::elem_type).ok_or("unknown slice")?;
                let (is, ity) = self.lower_expr(&cm.expression, Some(VuroKernelType::U32))?;
                (format!("{}[{}]", sanitize_vuro_ident(obj.name.as_str()), coerce_expr(is, ity, VuroKernelType::U32)), el)
            }
            _ => return Err("unsupported assignment target".into()),
        };
        let (rs, rty) = self.lower_expr(&ae.right, Some(lhs_ty))?;
        let rc = coerce_expr(rs, rty, lhs_ty);
        let stmt = match ae.operator {
            AssignmentOperator::Assign => format!("{lhs_s} = {rc};"),
            AssignmentOperator::Addition => format!("{lhs_s} += {rc};"),
            AssignmentOperator::Subtraction => format!("{lhs_s} -= {rc};"),
            AssignmentOperator::Multiplication => format!("{lhs_s} *= {rc};"),
            AssignmentOperator::Division => format!("{lhs_s} /= {rc};"),
            AssignmentOperator::Remainder => format!("{lhs_s} %= {rc};"),
            AssignmentOperator::BitwiseXOR => format!("{lhs_s} = {lhs_s} ^ {rc};"),
            AssignmentOperator::BitwiseAnd => format!("{lhs_s} = {lhs_s} & {rc};"),
            AssignmentOperator::BitwiseOR => format!("{lhs_s} = {lhs_s} | {rc};"),
            AssignmentOperator::ShiftLeft => format!("{lhs_s} = {lhs_s} << {rc};"),
            AssignmentOperator::ShiftRight | AssignmentOperator::ShiftRightZeroFill => format!("{lhs_s} = {lhs_s} >> {rc};"),
            _ => return Err("unsupported assignment operator".into()),
        };
        self.line(&stmt); Ok(())
    }
    fn infer_local_type(&self, init: &Expression<'_>) -> VuroKernelType {
        match init {
            Expression::BigIntLiteral(_) => VuroKernelType::I64,
            Expression::BooleanLiteral(_) => VuroKernelType::Bool,
            Expression::NumericLiteral(n) => if n.value.fract() != 0.0 { VuroKernelType::F64 } else if self.ret_ty.is_numeric() { self.ret_ty } else { VuroKernelType::U32 },
            Expression::BinaryExpression(b) => match b.operator {
                BinaryOperator::ShiftRightZeroFill => VuroKernelType::U32,
                BinaryOperator::BitwiseOR if matches!(&b.right, Expression::NumericLiteral(n) if n.value == 0.0) => VuroKernelType::I32,
                BinaryOperator::Equality | BinaryOperator::StrictEquality | BinaryOperator::Inequality | BinaryOperator::StrictInequality
                | BinaryOperator::LessThan | BinaryOperator::LessEqualThan | BinaryOperator::GreaterThan | BinaryOperator::GreaterEqualThan => VuroKernelType::Bool,
                _ => self.infer_local_type(&b.left),
            },
            Expression::StaticMemberExpression(sm) if sm.property.name == "length" => VuroKernelType::U32,
            Expression::ComputedMemberExpression(cm) => {
                if let Expression::Identifier(id) = &cm.object {
                    if let Some(el) = self.vars.get(id.name.as_str()).copied().and_then(VuroKernelType::elem_type) { return el; }
                }
                self.ret_ty
            }
            Expression::Identifier(id) => self.vars.get(id.name.as_str()).copied().unwrap_or(self.ret_ty),
            Expression::ParenthesizedExpression(p) => self.infer_local_type(&p.expression),
            _ if self.ret_ty.is_numeric() => self.ret_ty,
            _ => VuroKernelType::F64,
        }
    }
    fn lower_expr(&self, expr: &Expression<'_>, expected: Option<VuroKernelType>) -> Result<(String, VuroKernelType), String> {
        match expr {
            Expression::Identifier(id) => Ok((sanitize_vuro_ident(id.name.as_str()), *self.vars.get(id.name.as_str()).ok_or("undefined ident")?)),
            Expression::BooleanLiteral(b) => Ok((if b.value { "true".into() } else { "false".into() }, VuroKernelType::Bool)),
            Expression::BigIntLiteral(bi) => {
                let t = if expected == Some(VuroKernelType::U64) { VuroKernelType::U64 } else { VuroKernelType::I64 };
                Ok((format!("{}{}", bi.value.as_str().trim_end_matches('n'), t.vuro_syntax()), t))
            }
            Expression::NumericLiteral(n) => {
                let t = match expected {
                    Some(t) if t.is_numeric() && !(t.is_int() && n.value.fract() != 0.0) => t,
                    _ if n.value.fract() != 0.0 => VuroKernelType::F64,
                    _ => VuroKernelType::U32,
                };
                Ok((format_numeric_lit(n.value, t), t))
            }
            Expression::StaticMemberExpression(sm) if sm.property.name == "length" => {
                if let Expression::Identifier(id) = &sm.object {
                    if self.vars.get(id.name.as_str()).is_some_and(|t| t.is_bulk_buffer()) {
                        return Ok((format!("{}.len()", sanitize_vuro_ident(id.name.as_str())), VuroKernelType::U32));
                    }
                }
                Err("unsupported .length receiver".into())
            }
            Expression::ComputedMemberExpression(cm) => {
                let Expression::Identifier(obj) = &cm.object else { return Err("complex index base".into()); };
                let el = self.vars.get(obj.name.as_str()).copied().and_then(VuroKernelType::elem_type).ok_or("index base not Buffer/Slice")?;
                let (is, ity) = self.lower_expr(&cm.expression, Some(VuroKernelType::U32))?;
                Ok((format!("{}[{}]", sanitize_vuro_ident(obj.name.as_str()), coerce_expr(is, ity, VuroKernelType::U32)), el))
            }
            Expression::CallExpression(ce) => {
                if let Some(MemberExpression::StaticMemberExpression(sm)) = ce.callee.as_member_expression() {
                    if matches!(&sm.object, Expression::Identifier(id) if id.name == "Math") && sm.property.name == "imul" && ce.arguments.len() == 2 {
                        let mty = if expected == Some(VuroKernelType::I32) { VuroKernelType::I32 } else { VuroKernelType::U32 };
                        let (la, lty) = self.lower_expr(ce.arguments[0].as_expression().ok_or("spread")?, Some(mty))?;
                        let (rb, rty) = self.lower_expr(ce.arguments[1].as_expression().ok_or("spread")?, Some(mty))?;
                        return Ok((format!("({} * {})", coerce_expr(la, lty, mty), coerce_expr(rb, rty, mty)), mty));
                    }
                }
                Err("function call inside kernel body requires manual lowering".into())
            }
            Expression::UnaryExpression(u) => {
                let (s, ty) = self.lower_expr(&u.argument, expected)?;
                match u.operator {
                    UnaryOperator::UnaryNegation => Ok((format!("(-{s})"), ty)),
                    UnaryOperator::UnaryPlus => Ok((s, ty)),
                    UnaryOperator::LogicalNot => Ok((format!("(!{s})"), VuroKernelType::Bool)),
                    UnaryOperator::BitwiseNot => Ok((format!("(~{s})"), ty)),
                    _ => Err("unsupported unary op".into()),
                }
            }
            Expression::BinaryExpression(b) => self.lower_binary(b, expected),
            Expression::LogicalExpression(l) => {
                let (ls, _) = self.lower_expr(&l.left, Some(VuroKernelType::Bool))?;
                let (rs, _) = self.lower_expr(&l.right, Some(VuroKernelType::Bool))?;
                let op = match l.operator { LogicalOperator::And => "&&", LogicalOperator::Or => "||", _ => return Err("coalesce unsupported".into()) };
                Ok((format!("({ls} {op} {rs})"), VuroKernelType::Bool))
            }
            Expression::ConditionalExpression(c) => {
                let (ts, _) = self.lower_expr(&c.test, Some(VuroKernelType::Bool))?;
                let (cs, cty) = self.lower_expr(&c.consequent, expected)?;
                let (as_, aty) = self.lower_expr(&c.alternate, Some(cty))?;
                let tgt = expected.filter(|t| t.is_numeric()).unwrap_or(cty);
                Ok((format!("if {ts} {{ {} }} else {{ {} }}", coerce_expr(cs, cty, tgt), coerce_expr(as_, aty, tgt)), tgt))
            }
            Expression::ParenthesizedExpression(p) => self.lower_expr(&p.expression, expected),
            _ => Err("expression outside direct AST-to-Vuro kernel lowering".into()),
        }
    }
    fn lower_binary(&self, b: &oxc_ast::ast::BinaryExpression<'_>, expected: Option<VuroKernelType>) -> Result<(String, VuroKernelType), String> {
        if b.operator == BinaryOperator::ShiftRightZeroFill && matches!(&b.right, Expression::NumericLiteral(n) if n.value == 0.0) {
            let (ls, lty) = self.lower_expr(&b.left, Some(VuroKernelType::U32))?;
            return Ok((coerce_expr(ls, lty, VuroKernelType::U32), VuroKernelType::U32));
        }
        if b.operator == BinaryOperator::BitwiseOR && matches!(&b.right, Expression::NumericLiteral(n) if n.value == 0.0) {
            let (ls, lty) = self.lower_expr(&b.left, Some(VuroKernelType::I32))?;
            return Ok((coerce_expr(ls, lty, VuroKernelType::I32), VuroKernelType::I32));
        }
        let is_cmp = matches!(b.operator, BinaryOperator::Equality | BinaryOperator::StrictEquality | BinaryOperator::Inequality
            | BinaryOperator::StrictInequality | BinaryOperator::LessThan | BinaryOperator::LessEqualThan | BinaryOperator::GreaterThan | BinaryOperator::GreaterEqualThan);
        let is_bit = matches!(b.operator, BinaryOperator::BitwiseAnd | BinaryOperator::BitwiseOR | BinaryOperator::BitwiseXOR
            | BinaryOperator::ShiftLeft | BinaryOperator::ShiftRight | BinaryOperator::ShiftRightZeroFill);
        let hint = if is_bit { match expected { Some(t) if t.is_int() && t != VuroKernelType::U8 => Some(t), _ => Some(VuroKernelType::U32) } }
            else if is_cmp { None } else { expected.filter(|t| t.is_numeric()) };
        let (ls, lty) = self.lower_expr(&b.left, hint)?;
        let (rs, rty) = self.lower_expr(&b.right, hint.or(Some(lty)))?;
        let common = if is_bit { hint.unwrap_or_else(|| wider_numeric(lty, rty, VuroKernelType::U32)) }
            else if is_cmp { wider_numeric(lty, rty, lty) }
            else { expected.filter(|t| t.is_numeric()).unwrap_or_else(|| wider_numeric(lty, rty, lty)) };
        let op = match b.operator {
            BinaryOperator::Addition => "+", BinaryOperator::Subtraction => "-", BinaryOperator::Multiplication => "*",
            BinaryOperator::Division => "/", BinaryOperator::Remainder => "%", BinaryOperator::BitwiseAnd => "&",
            BinaryOperator::BitwiseOR => "|", BinaryOperator::BitwiseXOR => "^", BinaryOperator::ShiftLeft => "<<",
            BinaryOperator::ShiftRight | BinaryOperator::ShiftRightZeroFill => ">>",
            BinaryOperator::Equality | BinaryOperator::StrictEquality => "==",
            BinaryOperator::Inequality | BinaryOperator::StrictInequality => "!=",
            BinaryOperator::LessThan => "<", BinaryOperator::LessEqualThan => "<=",
            BinaryOperator::GreaterThan => ">", BinaryOperator::GreaterEqualThan => ">=",
            _ => return Err("unsupported binary op".into()),
        };
        Ok((format!("({} {op} {})", coerce_expr(ls, lty, common), coerce_expr(rs, rty, common)), if is_cmp { VuroKernelType::Bool } else { common }))
    }
}

fn match_counted_for<'a>(f: &'a ForStatement<'a>) -> Option<(String, &'a Expression<'a>, &'a Expression<'a>, bool)> {
    let ForStatementInit::VariableDeclaration(vd) = f.init.as_ref()? else { return None };
    if vd.declarations.len() != 1 { return None; }
    let BindingPattern::BindingIdentifier(id) = &vd.declarations[0].id else { return None };
    let start_e = vd.declarations[0].init.as_ref()?;
    let vname = id.name.as_str();
    let Expression::BinaryExpression(test) = f.test.as_ref()? else { return None };
    let Expression::Identifier(lhs) = &test.left else { return None };
    if lhs.name.as_str() != vname { return None; }
    let incl = match test.operator { BinaryOperator::LessThan => false, BinaryOperator::LessEqualThan => true, _ => return None };
    let ok_step = match f.update.as_ref()? {
        Expression::UpdateExpression(u) => u.operator == UpdateOperator::Increment
            && matches!(&u.argument, SimpleAssignmentTarget::AssignmentTargetIdentifier(uid) if uid.name.as_str() == vname),
        Expression::AssignmentExpression(a) => a.operator == AssignmentOperator::Addition
            && matches!(&a.left, AssignmentTarget::AssignmentTargetIdentifier(aid) if aid.name.as_str() == vname)
            && matches!(&a.right, Expression::NumericLiteral(n) if n.value == 1.0),
        _ => false,
    };
    ok_step.then(|| (vname.to_string(), start_e, &test.right, incl))
}

fn try_lower_fn_body(view: &FnView<'_>, analysis: &FnAnalysis, ret_ty: VuroKernelType) -> Result<String, String> {
    let mut vars = HashMap::new();
    for p in &analysis.params { vars.insert(p.name.clone(), p.vuro_type.ok_or("unmapped param")?); }
    let mut ctx = LowerCtx { vars, ret_ty, out: String::new(), indent: 1 };
    match view.body.as_ref().ok_or("missing body")? {
        BodyKind::Block(fb) => ctx.lower_stmts(&fb.statements)?,
        BodyKind::Expr(e) => { let (es, ety) = ctx.lower_expr(e, Some(ret_ty))?; ctx.line(&format!("return {};", coerce_expr(es, ety, ret_ty))); }
    }
    if ctx.out.trim().is_empty() && ret_ty != VuroKernelType::Void { return Err("empty non-void body".into()); }
    Ok(ctx.out)
}

fn format_vuro_fn(name: &str, params: &[ExtractedParam], ret_ty: VuroKernelType, body: &str) -> String {
    let pl: Vec<String> = params.iter().map(|p| format!("{}: {}", p.vuro_name, p.vuro_type.unwrap_or(VuroKernelType::F64).vuro_syntax())).collect();
    format!("@export(napi)\nfn {name}({}) -> {} effect(pure) {{\n{body}}}\n", pl.join(", "), ret_ty.vuro_syntax())
}

fn format_vuro_stub(name: &str, params: &[ExtractedParam], ret_ty: VuroKernelType, reason: &str) -> String {
    let pl: Vec<String> = params.iter().map(|p| format!("{}: {}", p.vuro_name, p.vuro_type.unwrap_or(VuroKernelType::F64).vuro_syntax())).collect();
    let ret = if ret_ty == VuroKernelType::Void { "    return;".into() } else { format!("    return {};", ret_ty.default_literal()) };
    format!("@export(napi)\nfn {name}({}) -> {} effect(pure) {{\n    // Typed N-API boundary stub (manual body needed: {reason})\n{ret}\n}}\n", pl.join(", "), ret_ty.vuro_syntax())
}

fn coerce_expr(expr: String, from: VuroKernelType, to: VuroKernelType) -> String {
    if from == to || !from.is_numeric() || !to.is_numeric() { expr } else { format!("{}({expr})", to.vuro_syntax()) }
}

fn wider_numeric(a: VuroKernelType, b: VuroKernelType, fallback: VuroKernelType) -> VuroKernelType {
    use VuroKernelType::*;
    if a == b { return a; }
    match (a, b) {
        (F64, _) | (_, F64) => F64, (F32, _) | (_, F32) => F32, (I64, _) | (_, I64) => I64,
        (U64, _) | (_, U64) => U64, (U32, U8) | (U8, U32) => U32, (I32, U8) | (U8, I32) => I32,
        (U32, I32) | (I32, U32) => U32, _ => fallback,
    }
}

fn format_numeric_lit(v: f64, ty: VuroKernelType) -> String {
    match ty {
        VuroKernelType::U8 => format!("{}u8", v.clamp(0.0, 255.0) as u8),
        VuroKernelType::I32 => format!("{}i32", v as i64 as i32),
        VuroKernelType::U32 => format!("{}u32", v as u64 as u32),
        VuroKernelType::I64 => format!("{}i64", v as i64),
        VuroKernelType::U64 => format!("{}u64", v as u64),
        VuroKernelType::F32 => if v.fract() == 0.0 { format!("{v:.1}f32") } else { format!("{v}f32") },
        VuroKernelType::F64 => if v.fract() == 0.0 { format!("{v:.1}") } else { format!("{v}") },
        _ => format!("{v}"),
    }
}

fn sanitize_vuro_ident(name: &str) -> String {
    if VURO_KEYWORDS.contains(&name) || matches!(name, "true" | "false") { format!("v_{name}") } else { name.to_string() }
}

// ---------------------------------------------------------------------------
// Auto-Generated Differential Parity + FFI Break-Even Harness (`diff_harness.mjs`)
// ---------------------------------------------------------------------------

pub fn generate_diff_harness_mjs(source_path: &str, addon_path: &str, kernels: &[AdaptedFunctionReport]) -> String {
    let mut out = String::with_capacity(3072);
    let _ = writeln!(out, "// SPDX-License-Identifier: Apache-2.0\n\
// Auto-generated by vuro-adapt (MIG-014): Node.js Differential Parity + FFI Break-Even Harness\n\
import fs from \"node:fs\";\n\
import path from \"node:path\";\n\
import {{ createRequire, stripTypeScriptTypes }} from \"node:module\";\n\
import {{ pathToFileURL }} from \"node:url\";\n\
const require = createRequire(import.meta.url);\n\
const SOURCE_PATH = process.argv[2] || {source_path:?};\n\
const ADDON_PATH = process.argv[3] || {addon_path:?};\n\
const PAYLOAD_SIZES = [256, 8192, 65536]; // <1 KB (FFI overhead), 8 KB (break-even), 64 KB (bulk win)\n\
const EDGE_SIZES = [0, 1, 17];\n\
async function loadOriginalModule(fp) {{\n\
  const abs = path.resolve(fp);\n\
  if (abs.endsWith(\".ts\") || abs.endsWith(\".mts\")) {{\n\
    const js = stripTypeScriptTypes(fs.readFileSync(abs, \"utf8\"));\n\
    return import(\"data:text/javascript;base64,\" + Buffer.from(js).toString(\"base64\"));\n\
  }}\n\
  return import(pathToFileURL(abs).href);\n\
}}\n\
function makeArg(vt, sz, p) {{\n\
  switch (vt) {{\n\
    case \"Buffer<u8>\": {{ const b = new Uint8Array(sz); for (let i = 0; i < sz; i++) b[i] = (i * 131 + p * 17 + 7) & 0xff; return b; }}\n\
    case \"Slice<f32>\": {{ const n = sz >> 2, a = new Float32Array(n); for (let i = 0; i < n; i++) a[i] = ((i % 97) - 48) * 0.25 + p * 0.5; return a; }}\n\
    case \"Slice<f64>\": {{ const n = sz >> 3, a = new Float64Array(n); for (let i = 0; i < n; i++) a[i] = ((i % 97) - 48) * 0.125 + p; return a; }}\n\
    case \"Slice<i32>\": {{ const n = sz >> 2, a = new Int32Array(n); for (let i = 0; i < n; i++) a[i] = ((i * 37) % 1000) - 500; return a; }}\n\
    case \"Slice<u32>\": {{ const n = sz >> 2, a = new Uint32Array(n); for (let i = 0; i < n; i++) a[i] = (i * 2654435761) >>> 0; return a; }}\n\
    case \"Slice<i64>\": {{ const n = sz >> 3, a = new BigInt64Array(n); for (let i = 0; i < n; i++) a[i] = BigInt(i * 17 - 100); return a; }}\n\
    case \"Slice<u64>\": {{ const n = sz >> 3, a = new BigUint64Array(n); for (let i = 0; i < n; i++) a[i] = BigInt(i * 17 + 1); return a; }}\n\
    case \"u8\": return (42 + p) & 0xff;\n\
    case \"u32\": return (10 + p * 7) >>> 0;\n\
    case \"i32\": return 10 + p * 7;\n\
    case \"i64\": case \"u64\": return BigInt(1000 + p * 13);\n\
    case \"f32\": case \"f64\": return 1.5 + p * 0.25;\n\
    case \"bool\": return (p % 2) === 0;\n\
    default: return 1;\n\
  }}\n\
}}\n\
function bitExactEqual(a, b) {{\n\
  if (typeof a === \"bigint\" || typeof b === \"bigint\") return a === b;\n\
  if (typeof a === \"number\" && typeof b === \"number\") return Object.is(a, b);\n\
  if (a instanceof Uint8Array && b instanceof Uint8Array) return a.length === b.length && a.every((v, i) => v === b[i]);\n\
  return a === b;\n\
}}\n\
function benchFn(fn, args, iters) {{\n\
  for (let w = 0; w < Math.min(200, Math.max(10, iters >> 3)); w++) fn(...args);\n\
  const t0 = process.hrtime.bigint(); let last;\n\
  for (let i = 0; i < iters; i++) last = fn(...args);\n\
  return {{ nsPerCall: Number(process.hrtime.bigint() - t0) / iters, last }};\n\
}}");
    out.push_str("const KERNELS = [\n");
    for k in kernels {
        let pt: Vec<String> = k.params.iter().map(|p| format!("{:?}", p.vuro_type.unwrap_or(VuroKernelType::F64).vuro_syntax())).collect();
        let _ = writeln!(out, "  {{ name: {:?}, params: [{}], bodyLowered: {} }},", k.name, pt.join(", "), k.body_lowered);
    }
    out.push_str("];\n\
const orig = await loadOriginalModule(SOURCE_PATH);\n\
const addon = require(path.resolve(ADDON_PATH));\n\
const report = { source: SOURCE_PATH, addon: ADDON_PATH, parity_ok: true, kernels: [] };\n\
for (const k of KERNELS) {\n\
  if (typeof orig[k.name] !== \"function\" || typeof addon[k.name] !== \"function\") throw new Error(`Missing export ${k.name}`);\n\
  const kRes = { name: k.name, body_lowered: k.bodyLowered, parity_checks: 0, tiers: [] };\n\
  if (k.bodyLowered) {\n\
    for (const sz of [...EDGE_SIZES, ...PAYLOAD_SIZES]) {\n\
      const args = k.params.map((t, idx) => makeArg(t, sz, idx));\n\
      const jsVal = orig[k.name](...args), naVal = addon[k.name](...args);\n\
      if (!bitExactEqual(jsVal, naVal)) throw new Error(`PARITY MISMATCH in ${k.name} at ${sz}B: js=${jsVal} vs napi=${naVal}`);\n\
      kRes.parity_checks++;\n\
    }\n\
  }\n\
  for (const sz of PAYLOAD_SIZES) {\n\
    const args = k.params.map((t, idx) => makeArg(t, sz, idx));\n\
    const iters = sz <= 256 ? 40000 : sz <= 8192 ? 4000 : 1200;\n\
    const jsB = benchFn(orig[k.name], args, iters), naB = benchFn(addon[k.name], args, iters);\n\
    const sp = jsB.nsPerCall / Math.max(naB.nsPerCall, 1e-9);\n\
    const verdict = sz < 1024 ? \"KEEP_IN_JS (<1KB FFI overhead zone)\" : (sp >= 1.0 ? \"VURO_NAPI_FASTER\" : \"MEASURE_OR_KEEP_JS\");\n\
    kRes.tiers.push({ payload_bytes: sz, iters, js_ns_per_call: Number(jsB.nsPerCall.toFixed(1)), napi_ns_per_call: Number(naB.nsPerCall.toFixed(1)), speedup_x: Number(sp.toFixed(2)), parity_sample: String(naB.last), verdict });\n\
  }\n\
  report.kernels.push(kRes);\n\
}\n\
console.log(JSON.stringify(report, null, 2));\n");
    out
}
