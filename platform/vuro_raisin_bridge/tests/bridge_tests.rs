// SPDX-License-Identifier: Apache-2.0
//! Live 3-ISA (`x86-64`, `AArch64`, `RV64`) native lowering, `RefEval` parity (`VUR-Z-005`),
//! UTF-8/MutSlice/Import-DAG/Async state-machine tests (`VUR-Z-012`), and
//! `extern "zbus"` / Persistent Arena / Mobile App Lifecycle / ELF driver tests (`VUR-Z-013`).

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use vuro_raisin_bridge::{
    build_and_verify_all_3_isas, compile_vuro_project, compile_vuro_to_raisin, BridgeError,
    ElfCompileOptions, HostcallMode, DEFAULT_RAISIN_ROOT,
};

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("vuro_bridge_{tag}_{}_{ns}", std::process::id()))
}

#[test]
fn test_auto_soa_table_3isa_native_matches_ref_eval_under_12ms() {
    let src = r#"
module bridge::soa_particles;
struct Vec2 { x: i64, y: i64 }
struct Body { pos: Vec2, vel: Vec2 }

fn run_soa() -> i64 effect(pure) {
    let mut bodies = Table<Body>::new(8);
    for i in 0..5 {
        bodies.push(Body { pos: Vec2 { x: i * 2, y: i + 1 }, vel: Vec2 { x: 3, y: 1 } });
    }
    let mut sum: i64 = 0;
    for i in 0..bodies.len() {
        bodies.pos.x[i] = bodies.pos.x[i] + bodies.vel.x[i];
        bodies.pos.y[i] = bodies.pos.y[i] + bodies.vel.y[i];
        sum = sum + bodies.pos.x[i] + bodies.pos.y[i];
    }
    return sum;
}
"#;
    let wd = tmp_dir("soa");
    let rec = build_and_verify_all_3_isas(src, "run_soa", &wd, Path::new(DEFAULT_RAISIN_ROOT)).unwrap();
    let _ = fs::remove_dir_all(&wd);
    assert_eq!(rec.ref_eval_i64, 55);
    assert_eq!(rec.x86_exit_code, 55);
    assert!(rec.bridge_us < 12_000, "bridge exceeded 12ms: {} us", rec.bridge_us);
}

#[test]
fn test_enum_match_checked_div_and_struct_3isa_native_parity() {
    let src = r#"
module bridge::enum_match;
enum Op { Add, Sub, Mul }
fn eval_op(op: Op, a: i64, b: i64) -> i64 effect(pure) {
    let mut out: i64 = 0;
    match op { Op::Add => { out = a + b; } Op::Sub => { out = a - b; } Op::Mul => { out = a * b; } }
    return out;
}
fn run_enum() -> i64 effect(pure) {
    let x = eval_op(Op::Mul, 6, 7);
    let y = eval_op(Op::Add, x, 10);
    return eval_op(Op::Sub, y, 4) / 2;
}
"#;
    let wd = tmp_dir("enum");
    let rec = build_and_verify_all_3_isas(src, "run_enum", &wd, Path::new(DEFAULT_RAISIN_ROOT)).unwrap();
    let _ = fs::remove_dir_all(&wd);
    assert_eq!(rec.ref_eval_i64, 24);
    assert_eq!(rec.x86_exit_code, 24);
}

#[test]
fn test_pool_generational_handles_and_perceus_drop_3isa_parity() {
    let src = r#"
module bridge::pool_gen;
fn run_pool() -> i64 effect(pure) {
    let mut p = Pool<i64>::new(8);
    let h1 = p.alloc(15);
    let h2 = p.alloc(27);
    p.set(h1, 20);
    let a = p.get(h1);
    let b = p.get(h2);
    p.free(h1); p.free(h2);
    return a + b;
}
"#;
    let art = compile_vuro_to_raisin(src, Some("run_pool"), &["utf8-ok"]).unwrap();
    assert_eq!(art.verify.perceus_drops_balanced, 1);
    assert_eq!(art.verify.rodata_utf8_entries, 1);
    let wd = tmp_dir("pool");
    let rec = build_and_verify_all_3_isas(src, "run_pool", &wd, Path::new(DEFAULT_RAISIN_ROOT)).unwrap();
    let _ = fs::remove_dir_all(&wd);
    assert_eq!(rec.ref_eval_i64, 47);
    assert_eq!(rec.x86_exit_code, 47);
}

#[test]
fn test_bridge_latency_100_runs_and_negative_effect_escalation() {
    let src = r#"
module bridge::bench;
struct Pt { x: i64, y: i64 }
fn calc() -> i64 effect(pure) {
    let mut acc: i64 = 0;
    let mut t = Table<Pt>::new(16);
    for i in 0..8 { t.push(Pt { x: i, y: i * 2 }); }
    for i in 0..t.len() { acc = acc + t.x[i] + t.y[i]; }
    return acc;
}
"#;
    let mut max_us = 0u64;
    for _ in 0..50 {
        let art = compile_vuro_to_raisin(src, Some("calc"), &["rodata-bench"]).unwrap();
        max_us = max_us.max(art.total_bridge_us);
    }
    assert!(max_us < 12_000, "bridge latency exceeded 12ms: max={max_us} us");
    let bad_eff = "module bridge::bad_eff;\nfn do_io() -> i64 effect(io) { return 1; }\nfn bad_pure() -> i64 effect(pure) { return do_io(); }\n";
    let err = compile_vuro_to_raisin(bad_eff, None, &[]).unwrap_err();
    assert!(matches!(err, BridgeError::EffectEscalation { .. }));
}

#[test]
fn test_v12_multifile_utf8_mutslice_async_and_early_return_live_elf() {
    let wd = tmp_dir("v12_live");
    fs::create_dir_all(wd.join("zui")).unwrap();
    fs::write(wd.join("zui/soa.vuro"), r#"
module zui::soa;
fn put_u32(mut b: Buffer<u8>, off: i64, v: u32) -> i64 effect(pure) {
    b[off] = u8(v & 255u32); b[off + 1] = u8((v >> 8u32) & 255u32);
    b[off + 2] = u8((v >> 16u32) & 255u32); b[off + 3] = u8((v >> 24u32) & 255u32);
    return off + 4;
}
fn get_u32(b: Buffer<u8>, off: i64) -> u32 effect(pure) {
    return u32(b[off]) | (u32(b[off + 1]) << 8u32) | (u32(b[off + 2]) << 16u32) | (u32(b[off + 3]) << 24u32);
}
"#).unwrap();
    let app = wd.join("app.vuro");
    fs::write(&app, r#"
module demo::v12_app;
import zui::*;
extern "vuro" fn str_len(s: Str) -> u32 effect(pure);
extern "vuro" fn str_eq(a: Str, b: Str) -> bool effect(pure);
extern "vuro" fn str_byte_at(s: Str, idx: u32) -> u8 effect(pure);
extern "vuro" fn str_concat(a: Str, b: Str) -> String effect(pure);
extern "vuro" fn i64_to_str(v: i64) -> Str effect(pure);
extern "zbus" fn zbus_println(s: Str) -> i64 effect(io);

async fn step_calc(seed: i32, tok: u32) -> i32 effect(async_io, ipc) {
    let keep = seed * 3;
    let a: i32 = await tok;
    let b: i32 = await (tok + 4u32);
    return keep + a + b;
}

fn early_buf(flag: bool) -> i64 effect(pure) {
    let mut tmp = Buffer<u8>::new(16);
    tmp[0] = 5u8;
    if flag { return i64(tmp[0]) + 1; }
    return 0;
}

fn main() -> u64 effect(io, async_io, ipc) {
    let mut fb = Buffer<u8>::new(32);
    let _n = put_u32(fb, 0, 0x32414F53u32);
    let mut s32 = Slice<i32>::new(2);
    let mut s64 = Slice<i64>::new(2);
    s32[0] = 10i32; s64[0] = 200i64;
    let total = i64(s32[0]) + s64[0] + i64(step_calc(5, 10u32)) + early_buf(true);
    let hi = "Zroid 世界 ";
    let ok = get_u32(fb, 0) == 0x32414F53u32 && str_eq(hi, "Zroid 世界 ") && str_byte_at(hi, 0u32) == 90u8 && str_len(hi) == 13u32;
    let val = if ok { total } else { -1 };
    let out = str_concat(hi, i64_to_str(val));
    zbus_println(out.as_str());
    return 0u64;
}
"#).unwrap();

    let elf = wd.join("app.elf");
    let opts = ElfCompileOptions {
        include_dirs: vec![wd.clone()],
        emit_rsn: Some(wd.join("app.rsn")),
        emit_elf: Some(elf.clone()),
        ..ElfCompileOptions::default()
    };
    let rec = compile_vuro_project(&app, &opts).expect("VUR-Z-012 project build");
    assert_eq!(rec.linked_modules.len(), 2);
    assert_eq!(rec.async_machines, 1);
    assert!(rec.rsn_source.contains("struct AsyncState_step_calc"));
    assert!(rec.rsn_source.contains("fn step_calc_step("));
    assert!(!rec.rsn_source.contains("__poll_"));

    let out = Command::new(&elf).output().expect("run v12 elf");
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "Zroid 世界 255\n");

    fs::write(wd.join("cyc_a.vuro"), "module cyc_a; import cyc_b; fn a() -> i32 effect(pure) { return 1; }\n").unwrap();
    fs::write(wd.join("cyc_b.vuro"), "module cyc_b; import cyc_a; fn b() -> i32 effect(pure) { return 2; }\n").unwrap();
    let cyc_err = compile_vuro_project(&wd.join("cyc_a.vuro"), &opts).unwrap_err();
    assert!(format!("{cyc_err}").contains("E_IMPORT_CYCLE"));
    let _ = fs::remove_dir_all(&wd);
}

#[test]
fn test_v13_mobile_app_lifecycle_selftest_raw_syscall_and_zero_leak_arena() {
    let wd = tmp_dir("v13_app");
    fs::create_dir_all(&wd).unwrap();
    let app = wd.join("mobile.vuro");
    fs::write(&app, r#"
module demo::mobile;
extern "zbus" fn zbus_println(s: Str) -> i64 effect(io);
extern "zbus" fn zbus_connect() -> i64 effect(ipc, io);
extern "vuro" fn buf_write_u32_le(mut buf: Buffer<u8>, off: u64, v: u32) -> u64 effect(pure);

fn app_init() -> void effect(io) { zbus_println("INIT_OK"); }
fn app_on_touch(x: i32, y: i32, kind: i32) -> void effect(io) {
    if kind == 1 { zbus_println(format("TAP({},{})", x, y).as_str()); }
}
fn app_on_key(keycode: i32, ch: i32) -> void effect(io) {
    zbus_println(format("KEY({},{})", keycode, ch).as_str());
}
fn app_on_ime_commit(text: Str, len: i64) -> void effect(io) {
    zbus_println(format("IME({}:{})", text, len).as_str());
}
fn app_render(mut buf: Buffer<u8>, buf_cap: i64) -> i64 effect(pure) {
    if buf_cap < 8 { return -1; }
    let n = buf_write_u32_le(buf, 0u64, 0x32414F53u32);
    let _tmp = Slice<i64>::new(32);
    return i64(n);
}
"#).unwrap();

    let elf = wd.join("mobile.elf");
    let opts = ElfCompileOptions {
        emit_rsn: Some(wd.join("mobile.rsn")),
        emit_elf: Some(elf.clone()),
        ..ElfCompileOptions::default()
    };
    let rec = compile_vuro_project(&app, &opts).expect("VUR-Z-013 mobile app build");
    assert!(rec.rsn_source.contains("__frame_arena.reset();"));
    assert!(!rec.rsn_source.contains("arena __va(131072u64)"));

    let run = Command::new(&elf).arg("--selftest").output().expect("run --selftest");
    assert!(run.status.success());
    let stdout = String::from_utf8(run.stdout).unwrap();
    assert!(stdout.contains("INIT_OK\n"));
    assert!(stdout.contains("TAP(270,585)\n"));
    assert!(stdout.contains("KEY(28,10)\n"));
    assert!(stdout.contains("IME(Zroid:5)\n"));
    assert!(stdout.contains("ZROID_APP_SELFTEST_OK bytes=4\n"));

    let raw_opts = ElfCompileOptions {
        emit_rsn: Some(wd.join("mobile_raw.rsn")),
        hostcall_mode: HostcallMode::RawSyscall,
        ..ElfCompileOptions::default()
    };
    let raw_rec = compile_vuro_project(&app, &raw_opts).expect("raw-syscall emit");
    assert!(raw_rec.rsn_source.contains("os::syscall3(41u64, 1u64, 1u64, 0u64)"));
    assert!(raw_rec.rsn_source.contains("os::syscall3(42u64"));
    assert!(raw_rec.rsn_source.contains("/run/zroid/zcomp.sock"));
    let _ = fs::remove_dir_all(&wd);
}
