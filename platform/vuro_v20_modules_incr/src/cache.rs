// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Content-Addressed BLAKE3 Disk Incremental Compilation Cache & Deterministic Multi-Module Driver.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use crate::blake3::{blake3_hex, Blake3Hasher, to_hex};
use crate::graph::{resolve_project_graph, ModuleNode, ResolvedModuleGraph};
use vuro_v15_codegen::{compile_to_wasm, WasmEmitOptions};
use vuro_v15_unified::{Diagnostic, Span};
use vuro_v20_async::{emit_c11_fsm_source, lower_async_source};
use vuro_v20_generics::compile_v2_generics_to_wasm;

const COMPILER_ABI_TAG: &str = "vuro-v2.0.0-incr-blake3-v1";
const CACHE_MAGIC: &[u8; 8] = b"VUROCCH1";

#[derive(Debug, Clone)]
pub struct CompiledModuleArtifact {
    pub module_id: String,
    pub build_key: String,
    pub interface_hash: String,
    pub payload_bytes: Vec<u8>,
    pub from_cache: bool,
}

#[derive(Debug, Clone)]
pub struct IncrementalBuildResult {
    pub total_modules: usize,
    pub cache_hits: usize,
    pub recompiled_modules: usize,
    pub recompiled_ids: Vec<String>,
    pub elapsed_us: u64,
    pub bundle_blake3: String,
    pub bundle_bytes: Vec<u8>,
    pub cache_dir: PathBuf,
}

impl IncrementalBuildResult {
    pub fn elapsed_ms(&self) -> f64 {
        self.elapsed_us as f64 / 1000.0
    }
}

pub fn default_cache_dir(project_root: &Path, graph: &ResolvedModuleGraph) -> PathBuf {
    if let Some(rel) = &graph.root_manifest.cache_dir {
        let p = PathBuf::from(rel);
        if p.is_absolute() { p } else { project_root.join(p) }
    } else if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".cache").join("vuro").join("build")
    } else {
        project_root.join(".vuro_cache")
    }
}

/// Build an entire multi-file Vuro v2.0 project using content-addressed BLAKE3 disk caching
/// with early-cutoff interface invalidation and byte-identical deterministic bundle assembly.
pub fn build_project_incremental(
    project_root: &Path,
    cache_dir_override: Option<&Path>,
) -> Result<IncrementalBuildResult, Vec<Diagnostic>> {
    let t0 = Instant::now();
    let graph = resolve_project_graph(project_root)?;
    let cache_dir = cache_dir_override
        .map(PathBuf::from)
        .unwrap_or_else(|| default_cache_dir(project_root, &graph));
    fs::create_dir_all(&cache_dir).map_err(|e| {
        vec![Diagnostic::new(
            "E_CACHE_IO",
            format!("cannot create cache dir `{}`: {}", cache_dir.display(), e),
            Span { start: 0, end: 0, line: 1, col: 1 },
            None,
        )]
    })?;

    let mut artifacts: BTreeMap<String, CompiledModuleArtifact> = BTreeMap::new();
    let mut cache_hits = 0usize;
    let mut recompiled_ids = Vec::new();

    for mod_id in &graph.topo_order {
        let node = &graph.modules[mod_id];
        let build_key = compute_build_key(node, &graph.modules);
        let cache_file = cache_dir.join(format!("{}.vmod", build_key));

        if let Some(payload) = try_read_cache(&cache_file, &build_key, &node.interface_hash) {
            cache_hits += 1;
            artifacts.insert(
                mod_id.clone(),
                CompiledModuleArtifact {
                    module_id: mod_id.clone(),
                    build_key,
                    interface_hash: node.interface_hash.clone(),
                    payload_bytes: payload,
                    from_cache: true,
                },
            );
            continue;
        }

        let payload = compile_single_module(node)?;
        write_cache_atomic(&cache_file, &build_key, &node.interface_hash, &payload);
        recompiled_ids.push(mod_id.clone());
        artifacts.insert(
            mod_id.clone(),
            CompiledModuleArtifact {
                module_id: mod_id.clone(),
                build_key,
                interface_hash: node.interface_hash.clone(),
                payload_bytes: payload,
                from_cache: false,
            },
        );
    }

    // Deterministic package bundle assembly in exact canonical topological order
    let mut bundle_bytes = Vec::new();
    bundle_bytes.extend_from_slice(b"VUROPKG2");
    bundle_bytes.extend_from_slice(&(graph.topo_order.len() as u32).to_le_bytes());
    for mod_id in &graph.topo_order {
        let art = &artifacts[mod_id];
        let id_b = mod_id.as_bytes();
        bundle_bytes.extend_from_slice(&(id_b.len() as u32).to_le_bytes());
        bundle_bytes.extend_from_slice(id_b);
        bundle_bytes.extend_from_slice(&(art.payload_bytes.len() as u32).to_le_bytes());
        bundle_bytes.extend_from_slice(&art.payload_bytes);
    }
    let bundle_blake3 = blake3_hex(&bundle_bytes);
    let elapsed_us = t0.elapsed().as_micros() as u64;

    Ok(IncrementalBuildResult {
        total_modules: graph.topo_order.len(),
        cache_hits,
        recompiled_modules: recompiled_ids.len(),
        recompiled_ids,
        elapsed_us,
        bundle_blake3,
        bundle_bytes,
        cache_dir,
    })
}

fn compute_build_key(node: &ModuleNode, all: &BTreeMap<String, ModuleNode>) -> String {
    let mut h = Blake3Hasher::new();
    h.update(COMPILER_ABI_TAG.as_bytes());
    h.update(b"\0");
    h.update(node.id.as_bytes());
    h.update(b"\0");
    h.update(node.source_hash.as_bytes());
    h.update(b"\0");
    let mut dep_ids: BTreeSet<&str> = BTreeSet::new();
    for imp in &node.imports {
        dep_ids.insert(imp.target_module.as_str());
    }
    for dep_id in dep_ids {
        h.update(dep_id.as_bytes());
        h.update(b"=");
        if let Some(dep_node) = all.get(dep_id) {
            h.update(dep_node.interface_hash.as_bytes());
        }
        h.update(b";");
    }
    to_hex(&h.finalize())
}

fn normalize_module_source(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("use ") && trimmed.ends_with(';') {
            continue;
        }
        let cleaned = if let Some(rest) = trimmed.strip_prefix("pub(pkg) ") {
            rest
        } else if let Some(rest) = trimmed.strip_prefix("pub ") {
            rest
        } else {
            line
        };
        out.push_str(cleaned);
        out.push('\n');
    }
    out
}

fn compile_single_module(node: &ModuleNode) -> Result<Vec<u8>, Vec<Diagnostic>> {
    let norm = normalize_module_source(&node.source);
    if node.is_async_module {
        let lowered = lower_async_source(&norm)?;
        let mut out = Vec::new();
        out.extend_from_slice(b"VASYNC2\0");
        for fsm in &lowered.fsms {
            out.extend_from_slice(emit_c11_fsm_source(fsm).as_bytes());
        }
        Ok(out)
    } else if node.uses_generics {
        let wasm_out = compile_v2_generics_to_wasm(&norm, &WasmEmitOptions::default()).map_err(|e| {
            vec![Diagnostic::new(
                "E_MODULE_COMPILE",
                format!("failed to compile generic module `{}`: {}", node.id, e),
                Span { start: 0, end: 0, line: 1, col: 1 },
                None,
            )]
        })?;
        Ok(wasm_out.wasm_out.wasm.bytes)
    } else {
        let wasm_out = compile_to_wasm(&norm, &WasmEmitOptions::default()).map_err(|e| {
            vec![Diagnostic::new(
                "E_MODULE_COMPILE",
                format!("failed to compile module `{}`: {}", node.id, e),
                Span { start: 0, end: 0, line: 1, col: 1 },
                None,
            )]
        })?;
        Ok(wasm_out.wasm.bytes)
    }
}

fn try_read_cache(path: &Path, expected_key: &str, expected_iface: &str) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    // Format: MAGIC(8) + key_hex(64) + iface_hex(64) + payload_len(4) + payload + payload_hash_hex(64)
    if bytes.len() < 8 + 64 + 64 + 4 + 64 {
        return None;
    }
    if &bytes[0..8] != CACHE_MAGIC {
        return None;
    }
    let key = std::str::from_utf8(&bytes[8..72]).ok()?;
    let iface = std::str::from_utf8(&bytes[72..136]).ok()?;
    if key != expected_key || iface != expected_iface {
        return None;
    }
    let plen = u32::from_le_bytes(bytes[136..140].try_into().ok()?) as usize;
    if bytes.len() != 140 + plen + 64 {
        return None;
    }
    let payload = &bytes[140..140 + plen];
    let stored_hash = std::str::from_utf8(&bytes[140 + plen..]).ok()?;
    if blake3_hex(payload) != stored_hash {
        return None;
    }
    Some(payload.to_vec())
}

fn write_cache_atomic(path: &Path, key: &str, iface: &str, payload: &[u8]) {
    let mut buf = Vec::with_capacity(140 + payload.len() + 64);
    buf.extend_from_slice(CACHE_MAGIC);
    buf.extend_from_slice(key.as_bytes());
    buf.extend_from_slice(iface.as_bytes());
    buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    buf.extend_from_slice(payload);
    buf.extend_from_slice(blake3_hex(payload).as_bytes());
    let tmp = path.with_extension("vmod.tmp");
    if fs::write(&tmp, &buf).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

/// Generate a realistic 50-module multi-file generic + async + SoA Vuro v2.0 workspace on disk.
pub fn generate_50_module_project(root: &Path) -> std::io::Result<PathBuf> {
    let src_dir = root.join("src");
    fs::create_dir_all(&src_dir)?;
    fs::write(
        root.join("vuro.toml"),
        "[package]\nname = \"bench50\"\nversion = \"2.0.0\"\nedition = \"2026\"\nlicense = \"Apache-2.0\"\nentry = \"src/m49.vuro\"\n\n[build]\ntarget = \"wasm\"\ncache_dir = \".vuro_cache\"\n",
    )?;

    for i in 0..50usize {
        let mut code = format!("module bench50::m{:02};\n", i);
        if i > 0 {
            code.push_str(&format!("use bench50::m{:02}::compute_{:02};\n", i - 1, i - 1));
        }
        if i >= 5 {
            code.push_str(&format!("use bench50::m{:02}::compute_{:02};\n", i - 5, i - 5));
        }
        if i % 10 == 9 {
            // Async stackless FSM module
            code.push_str(&format!(
                "pub async fn compute_{i:02}(port: i32) -> i32 effect(async) {{\n    let s = tcp_connect(port);\n    await sock_send(s);\n    sock_close(s);\n    return {i};\n}}\n",
                i = i
            ));
        } else if i % 5 == 0 {
            // Generic + trait + polymorphic SoA module
            code.push_str(&format!(
                "pub trait Scale{i:02} {{ fn scale_v(self, k: i32) -> i32 effect(pure); }}\n\
                 pub struct Vec2_{i:02}<T> {{ x: T, y: T }}\n\
                 impl Scale{i:02} for Vec2_{i:02}<i32> {{\n\
                     fn scale_v(self, k: i32) -> i32 effect(pure) {{ return (self.x + self.y) * k; }}\n\
                 }}\n\
                 pub fn compute_{i:02}(v: i32) -> i32 effect(pure) {{\n\
                     let p = Vec2_{i:02}::<i32> {{ x: v, y: {k} }};\n\
                     return p.scale_v(2);\n\
                 }}\n",
                i = i,
                k = (i + 1) as i32
            ));
        } else {
            // Concrete v1.6-compatible pure module
            code.push_str(&format!(
                "pub fn compute_{i:02}(x: i32) -> i32 effect(pure) {{\n    return x * 3 + {c};\n}}\n",
                i = i,
                c = (i + 7) as i32
            ));
        }
        fs::write(src_dir.join(format!("m{:02}.vuro", i)), code)?;
    }
    Ok(src_dir.join("m48.vuro"))
}
