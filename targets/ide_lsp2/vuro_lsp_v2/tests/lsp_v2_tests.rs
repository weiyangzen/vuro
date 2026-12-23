// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end tests for `vuro-lsp` v2 (50-file workspace, cross-file goto-def, references,
//! 17-file workspace rename, hover, completion, inlay hints, code actions, semantic tokens,
//! diagnostics, 1,000 fuzzed partial edits, and <25ms P99 latency).

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use vuro_lsp_v2::{parse_json, path_to_uri, read_framed_message, uri_to_path, JsonValue, LspServer};
use vuro_v20_modules_incr::{build_project_incremental, resolve_project_graph};

fn temp_ws(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("vuro_lsp_v2_{}_{}", tag, nanos));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    dir
}

fn build_50_file_workspace(root: &Path) {
    fs::write(root.join("vuro.toml"), "[package]\nname = \"ws50\"\nversion = \"2.0.0\"\nedition = \"2026\"\nlicense = \"Apache-2.0\"\nentry = \"src/m49.vuro\"\n").unwrap();
    fs::write(root.join("src/m00.vuro"), "\
module ws50::m00;

/// Scale an integer value deterministically.
pub fn shared_scale(v: i32) -> i32 effect(pure) {
    let doubled = v * 2;
    return doubled + 1;
}

pub trait Measurable { fn measure(self) -> i32 effect(pure); }
pub struct Vec2<T> { x: T, y: T }
impl Measurable for Vec2<i32> {
    fn measure(self) -> i32 effect(pure) { return self.x + self.y; }
}
pub fn norm_demo(a: i32) -> i32 effect(pure) {
    let p = Vec2::<i32> { x: a, y: 3 };
    return p.measure();
}
").unwrap();
    for i in 1..=16usize {
        fs::write(root.join(format!("src/m{:02}.vuro", i)), format!("module ws50::m{i:02};\nuse ws50::m00::shared_scale;\n\npub fn compute_{i:02}(x: i32) -> i32 effect(pure) {{\n    let base = shared_scale(x);\n    return base + {i};\n}}\n")).unwrap();
    }
    for i in 17..50usize {
        let p = i - 1;
        let code = if i % 10 == 9 {
            format!("module ws50::m{i:02};\nuse ws50::m{p:02}::compute_{p:02};\npub async fn compute_{i:02}(port: i32) -> i32 effect(async) {{\n    let s = tcp_connect(port);\n    await sock_send(s);\n    sock_close(s);\n    return {i};\n}}\n")
        } else if i % 5 == 0 {
            format!("module ws50::m{i:02};\nuse ws50::m{p:02}::compute_{p:02};\npub struct Pair_{i:02}<T> {{ first: T, second: T }}\npub fn id_{i:02}<T>(v: T) -> T effect(pure) {{ return v; }}\npub fn compute_{i:02}(x: i32) -> i32 effect(pure) {{\n    let p = Pair_{i:02}::<i32> {{ first: x, second: {i} }};\n    let r = id_{i:02}(p.first);\n    return r + p.second;\n}}\n")
        } else {
            format!("module ws50::m{i:02};\nuse ws50::m{p:02}::compute_{p:02};\npub fn compute_{i:02}(x: i32) -> i32 effect(pure) {{ return x * 2 + {i}; }}\n")
        };
        fs::write(root.join(format!("src/m{:02}.vuro", i)), code).unwrap();
    }
}

fn frame(v: &JsonValue) -> Vec<u8> { let s = v.to_json(); format!("Content-Length: {}\r\n\r\n{}", s.len(), s).into_bytes() }
fn req(id: i64, m: &str, p: JsonValue) -> JsonValue { JsonValue::obj(vec![("jsonrpc", JsonValue::Str("2.0".into())), ("id", JsonValue::Int(id)), ("method", JsonValue::Str(m.into())), ("params", p)]) }
fn notif(m: &str, p: JsonValue) -> JsonValue { JsonValue::obj(vec![("jsonrpc", JsonValue::Str("2.0".into())), ("method", JsonValue::Str(m.into())), ("params", p)]) }
fn td_pos(uri: &str, l: i64, c: i64) -> JsonValue { JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(uri.into()))])), ("position", JsonValue::obj(vec![("line", JsonValue::Int(l)), ("character", JsonValue::Int(c))]))]) }
fn did_open(uri: &str, text: &str) -> JsonValue { notif("textDocument/didOpen", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(uri.into())), ("text", JsonValue::Str(text.into()))]))])) }
fn did_change(uri: &str, ver: i64, text: &str) -> JsonValue { notif("textDocument/didChange", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(uri.into())), ("version", JsonValue::Int(ver))])), ("contentChanges", JsonValue::Array(vec![JsonValue::obj(vec![("text", JsonValue::Str(text.into()))])]))])) }

fn apply_ws_edit(edit: &JsonValue) -> usize {
    let JsonValue::Object(entries) = edit.get("changes").unwrap() else { panic!("bad changes"); };
    let mut n = 0;
    for (uri, val) in entries {
        let p = uri_to_path(uri).unwrap();
        let src = fs::read_to_string(&p).unwrap();
        let mut offs = vec![0usize];
        for l in src.split_inclusive('\n') { offs.push(offs.last().unwrap() + l.len()); }
        let mut spans: Vec<(usize, usize, String)> = val.as_array().unwrap().iter().map(|te| {
            let r = te.get("range").unwrap();
            let s = offs[r.get("start").unwrap().get("line").unwrap().as_usize().unwrap()] + r.get("start").unwrap().get("character").unwrap().as_usize().unwrap();
            let e = offs[r.get("end").unwrap().get("line").unwrap().as_usize().unwrap()] + r.get("end").unwrap().get("character").unwrap().as_usize().unwrap();
            (s, e, te.get("newText").unwrap().as_str().unwrap().into())
        }).collect();
        spans.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out = src;
        for (s, e, nt) in spans { out.replace_range(s..e, &nt); }
        fs::write(&p, out).unwrap();
        n += 1;
    }
    n
}

#[test]
fn test_50_file_workspace_lsp_features_and_17_file_rename() {
    let root = temp_ws("full50");
    build_50_file_workspace(&root);
    let (m00_u, m05_u, m20_u) = (path_to_uri(&root.join("src/m00.vuro")), path_to_uri(&root.join("src/m05.vuro")), path_to_uri(&root.join("src/m20.vuro")));
    let (m00_s, m05_s, m20_s) = (fs::read_to_string(root.join("src/m00.vuro")).unwrap(), fs::read_to_string(root.join("src/m05.vuro")).unwrap(), fs::read_to_string(root.join("src/m20.vuro")).unwrap());

    let mut srv = LspServer::new();
    srv.handle_message(&req(1, "initialize", JsonValue::obj(vec![("rootUri", JsonValue::Str(path_to_uri(&root)))])));
    assert_eq!(srv.db.docs.len(), 50);
    for (u, s) in [(&m00_u, &m00_s), (&m05_u, &m05_s), (&m20_u, &m20_s)] {
        let out = srv.handle_message(&did_open(u, s));
        assert!(out[0].get("params").unwrap().get("diagnostics").unwrap().as_array().unwrap().is_empty());
    }

    // Cross-file definition + references + hover + inlayHint + semanticTokens
    let def = srv.handle_message(&req(2, "textDocument/definition", td_pos(&m05_u, 4, 16)));
    assert_eq!(def[0].get("result").unwrap().get("uri").and_then(JsonValue::as_str), Some(m00_u.as_str()));

    let refs = srv.handle_message(&req(3, "textDocument/references", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(m05_u.clone()))])), ("position", JsonValue::obj(vec![("line", JsonValue::Int(4)), ("character", JsonValue::Int(16))])), ("context", JsonValue::obj(vec![("includeDeclaration", JsonValue::Bool(true))]))])));
    assert!(refs[0].get("result").unwrap().as_array().unwrap().len() >= 33);

    let hov = srv.handle_message(&req(4, "textDocument/hover", td_pos(&m05_u, 4, 16)));
    let hmd = hov[0].get("result").unwrap().get("contents").unwrap().get("value").unwrap().as_str().unwrap();
    assert!(hmd.contains("fn shared_scale(v: i32) -> i32 effect(pure)") && hmd.contains("Scale an integer"));

    let ih = srv.handle_message(&req(5, "textDocument/inlayHint", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(m20_u))])), ("range", JsonValue::obj(vec![("start", JsonValue::obj(vec![("line", JsonValue::Int(0)), ("character", JsonValue::Int(0))])), ("end", JsonValue::obj(vec![("line", JsonValue::Int(20)), ("character", JsonValue::Int(0))]))]))])));
    let labels: Vec<&str> = ih[0].get("result").unwrap().as_array().unwrap().iter().filter_map(|h| h.get("label").and_then(JsonValue::as_str)).collect();
    assert!(labels.iter().any(|l| l.contains("Pair_20<i32>")) && labels.iter().any(|l| l.contains("::<i32>")));

    let sem = srv.handle_message(&req(6, "textDocument/semanticTokens/full", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(m00_u.clone()))]))])));
    let sd = sem[0].get("result").unwrap().get("data").unwrap().as_array().unwrap();
    assert!(!sd.is_empty() && sd.len() % 5 == 0);

    // Completions: dot fields, `::` exports, math intrinsics
    let dot_s = format!("{}\nfn c1(a: i32) -> i32 effect(pure) {{\n    let p = Vec2::<i32> {{ x: a, y: 1 }};\n    let q = p.\n    return 0;\n}}\n", m00_s);
    srv.handle_message(&did_change(&m00_u, 2, &dot_s));
    let dl = dot_s.lines().position(|l| l.contains("let q = p.")).unwrap() as i64;
    let dc = dot_s.lines().nth(dl as usize).unwrap().len() as i64;
    let dcomp: Vec<String> = srv.handle_message(&req(7, "textDocument/completion", td_pos(&m00_u, dl, dc)))[0].get("result").unwrap().as_array().unwrap().iter().filter_map(|x| x.get("label").and_then(JsonValue::as_str).map(str::to_string)).collect();
    assert!(dcomp.iter().any(|x| x == "x") && dcomp.iter().any(|x| x == "measure"));

    let mod_s = format!("{}\nfn c2() -> i32 effect(pure) {{\n    let a = ws50::m00::\n    let b = sq\n    return 0;\n}}\n", m05_s);
    srv.handle_message(&did_change(&m05_u, 2, &mod_s));
    let ml = mod_s.lines().position(|l| l.contains("ws50::m00::")).unwrap() as i64;
    let mc = mod_s.lines().nth(ml as usize).unwrap().len() as i64;
    let mcomp: Vec<String> = srv.handle_message(&req(8, "textDocument/completion", td_pos(&m05_u, ml, mc)))[0].get("result").unwrap().as_array().unwrap().iter().filter_map(|x| x.get("label").and_then(JsonValue::as_str).map(str::to_string)).collect();
    assert!(mcomp.iter().any(|x| x == "shared_scale") && mcomp.iter().any(|x| x == "Vec2"));
    let xl = mod_s.lines().position(|l| l.contains("let b = sq")).unwrap() as i64;
    let xc = mod_s.lines().nth(xl as usize).unwrap().len() as i64;
    let xcomp: Vec<String> = srv.handle_message(&req(9, "textDocument/completion", td_pos(&m05_u, xl, xc)))[0].get("result").unwrap().as_array().unwrap().iter().filter_map(|x| x.get("label").and_then(JsonValue::as_str).map(str::to_string)).collect();
    assert!(xcomp.iter().any(|x| x == "sqrt"));

    // Restore and test 17-file workspace rename
    srv.handle_message(&did_change(&m00_u, 3, &m00_s));
    srv.handle_message(&did_change(&m05_u, 3, &m05_s));
    let ren = srv.handle_message(&req(10, "textDocument/rename", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(m05_u))])), ("position", JsonValue::obj(vec![("line", JsonValue::Int(4)), ("character", JsonValue::Int(16))])), ("newName", JsonValue::Str("scale_factor_v2".into()))])));
    assert_eq!(apply_ws_edit(ren[0].get("result").unwrap()), 17);
    let graph = resolve_project_graph(&root).expect("50-module graph must resolve after 17-file rename");
    assert_eq!(graph.modules.len(), 50);
    assert!(graph.modules["ws50::m00"].symbols.contains_key("scale_factor_v2"));

    // Verify incremental compiler passes on a 16-file renamed workspace
    let bdir = temp_ws("renbuild");
    fs::write(bdir.join("vuro.toml"), "[package]\nname = \"rb\"\nversion = \"2.0.0\"\nedition = \"2026\"\nlicense = \"Apache-2.0\"\n").unwrap();
    fs::write(bdir.join("src/m00.vuro"), "module rb::m00;\npub fn base_fn(x: i32) -> i32 effect(pure) { return x + 1; }\n").unwrap();
    for i in 1..16usize { fs::write(bdir.join(format!("src/m{:02}.vuro", i)), format!("module rb::m{i:02};\nuse rb::m00::base_fn;\npub fn f_{i:02}(x: i32) -> i32 effect(pure) {{ return x + {i}; }}\n")).unwrap(); }
    let mut bsrv = LspServer::new();
    bsrv.handle_message(&req(1, "initialize", JsonValue::obj(vec![("rootUri", JsonValue::Str(path_to_uri(&bdir)))])));
    let bm00 = path_to_uri(&bdir.join("src/m00.vuro"));
    let bren = bsrv.handle_message(&req(2, "textDocument/rename", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(bm00))])), ("position", JsonValue::obj(vec![("line", JsonValue::Int(1)), ("character", JsonValue::Int(8))])), ("newName", JsonValue::Str("base_fn_v2".into()))])));
    assert_eq!(apply_ws_edit(bren[0].get("result").unwrap()), 16);
    assert_eq!(build_project_incremental(&bdir, Some(&bdir.join(".vuro_cache"))).unwrap().total_modules, 16);
    let _ = fs::remove_dir_all(&bdir);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_diagnostics_and_code_actions_all_error_classes() {
    let root = temp_ws("diags");
    fs::write(root.join("vuro.toml"), "[package]\nname = \"diagpkg\"\nversion = \"2.0.0\"\nedition = \"2026\"\nlicense = \"Apache-2.0\"\n").unwrap();
    fs::write(root.join("src/a.vuro"), "module diagpkg::a;\nuse diagpkg::b::fb;\npub fn fa(x: i32) -> i32 effect(pure) { return x; }\n").unwrap();
    fs::write(root.join("src/b.vuro"), "module diagpkg::b;\nuse diagpkg::a::fa;\npub fn fb(x: i32) -> i32 effect(pure) { return x; }\n").unwrap();
    fs::write(root.join("src/util.vuro"), "module diagpkg::util;\npub fn helper_add(a: i32, b: i32) -> i32 effect(pure) { return a + b; }\n").unwrap();

    let mut srv = LspServer::new();
    srv.handle_message(&req(1, "initialize", JsonValue::obj(vec![("rootUri", JsonValue::Str(path_to_uri(&root)))])));

    let diag_codes = |out: &[JsonValue]| -> Vec<String> {
        out[0].get("params").unwrap().get("diagnostics").unwrap().as_array().unwrap().iter().filter_map(|d| d.get("code").and_then(JsonValue::as_str).map(str::to_string)).collect()
    };
    let ca_titles = |srv: &mut LspServer, id: i64, uri: &str| -> Vec<String> {
        srv.handle_message(&req(id, "textDocument/codeAction", JsonValue::obj(vec![("textDocument", JsonValue::obj(vec![("uri", JsonValue::Str(uri.into()))])), ("range", JsonValue::obj(vec![("start", JsonValue::obj(vec![("line", JsonValue::Int(0)), ("character", JsonValue::Int(0))])), ("end", JsonValue::obj(vec![("line", JsonValue::Int(12)), ("character", JsonValue::Int(0))]))]))])))[0].get("result").unwrap().as_array().unwrap().iter().filter_map(|a| a.get("title").and_then(JsonValue::as_str).map(str::to_string)).collect()
    };

    let au = path_to_uri(&root.join("src/a.vuro"));
    assert!(diag_codes(&srv.handle_message(&did_open(&au, &fs::read_to_string(root.join("src/a.vuro")).unwrap()))).contains(&"E_IMPORT_CYCLE".into()));

    let bu = path_to_uri(&root.join("src/bad_async.vuro"));
    assert!(diag_codes(&srv.handle_message(&did_open(&bu, "module diagpkg::bad_async;\npub async fn bl(b: i32) -> i32 effect(async) {\n    let s = tcp_connect(80);\n    lease(b) { await sock_send(s); }\n    sock_close(s);\n    return 0;\n}\n"))).contains(&"E_LEASE_ACROSS_AWAIT".into()));

    let gu = path_to_uri(&root.join("src/bad_trait.vuro"));
    assert!(diag_codes(&srv.handle_message(&did_open(&gu, "module diagpkg::bad_trait;\ntrait Printable { fn show(self) -> i32 effect(pure); }\nstruct Unbound { v: i32 }\nfn use_it<T: Printable>(x: T) -> i32 effect(pure) { return x.show(); }\nfn main_test() -> i32 effect(pure) { let u = Unbound { v: 7 }; return use_it::<Unbound>(u); }\n"))).contains(&"E_TRAIT_UNSATISFIED".into()));
    assert!(ca_titles(&mut srv, 2, &gu).iter().any(|t| t.contains("Implement trait `Printable` for `Unbound`")));

    let mu = path_to_uri(&root.join("src/miss_imp.vuro"));
    srv.handle_message(&did_open(&mu, "module diagpkg::miss_imp;\nfn call_it(x: i32) -> i32 effect(pure) { return helper_add(x, 1); }\n"));
    assert!(ca_titles(&mut srv, 3, &mu).iter().any(|t| t.contains("use diagpkg::util::helper_add;")));

    let eu = path_to_uri(&root.join("src/bad_eff.vuro"));
    assert!(diag_codes(&srv.handle_message(&did_open(&eu, "module diagpkg::bad_eff;\npub fn sync_await(p: i32) -> i32 effect(pure) { let s = tcp_connect(p); await sock_send(s); sock_close(s); return 0; }\n"))).contains(&"E_AWAIT_OUTSIDE_ASYNC".into()));
    assert!(ca_titles(&mut srv, 4, &eu).iter().any(|t| t.contains("effect(async)")));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_1000_fuzzed_partial_edits_and_p99_under_25ms() {
    let root = temp_ws("perf50");
    build_50_file_workspace(&root);
    let mut srv = LspServer::new();
    srv.handle_message(&req(1, "initialize", JsonValue::obj(vec![("rootUri", JsonValue::Str(path_to_uri(&root)))])));
    let u = path_to_uri(&root.join("src/m48.vuro"));
    let base = fs::read_to_string(root.join("src/m48.vuro")).unwrap();
    srv.handle_message(&did_open(&u, &base));

    let (mut du, mut hu, mut cu) = (Vec::with_capacity(100), Vec::with_capacity(100), Vec::with_capacity(100));
    for k in 0..100i64 {
        let ed = format!("module ws50::m48;\nuse ws50::m47::compute_47;\npub fn compute_48(x: i32) -> i32 effect(pure) {{ let v = x * 2 + {}; return v; }}\n", 48 + k);
        let t0 = Instant::now(); srv.handle_message(&did_change(&u, k + 2, &ed)); du.push(t0.elapsed().as_micros() as u64);
        let t1 = Instant::now(); srv.handle_message(&req(1000 + k, "textDocument/hover", td_pos(&u, 2, 10))); hu.push(t1.elapsed().as_micros() as u64);
        let t2 = Instant::now(); srv.handle_message(&req(2000 + k, "textDocument/completion", td_pos(&u, 2, 55))); cu.push(t2.elapsed().as_micros() as u64);
    }
    du.sort_unstable(); hu.sort_unstable(); cu.sort_unstable();
    assert!((du[98] as f64) / 1000.0 < 25.0 && (hu[98] as f64) / 1000.0 < 25.0 && (cu[98] as f64) / 1000.0 < 25.0);

    let frags = ["fn ", "async fn ", "struct S<T: ", "trait Tr {", "impl ", "let x = ", "use ws50::m00::", "lease(b) { await ", "effect(", ")))", "{{{", "/*", "\"unterm", "0x", "::<i32>", "Vec2.", "return ", "\n", "€", ";"];
    let (mut st, mut buf) = (0x9E37_79B9_7F4A_7C15u64, base);
    for step in 0..1000usize {
        st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let cc = buf.chars().count();
        match (st >> 32) % 3 {
            0 => {
                let p = if cc == 0 { 0 } else { ((st >> 16) as usize) % (cc + 1) };
                let bi = buf.char_indices().nth(p).map(|(i, _)| i).unwrap_or(buf.len());
                buf.insert_str(bi, frags[(st as usize) % frags.len()]);
            }
            1 if cc > 0 => {
                let sc = ((st >> 16) as usize) % cc;
                let dl = (((st >> 8) as usize) % 12).min(cc - sc);
                let s = buf.char_indices().nth(sc).map(|(i, _)| i).unwrap_or(0);
                let e = buf.char_indices().nth(sc + dl).map(|(i, _)| i).unwrap_or(buf.len());
                buf.replace_range(s..e, "");
            }
            _ => if buf.len() > 600 { buf.truncate(buf.char_indices().take(40).last().map(|(i, _)| i).unwrap_or(0)); } else { buf.push_str(frags[step % frags.len()]); }
        }
        srv.handle_message(&did_change(&u, 5000 + step as i64, &buf));
    }

    let mut sin = Vec::new();
    sin.extend(frame(&req(1, "initialize", JsonValue::obj(vec![]))));
    sin.extend(frame(&req(2, "shutdown", JsonValue::Null)));
    sin.extend(frame(&notif("exit", JsonValue::Null)));
    let (mut sout, mut s2) = (Vec::new(), LspServer::new());
    assert_eq!(s2.run_stdio(Cursor::new(sin), &mut sout).unwrap(), 0);
    let (mut cur, mut cnt) = (Cursor::new(sout), 0);
    while let Ok(Some(m)) = read_framed_message(&mut cur) { let _ = parse_json(&m).unwrap(); cnt += 1; }
    assert_eq!(cnt, 2);
    let _ = fs::remove_dir_all(&root);
}
