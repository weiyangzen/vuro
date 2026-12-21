// SPDX-License-Identifier: Apache-2.0
//! Deterministic Perceus Reuse/Region Drop Lowering (`0` Leaked Buffers, `0` UAF/Double-Free)
//! closing Zroid Blocker `V4` (`VUR-Z-004`).

pub mod analysis;
pub mod c11_drop_emit;

pub use analysis::{
    analyze_module_perceus, is_heap_owned_type, DropAction, FnPerceusPlan, ModulePerceusPlan,
    OwnershipState, ReuseSite,
};
pub use c11_drop_emit::{emit_c11_with_perceus, PerceusC11Artifact};

#[cfg(test)]
mod tests;
