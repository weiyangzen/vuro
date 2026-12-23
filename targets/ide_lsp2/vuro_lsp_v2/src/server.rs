// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complete LSP 3.17 JSON-RPC 2.0 Server (`vuro-lsp`) over `Content-Length:` stdio framing.

use std::collections::{BTreeMap, HashSet};
use std::io::{self, BufRead, Write};

use crate::json::{parse_json, read_framed_message, write_framed_message, JsonValue};
use crate::lexer::{
    is_valid_ident, line_col_to_offset, TokKind, VURO_CONTAINERS, VURO_KEYWORDS, VURO_PRIMS,
};
use crate::workspace::{
    strip_type_args, uri_to_path, DocEntry, LspDiag, LspRange, SymKind, SymbolDecl, WorkspaceDb,
};
use vuro_v20_modules_incr::Visibility;

const SEMANTIC_TOKEN_TYPES: &[&str] = &[
    "keyword", "type", "function", "struct", "interface", "enum", "variable",
    "parameter", "property", "namespace", "number", "string", "operator", "decorator", "comment",
];
const SEMANTIC_TOKEN_MODIFIERS: &[&str] = &["declaration", "definition", "async", "readonly"];

const MATH_INTRINSICS: &[(&str, &str)] = &[
    ("sqrt", "fn sqrt(x: f32|f64) -> f32|f64 effect(pure)"),
    ("abs", "fn abs(x: numeric) -> numeric effect(pure)"),
    ("min", "fn min(a: numeric, b: numeric) -> numeric effect(pure)"),
    ("max", "fn max(a: numeric, b: numeric) -> numeric effect(pure)"),
    ("floor", "fn floor(x: f32|f64) -> f32|f64 effect(pure)"),
    ("ceil", "fn ceil(x: f32|f64) -> f32|f64 effect(pure)"),
    ("clamp", "fn clamp(x: T, lo: T, hi: T) -> T effect(pure)"),
    ("sin", "fn sin(x: f32|f64) -> f32|f64 effect(pure)"),
    ("cos", "fn cos(x: f32|f64) -> f32|f64 effect(pure)"),
    ("atan2", "fn atan2(y: f32|f64, x: f32|f64) -> f32|f64 effect(pure)"),
    ("exp", "fn exp(x: f32|f64) -> f32|f64 effect(pure)"),
    ("fract", "fn fract(x: f32|f64) -> f32|f64 effect(pure)"),
    ("mix", "fn mix(a: f32|f64, b: f32|f64, t: f32|f64) -> f32|f64 effect(pure)"),
    ("smoothstep", "fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 effect(pure)"),
    ("fast_sin", "fn fast_sin(x: f32) -> f32 effect(pure)"),
    ("fast_cos", "fn fast_cos(x: f32) -> f32 effect(pure)"),
    ("pack_rgba8", "fn pack_rgba8(r: f32, g: f32, b: f32, a: f32) -> u32 effect(pure)"),
    ("div_checked", "fn div_checked(a: T, b: T) -> Result<T, i32> effect(pure)"),
    ("rem_checked", "fn rem_checked(a: T, b: T) -> Result<T, i32> effect(pure)"),
    ("shl_masked", "fn shl_masked(a: T, b: T) -> T effect(pure)"),
    ("shr_masked", "fn shr_masked(a: T, b: T) -> T effect(pure)"),
];

pub struct LspServer { pub db: WorkspaceDb, shutdown_requested: bool, exited: bool }

impl Default for LspServer { fn default() -> Self { Self::new() } }

impl LspServer {
    pub fn new() -> Self { Self { db: WorkspaceDb::new(), shutdown_requested: false, exited: false } }

    pub fn run_stdio<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<i32> {
        while !self.exited {
            let Some(raw) = read_framed_message(&mut reader)? else { break; };
            let Ok(val) = parse_json(&raw) else { continue; };
            for out in self.handle_message(&val) { write_framed_message(&mut writer, &out.to_json())?; }
        }
        Ok(if self.shutdown_requested { 0 } else { 1 })
    }

    pub fn handle_message(&mut self, msg: &JsonValue) -> Vec<JsonValue> {
        let method = msg.get("method").and_then(JsonValue::as_str).unwrap_or("");
        let (id, params) = (msg.get("id").cloned(), msg.get("params"));
        match method {
            "initialize" => vec![rpc_ok(id, self.handle_initialize(params))],
            "initialized" => Vec::new(),
            "shutdown" => { self.shutdown_requested = true; vec![rpc_ok(id, JsonValue::Null)] }
            "exit" => { self.exited = true; Vec::new() }
            "textDocument/didOpen" => self.handle_did_open(params),
            "textDocument/didChange" => self.handle_did_change(params),
            "textDocument/didSave" => self.handle_did_save(params),
            "textDocument/didClose" => self.handle_did_close(params),
            "textDocument/definition" => vec![rpc_ok(id, self.handle_definition(params))],
            "textDocument/references" => vec![rpc_ok(id, self.handle_references(params))],
            "textDocument/rename" => vec![match self.handle_rename(params) {
                Ok(v) => rpc_ok(id, v), Err((c, m)) => rpc_err(id, c, &m),
            }],
            "textDocument/hover" => vec![rpc_ok(id, self.handle_hover(params))],
            "textDocument/completion" => vec![rpc_ok(id, self.handle_completion(params))],
            "textDocument/inlayHint" => vec![rpc_ok(id, self.handle_inlay_hint(params))],
            "textDocument/codeAction" => vec![rpc_ok(id, self.handle_code_action(params))],
            "textDocument/semanticTokens/full" => vec![rpc_ok(id, self.handle_semantic_tokens(params))],
            _ => id.map_or_else(Vec::new, |rid| vec![rpc_ok(Some(rid), JsonValue::Null)]),
        }
    }

    fn handle_initialize(&mut self, params: Option<&JsonValue>) -> JsonValue {
        if let Some(p) = params {
            let root = p.get("rootUri").and_then(JsonValue::as_str).and_then(uri_to_path)
                .or_else(|| p.get("rootPath").and_then(JsonValue::as_str).map(std::path::PathBuf::from))
                .or_else(|| p.get("workspaceFolders").and_then(JsonValue::as_array).and_then(|a| a.first()).and_then(|w| w.get("uri")).and_then(JsonValue::as_str).and_then(uri_to_path));
            if let Some(r) = root { if r.exists() { self.db.load_workspace_root(&r); } }
        }
        let ttypes = SEMANTIC_TOKEN_TYPES.iter().map(|s| JsonValue::Str((*s).into())).collect();
        let tmods = SEMANTIC_TOKEN_MODIFIERS.iter().map(|s| JsonValue::Str((*s).into())).collect();
        let caps = JsonValue::obj(vec![
            ("textDocumentSync", JsonValue::obj(vec![("openClose", JsonValue::Bool(true)), ("change", JsonValue::Int(2)), ("save", JsonValue::obj(vec![("includeText", JsonValue::Bool(true))]))])),
            ("definitionProvider", JsonValue::Bool(true)),
            ("referencesProvider", JsonValue::Bool(true)),
            ("renameProvider", JsonValue::Bool(true)),
            ("hoverProvider", JsonValue::Bool(true)),
            ("completionProvider", JsonValue::obj(vec![("resolveProvider", JsonValue::Bool(false)), ("triggerCharacters", JsonValue::Array(vec![JsonValue::Str(".".into()), JsonValue::Str(":".into())]))])),
            ("inlayHintProvider", JsonValue::Bool(true)),
            ("codeActionProvider", JsonValue::Bool(true)),
            ("semanticTokensProvider", JsonValue::obj(vec![("legend", JsonValue::obj(vec![("tokenTypes", JsonValue::Array(ttypes)), ("tokenModifiers", JsonValue::Array(tmods))])), ("full", JsonValue::Bool(true))])),
        ]);
        JsonValue::obj(vec![("capabilities", caps), ("serverInfo", JsonValue::obj(vec![("name", JsonValue::Str("vuro-lsp".into())), ("version", JsonValue::Str("2.0.0".into()))]))])
    }

    fn handle_did_open(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(td) = params.and_then(|p| p.get("textDocument")) else { return Vec::new(); };
        let (Some(u), Some(t)) = (td.get("uri").and_then(JsonValue::as_str), td.get("text").and_then(JsonValue::as_str)) else { return Vec::new(); };
        let changed = self.db.upsert_document(u.into(), t.into(), true);
        self.publish_for_uris(&changed)
    }

    fn handle_did_change(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(p) = params else { return Vec::new(); };
        let Some(u) = p.get("textDocument").and_then(|t| t.get("uri")).and_then(JsonValue::as_str) else { return Vec::new(); };
        let Some(changes) = p.get("contentChanges").and_then(JsonValue::as_array) else { return Vec::new(); };
        let mut last = Vec::new();
        for ch in changes {
            let Some(nt) = ch.get("text").and_then(JsonValue::as_str) else { continue; };
            let next = self.db.apply_content_change(u, ch.get("range").and_then(parse_range), nt).unwrap_or_else(|| nt.into());
            last = self.db.upsert_document(u.into(), next, true);
        }
        self.publish_for_uris(&last)
    }

    fn handle_did_save(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(p) = params else { return Vec::new(); };
        let Some(u) = p.get("textDocument").and_then(|t| t.get("uri")).and_then(JsonValue::as_str) else { return Vec::new(); };
        let txt = p.get("text").and_then(JsonValue::as_str).map(str::to_string).or_else(|| self.db.docs.get(u).map(|d| d.text.clone()));
        if let Some(t) = txt { let ch = self.db.upsert_document(u.into(), t, true); return self.publish_for_uris(&ch); }
        Vec::new()
    }

    fn handle_did_close(&mut self, params: Option<&JsonValue>) -> Vec<JsonValue> {
        let Some(u) = params.and_then(|p| p.get("textDocument")).and_then(|t| t.get("uri")).and_then(JsonValue::as_str) else { return Vec::new(); };
        self.db.close_document(u);
        vec![publish_diags(u, Vec::new())]
    }

    fn publish_for_uris(&self, uris: &[String]) -> Vec<JsonValue> {
        uris.iter().map(|u| {
            let ds = self.db.docs.get(u).map(|d| d.all_diagnostics().iter().map(diag_to_json).collect()).unwrap_or_default();
            publish_diags(u, ds)
        }).collect()
    }

    fn handle_definition(&self, params: Option<&JsonValue>) -> JsonValue {
        let Some((u, l, c)) = extract_pos(params) else { return JsonValue::Null; };
        self.db.resolve_symbol_at(u, l, c).map_or(JsonValue::Null, |t| make_location(&t.uri, t.range))
    }

    fn handle_references(&self, params: Option<&JsonValue>) -> JsonValue {
        let Some((u, l, c)) = extract_pos(params) else { return JsonValue::Array(Vec::new()); };
        let inc = params.and_then(|p| p.get("context")).and_then(|c| c.get("includeDeclaration")).and_then(JsonValue::as_bool).unwrap_or(true);
        let Some(t) = self.db.resolve_symbol_at(u, l, c) else { return JsonValue::Array(Vec::new()); };
        JsonValue::Array(self.db.find_all_references(&t, inc).into_iter().map(|(u, r)| make_location(&u, r)).collect())
    }

    fn handle_rename(&self, params: Option<&JsonValue>) -> Result<JsonValue, (i64, String)> {
        let Some((u, l, c)) = extract_pos(params) else { return Ok(JsonValue::Null); };
        let Some(nn) = params.and_then(|p| p.get("newName")).and_then(JsonValue::as_str) else { return Err((-32602, "missing `newName`".into())); };
        if !is_valid_ident(nn) { return Err((-32602, format!("`{}` is not a valid Vuro identifier", nn))); }
        let Some(t) = self.db.resolve_symbol_at(u, l, c) else { return Ok(JsonValue::Null); };
        let mut per_file: BTreeMap<String, Vec<JsonValue>> = BTreeMap::new();
        for (fu, r) in self.db.find_all_references(&t, true) {
            per_file.entry(fu).or_default().push(JsonValue::obj(vec![("range", make_range(r)), ("newText", JsonValue::Str(nn.into()))]));
        }
        Ok(JsonValue::obj(vec![("changes", JsonValue::obj_owned(per_file.into_iter().map(|(k, v)| (k, JsonValue::Array(v))).collect()))]))
    }

    fn handle_hover(&self, params: Option<&JsonValue>) -> JsonValue {
        let Some((u, l, c)) = extract_pos(params) else { return JsonValue::Null; };
        let Some(doc) = self.db.docs.get(u) else { return JsonValue::Null; };
        let Some((_, tok)) = doc.token_at(l, c) else { return JsonValue::Null; };
        let tr = LspRange::from_tok(tok);
        if let Some(t) = self.db.resolve_symbol_at(u, l, c) {
            if let Some(td) = self.db.docs.get(&t.uri) {
                if t.is_local {
                    if let Some(loc) = td.locals.iter().find(|x| x.name == t.name && x.name_range == t.range) {
                        let ty = td.inferred_types.get(&(loc.decl_line, loc.name.clone())).cloned().or_else(|| loc.return_type.clone()).unwrap_or_else(|| "inferred".into());
                        return make_hover(&format!("```vuro\nlet {}: {}\n```", loc.name, ty), tr);
                    }
                } else if let Some(decl) = td.top_level_decl(&t.name) {
                    return make_hover(&format_decl_hover(decl, td), tr);
                } else {
                    for s in &td.decls {
                        if let Some(f) = s.fields.iter().find(|f| f.name == t.name && f.range == t.range) {
                            return make_hover(&format!("```vuro\n{}.{}: {}\n```", s.name, f.name, f.ty), tr);
                        }
                    }
                }
            }
        }
        builtin_hover(&tok.text).map_or(JsonValue::Null, |md| make_hover(md, tr))
    }

    fn handle_completion(&self, params: Option<&JsonValue>) -> JsonValue {
        let Some((u, l, c)) = extract_pos(params) else { return JsonValue::Array(Vec::new()); };
        let Some(doc) = self.db.docs.get(u) else { return JsonValue::Array(Vec::new()); };
        let coff = line_col_to_offset(&doc.text, &doc.line_offsets, l, c);
        let lstart = doc.line_offsets.get(l as usize).copied().unwrap_or(0);
        let before = if coff >= lstart && coff <= doc.text.len() { &doc.text[lstart..coff] } else { "" };
        let (mut items, mut seen) = (Vec::new(), HashSet::new());

        if let Some(pos) = before.rfind("effect(") {
            if !before[pos + 7..].contains(')') {
                for (lbl, det) in [("pure", "Pure function (rank 0)"), ("io", "Synchronous I/O (rank 1)"), ("async", "Stackless async/await (rank 2)"), ("noalloc", "Zero dynamic allocation")] {
                    items.push(comp_item(lbl, 14, det));
                }
                return JsonValue::Array(items);
            }
        }
        let tr = before.trim_end();
        let ps = tr.rfind(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')).map(|i| i + 1).unwrap_or(0);
        let (prefix, head) = (&tr[ps..], tr[..ps].trim_end());

        if let Some(rraw) = head.strip_suffix('.') {
            let rident: String = rraw.chars().rev().take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_').collect::<String>().chars().rev().collect();
            if let Some(rty) = self.find_ident_type_at(doc, &rident, coff) {
                if let Some((_, sd)) = self.db.find_struct_decl(doc, &rty) {
                    for f in &sd.fields { if f.name.starts_with(prefix) && seen.insert(f.name.clone()) { items.push(comp_item(&f.name, 5, &format!("field of `{}`: {}", sd.name, f.ty))); } }
                }
                for m in self.db.methods_for_type(doc, &rty) {
                    if m.name.starts_with(prefix) && seen.insert(m.name.clone()) { items.push(comp_item(&m.name, 2, &m.signature)); }
                }
                if strip_type_args(&rty) == "Table" {
                    for (mn, ms) in [("len", "fn len(self) -> u32 effect(pure)"), ("push", "fn push(inout self, row: T) -> void effect(pure)")] {
                        if mn.starts_with(prefix) && seen.insert(mn.into()) { items.push(comp_item(mn, 2, ms)); }
                    }
                }
            }
            return JsonValue::Array(items);
        }

        if let Some(praw) = head.strip_suffix("::") {
            let mpath: String = praw.chars().rev().take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == ':').collect::<String>().chars().rev().collect();
            if let Some(td) = self.db.mod_to_uri.get(&mpath).and_then(|tu| self.db.docs.get(tu)) {
                for d in &td.decls {
                    if d.owner_type.is_some() { continue; }
                    let vis_ok = d.visibility == Visibility::Public || (d.visibility == Visibility::PubPkg && td.package_name == doc.package_name) || td.uri == doc.uri;
                    if vis_ok && d.name.starts_with(prefix) && seen.insert(d.name.clone()) { items.push(comp_item(&d.name, sym_comp_kind(d.kind), &d.signature)); }
                }
            } else {
                let want = format!("{}::", mpath);
                for mid in self.db.mod_to_uri.keys() {
                    if let Some(seg) = mid.strip_prefix(&want).map(|r| r.split("::").next().unwrap_or(r)) {
                        if seg.starts_with(prefix) && seen.insert(seg.into()) { items.push(comp_item(seg, 9, &format!("module {}", mid))); }
                    }
                }
            }
            if matches!(mpath.as_str(), "Table" | "Pool") && "with_capacity".starts_with(prefix) && seen.insert("with_capacity".into()) {
                items.push(comp_item("with_capacity", 2, "fn with_capacity(cap: u32) -> Self effect(pure)"));
            }
            return JsonValue::Array(items);
        }

        for loc in &doc.locals {
            if coff >= loc.scope_start_byte && coff <= loc.scope_end_byte && loc.name.starts_with(prefix) && seen.insert(loc.name.clone()) {
                items.push(comp_item(&loc.name, 6, &loc.signature));
            }
        }
        for d in &doc.decls {
            if d.owner_type.is_none() && d.name.starts_with(prefix) && seen.insert(d.name.clone()) { items.push(comp_item(&d.name, sym_comp_kind(d.kind), &d.signature)); }
        }
        for other in self.db.docs.values() {
            if other.uri == doc.uri { continue; }
            for d in &other.decls {
                if d.owner_type.is_none() && (d.visibility == Visibility::Public || (d.visibility == Visibility::PubPkg && other.package_name == doc.package_name)) && d.name.starts_with(prefix) && seen.insert(d.name.clone()) {
                    items.push(comp_item(&d.name, sym_comp_kind(d.kind), &format!("{} (from {})", d.signature, other.module_id)));
                }
            }
        }
        for &(mn, ms) in MATH_INTRINSICS { if mn.starts_with(prefix) && seen.insert(mn.into()) { items.push(comp_item(mn, 3, ms)); } }
        for &kw in VURO_KEYWORDS { if kw.starts_with(prefix) && seen.insert(kw.into()) { items.push(comp_item(kw, 14, "Vuro keyword")); } }
        for &pt in VURO_PRIMS { if pt.starts_with(prefix) && seen.insert(pt.into()) { items.push(comp_item(pt, 25, "Vuro primitive")); } }
        for &ct in VURO_CONTAINERS { if ct.starts_with(prefix) && seen.insert(ct.into()) { items.push(comp_item(ct, 22, "Vuro zero-GC container")); } }
        JsonValue::Array(items)
    }

    fn find_ident_type_at(&self, doc: &DocEntry, ident: &str, coff: usize) -> Option<String> {
        for loc in doc.locals.iter().rev() {
            if loc.name == ident && coff >= loc.scope_start_byte && coff <= loc.scope_end_byte {
                if let Some(inf) = doc.inferred_types.get(&(loc.decl_line, loc.name.clone())) { return Some(inf.clone()); }
                if let Some(rt) = &loc.return_type { return Some(rt.clone()); }
            }
        }
        if ident == "self" {
            for d in &doc.decls { if d.kind == SymKind::Method && coff >= d.scope_start_byte && coff <= d.scope_end_byte { return d.owner_type.clone(); } }
        }
        doc.top_level_decl(ident).and_then(|d| d.return_type.clone())
    }

    fn handle_inlay_hint(&self, params: Option<&JsonValue>) -> JsonValue {
        let Some(p) = params else { return JsonValue::Array(Vec::new()); };
        let Some(doc) = p.get("textDocument").and_then(|t| t.get("uri")).and_then(JsonValue::as_str).and_then(|u| self.db.docs.get(u)) else {
            return JsonValue::Array(Vec::new());
        };
        let rr = p.get("range").and_then(parse_range);
        JsonValue::Array(doc.inlay_hints.iter().filter(|h| rr.map_or(true, |r| h.line >= r.start_line && h.line <= r.end_line)).map(|h| {
            JsonValue::obj(vec![
                ("position", JsonValue::obj(vec![("line", JsonValue::Int(h.line as i64)), ("character", JsonValue::Int(h.col as i64))])),
                ("label", JsonValue::Str(h.label.clone())), ("kind", JsonValue::Int(h.kind as i64)), ("tooltip", JsonValue::Str(h.tooltip.clone())),
            ])
        }).collect())
    }

    fn handle_code_action(&self, params: Option<&JsonValue>) -> JsonValue {
        let Some(p) = params else { return JsonValue::Array(Vec::new()); };
        let Some(uri) = p.get("textDocument").and_then(|t| t.get("uri")).and_then(JsonValue::as_str) else { return JsonValue::Array(Vec::new()); };
        let Some(doc) = self.db.docs.get(uri) else { return JsonValue::Array(Vec::new()); };
        let rr = p.get("range").and_then(parse_range);
        let mut actions = Vec::new();
        for diag in doc.all_diagnostics() {
            if let Some(r) = rr { if !diag.range.overlaps(r) { continue; } }
            if matches!(diag.code.as_str(), "E_EFFECT_VIOLATION" | "E_AWAIT_OUTSIDE_ASYNC") {
                if let Some(a) = build_effect_quickfix(uri, doc, &diag) { actions.push(a); }
            }
            if diag.code == "E_TRAIT_UNSATISFIED" {
                if let Some((ty, tr)) = &diag.missing_trait {
                    let el = doc.text.lines().count() as u32;
                    let ins = LspRange { start_line: el, start_col: 0, end_line: el, end_col: 0 };
                    actions.push(make_quickfix(&format!("Implement trait `{}` for `{}`", tr, ty), uri, vec![(ins, format!("\nimpl {} for {} {{\n}}\n", tr, ty))], &diag, true));
                }
            }
            if diag.code == "E_UNBOUND" {
                if let Some(hint) = &diag.fix_hint {
                    if hint.starts_with("use ") && hint.ends_with(';') {
                        let il = doc.module_decl_range.map(|r| r.end_line + 1).unwrap_or(0);
                        let ins = LspRange { start_line: il, start_col: 0, end_line: il, end_col: 0 };
                        actions.push(make_quickfix(&format!("Insert import `{}`", hint), uri, vec![(ins, format!("{}\n", hint))], &diag, true));
                    }
                }
            }
            if diag.code == "E_VISIBILITY_DENIED" {
                if let Some(imp) = doc.imports.iter().find(|i| i.line == diag.range.start_line) {
                    if let (Some(tu), Some(sym)) = (self.db.mod_to_uri.get(&imp.target_module), &imp.symbol) {
                        if let Some((td, decl)) = self.db.docs.get(tu).and_then(|td| td.top_level_decl(sym).map(|d| (td, d))) {
                            let ins = LspRange { start_line: decl.decl_line, start_col: 0, end_line: decl.decl_line, end_col: 0 };
                            actions.push(make_quickfix(&format!("Make `{}::{}` public (`pub`)", td.module_id, sym), tu, vec![(ins, "pub ".into())], &diag, true));
                        }
                    }
                }
            }
            if diag.code == "E_LINEAR_HANDLE_LEAK" {
                if let Some(var) = diag.message.split('`').nth(1) {
                    let ins = LspRange { start_line: diag.range.start_line, start_col: 0, end_line: diag.range.start_line, end_col: 0 };
                    actions.push(make_quickfix(&format!("Close linear handle `{}` before exit", var), uri, vec![(ins, format!("    sock_close({});\n", var))], &diag, false));
                }
            }
        }
        if let Some(r) = rr {
            for decl in &doc.decls {
                if matches!(decl.kind, SymKind::Fn | SymKind::AsyncFn) && decl.effect.is_none() && decl.decl_line >= r.start_line && decl.decl_line <= r.end_line {
                    if let Some(bp) = doc.text.lines().nth(decl.decl_line as usize).and_then(|l| l.find('{')) {
                        let ins = LspRange { start_line: decl.decl_line, start_col: bp as u32, end_line: decl.decl_line, end_col: bp as u32 };
                        let eff = if decl.kind == SymKind::AsyncFn { "effect(async) " } else { "effect(pure) " };
                        actions.push(JsonValue::obj(vec![
                            ("title", JsonValue::Str(format!("Insert `{}` on `{}`", eff.trim(), decl.name))),
                            ("kind", JsonValue::Str("quickfix".into())),
                            ("edit", JsonValue::obj(vec![("changes", JsonValue::obj_owned(vec![(uri.into(), JsonValue::Array(vec![JsonValue::obj(vec![("range", make_range(ins)), ("newText", JsonValue::Str(eff.into()))])]))]))])),
                        ]));
                    }
                }
            }
        }
        JsonValue::Array(actions)
    }

    fn handle_semantic_tokens(&self, params: Option<&JsonValue>) -> JsonValue {
        let Some(doc) = params.and_then(|p| p.get("textDocument")).and_then(|t| t.get("uri")).and_then(JsonValue::as_str).and_then(|u| self.db.docs.get(u)) else {
            return JsonValue::obj(vec![("data", JsonValue::Array(Vec::new()))]);
        };
        let structs: HashSet<&str> = doc.decls.iter().filter(|d| d.kind == SymKind::Struct).map(|d| d.name.as_str()).collect();
        let traits: HashSet<&str> = doc.decls.iter().filter(|d| d.kind == SymKind::Trait).map(|d| d.name.as_str()).collect();
        let enums: HashSet<&str> = doc.decls.iter().filter(|d| d.kind == SymKind::Enum).map(|d| d.name.as_str()).collect();
        let params_set: HashSet<&str> = doc.locals.iter().filter(|l| l.kind == SymKind::Param).map(|l| l.name.as_str()).collect();

        let (mut data, mut pl, mut pc) = (Vec::with_capacity(doc.tokens.len() * 5), 0u32, 0u32);
        for (i, tok) in doc.tokens.iter().enumerate() {
            if tok.end_line != tok.line { continue; }
            let len = tok.end_col.saturating_sub(tok.col);
            if len == 0 { continue; }
            let prev = i.checked_sub(1).and_then(|k| doc.tokens.get(k));
            let next = doc.tokens.get(i + 1);
            let (ty, mods) = match tok.kind {
                TokKind::Keyword => (0u32, if matches!(tok.text.as_str(), "async" | "await") { 4 } else { 0 }),
                TokKind::PrimType | TokKind::ContainerType => (1, 0),
                TokKind::Number => (10, 0),
                TokKind::StringLit => (11, 0),
                TokKind::Operator | TokKind::Arrow => (12, 0),
                TokKind::At => (13, 0),
                TokKind::Comment | TokKind::DocComment => (14, 0),
                TokKind::Ident => {
                    if prev.map(|p| p.kind) == Some(TokKind::At) { (13, 0) }
                    else if matches!(prev.map(|p| p.text.as_str()), Some("module" | "use")) || next.map(|n| n.kind) == Some(TokKind::ColonColon) { (9, 0) }
                    else if prev.map(|p| p.text.as_str()) == Some("struct") { (3, 1) }
                    else if prev.map(|p| p.text.as_str()) == Some("trait") { (4, 1) }
                    else if prev.map(|p| p.text.as_str()) == Some("enum") { (5, 1) }
                    else if prev.map(|p| p.text.as_str()) == Some("fn") { (2, 1 | if i >= 2 && doc.tokens[i - 2].text == "async" { 4 } else { 0 }) }
                    else if prev.map(|p| p.text.as_str()) == Some(".") { if next.map(|n| n.text.as_str()) == Some("(") { (2, 0) } else { (8, 0) } }
                    else if next.map(|n| n.text.as_str()) == Some("(") { (2, 0) }
                    else if structs.contains(tok.text.as_str()) { (3, 0) }
                    else if traits.contains(tok.text.as_str()) { (4, 0) }
                    else if enums.contains(tok.text.as_str()) { (5, 0) }
                    else if params_set.contains(tok.text.as_str()) { (7, 0) }
                    else { (6, 0) }
                }
                _ => continue,
            };
            let dl = tok.line.saturating_sub(pl);
            let dc = if dl == 0 { tok.col.saturating_sub(pc) } else { tok.col };
            data.extend([dl, dc, len, ty, mods].into_iter().map(|v| JsonValue::Int(v as i64)));
            pl = tok.line; pc = tok.col;
        }
        JsonValue::obj(vec![("data", JsonValue::Array(data))])
    }
}

fn build_effect_quickfix(uri: &str, doc: &DocEntry, diag: &LspDiag) -> Option<JsonValue> {
    let tf = diag.target_fn_name.as_deref().and_then(|n| doc.decls.iter().find(|d| d.name == n))
        .or_else(|| doc.decls.iter().filter(|d| matches!(d.kind, SymKind::Fn | SymKind::AsyncFn) && d.decl_line <= diag.range.start_line).max_by_key(|d| d.decl_line))?;
    let line_str = doc.text.lines().nth(tf.decl_line as usize)?;
    let want_async = diag.code == "E_AWAIT_OUTSIDE_ASYNC" || diag.message.contains("effect(async)");
    let target_eff = if want_async { "effect(async)" } else { "effect(io)" };
    let mut edits = Vec::new();
    if let Some(ep) = line_str.find("effect(") {
        if let Some(cl) = line_str[ep..].find(')') {
            edits.push((LspRange { start_line: tf.decl_line, start_col: ep as u32, end_line: tf.decl_line, end_col: (ep + cl + 1) as u32 }, target_eff.into()));
        }
    } else if let Some(bp) = line_str.find('{') {
        edits.push((LspRange { start_line: tf.decl_line, start_col: bp as u32, end_line: tf.decl_line, end_col: bp as u32 }, format!("{} ", target_eff)));
    }
    if want_async && !line_str.contains("async ") {
        if let Some(fp) = line_str.find("fn ") {
            edits.push((LspRange { start_line: tf.decl_line, start_col: fp as u32, end_line: tf.decl_line, end_col: fp as u32 }, "async ".into()));
        }
    }
    if edits.is_empty() { None } else { Some(make_quickfix(&format!("Update `{}` signature to `{}`", tf.name, target_eff), uri, edits, diag, true)) }
}

fn format_decl_hover(d: &SymbolDecl, doc: &DocEntry) -> String {
    let mut md = format!("```vuro\n{}\n```", d.signature);
    if !d.trait_bounds.is_empty() { md.push_str(&format!("\n\nTrait bounds: `{}`", d.trait_bounds.join(", "))); }
    if let Some(e) = &d.effect { md.push_str(&format!("\n\nEffect capability: `effect({})`", e)); }
    if let Some(sp) = doc.mono_specializations.get(&d.name) { md.push_str(&format!("\n\nMonomorphizations: `{}`", sp.join("`, `"))); }
    if let Some(soa) = doc.soa_info.get(&d.name) { md.push_str(&format!("\n\n{}", soa)); }
    if let Some(c) = &d.doc_comment { md.push_str(&format!("\n\n---\n{}", c)); }
    md.push_str(&format!("\n\n*Module `{}`*", doc.module_id));
    md
}

fn builtin_hover(name: &str) -> Option<&'static str> {
    if let Some(&(_, sig)) = MATH_INTRINSICS.iter().find(|&&(n, _)| n == name) { return Some(sig); }
    match name {
        "Table" => Some("`Table<T>` — 16-byte SIMD-aligned Auto-SoA container (Law 1: flat non-recursive `T`)"),
        "Pool" => Some("`Pool<T>` — Generational slab allocator issuing 64-bit `(slot, gen)` `Handle<T>`"),
        "Handle" => Some("`Handle<T>` — Generational handle with ABA & UAF immunity (zero GC)"),
        "SharedSlice" => Some("`SharedSlice<T>` — Atomic-only shared view (Law 4)"),
        "Buffer" => Some("`Buffer<T>` — Linear buffer pinned via lexical `lease(buf)`"),
        "lease" => Some("`lease(buf) { ... }` — Lexical exclusive pin (Law 2: forbidden across `await`)"),
        "async" => Some("`async fn` — Zero-heap stackless enum state machine (`effect(async)`)"),
        "await" => Some("`await` — Stackless suspension point with LIFO `drop_cancel`"),
        "scope" => Some("`scope(g) { ... }` — Structured concurrency task group"),
        "effect" => Some("`effect(pure | io | async)` — Compile-time capability lattice"),
        "trait" => Some("`trait` — Zero-vtable statically devirtualized interface"),
        "i32" | "i64" | "u32" | "u64" | "u8" | "i8" | "u16" | "i16" => Some("Fixed-width Vuro integer primitive"),
        "f16" | "f32" | "f64" => Some("IEEE-754 Vuro floating-point primitive"),
        "bool" => Some("`bool` — 1-byte boolean scalar"),
        _ => None,
    }
}

fn sym_comp_kind(k: SymKind) -> i64 {
    match k {
        SymKind::Fn | SymKind::AsyncFn | SymKind::ExternFn => 3, SymKind::Method => 2,
        SymKind::Struct => 22, SymKind::Enum => 13, SymKind::Trait => 8, SymKind::Field => 5,
        _ => 6,
    }
}

fn extract_pos<'a>(params: Option<&'a JsonValue>) -> Option<(&'a str, u32, u32)> {
    let p = params?;
    let u = p.get("textDocument")?.get("uri")?.as_str()?;
    let pos = p.get("position")?;
    Some((u, pos.get("line")?.as_u32()?, pos.get("character")?.as_u32()?))
}

fn make_range(r: LspRange) -> JsonValue {
    JsonValue::obj(vec![
        ("start", JsonValue::obj(vec![("line", JsonValue::Int(r.start_line as i64)), ("character", JsonValue::Int(r.start_col as i64))])),
        ("end", JsonValue::obj(vec![("line", JsonValue::Int(r.end_line as i64)), ("character", JsonValue::Int(r.end_col as i64))])),
    ])
}

fn parse_range(r: &JsonValue) -> Option<LspRange> {
    let (s, e) = (r.get("start")?, r.get("end")?);
    Some(LspRange { start_line: s.get("line")?.as_u32()?, start_col: s.get("character")?.as_u32()?, end_line: e.get("line")?.as_u32()?, end_col: e.get("character")?.as_u32()? })
}

fn make_location(uri: &str, r: LspRange) -> JsonValue {
    JsonValue::obj(vec![("uri", JsonValue::Str(uri.into())), ("range", make_range(r))])
}

fn make_hover(md: &str, r: LspRange) -> JsonValue {
    JsonValue::obj(vec![("contents", JsonValue::obj(vec![("kind", JsonValue::Str("markdown".into())), ("value", JsonValue::Str(md.into()))])), ("range", make_range(r))])
}

fn comp_item(lbl: &str, kind: i64, det: &str) -> JsonValue {
    JsonValue::obj(vec![("label", JsonValue::Str(lbl.into())), ("kind", JsonValue::Int(kind)), ("detail", JsonValue::Str(det.into()))])
}

fn make_quickfix(title: &str, target_uri: &str, edits: Vec<(LspRange, String)>, diag: &LspDiag, pref: bool) -> JsonValue {
    let ev: Vec<JsonValue> = edits.into_iter().map(|(r, t)| JsonValue::obj(vec![("range", make_range(r)), ("newText", JsonValue::Str(t))])).collect();
    JsonValue::obj(vec![
        ("title", JsonValue::Str(title.into())), ("kind", JsonValue::Str("quickfix".into())), ("isPreferred", JsonValue::Bool(pref)),
        ("diagnostics", JsonValue::Array(vec![diag_to_json(diag)])),
        ("edit", JsonValue::obj(vec![("changes", JsonValue::obj_owned(vec![(target_uri.into(), JsonValue::Array(ev))]))])),
    ])
}

fn diag_to_json(d: &LspDiag) -> JsonValue {
    JsonValue::obj(vec![("range", make_range(d.range)), ("severity", JsonValue::Int(d.severity as i64)), ("code", JsonValue::Str(d.code.clone())), ("source", JsonValue::Str(d.source.clone())), ("message", JsonValue::Str(d.message.clone()))])
}

fn rpc_ok(id: Option<JsonValue>, res: JsonValue) -> JsonValue {
    JsonValue::obj(vec![("jsonrpc", JsonValue::Str("2.0".into())), ("id", id.unwrap_or(JsonValue::Null)), ("result", res)])
}

fn rpc_err(id: Option<JsonValue>, code: i64, msg: &str) -> JsonValue {
    JsonValue::obj(vec![("jsonrpc", JsonValue::Str("2.0".into())), ("id", id.unwrap_or(JsonValue::Null)), ("error", JsonValue::obj(vec![("code", JsonValue::Int(code)), ("message", JsonValue::Str(msg.into()))]))])
}

fn publish_diags(uri: &str, ds: Vec<JsonValue>) -> JsonValue {
    JsonValue::obj(vec![("jsonrpc", JsonValue::Str("2.0".into())), ("method", JsonValue::Str("textDocument/publishDiagnostics".into())), ("params", JsonValue::obj(vec![("uri", JsonValue::Str(uri.into())), ("diagnostics", JsonValue::Array(ds))]))])
}
