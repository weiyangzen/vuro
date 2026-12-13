// SPDX-License-Identifier: Apache-2.0
//! Ring-0 Alive2-Style Opt-In Per-Program Translation Validation (`vuro build --verify-ir` / `@verify(tv)`)
//! and Mandatory `20/20` Multi-Layer Compiler Mutation-Kill Gate for Unified Vuro v1.5.
//!
//! Zero external crates.io dependencies (local workspace path deps only);
//! `rlib` compiles cleanly to `wasm32-unknown-unknown`.

pub mod lean_tv;
pub mod mutation_suite;
pub mod opt_passes;
pub mod tv_engine;

pub use lean_tv::{
    assemble_witness_file, build_fn_obligation, verify_witness_with_lean, LeanRunOutcome,
    LeanWitnessObligation,
};
pub use mutation_suite::{
    run_mutation_kill_suite, MutantLayer, MutantResult, MutationSuiteReport,
};
pub use opt_passes::{
    is_pure_expr, optimize_hir, optimize_hir_detailed, optimize_hir_with_report, OptPassTrace,
    OptResult,
};
pub use tv_engine::{
    verify_hir_pair, verify_program_ir, verify_program_ir_with_options, Counterexample, FnTvReport,
    FnTvStatus, TvCertificate,
};
