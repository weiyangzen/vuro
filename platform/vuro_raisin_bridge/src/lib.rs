// SPDX-License-Identifier: Apache-2.0
//! Zero-LLVM `VuroHIR -> RaisinMIR` Direct Multi-Arch Tier-S1 Native Lowering Bridge
//! (`VUR-Z-005`, `VUR-Z-012`, `VUR-Z-013`).

pub mod driver;
pub mod elf_driver;
pub mod hostcall_emit;
pub mod lower;
pub mod mir_ir;
pub mod mod_linker;
pub mod rsn_emit;

pub use driver::{
    build_and_verify_all_3_isas, compile_vuro_to_raisin, BridgeArtifact, MultiArchBuildReceipt,
    DEFAULT_RAISIN_ROOT,
};
pub use elf_driver::{
    compile_rsn_to_elf, compile_vuro_project, probe_raisin_capabilities, verify_x86_elf64,
    ElfBuildReceipt, ElfCompileOptions, RaisinCapabilities, DEFAULT_LANG_NOTE, DEFAULT_RAISIN_BIN,
};
pub use hostcall_emit::HostcallMode;
pub use lower::lower_hir_to_raisin_mir;
pub use mir_ir::{
    verify_bridge_invariants, AliasClass, AlignProof, AsyncPollFrame, BlockId, BoundsProof,
    BridgeError, BridgeVerifyReport, EffectRow32, PerceusDropPoint, Provenance, RaisinMirBlock,
    RaisinMirFn, RaisinMirInst, RaisinMirModule, RaisinMirParam, RaisinMirTerm, RaisinMirType,
    RaisinPrim, RaisinSoaLayout, RegionId, RodataUtf8Entry, VReg,
};
pub use mod_linker::{
    link_vuro_file, link_vuro_source_with_dirs, link_vuro_sources, LinkedVuroProgram,
};
pub use rsn_emit::{emit_raisin_rsn, emit_raisin_rsn_with_options, EmitOptions};
