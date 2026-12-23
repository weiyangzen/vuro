// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Multi-File Module Graph, `vuro.toml` Manifest Resolver, Visibility Enforcement,
//! Cycle Rejection, and Content-Addressed BLAKE3 Incremental Compilation Cache.

pub mod blake3;
pub mod cache;
pub mod graph;
pub mod manifest;

pub use blake3::{blake3_hash, blake3_hex, to_hex, Blake3Hasher};
pub use cache::{
    build_project_incremental, default_cache_dir, generate_50_module_project,
    CompiledModuleArtifact, IncrementalBuildResult,
};
pub use graph::{resolve_project_graph, ExportedSymbol, ImportDecl, ModuleNode, ResolvedModuleGraph, Visibility};
pub use manifest::{parse_vuro_toml, parse_vuro_toml_file, DepSpec, VuroManifest};
