// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 10,000-Trace Cross-Backend Differential Conformance & `--verify-ir` Closure (`V2-AOT-03`).

pub mod generator;
pub mod runner;

pub use generator::{
    generate_async_batch, generate_trap_batch, generate_value_batch, AsyncBatch, AsyncTraceSpec,
    GeneratedTraceMeta, Rng, TraceFamily, TraceRet, TrapBatch, ValueBatch,
};
pub use runner::{run_diff_fuzz_campaign, DiffFuzzConfig, DiffFuzzReceipt};
