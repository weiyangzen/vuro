// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Incremental Multi-File Semantic Workspace Database (`WorkspaceDb`) integrating
//! `vuro_v20_modules_incr`, `vuro_v20_generics`, `vuro_v20_async`, and `vuro_v15_unified`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::lexer::{
    compute_line_offsets, is_keyword, is_prim_type, lex_vuro, line_col_to_offset, LexToken, TokKind,
};
use vuro_v15_unified::{Diagnostic, HirModule, HirStmt};
use vuro_v20_async::lower_async_source;
use vuro_v20_generics::{compile_v2_generics, parse_v2_module, MonomorphOutput, V2Item, V2Stmt};
use vuro_v20_modules_incr::{blake3_hex, parse_vuro_toml_file, Visibility};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspRange { pub start_line: u32, pub start_col: u32, pub end_line: u32, pub end_col: u32 }

impl LspRange {
    pub fn from_tok(t: &LexToken) -> Self {
        Self { start_line: t.line, start_col: t.col, end_line: t.end_line, end_col: t.end_col.max(t.col + 1) }
    }
    pub fn line_span(line: u32, col: u32, len: u32) -> Self {
        Self { start_line: line, start_col: col, end_line: line, end_col: col + len.max(1) }
    }
    pub fn contains(&self, line: u32, col: u32) -> bool {
        if line < self.start_line || line > self.end_line { return false; }
        if line == self.start_line && col < self.start_col { return false; }
        if line == self.end_line && col >= self.end_col { return false; }
        true
    }
    pub fn overlaps(&self, o: LspRange) -> bool {
        let a_b = self.end_line < o.start_line || (self.end_line == o.start_line && self.end_col < o.start_col);
        let b_a = o.end_line < self.start_line || (o.end_line == self.start_line && o.end_col < self.start_col);
        !(a_b || b_a)
    }
}

#[derive(Debug, Clone)]
pub struct LspDiag {
    pub code: String,
    pub severity: u8,
    pub range: LspRange,
    pub message: String,
    pub source: String,
    pub fix_hint: Option<String>,
    pub missing_symbol: Option<String>,
    pub missing_trait: Option<(String, String)>,
    pub target_fn_name: Option<String>,
}

impl LspDiag {
    pub fn error(code: &str, range: LspRange, msg: String, source: &str) -> Self {
        Self {
            code: code.into(), severity: 1, range, message: msg, source: source.into(),
            fix_hint: None, missing_symbol: None, missing_trait: None, target_fn_name: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymKind { Fn, AsyncFn, Struct, Enum, Trait, Method, Field, Signal, Derived, ExternFn, Param, Local }

#[derive(Debug, Clone)]
pub struct FieldInfo { pub name: String, pub ty: String, pub range: LspRange }

#[derive(Debug, Clone)]
pub struct SymbolDecl {
    pub name: String,
    pub kind: SymKind,
    pub visibility: Visibility,
    pub name_range: LspRange,
    pub decl_line: u32,
    pub signature: String,
    pub type_params: Vec<String>,
    pub trait_bounds: Vec<String>,
    pub effect: Option<String>,
    pub return_type: Option<String>,
    pub fields: Vec<FieldInfo>,
    pub doc_comment: Option<String>,
    pub owner_type: Option<String>,
    pub scope_start_byte: usize,
    pub scope_end_byte: usize,
}

impl SymbolDecl {
    fn base(name: String, kind: SymKind, vis: Visibility, range: LspRange, sig: String, s: usize, e: usize) -> Self {
        Self {
            decl_line: range.start_line, name, kind, visibility: vis, name_range: range, signature: sig,
            type_params: Vec::new(), trait_bounds: Vec::new(), effect: None, return_type: None,
            fields: Vec::new(), doc_comment: None, owner_type: None, scope_start_byte: s, scope_end_byte: e,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImportEntry {
    pub target_module: String,
    pub mod_range: LspRange,
    pub symbol: Option<String>,
    pub sym_range: Option<LspRange>,
    pub alias: Option<String>,
    pub alias_range: Option<LspRange>,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct InlayHintInfo { pub line: u32, pub col: u32, pub label: String, pub kind: u8, pub tooltip: String }

#[derive(Debug, Clone)]
pub struct DocEntry {
    pub uri: String,
    pub file_path: Option<PathBuf>,
    pub package_name: String,
    pub module_id: String,
    pub module_decl_range: Option<LspRange>,
    pub text: String,
    pub line_offsets: Vec<usize>,
    pub source_hash: String,
    pub interface_hash: String,
    pub tokens: Vec<LexToken>,
    pub imports: Vec<ImportEntry>,
    pub decls: Vec<SymbolDecl>,
    pub locals: Vec<SymbolDecl>,
    pub inferred_types: HashMap<(u32, String), String>,
    pub mono_specializations: HashMap<String, Vec<String>>,
    pub soa_info: HashMap<String, String>,
    pub inlay_hints: Vec<InlayHintInfo>,
    pub local_diags: Vec<LspDiag>,
    pub graph_diags: Vec<LspDiag>,
    pub is_open: bool,
}

impl DocEntry {
    pub fn all_diagnostics(&self) -> Vec<LspDiag> {
        let mut out = self.local_diags.clone();
        out.extend(self.graph_diags.iter().cloned());
        out
    }
    pub fn top_level_decl(&self, name: &str) -> Option<&SymbolDecl> {
        self.decls.iter().find(|d| d.name == name)
    }
    pub fn token_at(&self, line: u32, col: u32) -> Option<(usize, &LexToken)> {
        let idx = self.tokens.partition_point(|t| t.end_line < line);
        for (off, tok) in self.tokens[idx..].iter().enumerate() {
            if tok.line > line { break; }
            if LspRange::from_tok(tok).contains(line, col) { return Some((idx + off, tok)); }
        }
        None
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedTarget {
    pub uri: String,
    pub name: String,
    pub range: LspRange,
    pub is_local: bool,
    pub local_scope: Option<(usize, usize)>,
}

impl ResolvedTarget {
    fn global(uri: String, name: String, range: LspRange) -> Self {
        Self { uri, name, range, is_local: false, local_scope: None }
    }
}

pub struct WorkspaceDb {
    pub root_path: Option<PathBuf>,
    pub root_package: String,
    pub docs: BTreeMap<String, DocEntry>,
    pub mod_to_uri: BTreeMap<String, String>,
}

impl Default for WorkspaceDb { fn default() -> Self { Self::new() } }

impl WorkspaceDb {
    pub fn new() -> Self {
        Self { root_path: None, root_package: "main".into(), docs: BTreeMap::new(), mod_to_uri: BTreeMap::new() }
    }

    pub fn load_workspace_root(&mut self, root: &Path) {
        self.root_path = Some(root.to_path_buf());
        let mut pkg_roots = Vec::new();
        let manifest_path = root.join("vuro.toml");
        if let Ok(m) = parse_vuro_toml_file(&manifest_path) {
            self.root_package = m.name.clone();
            pkg_roots.push((root.to_path_buf(), m.name.clone()));
            for (dep_name, dep) in &m.dependencies {
                if let Some(rel) = &dep.path {
                    let dep_dir = root.join(rel);
                    let dep_pkg = parse_vuro_toml_file(&dep_dir.join("vuro.toml"))
                        .map(|dm| if dm.name.is_empty() { dep_name.clone() } else { dm.name })
                        .unwrap_or_else(|_| dep_name.clone());
                    pkg_roots.push((dep_dir, dep_pkg));
                }
            }
        } else {
            pkg_roots.push((root.to_path_buf(), self.root_package.clone()));
        }

        let mut loaded = Vec::new();
        for (pdir, pkg) in pkg_roots {
            let mut files = Vec::new();
            let src_dir = pdir.join("src");
            if src_dir.is_dir() { walk_vuro(&src_dir, &mut files); } else { walk_vuro(&pdir, &mut files); }
            files.sort();
            for fp in files {
                if let Ok(text) = fs::read_to_string(&fp) {
                    let uri = path_to_uri(&fp);
                    let def_mod = derive_module_id(&src_dir, &pkg, &fp);
                    let entry = parse_doc_fast(uri.clone(), Some(fp), pkg.clone(), def_mod, text, false);
                    self.mod_to_uri.insert(entry.module_id.clone(), uri.clone());
                    self.docs.insert(uri.clone(), entry);
                    loaded.push(uri);
                }
            }
        }
        for uri in loaded {
            let gd = self.compute_graph_diags(&uri);
            if let Some(d) = self.docs.get_mut(&uri) { d.graph_diags = gd; }
        }
    }

    pub fn upsert_document(&mut self, uri: String, text: String, is_open: bool) -> Vec<String> {
        let prev_iface = self.docs.get(&uri).map(|d| d.interface_hash.clone());
        let prev_mod = self.docs.get(&uri).map(|d| d.module_id.clone());
        let fp = uri_to_path(&uri);
        let pkg = self.docs.get(&uri).map(|d| d.package_name.clone()).unwrap_or_else(|| self.root_package.clone());
        let def_mod = fp.as_deref().map(|p| {
            let sd = self.root_path.as_deref().map(|r| r.join("src")).unwrap_or_else(|| p.parent().unwrap_or(Path::new(".")).to_path_buf());
            derive_module_id(&sd, &pkg, p)
        }).unwrap_or_else(|| format!("{}::untitled", pkg));

        let mut doc = parse_doc_fast(uri.clone(), fp, pkg, def_mod, text, is_open);
        if let Some(old) = prev_mod {
            if old != doc.module_id && self.mod_to_uri.get(&old).map(String::as_str) == Some(uri.as_str()) {
                self.mod_to_uri.remove(&old);
            }
        }
        let mod_id = doc.module_id.clone();
        self.mod_to_uri.insert(mod_id.clone(), uri.clone());

        let stubs = self.build_import_stubs(&doc);
        run_semantic_passes(&mut doc, &stubs);
        let new_iface = doc.interface_hash.clone();
        self.docs.insert(uri.clone(), doc);

        let gd = self.compute_graph_diags(&uri);
        let exports = collect_workspace_exports(&uri, &self.docs);
        if let Some(d) = self.docs.get_mut(&uri) {
            d.graph_diags = gd;
            enrich_unbound_import_hints(d, &exports);
        }

        let mut changed = vec![uri.clone()];
        if prev_iface.as_deref() != Some(new_iface.as_str()) {
            let deps: Vec<String> = self.docs.iter()
                .filter(|(u, d)| *u != &uri && d.imports.iter().any(|i| i.target_module == mod_id))
                .map(|(u, _)| u.clone()).collect();
            for dep_uri in deps {
                let dgd = self.compute_graph_diags(&dep_uri);
                if let Some(dd) = self.docs.get_mut(&dep_uri) {
                    dd.graph_diags = dgd;
                    if dd.is_open { changed.push(dep_uri); }
                }
            }
        }
        changed
    }

    pub fn apply_content_change(&mut self, uri: &str, range: Option<LspRange>, new_text: &str) -> Option<String> {
        let Some(r) = range else { return Some(new_text.into()); };
        let doc = self.docs.get(uri)?;
        let s0 = line_col_to_offset(&doc.text, &doc.line_offsets, r.start_line, r.start_col);
        let e0 = line_col_to_offset(&doc.text, &doc.line_offsets, r.end_line, r.end_col);
        let (s, e) = if s0 <= e0 { (s0, e0) } else { (e0, s0) };
        let mut out = String::with_capacity(doc.text.len() + new_text.len());
        out.push_str(&doc.text[..s]);
        out.push_str(new_text);
        out.push_str(&doc.text[e..]);
        Some(out)
    }

    pub fn close_document(&mut self, uri: &str) {
        if let Some(doc) = self.docs.get_mut(uri) {
            doc.is_open = false;
            if let Some(fp) = doc.file_path.clone() {
                if let Ok(disk) = fs::read_to_string(&fp) {
                    *doc = parse_doc_fast(uri.into(), Some(fp), doc.package_name.clone(), doc.module_id.clone(), disk, false);
                }
            }
        }
    }

    fn build_import_stubs(&self, doc: &DocEntry) -> String {
        let (mut stubs, mut seen) = (String::new(), HashSet::new());
        for imp in &doc.imports {
            let Some(t_doc) = self.mod_to_uri.get(&imp.target_module).and_then(|u| self.docs.get(u)) else { continue; };
            let Some(sym) = &imp.symbol else { continue; };
            let local = imp.alias.as_deref().unwrap_or(sym.as_str());
            if !seen.insert(local.to_string()) { continue; }
            let Some(decl) = t_doc.top_level_decl(sym) else { continue; };
            match decl.kind {
                SymKind::Fn | SymKind::AsyncFn => if let Some(st) = make_fn_stub(decl, local) { stubs.push_str(&st); stubs.push('\n'); }
                SymKind::Struct => {
                    let fs: Vec<String> = decl.fields.iter().map(|f| format!("{}: {}", f.name, f.ty)).collect();
                    let tps = if decl.type_params.is_empty() { String::new() } else { format!("<{}>", decl.type_params.join(", ")) };
                    stubs.push_str(&format!("struct {}{} {{ {} }}\n", local, tps, fs.join(", ")));
                }
                _ => {}
            }
        }
        stubs
    }

    fn compute_graph_diags(&self, uri: &str) -> Vec<LspDiag> {
        let Some(doc) = self.docs.get(uri) else { return Vec::new(); };
        let mut out = Vec::new();
        for imp in &doc.imports {
            let Some(t_doc) = self.mod_to_uri.get(&imp.target_module).and_then(|u| self.docs.get(u)) else {
                let mut d = LspDiag::error("E_UNBOUND_IMPORT", imp.mod_range, format!("module `{}` imports unknown module `{}`", doc.module_id, imp.target_module), "vuro-lsp");
                d.missing_symbol = imp.symbol.clone();
                out.push(d);
                continue;
            };
            if let Some(sym) = &imp.symbol {
                let sr = imp.sym_range.unwrap_or(imp.mod_range);
                match t_doc.top_level_decl(sym) {
                    None => {
                        let mut d = LspDiag::error("E_UNBOUND_IMPORT", sr, format!("module `{}` does not define symbol `{}`", t_doc.module_id, sym), "vuro-lsp");
                        d.missing_symbol = Some(sym.clone());
                        out.push(d);
                    }
                    Some(decl) => {
                        let ok = match decl.visibility {
                            Visibility::Public => true,
                            Visibility::PubPkg => doc.package_name == t_doc.package_name,
                            Visibility::Private => doc.module_id == t_doc.module_id,
                        };
                        if !ok {
                            let mut d = LspDiag::error("E_VISIBILITY_DENIED", sr, format!("symbol `{}::{}` has `{:?}` visibility and cannot be imported by `{}`", t_doc.module_id, sym, decl.visibility, doc.module_id), "vuro-lsp");
                            d.fix_hint = Some(format!("Mark `{}` as `pub` in `{}`.", sym, t_doc.module_id));
                            out.push(d);
                        }
                    }
                }
            }
        }
        if let Some(cycle) = self.find_cycle_from(&doc.module_id) {
            let r = doc.imports.first().map(|i| i.mod_range).or(doc.module_decl_range).unwrap_or_else(|| LspRange::line_span(0, 0, 1));
            let mut d = LspDiag::error("E_IMPORT_CYCLE", r, format!("cyclic module dependency detected: {}", cycle.join(" -> ")), "vuro-lsp");
            d.fix_hint = Some("Extract shared declarations into an acyclic leaf module.".into());
            out.push(d);
        }
        out
    }

    fn find_cycle_from(&self, start: &str) -> Option<Vec<String>> {
        let (mut color, mut stack) = (HashMap::new(), Vec::new());
        self.dfs_cycle(start, &mut color, &mut stack)
    }

    fn dfs_cycle(&self, u: &str, color: &mut HashMap<String, u8>, stack: &mut Vec<String>) -> Option<Vec<String>> {
        color.insert(u.into(), 1);
        stack.push(u.into());
        if let Some(doc) = self.mod_to_uri.get(u).and_then(|uri| self.docs.get(uri)) {
            let mut deps: Vec<&str> = doc.imports.iter().map(|i| i.target_module.as_str()).collect();
            deps.sort_unstable();
            deps.dedup();
            for v in deps {
                match color.get(v).copied().unwrap_or(0) {
                    1 => {
                        let pos = stack.iter().position(|x| x == v).unwrap_or(0);
                        let mut cyc = stack[pos..].to_vec();
                        cyc.push(v.into());
                        return Some(cyc);
                    }
                    0 => if let Some(c) = self.dfs_cycle(v, color, stack) { return Some(c); }
                    _ => {}
                }
            }
        }
        stack.pop();
        color.insert(u.into(), 2);
        None
    }

    pub fn resolve_symbol_at(&self, uri: &str, line: u32, col: u32) -> Option<ResolvedTarget> {
        let doc = self.docs.get(uri)?;
        let (tok_idx, tok) = doc.token_at(line, col)?;

        // 1. Cursor inside `use pkg::mod::sym [as alias];`
        for imp in &doc.imports {
            if imp.line != line { continue; }
            let Some(t_uri) = self.mod_to_uri.get(&imp.target_module) else { continue; };
            let Some(t_doc) = self.docs.get(t_uri) else { continue; };
            if imp.sym_range.map_or(false, |r| r.contains(line, col)) || imp.alias_range.map_or(false, |r| r.contains(line, col)) {
                if let Some(d) = imp.symbol.as_deref().and_then(|s| t_doc.top_level_decl(s)) {
                    return Some(ResolvedTarget::global(t_uri.clone(), d.name.clone(), d.name_range));
                }
            }
            if imp.mod_range.contains(line, col) {
                let r = t_doc.module_decl_range.unwrap_or_else(|| LspRange::line_span(0, 0, 1));
                return Some(ResolvedTarget::global(t_uri.clone(), t_doc.module_id.clone(), r));
            }
        }

        if !matches!(tok.kind, TokKind::Ident | TokKind::ContainerType) { return None; }
        let name = tok.text.as_str();

        // 2. Qualified `pkg::mod::sym`
        if tok_idx >= 2 && doc.tokens[tok_idx - 1].kind == TokKind::ColonColon {
            let prefix = collect_path_prefix(&doc.tokens, tok_idx - 2);
            if let Some(t_uri) = self.mod_to_uri.get(&prefix) {
                if let Some(d) = self.docs.get(t_uri).and_then(|td| td.top_level_decl(name)) {
                    return Some(ResolvedTarget::global(t_uri.clone(), d.name.clone(), d.name_range));
                }
            }
        }

        // 3. Member access `obj.field` / `obj.method`
        if tok_idx >= 2 && doc.tokens[tok_idx - 1].text == "." {
            if let Some(rty) = self.infer_receiver_type(doc, tok_idx - 2) {
                let base = strip_type_args(&rty);
                if let Some((su, fi)) = self.find_struct_decl(doc, base).and_then(|(u, sd)| sd.fields.iter().find(|f| f.name == name).map(|f| (u, f.clone()))) {
                    return Some(ResolvedTarget::global(su, fi.name, fi.range));
                }
                if let Some((mu, md)) = self.find_method_decl(doc, base, name) {
                    return Some(ResolvedTarget::global(mu, md.name, md.name_range));
                }
            }
        }

        // 4. Local binding / param
        for loc in doc.locals.iter().rev() {
            if loc.name == name && tok.start >= loc.scope_start_byte && tok.end <= loc.scope_end_byte {
                return Some(ResolvedTarget {
                    uri: uri.into(), name: loc.name.clone(), range: loc.name_range,
                    is_local: true, local_scope: Some((loc.scope_start_byte, loc.scope_end_byte)),
                });
            }
        }

        // 5. Same-module top-level decl
        if let Some(d) = doc.top_level_decl(name) {
            return Some(ResolvedTarget::global(uri.into(), d.name.clone(), d.name_range));
        }

        // 6. Imported symbol (`use pkg::mod::sym [as alias];`)
        for imp in &doc.imports {
            if imp.alias.as_deref().or(imp.symbol.as_deref()) == Some(name) {
                if let Some(t_uri) = self.mod_to_uri.get(&imp.target_module) {
                    if let Some(d) = self.docs.get(t_uri).and_then(|td| imp.symbol.as_deref().and_then(|s| td.top_level_decl(s))) {
                        return Some(ResolvedTarget::global(t_uri.clone(), d.name.clone(), d.name_range));
                    }
                }
            }
        }
        None
    }

    pub fn infer_receiver_type(&self, doc: &DocEntry, tok_idx: usize) -> Option<String> {
        let tok = doc.tokens.get(tok_idx)?;
        if tok.kind != TokKind::Ident { return None; }
        let name = tok.text.as_str();
        for loc in doc.locals.iter().rev() {
            if loc.name == name && tok.start >= loc.scope_start_byte && tok.end <= loc.scope_end_byte {
                if let Some(rt) = &loc.return_type { if !rt.is_empty() { return Some(rt.clone()); } }
                if let Some(inf) = doc.inferred_types.get(&(loc.decl_line, loc.name.clone())) { return Some(inf.clone()); }
            }
        }
        if name == "self" {
            for d in &doc.decls {
                if d.kind == SymKind::Method && tok.start >= d.scope_start_byte && tok.end <= d.scope_end_byte {
                    return d.owner_type.clone();
                }
            }
        }
        doc.top_level_decl(name).and_then(|d| d.return_type.clone())
    }

    pub fn find_struct_decl<'a>(&'a self, cur_doc: &'a DocEntry, struct_name: &str) -> Option<(String, &'a SymbolDecl)> {
        let base = strip_type_args(struct_name);
        let lookup = if base == "Table" { extract_inner_type_arg(struct_name).map(strip_type_args).unwrap_or(base) } else { base };
        if let Some(d) = cur_doc.decls.iter().find(|d| d.kind == SymKind::Struct && d.name == lookup) {
            return Some((cur_doc.uri.clone(), d));
        }
        for imp in &cur_doc.imports {
            if imp.alias.as_deref().or(imp.symbol.as_deref()) == Some(lookup) {
                if let Some(tu) = self.mod_to_uri.get(&imp.target_module) {
                    if let Some(d) = self.docs.get(tu).and_then(|td| imp.symbol.as_deref().and_then(|s| td.decls.iter().find(|x| x.kind == SymKind::Struct && x.name == s))) {
                        return Some((tu.clone(), d));
                    }
                }
            }
        }
        self.docs.iter().find_map(|(u, d)| d.decls.iter().find(|x| x.kind == SymKind::Struct && x.name == lookup).map(|sd| (u.clone(), sd)))
    }

    pub fn find_method_decl(&self, cur_doc: &DocEntry, ty_name: &str, method: &str) -> Option<(String, SymbolDecl)> {
        let base = strip_type_args(ty_name);
        if let Some(d) = cur_doc.decls.iter().find(|d| d.kind == SymKind::Method && d.name == method && d.owner_type.as_deref().map(strip_type_args) == Some(base)) {
            return Some((cur_doc.uri.clone(), d.clone()));
        }
        self.docs.iter().find_map(|(u, doc)| {
            doc.decls.iter().find(|d| d.kind == SymKind::Method && d.name == method && d.owner_type.as_deref().map(strip_type_args) == Some(base)).map(|d| (u.clone(), d.clone()))
        })
    }

    pub fn methods_for_type<'a>(&'a self, cur_doc: &'a DocEntry, ty_name: &str) -> Vec<&'a SymbolDecl> {
        let base = strip_type_args(ty_name);
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        for doc in std::iter::once(cur_doc).chain(self.docs.values()) {
            for d in &doc.decls {
                if d.kind == SymKind::Method && d.owner_type.as_deref().map(strip_type_args) == Some(base) && seen.insert(d.name.as_str()) {
                    out.push(d);
                }
            }
        }
        out
    }

    pub fn find_all_references(&self, target: &ResolvedTarget, include_decl: bool) -> Vec<(String, LspRange)> {
        let mut refs = Vec::new();
        if target.is_local {
            if let (Some(doc), Some((s, e))) = (self.docs.get(&target.uri), target.local_scope) {
                for tok in &doc.tokens {
                    if tok.kind == TokKind::Ident && tok.text == target.name && tok.start >= s && tok.end <= e {
                        let r = LspRange::from_tok(tok);
                        if include_decl || r != target.range { refs.push((target.uri.clone(), r)); }
                    }
                }
            }
            return refs;
        }
        let Some(def_doc) = self.docs.get(&target.uri) else { return refs; };
        let def_mod = def_doc.module_id.as_str();
        for (uri, doc) in &self.docs {
            let is_def = uri == &target.uri;
            let mut imported_as: Option<Option<String>> = None;
            for imp in &doc.imports {
                if imp.target_module == def_mod && imp.symbol.as_deref() == Some(target.name.as_str()) {
                    if let Some(sr) = imp.sym_range { refs.push((uri.clone(), sr)); }
                    imported_as = Some(imp.alias.clone());
                }
            }
            let unqualified_ok = is_def || matches!(imported_as, Some(None));
            for (i, tok) in doc.tokens.iter().enumerate() {
                if tok.kind != TokKind::Ident || tok.text != target.name { continue; }
                let r = LspRange::from_tok(tok);
                if doc.imports.iter().any(|imp| imp.line == tok.line) { continue; }
                if is_def && r == target.range { if include_decl { refs.push((uri.clone(), r)); } continue; }
                if i >= 2 && doc.tokens[i - 1].kind == TokKind::ColonColon && collect_path_prefix(&doc.tokens, i - 2) == def_mod {
                    refs.push((uri.clone(), r)); continue;
                }
                if (i >= 1 && doc.tokens[i - 1].text == ".") || doc.locals.iter().any(|l| l.name == tok.text && tok.start >= l.scope_start_byte && tok.end <= l.scope_end_byte) {
                    continue;
                }
                if unqualified_ok { refs.push((uri.clone(), r)); }
            }
        }
        refs.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.start_line.cmp(&b.1.start_line)).then(a.1.start_col.cmp(&b.1.start_col)));
        refs.dedup();
        refs
    }
}

fn collect_path_prefix(tokens: &[LexToken], mut idx: usize) -> String {
    let mut parts = Vec::new();
    while let Some(t) = tokens.get(idx) {
        if !matches!(t.kind, TokKind::Ident | TokKind::Keyword) { break; }
        parts.push(t.text.as_str());
        if idx >= 2 && tokens[idx - 1].kind == TokKind::ColonColon { idx -= 2; } else { break; }
    }
    parts.reverse();
    parts.join("::")
}

pub fn strip_type_args(ty: &str) -> &str { ty.split('<').next().unwrap_or(ty).trim() }
pub fn extract_inner_type_arg(ty: &str) -> Option<&str> {
    let (s, e) = (ty.find('<')? + 1, ty.rfind('>')?);
    if e > s { Some(ty[s..e].trim()) } else { None }
}

fn walk_vuro(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return; };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let n = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
            if !n.starts_with('.') && n != "target" && n != "node_modules" { walk_vuro(&p, out); }
        } else if p.extension().and_then(|e| e.to_str()) == Some("vuro") {
            out.push(p);
        }
    }
}

fn derive_module_id(src_dir: &Path, pkg_name: &str, fp: &Path) -> String {
    let rel = fp.strip_prefix(src_dir).unwrap_or(fp);
    let mut segs: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into()).collect();
    if let Some(last) = segs.last_mut() { if let Some(st) = last.strip_suffix(".vuro") { *last = st.into(); } }
    if segs.last().map(String::as_str) == Some("mod") && segs.len() > 1 { segs.pop(); }
    format!("{}::{}", pkg_name, segs.join("::"))
}

pub fn path_to_uri(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/").replace(' ', "%20");
    if s.starts_with('/') { format!("file://{}", s) } else { format!("file:///{}", s) }
}

pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    uri.strip_prefix("file://").map(|r| PathBuf::from(r.replace("%20", " ")))
}

fn parse_doc_fast(uri: String, file_path: Option<PathBuf>, package_name: String, default_mod_id: String, text: String, is_open: bool) -> DocEntry {
    let line_offsets = compute_line_offsets(&text);
    let source_hash = blake3_hex(text.as_bytes());
    let tokens = lex_vuro(&text);
    let (mut module_id, mut module_decl_range) = (default_mod_id, None);
    let (mut imports, mut decls, mut locals) = (Vec::new(), Vec::new(), Vec::new());
    let code: Vec<usize> = tokens.iter().enumerate()
        .filter(|(_, t)| !matches!(t.kind, TokKind::Comment | TokKind::DocComment)).map(|(i, _)| i).collect();

    let (mut ci, mut depth, mut impl_owner, mut impl_depth) = (0usize, 0usize, None::<String>, None::<usize>);
    while ci < code.len() {
        let ti = code[ci];
        let tok = &tokens[ti];
        if tok.text == "{" { depth += 1; ci += 1; continue; }
        if tok.text == "}" {
            depth = depth.saturating_sub(1);
            if impl_depth == Some(depth) { impl_owner = None; impl_depth = None; }
            ci += 1; continue;
        }
        if depth == 0 && tok.text == "module" {
            let (mut segs, mut k) = (Vec::new(), ci + 1);
            let st = code.get(k).map(|&i| &tokens[i]);
            let mut et = st;
            while k < code.len() {
                let t = &tokens[code[k]];
                if t.text == ";" { k += 1; break; }
                if t.kind == TokKind::ColonColon { k += 1; continue; }
                if matches!(t.kind, TokKind::Ident | TokKind::Keyword) { segs.push(t.text.clone()); et = Some(t); k += 1; } else { break; }
            }
            if !segs.is_empty() {
                module_id = segs.join("::");
                if let (Some(a), Some(b)) = (st, et) {
                    module_decl_range = Some(LspRange { start_line: a.line, start_col: a.col, end_line: b.end_line, end_col: b.end_col });
                }
            }
            ci = k; continue;
        }
        if depth == 0 && tok.text == "use" {
            let (line, mut segs, mut alias, mut k) = (tok.line, Vec::new(), None, ci + 1);
            while k < code.len() {
                let t = &tokens[code[k]];
                if t.text == ";" { k += 1; break; }
                if t.text == "as" {
                    if let Some(&ai) = code.get(k + 1) { alias = Some((tokens[ai].text.clone(), LspRange::from_tok(&tokens[ai]))); k += 2; continue; }
                }
                if t.kind == TokKind::ColonColon { k += 1; continue; }
                if matches!(t.kind, TokKind::Ident | TokKind::Keyword | TokKind::ContainerType) { segs.push(t); k += 1; } else { break; }
            }
            if segs.len() >= 3 {
                let m = &segs[..segs.len() - 1];
                let s = segs[segs.len() - 1];
                imports.push(ImportEntry {
                    target_module: m.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join("::"),
                    mod_range: LspRange { start_line: m[0].line, start_col: m[0].col, end_line: m.last().unwrap().end_line, end_col: m.last().unwrap().end_col },
                    symbol: Some(s.text.clone()), sym_range: Some(LspRange::from_tok(s)),
                    alias: alias.as_ref().map(|a| a.0.clone()), alias_range: alias.as_ref().map(|a| a.1), line,
                });
            } else if segs.len() == 2 {
                imports.push(ImportEntry {
                    target_module: format!("{}::{}", segs[0].text, segs[1].text),
                    mod_range: LspRange { start_line: segs[0].line, start_col: segs[0].col, end_line: segs[1].end_line, end_col: segs[1].end_col },
                    symbol: None, sym_range: None,
                    alias: alias.as_ref().map(|a| a.0.clone()), alias_range: alias.as_ref().map(|a| a.1), line,
                });
            }
            ci = k; continue;
        }
        if depth == 0 || impl_owner.is_some() {
            let doc_c = collect_preceding_doc_comment(&tokens, ti);
            let (mut k, mut vis) = (ci, Visibility::Private);
            if tokens[code[k]].text == "pub" {
                vis = Visibility::Public; k += 1;
                if k + 2 < code.len() && tokens[code[k]].text == "(" && tokens[code[k + 1]].text == "pkg" && tokens[code[k + 2]].text == ")" {
                    vis = Visibility::PubPkg; k += 3;
                }
            }
            if k >= code.len() { break; }
            let kw = tokens[code[k]].text.as_str();
            if depth == 0 && kw == "impl" {
                if let Some((owner, nxt)) = parse_impl_header(&tokens, &code, k) {
                    impl_owner = Some(owner); impl_depth = Some(depth); ci = nxt; continue;
                }
            } else if kw == "fn" || (kw == "async" && k + 1 < code.len() && tokens[code[k + 1]].text == "fn") {
                let is_a = kw == "async";
                if let Some((d, ls, nxt)) = parse_fn_decl(&tokens, &code, if is_a { k + 1 } else { k }, is_a, vis, doc_c, impl_owner.clone(), text.len()) {
                    decls.push(d); locals.extend(ls); ci = nxt; continue;
                }
            } else if depth == 0 && kw == "struct" {
                if let Some((d, nxt)) = parse_struct_decl(&tokens, &code, k, vis, doc_c) { decls.push(d); ci = nxt; continue; }
            } else if depth == 0 && (kw == "enum" || kw == "trait") {
                let sk = if kw == "enum" { SymKind::Enum } else { SymKind::Trait };
                if let Some((d, nxt)) = parse_simple_item(&tokens, &code, k, sk, vis, doc_c) { decls.push(d); ci = nxt; continue; }
            } else if depth == 0 && (kw == "signal" || kw == "derived") {
                if let Some((d, nxt)) = parse_signal_decl(&tokens, &code, k, kw == "signal", vis, doc_c) { decls.push(d); ci = nxt; continue; }
            }
        }
        ci += 1;
    }

    let mut iface = format!("mod:{}\n", module_id);
    let mut pubs: Vec<&SymbolDecl> = decls.iter().filter(|d| d.visibility != Visibility::Private && d.owner_type.is_none()).collect();
    pubs.sort_by(|a, b| a.name.cmp(&b.name));
    for d in pubs { iface.push_str(&format!("{:?}|{:?}|{}\n", d.visibility, d.kind, d.signature)); }
    let interface_hash = blake3_hex(iface.as_bytes());

    DocEntry {
        uri, file_path, package_name, module_id, module_decl_range, text, line_offsets, source_hash, interface_hash,
        tokens, imports, decls, locals, inferred_types: HashMap::new(), mono_specializations: HashMap::new(),
        soa_info: HashMap::new(), inlay_hints: Vec::new(), local_diags: Vec::new(), graph_diags: Vec::new(), is_open,
    }
}

fn collect_preceding_doc_comment(tokens: &[LexToken], idx: usize) -> Option<String> {
    let (mut lines, mut expect, mut j) = (Vec::new(), tokens[idx].line, idx);
    while j > 0 {
        j -= 1;
        let t = &tokens[j];
        if t.kind == TokKind::At || matches!(t.text.as_str(), "pub" | "pkg" | "(" | ")") { expect = t.line; continue; }
        if t.kind == TokKind::DocComment && t.text.starts_with("///") && t.line + 1 >= expect {
            lines.push(t.text.trim_start_matches("///").trim().to_string());
            expect = t.line;
        } else { break; }
    }
    if lines.is_empty() { None } else { lines.reverse(); Some(lines.join("\n")) }
}

fn parse_impl_header(tokens: &[LexToken], code: &[usize], k: usize) -> Option<(String, usize)> {
    let mut i = k + 1;
    if i < code.len() && tokens[code[i]].text == "<" { i = skip_angles(tokens, code, i); }
    let first = read_type_text(tokens, code, &mut i)?;
    let owner = if i < code.len() && tokens[code[i]].text == "for" { i += 1; read_type_text(tokens, code, &mut i).unwrap_or(first) } else { first };
    while i < code.len() && tokens[code[i]].text != "{" { i += 1; }
    Some((owner, i))
}

#[allow(clippy::too_many_arguments)]
fn parse_fn_decl(
    tokens: &[LexToken], code: &[usize], fn_ci: usize, is_async: bool, vis: Visibility,
    doc_comment: Option<String>, owner_type: Option<String>, file_len: usize,
) -> Option<(SymbolDecl, Vec<SymbolDecl>, usize)> {
    let nt = &tokens[*code.get(fn_ci + 1)?];
    if nt.kind != TokKind::Ident { return None; }
    let (mut i, mut tps, mut bounds) = (fn_ci + 2, Vec::new(), Vec::new());
    if i < code.len() && tokens[code[i]].text == "<" {
        let end = skip_angles(tokens, code, i);
        for p in join_tokens(tokens, &code[i + 1..end.saturating_sub(1)]).split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((tp, b)) = p.split_once(':') { tps.push(tp.trim().into()); bounds.push(format!("{}: {}", tp.trim(), b.trim())); }
            else { tps.push(p.into()); }
        }
        i = end;
    }
    let (mut params_out, mut param_strs) = (Vec::new(), Vec::new());
    if i < code.len() && tokens[code[i]].text == "(" {
        let p_end = skip_balanced(tokens, code, i, "(", ")");
        let mut p = i + 1;
        while p < p_end.saturating_sub(1) {
            let (mut io, mut mt) = (false, false);
            if tokens[code[p]].text == "inout" { io = true; p += 1; }
            if p < p_end && tokens[code[p]].text == "mut" { mt = true; p += 1; }
            if p >= p_end.saturating_sub(1) { break; }
            let pt = &tokens[code[p]];
            if pt.text == "self" {
                param_strs.push("self".into()); p += 1;
                if p < p_end && tokens[code[p]].text == "," { p += 1; }
                continue;
            }
            let (pname, prange) = (pt.text.clone(), LspRange::from_tok(pt));
            p += 1;
            let mut pty = String::new();
            if p < p_end && tokens[code[p]].text == ":" { p += 1; if let Some(t) = read_type_text(tokens, code, &mut p) { pty = t; } }
            param_strs.push(format!("{}{}: {}", if io { "inout " } else if mt { "mut " } else { "" }, pname, pty));
            params_out.push((pname, pty, prange));
            while p < p_end.saturating_sub(1) && tokens[code[p]].text != "," { p += 1; }
            if p < p_end && tokens[code[p]].text == "," { p += 1; }
        }
        i = p_end;
    }
    let mut ret = Some("void".to_string());
    if i < code.len() && tokens[code[i]].kind == TokKind::Arrow { i += 1; if let Some(rt) = read_type_text(tokens, code, &mut i) { ret = Some(rt); } }
    let mut effect = if is_async { Some("async".into()) } else { None };
    while i < code.len() && !matches!(tokens[code[i]].text.as_str(), "{" | ";") {
        if tokens[code[i]].text == "effect" && i + 1 < code.len() && tokens[code[i + 1]].text == "(" {
            let e_end = skip_balanced(tokens, code, i + 1, "(", ")");
            effect = Some(join_tokens(tokens, &code[i + 2..e_end.saturating_sub(1)]));
            i = e_end; continue;
        }
        if tokens[code[i]].text == "where" {
            let ws = i + 1;
            let mut we = ws;
            while we < code.len() && !matches!(tokens[code[we]].text.as_str(), "{" | ";") { we += 1; }
            let w = join_tokens(tokens, &code[ws..we]);
            if !w.is_empty() { bounds.push(w); }
            i = we; continue;
        }
        i += 1;
    }
    let (sc_s, mut sc_e, mut fn_locals) = (tokens[code[fn_ci]].start, file_len, Vec::new());
    let next_ci = if i < code.len() && tokens[code[i]].text == "{" {
        let be = skip_balanced(tokens, code, i, "{", "}");
        sc_e = tokens[code[be.saturating_sub(1)]].end;
        let mut b = i + 1;
        while b < be.saturating_sub(1) {
            if tokens[code[b]].text == "let" {
                let mut l = b + 1;
                if l < be && tokens[code[l]].text == "mut" { l += 1; }
                if l < be && tokens[code[l]].kind == TokKind::Ident {
                    let vt = &tokens[code[l]];
                    let (vname, vr) = (vt.text.clone(), LspRange::from_tok(vt));
                    l += 1;
                    let mut vty = if l < be && tokens[code[l]].text == ":" { l += 1; read_type_text(tokens, code, &mut l) } else { None };
                    if vty.is_none() && l < be && tokens[code[l]].text == "=" { vty = guess_rhs_type(tokens, code, l + 1, be); }
                    let mut ld = SymbolDecl::base(vname.clone(), SymKind::Local, Visibility::Private, vr, format!("let {}: {}", vname, vty.as_deref().unwrap_or("<inferred>")), sc_s, sc_e);
                    ld.return_type = vty;
                    fn_locals.push(ld);
                }
            }
            b += 1;
        }
        be
    } else { (i + 1).min(code.len()) };

    for (pn, pt, pr) in params_out {
        let mut pd = SymbolDecl::base(pn.clone(), SymKind::Param, Visibility::Private, pr, format!("{}: {}", pn, pt), sc_s, sc_e);
        pd.return_type = if pt.is_empty() { None } else { Some(pt) };
        fn_locals.push(pd);
    }
    let tp_s = if tps.is_empty() { String::new() } else { format!("<{}>", tps.join(", ")) };
    let eff_s = effect.as_ref().map(|e| format!(" effect({})", e)).unwrap_or_default();
    let wh_s = if bounds.is_empty() { String::new() } else { format!(" where {}", bounds.join(", ")) };
    let sig = format!("{}fn {}{}({}) -> {}{}{}", if is_async { "async " } else { "" }, nt.text, tp_s, param_strs.join(", "), ret.as_deref().unwrap_or("void"), eff_s, wh_s);
    let kind = if owner_type.is_some() { SymKind::Method } else if is_async { SymKind::AsyncFn } else { SymKind::Fn };
    let mut decl = SymbolDecl::base(nt.text.clone(), kind, vis, LspRange::from_tok(nt), sig, sc_s, sc_e);
    decl.type_params = tps; decl.trait_bounds = bounds; decl.effect = effect;
    decl.return_type = ret; decl.doc_comment = doc_comment; decl.owner_type = owner_type;
    Some((decl, fn_locals, next_ci))
}

fn parse_struct_decl(tokens: &[LexToken], code: &[usize], k: usize, vis: Visibility, doc_c: Option<String>) -> Option<(SymbolDecl, usize)> {
    let nt = &tokens[*code.get(k + 1)?];
    if nt.kind != TokKind::Ident { return None; }
    let (mut i, mut tps, mut bounds) = (k + 2, Vec::new(), Vec::new());
    if i < code.len() && tokens[code[i]].text == "<" {
        let end = skip_angles(tokens, code, i);
        for p in join_tokens(tokens, &code[i + 1..end.saturating_sub(1)]).split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((tp, b)) = p.split_once(':') { tps.push(tp.trim().into()); bounds.push(format!("{}: {}", tp.trim(), b.trim())); }
            else { tps.push(p.into()); }
        }
        i = end;
    }
    while i < code.len() && !matches!(tokens[code[i]].text.as_str(), "{" | ";") { i += 1; }
    let mut fields = Vec::new();
    let nxt = if i < code.len() && tokens[code[i]].text == "{" {
        let end = skip_balanced(tokens, code, i, "{", "}");
        let mut f = i + 1;
        while f < end.saturating_sub(1) {
            if tokens[code[f]].text == "pub" { f += 1; }
            if f >= end.saturating_sub(1) { break; }
            let ft = &tokens[code[f]];
            if ft.kind == TokKind::Ident && f + 1 < end && tokens[code[f + 1]].text == ":" {
                let (fn_, fr) = (ft.text.clone(), LspRange::from_tok(ft));
                f += 2;
                let fty = read_type_text(tokens, code, &mut f).unwrap_or_else(|| "void".into());
                fields.push(FieldInfo { name: fn_, ty: fty, range: fr });
            } else { f += 1; }
            if f < end && tokens[code[f]].text == "," { f += 1; }
        }
        end
    } else { (i + 1).min(code.len()) };
    let tp_s = if tps.is_empty() { String::new() } else { format!("<{}>", tps.join(", ")) };
    let f_s: Vec<String> = fields.iter().map(|f| format!("{}: {}", f.name, f.ty)).collect();
    let mut decl = SymbolDecl::base(nt.text.clone(), SymKind::Struct, vis, LspRange::from_tok(nt), format!("struct {}{} {{ {} }}", nt.text, tp_s, f_s.join(", ")), tokens[code[k]].start, tokens[code[nxt.saturating_sub(1)]].end);
    decl.type_params = tps; decl.trait_bounds = bounds; decl.return_type = Some(nt.text.clone());
    decl.fields = fields; decl.doc_comment = doc_c;
    Some((decl, nxt))
}

fn parse_simple_item(tokens: &[LexToken], code: &[usize], k: usize, kind: SymKind, vis: Visibility, doc_c: Option<String>) -> Option<(SymbolDecl, usize)> {
    let kw = tokens[code[k]].text.as_str();
    let nt = &tokens[*code.get(k + 1)?];
    if nt.kind != TokKind::Ident { return None; }
    let mut he = k + 2;
    while he < code.len() && !matches!(tokens[code[he]].text.as_str(), "{" | ";") { he += 1; }
    let rest = join_tokens(tokens, &code[k + 2..he]);
    let nxt = if he < code.len() && tokens[code[he]].text == "{" { skip_balanced(tokens, code, he, "{", "}") } else { (he + 1).min(code.len()) };
    let sig = if rest.is_empty() { format!("{} {}", kw, nt.text) } else { format!("{} {} {}", kw, nt.text, rest) };
    let mut d = SymbolDecl::base(nt.text.clone(), kind, vis, LspRange::from_tok(nt), sig, tokens[code[k]].start, tokens[code[nxt.saturating_sub(1)]].end);
    d.doc_comment = doc_c;
    Some((d, nxt))
}

fn parse_signal_decl(tokens: &[LexToken], code: &[usize], k: usize, is_sig: bool, vis: Visibility, doc_c: Option<String>) -> Option<(SymbolDecl, usize)> {
    let nt = &tokens[*code.get(k + 1)?];
    if nt.kind != TokKind::Ident { return None; }
    let mut i = k + 2;
    let ty = if i < code.len() && tokens[code[i]].text == ":" { i += 1; read_type_text(tokens, code, &mut i) } else { None };
    while i < code.len() && tokens[code[i]].text != ";" { i += 1; }
    let nxt = (i + 1).min(code.len());
    let mut d = SymbolDecl::base(nt.text.clone(), if is_sig { SymKind::Signal } else { SymKind::Derived }, vis, LspRange::from_tok(nt), format!("{} {}: {}", if is_sig { "signal" } else { "derived" }, nt.text, ty.as_deref().unwrap_or("void")), tokens[code[k]].start, tokens[code[nxt.saturating_sub(1)]].end);
    d.return_type = ty; d.doc_comment = doc_c;
    Some((d, nxt))
}

fn read_type_text(tokens: &[LexToken], code: &[usize], i: &mut usize) -> Option<String> {
    let t = &tokens[*code.get(*i)?];
    if !matches!(t.kind, TokKind::Ident | TokKind::PrimType | TokKind::ContainerType | TokKind::Keyword) { return None; }
    let mut s = t.text.clone();
    *i += 1;
    if *i < code.len() && tokens[code[*i]].text == "<" {
        let end = skip_angles(tokens, code, *i);
        s.push('<'); s.push_str(&join_tokens(tokens, &code[*i + 1..end.saturating_sub(1)])); s.push('>');
        *i = end;
    }
    while *i + 1 < code.len() && tokens[code[*i]].kind == TokKind::ColonColon {
        s.push_str("::"); s.push_str(&tokens[code[*i + 1]].text); *i += 2;
    }
    Some(s)
}

fn guess_rhs_type(tokens: &[LexToken], code: &[usize], start: usize, limit: usize) -> Option<String> {
    let t = &tokens[*code.get(start)?];
    if t.kind == TokKind::ContainerType || (t.kind == TokKind::Ident && t.text.chars().next().map_or(false, char::is_uppercase)) {
        if start + 2 < limit && tokens[code[start + 1]].kind == TokKind::ColonColon && tokens[code[start + 2]].text == "<" {
            let end = skip_angles(tokens, code, start + 2);
            return Some(format!("{}<{}>", t.text, join_tokens(tokens, &code[start + 3..end.saturating_sub(1)])));
        }
        if start + 1 < limit && tokens[code[start + 1]].text == "{" { return Some(t.text.clone()); }
    }
    None
}

fn skip_angles(tokens: &[LexToken], code: &[usize], start: usize) -> usize {
    let (mut depth, mut i) = (0i32, start);
    while i < code.len() {
        match tokens[code[i]].text.as_str() {
            "<" => depth += 1,
            ">" => { depth -= 1; if depth <= 0 { return i + 1; } }
            ">>" => { depth -= 2; if depth <= 0 { return i + 1; } }
            ";" | "{" => return i,
            _ => {}
        }
        i += 1;
    }
    i
}

fn skip_balanced(tokens: &[LexToken], code: &[usize], start: usize, open: &str, close: &str) -> usize {
    let (mut depth, mut i) = (0i32, start);
    while i < code.len() {
        if tokens[code[i]].text == open { depth += 1; }
        else if tokens[code[i]].text == close { depth -= 1; if depth <= 0 { return i + 1; } }
        i += 1;
    }
    i
}

fn join_tokens(tokens: &[LexToken], idxs: &[usize]) -> String {
    let mut out = String::new();
    for (n, &ti) in idxs.iter().enumerate() {
        let s = tokens[ti].text.as_str();
        if n > 0 && !matches!(s, "," | ":" | ">" | ")" | "]") && !matches!(tokens[idxs[n - 1]].text.as_str(), "<" | "(" | "[" | "::") {
            out.push(' ');
        }
        out.push_str(s);
    }
    out
}

fn make_fn_stub(decl: &SymbolDecl, local: &str) -> Option<String> {
    let (lp, rp) = (decl.signature.find('(')?, decl.signature.find(')')?);
    let ret = decl.return_type.as_deref().unwrap_or("i32");
    let body = match ret {
        "void" => "", "bool" => "return false;", "f32" => "return 0.0f32;", "f64" => "return 0.0f64;",
        "u32" => "return 0u32;", "u64" => "return 0u64;", "i64" => "return 0i64;", "u8" => "return 0u8;",
        _ => "return 0;",
    };
    let eff = if decl.effect.as_deref() == Some("io") { "io" } else { "pure" };
    Some(format!("fn {}({}) -> {} effect({}) {{ {} }}", local, &decl.signature[lp + 1..rp], ret, eff, body))
}

fn normalize_preserving_lines(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + 16);
    for line in src.split_inclusive('\n') {
        let tr = line.trim_start();
        if tr.starts_with("use ") && tr.trim_end().ends_with(';') { if line.ends_with('\n') { out.push('\n'); } continue; }
        let ind = line.len() - tr.len();
        if let Some(rest) = tr.strip_prefix("pub(pkg) ") { out.push_str(&line[..ind]); out.push_str("         "); out.push_str(rest); }
        else if let Some(rest) = tr.strip_prefix("pub ") { out.push_str(&line[..ind]); out.push_str("    "); out.push_str(rest); }
        else { out.push_str(line); }
    }
    out
}

fn run_semantic_passes(doc: &mut DocEntry, import_stubs: &str) {
    doc.local_diags.clear(); doc.inferred_types.clear(); doc.mono_specializations.clear();
    doc.soa_info.clear(); doc.inlay_hints.clear();
    let user_lines = doc.text.lines().count().max(1) as u32;
    let norm = normalize_preserving_lines(&doc.text);
    check_delimiters(&doc.tokens, &mut doc.local_diags);

    let has_async = doc.tokens.iter().any(|t| matches!(t.text.as_str(), "async" | "await" | "scope" | "tcp_connect" | "sock_close" | "pipe_open" | "handle_open"));
    let has_gen = doc.tokens.iter().any(|t| matches!(t.text.as_str(), "trait" | "impl" | "where"))
        || doc.decls.iter().any(|d| !d.type_params.is_empty()) || doc.text.contains("::<");

    if has_async {
        if let Err(ds) = lower_async_source(&norm) {
            for d in ds { if d.line <= user_lines { doc.local_diags.push(compiler_diag_to_lsp(&d, "vuro-async", &doc.text, &doc.line_offsets)); } }
        }
        return;
    }
    let aug = if import_stubs.is_empty() { norm } else { format!("{}\n\n{}", norm, import_stubs) };
    if has_gen {
        let ast = parse_v2_module(&aug).ok();
        match compile_v2_generics(&aug) {
            Ok(mono) => extract_mono_metadata(doc, &mono, ast.as_ref(), user_lines),
            Err(ds) => for d in ds { if d.line <= user_lines { doc.local_diags.push(compiler_diag_to_lsp(&d, "vuro-generics", &doc.text, &doc.line_offsets)); } }
        }
    } else {
        match vuro_v15_unified::compile_source(&aug) {
            Ok(hir) => extract_hir_metadata(doc, &hir, user_lines),
            Err(ds) => if !doc.tokens.iter().any(|t| matches!(t.text.as_str(), "signal" | "derived" | "webidl" | "wit")) {
                for d in ds { if d.line <= user_lines { doc.local_diags.push(compiler_diag_to_lsp(&d, "vuro-v2", &doc.text, &doc.line_offsets)); } }
            }
        }
    }
}

fn check_delimiters(tokens: &[LexToken], diags: &mut Vec<LspDiag>) {
    let mut stack: Vec<(char, LspRange)> = Vec::new();
    for t in tokens {
        if matches!(t.kind, TokKind::Comment | TokKind::DocComment | TokKind::StringLit) { continue; }
        match t.text.as_str() {
            "{" => stack.push(('{', LspRange::from_tok(t))),
            "(" => stack.push(('(', LspRange::from_tok(t))),
            "[" => stack.push(('[', LspRange::from_tok(t))),
            "}" => if stack.last().map(|x| x.0) == Some('{') { stack.pop(); } else { diags.push(LspDiag::error("E_SYNTAX", LspRange::from_tok(t), "unexpected closing `}`".into(), "vuro-lsp")); }
            ")" => if stack.last().map(|x| x.0) == Some('(') { stack.pop(); } else { diags.push(LspDiag::error("E_SYNTAX", LspRange::from_tok(t), "unexpected closing `)`".into(), "vuro-lsp")); }
            "]" => if stack.last().map(|x| x.0) == Some('[') { stack.pop(); } else { diags.push(LspDiag::error("E_SYNTAX", LspRange::from_tok(t), "unexpected closing `]`".into(), "vuro-lsp")); }
            _ => {}
        }
    }
    for (ch, r) in stack { diags.push(LspDiag::error("E_SYNTAX", r, format!("unclosed delimiter `{}`", ch), "vuro-lsp")); }
}

fn compiler_diag_to_lsp(d: &Diagnostic, tag: &str, text: &str, lo: &[usize]) -> LspDiag {
    let (l0, c0) = (d.line.saturating_sub(1), d.col.saturating_sub(1));
    let llen = lo.get(l0 as usize + 1).copied().unwrap_or(text.len()).saturating_sub(lo.get(l0 as usize).copied().unwrap_or(0)) as u32;
    let mut out = LspDiag::error(&d.code, LspRange { start_line: l0, start_col: c0, end_line: l0, end_col: (c0 + 1).max(llen.min(c0 + 16)) }, d.message.clone(), tag);
    out.fix_hint = d.fix_hint.clone();
    if d.code == "E_UNBOUND" { out.missing_symbol = extract_backtick(&d.message); }
    if d.code == "E_TRAIT_UNSATISFIED" { out.missing_trait = parse_trait_bound(&d.message); }
    if matches!(d.code.as_str(), "E_EFFECT_VIOLATION" | "E_AWAIT_OUTSIDE_ASYNC") { out.target_fn_name = extract_backtick(&d.message); }
    out
}

fn extract_backtick(msg: &str) -> Option<String> {
    let cand = msg.split('`').nth(1)?.trim();
    if cand.is_empty() { None } else { Some(cand.split_whitespace().last().unwrap_or(cand).into()) }
}

fn parse_trait_bound(msg: &str) -> Option<(String, String)> {
    let inner = msg.split('`').nth(1)?;
    let (ty, tr) = inner.split_once(':')?;
    Some((ty.trim().into(), tr.trim().into()))
}

fn collect_workspace_exports(self_uri: &str, docs: &BTreeMap<String, DocEntry>) -> HashMap<String, String> {
    let self_pkg = docs.get(self_uri).map(|d| d.package_name.as_str()).unwrap_or("");
    let mut exports = HashMap::new();
    for other in docs.values() {
        if other.uri == self_uri { continue; }
        for d in &other.decls {
            if d.visibility == Visibility::Public || (d.visibility == Visibility::PubPkg && other.package_name == self_pkg) {
                exports.entry(d.name.clone()).or_insert_with(|| other.module_id.clone());
            }
        }
    }
    exports
}

fn enrich_unbound_import_hints(doc: &mut DocEntry, exports: &HashMap<String, String>) {
    for diag in &mut doc.local_diags {
        if diag.code == "E_UNBOUND" {
            if let Some(sym) = &diag.missing_symbol {
                if let Some(tm) = exports.get(sym) { diag.fix_hint = Some(format!("use {}::{};", tm, sym)); }
            }
        }
    }
}

fn extract_mono_metadata(doc: &mut DocEntry, mono: &MonomorphOutput, ast: Option<&vuro_v20_generics::V2Module>, u_lines: u32) {
    for s in &mono.specialized_structs {
        if let Some((b, a)) = s.split_once("__") { doc.mono_specializations.entry(b.into()).or_default().push(format!("{}<{}>", b, a.replace("__", ", "))); }
    }
    for f in &mono.specialized_fns {
        if !f.starts_with("__impl_") {
            if let Some((b, a)) = f.split_once("__") { doc.mono_specializations.entry(b.into()).or_default().push(format!("{}::<{}>", b, a.replace("__", ", "))); }
        }
    }
    for (sn, info) in &mono.polymorphic_soa_tables {
        let cols: Vec<String> = info.columns.iter().map(|c| format!("{}:{}", c.path, c.ty_name)).collect();
        doc.soa_info.insert(sn.clone(), format!("SoA row={}B (16B-aligned stride={}B, cols=[{}])", info.total_row_bytes, info.padded_row_stride_16b, cols.join(", ")));
    }
    if let Some(m) = ast {
        for it in &m.items {
            if let V2Item::Fn(vf) = it {
                if vf.span.line <= u_lines {
                    if let Some(hf) = mono.hir.find_fn(&vf.name) { collect_zipped_lets(doc, &vf.body, &hf.body, u_lines); }
                }
            }
        }
    }
    collect_mono_call_hints(doc);
}

fn collect_zipped_lets(doc: &mut DocEntry, vs: &[V2Stmt], hs: &[HirStmt], u_lines: u32) {
    for (v, h) in vs.iter().zip(hs.iter()) {
        match (v, h) {
            (V2Stmt::Let { name, ty: None, span, .. }, HirStmt::Let { ty, .. }) if span.line <= u_lines => {
                let l0 = span.line.saturating_sub(1);
                let p = prettify_mangled_ty(&ty.display_name());
                doc.inferred_types.insert((l0, name.clone()), p.clone());
                if let Some(loc) = doc.locals.iter_mut().find(|l| l.decl_line == l0 && l.name == *name) {
                    loc.return_type = Some(p.clone()); loc.signature = format!("let {}: {}", name, p);
                    doc.inlay_hints.push(InlayHintInfo { line: loc.name_range.end_line, col: loc.name_range.end_col, label: format!(": {}", p), kind: 1, tooltip: format!("Inferred monomorphized type `{}`", p) });
                }
            }
            (V2Stmt::If { then_body: vt, else_body: ve, .. }, HirStmt::If { then_body: ht, else_body: he, .. }) => {
                collect_zipped_lets(doc, vt, ht, u_lines); collect_zipped_lets(doc, ve, he, u_lines);
            }
            (V2Stmt::ForRange { body: vb, .. }, HirStmt::ForRange { body: hb, .. })
            | (V2Stmt::While { body: vb, .. }, HirStmt::While { body: hb, .. })
            | (V2Stmt::Lease { body: vb, .. }, HirStmt::Lease { body: hb, .. }) => collect_zipped_lets(doc, vb, hb, u_lines),
            _ => {}
        }
    }
}

fn extract_hir_metadata(doc: &mut DocEntry, hir: &HirModule, u_lines: u32) {
    for (sn, layout) in &hir.soa_layouts {
        let cols: Vec<String> = layout.columns.iter().map(|c| format!("{}:{}", c.path, c.ty.display_name())).collect();
        doc.soa_info.insert(sn.clone(), format!("SoA row={}B (16B-aligned, cols=[{}])", layout.total_row_bytes, cols.join(", ")));
    }
    for f in &hir.functions { if f.span.line <= u_lines { collect_hir_lets(doc, &f.body, u_lines); } }
}

fn collect_hir_lets(doc: &mut DocEntry, stmts: &[HirStmt], u_lines: u32) {
    for s in stmts {
        match s {
            HirStmt::Let { name, ty, span, .. } if span.line <= u_lines => {
                let l0 = span.line.saturating_sub(1);
                let p = prettify_mangled_ty(&ty.display_name());
                doc.inferred_types.insert((l0, name.clone()), p.clone());
                if let Some(loc) = doc.locals.iter_mut().find(|l| l.decl_line == l0 && l.name == *name) {
                    let had = loc.return_type.is_some();
                    loc.return_type = Some(p.clone()); loc.signature = format!("let {}: {}", name, p);
                    if !had {
                        doc.inlay_hints.push(InlayHintInfo { line: loc.name_range.end_line, col: loc.name_range.end_col, label: format!(": {}", p), kind: 1, tooltip: format!("Inferred type `{}`", p) });
                    }
                }
            }
            HirStmt::If { then_body, else_body, .. } => { collect_hir_lets(doc, then_body, u_lines); collect_hir_lets(doc, else_body, u_lines); }
            HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } | HirStmt::Lease { body, .. } => collect_hir_lets(doc, body, u_lines),
            _ => {}
        }
    }
}

fn collect_mono_call_hints(doc: &mut DocEntry) {
    let mut existing: BTreeSet<(u32, u32)> = doc.inlay_hints.iter().map(|h| (h.line, h.col)).collect();
    for (i, tok) in doc.tokens.iter().enumerate() {
        if tok.kind != TokKind::Ident { continue; }
        let prev = i.checked_sub(1).and_then(|k| doc.tokens.get(k));
        if matches!(prev.map(|t| t.text.as_str()), Some("fn" | "struct" | "enum" | "trait")) { continue; }
        if doc.tokens.get(i + 1).map(|t| t.text.as_str()) != Some("(") { continue; }
        if let Some(first) = doc.mono_specializations.get(&tok.text).and_then(|v| v.first()) {
            if let Some(idx) = first.find("::<") {
                if existing.insert((tok.end_line, tok.end_col)) {
                    doc.inlay_hints.push(InlayHintInfo { line: tok.end_line, col: tok.end_col, label: first[idx..].into(), kind: 1, tooltip: format!("Monomorphized `{}`", first) });
                }
            }
        }
    }
}

pub fn prettify_mangled_ty(m: &str) -> String {
    if let Some(inner) = m.strip_prefix("Table<").and_then(|s| s.strip_suffix('>')) { return format!("Table<{}>", prettify_mangled_ty(inner)); }
    if let Some((b, a)) = m.split_once("__") { if !b.is_empty() && !is_keyword(b) && !is_prim_type(b) { return format!("{}<{}>", b, a.replace("__", ", ")); } }
    m.into()
}
