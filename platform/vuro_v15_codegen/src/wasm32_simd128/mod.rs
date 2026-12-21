// SPDX-License-Identifier: Apache-2.0
//! Wasm32 `SIMD128` Backend & Bounded `4..256 MiB` Segregated Freelist Linear-Memory Engine
//! closing Zroid Blocker `V9` (`VUR-Z-009`).

pub mod freelist;
pub mod simd128_emit;

pub use freelist::{
    FreelistConfig, DEFAULT_MAX_PAGES, DEFAULT_MIN_PAGES, NUM_SIZE_CLASSES, WASM_PAGE_BYTES,
};
pub use simd128_emit::{emit_wasm32_simd128, Simd128Encoder, WasmSimd128Artifact};

#[cfg(test)]
mod tests;
