// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic PubGrub Dependency Resolver, `vuro.lock` Verifier, Offline Vendor Mirror,
//! and Zero-`postinstall` CLI (`V2-PM-02`).

#![forbid(unsafe_code)]

pub mod cli;
pub mod http_client;
pub mod lockfile;
pub mod pubgrub;
pub mod semver;

pub use cli::{
    build_120_diamond_provider, cmd_add, cmd_bench_120, cmd_install_locked, cmd_publish,
    cmd_vendor, resolve_and_build_lockfile, Bench120Report, InstallReport, LiveRegistryProvider,
    VendorReport,
};
pub use http_client::RegistryHttpClient;
pub use lockfile::{
    verify_locked_tarball, verify_transitive_effects, LockedPackage, VuroLockfile,
    LOCKFILE_VERSION,
};
pub use pubgrub::{
    explain_incompatibility, resolve, DependencyProvider, InMemoryProvider, Incompatibility,
    IncompatibilityCause, SetRelation, SolveError, Term,
};
pub use semver::{Bound, Interval, SemVer, VersionSet};
