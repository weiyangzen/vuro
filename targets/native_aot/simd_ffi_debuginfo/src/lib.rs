// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Native AOT SIMD Auto-Vectorization, C-ABI Static/Shared Library Export,
//! and DWARF v5 / CodeView Debug Info (`V2-AOT-02`).

pub mod c_abi_export;
pub mod dwarf_emit;
pub mod simd_pass;

pub use c_abi_export::{export_c_abi_library, generate_c_header, CAbiExportArtifact, CrateType};
pub use dwarf_emit::{
    attach_debug_info, build_debug_executable, compile_v2_with_debug_info, DebugEmitReceipt,
};
pub use simd_pass::{
    analyze_soa_vector_loops, compile_soa_simd_object, emit_release_llvm_ir,
    run_1m_soa_simd_benchmark, Simd1MBenchReceipt, SimdKernelObject, SimdKernelOp,
    VectorizedSoaLoop,
};
