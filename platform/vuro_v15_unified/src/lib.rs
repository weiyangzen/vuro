// SPDX-License-Identifier: Apache-2.0
//! Unified `Vuro v1.5` Ring-0 Compiler Frontend, Typed `VuroHIR`, Auto-SoA Layout,
//! Anti-Cartesian Verifier, and Executable Reference Evaluator (`RefEval`).
//!
//! Zero external crate dependencies (`std` only) and `wasm32-unknown-unknown` portable.

pub mod ast;
pub mod diag;
pub mod hir;
pub mod lexer;
pub mod parser;
pub mod ref_eval;
pub mod typeck;

pub use ast::{Attr, BinOp, EffectKind, UnaryOp, VerifyMode};
pub use diag::{diagnostics_to_json, Diagnostic, Span};
pub use hir::{
    align_up, compute_soa_layout, verify_hir_module, FnAttrs, HirEnum, HirExpr, HirExprKind,
    HirExternFn, HirField, HirFn, HirMatchArm, HirModule, HirParam, HirPattern, HirStmt,
    HirStruct, HirType, HirVariant, MathOp, PrimType, ReduceOp, SoaColumn, SoaLayout,
};
pub use lexer::{lex, Keyword, Token, TokenKind, KEYWORDS};
pub use parser::parse;
pub use ref_eval::{EvalConfig, EvalError, EvalResult, IntMode, PoolVal, RefEval, TableVal, Value};
pub use typeck::{check_and_lower, MAX_MONO_DEPTH};

/// Compile Vuro v1.5 source text into a type-checked, monomorphized, Auto-SoA,
/// Anti-Cartesian verified `HirModule`.
pub fn compile_source(src: &str) -> Result<HirModule, Vec<Diagnostic>> {
    let tokens = lex(src)?;
    let ast = parse(&tokens)?;
    check_and_lower(&ast)
}

/// Compile and immediately evaluate a zero-argument entry function with default `RefEval`.
pub fn compile_and_eval(src: &str, entry_fn: &str, args: Vec<Value>) -> Result<EvalResult, String> {
    let hir = compile_source(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    ev.call(entry_fn, args).map_err(|e| e.to_string())
}
