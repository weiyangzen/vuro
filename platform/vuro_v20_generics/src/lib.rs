// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Generics, Trait Constraint Solver, Orphan Coherence, Zero-GC Monomorphization,
//! Polymorphic Auto-SoA `Table<T>` Lowering, and Real Wasm32 + ISO C11 Codegen Integration.

pub mod ast;
pub mod monomorph;
pub mod parser;
pub mod solver;

pub use ast::*;
pub use monomorph::{
    monomorphize_module, MonoSoaColumn, MonoSoaTableInfo, MonomorphOutput, MAX_MONO_DEPTH,
    VURO_RT_V1_SOA_ALIGN,
};
pub use parser::parse_v2_module;
pub use solver::{ResolvedImpl, SolvedImplMatch, TraitSolver, Ty, Unifier, MAX_SOLVER_DEPTH};

use vuro_v15_codegen::{compile_to_c11, compile_to_wasm, C11CompileOutput, WasmCompileOutput, WasmEmitOptions};
use vuro_v15_unified::{diagnostics_to_json, Diagnostic};

#[derive(Debug, Clone)]
pub struct V2GenericsWasmOutput {
    pub mono: MonomorphOutput,
    pub wasm_out: WasmCompileOutput,
}

#[derive(Debug, Clone)]
pub struct V2GenericsC11Output {
    pub mono: MonomorphOutput,
    pub c11_out: C11CompileOutput,
}

/// Parse, coherence-check, solve trait bounds, and monomorphize a Vuro v2.0 source module
/// into concrete zero-GC HIR with 16B-aligned polymorphic SoA `Table<T>` layouts.
pub fn compile_v2_generics(src: &str) -> Result<MonomorphOutput, Vec<Diagnostic>> {
    let ast = parse_v2_module(src)?;
    monomorphize_module(&ast)
}

/// Compile Vuro v2.0 generic/trait/SoA source all the way to verified Wasm32 + `.d.ts` + `VRB2`.
pub fn compile_v2_generics_to_wasm(src: &str, opts: &WasmEmitOptions) -> Result<V2GenericsWasmOutput, String> {
    let mono = compile_v2_generics(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let wasm_out = compile_to_wasm(&mono.lowered_v16_source, opts)?;
    Ok(V2GenericsWasmOutput { mono, wasm_out })
}

/// Compile Vuro v2.0 generic/trait/SoA source all the way to verified ISO C11.
pub fn compile_v2_generics_to_c11(src: &str) -> Result<V2GenericsC11Output, String> {
    let mono = compile_v2_generics(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let c11_out = compile_to_c11(&mono.lowered_v16_source)?;
    Ok(V2GenericsC11Output { mono, c11_out })
}
