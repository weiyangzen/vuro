// SPDX-License-Identifier: Apache-2.0
//! Comprehensive Integration & Adversarial Test Suite for `PLT-030` (`verify_ir_tv`):
//! - HIR optimizer passes (const fold, algebraic, strength reduce, DCE, StaticProven bounds elision)
//! - Multi-function Alive2-style TV with honest `SKIPPED` classification for `@fast_math`/float/IO
//! - Live Lean 4.34 witness verification (both universal `BitVec 32` AND `V15Specs.VerifyIrV15` reflective SoA)
//! - Adversarial rare-point miscompilation test proving Lean 4.34 catches bugs invisible to fuzzing
//! - Mandatory `20/20` real multi-layer compiler mutation-kill gate (HIR, Wasm32, C11, WGSL)

use linear_contract_checker::check_module;
use verify_ir_tv::{
    optimize_hir_with_report, run_mutation_kill_suite, verify_hir_pair, verify_program_ir,
    FnTvStatus, MutantLayer,
};
use vuro_v15_unified::{compile_source, BinOp, HirExprKind, HirStmt};

#[test]
fn test_opt_passes_all_five_passes_and_static_proven_elision() {
    let src = r#"
module test::opt_all;
struct Item { x: i32, y: i32 }

@verify(tv)
fn opt_showcase(a: i32, b: u32) -> i32 effect(pure) {
    let k = 8;
    let p = (a * k) + (a - a) + 0;
    let q = i32((b / 4u32) + (b % 8u32));
    if false {
        return 12345;
    } else {
        return p + q;
    }
    return 99999;
}

@verify(tv)
fn sum_table_proven(t: Table<Item>) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..t.len() {
        acc = acc + (t.x[i] * 2) + (t.y[i] + 0);
    }
    return acc;
}
"#;
    let hir = compile_source(src).expect("compile opt_all");
    let rep = check_module(&hir);
    assert!(rep.is_ok());
    let opt = optimize_hir_with_report(&hir, Some(&rep));

    let pass_names: Vec<&str> = opt.traces.iter().map(|t| t.pass_name.as_str()).collect();
    assert!(pass_names.contains(&"const_fold"), "missing const_fold: {pass_names:?}");
    assert!(pass_names.contains(&"algebraic_simplify"), "missing algebraic_simplify: {pass_names:?}");
    assert!(pass_names.contains(&"strength_reduce"), "missing strength_reduce: {pass_names:?}");
    assert!(pass_names.contains(&"dce"), "missing dce: {pass_names:?}");
    assert!(pass_names.contains(&"static_proven_elision"), "missing static_proven_elision: {pass_names:?}");
    assert!(opt.elided_bounds_sites.len() >= 2, "expected >=2 StaticProven table col elisions");

    let cert = verify_hir_pair(&hir, &opt.post_hir, Some(&rep), false, None);
    assert_eq!(cert.verified_fns, 2);
    assert_eq!(cert.refuted_fns, 0);
}

#[test]
fn test_multi_function_honest_classification_and_live_lean4() {
    let src = r#"
module test::multi_tv;
extern "c" fn host_emit(x: i32) -> void effect(io);

struct Row { a: i32, b: i32 }

@verify(tv)
fn affine_opt(x: i32, y: i32) -> i32 effect(pure) {
    let scale = 4;
    let t = (x * scale) + (y + 0) - (y - y);
    if true {
        return t;
    } else {
        return -1;
    }
}

@verify(tv)
fn unsigned_pow2(u: u32) -> u32 effect(pure) {
    return (u / 8u32) + (u % 16u32) + (u * 2u32);
}

@verify(tv)
fn bounded_acc(seed: i32) -> i32 effect(pure) {
    let mut s = seed + 0;
    for i in 0..4 {
        s = s + (i * 2);
    }
    return s;
}

@verify(tv)
fn soa_col_mix(t: Table<Row>, i: u32) -> i32 effect(pure) {
    return (t.a[i] * 4) + (t.b[i] + 0);
}

@fast_math
fn fast_fma(a: f32, b: f32, c: f32) -> f32 effect(pure) {
    return a * b + c;
}

fn plain_float(x: f64) -> f64 effect(pure) {
    return x * 2.0;
}

fn log_io(x: i32) -> void effect(io) {
    host_emit(x);
}
"#;
    let cert = verify_program_ir(src, true).expect("verify_program_ir multi");
    assert_eq!(cert.total_fns, 7, "json: {}", cert.to_json());
    assert_eq!(cert.verified_fns, 4, "json: {}", cert.to_json());
    assert_eq!(cert.skipped_fns, 3, "json: {}", cert.to_json());
    assert_eq!(cert.refuted_fns, 0, "json: {}", cert.to_json());
    assert_eq!(cert.lean_verified_fns, 4, "all 4 verifiable fns must be Lean 4.34 verified");
    assert!(cert.lean_axioms_clean, "Lean axioms must be clean (0 sorryAx)");
    assert!(cert.opt_rewrites >= 7);

    // Check honest SKIPPED classification for @fast_math, f64, and effect(io).
    for skipped_name in ["fast_fma", "plain_float", "log_io"] {
        let f = cert.functions.iter().find(|r| r.fn_name == skipped_name).expect(skipped_name);
        assert!(
            matches!(f.status, FnTvStatus::Skipped { .. }),
            "`{skipped_name}` MUST be honestly SKIPPED, got {:?}", f.status
        );
        assert!(!f.lean_verified);
    }

    // Check both Lean 4 verification strategies fired (universal BitVec 32 AND V15Specs.VerifyIrV15 reflective SoA)!
    let affine = cert.functions.iter().find(|r| r.fn_name == "affine_opt").unwrap();
    assert_eq!(affine.status, FnTvStatus::Verified);
    assert!(affine.lean_verified);
    assert_eq!(affine.lean_strategy.as_deref(), Some("lean4_bv32_universal"));

    let soa = cert.functions.iter().find(|r| r.fn_name == "soa_col_mix").unwrap();
    assert_eq!(soa.status, FnTvStatus::Verified);
    assert!(soa.lean_verified);
    assert_eq!(soa.lean_strategy.as_deref(), Some("lean4_verify_ir_v15_reflective"));
}

#[test]
fn test_adversarial_lean4_catches_single_point_bug_invisible_to_fuzzing() {
    // Only 1 out of 2^32 inputs (x == 1513888231 = 0x5A3C19E7) differs between pre and post!
    // Concrete edge/random testing will not hit this single point, proving Lean 4.34 `bv_decide`
    // performs genuine universal bitvector verification over all 2^32 inputs (NOT a stub!).
    let pre_src = r#"
module test::rare_pre;
@verify(tv)
fn rare_bug(x: i32) -> i32 effect(pure) {
    if x == 1513888231 {
        return (x * 2) + 1;
    } else {
        return x * 2;
    }
}
"#;
    let post_src = r#"
module test::rare_post;
@verify(tv)
fn rare_bug(x: i32) -> i32 effect(pure) {
    return x << 1;
}
"#;
    let pre_hir = compile_source(pre_src).expect("pre");
    let bad_post_hir = compile_source(post_src).expect("post");

    let cert = verify_hir_pair(&pre_hir, &bad_post_hir, None, true, None);
    assert_eq!(cert.refuted_fns, 1, "Lean 4.34 MUST refute the 1-in-2^32 single-point miscompilation!");
    assert_eq!(cert.verified_fns, 0);
    let r = &cert.functions[0];
    match &r.status {
        FnTvStatus::Refuted { counterexample } => {
            assert!(
                counterexample.reason.contains("Lean 4.34 rejected") || counterexample.reason.contains("mismatch"),
                "unexpected refutation reason: {}", counterexample.reason
            );
        }
        other => panic!("expected Refuted, got {other:?}"),
    }
}

#[test]
fn test_adversarial_counterexample_refutation_add_to_xor() {
    let src = r#"
module test::bad_xor;
@verify(tv)
fn sum2(a: i32, b: i32) -> i32 effect(pure) {
    return a + b;
}
"#;
    let pre = compile_source(src).unwrap();
    let mut bad_post = pre.clone();
    if let HirStmt::Return { value: Some(ref mut e), .. } = bad_post.functions[0].body[0] {
        if let HirExprKind::Binary { ref mut op, .. } = e.kind {
            *op = BinOp::BitXor;
        }
    }
    let cert = verify_hir_pair(&pre, &bad_post, None, false, None);
    assert_eq!(cert.refuted_fns, 1);
    let FnTvStatus::Refuted { counterexample } = &cert.functions[0].status else {
        panic!("expected Refuted");
    };
    assert_eq!(counterexample.inputs.len(), 2);
    assert_ne!(counterexample.pre_output, counterexample.post_output);
}

#[test]
fn test_auto_soa_reflective_lean4_witness_is_init_only() {
    let src = r#"
module test::soa_only;
struct Metric { lo: i32, hi: i32 }
@verify(tv)
fn diff_scaled(t: Table<Metric>, idx: u32) -> i32 effect(pure) {
    return (t.hi[idx] * 8) - (t.lo[idx] * 2) + 0;
}
"#;
    let cert = verify_program_ir(src, true).expect("soa reflective TV");
    assert_eq!(cert.verified_fns, 1);
    assert_eq!(cert.lean_verified_fns, 1);
    assert!(cert.lean_axioms_clean);
    let wit = cert.lean_witness_code.as_deref().expect("witness code");
    assert!(wit.contains("import V15Specs.VerifyIrV15"));
    assert!(wit.contains("checkTvObligation_sound"));
    assert!(!wit.contains("import Std.Tactic.BVDecide"), "reflective SoA witness must be pure Init-only");
    assert!(!cert.lean_stdout.contains("sorryAx"));
}

#[test]
fn test_mandatory_20_of_20_mutation_kill_gate() {
    let rep = run_mutation_kill_suite();
    assert_eq!(rep.total, 20, "must test all 20 mutants");
    assert_eq!(rep.killed, 20, "all 20 mutants MUST be killed! report: {}", rep.to_json());
    assert_eq!(rep.survived, 0);

    let count_layer = |l: MutantLayer| rep.results.iter().filter(|r| r.layer == l && r.killed).count();
    assert_eq!(count_layer(MutantLayer::HirOptimizer), 5);
    assert_eq!(count_layer(MutantLayer::Wasm32Codegen), 5);
    assert_eq!(count_layer(MutantLayer::C11Codegen), 5);
    assert_eq!(count_layer(MutantLayer::WgslCodegen), 5);

    for i in 1..=20 {
        let id = format!("M{i:02}");
        assert!(rep.results.iter().any(|r| r.id == id && r.killed), "missing killed mutant {id}");
    }
}

#[test]
fn test_tv_json_receipt_schema() {
    let src = r#"
module test::json_schema;
@verify(tv)
fn dbl(x: i32) -> i32 effect(pure) { return x * 2 + 0; }
@fast_math
fn fadd(a: f32, b: f32) -> f32 effect(pure) { return a + b; }
"#;
    let cert = verify_program_ir(src, false).unwrap();
    let j = cert.to_json();
    for needle in [
        "\"status\":\"ok\"",
        "\"verified_fns\":1",
        "\"skipped_fns\":1",
        "\"refuted_fns\":0",
        "\"total_fns\":2",
        "\"status\":\"VERIFIED\"",
        "\"status\":\"SKIPPED\"",
        "\"skip_reason\":",
    ] {
        assert!(j.contains(needle), "JSON missing `{needle}`:\n{j}");
    }
}

#[test]
fn test_u8_wrapping_and_early_return_if_lean4_tv() {
    let src = r#"
module test::u8_and_early;
@verify(tv)
fn wrap_u8_mul2(a: u8, b: u8) -> u8 effect(pure) {
    return (a + b) * 2u8 + 0u8;
}

@verify(tv)
fn abs_early(x: i32) -> i32 effect(pure) {
    if x < 0 {
        return -x + 0;
    }
    return x * 1;
}
"#;
    let cert = verify_program_ir(src, true).expect("u8 & early return TV");
    assert_eq!(cert.verified_fns, 2);
    assert_eq!(cert.refuted_fns, 0);
    assert_eq!(cert.lean_verified_fns, 2);
    assert!(cert.lean_axioms_clean);
}

#[test]
fn test_zero_trip_loop_dce_and_bitwise_identities_lean4_tv() {
    let src = r#"
module test::dce_bitwise;
@verify(tv)
fn bit_clean(x: u32, y: u32) -> u32 effect(pure) {
    let mut acc = (x | 0u32) + (y & 0u32) + (x ^ x);
    for i in 5u32..2u32 {
        acc = acc + i;
    }
    return (acc << 0u32) ^ 0u32;
}
"#;
    let cert = verify_program_ir(src, true).expect("dce & bitwise TV");
    assert_eq!(cert.verified_fns, 1);
    assert_eq!(cert.refuted_fns, 0);
    assert_eq!(cert.lean_verified_fns, 1);
    assert!(cert.lean_axioms_clean);
    assert!(cert.opt_rewrites >= 6);
}

#[test]
fn test_adversarial_unproven_bounds_elision_refuted_by_tv() {
    let src = r#"
module test::unproven_oob;
fn read_slice(s: Slice<i32>, idx: u32) -> i32 effect(pure) {
    return s[idx];
}
"#;
    let pre = compile_source(src).unwrap();
    let rep = check_module(&pre);
    assert!(rep.sites.iter().any(|s| s.kind == linear_contract_checker::CheckKind::Bounds && !s.can_elide_runtime_check));
    assert!(rep.summary.checked_at_runtime >= 1);
    let mut bad_post = pre.clone();
    if let HirStmt::Return { value: Some(ref mut e), .. } = bad_post.functions[0].body[0] {
        e.kind = HirExprKind::IntLit(0);
    }
    let cert = verify_hir_pair(&pre, &bad_post, Some(&rep), false, None);
    assert_eq!(cert.refuted_fns, 1);
    let FnTvStatus::Refuted { counterexample } = &cert.functions[0].status else {
        panic!("expected Refuted");
    };
    assert!(counterexample.reason.contains("bounds-check elision"));
}
