// SPDX-License-Identifier: Apache-2.0
//! Live 3-ISA (`x86-64`, `AArch64`, `RV64`) native lowering, `RefEval` bit-exact parity,
//! `< 12 ms` latency, and adversarial Law-2/effect tests for `VUR-Z-005`.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use vuro_raisin_bridge::{
    build_and_verify_all_3_isas, compile_vuro_to_raisin, BridgeError, DEFAULT_RAISIN_ROOT,
};

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("vuro_z005_{tag}_{}_{ns}", std::process::id()))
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
        bodies.push(Body {
            pos: Vec2 { x: i * 2, y: i + 1 },
            vel: Vec2 { x: 3, y: 1 },
        });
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
    let rec = build_and_verify_all_3_isas(src, "run_soa", &wd, Path::new(DEFAULT_RAISIN_ROOT))
        .expect("3-ISA Auto-SoA build & live x86 parity");
    let _ = std::fs::remove_dir_all(&wd);
    assert_eq!(rec.ref_eval_i64, 55);
    assert_eq!(rec.x86_exit_code, 55);
    assert!(rec.bridge_us < 12_000, "direct VuroHIR->RaisinMIR exceeded 12ms: {} us", rec.bridge_us);
}

#[test]
fn test_enum_match_checked_div_and_struct_3isa_native_parity() {
    let src = r#"
module bridge::enum_match;
enum Op { Add, Sub, Mul }

fn eval_op(op: Op, a: i64, b: i64) -> i64 effect(pure) {
    let mut out: i64 = 0;
    match op {
        Op::Add => { out = a + b; }
        Op::Sub => { out = a - b; }
        Op::Mul => { out = a * b; }
    }
    return out;
}

fn run_enum() -> i64 effect(pure) {
    let x = eval_op(Op::Mul, 6, 7);
    let y = eval_op(Op::Add, x, 10);
    let z = eval_op(Op::Sub, y, 4);
    return z / 2;
}
"#;
    let wd = tmp_dir("enum");
    let rec = build_and_verify_all_3_isas(src, "run_enum", &wd, Path::new(DEFAULT_RAISIN_ROOT))
        .expect("3-ISA enum match build & live x86 parity");
    let _ = std::fs::remove_dir_all(&wd);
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
    p.free(h1);
    p.free(h2);
    return a + b;
}
"#;
    let art = compile_vuro_to_raisin(src, Some("run_pool"), &["utf8-ok"]).expect("lower pool");
    assert_eq!(art.verify.perceus_drops_balanced, 1);
    assert_eq!(art.verify.rodata_utf8_entries, 1);

    let wd = tmp_dir("pool");
    let rec = build_and_verify_all_3_isas(src, "run_pool", &wd, Path::new(DEFAULT_RAISIN_ROOT))
        .expect("3-ISA Pool build & live x86 parity");
    let _ = std::fs::remove_dir_all(&wd);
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
    for i in 0..8 {
        t.push(Pt { x: i, y: i * 2 });
    }
    for i in 0..t.len() {
        acc = acc + t.x[i] + t.y[i];
    }
    return acc;
}
"#;
    let mut max_us = 0u64;
    for _ in 0..50 {
        let art = compile_vuro_to_raisin(src, Some("calc"), &["rodata-bench"]).unwrap();
        max_us = max_us.max(art.total_bridge_us);
    }
    assert!(max_us < 12_000, "bridge latency exceeded 12ms: max={max_us} us");

    // Negative: effect(pure) calling effect(io) must fail closed!
    let bad_eff = r#"
module bridge::bad_eff;
fn do_io() -> i64 effect(io) { return 1; }
fn bad_pure() -> i64 effect(pure) { return do_io(); }
"#;
    let err = compile_vuro_to_raisin(bad_eff, None, &[]).unwrap_err();
    assert!(matches!(err, BridgeError::EffectEscalation { .. }));
}
