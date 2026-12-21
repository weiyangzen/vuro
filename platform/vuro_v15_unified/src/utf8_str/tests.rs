// SPDX-License-Identifier: Apache-2.0
//! Comprehensive unit, RefEval, and adversarial tests for `VUR-Z-001` (UTF-8 `Str`/`String`).

use crate::diag::diagnostics_to_json;
use crate::utf8_str::{verify_string_ownership, RodataStringTable};
use crate::{compile_source, EvalConfig, RefEval, Value};

fn expect_err(src: &str, code: &str) -> String {
    match compile_source(src) {
        Ok(h) => panic!("expected error `{}`, but compiled `{}` cleanly", code, h.name),
        Err(ds) => {
            assert!(
                ds.iter().any(|d| d.code == code),
                "expected code `{}`, got {:?}",
                code,
                ds
            );
            diagnostics_to_json(&ds)
        }
    }
}

#[test]
fn test_utf8_literals_rodata_dedup_and_c11_wasm_emit() {
    let src = r#"
module test::utf8_rodata;
fn greeting() -> Str effect(pure) {
    let a = "Zroid\u{4E16}\u{754C}\u{1F680}";
    let b = "Zroid世界🚀";
    if a == b {
        return a;
    }
    return "mismatch";
}
"#;
    let hir = compile_source(src).expect("UTF-8 literal program failed to compile");
    // "Zroid世界🚀" deduplicated to 1 entry + "mismatch" = 2 unique .rodata entries
    assert_eq!(hir.rodata_strings.len(), 2);
    assert_eq!(hir.rodata_strings.get_str(0), Some("Zroid世界🚀"));
    assert_eq!(hir.rodata_strings.entry(0).unwrap().byte_len, 5 + 3 + 3 + 4);
    assert_eq!(hir.rodata_strings.entry(0).unwrap().char_len, 8);

    let c11 = hir.rodata_strings.emit_c11_rodata();
    assert!(c11.contains("vuro_rodata_blob"));
    assert!(c11.contains("vuro_rodata_table"));
    let wasm = hir.rodata_strings.emit_wasm_rodata_bytes();
    assert_eq!(u32::from_le_bytes(wasm[0..4].try_into().unwrap()), 2);

    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let res = ev.call("greeting", vec![]).expect("eval failed");
    assert_eq!(ev.read_str_value(&res.value).unwrap(), "Zroid世界🚀");
}

#[test]
fn test_utf8_byte_and_char_slicing_and_mid_codepoint_trap() {
    let src = r#"
module test::utf8_slice;
fn slice_cjk() -> Str effect(pure) {
    let s = "Zroid世界🚀";
    return s.slice_chars(5, 7);
}
fn slice_ascii_prefix() -> Str effect(pure) {
    let s = "Zroid世界🚀";
    return s.slice_bytes(0, 5);
}
fn bad_mid_codepoint() -> Str effect(pure) {
    let s = "Zroid世界🚀";
    return s.slice_bytes(5, 6);
}
fn check_predicates() -> u32 effect(pure) {
    let s = "Zroid世界🚀";
    let mut score = 0u32;
    if s.len() == 15u32 { score += 1u32; }
    if s.len_chars() == 8u32 { score += 2u32; }
    if s.starts_with("Zroid") { score += 4u32; }
    if s.ends_with("🚀") { score += 8u32; }
    if s.contains("世界") { score += 16u32; }
    if !s.is_ascii() { score += 32u32; }
    if s.char_at(7) == 0x1F680u32 { score += 64u32; }
    if s[0] == 90u8 { score += 128u32; }
    return score;
}
"#;
    let hir = compile_source(src).expect("slice program failed");
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let cjk = ev.call("slice_cjk", vec![]).unwrap();
    assert_eq!(ev.read_str_value(&cjk.value).unwrap(), "世界");

    let pref = ev.call("slice_ascii_prefix", vec![]).unwrap();
    assert_eq!(ev.read_str_value(&pref.value).unwrap(), "Zroid");

    let pred = ev.call("check_predicates", vec![]).unwrap();
    assert_eq!(pred.value, Value::U32(255));

    // Mid-codepoint byte slice MUST trap deterministically!
    let trap = ev.call("bad_mid_codepoint", vec![]).unwrap_err();
    assert!(
        trap.to_string().contains("not a UTF-8 char boundary"),
        "expected char boundary trap, got: {}",
        trap
    );
}

#[test]
fn test_safe_format_intrinsic_and_compile_time_rejections() {
    let src = r#"
module test::fmt_ok;
fn make_log(id: i32, mask: u32, ok: bool) -> String effect(pure) {
    let tag = "cam";
    return format("id={} mask=0x{:X} bits={:b} ok={} tag={} {{lit}}", id, mask, 5u8, ok, tag);
}
"#;
    let hir = compile_source(src).expect("format program failed");
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let res = ev
        .call("make_log", vec![Value::I32(7), Value::U32(0xAB), Value::Bool(true)])
        .unwrap();
    assert_eq!(
        ev.read_str_value(&res.value).unwrap(),
        "id=7 mask=0xAB bits=101 ok=true tag=cam {lit}"
    );

    // Arity mismatch rejected at compile time
    let j1 = expect_err(
        r#"module bad::fmt1; fn f() -> String effect(pure) { return format("a={} b={}", 1); }"#,
        "E_FMT_ARITY",
    );
    assert!(j1.contains("fix_hint"));

    // Invalid specifier rejected at compile time
    expect_err(
        r#"module bad::fmt2; fn f() -> String effect(pure) { return format("bad {:z}", 1); }"#,
        "E_FMT_SYNTAX",
    );

    // Non-integer passed to {:x} rejected at compile time
    expect_err(
        r#"module bad::fmt3; fn f() -> String effect(pure) { return format("bad {:x}", "hi"); }"#,
        "E_FMT_TYPE",
    );

    // Non-literal template rejected at compile time
    expect_err(
        r#"module bad::fmt4; fn f(t: Str) -> String effect(pure) { return format(t, 1); }"#,
        "E_FMT_CONST_TEMPLATE",
    );
}

#[test]
fn test_invalid_utf8_escapes_rejected() {
    expect_err(
        r#"module bad::u1; fn f() -> Str effect(pure) { return "\u{D800}"; }"#,
        "E_UTF8_INVALID",
    );
    expect_err(
        r#"module bad::u2; fn f() -> Str effect(pure) { return "\u{110000}"; }"#,
        "E_UTF8_INVALID",
    );
    expect_err(
        r#"module bad::u3; fn f() -> Str effect(pure) { return "\xFF"; }"#,
        "E_UTF8_INVALID",
    );
}

#[test]
fn test_zero_gc_string_ownership_moves_borrows_drops_and_shader_ban() {
    let ok_src = r#"
module test::string_own;
fn build_owned() -> String effect(pure) {
    let mut s = String::from_str("hello");
    s.push_str(" ");
    s.push_str("zroid");
    s.push_byte(33u8);
    let view: Str = s.as_str();
    let cloned: String = s.clone();
    let _len = view.len() + cloned.len();
    return s;
}
"#;
    let hir = compile_source(ok_src).expect("valid ownership program failed");
    let plans = verify_string_ownership(&hir).expect("ownership plan failed");
    // `cloned` is dropped at fn_exit; `s` is returned (not dropped!)
    assert!(plans[0].drops.iter().any(|d| d.var_name == "cloned"));
    assert!(!plans[0].drops.iter().any(|d| d.var_name == "s"));

    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let res = ev.call("build_owned", vec![]).unwrap();
    assert_eq!(ev.read_str_value(&res.value).unwrap(), "hello zroid!");

    // Use-after-move MUST fail at compile time with structured fix_hint!
    let j_uam = expect_err(
        r#"
module bad::uam;
fn bad() -> u32 effect(pure) {
    let a = String::from_str("owned");
    let b = a;
    return a.len() + b.len();
}
"#,
        "E_STRING_USE_AFTER_MOVE",
    );
    assert!(j_uam.contains("as_str()"));

    // Conditional branch move MUST fail on subsequent use!
    expect_err(
        r#"
module bad::branch_move;
fn bad(flag: bool) -> u32 effect(pure) {
    let a = String::from_str("owned");
    if flag {
        let _b = a;
    }
    return a.len();
}
"#,
        "E_STRING_USE_AFTER_MOVE",
    );

    // Mutating leased String inside lease(s) MUST fail with E_LEASE_CONFLICT!
    expect_err(
        r#"
module bad::lease_str;
fn bad() -> void effect(pure) {
    let mut s = String::from_str("abc");
    lease(s) {
        s.push_str("def");
    }
}
"#,
        "E_LEASE_CONFLICT",
    );

    // @shader kernel cannot allocate owned String!
    expect_err(
        r#"
module bad::shader_str;
@shader(workgroup = 64)
fn k() -> void effect(pure) {
    let _s = String::from_str("nope");
}
"#,
        "E_SHADER_FORBIDDEN_EFFECT",
    );

    // Verify RodataStringTable merge remaps IDs cleanly
    let mut t1 = RodataStringTable::new();
    t1.intern("alpha");
    let mut t2 = RodataStringTable::new();
    t2.intern("beta");
    t2.intern("alpha");
    let remap = t1.merge_from(&t2);
    assert_eq!(remap, vec![1, 0]);
    assert_eq!(t1.len(), 2);
}
