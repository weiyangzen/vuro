// SPDX-License-Identifier: Apache-2.0
//! Comprehensive Unit, Integration, Adversarial, and Unified v1.5 Compiler Coverage Tests
//! for `MIG-011` (`diff_fuzz_10k`).

use std::collections::HashSet;
use std::fs;

use diff_fuzz_10k::{
    format_receipt_json, generate_program, generate_program_in_family, html_output_is_safe,
    run_differential_suite, run_fuzz_campaign, run_shrinker_self_test, sanitize_html_bytes,
    scan_rfc5322_mime, shrink_program, DiffRunConfig, ProgramFamily,
};
use linear_contract_checker::check_source;
use vuro_v15_unified::{
    compile_and_eval, compile_source, diagnostics_to_json, lex, parse, verify_hir_module,
    EvalConfig, EvalError, IntMode, PoolVal, RefEval, Value, KEYWORDS,
};

#[test]
fn test_generator_determinism_and_uniqueness_across_all_4_families() {
    let seed = 0x1234_5678_9ABC_DEF0;
    let mut hashes = HashSet::new();
    let mut counts = [0usize; 4];

    for id in 0..1000 {
        let p1 = generate_program(seed, id);
        let p2 = generate_program(seed, id);
        assert_eq!(p1.source, p2.source, "generator must be deterministic for id={id}");
        assert_eq!(p1.source_hash, p2.source_hash);
        assert!(hashes.insert(p1.source_hash), "duplicate program generated at id={id}");
        match p1.family {
            ProgramFamily::ScalarControl => counts[0] += 1,
            ProgramFamily::SoaSliceBuffer => counts[1] += 1,
            ProgramFamily::AdtGenericsClosure => counts[2] += 1,
            ProgramFamily::WgslShader => {
                assert!(p1.shader_spec.is_some(), "Family D must emit ShaderEvalSpec");
                counts[3] += 1;
            }
        }
    }
    assert_eq!(counts, [300, 250, 250, 200]);

    // Explicit per-family generator API
    for fam in [
        ProgramFamily::ScalarControl,
        ProgramFamily::SoaSliceBuffer,
        ProgramFamily::AdtGenericsClosure,
        ProgramFamily::WgslShader,
    ] {
        let p = generate_program_in_family(seed, 42, fam);
        assert_eq!(p.family, fam);
        assert!(compile_source(&p.source).is_ok(), "family {:?} failed to compile", fam);
    }
}

#[test]
fn test_live_4way_out_of_process_parity_and_json_receipt() {
    let cfg = DiffRunConfig {
        programs: 200,
        seed: 0xBEEF_CAFE_1500_0011,
        batch_size: 50,
        threads: 4,
        counterexample_dir: None,
    };
    let diff = run_differential_suite(&cfg);
    assert_eq!(diff.programs_tested, 200);
    assert_eq!(diff.unique_programs, 200);
    assert!(diff.mismatches.is_empty(), "mismatches: {:?}", diff.mismatches);
    assert_eq!(diff.ref_eval_verified, 200);
    assert_eq!(diff.ir_opt_verified, 200);
    assert_eq!(diff.vrb2_verified, 200);
    assert_eq!(diff.out_of_process_c11_verified, 200);
    assert_eq!(diff.out_of_process_node_wasm_verified, 200);
    assert_eq!(diff.wgsl_shaders_verified, 40);
    assert!(diff.total_elided_bounds_checks > 0);
    assert!(diff.total_elided_div_checks > 0);

    let tmp = std::env::temp_dir().join(format!("vuro_mig011_t_shrink_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let shrink = run_shrinker_self_test(Some(&tmp));
    assert!(shrink.passed, "shrinker self-test failed: {:?}", shrink);
    assert!(shrink.initial_stmts >= 20);
    assert!(shrink.shrunk_lines <= 5);
    assert_ne!(shrink.ref_val, shrink.buggy_c11_val);
    let saved = shrink.saved_path.as_ref().expect("saved shrunk reproducer path");
    assert!(std::path::Path::new(saved).is_file());
    let _ = fs::remove_dir_all(&tmp);

    let fuzz = run_fuzz_campaign(200_000, cfg.seed, 4);
    assert_eq!(fuzz.total_executions, 200_000);
    assert_eq!(fuzz.total_panics, 0);
    assert_eq!(fuzz.html_invariant_violations, 0);
    assert!(fuzz.lexer.executions > 0 && fuzz.parser.executions > 0);
    assert!(fuzz.vrb2.executions > 0 && fuzz.mime.executions > 0 && fuzz.html.executions > 0);

    let receipt = format_receipt_json(cfg.seed, &diff, &shrink, &fuzz, 1.234);
    assert!(receipt.contains("\"schema\": \"vuro.mig011.diff_fuzz_10k.v1\""));
    assert!(receipt.contains("\"mismatches\": 0"));
    assert!(receipt.contains("\"delta_shrinker_self_test\": true"));
    assert!(receipt.contains("\"fuzz_panics\": 0"));
}

#[test]
fn test_delta_shrinker_handles_non_reproducing_and_custom_oracle() {
    let src = "module s;\nfn entry() -> i64 effect(pure) {\n    let a = 1;\n    let b = 2;\n    return i64(a + b);\n}\n";
    let no_bug = shrink_program(src, |_| false);
    assert!(!no_bug.reproduced_initially);
    assert_eq!(no_bug.oracle_calls, 1);

    // Custom oracle: fails whenever source contains `999`
    let noisy = "module s;\nfn dead() -> i32 effect(pure) {\n    return 1;\n}\nfn entry() -> i64 effect(pure) {\n    let d1 = 10;\n    let d2 = 20;\n    let d3 = 30;\n    let x = 999;\n    return i64(x);\n}\n";
    let shrunk = shrink_program(noisy, |cand| compile_source(cand).is_ok() && cand.contains("999"));
    assert!(shrunk.reproduced_initially);
    assert!(shrunk.shrunk_lines <= 5, "got:\n{}", shrunk.shrunk_source);
    assert!(!shrunk.shrunk_source.contains("fn dead"));
}

#[test]
fn test_mime_scanner_and_html_sanitizer_adversarial_edge_cases() {
    // RFC-5322 / MIME headers, folding, multipart boundaries, malformed lines
    let msg = b"From: alice@example.com\r\nContent-Type: multipart/mixed; boundary=b1\r\n folded-continuation\r\nBadLineNoColon\r\n\r\n--b1\r\nHello\r\n--b1--\r\n";
    let r = scan_rfc5322_mime(msg);
    assert_eq!(r.header_count, 2);
    assert_eq!(r.folded_lines, 1);
    assert_eq!(r.malformed_lines, 1);
    assert!(r.has_content_type);
    assert_eq!(r.boundary_markers, 2);
    assert_eq!(r.body_offset as usize, msg.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4);

    // HTML sanitizer adversarial XSS vectors including attribute-smuggling via unclosed quote!
    let vectors: &[&[u8]] = &[
        b"<script>alert(1)</script><p>safe</p>",
        b"<a href=\"javascript:alert(1)\" onclick=\"evil()\">click</a>",
        b"<a href=\"https://example.com onclick=alert(1)\">smuggled</a>",
        b"<a href=\"https://example.com/javascript:evil\">embedded-scheme</a>",
        b"<a href=\"  https://good.example/path  \" onmouseover=\"x\">ok</a>",
        b"<SVG onload=alert(1)><iframe src=\"x\">y</iframe><!-- secret --><div onerror=1>hi</div>",
        b"<<script></script>script>alert(1)</script><p>ok",
        b"<object data=\"data:text/html,boom\"></object><style>body{}</style><b>bold</b>",
    ];
    let mut out = Vec::new();
    for &v in vectors {
        let _st = sanitize_html_bytes(v, &mut out);
        assert!(
            html_output_is_safe(&out),
            "unsafe output for `{}`: `{}`",
            String::from_utf8_lossy(v),
            String::from_utf8_lossy(&out)
        );
    }
    // Verify safe link preserved cleanly
    sanitize_html_bytes(b"<a href=\"https://example.com\" onclick=\"x\">hi</a>", &mut out);
    assert_eq!(String::from_utf8_lossy(&out), "<a href=\"https://example.com\">hi</a>");
}

#[test]
fn test_unified_v15_compiler_broad_positive_and_negative_branch_coverage() {
    assert_eq!(KEYWORDS.len(), 18);

    // 1. Broad positive feature matrix covering f64, u64, bool, if-expr, block-expr,
    //    nested match, inclusive ranges `0..=N`, compound assignments, Pool, SharedSlice,
    //    Buffer, Table, Slice, extern, attributes, checked vs wrapping IntMode.
    let rich_src = r#"
module cov::rich;
extern "c" fn host_trace(code: i32) -> void effect(io);

struct Inner { a: u8, b: u64 }
struct Outer { inn: Inner, f: f64, ok: bool }
enum Kind { A(i32), B(bool), C }

@verify(tv)
@export(napi)
fn scalar_matrix(x: i32, y: i64, u: u64, f: f64) -> f64 effect(pure) {
    let mut a = x;
    a += 3; a -= 1; a *= 2; a /= 2; a %= 7;
    let b = !false && (a != 0 || a < 10) && (a <= 100) && (a >= -100) && (a > -200);
    let c = if b { f + 1.5 } else { f - 1.5 };
    let d = {
        let mut s: u64 = u;
        for i in 0u64..=3u64 { s += i; }
        let s2 = (s << 1u64) >> 1u64;
        let s3 = (s2 & 255u64) | 1u64;
        f64(s3 ^ 3u64)
    };
    let e = match b { true => 2.0, false => 0.0 };
    let k = match Kind::A(a) {
        Kind::A(v) => f64(v),
        Kind::B(_) => 1.0,
        Kind::C => 0.0,
    };
    let y2 = (y + 10) - 3;
    let neg_f = -c;
    let rem_f = (f + 5.25) % 2.0;
    return c + d + e + k + f64(y2) + neg_f + rem_f;
}

@verify(static_only)
fn safe_div_ok(a: i32, b: i32) -> i32 effect(pure) pre(b != 0) {
    return a / b;
}

fn containers_matrix() -> i64 effect(pure) {
    let mut t = Table::<Outer>::with_capacity(2);
    t.push(Outer { inn: Inner { a: 5u8, b: 10u64 }, f: 2.5, ok: true });
    t.push(Outer { inn: Inner { a: 9u8, b: 20u64 }, f: 3.5, ok: false });
    let o0 = t[0];
    let mut sl = Slice::<f64>::new(2);
    sl[0] = o0.f; sl[1] = 4.5;
    let ssum = reduce_sum(sl) + reduce_max(sl);

    let mut sh = SharedSlice::<u32>::new(2);
    sh.atomic_store(0u32, 7u32);
    let _old = sh.atomic_add(0u32, 5u32);
    let shv = sh.atomic_load(0u32);

    let mut p = Pool::<i32>::new();
    let h = p.alloc(40);
    p.set(h, 42);
    let pv = p.get(h);
    p.free(h);

    let mut buf = Buffer::<u8>::new();
    buf.push(b'A'); buf.push(b'\t'); buf.push(b'\n'); buf.push(b'\r'); buf.push(b'\\'); buf.push(b'\'');
    let mut bacc = 0u32;
    for byte in buf { bacc += u32(byte); }
    let mut sl_i = Slice::<i32>::new(2);
    sl_i[0] = 3; sl_i[1] = 4;
    for v in sl_i { bacc += u32(v); }

    return i64(ssum) + i64(shv) + i64(pv) + i64(bacc) + i64(t.len()) + i64(sh.len());
}

fn trigger_div0(a: i32, b: i32) -> i32 effect(pure) { return a / b; }
fn trigger_oob() -> i32 effect(pure) { let s = Slice::<i32>::new(2); return s[5]; }
fn trigger_uaf() -> i32 effect(pure) { let mut p = Pool::<i32>::new(); let h = p.alloc(1); p.free(h); return p.get(h); }
fn trigger_loop() -> i32 effect(pure) { let mut i = 0; while i >= 0 { i += 1; } return i; }
fn trigger_pre(x: i32) -> i32 effect(pure) pre(x > 0) { return x; }
fn trigger_overflow(a: i32, b: i32) -> i32 effect(pure) { return a + b; }
fn io_caller() -> void effect(io) { host_trace(1); }
"#;
    let hir = compile_source(rich_src).expect("rich_src compiles");
    assert!(verify_hir_module(&hir).is_ok());
    assert!(check_source(rich_src).is_ok());

    let res = compile_and_eval(rich_src, "containers_matrix", vec![]).expect("containers_matrix");
    assert!(matches!(res.value, Value::I64(_)));

    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let sm = ev.call("scalar_matrix", vec![Value::I32(5), Value::I64(2), Value::U64(4), Value::F64(3.0)]).unwrap();
    assert!(matches!(sm.value, Value::F64(_)));
    assert_eq!(ev.call("safe_div_ok", vec![Value::I32(10), Value::I32(2)]).unwrap().value, Value::I32(5));

    // Runtime error paths in RefEval
    assert!(matches!(ev.call("trigger_div0", vec![Value::I32(1), Value::I32(0)]), Err(EvalError::DivisionByZero)));
    assert!(matches!(ev.call("trigger_oob", vec![]), Err(EvalError::IndexOutOfBounds { .. })));
    assert!(matches!(ev.call("trigger_uaf", vec![]), Err(EvalError::UseAfterFree { .. })));
    assert!(matches!(ev.call("trigger_pre", vec![Value::I32(-1)]), Err(EvalError::PreconditionFailed { .. })));
    assert!(matches!(ev.call("io_caller", vec![]), Err(EvalError::UnknownFunction(_))));
    assert!(matches!(ev.call("nonexistent", vec![]), Err(EvalError::UnknownFunction(_))));

    let mut ev_budget = RefEval::new(&hir, EvalConfig { step_budget: 200, int_mode: IntMode::Checked });
    assert!(matches!(ev_budget.call("trigger_loop", vec![]), Err(EvalError::StepBudgetExceeded { .. })));
    assert!(matches!(
        ev_budget.call("trigger_overflow", vec![Value::I32(i32::MAX), Value::I32(1)]),
        Err(EvalError::IntOverflow)
    ));

    // PoolVal edge methods
    let mut pv = PoolVal::with_capacity(2);
    let Value::Handle { slot, gen } = pv.alloc(Value::I32(9)) else { unreachable!() };
    assert_eq!(pv.get(slot, gen).unwrap(), Value::I32(9));
    pv.set(slot, gen, Value::I32(11)).unwrap();
    pv.free(slot, gen).unwrap();
    assert!(pv.set(slot, gen, Value::I32(12)).is_err());
    assert!(pv.free(slot, gen).is_err());

    // 2. Negative frontend / lexer / parser / typeck / Anti-Cartesian diagnostic paths
    let bad_programs: &[&str] = &[
        // Lexer errors: unterminated block comment, bad byte literal, bad hex, unknown char, unterminated string
        "/* unterminated",
        "fn f() -> u8 effect(pure) { return b'a; }",
        "fn f() -> i32 effect(pure) { return 0x; }",
        "fn f() -> i32 effect(pure) { return 0b; }",
        "fn f() -> i32 effect(pure) { return $; }",
        "extern \"unterminated",
        // Parser errors
        "module ;",
        "@unknown_attr fn f() -> void effect(pure) {}",
        "@verify(bogus) fn f() -> void effect(pure) {}",
        "struct { x: i32 }",
        "fn f(x: i32) -> i32 effect(bogus) { return x; }",
        "fn f() -> i32 effect(pure) { let = 1; return 0; }",
        // Anti-Cartesian Law 1: non-flat Table / recursive struct inside Table
        "struct Bad { s: Slice<i32> } fn f(t: Table<Bad>) -> u32 effect(pure) { return t.len(); }",
        "struct Rec { next: Rec } fn f(t: Table<Rec>) -> u32 effect(pure) { return t.len(); }",
        // Escaping closure
        "fn f() -> fn(i32) -> i32 effect(pure) { return |x| x; }",
        "fn f() -> i32 effect(pure) { let g = |x| x + 1; return 0; }",
        // Effect violation & shader forbidden effect
        "extern \"c\" fn io_op() -> void effect(io); fn p() -> void effect(pure) { io_op(); }",
        "@shader(workgroup = 64) fn s() -> void effect(io) {}",
        // SharedSlice non-atomic write (Law 4)
        "fn s(inout sh: SharedSlice<u32>) -> void effect(pure) { sh[0u32] = 1u32; }",
        // Lease conflict
        "fn l(inout b: Buffer<u8>) -> void effect(pure) { lease(b) { b.push(1u8); } }",
        // Non-exhaustive match
        "enum E { A, B } fn f(e: E) -> i32 effect(pure) { return match e { E::A => 1 }; }",
        // Type mismatch, immutability, arity, unbound var/field/method
        "fn f() -> i32 effect(pure) { let x = 1; x = 2; return x; }",
        "fn f() -> i32 effect(pure) { return true + 1; }",
        "fn g(a: i32) -> i32 effect(pure) { return a; } fn f() -> i32 effect(pure) { return g(1, 2); }",
        "fn f() -> i32 effect(pure) { return nope; }",
        "struct S { a: i32 } fn f(s: S) -> i32 effect(pure) { return s.missing; }",
        "fn f(s: Slice<i32>) -> i32 effect(pure) { return s.bogus(); }",
        // Mono recursion depth
        "struct Wrap<T> { v: T } fn r<T>(x: T) -> i32 effect(pure) { return r(Wrap::<T> { v: x }); } fn f() -> i32 effect(pure) { return r(1); }",
    ];
    for &bad in bad_programs {
        let err = compile_source(bad).expect_err(&format!("expected failure for: {bad}"));
        let j = diagnostics_to_json(&err);
        assert!(j.starts_with('[') && j.ends_with(']'));
        // Also exercise lex/parse directly where applicable
        if let Ok(toks) = lex(bad) {
            let _ = parse(&toks);
        }
    }
}
