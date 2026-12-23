// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end tests for `vuro-dap`, binary DWARF v5 / PDB / Wasm debug info consumers,
//! canonical `vuro fmt` idempotency across 100% of repo + 50 generated v2.0 `.vuro` files,
//! and static HTML + Markdown `vuro doc` generation.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use vuro_dap_fmt_doc::{
    format_vuro, generate_docs, parse_binary_debug_info, DapServer, DebugFormat, DocFormat,
};
use vuro_lsp_v2::{parse_json, read_framed_message, JsonValue};
use vuro_v20_generics::compile_v2_generics;
use vuro_v20_modules_incr::generate_50_module_project;

fn temp_dir(tag: &str) -> PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("vuro_dap_fmt_doc_{}_{}", tag, n));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn dap_req(seq: i64, cmd: &str, args: JsonValue) -> JsonValue {
    JsonValue::obj(vec![
        ("seq", JsonValue::Int(seq)),
        ("type", JsonValue::Str("request".into())),
        ("command", JsonValue::Str(cmd.into())),
        ("arguments", args),
    ])
}

#[test]
fn test_dap_generic_soa_and_async_breakpoints_stepping_and_variables() {
    let dir = temp_dir("dap");
    let prog = dir.join("physics_generic.vuro");
    // Lines 1..25: generic struct + trait + Auto-SoA Table<Vec2<i32>> + helper call for stepIn!
    let src = "\
module demo::dbg;

trait SumPair { fn total(self) -> i32 effect(pure); }
struct Vec2<T> { x: T, y: T }
impl SumPair for Vec2<i32> {
    fn total(self) -> i32 effect(pure) { return self.x + self.y; }
}
fn add_bonus(a: i32, b: i32) -> i32 effect(pure) {
    let s: i32 = a + b;
    return s * 2;
}
fn main() -> i32 effect(pure) {
    let p = Vec2::<i32> { x: 10, y: 5 };
    let mut tbl: Table<Vec2<i32>> = Table::<Vec2<i32>>::with_capacity(4u32);
    tbl.push(p);
    let m: i32 = p.total();
    let r: i32 = add_bonus(m, 3);
    return r;
}
";
    fs::write(&prog, src).unwrap();

    let mut srv = DapServer::new();
    let init = srv.handle_message(&dap_req(1, "initialize", JsonValue::obj(vec![])));
    assert_eq!(init[0].get("success"), Some(&JsonValue::Bool(true)));
    assert_eq!(init[1].get("event").and_then(JsonValue::as_str), Some("initialized"));

    let launch = srv.handle_message(&dap_req(
        2,
        "launch",
        JsonValue::obj(vec![("program", JsonValue::Str(prog.to_string_lossy().into()))]),
    ));
    assert_eq!(launch[0].get("success"), Some(&JsonValue::Bool(true)), "launch failed: {:?}", launch);

    // Set breakpoint at line 16 (`let m: i32 = p.total();` — after `p` and `tbl.push(p)` ran!)
    let bp = srv.handle_message(&dap_req(
        3,
        "setBreakpoints",
        JsonValue::obj(vec![(
            "breakpoints",
            JsonValue::Array(vec![JsonValue::obj(vec![("line", JsonValue::Int(16))])]),
        )]),
    ));
    assert_eq!(
        bp[0].get("body").unwrap().get("breakpoints").unwrap().as_array().unwrap()[0]
            .get("verified"),
        Some(&JsonValue::Bool(true))
    );

    // configurationDone -> hits breakpoint at line 16!
    let cfg = srv.handle_message(&dap_req(4, "configurationDone", JsonValue::obj(vec![])));
    assert!(cfg.iter().any(|m| m.get("event").and_then(JsonValue::as_str) == Some("stopped")
        && m.get("body").unwrap().get("reason").and_then(JsonValue::as_str) == Some("breakpoint")));

    // Inspect stackTrace, scopes, and variables (including expandable `p` Struct AND `tbl` Auto-SoA Table!)
    let st = srv.handle_message(&dap_req(5, "stackTrace", JsonValue::obj(vec![("threadId", JsonValue::Int(1))])));
    let frames = st[0].get("body").unwrap().get("stackFrames").unwrap().as_array().unwrap();
    assert_eq!(frames[0].get("name").and_then(JsonValue::as_str), Some("main"));
    assert_eq!(frames[0].get("line").and_then(JsonValue::as_i64), Some(16));
    let fid = frames[0].get("id").unwrap().as_i64().unwrap();

    let sc = srv.handle_message(&dap_req(6, "scopes", JsonValue::obj(vec![("frameId", JsonValue::Int(fid))])));
    let scopes = sc[0].get("body").unwrap().get("scopes").unwrap().as_array().unwrap();
    assert!(scopes.iter().any(|s| s.get("name").and_then(JsonValue::as_str) == Some("SoA Tables")));
    let loc_ref = scopes[0].get("variablesReference").unwrap().as_i64().unwrap();

    let vars = srv.handle_message(&dap_req(7, "variables", JsonValue::obj(vec![("variablesReference", JsonValue::Int(loc_ref))])));
    let vlist = vars[0].get("body").unwrap().get("variables").unwrap().as_array().unwrap();
    let tbl_var = vlist.iter().find(|v| v.get("name").and_then(JsonValue::as_str) == Some("tbl")).unwrap();
    assert!(tbl_var.get("value").and_then(JsonValue::as_str).unwrap().contains("len=1"));
    let tbl_ref = tbl_var.get("variablesReference").unwrap().as_i64().unwrap();
    assert!(tbl_ref > 0);
    let tbl_cols = srv.handle_message(&dap_req(8, "variables", JsonValue::obj(vec![("variablesReference", JsonValue::Int(tbl_ref))])));
    let col_names: Vec<&str> = tbl_cols[0].get("body").unwrap().get("variables").unwrap().as_array().unwrap()
        .iter().filter_map(|v| v.get("name").and_then(JsonValue::as_str)).collect();
    assert!(col_names.iter().any(|c| c.contains("x")) && col_names.iter().any(|c| c.contains("y")), "SoA cols: {:?}", col_names);

    // Step over (`next`) line 16 -> lands on line 17 (`let r: i32 = add_bonus(m, 3);`) with `m == 15`!
    let nxt = srv.handle_message(&dap_req(9, "next", JsonValue::obj(vec![("threadId", JsonValue::Int(1))])));
    assert!(nxt.iter().any(|m| m.get("event").and_then(JsonValue::as_str) == Some("stopped")));
    let ev_m = srv.handle_message(&dap_req(10, "evaluate", JsonValue::obj(vec![("expression", JsonValue::Str("m".into()))])));
    assert_eq!(ev_m[0].get("body").unwrap().get("result").and_then(JsonValue::as_str), Some("15"));

    // Step in (`stepIn`) into `add_bonus` -> stack depth becomes 2!
    let si = srv.handle_message(&dap_req(11, "stepIn", JsonValue::obj(vec![("threadId", JsonValue::Int(1))])));
    assert!(si.iter().any(|m| m.get("event").and_then(JsonValue::as_str) == Some("stopped")));
    let st2 = srv.handle_message(&dap_req(12, "stackTrace", JsonValue::obj(vec![("threadId", JsonValue::Int(1))])));
    let frames2 = st2[0].get("body").unwrap().get("stackFrames").unwrap().as_array().unwrap();
    assert_eq!(frames2.len(), 2);
    assert_eq!(frames2[0].get("name").and_then(JsonValue::as_str), Some("add_bonus"));

    // Continue -> terminates with `return = 36` (`(15 + 3) * 2`)!
    let cont = srv.handle_message(&dap_req(13, "continue", JsonValue::obj(vec![("threadId", JsonValue::Int(1))])));
    assert!(cont.iter().any(|m| m.get("event").and_then(JsonValue::as_str) == Some("terminated")));
    assert!(cont.iter().any(|m| m.get("event").and_then(JsonValue::as_str) == Some("output")
        && m.get("body").unwrap().get("output").and_then(JsonValue::as_str).unwrap().contains("36")));

    // Async DAP session over framed stdio roundtrip!
    let aprog = dir.join("async_dbg.vuro");
    fs::write(&aprog, "module demo::adbg;\nasync fn run(port: i32) -> i32 effect(async) {\n    let s = tcp_connect(port);\n    await sock_send(s);\n    sock_close(s);\n    return 42;\n}\n").unwrap();
    let frame = |v: JsonValue| { let s = v.to_json(); format!("Content-Length: {}\r\n\r\n{}", s.len(), s).into_bytes() };
    let mut sin = Vec::new();
    sin.extend(frame(dap_req(1, "initialize", JsonValue::obj(vec![]))));
    sin.extend(frame(dap_req(2, "launch", JsonValue::obj(vec![("program", JsonValue::Str(aprog.to_string_lossy().into())), ("stopOnEntry", JsonValue::Bool(true))]))));
    sin.extend(frame(dap_req(3, "configurationDone", JsonValue::obj(vec![]))));
    sin.extend(frame(dap_req(4, "next", JsonValue::obj(vec![("threadId", JsonValue::Int(1))]))));
    sin.extend(frame(dap_req(5, "next", JsonValue::obj(vec![("threadId", JsonValue::Int(1))]))));
    sin.extend(frame(dap_req(6, "evaluate", JsonValue::obj(vec![("expression", JsonValue::Str("__fsm_state".into()))]))));
    sin.extend(frame(dap_req(7, "disconnect", JsonValue::obj(vec![]))));
    let (mut sout, mut asrv) = (Vec::new(), DapServer::new());
    assert_eq!(asrv.run_stdio(Cursor::new(sin), &mut sout).unwrap(), 0);
    let (mut cur, mut msgs) = (Cursor::new(sout), Vec::new());
    while let Ok(Some(m)) = read_framed_message(&mut cur) { msgs.push(parse_json(&m).unwrap()); }
    assert!(msgs.iter().any(|m| m.get("command").and_then(JsonValue::as_str) == Some("evaluate")
        && m.get("body").unwrap().get("result").and_then(JsonValue::as_str) == Some("Suspended_1")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_binary_debug_info_dwarf5_pdb_wasm() {
    // 1. DWARF v5 `.debug_line`
    let mut dwarf = Vec::new();
    dwarf.extend_from_slice(&18u32.to_le_bytes()); // unit_length
    dwarf.extend_from_slice(&5u16.to_le_bytes());  // version = 5
    dwarf.push(8); // address_size
    dwarf.push(0); // segment_selector_size
    dwarf.extend_from_slice(&[0x03, 9, 0x01]); // DW_LNS_advance_line(+9 -> line 10), DW_LNS_copy
    let d_info = parse_binary_debug_info(&dwarf);
    assert_eq!(d_info.format, DebugFormat::DwarfV5);
    assert_eq!(d_info.dwarf_version, Some(5));
    assert_eq!(d_info.line_entries[0].line, 10);

    // 2. CodeView PDB RSDS record
    let mut pe = b"MZ\x90\x00RSDS".to_vec();
    pe.extend_from_slice(&[0u8; 20]); // GUID(16) + Age(4)
    pe.extend_from_slice(b"app.pdb\0");
    let p_info = parse_binary_debug_info(&pe);
    assert_eq!(p_info.format, DebugFormat::CodeViewPdb);
    assert_eq!(p_info.pdb_path.as_deref(), Some("app.pdb"));

    // 3. Wasm custom `name` section
    let mut wasm = b"\x00asm\x01\x00\x00\x00".to_vec();
    // Custom section id=0, name="name", func subsection id=1, count=1, idx=0, name="main"
    let sub_payload = [1u8, 0u8, 4u8, b'm', b'a', b'i', b'n'];
    let mut sec = vec![4u8, b'n', b'a', b'm', b'e', 1u8, sub_payload.len() as u8];
    sec.extend_from_slice(&sub_payload);
    wasm.push(0u8);
    wasm.push(sec.len() as u8);
    wasm.extend_from_slice(&sec);
    let w_info = parse_binary_debug_info(&wasm);
    assert_eq!(w_info.format, DebugFormat::WasmDebugHooks);
    assert_eq!(w_info.wasm_functions, vec!["main".to_string()]);
}

#[test]
fn test_formatter_idempotency_repo_and_50_v2_modules() {
    // 1. All existing `.vuro` files in the repository (`stdlib/` + `platform/`)
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let mut repo_files = Vec::new();
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                    if !n.starts_with('.') && !n.starts_with("target") { walk(&p, out); }
                } else if p.extension().and_then(|x| x.to_str()) == Some("vuro") {
                    out.push(p);
                }
            }
        }
    }
    walk(&repo_root.join("stdlib"), &mut repo_files);
    walk(&repo_root.join("platform"), &mut repo_files);
    assert!(repo_files.len() >= 15, "expected >=15 repo .vuro files, found {}", repo_files.len());

    // 2. Plus 50 generated Vuro v2.0 generic/trait/async modules!
    let dir = temp_dir("fmt50");
    generate_50_module_project(&dir).unwrap();
    let mut all_files = repo_files;
    walk(&dir.join("src"), &mut all_files);
    assert!(all_files.len() >= 65);

    for f in &all_files {
        let src = fs::read_to_string(f).unwrap();
        let once = format_vuro(&src);
        let twice = format_vuro(&once);
        assert_eq!(once, twice, "formatter NOT idempotent on {}", f.display());
    }

    // 3. Formatted generic Vuro v2.0 code must still compile cleanly!
    let messy = "module demo::fmt;\ntrait Add1{fn inc(self)->i32 effect(pure);}\nstruct Box1<T>{v:T}\nimpl Add1 for Box1<i32>{fn inc(self)->i32 effect(pure){return self.v+1;}}\nfn main()->i32 effect(pure){let b=Box1::<i32>{v:41};return b.inc();}\n";
    let f1 = format_vuro(messy);
    assert_eq!(f1, format_vuro(&f1));
    assert!(compile_v2_generics(&f1).is_ok(), "formatted generic code failed to compile:\n{}", f1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_doc_generator_html_md_and_search_index() {
    let dir = temp_dir("docgen");
    let src_dir = dir.join("src");
    let out_dir = dir.join("docs_out");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(
        src_dir.join("math.vuro"),
        "//! Deterministic SIMD vector math module.\nmodule demo::math;\n\n/// 2D generic vector stored as 16B-aligned SoA columns.\npub struct Vec2<T> { x: T, y: T }\n\n/// Trait for computing vector norm.\npub trait Norm { fn mag(self) -> f32 effect(pure); }\n\n/// Async network telemetry reporter.\npub async fn report_metric(port: i32) -> i32 effect(async) {\n    let s = tcp_connect(port);\n    await sock_send(s);\n    sock_close(s);\n    return 0;\n}\n",
    ).unwrap();

    let sum = generate_docs(&[src_dir], &out_dir, DocFormat::Both).unwrap();
    assert_eq!(sum.modules_documented, 1);
    assert_eq!(sum.items_documented, 3);

    let mod_html = fs::read_to_string(out_dir.join("demo_math.html")).unwrap();
    assert!(mod_html.contains("Deterministic SIMD vector math module."));
    assert!(mod_html.contains("2D generic vector stored as 16B-aligned SoA columns."));
    assert!(mod_html.contains("effect(async)"));
    assert!(mod_html.contains("Vec2&lt;T&gt;"));

    let idx_json = parse_json(&fs::read_to_string(out_dir.join("search-index.json")).unwrap()).unwrap();
    assert_eq!(idx_json.as_array().unwrap().len(), 3);

    let mod_md = fs::read_to_string(out_dir.join("demo_math.md")).unwrap();
    assert!(mod_md.contains("# Module `demo::math`") && mod_md.contains("report_metric"));

    let _ = fs::remove_dir_all(&dir);
}
