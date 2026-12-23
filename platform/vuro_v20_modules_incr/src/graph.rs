// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-File Module Graph Discovery, Dependency DAG Topological Sort,
//! Exact Cycle Diagnostics (`E_IMPORT_CYCLE`), and Visibility Enforcement (`pub` / `pub(pkg)` / private).

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use crate::blake3::blake3_hex;
use crate::manifest::{parse_vuro_toml_file, VuroManifest};
use vuro_v15_unified::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Private,
    PubPkg,
    Public,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedSymbol {
    pub name: String,
    pub kind: String,
    pub visibility: Visibility,
    pub signature: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDecl {
    pub target_module: String,
    pub symbol: Option<String>,
    pub alias: Option<String>,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct ModuleNode {
    pub id: String,
    pub package: String,
    pub file_path: PathBuf,
    pub source: String,
    pub source_hash: String,
    pub interface_hash: String,
    pub imports: Vec<ImportDecl>,
    pub symbols: BTreeMap<String, ExportedSymbol>,
    pub is_async_module: bool,
    pub uses_generics: bool,
}

#[derive(Debug, Clone)]
pub struct ResolvedModuleGraph {
    pub root_manifest: VuroManifest,
    pub modules: BTreeMap<String, ModuleNode>,
    pub topo_order: Vec<String>,
    pub reverse_deps: BTreeMap<String, Vec<String>>,
}

/// Discover all `.vuro` modules in a package root (plus local path `[dependencies]`),
/// parse imports/symbols/visibility, reject cyclic imports with exact cycle path, and
/// enforce `pub` / `pub(pkg)` / private visibility rules across all edges.
pub fn resolve_project_graph(project_root: &Path) -> Result<ResolvedModuleGraph, Vec<Diagnostic>> {
    let manifest_path = project_root.join("vuro.toml");
    let root_manifest = parse_vuro_toml_file(&manifest_path)?;
    let mut modules = BTreeMap::new();
    let mut diags = Vec::new();

    collect_package_modules(project_root, &root_manifest.name, &mut modules, &mut diags);

    // Load local path dependencies declared in `[dependencies]`
    for (dep_name, dep) in &root_manifest.dependencies {
        if let Some(rel) = &dep.path {
            let dep_dir = project_root.join(rel);
            let dep_manifest = parse_vuro_toml_file(&dep_dir.join("vuro.toml"))?;
            let pkg_id = if dep_manifest.name.is_empty() { dep_name.clone() } else { dep_manifest.name };
            collect_package_modules(&dep_dir, &pkg_id, &mut modules, &mut diags);
        }
    }

    if !diags.is_empty() {
        return Err(diags);
    }

    // 1. Validate every import target module & visibility
    for (mod_id, node) in &modules {
        for imp in &node.imports {
            let sp = Span { start: 0, end: 0, line: imp.line, col: 1 };
            let Some(target) = modules.get(&imp.target_module) else {
                diags.push(Diagnostic::new(
                    "E_UNBOUND_IMPORT",
                    format!("module `{}` imports unknown module `{}`", mod_id, imp.target_module),
                    sp,
                    None,
                ));
                continue;
            };
            if let Some(sym_name) = &imp.symbol {
                match target.symbols.get(sym_name) {
                    None => diags.push(Diagnostic::new(
                        "E_UNBOUND_IMPORT",
                        format!("module `{}` does not define symbol `{}`", target.id, sym_name),
                        sp,
                        None,
                    )),
                    Some(sym) => {
                        let allowed = match sym.visibility {
                            Visibility::Public => true,
                            Visibility::PubPkg => node.package == target.package,
                            Visibility::Private => mod_id == &target.id,
                        };
                        if !allowed {
                            diags.push(Diagnostic::new(
                                "E_VISIBILITY_DENIED",
                                format!(
                                    "symbol `{}::{}` has `{:?}` visibility and cannot be imported by `{}` (pkg `{}`)",
                                    target.id, sym_name, sym.visibility, mod_id, node.package
                                ),
                                sp,
                                Some(format!("Mark `{}` as `pub` (or `pub(pkg)` within package `{}`).", sym_name, target.package)),
                            ));
                        }
                    }
                }
            }
        }
    }
    if !diags.is_empty() {
        return Err(diags);
    }

    // 2. Exact cycle detection (3-color DFS) before topological sort
    let mut color: HashMap<String, u8> = HashMap::new(); // 0=white, 1=gray, 2=black
    let mut stack: Vec<String> = Vec::new();
    for mod_id in modules.keys() {
        if color.get(mod_id).copied().unwrap_or(0) == 0 {
            if let Some(cycle) = dfs_find_cycle(mod_id, &modules, &mut color, &mut stack) {
                return Err(vec![Diagnostic::new(
                    "E_IMPORT_CYCLE",
                    format!("cyclic module dependency detected: {}", cycle.join(" -> ")),
                    Span { start: 0, end: 0, line: 1, col: 1 },
                    Some("Extract shared declarations into an acyclic leaf module.".into()),
                )]);
            }
        }
    }

    // 3. Deterministic alphabetical Kahn topological sort (dependencies before dependents)
    let mut in_deg: BTreeMap<String, usize> = BTreeMap::new();
    let mut reverse_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for id in modules.keys() {
        in_deg.insert(id.clone(), 0);
        reverse_deps.insert(id.clone(), Vec::new());
    }
    for (id, node) in &modules {
        let mut uniq_deps: BTreeSet<&str> = BTreeSet::new();
        for imp in &node.imports {
            if uniq_deps.insert(imp.target_module.as_str()) {
                *in_deg.get_mut(id).unwrap() += 1;
                reverse_deps.get_mut(&imp.target_module).unwrap().push(id.clone());
            }
        }
    }
    let mut queue: VecDeque<String> = in_deg
        .iter()
        .filter(|(_, &deg)| deg == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut topo_order = Vec::with_capacity(modules.len());
    while let Some(u) = queue.pop_front() {
        topo_order.push(u.clone());
        let mut dependents = reverse_deps.get(&u).cloned().unwrap_or_default();
        dependents.sort();
        for v in dependents {
            let deg = in_deg.get_mut(&v).unwrap();
            *deg -= 1;
            if *deg == 0 {
                queue.push_back(v);
            }
        }
    }
    Ok(ResolvedModuleGraph {
        root_manifest,
        modules,
        topo_order,
        reverse_deps,
    })
}

fn dfs_find_cycle(
    u: &str,
    modules: &BTreeMap<String, ModuleNode>,
    color: &mut HashMap<String, u8>,
    stack: &mut Vec<String>,
) -> Option<Vec<String>> {
    color.insert(u.to_string(), 1);
    stack.push(u.to_string());
    if let Some(node) = modules.get(u) {
        let mut deps: Vec<&str> = node.imports.iter().map(|i| i.target_module.as_str()).collect();
        deps.sort_unstable();
        deps.dedup();
        for v in deps {
            match color.get(v).copied().unwrap_or(0) {
                1 => {
                    let pos = stack.iter().position(|x| x == v).unwrap_or(0);
                    let mut cycle = stack[pos..].to_vec();
                    cycle.push(v.to_string());
                    return Some(cycle);
                }
                0 => {
                    if let Some(c) = dfs_find_cycle(v, modules, color, stack) {
                        return Some(c);
                    }
                }
                _ => {}
            }
        }
    }
    stack.pop();
    color.insert(u.to_string(), 2);
    None
}

fn collect_package_modules(
    pkg_root: &Path,
    pkg_name: &str,
    out: &mut BTreeMap<String, ModuleNode>,
    diags: &mut Vec<Diagnostic>,
) {
    let src_dir = pkg_root.join("src");
    let mut files = Vec::new();
    walk_vuro_files(&src_dir, &mut files);
    files.sort();
    for fp in files {
        match parse_module_file(&src_dir, pkg_name, &fp) {
            Ok(node) => { out.insert(node.id.clone(), node); }
            Err(d) => diags.push(d),
        }
    }
}

fn walk_vuro_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return; };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            walk_vuro_files(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("vuro") {
            out.push(p);
        }
    }
}

fn parse_module_file(src_dir: &Path, pkg_name: &str, fp: &Path) -> Result<ModuleNode, Diagnostic> {
    let source = fs::read_to_string(fp).map_err(|e| {
        Diagnostic::new(
            "E_MOD_IO",
            format!("cannot read `{}`: {}", fp.display(), e),
            Span { start: 0, end: 0, line: 1, col: 1 },
            None,
        )
    })?;
    let rel = fp.strip_prefix(src_dir).unwrap_or(fp);
    let mut segs: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    if let Some(last) = segs.last_mut() {
        if let Some(stem) = last.strip_suffix(".vuro") {
            *last = stem.to_string();
        }
    }
    if segs.last().map(|s| s.as_str()) == Some("mod") && segs.len() > 1 {
        segs.pop();
    }
    let default_id = format!("{}::{}", pkg_name, segs.join("::"));
    let mut mod_id = default_id;
    let mut imports = Vec::new();
    let mut symbols = BTreeMap::new();
    let mut is_async_module = false;
    let mut uses_generics = false;

    for (idx, raw) in source.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let line = raw.split("//").next().unwrap_or("").trim();
        if line.is_empty() { continue; }
        if line.starts_with("module ") && line.ends_with(';') {
            let declared = line[7..line.len() - 1].trim();
            if !declared.is_empty() {
                mod_id = declared.to_string();
            }
            continue;
        }
        if line.starts_with("use ") && line.ends_with(';') {
            let body = line[4..line.len() - 1].trim();
            let (path_part, alias) = if let Some((p, a)) = body.split_once(" as ") {
                (p.trim(), Some(a.trim().to_string()))
            } else {
                (body, None)
            };
            let parts: Vec<&str> = path_part.split("::").collect();
            if parts.len() >= 3 {
                let target_module = parts[..parts.len() - 1].join("::");
                let symbol = Some(parts[parts.len() - 1].to_string());
                imports.push(ImportDecl { target_module, symbol, alias, line: line_no });
            } else if parts.len() == 2 {
                imports.push(ImportDecl { target_module: path_part.to_string(), symbol: None, alias, line: line_no });
            }
            continue;
        }

        // Parse top-level visibility & exported item signature (for early-cutoff interface_hash!)
        let (vis, rest) = if let Some(r) = line.strip_prefix("pub(pkg) ") {
            (Visibility::PubPkg, r.trim())
        } else if let Some(r) = line.strip_prefix("pub ") {
            (Visibility::Public, r.trim())
        } else {
            (Visibility::Private, line)
        };

        if rest.starts_with("async fn ") {
            is_async_module = true;
            if let Some((name, sig)) = extract_decl_sig(&rest[9..], "async fn") {
                symbols.insert(name.clone(), ExportedSymbol { name, kind: "async_fn".into(), visibility: vis, signature: sig, line: line_no });
            }
        } else if let Some(after) = rest.strip_prefix("fn ") {
            if after.contains('<') && after.contains('>') { uses_generics = true; }
            if let Some((name, sig)) = extract_decl_sig(after, "fn") {
                symbols.insert(name.clone(), ExportedSymbol { name, kind: "fn".into(), visibility: vis, signature: sig, line: line_no });
            }
        } else if let Some(after) = rest.strip_prefix("struct ") {
            if after.contains('<') { uses_generics = true; }
            if let Some((name, sig)) = extract_decl_sig(after, "struct") {
                symbols.insert(name.clone(), ExportedSymbol { name, kind: "struct".into(), visibility: vis, signature: sig, line: line_no });
            }
        } else if let Some(after) = rest.strip_prefix("trait ") {
            uses_generics = true;
            if let Some((name, sig)) = extract_decl_sig(after, "trait") {
                symbols.insert(name.clone(), ExportedSymbol { name, kind: "trait".into(), visibility: vis, signature: sig, line: line_no });
            }
        } else if let Some(after) = rest.strip_prefix("enum ") {
            if after.contains('<') { uses_generics = true; }
            if let Some((name, sig)) = extract_decl_sig(after, "enum") {
                symbols.insert(name.clone(), ExportedSymbol { name, kind: "enum".into(), visibility: vis, signature: sig, line: line_no });
            }
        }
    }

    let source_hash = blake3_hex(source.as_bytes());
    // Interface hash captures ONLY public/pub(pkg) signatures (enabling early-cutoff incremental cache!)
    let mut iface_buf = format!("mod:{}\n", mod_id);
    for sym in symbols.values() {
        if sym.visibility != Visibility::Private {
            iface_buf.push_str(&format!("{:?}|{}|{}\n", sym.visibility, sym.kind, sym.signature));
        }
    }
    let interface_hash = blake3_hex(iface_buf.as_bytes());

    Ok(ModuleNode {
        id: mod_id,
        package: pkg_name.to_string(),
        file_path: fp.to_path_buf(),
        source,
        source_hash,
        interface_hash,
        imports,
        symbols,
        is_async_module,
        uses_generics,
    })
}

fn extract_decl_sig(after: &str, kind: &str) -> Option<(String, String)> {
    let header = after.split('{').next().unwrap_or(after).trim();
    let name: String = header
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        return None;
    }
    Some((name, format!("{} {}", kind, header)))
}
