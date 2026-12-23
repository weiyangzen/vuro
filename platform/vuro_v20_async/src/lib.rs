// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Native Stackless `async`/`await` Lowering, Linear Handle Liveness &
//! `lease`-Across-`await` Static Verifier, and Structured Concurrency Executor (`NetReactor`).

pub mod ast_parser;
pub mod executor;
pub mod fsm_lowering;
pub mod linear_checker;

pub use ast_parser::{parse_async_module, AsyncEffect, AsyncExpr, AsyncFnDef, AsyncModule, AsyncStmt, ResourceKind};
pub use executor::{
    run_500_concurrent_structured_cancel_workload, LinearHandleTracker, PollStatus,
    StructuredRunReceipt, StructuredScopeExecutor, TaskFsm, WasmPollBridge,
};
pub use fsm_lowering::{
    emit_c11_fsm_source, lower_async_source, FsmStateVariant, LoweredAsyncFsm, LoweredAsyncModule,
};
pub use linear_checker::{
    verify_async_module, AsyncVerificationReport, HandleState, SuspendPointInfo, VerifiedAsyncFn,
};
