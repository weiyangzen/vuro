// SPDX-License-Identifier: Apache-2.0
//! Vuro v1.6 Zero-Heap Stackless `async`/`await` Coroutine State-Machine Lowering
//! (`<= 256 B`/task) & Anti-Cartesian Law 2 `E_LEASE_ACROSS_AWAIT` Static Verifier (`VUR-Z-003`).

pub mod executor;
pub mod frame_layout;
pub mod lease_check;
pub mod state_machine;

pub use executor::{PollOutcome, StacklessExecutor, TaskFrameInstance};
pub use frame_layout::{
    compute_async_frame_layout, frame_type_size_align, AsyncFrameLayout, FrameField,
    ASYNC_FRAME_HEADER_BYTES, MAX_ASYNC_FRAME_BYTES,
};
pub use lease_check::{check_no_lease_across_await_trace, verify_async_laws, AsyncOp};
pub use state_machine::{
    emit_async_c11, lower_async_module, AsyncStateMachine, PollStateBlock, StateTransition,
    ASYNC_STATE_DONE,
};

#[cfg(test)]
mod tests;
