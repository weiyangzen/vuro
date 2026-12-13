// SPDX-License-Identifier: Apache-2.0
//! Comprehensive unit, integration, and adversarial tests for Vuro v1.5 unified core.

use vuro_v15_unified::*;

fn expect_err_code(src: &str, expected_code: &str) -> Vec<Diagnostic> {
    match compile_source(src) {
        Ok(hir) => panic!("expected compile failure `{}`, but succeeded with module `{}`", expected_code, hir.name),
        Err(diags) => {
            assert!(
                diags.iter().any(|d| d.code == expected_code),
                "expected code `{}`, got diagnostics: {:?}", expected_code, diags
            );
            diags
        }
    }
}

#[test]
fn test_exact_18_keywords_and_lexer_literals() {
    assert_eq!(KEYWORDS.len(), 18);
    let expected = [
        "module", "extern", "struct", "enum", "fn", "let", "mut", "inout", "if",
        "else", "for", "in", "while", "match", "return", "lease", "effect", "pre",
    ];
    assert_eq!(KEYWORDS, expected);

    // Primitives & containers are identifiers (not keywords); true/false are BoolLit; 0..n is IntLit + DotDot.
    let toks = lex("true false i32 f32 Table 0xFFu8 0b1010 0..10 b'\\r' /* nested /* ok */ */ // line").unwrap();
    assert!(matches!(toks[0].kind, TokenKind::BoolLit(true)));
    assert!(matches!(toks[1].kind, TokenKind::BoolLit(false)));
    assert!(matches!(&toks[2].kind, TokenKind::Ident(s) if s == "i32"));
    assert!(matches!(&toks[3].kind, TokenKind::Ident(s) if s == "f32"));
    assert!(matches!(&toks[4].kind, TokenKind::Ident(s) if s == "Table"));
    assert!(matches!(&toks[5].kind, TokenKind::IntLit { value: 255, suffix: Some(s) } if s == "u8"));
    assert!(matches!(toks[6].kind, TokenKind::IntLit { value: 10, suffix: None }));
    assert!(matches!(toks[7].kind, TokenKind::IntLit { value: 0, suffix: None }));
    assert!(matches!(toks[8].kind, TokenKind::DotDot));
    assert!(matches!(toks[9].kind, TokenKind::IntLit { value: 10, suffix: None }));
    assert!(matches!(&toks[10].kind, TokenKind::IntLit { value: 13, suffix: Some(s) } if s == "u8"));
}

#[test]
fn test_attributes_and_extern_parsing() {
    let src = r#"
module test::attrs;
extern "c" fn host_log(code: i32) -> void effect(io);
@shader(workgroup = 256)
@fast_math
fn saxpy(a: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) pre(x.len() == y.len()) {
    for i in 0..x.len() { y[i] = a * x[i] + y[i]; }
}
@export(napi)
@verify(tv)
fn add_i32(a: i32, b: i32) -> i32 effect(pure) { return a + b; }
@verify(static_only)
fn safe_div(a: i32, b: i32) -> i32 effect(pure) pre(b != 0) { return a / b; }
"#;
    let hir = compile_source(src).unwrap();
    assert_eq!(hir.externs.len(), 1);
    let saxpy = hir.find_fn("saxpy").unwrap();
    assert_eq!(saxpy.attrs.shader_workgroup, Some(256));
    assert!(saxpy.attrs.fast_math);
    assert_eq!(saxpy.preconditions.len(), 1);
    let add = hir.find_fn("add_i32").unwrap();
    assert_eq!(add.attrs.export.as_deref(), Some("napi"));
    assert_eq!(add.attrs.verify, Some(VerifyMode::Tv));
    assert_eq!(hir.find_fn("safe_div").unwrap().attrs.verify, Some(VerifyMode::StaticOnly));
}

#[test]
fn test_bidirectional_inference_and_contextual_literals() {
    let src = r#"
module test::infer;
fn infer_i64() -> i64 effect(pure) {
    let a = 10;
    let b = 32;
    let c = a + b;
    return c;
}
fn sum_u64(n: u64) -> u64 effect(pure) {
    let mut acc = 0;
    for i in 0..n { acc += i; }
    return acc;
}
fn scale_f32(x: f32) -> f32 effect(pure) {
    let dt = 0.016;
    return x * dt;
}
fn default_f64() -> f64 effect(pure) {
    let v = 1.5;
    return v + 2.5;
}
"#;
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    assert_eq!(ev.call("infer_i64", vec![]).unwrap().value, Value::I64(42));
    assert_eq!(ev.call("sum_u64", vec![Value::U64(10)]).unwrap().value, Value::U64(45));
    assert_eq!(ev.call("scale_f32", vec![Value::F32(100.0)]).unwrap().value, Value::F32(1.6_f32));
    assert_eq!(ev.call("default_f64", vec![]).unwrap().value, Value::F64(4.0));
}

#[test]
fn test_recursive_flat_struct_auto_soa_and_particle_update() {
    let src = r#"
module test::soa;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
struct MixedAlign { tag: u8, id: u64, ok: bool }

fn step_particles(inout ps: Table<Particle>, dt: f32) -> f32 effect(pure) {
    for i in 0..ps.len() {
        ps[i].pos.x += ps[i].vel.x * dt;
        ps.pos.y[i] = ps.pos.y[i] + ps.vel.y[i] * dt;
        ps[i].pos.z += ps[i].vel.z * dt;
    }
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass);
}

fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.0 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: 0.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.5 }, mass: 12.5 });
    let dt = 0.5;
    let s = step_particles(ps, dt);
    let p0 = ps[0];
    return s + p0.pos.y;
}

fn check_mixed(t: Table<MixedAlign>) -> u32 effect(pure) { return t.len(); }
"#;
    let hir = compile_source(src).unwrap();
    let pl = hir.soa_layout("Particle").expect("Particle SoA layout");
    assert_eq!(pl.column_paths(), vec!["pos.x", "pos.y", "pos.z", "vel.x", "vel.y", "vel.z", "mass"]);
    let offsets: Vec<u32> = pl.columns.iter().map(|c| c.byte_offset).collect();
    assert_eq!(offsets, vec![0, 4, 8, 12, 16, 20, 24]);
    assert_eq!(pl.total_row_bytes, 28);
    assert_eq!(pl.max_align, 4);

    let ml = hir.soa_layout("MixedAlign").expect("MixedAlign SoA layout");
    let m_offsets: Vec<u32> = ml.columns.iter().map(|c| c.byte_offset).collect();
    assert_eq!(m_offsets, vec![0, 8, 16]);
    assert_eq!(ml.max_align, 8);
    assert_eq!(ml.total_row_bytes, 24);

    let mut ev = RefEval::new(&hir, EvalConfig::default());
    // p0.pos.x = 1 + 2*0.5 = 2.0, p1.pos.x = 10 - 0.5 = 9.5 -> sum = 11.5
    // max(mass) = 12.5 -> s = 24.0; p0.pos.y = 2.0 + 1.0*0.5 = 2.5 -> total = 26.5
    assert_eq!(ev.call("run_sim", vec![]).unwrap().value, Value::F32(26.5));
}

#[test]
fn test_generics_monomorphization_and_flat_adt_exhaustive_match() {
    let src = r#"
module test::gen_adt;
struct Pair<A, B> { first: A, second: B }
enum Token { Word(u32), Num(i64), Eof }

fn clamp<T>(x: T, lo: T, hi: T) -> T effect(pure) {
    if x < lo { return lo; }
    if x > hi { return hi; }
    return x;
}

fn score_token(t: Token) -> i64 effect(pure) {
    return match t {
        Token::Word(len) => i64(len) * 10,
        Token::Num(v) => v,
        Token::Eof => -1,
    };
}

fn run_all() -> i64 effect(pure) {
    let a = clamp(15, 0, 10);
    let b = clamp::<f32>(-2.5, 0.0, 1.0);
    let p = Pair::<i32, f32> { first: a, second: b };
    let mut toks = Table::<Token>::with_capacity(3);
    toks.push(Token::Word(4u32));
    toks.push(Token::Num(7));
    toks.push(Token::Eof);
    let mut total = i64(p.first);
    for i in 0..toks.len() {
        total += score_token(toks[i]);
    }
    return total;
}
"#;
    let hir = compile_source(src).unwrap();
    assert!(hir.find_fn("clamp__i32").is_some());
    assert!(hir.find_fn("clamp__f32").is_some());
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    // p.first=10, Word(4)=40, Num(7)=7, Eof=-1 -> 56
    assert_eq!(ev.call("run_all", vec![]).unwrap().value, Value::I64(56));
}

#[test]
fn test_lambda_lifted_closures_higher_order_and_map_filter_reduce() {
    let src = r#"
module test::closures;
fn apply_twice<T>(x: T, f: fn(T) -> T) -> T effect(pure) {
    return f(f(x));
}

fn run_closures(scale: i32, bias: i32) -> i32 effect(pure) {
    let twice = apply_twice(3, |v| v * scale + bias);
    let mut xs = Slice::<i32>::new(5);
    for i in 0..5 { xs[i] = i32(i) + 1; }
    let doubled = xs.map(|x| x * scale);
    let big = doubled.filter(|x| x > 4);
    let sum = big.reduce(0, |acc, x| acc + x);
    return twice + sum;
}
"#;
    let hir = compile_source(src).unwrap();
    let lifted_count = hir.functions.iter().filter(|f| f.attrs.is_lifted_closure).count();
    assert_eq!(lifted_count, 4);
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    // scale=2, bias=1: apply_twice(3) = ((3*2+1)*2+1) = 15
    // xs = [1,2,3,4,5], doubled = [2,4,6,8,10], >4 = [6,8,10], sum = 24 -> total = 39
    assert_eq!(ev.call("run_closures", vec![Value::I32(2), Value::I32(1)]).unwrap().value, Value::I32(39));
}

#[test]
fn test_pool_handle_generational_uaf_trap_and_shared_slice_atomics() {
    let src = r#"
module test::pool_shared;
struct Node { val: i32, next: Handle<Node> }

fn pool_ok() -> i32 effect(pure) {
    let mut p = Pool::<i32>::with_capacity(4);
    let h1 = p.alloc(10);
    let h2 = p.alloc(20);
    p.set(h1, 15);
    let s = p.get(h1) + p.get(h2);
    p.free(h1);
    let h3 = p.alloc(99);
    return s + p.get(h3) + i32(p.len());
}

fn pool_uaf() -> i32 effect(pure) {
    let mut p = Pool::<i32>::new();
    let h1 = p.alloc(42);
    p.free(h1);
    let _h2 = p.alloc(77);
    return p.get(h1);
}

@shader(workgroup = 64)
fn atomic_accum(inout sh: SharedSlice<u32>, n: u32) -> u32 effect(pure) {
    sh.atomic_store(0, 10u32);
    for i in 0..n {
        let _old = sh.atomic_add(0, i);
    }
    return sh.atomic_load(0);
}
"#;
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    // 15 + 20 + 99 + 2(len) = 136
    assert_eq!(ev.call("pool_ok", vec![]).unwrap().value, Value::I32(136));
    assert!(matches!(ev.call("pool_uaf", vec![]), Err(EvalError::UseAfterFree { slot: 0, expected_gen: 2, got_gen: 1 })));

    let sh_in = Value::SharedSlice(vec![Value::U32(0); 4]);
    let res = ev.call("atomic_accum", vec![sh_in, Value::U32(5)]).unwrap();
    // 10 + (0+1+2+3+4) = 20
    assert_eq!(res.value, Value::U32(20));
    assert_eq!(res.inout_outs[0].1, Value::SharedSlice(vec![Value::U32(20), Value::U32(0), Value::U32(0), Value::U32(0)]));
}

#[test]
fn test_rfc5322_like_byte_buffer_scanner_in_vuro() {
    let src = r#"
module test::rfc5322_scanner;
struct ScanSummary { header_count: u32, body_offset: u32 }

@export(napi)
fn scan_headers(buf: Buffer<u8>) -> ScanSummary effect(pure) pre(buf.len() > 0u32) {
    let mut headers = 0u32;
    let mut body_off = buf.len();
    let mut i = 0u32;
    let mut line_has_colon = false;
    let mut line_len = 0u32;
    lease(buf) {
        while i < buf.len() {
            let b = buf[i];
            if b == b':' {
                line_has_colon = true;
            }
            if b == b'\r' && i + 1u32 < buf.len() && buf[i + 1u32] == b'\n' {
                if line_len == 0u32 {
                    body_off = i + 2u32;
                    return ScanSummary { header_count: headers, body_offset: body_off };
                }
                if line_has_colon { headers += 1u32; }
                line_has_colon = false;
                line_len = 0u32;
                i += 2u32;
            } else {
                line_len += 1u32;
                i += 1u32;
            }
        }
    }
    return ScanSummary { header_count: headers, body_offset: body_off };
}
"#;
    let hir = compile_source(src).unwrap();
    let msg = b"From: alice@example.com\r\nSubject: Vuro v1.5\r\nX-Tag: ok\r\n\r\nHello!".to_vec();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let res = ev.call("scan_headers", vec![Value::Buffer(msg.clone())]).unwrap();
    if let Value::Struct { fields, .. } = res.value {
        assert_eq!(fields["header_count"], Value::U32(3));
        assert_eq!(fields["body_offset"], Value::U32(58));
        assert_eq!(&msg[58..], b"Hello!");
    } else { panic!("expected ScanSummary struct"); }
    // Precondition failure on empty buffer
    assert!(matches!(ev.call("scan_headers", vec![Value::Buffer(vec![])]), Err(EvalError::PreconditionFailed { .. })));
}

#[test]
fn test_ref_eval_checked_int_and_step_budget_preemption() {
    let src = r#"
module test::runtime_safety;
fn add_overflow(a: i32, b: i32) -> i32 effect(pure) { return a + b; }
fn infinite() -> i32 effect(pure) {
    let mut x = 0;
    while true { x += 1; }
    return x;
}
"#;
    let hir = compile_source(src).unwrap();
    let mut wrap_ev = RefEval::new(&hir, EvalConfig { step_budget: 10_000, int_mode: IntMode::Wrapping });
    assert_eq!(wrap_ev.call("add_overflow", vec![Value::I32(i32::MAX), Value::I32(1)]).unwrap().value, Value::I32(i32::MIN));

    let mut chk_ev = RefEval::new(&hir, EvalConfig { step_budget: 500, int_mode: IntMode::Checked });
    assert_eq!(chk_ev.call("add_overflow", vec![Value::I32(i32::MAX), Value::I32(1)]), Err(EvalError::IntOverflow));
    assert_eq!(chk_ev.call("infinite", vec![]), Err(EvalError::StepBudgetExceeded { limit: 500 }));
}

#[test]
fn test_adversarial_mono_depth_and_non_exhaustive_match() {
    let mono_blowup = r#"
module adv::mono;
struct Wrap<T> { inner: T }
fn blow<T>(x: T) -> i32 effect(pure) { return blow(Wrap<T> { inner: x }); }
fn entry() -> i32 effect(pure) { return blow(1); }
"#;
    expect_err_code(mono_blowup, "E_MONO_DEPTH");

    let non_exhaustive = r#"
module adv::match_err;
enum Token { Word(u32), Num(i64), Eof }
fn bad(t: Token) -> i32 effect(pure) {
    return match t {
        Token::Word(_) => 1,
        Token::Num(_) => 2,
    };
}
"#;
    let ds = expect_err_code(non_exhaustive, "E_NON_EXHAUSTIVE_MATCH");
    assert!(ds[0].message.contains("Token::Eof"));
    assert!(ds[0].fix_hint.is_some());
    let js = diagnostics_to_json(&ds);
    assert!(js.contains("\"code\":\"E_NON_EXHAUSTIVE_MATCH\"") && js.contains("\"fix_hint\":"));
}

#[test]
fn test_adversarial_anti_cartesian_law1_recursive_in_table() {
    let rec_adt = r#"
module adv::law1_adt;
enum Expr { Lit(i32), Add(Expr, Expr) }
fn bad(t: Table<Expr>) -> u32 effect(pure) { return t.len(); }
"#;
    let ds = expect_err_code(rec_adt, "E_RECURSIVE_IN_TABLE");
    assert!(ds[0].fix_hint.as_deref().unwrap_or("").contains("Pool"));

    let rec_struct = r#"
module adv::law1_struct;
struct Chain { val: i32, next: Chain }
fn bad(t: Table<Chain>) -> u32 effect(pure) { return t.len(); }
"#;
    expect_err_code(rec_struct, "E_RECURSIVE_IN_TABLE");

    let nested_rec_adt = r#"
module adv::law1_nested;
enum Tree { Leaf(i32), Branch(Tree, Tree) }
struct Holder { root: Tree }
fn bad(t: Table<Holder>) -> u32 effect(pure) { return t.len(); }
"#;
    expect_err_code(nested_rec_adt, "E_RECURSIVE_IN_TABLE");
}

#[test]
fn test_adversarial_escaping_closures_and_anti_cartesian_laws_2_3_4() {
    // Escaping closures
    expect_err_code("module adv::esc1; fn f() -> i32 effect(pure) { let c = |x: i32| x + 1; return 0; }", "E_ESCAPING_CLOSURE");
    expect_err_code("module adv::esc2; fn f() -> fn(i32) -> i32 effect(pure) { return |x: i32| x + 1; }", "E_ESCAPING_CLOSURE");

    // Law 2: lease x await (source-level reserved __v2_await + direct HIR AwaitSlot check)
    expect_err_code(
        "module adv::law2; fn bad(buf: Buffer<u8>) -> void effect(io) { lease(buf) { __v2_await(); } }",
        "E_LEASE_ACROSS_AWAIT",
    );
    expect_err_code(
        "module adv::lease_mut; fn bad(mut buf: Buffer<u8>) -> void effect(pure) { lease(buf) { buf.push(65u8); } }",
        "E_LEASE_CONFLICT",
    );

    // Law 3: @shader rejects effect(io), io call, await, and heap/Pool alloc
    expect_err_code("module adv::law3_io; @shader(workgroup = 64) fn k() -> void effect(io) {}", "E_SHADER_FORBIDDEN_EFFECT");
    expect_err_code(
        "module adv::law3_call; extern fn host_io() -> void effect(io); @shader fn k() -> void effect(pure) { host_io(); }",
        "E_SHADER_FORBIDDEN_EFFECT",
    );
    expect_err_code(
        "module adv::law3_pool; @shader fn k() -> void effect(pure) { let mut p = Pool::<i32>::new(); let _h = p.alloc(1); }",
        "E_SHADER_FORBIDDEN_EFFECT",
    );
    expect_err_code(
        "module adv::law3_await; @shader fn k() -> void effect(pure) { __v2_await(); }",
        "E_SHADER_FORBIDDEN_EFFECT",
    );

    // Law 4: SharedSlice<T> rejects non-atomic direct index write
    let ds = expect_err_code(
        "module adv::law4; fn bad(inout sh: SharedSlice<u32>) -> void effect(pure) { sh[0] = 9u32; }",
        "E_SHARED_NON_ATOMIC_WRITE",
    );
    assert!(ds[0].fix_hint.as_deref().unwrap_or("").contains("atomic_store"));

    // Effect purity & immutability enforcement
    expect_err_code(
        "module adv::eff; extern fn log_it(x: i32) -> void effect(io); fn p() -> void effect(pure) { log_it(1); }",
        "E_EFFECT_VIOLATION",
    );
    expect_err_code(
        "module adv::immut; fn bad() -> i32 effect(pure) { let x = 1; x = 2; return x; }",
        "E_MUTABILITY",
    );
}

#[test]
fn test_direct_hir_verifier_catches_injected_law2_and_law4_mutations() {
    let mut hir = compile_source("module test::hir_mut; fn f(inout sh: SharedSlice<u32>) -> void effect(pure) { sh.atomic_store(0, 1u32); }").unwrap();
    // Inject HirStmt::Lease containing HirStmt::AwaitSlot directly into HIR
    hir.functions[0].body.push(HirStmt::Lease {
        targets: vec!["sh".into()],
        body: vec![HirStmt::AwaitSlot { expr: None, span: Span::default() }],
        span: Span::default(),
    });
    // Inject non-atomic IndexSet on SharedSlice directly into HIR
    hir.functions[0].body.push(HirStmt::IndexSet {
        target: "sh".into(),
        target_ty: HirType::SharedSlice(Box::new(HirType::Prim(PrimType::U32))),
        index: HirExpr::new(HirExprKind::UIntLit(0), HirType::Prim(PrimType::U32), Span::default()),
        value: HirExpr::new(HirExprKind::UIntLit(9), HirType::Prim(PrimType::U32), Span::default()),
        span: Span::default(),
    });
    let errs = verify_hir_module(&hir).unwrap_err();
    assert!(errs.iter().any(|d| d.code == "E_LEASE_ACROSS_AWAIT"));
    assert!(errs.iter().any(|d| d.code == "E_SHARED_NON_ATOMIC_WRITE"));
}

#[test]
fn test_generic_enum_same_type_recursion_and_buffer_collection_loop() {
    let src = r#"
module test::gen_enum_buf;
enum Opt<T> { Some(T), None }

fn sum_down<T>(n: T) -> T effect(pure) {
    if n <= 0 { return 0; }
    return n + sum_down(n - 1);
}

fn unwrap_or(o: Opt<i32>, fallback: i32) -> i32 effect(pure) {
    return match o {
        Opt::Some(v) => v,
        Opt::None => fallback,
    };
}

fn run_buf_and_opt() -> u64 effect(pure) {
    let mut b = Buffer::<u8>::with_capacity(4);
    b.push(10u8);
    b.push(25u8);
    b.push(5u8);
    let mut iter_sum = 0u64;
    for byte in b { iter_sum += u64(byte); }
    let rsum = reduce_sum(b);
    let rmax = u64(reduce_max(b));
    let o1 = unwrap_or(Opt::<i32>::Some(sum_down(5)), 0);
    let o2 = unwrap_or(Opt::<i32>::None, 7);
    return iter_sum + rsum + rmax + u64(o1 + o2);
}
"#;
    // iter_sum=40, rsum=40, rmax=25, sum_down(5)=15, o2=7 -> 40+40+25+22 = 127
    let res = compile_and_eval(src, "run_buf_and_opt", vec![]).unwrap();
    assert_eq!(res.value, Value::U64(127));
}

#[test]
fn test_soa_substruct_projection_row_set_and_divzero_oob_traps() {
    let src = r#"
module test::subproj_traps;
struct Vec2 { x: f32, y: f32 }
struct Body { p: Vec2, w: f32 }

fn test_proj() -> f32 effect(pure) {
    let mut bs = Table::<Body>::with_capacity(2);
    bs.push(Body { p: Vec2 { x: 1.0, y: 2.0 }, w: 3.0 });
    bs[0] = Body { p: Vec2 { x: 4.0, y: 5.0 }, w: 6.0 };
    let v: Vec2 = bs[0].p;
    return v.x + v.y + bs.w[0];
}
fn div_it(a: i32, b: i32) -> i32 effect(pure) { return a / b; }
fn oob_it(s: Slice<i32>, idx: u32) -> i32 effect(pure) { return s[idx]; }
"#;
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    assert_eq!(ev.call("test_proj", vec![]).unwrap().value, Value::F32(15.0));
    assert_eq!(ev.call("div_it", vec![Value::I32(10), Value::I32(0)]), Err(EvalError::DivisionByZero));
    assert!(matches!(ev.call("oob_it", vec![Value::Slice(vec![Value::I32(1)]), Value::U32(5)]), Err(EvalError::IndexOutOfBounds { index: 5, len: 1 })));
}

