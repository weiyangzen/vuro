// SPDX-License-Identifier: Apache-2.0
//! Columnar `VuroUI` Dirty-Patch Scene Protocol (`VUROSOA1`, `PLT-026`).
//!
//! Aligns with the open-seam `v1.4` wire specification (`M-012`) using 100% safe Rust
//! (`#![forbid(unsafe_code)]`) layered directly atop `vuro-host-abi-v2` (`PLT-015`):
//!
//! - [`soa_codec`]: 64-byte-aligned 9-column `VUROSOA1` binary format with a fixed 192-byte
//!   little-endian header, IEEE CRC-32 integrity via `vuro_host_abi_v2::crc32`, strict
//!   pairwise-disjoint column/aux offset verification, finite-float & non-negative dimension
//!   enforcement, bounds checks, and iterative parent-DAG cycle rejection.
//! - [`lease_frame`]: Atomic `"VLS2"` (`ExternalBufferLeaseV2`) buffer framing and `"VURORING"`
//!   (`ShmRing`) double-buffered scene channel over `MAP_SHARED` memory with epoch/ABA fences,
//!   copy-out CRC-32 snapshot verification, and pinned zero-copy read access.
//! - [`patch`]: Compact `DirtyBitset`, column-masked `VUROPAT1` (`DirtyPatchV1`) binary delta
//!   records, scene diffing, sparse `FLAG_DELTA_PATCH` `VUROSOA1` packing, and atomic idempotent
//!   mirror patching.
//! - [`signal`]: Arena-indexed zero-GC reactive `Signal<T>` / `Derived<T>` graph with Kahn
//!   topological glitch-free evaluation, early cutoff, cycle rejection with atomic rollback, and
//!   typed `UiValue` scene bindings.

#![forbid(unsafe_code)]

pub mod lease_frame;
pub mod patch;
pub mod signal;
pub mod soa_codec;
pub mod vurosoa2;

pub use lease_frame::{
    LeaseFrameError, SceneLeaseChannel, SceneLeaseSlot, VerifiedSceneFrame, Vls2SceneEnvelope,
    MSG_TYPE_SCENE_DELTA, MSG_TYPE_SCENE_SNAPSHOT, VLS2_ENVELOPE_BYTES, VLS2_ENVELOPE_MAGIC,
};
pub use patch::{
    pack_dirty_patch, pack_sparse_delta_vurosoa1, DirtyBitset, DirtyPatchRecord, DirtyPatchV1,
    SceneDirtyTracker, COL_MASK_ALL, COL_MASK_HEIGHT, COL_MASK_KIND_FLAGS, COL_MASK_NODE_ID,
    COL_MASK_PARENT_IDX, COL_MASK_RGBA_COLOR, COL_MASK_STYLE_TEXT_REF, COL_MASK_WIDTH, COL_MASK_X,
    COL_MASK_Y, DIRTY_PATCH_HEADER_LEN, DIRTY_PATCH_MAGIC, DIRTY_PATCH_VERSION,
};
pub use signal::{
    Derived, DerivedId, FlushStats, NodeField, NodeKey, ReactiveGraph, SceneBinding,
    SceneSyncDriver, Signal, SignalError, SignalId, UiValue,
};
pub use soa_codec::{
    align_up_64, compute_header_crc32, decode_scene, decode_scene_with_options, pack_kind_flags,
    unpack_kind_flags, ColumnId, DecodeOptions, SceneHeader, SceneNodeRow, SoaCodecError, SoaScene,
    SoaSceneView, StyleTextRef, WidgetKind, CACHE_LINE_BYTES, COLUMN_COUNT, COL_ELEM_SIZES,
    FLAG_ALLOW_EMPTY_SHARED, FLAG_DAG_VERIFIED, FLAG_DELTA_PATCH, FLAG_HAS_AUX_TABLE, HEADER_LEN,
    KNOWN_FLAGS_MASK, MAX_AUX_BYTES, MAX_NODES, NODE_ABSOLUTE, NODE_CLIP, NODE_DIRTY,
    NODE_DISABLED, NODE_FOCUSABLE, NODE_FOCUSED, NODE_INTERACTIVE, NODE_VISIBLE, ROOT_PARENT,
    STYLE_REF_SPAN_TAG, VUROSOA1_MAGIC, VUROSOA1_VERSION,
};
pub use vurosoa2::{
    coalesce_vurosoa2_draw_batches, compute_vurosoa2_crc32, decode_and_apply_vuropat2,
    encode_vuropat2, encode_vurosoa2, BatchPipelineKey, CoalescedDrawBatch, Col2Id,
    DrawCoalesceStats, OledDisplayHeader, SignalDirtyTracker2, VuroPat2Delta, VuroPat2Error,
    VuroPat2Record, VuroSoa2Error, VuroSoa2Header, VuroSoa2Row, VuroSoa2View,
    VUROSOA2_COLUMN_COUNT, VUROSOA2_HEADER_BYTES, VUROSOA2_MAGIC, VUROSOA2_VERSION,
};
