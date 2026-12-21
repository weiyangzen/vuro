// SPDX-License-Identifier: Apache-2.0
//! VURO Runtime Hardening Substrate (`vuro-hardening`).
//!
//! Zero-dependency hardening layer closing V8-audited security and determinism gaps
//! (`G01`–`G11`, `G13`):
//! - [`cage`]: OS virtual memory cage with `PROT_NONE` guard pages & out-of-band metadata (`G01`).
//! - [`tagged_handle`]: Finite `u32` generational handle table with `TagRange`, `Zapped`, and `RETIRED_GEN` (`G02`).
//! - [`stack_guard`]: Lock-free atomic `VuroStackGuard`, `InterruptLevel` lattice, RAII `DisallowReentryScope`, and non-swallowable `TerminationState` (`G03`, `G06`).
//! - [`quota`]: Per-sandbox `SandboxQuota` with bounded reclaim retries, atomic rollback, and deterministic OOM countdown (`G04`).
//! - [`buffer_lease`]: `ExternalBufferLease` state machine, `SharedArrayBuffer` atomic-only access, Wasm 64 KiB page growth, and release-mode 12-width `TypedArray` validation (`G05`, `G07`, `G13`).
//! - [`numerics`]: Total, UB-free ECMA-262 / IEEE-754 conversions (`ToInt32`, `ToUint32`, `f16` ties-to-even, `ToUint8Clamp`, signed-zero/NaN, `checked_div_i64`, masked shifts) (`G08`).
//! - [`json_sec`]: Iterative non-recursive RFC 8259 JSON security validator & strict integer parser (`G09`).
//! - [`futex_queue`]: Fair per-address FIFO futex queue with exact wake count and monotonic deadlines (`G10`).
//! - [`seeded_hash`]: SipHash-1-3 with CSPRNG process seed, deterministic DST override, and non-zero sentinel (`G11`).
//! - [`c_abi`]: C11 ABI exports (`include/vuro_hardening.h`).

pub mod buffer_lease;
pub mod c_abi;
pub mod cage;
pub mod futex_queue;
pub mod json_sec;
pub mod numerics;
pub mod quota;
pub mod seeded_hash;
pub mod stack_guard;
pub mod subpage_cage;
pub mod tagged_handle;

pub use buffer_lease::{
    AtomicOrder, BufferState, ExternalBufferLease, LeaseError, LeaseToken, TypedArrayKind,
    ValidatedTypedArrayView, MAX_WASM_PAGES, SMALL_ON_HEAP_THRESHOLD, WASM_PAGE_SIZE,
    validate_typed_array_view,
};
pub use cage::{CageError, CageRegion, RegionMeta, VirtualCage};
pub use futex_queue::{FutexOutcome, FutexQueue};
pub use json_sec::{
    JsonScanStats, JsonSecError, JsonValueKind, DEFAULT_MAX_DEPTH, parse_i64_strict,
    parse_u64_strict, scan_object_fields, validate_json_strict,
};
pub use numerics::{
    NumericError, checked_div_i32, checked_div_i64, checked_rem_i32, checked_rem_i64,
    double_to_i32, double_to_u32, f16_to_f64, f64_to_f16, is_neg_zero, is_pos_zero, js_add_f64,
    js_eq_f64, same_value_f64, shl_i32, shl_i64, shr_i32, shr_i64, to_uint8_clamp,
    try_f64_to_usize, ushr_i32, ushr_i64,
};
pub use quota::{QuotaError, QuotaReservation, SandboxQuota, MAX_RECLAIM_RETRIES};
pub use seeded_hash::{SeededBuildHasher, SeededHasher, K_ZERO_HASH};
pub use stack_guard::{
    DisallowReentryScope, GuardError, InterruptLevel, PollAction, ReentryGuard, TerminationState,
    VuroStackGuard, DISALLOW_ALL, DISALLOW_ALLOC, DISALLOW_EVAL, DISALLOW_HOST_CALL,
    INTERRUPT_API, INTERRUPT_TERMINATE, INTERRUPT_WATCHDOG, K_INTERRUPT_LIMIT,
};
pub use subpage_cage::{
    select_size_class, AppCageRequest, BucketDensityReport, CageDensityStats, CageSlotMeta,
    FreeSpan, SubpageBucketOptimizer, SubpageCage, SubpageError, SubpagePool, SubpageVirtualCage,
    TaggedCagePtr, MAX_MARGINAL_CAGE_BYTES, RETIRED_GENERATION, SIZE_CLASS_BUCKETS, SUBPAGE_ALIGN,
};
pub use tagged_handle::{
    HandleError, SlotState, TagRange, TaggedHandle, TaggedHandleTable, RETIRED_GEN,
};

/// Provisions a live `SubpageCage` (`VUR-Z-006`) and allocates a single verified tenant slot
/// enforcing the `<= 12 KiB` marginal footprint ceiling, out-of-band metadata, and pairwise disjointness.
pub fn provision_zpk_subpage_cage(
    total_slab_bytes: usize,
    tenant_bytes: usize,
) -> Result<(SubpageCage, TaggedCagePtr, CageDensityStats), SubpageError> {
    if tenant_bytes == 0 || tenant_bytes > MAX_MARGINAL_CAGE_BYTES {
        return Err(SubpageError::ExceedsMarginalCap {
            requested: tenant_bytes,
            cap: MAX_MARGINAL_CAGE_BYTES,
        });
    }
    let mut cage = VirtualCage::new_subpage_cage(total_slab_bytes, 1)?;
    let ptr = cage.alloc_tenant(tenant_bytes)?;
    let stats = cage.stats();
    if !cage.metadata_is_out_of_band() || !cage.verify_pairwise_disjoint() {
        return Err(SubpageError::InvalidSlot);
    }
    if stats.marginal_bytes_per_tenant > MAX_MARGINAL_CAGE_BYTES {
        return Err(SubpageError::ExceedsMarginalCap {
            requested: stats.marginal_bytes_per_tenant,
            cap: MAX_MARGINAL_CAGE_BYTES,
        });
    }
    Ok((cage, ptr, stats))
}
