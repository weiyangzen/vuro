// SPDX-License-Identifier: Apache-2.0
//! Multi-file `.vuro` `import` DAG linker across `-I <dir>` search paths (`VUR-Z-012`).
//!
//! Resolves `import a::b;`, `import a::b::{x, y};`, and wildcard `import zui::*;` /
//! `import vuro_zui_std::*;` across multiple `-I` search directories, enforces strict
//! acyclic DAG ordering (rejecting import cycles with full cycle paths), and links
//! all transitive dependencies into one verified `HirModule`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use vuro_v15_unified::{resolve_and_compile_dag, Diagnostic, HirModule, ModuleSourceMap};

use crate::mir_ir::BridgeError;

/// Result of resolving & linking a multi-file `.vuro` module DAG.
#[derive(Debug, Clone)]
pub struct LinkedVuroProgram {
    pub entry_module: String,
    pub topo_order: Vec<String>,
    pub hir: HirModule,
}

/// Convert frontend diagnostics into structured `BridgeError`.
pub fn diags_to_bridge_error(ds: &[Diagnostic]) -> BridgeError {
    let msg = ds
        .iter()
        .map(|d| format!("{}: {}", d.code, d.message))
        .collect::<Vec<_>>()
        .join("; ");
    if msg.contains("E_LEASE_ACROSS_AWAIT") {
        BridgeError::LeaseAcrossAwait {
            fn_name: "<vuro>".into(),
            leased: vec!["<lease>".into()],
        }
    } else if msg.contains("E_EFFECT_VIOLATION") {
        BridgeError::EffectEscalation {
            caller: "<pure>".into(),
            callee: "<io>".into(),
        }
    } else {
        BridgeError::FrontendDiag(msg)
    }
}

/// Extract declared `module foo::bar;` path from `.vuro` source text, if present.
pub fn extract_declared_module(src: &str) -> Option<String> {
    for line in src.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            continue;
        }
        if let Some(rest) = t.strip_prefix("module ") {
            let body = rest.split(';').next()?.trim();
            if !body.is_empty() {
                return Some(body.to_string());
            }
        }
    }
    None
}

fn rel_stem_to_mod_path(rel: &Path) -> String {
    rel.with_extension("")
        .to_string_lossy()
        .replace('\\', "/")
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("::")
}

fn scan_search_dir(
    root: &Path,
    dir: &Path,
    dir_basename: Option<&str>,
    map: &mut ModuleSourceMap,
    visited_files: &mut BTreeSet<PathBuf>,
) -> Result<(), BridgeError> {
    let entries = fs::read_dir(dir)
        .map_err(|e| BridgeError::FrontendDiag(format!("read_dir {}: {e}", dir.display())))?;
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
    paths.sort();

    for p in paths {
        if p.is_dir() {
            if p.file_name().and_then(|n| n.to_str()) == Some("target") {
                continue;
            }
            scan_search_dir(root, &p, dir_basename, map, visited_files)?;
        } else if p.extension().and_then(|e| e.to_str()) == Some("vuro") {
            let canon = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
            if !visited_files.insert(canon) {
                continue;
            }
            let src = fs::read_to_string(&p)
                .map_err(|e| BridgeError::FrontendDiag(format!("read {}: {e}", p.display())))?;
            let rel = p.strip_prefix(root).unwrap_or(&p);
            let stem_mod = rel_stem_to_mod_path(rel);
            let declared = extract_declared_module(&src);

            // 1. Register under declared `module a::b;` name (primary key)
            if let Some(ref decl) = declared {
                if map.get(decl).is_none() {
                    map.insert(decl.clone(), src.clone());
                }
            }
            // 2. Register under relative stem path (e.g. `vurosoa2` or `zui::vurosoa2`)
            if !stem_mod.is_empty() && map.get(&stem_mod).is_none() {
                map.insert(stem_mod.clone(), src.clone());
            }
            // 3. Register under `<include_dir_basename>::<stem>` so `-I platform/vuro_zui_std`
            //    satisfies `import vuro_zui_std::*;` AND `import vuro_zui_std::vurosoa2;`
            if let Some(base) = dir_basename {
                if !base.is_empty() && !stem_mod.is_empty() {
                    let prefixed = format!("{base}::{stem_mod}");
                    if map.get(&prefixed).is_none() {
                        map.insert(prefixed, src.clone());
                    }
                }
            }
        }
    }
    Ok(())
}

/// Add bidirectional `zui::*` <-> `vuro_zui_std::*` namespace aliases when only one
/// prefix is populated in `map`, so apps writing `import zui::*;` or `import vuro_zui_std::*;`
/// both link seamlessly against `platform/vuro_zui_std/`.
fn register_zui_aliases(map: &mut ModuleSourceMap) {
    let existing: Vec<(String, String)> = map
        .keys()
        .into_iter()
        .filter_map(|k| map.get(k).map(|v| (k.to_string(), v.to_string())))
        .collect();
    let has_zui = existing.iter().any(|(k, _)| k.starts_with("zui::") || k == "zui");
    let has_vuro_zui = existing
        .iter()
        .any(|(k, _)| k.starts_with("vuro_zui_std::") || k == "vuro_zui_std");

    if has_vuro_zui && !has_zui {
        for (k, v) in &existing {
            if let Some(rest) = k.strip_prefix("vuro_zui_std::") {
                map.insert(format!("zui::{rest}"), v.clone());
            }
        }
    } else if has_zui && !has_vuro_zui {
        for (k, v) in &existing {
            if let Some(rest) = k.strip_prefix("zui::") {
                map.insert(format!("vuro_zui_std::{rest}"), v.clone());
            }
        }
    }
}

/// Link a `.vuro` source file and all transitively imported modules found across `include_dirs`
/// (plus the entry file's parent directory).
pub fn link_vuro_file(
    entry_path: &Path,
    include_dirs: &[PathBuf],
) -> Result<LinkedVuroProgram, BridgeError> {
    let entry_src = fs::read_to_string(entry_path)
        .map_err(|e| BridgeError::FrontendDiag(format!("read {}: {e}", entry_path.display())))?;
    let fallback_name = entry_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("app_main");

    let mut dirs: Vec<PathBuf> = include_dirs.to_vec();
    if let Some(parent) = entry_path.parent() {
        if !parent.as_os_str().is_empty() && !dirs.iter().any(|d| d == parent) {
            dirs.push(parent.to_path_buf());
        }
    }

    let mut map = ModuleSourceMap::new();
    let mut visited = BTreeSet::new();
    let entry_canon = fs::canonicalize(entry_path).unwrap_or_else(|_| entry_path.to_path_buf());
    visited.insert(entry_canon);

    for d in &dirs {
        if d.is_dir() {
            let bname = d.file_name().and_then(|n| n.to_str());
            scan_search_dir(d, d, bname, &mut map, &mut visited)?;
        }
    }
    register_zui_aliases(&mut map);

    let entry_mod = extract_declared_module(&entry_src).unwrap_or_else(|| fallback_name.to_string());
    map.insert(entry_mod.clone(), entry_src);

    link_vuro_sources(&entry_mod, &map)
}

/// Link an in-memory `.vuro` entry source against on-disk `-I <dir>` search directories.
pub fn link_vuro_source_with_dirs(
    entry_src: &str,
    entry_fallback_name: &str,
    include_dirs: &[PathBuf],
) -> Result<LinkedVuroProgram, BridgeError> {
    let mut map = ModuleSourceMap::new();
    let mut visited = BTreeSet::new();
    for d in include_dirs {
        if d.is_dir() {
            let bname = d.file_name().and_then(|n| n.to_str());
            scan_search_dir(d, d, bname, &mut map, &mut visited)?;
        }
    }
    register_zui_aliases(&mut map);
    let entry_mod =
        extract_declared_module(entry_src).unwrap_or_else(|| entry_fallback_name.to_string());
    map.insert(entry_mod.clone(), entry_src.to_string());
    link_vuro_sources(&entry_mod, &map)
}

/// Link a pre-populated `ModuleSourceMap` starting from `entry_module`, verifying DAG acyclicity.
pub fn link_vuro_sources(
    entry_module: &str,
    sources: &ModuleSourceMap,
) -> Result<LinkedVuroProgram, BridgeError> {
    let prog = resolve_and_compile_dag(entry_module, sources)
        .map_err(|ds| diags_to_bridge_error(&ds))?;
    Ok(LinkedVuroProgram {
        entry_module: prog.entry,
        topo_order: prog.topo_order,
        hir: prog.hir,
    })
}
