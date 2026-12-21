// SPDX-License-Identifier: Apache-2.0
//! Acyclic DAG multi-module `import` resolver, symbol linker, and `< 15 ms` incremental
//! check cache (`VUR-Z-002`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::Instant;

use crate::ast::{ImportDecl, ImportSymbols, Item, Module};
use crate::diag::{Diagnostic, Span};
use crate::hir::HirModule;
use crate::lexer::lex;
use crate::mod_effect::vpkg::{verify_vpkg_capabilities, VpkgManifest};
use crate::parser::parse;
use crate::typeck::check_and_lower;
use crate::utf8_str::fnv1a64;

/// Source registry mapping canonical module paths (e.g. `"net::http"`) to Vuro source text.
#[derive(Debug, Clone, Default)]
pub struct ModuleSourceMap {
    modules: BTreeMap<String, String>,
    manifest: Option<VpkgManifest>,
}

impl ModuleSourceMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, module_path: impl Into<String>, source: impl Into<String>) {
        self.modules.insert(module_path.into(), source.into());
    }

    pub fn with_manifest(mut self, manifest: VpkgManifest) -> Self {
        self.manifest = Some(manifest);
        self
    }

    pub fn get(&self, module_path: &str) -> Option<&str> {
        self.modules.get(module_path).map(|s| s.as_str())
    }

    pub fn keys(&self) -> Vec<&str> {
        self.modules.keys().map(|s| s.as_str()).collect()
    }

    /// Resolve a namespace import `prefix` to either an exact module or all child modules `prefix::*`.
    pub fn resolve_import_targets(&self, target: &str, allow_prefix: bool) -> Vec<String> {
        if self.modules.contains_key(target) {
            return vec![target.to_string()];
        }
        if allow_prefix {
            let pfx = format!("{}::", target);
            let mut hits: Vec<String> = self
                .modules
                .keys()
                .filter(|k| k.starts_with(&pfx))
                .cloned()
                .collect();
            hits.sort();
            return hits;
        }
        Vec::new()
    }

    pub fn len(&self) -> usize {
        self.modules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    /// Load a `.vpkg` directory from disk (reading `package.vpkg` if present plus all `.vuro` files).
    pub fn load_dir(dir: &Path) -> Result<Self, Vec<Diagnostic>> {
        let mut map = Self::new();
        let pkg_file = dir.join("package.vpkg");
        if pkg_file.is_file() {
            let txt = fs::read_to_string(&pkg_file).map_err(|e| {
                vec![Diagnostic::new(
                    "E_VPKG_IO",
                    format!("failed to read {}: {}", pkg_file.display(), e),
                    Span::default(),
                    None,
                )]
            })?;
            map.manifest = Some(VpkgManifest::parse(&txt)?);
        }
        walk_vuro_dir(dir, dir, &mut map)?;
        Ok(map)
    }
}

fn walk_vuro_dir(root: &Path, dir: &Path, out: &mut ModuleSourceMap) -> Result<(), Vec<Diagnostic>> {
    let entries = fs::read_dir(dir).map_err(|e| {
        vec![Diagnostic::new("E_IMPORT_IO", format!("read_dir {}: {}", dir.display(), e), Span::default(), None)]
    })?;
    let mut paths: Vec<_> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            walk_vuro_dir(root, &p, out)?;
        } else if p.extension().and_then(|e| e.to_str()) == Some("vuro") {
            let src = fs::read_to_string(&p).map_err(|e| {
                vec![Diagnostic::new("E_IMPORT_IO", format!("read {}: {}", p.display(), e), Span::default(), None)]
            })?;
            let rel = p.strip_prefix(root).unwrap_or(&p);
            let stem_path = rel
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/")
                .split('/')
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("::");
            // Prefer declared `module a::b;` path if present, falling back to relative file path.
            let mod_key = extract_declared_module_name(&src).unwrap_or(stem_path);
            out.insert(mod_key, src);
        }
    }
    Ok(())
}

fn extract_declared_module_name(src: &str) -> Option<String> {
    for line in src.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("module ") {
            let body = rest.split(';').next()?.trim();
            if !body.is_empty() {
                return Some(body.to_string());
            }
        }
    }
    None
}

/// Output of resolving & compiling a multi-module acyclic DAG.
#[derive(Debug, Clone)]
pub struct ResolvedProgram {
    pub entry: String,
    pub topo_order: Vec<String>,
    pub hir: HirModule,
}

/// Resolve an acyclic multi-module DAG starting from `entry`, validate all imports,
/// detect import cycles with full cycle path diagnostics, link items in topological order,
/// verify `.vpkg` capability ceiling (if present), and lower into a verified `HirModule`.
pub fn resolve_and_compile_dag(
    entry: &str,
    sources: &ModuleSourceMap,
) -> Result<ResolvedProgram, Vec<Diagnostic>> {
    let mut parsed: BTreeMap<String, Module> = BTreeMap::new();
    let mut diags: Vec<Diagnostic> = Vec::new();
    let mut worklist = vec![entry.to_string()];
    let mut seen = BTreeSet::new();

    while let Some(mod_path) = worklist.pop() {
        if !seen.insert(mod_path.clone()) {
            continue;
        }
        let Some(src) = sources.get(&mod_path) else {
            diags.push(Diagnostic::new(
                "E_IMPORT_NOT_FOUND",
                format!("module `{}` not found in package or source map", mod_path),
                Span::default(),
                Some(format!("Add `{}` to `.vpkg` modules or verify the `import` path.", mod_path)),
            ));
            continue;
        };
        let toks = match lex(src) {
            Ok(t) => t,
            Err(mut ds) => {
                diags.append(&mut ds);
                continue;
            }
        };
        let ast = match parse(&toks) {
            Ok(m) => m,
            Err(mut ds) => {
                diags.append(&mut ds);
                continue;
            }
        };
        for imp in &ast.imports {
            let target = imp.path.join("::");
            let allow_pfx = matches!(imp.symbols, ImportSymbols::All);
            let resolved = sources.resolve_import_targets(&target, allow_pfx);
            if resolved.is_empty() {
                diags.push(Diagnostic::new(
                    "E_IMPORT_NOT_FOUND",
                    format!("cannot resolve `import {}` from module `{}`", target, mod_path),
                    imp.span,
                    Some(format!("Ensure module `{}` exists and is declared in `.vpkg` or `-I` search path.", target)),
                ));
            } else {
                for r in resolved {
                    if !seen.contains(&r) {
                        worklist.push(r);
                    }
                }
            }
        }
        parsed.insert(mod_path, ast);
    }

    if !diags.is_empty() {
        return Err(diags);
    }

    let topo_order = compute_acyclic_topo_order(entry, &parsed)?;

    // Validate imported symbol lists against exported items of each target module.
    validate_imported_symbols(&parsed, &mut diags);
    if !diags.is_empty() {
        return Err(diags);
    }

    let linked = link_modules_in_order(entry, &topo_order, &parsed);
    let hir = check_and_lower(&linked)?;

    if let Some(ref manifest) = sources.manifest {
        verify_vpkg_capabilities(manifest, &hir)?;
    }

    Ok(ResolvedProgram { entry: entry.to_string(), topo_order, hir })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Color {
    White,
    Gray,
    Black,
}

fn compute_acyclic_topo_order(
    entry: &str,
    parsed: &BTreeMap<String, Module>,
) -> Result<Vec<String>, Vec<Diagnostic>> {
    let mut color: BTreeMap<String, Color> =
        parsed.keys().map(|k| (k.clone(), Color::White)).collect();
    let mut stack: Vec<String> = Vec::new();
    let mut order: Vec<String> = Vec::new();
    let mut diags: Vec<Diagnostic> = Vec::new();

    fn dfs(
        node: &str,
        parsed: &BTreeMap<String, Module>,
        color: &mut BTreeMap<String, Color>,
        stack: &mut Vec<String>,
        order: &mut Vec<String>,
        diags: &mut Vec<Diagnostic>,
    ) {
        color.insert(node.to_string(), Color::Gray);
        stack.push(node.to_string());
        if let Some(m) = parsed.get(node) {
            for imp in &m.imports {
                let raw_target = imp.path.join("::");
                let targets: Vec<String> = if parsed.contains_key(&raw_target) {
                    vec![raw_target]
                } else if matches!(imp.symbols, ImportSymbols::All) {
                    let pfx = format!("{}::", raw_target);
                    parsed.keys().filter(|k| k.starts_with(&pfx)).cloned().collect()
                } else {
                    vec![raw_target]
                };
                for target in targets {
                match color.get(&target).copied().unwrap_or(Color::White) {
                    Color::Gray => {
                        let start_idx = stack.iter().position(|x| x == &target).unwrap_or(0);
                        let mut cycle: Vec<String> = stack[start_idx..].to_vec();
                        cycle.push(target.clone());
                        diags.push(Diagnostic::new(
                            "E_IMPORT_CYCLE",
                            format!("cyclic module import detected: {}", cycle.join(" -> ")),
                            imp.span,
                            Some("Extract shared types/functions into a lower-layer leaf module to keep imports strictly acyclic (DAG).".into()),
                        ));
                    }
                    Color::White => dfs(&target, parsed, color, stack, order, diags),
                    Color::Black => {}
                }
                }
            }
        }
        stack.pop();
        color.insert(node.to_string(), Color::Black);
        order.push(node.to_string());
    }

    dfs(entry, parsed, &mut color, &mut stack, &mut order, &mut diags);
    if diags.is_empty() {
        Ok(order)
    } else {
        Err(diags)
    }
}

fn module_defined_symbols(m: &Module) -> BTreeSet<String> {
    let mut syms = BTreeSet::new();
    for item in &m.items {
        match item {
            Item::Struct(s) => { syms.insert(s.name.clone()); }
            Item::Enum(e) => { syms.insert(e.name.clone()); }
            Item::Fn(f) => { syms.insert(f.name.clone()); }
            Item::ExternFn(ex) => { syms.insert(ex.name.clone()); }
            Item::Const(c) => { syms.insert(c.name.clone()); }
            Item::Trait(t) => { syms.insert(t.name.clone()); }
            Item::Impl(_) => {}
        }
    }
    syms
}

fn validate_imported_symbols(parsed: &BTreeMap<String, Module>, diags: &mut Vec<Diagnostic>) {
    let exports: BTreeMap<String, BTreeSet<String>> = parsed
        .iter()
        .map(|(k, m)| (k.clone(), module_defined_symbols(m)))
        .collect();
    for (mod_name, m) in parsed {
        for imp in &m.imports {
            let target = imp.path.join("::");
            if let ImportSymbols::Named(names) = &imp.symbols {
                let target_syms = exports.get(&target);
                for sym in names {
                    if !target_syms.map(|s| s.contains(sym)).unwrap_or(false) {
                        diags.push(Diagnostic::new(
                            "E_IMPORT_SYMBOL_NOT_FOUND",
                            format!(
                                "module `{}` imports unknown symbol `{}` from `{}`",
                                mod_name, sym, target
                            ),
                            imp.span,
                            Some(format!("Check exported items in `{}` or remove `{}` from import list.", target, sym)),
                        ));
                    }
                }
            }
        }
    }
}

fn link_modules_in_order(
    entry: &str,
    topo_order: &[String],
    parsed: &BTreeMap<String, Module>,
) -> Module {
    let mut merged_items = Vec::new();
    let mut merged_imports: Vec<ImportDecl> = Vec::new();
    let mut seen_structs = BTreeSet::new();
    let mut seen_enums = BTreeSet::new();
    let mut seen_fns = BTreeSet::new();
    let mut seen_externs = BTreeSet::new();
    let mut seen_consts = BTreeSet::new();
    let mut seen_traits = BTreeSet::new();

    for mod_name in topo_order {
        if let Some(m) = parsed.get(mod_name) {
            merged_imports.extend(m.imports.iter().cloned());
            for item in &m.items {
                match item {
                    Item::Struct(s) if seen_structs.insert(s.name.clone()) => merged_items.push(item.clone()),
                    Item::Enum(e) if seen_enums.insert(e.name.clone()) => merged_items.push(item.clone()),
                    Item::Fn(f) if seen_fns.insert(f.name.clone()) => merged_items.push(item.clone()),
                    Item::ExternFn(ex) if seen_externs.insert(ex.name.clone()) => merged_items.push(item.clone()),
                    Item::Const(c) if seen_consts.insert(c.name.clone()) => merged_items.push(item.clone()),
                    Item::Trait(t) if seen_traits.insert(t.name.clone()) => merged_items.push(item.clone()),
                    Item::Impl(_) => merged_items.push(item.clone()),
                    _ => {}
                }
            }
        }
    }

    let entry_parts: Vec<String> = entry.split("::").map(|s| s.to_string()).collect();
    Module {
        name: entry_parts,
        imports: merged_imports,
        items: merged_items,
        span: Span::default(),
    }
}

/// Cached per-module parse entry for `< 15 ms` incremental recompilation.
#[derive(Debug, Clone)]
struct CachedModule {
    content_hash: u64,
    ast: Module,
    _deps: Vec<String>,
}

/// Result of an incremental frontend check pass.
#[derive(Debug, Clone)]
pub struct IncrementalCheckResult {
    pub topo_order: Vec<String>,
    pub hir: HirModule,
    pub reparsed_modules: usize,
    pub cache_hits: usize,
    pub elapsed_us: u64,
}

/// Incremental multi-module frontend cache avoiding full re-lex/re-parse of unchanged modules.
#[derive(Debug, Default)]
pub struct IncrementalFrontend {
    sources: ModuleSourceMap,
    cache: BTreeMap<String, CachedModule>,
}

impl IncrementalFrontend {
    pub fn new(sources: ModuleSourceMap) -> Self {
        Self { sources, cache: BTreeMap::new() }
    }

    /// Update one module's source text; unchanged modules keep their parsed AST cache.
    pub fn update_module(&mut self, module_path: impl Into<String>, new_source: impl Into<String>) {
        let key = module_path.into();
        let src = new_source.into();
        let new_hash = fnv1a64(src.as_bytes());
        if let Some(existing) = self.cache.get(&key) {
            if existing.content_hash != new_hash {
                self.cache.remove(&key);
            }
        }
        self.sources.insert(key, src);
    }

    /// Incrementally check and lower `entry`, reparsing only dirty modules.
    pub fn check_incremental(&mut self, entry: &str) -> Result<IncrementalCheckResult, Vec<Diagnostic>> {
        let t0 = Instant::now();
        let mut parsed: BTreeMap<String, Module> = BTreeMap::new();
        let mut diags: Vec<Diagnostic> = Vec::new();
        let mut worklist = vec![entry.to_string()];
        let mut seen = BTreeSet::new();
        let mut reparsed_modules = 0usize;
        let mut cache_hits = 0usize;

        while let Some(mod_path) = worklist.pop() {
            if !seen.insert(mod_path.clone()) {
                continue;
            }
            let Some(src) = self.sources.get(&mod_path) else {
                diags.push(Diagnostic::new(
                    "E_IMPORT_NOT_FOUND",
                    format!("module `{}` not found", mod_path),
                    Span::default(),
                    None,
                ));
                continue;
            };
            let h = fnv1a64(src.as_bytes());
            let ast = if let Some(cached) = self.cache.get(&mod_path).filter(|c| c.content_hash == h) {
                cache_hits += 1;
                cached.ast.clone()
            } else {
                reparsed_modules += 1;
                let toks = match lex(src) {
                    Ok(t) => t,
                    Err(mut ds) => {
                        diags.append(&mut ds);
                        continue;
                    }
                };
                match parse(&toks) {
                    Ok(m) => {
                        let deps: Vec<String> = m.imports.iter().map(|i| i.path.join("::")).collect();
                        self.cache.insert(
                            mod_path.clone(),
                            CachedModule { content_hash: h, ast: m.clone(), _deps: deps },
                        );
                        m
                    }
                    Err(mut ds) => {
                        diags.append(&mut ds);
                        continue;
                    }
                }
            };
            for imp in &ast.imports {
                let target = imp.path.join("::");
                let allow_pfx = matches!(imp.symbols, ImportSymbols::All);
                let resolved = self.sources.resolve_import_targets(&target, allow_pfx);
                if resolved.is_empty() {
                    if !seen.contains(&target) { worklist.push(target); }
                } else {
                    for r in resolved {
                        if !seen.contains(&r) { worklist.push(r); }
                    }
                }
            }
            parsed.insert(mod_path, ast);
        }

        if !diags.is_empty() {
            return Err(diags);
        }

        let topo_order = compute_acyclic_topo_order(entry, &parsed)?;
        validate_imported_symbols(&parsed, &mut diags);
        if !diags.is_empty() {
            return Err(diags);
        }

        let linked = link_modules_in_order(entry, &topo_order, &parsed);
        let hir = check_and_lower(&linked)?;
        if let Some(ref manifest) = self.sources.manifest {
            verify_vpkg_capabilities(manifest, &hir)?;
        }

        Ok(IncrementalCheckResult {
            topo_order,
            hir,
            reparsed_modules,
            cache_hits,
            elapsed_us: t0.elapsed().as_micros() as u64,
        })
    }
}
