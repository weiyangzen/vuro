// SPDX-License-Identifier: Apache-2.0
//! Comprehensive integration tests for the Ring-0 unified `vuro` CLI pipeline,
//! canonical AST formatter, and C-ABI `vuro_web_compiler` Wasm exports.

use vuro_v15_codegen::{c_fn_name, unpack_and_verify_vrb2};
use vuro_v15_unified::{compile_source, lex, parse};
use vuro_web_compiler::fmt::format_source;
use vuro_web_compiler::pipeline::{
    check_vuro_json, compile_c11_source, compile_wasm_bundle, compile_wgsl_source, eval_ref_fn,
    resolve_entry_fn, verify_ir_json,
};
use vuro_web_compiler::wasm_abi::{
    vuro_web_alloc, vuro_web_check_json, vuro_web_compile_dts, vuro_web_compile_vrb2,
    vuro_web_compile_wasm, vuro_web_compile_wgsl, vuro_web_eval_json, vuro_web_fmt, vuro_web_free,
    vuro_web_meta_len, vuro_web_meta_ptr, vuro_web_result_len, vuro_web_result_ptr,
    vuro_web_verify_ir_json, vuro_web_version_len, vuro_web_version_ptr,
};

const PARTICLE_SHADER_SRC: &str = r#"
module test::particles;

struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }

@shader(workgroup = 64)
fn integrate_particles(inout ps: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {
    for i in 0..ps.len() {
        ps.pos.x[i] = ps.pos.x[i] + ps.vel.x[i] * dt;
        ps[i].pos.y += ps[i].vel.y * dt;
        ps.pos.z[i] = ps.pos.z[i] + ps.vel.z[i] * dt;
        ps.vel.z[i] = ps.vel.z[i] * damping;
    }
}

fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.5 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: -1.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.25 }, mass: 12.5 });
    integrate_particles(ps, 0.5, 0.9);
    let p0 = ps[0];
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass) + p0.pos.y + ps[1].vel.z;
}
"#;

const RICH_SYNTAX_SRC: &str = r#"// SPDX-License-Identifier: Apache-2.0
module   fmt::rich ;
struct Pair<A,B>{first:A,second:B}
enum Opt<T>{None,Some(T)}
extern "c" fn host_emit(x:i32)->void effect(io);
@export(napi)
@verify(static_only)
@fast_math
fn compute(a:Slice<i32>,mut b:i32)->i32 effect(pure) pre(a.len()>=2u32){
let mut acc=(1+2)*3-(4-1);
let opt=Opt::<i32>::Some(acc);
match opt{Opt::None=>{acc=0;},Opt::Some(v)=>{acc=v+b;}}
let mut i=0u32;
while i<a.len(){if i==0u32{acc+=a[i];}else if i==1u32{acc-=a[i];}else{acc+=1;}i+=1u32;}
for k in 0..=3{acc+=k;}
return acc;
}
"#;

unsafe fn read_result_bytes() -> Vec<u8> {
    let len = vuro_web_result_len();
    if len == 0 {
        return Vec::new();
    }
    std::slice::from_raw_parts(vuro_web_result_ptr(), len).to_vec()
}

unsafe fn read_meta_text() -> String {
    let len = vuro_web_meta_len();
    if len == 0 {
        return String::new();
    }
    String::from_utf8(std::slice::from_raw_parts(vuro_web_meta_ptr(), len).to_vec()).unwrap()
}

fn call_c_abi(src: &str, f: extern "C" fn(*const u8, usize) -> i32) -> i32 {
    call_with_utf8(src, |p, l| f(p, l))
}

fn call_with_utf8(src: &str, f: impl FnOnce(*const u8, usize) -> i32) -> i32 {
    let bytes = src.as_bytes();
    let ptr = vuro_web_alloc(bytes.len());
    assert!(!ptr.is_null() || bytes.is_empty());
    unsafe {
        if !bytes.is_empty() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        }
        let rc = f(ptr, bytes.len());
        vuro_web_free(ptr, bytes.len());
        rc
    }
}

#[test]
fn test_canonical_formatter_idempotent_and_semantically_exact() {
    for src in [PARTICLE_SHADER_SRC, RICH_SYNTAX_SRC] {
        let f1 = format_source(src).expect("format pass 1");
        let f2 = format_source(&f1).expect("format pass 2");
        assert_eq!(f1, f2, "formatter must be strictly idempotent");
        // Must re-lex and re-parse cleanly with identical item counts
        let t_orig = lex(src).expect("lex orig");
        let m_orig = parse(&t_orig).expect("parse orig");
        let t_fmt = lex(&f1).expect("lex fmt");
        let m_fmt = parse(&t_fmt).expect("parse fmt");
        assert_eq!(m_orig.name, m_fmt.name);
        assert_eq!(m_orig.items.len(), m_fmt.items.len());
    }
    // Verify leading SPDX comment & arithmetic precedence parentheses preserved
    let formatted = format_source(RICH_SYNTAX_SRC).unwrap();
    assert!(formatted.starts_with("// SPDX-License-Identifier: Apache-2.0\n"));
    assert!(formatted.contains("(1 + 2) * 3 - (4 - 1)"));
    // Verify formatted particle+shader compiles and evaluates identically!
    let f_part = format_source(PARTICLE_SHADER_SRC).unwrap();
    let e_orig = eval_ref_fn(PARTICLE_SHADER_SRC, Some("run_sim")).unwrap();
    let e_fmt = eval_ref_fn(&f_part, Some("run_sim")).unwrap();
    assert_eq!(e_orig.bits_hex, e_fmt.bits_hex);
}

#[test]
fn test_pipeline_end_to_end_wasm_wgsl_c11_ir_ref() {
    let (ok_chk, chk_json) = check_vuro_json(PARTICLE_SHADER_SRC);
    assert!(ok_chk, "check failed: {}", chk_json);
    assert!(chk_json.contains("\"status\":\"ok\""));

    let (ok_ir, ir_json) = verify_ir_json(PARTICLE_SHADER_SRC);
    assert!(ok_ir, "verify-ir failed: {}", ir_json);
    assert!(ir_json.contains("\"anti_cartesian_verified\":true"));
    assert!(ir_json.contains("\"pos.x\""));
    assert!(ir_json.contains("\"mass\""));

    let wasm_out = compile_wasm_bundle(PARTICLE_SHADER_SRC).expect("wasm compile");
    assert!(wasm_out.wasm.bytes.starts_with(b"\0asm\x01\x00\x00\x00"));
    assert!(wasm_out.wasm.bytes.len() <= 10_240);
    assert!(wasm_out.dts.contains("run_sim"));
    let vrb = unpack_and_verify_vrb2(&wasm_out.vrb2).expect("vrb2 verify");
    assert_eq!(vrb.wasm_bytes, wasm_out.wasm.bytes);

    let wgsl_out = compile_wgsl_source(PARTICLE_SHADER_SRC).expect("wgsl compile");
    assert!(wgsl_out.wgsl_source.contains("@compute @workgroup_size(64, 1, 1)"));
    assert_eq!(wgsl_out.bindings.len(), 8);

    let c11_out = compile_c11_source(PARTICLE_SHADER_SRC).expect("c11 compile");
    assert!(c11_out.c11.source.contains(&c_fn_name("run_sim")));

    let ev = eval_ref_fn(PARTICLE_SHADER_SRC, Some("run_sim")).expect("ref eval");
    assert_eq!(ev.bits_hex.as_deref(), Some("0x41d5cccd"));
}

#[test]
fn test_entry_resolution_and_closure_lease_formatting() {
    let src = r#"
module test::entry_and_fmt;

fn apply(x: i32, f: fn(i32) -> i32) -> i32 effect(pure) {
    return f(x);
}

fn helper(x: i32) -> i32 effect(pure) {
    return apply(x, |v: i32| -> i32 v + 1);
}

fn scan_once(buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    lease(buf) {
        return buf[0];
    }
}

fn main() -> i32 effect(pure) {
    return helper(41);
}
"#;
    let f1 = format_source(src).expect("fmt closure+lease");
    let f2 = format_source(&f1).expect("fmt idempotent");
    assert_eq!(f1, f2);
    assert!(f1.contains("f: fn(i32) -> i32"));
    assert!(f1.contains("|v: i32| -> i32 v + 1"));
    assert!(f1.contains("lease(buf)"));

    let hir = compile_source(&f1).expect("compile formatted");
    assert_eq!(resolve_entry_fn(&hir, None).unwrap(), "main");
    assert_eq!(resolve_entry_fn(&hir, Some("main")).unwrap(), "main");
    assert!(resolve_entry_fn(&hir, Some("nonexistent")).is_err());

    let ev = eval_ref_fn(&f1, None).expect("eval main");
    assert_eq!(ev.value_text, "42");
}

#[test]
fn test_pipeline_hero5_adversarial_diagnostics() {
    let cases = [
        (
            "E_BOUNDS_PROVEN_OOB",
            "module t::b1; fn f(s: Slice<i32>) -> i32 effect(pure) { let n = s.len(); let mut a = 0; for i in 0..n { a += s[i + 1]; } return a; }",
        ),
        (
            "E_LEASE_MUTATION_OR_DETACH",
            "module t::b2; fn f(mut b: Buffer<u8>) -> u8 effect(pure) pre(b.len() > 0u32) { lease(b) { b.push(1u8); return b[0]; } }",
        ),
        (
            "E_SHARED_NON_ATOMIC_WRITE",
            "module t::b3; fn f(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() > 0u32) { sh[0] = 9u32; }",
        ),
        (
            "E_TRANSITIVE_IMPURE_CALL",
            "module t::b4; extern \"c\" fn io_op(x: i32) -> void effect(io); fn h(x: i32) -> void effect(pure) { io_op(x); } fn e(x: i32) -> void effect(pure) { h(x); }",
        ),
    ];
    for (code, src) in cases {
        let (ok, json) = check_vuro_json(src);
        assert!(!ok, "expected failure for {}", code);
        assert!(json.contains(code), "missing {} in {}", code, json);
        assert!(json.contains("\"fix_hint\":\""), "missing fix_hint in {}", json);
        assert!(compile_wasm_bundle(src).is_err(), "codegen must reject {}", code);
    }
    // Syntax error returns frontend_error JSON cleanly
    let (ok_syn, syn_json) = check_vuro_json("fn broken( {");
    assert!(!ok_syn);
    assert!(syn_json.contains("frontend_error"));
}

#[test]
fn test_wasm_c_abi_exports_roundtrip_and_safety() {
    // Version export
    let ver = unsafe {
        std::str::from_utf8(std::slice::from_raw_parts(
            vuro_web_version_ptr(),
            vuro_web_version_len(),
        ))
        .unwrap()
    };
    assert_eq!(ver, "1.5.0");

    // Zero-length alloc/free must be safe no-op
    let p0 = vuro_web_alloc(0);
    assert!(p0.is_null());
    vuro_web_free(p0, 0);

    // Compile Wasm via C-ABI
    assert_eq!(call_c_abi(PARTICLE_SHADER_SRC, vuro_web_compile_wasm), 0);
    let wasm_bytes = unsafe { read_result_bytes() };
    let wasm_meta = unsafe { read_meta_text() };
    assert!(wasm_bytes.starts_with(b"\0asm\x01\x00\x00\x00"));
    assert!(wasm_bytes.len() <= 10_240);
    assert!(wasm_meta.contains("\"status\":\"ok\""));

    // Compile VRB2 via C-ABI and verify SHA-256 + extracted wasm match
    assert_eq!(call_c_abi(PARTICLE_SHADER_SRC, vuro_web_compile_vrb2), 0);
    let vrb2_bytes = unsafe { read_result_bytes() };
    let verified = unpack_and_verify_vrb2(&vrb2_bytes).expect("vrb2 unpack");
    assert_eq!(verified.wasm_bytes, wasm_bytes);

    // Compile .d.ts via C-ABI
    assert_eq!(call_c_abi(PARTICLE_SHADER_SRC, vuro_web_compile_dts), 0);
    let dts = String::from_utf8(unsafe { read_result_bytes() }).unwrap();
    assert!(dts.contains("run_sim"));

    // Compile WGSL via C-ABI
    assert_eq!(call_c_abi(PARTICLE_SHADER_SRC, vuro_web_compile_wgsl), 0);
    let wgsl = String::from_utf8(unsafe { read_result_bytes() }).unwrap();
    let manifest = unsafe { read_meta_text() };
    assert!(wgsl.contains("@compute @workgroup_size(64, 1, 1)"));
    assert!(manifest.contains("\"integrate_particles\""));

    // Check valid & Hero 5 off-by-one via C-ABI
    assert_eq!(call_c_abi(PARTICLE_SHADER_SRC, vuro_web_check_json), 0);
    let bug1 = "module b; fn f(s: Slice<i32>) -> i32 effect(pure) { let n = s.len(); let mut a = 0; for i in 0..n { a += s[i + 1]; } return a; }";
    assert_eq!(call_c_abi(bug1, vuro_web_check_json), 1);
    let bug_json = String::from_utf8(unsafe { read_result_bytes() }).unwrap();
    assert!(bug_json.contains("E_BOUNDS_PROVEN_OOB"));
    assert!(bug_json.contains("fix_hint"));

    // Verify IR & fmt & eval via C-ABI
    assert_eq!(call_c_abi(PARTICLE_SHADER_SRC, vuro_web_verify_ir_json), 0);
    assert_eq!(call_c_abi(RICH_SYNTAX_SRC, vuro_web_fmt), 0);
    let eval_rc = call_with_utf8(PARTICLE_SHADER_SRC, |sp, sl| {
        call_with_utf8("run_sim", |fp, fl| vuro_web_eval_json(sp, sl, fp, fl))
    });
    assert_eq!(eval_rc, 0);
    let eval_json = String::from_utf8(unsafe { read_result_bytes() }).unwrap();
    assert!(eval_json.contains("0x41d5cccd"));

    // Adversarial C-ABI: null pointer with len > 0 and invalid UTF-8
    assert_eq!(vuro_web_check_json(std::ptr::null(), 8), 2);
    let null_err = String::from_utf8(unsafe { read_result_bytes() }).unwrap();
    assert!(null_err.contains("E_NULL_PTR"));

    let bad_utf8: [u8; 3] = [0xff, 0xfe, 0xfd];
    let p = vuro_web_alloc(3);
    unsafe {
        std::ptr::copy_nonoverlapping(bad_utf8.as_ptr(), p, 3);
        assert_eq!(vuro_web_compile_wasm(p, 3), 2);
        vuro_web_free(p, 3);
    }
    let utf8_err = String::from_utf8(unsafe { read_result_bytes() }).unwrap();
    assert!(utf8_err.contains("E_INVALID_UTF8"));
}

#[test]
fn test_cli_binary_subcommands_check_run_fmt_verify_ir() {
    use std::process::Command;

    let bin = env!("CARGO_BIN_EXE_vuro");
    let tmp = std::env::temp_dir().join(format!("vuro_cli_test_{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();

    let v_out = Command::new(bin).arg("version").output().unwrap();
    assert!(v_out.status.success());
    assert!(String::from_utf8_lossy(&v_out.stdout).contains("vuro 1.5.0"));

    let h_out = Command::new(bin).arg("--help").output().unwrap();
    assert!(h_out.status.success());
    assert!(String::from_utf8_lossy(&h_out.stdout).contains("COMMANDS:"));

    let part_path = tmp.join("particles.vuro");
    std::fs::write(&part_path, PARTICLE_SHADER_SRC).unwrap();

    let chk_ok = Command::new(bin).args(["check", "--json"]).arg(&part_path).output().unwrap();
    assert!(chk_ok.status.success());
    assert!(String::from_utf8_lossy(&chk_ok.stdout).contains("\"status\":\"ok\""));

    let run_ref = Command::new(bin)
        .args(["run", "--fn", "run_sim", "--backend", "ref"])
        .arg(&part_path)
        .output()
        .unwrap();
    assert!(run_ref.status.success());
    assert!(String::from_utf8_lossy(&run_ref.stdout).contains("0x41d5cccd"));

    let vir = Command::new(bin).args(["verify-ir", "--json"]).arg(&part_path).output().unwrap();
    assert!(vir.status.success());
    assert!(String::from_utf8_lossy(&vir.stdout).contains("\"anti_cartesian_verified\":true"));

    let bug_path = tmp.join("bug_oob.vuro");
    std::fs::write(
        &bug_path,
        "module cli::bug; fn f(s: Slice<i32>) -> i32 effect(pure) { let n = s.len(); let mut a = 0; for i in 0..n { a += s[i + 1]; } return a; }",
    )
    .unwrap();
    let chk_bad = Command::new(bin).args(["check", "--json"]).arg(&bug_path).output().unwrap();
    assert!(!chk_bad.status.success());
    let bad_out = String::from_utf8_lossy(&chk_bad.stdout);
    assert!(bad_out.contains("E_BOUNDS_PROVEN_OOB"));
    assert!(bad_out.contains("fix_hint"));

    let rich_path = tmp.join("rich.vuro");
    std::fs::write(&rich_path, RICH_SYNTAX_SRC).unwrap();
    let fmt_chk_fail = Command::new(bin).args(["fmt", "--check"]).arg(&rich_path).output().unwrap();
    assert!(!fmt_chk_fail.status.success());
    let fmt_write = Command::new(bin).args(["fmt"]).arg(&rich_path).output().unwrap();
    assert!(fmt_write.status.success());
    let fmt_chk_ok = Command::new(bin).args(["fmt", "--check"]).arg(&rich_path).output().unwrap();
    assert!(fmt_chk_ok.status.success());

    let _ = std::fs::remove_dir_all(&tmp);
}
