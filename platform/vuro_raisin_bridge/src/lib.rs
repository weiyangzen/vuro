// SPDX-License-Identifier: Apache-2.0
//! Zero-LLVM `VuroHIR -> RaisinMIR` Direct Multi-Arch Tier-S1 Native Lowering Bridge (`VUR-Z-005`).

pub mod driver;
pub mod lower;
pub mod mir_ir;
pub mod rsn_emit;

pub use driver::{
    build_and_verify_all_3_isas, compile_vuro_to_raisin, BridgeArtifact, MultiArchBuildReceipt,
    DEFAULT_RAISIN_ROOT,
};
pub use lower::lower_hir_to_raisin_mir;
pub use mir_ir::{
    verify_bridge_invariants, AliasClass, AlignProof, AsyncPollFrame, BlockId, BoundsProof,
    BridgeError, BridgeVerifyReport, EffectRow32, PerceusDropPoint, Provenance, RaisinMirBlock,
    RaisinMirFn, RaisinMirInst, RaisinMirModule, RaisinMirParam, RaisinMirTerm, RaisinMirType,
    RaisinPrim, RaisinSoaLayout, RegionId, RodataUtf8Entry, VReg,
};
pub use rsn_emit::emit_raisin_rsn;
