// SPDX-License-Identifier: Apache-2.0
//! Unified `Vuro v1.6` Ring-0 Compiler Frontend, Typed `VuroHIR`, Auto-SoA Layout,
//! Anti-Cartesian Verifier, UTF-8 `Str`/`String` (`VUR-Z-001`), Multi-Module DAG /
//! `trait`/`const` / 32-Bit Mobile `effect(...)` (`VUR-Z-002`), and Executable `RefEval`.
//!
//! Zero external crate dependencies (`std` only) and `wasm32-unknown-unknown` portable.

pub mod ast;
pub mod diag;
pub mod hir;
pub mod lexer;
pub mod mod_effect;
pub mod parser;
pub mod ref_eval;
pub mod stackless_async;
pub mod typeck;
pub mod utf8_str;

pub use ast::{
    Attr, BinOp, ConstDef, ConstParam, EffectKind, ImplDef, ImportDecl, ImportSymbols, TraitDef,
    TraitMethodSig, UnaryOp, VerifyMode,
};
pub use diag::{diagnostics_to_json, Diagnostic, Span};
pub use hir::{
    align_up, compute_soa_layout, verify_hir_module, FnAttrs, HirEnum, HirExpr, HirExprKind,
    HirExternFn, HirField, HirFn, HirMatchArm, HirModule, HirParam, HirPattern, HirStmt,
    HirStruct, HirType, HirVariant, MathOp, PrimType, ReduceOp, SoaColumn, SoaLayout,
};
pub use lexer::{lex, Keyword, Token, TokenKind, KEYWORDS};
pub use mod_effect::{
    parse_effect_row, resolve_and_compile_dag, verify_effect_rows, verify_vpkg_capabilities,
    IncrementalCheckResult, IncrementalFrontend, ModuleSourceMap, ResolvedProgram, VpkgManifest,
    ZCapRow,
};
pub use parser::parse;
pub use ref_eval::{EvalConfig, EvalError, EvalResult, IntMode, PoolVal, RefEval, TableVal, Value};
pub use typeck::{check_and_lower, MAX_MONO_DEPTH};
pub use stackless_async::{
    emit_async_c11, lower_async_module, verify_async_laws, AsyncFrameLayout, AsyncStateMachine,
    PollOutcome, StacklessExecutor, TaskFrameInstance, MAX_ASYNC_FRAME_BYTES,
};
pub use utf8_str::{
    verify_string_ownership, RodataEntry, RodataStringTable, StringArena, StringDropPlan,
    Utf8SliceError,
};

/// Compile Vuro v1.6 source text into a type-checked, monomorphized, Auto-SoA,
/// Anti-Cartesian + 32-bit effect + zero-GC String ownership verified `HirModule`.
pub fn compile_source(src: &str) -> Result<HirModule, Vec<Diagnostic>> {
    let tokens = lex(src)?;
    let ast = parse(&tokens)?;
    check_and_lower(&ast)
}

/// Compile and immediately evaluate an entry function with default `RefEval`.
pub fn compile_and_eval(src: &str, entry_fn: &str, args: Vec<Value>) -> Result<EvalResult, String> {
    let hir = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    ev.call(entry_fn, args).map_err(|e| e.to_string())
}
