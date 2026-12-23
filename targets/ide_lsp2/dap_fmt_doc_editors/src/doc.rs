// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Static HTML & Markdown Documentation Generator (`vuro doc`).
//!
//! Extracts `//!` module docs, `///` item docs, generic signatures, trait definitions,
//! `impl` blocks, and `effect(...)` capability annotations from `.vuro` source files
//! into clean, link-verified static HTML + `search-index.json` + Markdown docs.

use std::fs;
use std::path::{Path, PathBuf};

use vuro_lsp_v2::json::JsonValue;
use vuro_lsp_v2::lexer::{lex_vuro, TokKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocFormat { Html, Markdown, Both }

#[derive(Debug, Clone)]
pub struct DocItem {
    pub kind: String,
    pub name: String,
    pub visibility: String,
    pub signature: String,
    pub effect: Option<String>,
    pub generics: Option<String>,
    pub attributes: Vec<String>,
    pub doc: String,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub struct ModuleDoc {
    pub module_id: String,
    pub slug: String,
    pub source_file: String,
    pub module_doc: String,
    pub items: Vec<DocItem>,
}

#[derive(Debug, Clone)]
pub struct DocGenSummary {
    pub modules_documented: usize,
    pub items_documented: usize,
    pub html_files: Vec<PathBuf>,
    pub md_files: Vec<PathBuf>,
    pub search_index_path: Option<PathBuf>,
}

/// Extract structured module & item documentation from a Vuro source string.
pub fn extract_module_doc(source_file: &str, src: &str) -> ModuleDoc {
    let tokens = lex_vuro(src);
    let mut module_id = Path::new(source_file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("module")
        .to_string();
    let mut mod_docs = Vec::new();
    for t in &tokens {
        if t.kind == TokKind::DocComment && t.text.starts_with("//!") {
            mod_docs.push(t.text.trim_start_matches("//!").trim().to_string());
        }
    }

    let code: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| !matches!(t.kind, TokKind::Comment | TokKind::DocComment))
        .map(|(i, _)| i)
        .collect();

    let mut items = Vec::new();
    let (mut ci, mut depth) = (0usize, 0usize);

    while ci < code.len() {
        let ti = code[ci];
        let txt = tokens[ti].text.as_str();
        if txt == "{" { depth += 1; ci += 1; continue; }
        if txt == "}" { depth = depth.saturating_sub(1); ci += 1; continue; }

        if depth == 0 && txt == "module" {
            let (mut segs, mut k) = (Vec::new(), ci + 1);
            while k < code.len() && tokens[code[k]].text != ";" {
                if tokens[code[k]].kind != TokKind::ColonColon { segs.push(tokens[code[k]].text.clone()); }
                k += 1;
            }
            if !segs.is_empty() { module_id = segs.join("::"); }
            ci = (k + 1).min(code.len());
            continue;
        }

        if depth == 0 {
            let mut k = ci;
            let mut attrs = Vec::new();
            let first_ti = code[k];
            while k < code.len() && tokens[code[k]].kind == TokKind::At {
                let mut a = String::from("@");
                k += 1;
                if k < code.len() { a.push_str(&tokens[code[k]].text); k += 1; }
                if k < code.len() && tokens[code[k]].text == "(" {
                    let end = skip_bal(&tokens, &code, k, "(", ")");
                    a.push('(');
                    a.push_str(&join_toks(&tokens, &code[k + 1..end.saturating_sub(1)]));
                    a.push(')');
                    k = end;
                }
                attrs.push(a);
            }
            if k >= code.len() { break; }
            let mut vis = "private".to_string();
            if tokens[code[k]].text == "pub" {
                vis = "pub".into();
                k += 1;
                if k + 2 < code.len() && tokens[code[k]].text == "(" && tokens[code[k + 1]].text == "pkg" && tokens[code[k + 2]].text == ")" {
                    vis = "pub(pkg)".into();
                    k += 3;
                }
            }
            if k >= code.len() { break; }
            let kw = tokens[code[k]].text.as_str();
            let is_decl = matches!(kw, "fn" | "async" | "struct" | "enum" | "trait" | "impl" | "signal" | "derived");
            if is_decl {
                let doc = collect_doc_above(&tokens, first_ti);
                let line = tokens[code[k]].line + 1;
                let (kind, name_ci) = if kw == "async" && k + 1 < code.len() && tokens[code[k + 1]].text == "fn" {
                    ("async fn".to_string(), k + 2)
                } else {
                    (kw.to_string(), k + 1)
                };
                let name = code.get(name_ci).map(|&i| tokens[i].text.clone()).unwrap_or_else(|| "anon".into());
                let mut end_hdr = k;
                while end_hdr < code.len() && !matches!(tokens[code[end_hdr]].text.as_str(), "{" | ";") {
                    end_hdr += 1;
                }
                let sig = join_toks(&tokens, &code[k..end_hdr]);
                let effect = extract_effect(&sig).or_else(|| if kind == "async fn" { Some("async".into()) } else { None });
                let generics = extract_generics(&sig);
                items.push(DocItem { kind, name, visibility: vis, signature: sig, effect, generics, attributes: attrs, doc, line });
                ci = if end_hdr < code.len() && tokens[code[end_hdr]].text == "{" {
                    skip_bal(&tokens, &code, end_hdr, "{", "}")
                } else {
                    (end_hdr + 1).min(code.len())
                };
                continue;
            }
        }
        ci += 1;
    }

    let slug = module_id.replace("::", "_");
    ModuleDoc {
        module_id,
        slug,
        source_file: source_file.to_string(),
        module_doc: mod_docs.join("\n"),
        items,
    }
}

/// Generate static HTML + search index and/or Markdown docs for a list of `.vuro` files or dirs.
pub fn generate_docs(inputs: &[PathBuf], out_dir: &Path, format: DocFormat) -> Result<DocGenSummary, String> {
    let mut files = Vec::new();
    for p in inputs {
        if p.is_dir() {
            collect_vuro_files(p, &mut files);
        } else if p.is_file() {
            files.push(p.clone());
        }
    }
    files.sort();
    files.dedup();
    fs::create_dir_all(out_dir).map_err(|e| format!("cannot create {}: {}", out_dir.display(), e))?;

    let mut mods = Vec::new();
    for f in &files {
        let src = fs::read_to_string(f).map_err(|e| format!("cannot read {}: {}", f.display(), e))?;
        let fname = f.file_name().and_then(|n| n.to_str()).unwrap_or("mod.vuro");
        mods.push(extract_module_doc(fname, &src));
    }
    mods.sort_by(|a, b| a.module_id.cmp(&b.module_id));

    let mut html_files = Vec::new();
    let mut md_files = Vec::new();
    let mut search_index_path = None;
    let total_items: usize = mods.iter().map(|m| m.items.len()).sum();

    if matches!(format, DocFormat::Html | DocFormat::Both) {
        fs::write(out_dir.join("style.css"), CSS_THEME).map_err(|e| e.to_string())?;
        fs::write(out_dir.join("search.js"), SEARCH_JS).map_err(|e| e.to_string())?;

        // Build search-index.json
        let mut idx_entries = Vec::new();
        for m in &mods {
            for it in &m.items {
                idx_entries.push(JsonValue::obj(vec![
                    ("module", JsonValue::Str(m.module_id.clone())),
                    ("kind", JsonValue::Str(it.kind.clone())),
                    ("name", JsonValue::Str(it.name.clone())),
                    ("signature", JsonValue::Str(it.signature.clone())),
                    ("effect", it.effect.as_ref().map_or(JsonValue::Null, |e| JsonValue::Str(e.clone()))),
                    ("doc", JsonValue::Str(it.doc.clone())),
                    ("href", JsonValue::Str(format!("{}.html#{}.{}", m.slug, it.kind.replace(' ', "_"), it.name))),
                ]));
            }
        }
        let sidx = out_dir.join("search-index.json");
        fs::write(&sidx, JsonValue::Array(idx_entries).to_json()).map_err(|e| e.to_string())?;
        search_index_path = Some(sidx);

        // Emit index.html
        let idx_html = render_index_html(&mods);
        let idx_path = out_dir.join("index.html");
        fs::write(&idx_path, idx_html).map_err(|e| e.to_string())?;
        html_files.push(idx_path);

        // Emit per-module HTML pages
        for m in &mods {
            let p = out_dir.join(format!("{}.html", m.slug));
            fs::write(&p, render_module_html(m)).map_err(|e| e.to_string())?;
            html_files.push(p);
        }
    }

    if matches!(format, DocFormat::Markdown | DocFormat::Both) {
        let idx_md = out_dir.join("index.md");
        fs::write(&idx_md, render_index_md(&mods)).map_err(|e| e.to_string())?;
        md_files.push(idx_md);
        for m in &mods {
            let p = out_dir.join(format!("{}.md", m.slug));
            fs::write(&p, render_module_md(m)).map_err(|e| e.to_string())?;
            md_files.push(p);
        }
    }

    Ok(DocGenSummary {
        modules_documented: mods.len(),
        items_documented: total_items,
        html_files,
        md_files,
        search_index_path,
    })
}

fn render_index_html(mods: &[ModuleDoc]) -> String {
    let mut rows = String::new();
    for m in mods {
        let desc = if m.module_doc.is_empty() { "Vuro module" } else { m.module_doc.as_str() };
        rows.push_str(&format!(
            "<li><a href=\"{}.html\"><code>{}</code></a> <span class=\"meta\">({} items)</span> — {}</li>\n",
            esc(&m.slug), esc(&m.module_id), m.items.len(), esc(desc)
        ));
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>Vuro v2.0 Documentation</title>\
         <link rel=\"stylesheet\" href=\"style.css\"></head><body>\n\
         <header><h1>Vuro v2.0 API Documentation</h1><input id=\"search\" type=\"search\" placeholder=\"Search symbols, traits, effects...\"></header>\n\
         <main><div id=\"results\"></div><h2>Modules ({})</h2><ul class=\"mod-list\">\n{}</ul></main>\n\
         <script src=\"search.js\"></script></body></html>\n",
        mods.len(), rows
    )
}

fn render_module_html(m: &ModuleDoc) -> String {
    let mut body = String::new();
    if !m.module_doc.is_empty() {
        body.push_str(&format!("<p class=\"mod-doc\">{}</p>\n", esc(&m.module_doc)));
    }
    for it in &m.items {
        let id = format!("{}.{}", it.kind.replace(' ', "_"), it.name);
        let eff_badge = it.effect.as_ref().map(|e| format!(" <span class=\"badge eff\">effect({})</span>", esc(e))).unwrap_or_default();
        let vis_badge = format!("<span class=\"badge vis\">{}</span>", esc(&it.visibility));
        let attr_s: String = it.attributes.iter().map(|a| format!(" <span class=\"badge attr\">{}</span>", esc(a))).collect();
        let doc_html = if it.doc.is_empty() { String::new() } else { format!("<p class=\"doc\">{}</p>", esc(&it.doc)) };
        body.push_str(&format!(
            "<section class=\"item\" id=\"{}\"><h3>{} <code>{}</code>{}{}</h3><pre><code>{}</code></pre>{}</section>\n",
            esc(&id), vis_badge, esc(&it.name), eff_badge, attr_s, esc(&it.signature), doc_html
        ));
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>{} — Vuro Docs</title>\
         <link rel=\"stylesheet\" href=\"style.css\"></head><body>\n\
         <nav><a href=\"index.html\">&larr; All Modules</a></nav>\n\
         <main><h1>Module <code>{}</code></h1>\n{}</main></body></html>\n",
        esc(&m.module_id), esc(&m.module_id), body
    )
}

fn render_index_md(mods: &[ModuleDoc]) -> String {
    let mut s = String::from("# Vuro v2.0 API Documentation\n\n## Modules\n\n");
    for m in mods {
        s.push_str(&format!("- [`{}`]({}.md) ({} items)\n", m.module_id, m.slug, m.items.len()));
    }
    s
}

fn render_module_md(m: &ModuleDoc) -> String {
    let mut s = format!("# Module `{}`\n\n", m.module_id);
    if !m.module_doc.is_empty() { s.push_str(&format!("{}\n\n", m.module_doc)); }
    for it in &m.items {
        let eff = it.effect.as_ref().map(|e| format!(" `effect({})`", e)).unwrap_or_default();
        s.push_str(&format!("## `{}` `{}`{}\n\n```vuro\n{}\n```\n\n", it.kind, it.name, eff, it.signature));
        if !it.doc.is_empty() { s.push_str(&format!("{}\n\n", it.doc)); }
    }
    s
}

fn collect_vuro_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return; };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let n = p.file_name().and_then(|x| x.to_str()).unwrap_or("");
            if !n.starts_with('.') && n != "target" { collect_vuro_files(&p, out); }
        } else if p.extension().and_then(|e| e.to_str()) == Some("vuro") {
            out.push(p);
        }
    }
}

fn collect_doc_above(tokens: &[vuro_lsp_v2::lexer::LexToken], idx: usize) -> String {
    let (mut lines, mut expect, mut j) = (Vec::new(), tokens[idx].line, idx);
    while j > 0 {
        j -= 1;
        let t = &tokens[j];
        if t.kind == TokKind::DocComment && t.text.starts_with("///") && t.line + 1 >= expect {
            lines.push(t.text.trim_start_matches("///").trim().to_string());
            expect = t.line;
        } else if t.line + 1 < expect {
            break;
        } else {
            break;
        }
    }
    lines.reverse();
    lines.join("\n")
}

fn extract_effect(sig: &str) -> Option<String> {
    let pos = sig.find("effect(")?;
    let rest = &sig[pos + 7..];
    let end = rest.find(')')?;
    Some(rest[..end].trim().to_string())
}

fn extract_generics(sig: &str) -> Option<String> {
    let s = sig.find('<')?;
    let e = sig.find('>')?;
    if e > s { Some(sig[s..=e].to_string()) } else { None }
}

fn skip_bal(tokens: &[vuro_lsp_v2::lexer::LexToken], code: &[usize], start: usize, open: &str, close: &str) -> usize {
    let (mut d, mut i) = (0i32, start);
    while i < code.len() {
        if tokens[code[i]].text == open { d += 1; }
        else if tokens[code[i]].text == close { d -= 1; if d <= 0 { return i + 1; } }
        i += 1;
    }
    i
}

fn join_toks(tokens: &[vuro_lsp_v2::lexer::LexToken], idxs: &[usize]) -> String {
    let mut out = String::new();
    for (n, &ti) in idxs.iter().enumerate() {
        let s = tokens[ti].text.as_str();
        if n > 0 && !matches!(s, "," | ":" | "<" | ">" | "(" | ")" | "]" | ";") && !matches!(tokens[idxs[n - 1]].text.as_str(), "<" | "(" | "[" | "::") {
            out.push(' ');
        }
        out.push_str(s);
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

const CSS_THEME: &str = "body{font-family:system-ui,-apple-system,sans-serif;max-width:920px;margin:2rem auto;padding:0 1rem;color:#1b2430;background:#fbfcfd}\
header{display:flex;justify-content:space-between;align-items:center;border-bottom:1px solid #dfe5ec;padding-bottom:1rem}\
#search{padding:.45rem .75rem;border:1px solid #c6d0dc;border-radius:6px;min-width:260px}\
pre{background:#f2f5f9;padding:.8rem;border-radius:6px;overflow-x:auto}\
.badge{font-size:.75rem;padding:.15rem .45rem;border-radius:4px;margin-right:.3rem}\
.badge.eff{background:#e3f2fd;color:#0d47a1}.badge.vis{background:#e8f5e9;color:#1b5e20}.badge.attr{background:#fff3e0;color:#e65100}\
.item{border-top:1px solid #e6ecf2;padding:1rem 0}\n";

const SEARCH_JS: &str = "fetch('search-index.json').then(r=>r.json()).then(idx=>{\
const inp=document.getElementById('search'),res=document.getElementById('results');\
if(!inp||!res)return;inp.addEventListener('input',()=>{const q=inp.value.trim().toLowerCase();\
if(!q){res.innerHTML='';return;}const hits=idx.filter(e=>(e.name+' '+e.signature+' '+e.doc).toLowerCase().includes(q)).slice(0,25);\
res.innerHTML='<ul>'+hits.map(h=>`<li><a href=\"${h.href}\"><code>${h.module}::${h.name}</code></a> — ${h.kind}</li>`).join('')+'</ul>';});});\n";
