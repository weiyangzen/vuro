// SPDX-License-Identifier: Apache-2.0
//! Vuro v1.6 Acyclic DAG Multi-Module `import`/`.vpkg` Loader, `trait`/`const` Generics,
//! and 32-Bit Mobile `effect(...)` Capability Row Checker (`VUR-Z-002`).

pub mod effect_row;
pub mod module_dag;
pub mod trait_const;
pub mod vpkg;

pub use effect_row::{
    effect_bit_from_name, parse_effect_row, verify_effect_rows, ZCapRow, CAP_ALLOC, CAP_ASYNC_IO,
    CAP_AUDIO, CAP_BIOMETRICS, CAP_BT, CAP_CAMERA, CAP_CLOCK, CAP_CORE_VEAT_MASK, CAP_DISPLAY,
    CAP_ENV, CAP_FFI, CAP_FS, CAP_FS_READ, CAP_FS_WRITE, CAP_GNSS, CAP_GPU, CAP_HITL, CAP_IO,
    CAP_IPC, CAP_KEYMINT, CAP_KMOD, CAP_MEDIA, CAP_MICROPHONE, CAP_NAMES, CAP_NET, CAP_NFC,
    CAP_POWER, CAP_PURE, CAP_REBOOT, CAP_SECCOMP, CAP_SENSITIVE_HITL_MASK, CAP_SENSORS,
    CAP_STORAGE, CAP_TELEPHONY, CAP_USB, CAP_VIBRATOR, CAP_WIFI,
};
pub use module_dag::{
    resolve_and_compile_dag, IncrementalCheckResult, IncrementalFrontend, ModuleSourceMap,
    ResolvedProgram,
};
pub use trait_const::{desugar_traits_and_consts, eval_const_expr, TraitConstSummary};
pub use vpkg::{verify_vpkg_capabilities, VpkgManifest};

#[cfg(test)]
mod tests;
