// SPDX-License-Identifier: Apache-2.0
//! Comprehensive unit, Hero 5 4-bug-class, `@verify(static_only)`, and `<15 ms` latency
//! regression tests for `linear_contract_checker` (PLT-028).

use linear_contract_checker::*;
use vuro_v15_unified::{compile_source, HirExpr, HirExprKind, HirStmt, HirType, PrimType, Span};

#[test]
fn test_interval_and_dbm_domain_operations() {
    let mut vt = VarTable::new();
    let len = vt.intern_len("s");
    let n = vt.intern("n");
    let i = vt.intern("i");
    let j = vt.intern("j");

    let mut st = LinState::top(8);
    st.add_ge_const(len, 1);
    st.add_eq_offset(n, len, 0); // n == len(s)
    st.add_ge_const(i, 0);
    st.add_diff(i, n, -1); // i <= n - 1
    st.add_neq(i, n, -1); // i != n - 1 -> tightens to i <= n - 2!
    st.add_eq_offset(j, i, 1); // j == i + 1

    assert!(!st.bottom);
    assert_eq!(st.upper_diff(i, len), Some(-2));
    assert_eq!(st.upper_diff(j, len), Some(-1));
    assert_eq!(st.interval(j).lo, Some(1));

    // Relational shift: j := j + 1 => j - len <= 0
    st.shift(j, 1);
    assert_eq!(st.upper_diff(j, len), Some(0));

    // Opposite-sign join preserves `d != 0`
    let d = vt.intern("d");
    let mut b1 = LinState::top(8);
    b1.add_ge_const(d, 2);
    let mut b2 = LinState::top(8);
    b2.add_le_const(d, -3);
    let joined = b1.join(&b2);
    assert!(joined.proves_neq_zero(d));

    // Negative cycle triggers bottom
    let mut unsat = LinState::top(4);
    unsat.add_diff(i, n, -1); // i < n
    unsat.add_diff(n, i, 0); // n <= i -> contradiction
    assert!(unsat.bottom);

    // Widening stabilizes monotonically growing upper bound while preserving lower bound
    let mut w0 = LinState::top(4);
    w0.add_eq_const(i, 0);
    let mut w1 = LinState::top(4);
    w1.add_ge_const(i, 0);
    w1.add_le_const(i, 2);
    let widened = w0.widen(&w1);
    assert_eq!(widened.interval(i), Interval::NON_NEG);

    // Spilled > MAX_DBM_VARS fallback stays sound and fast
    let mut big_vt = VarTable::new();
    let mut big_st = LinState::top(8);
    let mut ids = Vec::new();
    for k in 0..80 {
        let id = big_vt.intern(&format!("v_{}", k));
        big_st.add_ge_const(id, 0);
        big_st.add_le_const(id, 100);
        ids.push(id);
    }
    big_st.add_diff(ids[75], ids[76], -1);
    assert_eq!(big_st.interval(ids[75]), Interval::range(0, 100));
    assert_eq!(big_st.upper_diff(ids[75], ids[76]), Some(-1));
}

#[test]
fn test_hero5_bug1_bounds_off_by_one_and_fixed_proofs() {
    let buggy = r#"
module hero5::bug1;
fn bad_neighbor(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..len {
        acc += s[i + 1];
    }
    return acc;
}
"#;
    let rep = check_source(buggy).expect("buggy source should lower");
    assert!(!rep.is_ok());
    assert!(rep.has_code("E_BOUNDS_PROVEN_OOB"));
    let d = rep.diagnostics.iter().find(|d| d.code == "E_BOUNDS_PROVEN_OOB").unwrap();
    assert_eq!(d.fn_name, "bad_neighbor");
    assert_eq!(
        d.fix_hint,
        "Change loop upper bound to 0..(len - 1) or guard with if i + 1 < s.len()"
    );
    assert!(d.provenance.contains("counterexample"));

    // Inclusive off-by-one `0..=len` and negative underflow `s[i - 1]` and unguarded `while`
    let extra_oob = r#"
module hero5::bug1_variants;
fn bad_inclusive(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..=len { acc += s[i]; }
    return acc;
}
fn bad_underflow(s: Slice<i32>) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..s.len() { acc += s[i - 1u32]; }
    return acc;
}
fn bad_while(buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    let mut i = 0u32;
    let mut last = 0u8;
    while i < buf.len() {
        last = buf[i + 1u32];
        i += 1u32;
    }
    return last;
}
"#;
    let rep_var = check_source(extra_oob).expect("variants lower");
    assert_eq!(
        rep_var.diagnostics.iter().filter(|d| d.code == "E_BOUNDS_PROVEN_OOB").count(),
        3,
        "expected 3 E_BOUNDS_PROVEN_OOB diagnostics, got: {:?}",
        rep_var.diagnostics
    );

    // Fixed versions: tightened range, `if` guard, and early-return guard all prove StaticProven
    let fixed = r#"
module hero5::fix1;
fn fixed_range(s: Slice<i32>) -> i32 effect(pure) pre(s.len() >= 1u32) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..(len - 1u32) {
        acc += s[i + 1u32];
    }
    return acc;
}
fn fixed_if_guard(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..len {
        if i + 1u32 < s.len() {
            acc += s[i + 1u32];
        }
    }
    return acc;
}
fn fixed_early_return(s: Slice<i32>) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..s.len() {
        if i + 1u32 == s.len() {
            return acc;
        }
        acc += s[i + 1u32];
    }
    return acc;
}
"#;
    let ok_rep = check_source(fixed).expect("fixed lowers");
    assert!(ok_rep.is_ok(), "unexpected errors: {:?}", ok_rep.diagnostics);
    let bounds_sites: Vec<&CheckSite> = ok_rep.sites.iter().filter(|s| s.kind == CheckKind::Bounds).collect();
    assert_eq!(bounds_sites.len(), 3);
    assert!(bounds_sites.iter().all(|s| s.status == CheckStatus::StaticProven && s.can_elide_runtime_check));
}

#[test]
fn test_hero5_bug2_lease_mutation_detach_and_clean_lease() {
    let bad_push = r#"
module hero5::bug2_push;
fn bad_buf_push(mut buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    lease(buf) {
        buf.push(65u8);
        return buf[0];
    }
}
"#;
    let r_push = check_source(bad_push).expect("bad_push lowers via contract preservation");
    assert!(!r_push.is_ok());
    assert!(r_push.has_code("E_LEASE_MUTATION_OR_DETACH"));
    let dp = r_push.diagnostics.iter().find(|d| d.code == "E_LEASE_MUTATION_OR_DETACH").unwrap();
    assert!(dp.fix_hint.contains("lease(buf)"));

    let bad_pool_and_nested_and_detach = r#"
module hero5::bug2_more;
extern "c" fn detach_buf(b: Buffer<u8>) -> void effect(pure);
fn grow_buf(inout b: Buffer<u8>) -> void effect(pure) { b.push(1u8); }

fn bad_pool_free(mut p: Pool<i32>, h: Handle<i32>) -> void effect(pure) {
    lease(p) {
        p.free(h);
    }
}
fn bad_nested_lease(buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    lease(buf) {
        lease(buf) {
            return buf[0];
        }
    }
}
fn bad_detach_call(mut buf: Buffer<u8>) -> void effect(pure) {
    lease(buf) {
        detach_buf(buf);
        grow_buf(buf);
    }
}
"#;
    let r_more = check_source(bad_pool_and_nested_and_detach).expect("lease variants lower");
    assert!(!r_more.is_ok());
    let lease_errs: Vec<&CheckDiagnostic> = r_more
        .diagnostics
        .iter()
        .filter(|d| d.code == "E_LEASE_MUTATION_OR_DETACH")
        .collect();
    assert_eq!(lease_errs.len(), 4, "expected 4 lease errors, got: {:?}", lease_errs);

    // Clean RFC 5322 scanner inside `lease(buf)` proves BOTH LeaseNonAliasing AND Bounds!
    let rfc_scanner = r#"
module hero5::rfc5322_clean;
struct ScanSummary { header_count: u32, body_offset: u32 }
fn scan_headers(buf: Buffer<u8>) -> ScanSummary effect(pure) pre(buf.len() > 0u32) {
    let mut headers = 0u32;
    let mut body_off = buf.len();
    let mut i = 0u32;
    let mut line_has_colon = false;
    let mut line_len = 0u32;
    lease(buf) {
        while i < buf.len() {
            let b = buf[i];
            if b == b':' { line_has_colon = true; }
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
    let r_scan = check_source(rfc_scanner).expect("rfc scanner lowers");
    assert!(r_scan.is_ok(), "unexpected errors: {:?}", r_scan.diagnostics);
    assert_eq!(r_scan.summary.checked_at_runtime, 0, "all sites in RFC scanner should be StaticProven: {:?}", r_scan.sites);
    assert!(r_scan.sites.iter().any(|s| s.kind == CheckKind::LeaseNonAliasing && s.status == CheckStatus::StaticProven));
    assert_eq!(r_scan.sites.iter().filter(|s| s.kind == CheckKind::Bounds && s.status == CheckStatus::StaticProven).count(), 2);
}

#[test]
fn test_hero5_bug3_shared_slice_atomic_only_writes() {
    let bad_shared = r#"
module hero5::bug3;
fn bad_race(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() >= 4u32) {
    sh[0] = 99u32;
    sh[1] += 1u32;
}
"#;
    let r_bad = check_source(bad_shared).expect("bad_shared lowers via contract preservation");
    assert!(!r_bad.is_ok());
    let shared_errs: Vec<&CheckDiagnostic> = r_bad
        .diagnostics
        .iter()
        .filter(|d| d.code == "E_SHARED_NON_ATOMIC_WRITE")
        .collect();
    assert_eq!(shared_errs.len(), 2);
    assert!(shared_errs[0].fix_hint.contains("atomic_store"));
    assert!(shared_errs[0].fix_hint.contains("atomic_add"));

    let good_shared = r#"
module hero5::fix3;
@shader(workgroup = 64)
fn atomic_hist(inout sh: SharedSlice<u32>) -> u32 effect(pure) pre(sh.len() >= 4u32) {
    sh.atomic_store(0u32, 10u32);
    for i in 0..sh.len() {
        let _prev = sh.atomic_add(i, 1u32);
    }
    return sh.atomic_load(0u32);
}
"#;
    let r_ok = check_source(good_shared).expect("good_shared lowers");
    assert!(r_ok.is_ok(), "unexpected errors: {:?}", r_ok.diagnostics);
    assert_eq!(
        r_ok.sites.iter().filter(|s| s.kind == CheckKind::SharedSliceAtomic && s.status == CheckStatus::StaticProven).count(),
        3
    );
    assert_eq!(r_ok.summary.checked_at_runtime, 0);

    // Direct `check_module(&hir)` catches injected non-atomic SharedSlice IndexSet natively
    let mut hir = compile_source("module direct::sh; fn f(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() > 0u32) { sh.atomic_store(0u32, 1u32); }").unwrap();
    hir.functions[0].body.push(HirStmt::IndexSet {
        target: "sh".into(),
        target_ty: HirType::SharedSlice(Box::new(HirType::Prim(PrimType::U32))),
        index: HirExpr::new(HirExprKind::UIntLit(0), HirType::Prim(PrimType::U32), Span::new(0, 1, 1, 1)),
        value: HirExpr::new(HirExprKind::UIntLit(7), HirType::Prim(PrimType::U32), Span::new(0, 1, 1, 1)),
        span: Span::new(0, 1, 9, 5),
    });
    let r_direct = check_module(&hir);
    assert!(r_direct.has_code("E_SHARED_NON_ATOMIC_WRITE"));
}

#[test]
fn test_hero5_bug4_transitive_3hop_pure_enforcement() {
    let impure_3hop = r#"
module hero5::bug4;
extern "c" fn host_emit(code: i32) -> void effect(io);
fn hop2(x: i32) -> void effect(pure) { host_emit(x); }
fn hop1(x: i32) -> void effect(pure) { hop2(x + 1); }
fn pure_entry(x: i32) -> void effect(pure) { hop1(x); }
"#;
    let rep = check_source(impure_3hop).expect("3-hop lowers via contract preservation");
    assert!(!rep.is_ok());
    let entry_diag = rep
        .diagnostics
        .iter()
        .find(|d| d.code == "E_TRANSITIVE_IMPURE_CALL" && d.fn_name == "pure_entry")
        .expect("expected E_TRANSITIVE_IMPURE_CALL on pure_entry");
    assert!(
        entry_diag.provenance.contains("pure_entry -> hop1 -> hop2 -> host_emit"),
        "expected full 3-hop chain in provenance, got: {}",
        entry_diag.provenance
    );
    assert!(entry_diag.provenance.contains("3 hop(s)"));
    assert!(entry_diag.fix_hint.contains("effect(io)"));

    // Also test pure -> io helper -> io helper -> extern io chain
    let impure_via_io = r#"
module hero5::bug4_io_chain;
extern "c" fn host_emit(code: i32) -> void effect(io);
fn hop2(x: i32) -> void effect(io) { host_emit(x); }
fn hop1(x: i32) -> void effect(io) { hop2(x); }
fn pure_entry(x: i32) -> void effect(pure) { hop1(x); }
"#;
    let rep2 = check_source(impure_via_io).expect("io chain lowers");
    let d2 = rep2
        .diagnostics
        .iter()
        .find(|d| d.code == "E_TRANSITIVE_IMPURE_CALL" && d.fn_name == "pure_entry")
        .expect("expected E_TRANSITIVE_IMPURE_CALL");
    assert!(d2.provenance.contains("pure_entry -> hop1 -> hop2 -> host_emit"));

    // Clean pure 3-hop chain passes
    let pure_3hop = r#"
module hero5::fix4;
fn hop2(x: i32) -> i32 effect(pure) { return x * 2; }
fn hop1(x: i32) -> i32 effect(pure) { return hop2(x + 1); }
fn pure_entry(x: i32) -> i32 effect(pure) { return hop1(x); }
"#;
    let ok = check_source(pure_3hop).expect("pure chain lowers");
    assert!(ok.is_ok());
    assert_eq!(
        ok.sites.iter().filter(|s| s.kind == CheckKind::EffectPurity && s.status == CheckStatus::StaticProven).count(),
        3
    );
}

#[test]
fn test_divisors_nonlinear_and_verify_static_only() {
    let div_and_nonlin = r#"
module test::div_nonlin;
fn proven_div(a: i32, d: i32) -> i32 effect(pure) pre(d != 0) {
    return a / d;
}
fn guarded_div(a: i32, d: i32) -> i32 effect(pure) {
    if d == 0 { return 0; }
    return a / d;
}
fn branch_sign_div(a: i32, flag: bool) -> i32 effect(pure) {
    let mut d = 1;
    if flag { d = 4; } else { d = -2; }
    return a / d;
}
fn float_div_ignored(a: f32, b: f32) -> f32 effect(pure) {
    return a / b;
}
fn runtime_div(a: i32, d: i32) -> i32 effect(pure) {
    return a / d;
}
fn bad_div_zero(a: i32) -> i32 effect(pure) {
    let mut acc = 0;
    for d in 0..5 { acc += a / d; }
    return acc;
}
fn nonlin_default(s: Slice<i32>, n: u32) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..n { acc += s[i * i]; }
    return acc;
}
"#;
    let rep = check_source(div_and_nonlin).expect("div_nonlin lowers");
    assert!(rep.has_code("E_DIV_BY_ZERO_POSSIBLE"));
    assert_eq!(rep.diagnostics.len(), 1);
    assert_eq!(rep.diagnostics[0].fn_name, "bad_div_zero");

    for fname in ["proven_div", "guarded_div", "branch_sign_div"] {
        let sites = rep.sites_for_fn(fname);
        assert!(
            sites.iter().any(|s| s.kind == CheckKind::Divisor && s.status == CheckStatus::StaticProven),
            "expected StaticProven divisor in {}, got {:?}",
            fname,
            sites
        );
    }
    assert!(rep.sites_for_fn("float_div_ignored").iter().all(|s| s.kind != CheckKind::Divisor));
    assert!(rep.sites_for_fn("runtime_div").iter().any(|s| s.kind == CheckKind::Divisor && s.status == CheckStatus::CheckedAtRuntime));
    assert!(rep.sites_for_fn("nonlin_default").iter().any(|s| s.kind == CheckKind::Bounds && s.status == CheckStatus::CheckedAtRuntime && !s.can_elide_runtime_check));

    // `@verify(static_only)` rejects non-linear `i * i`, but accepts guarded non-linear!
    let static_only_bad = r#"
module test::static_only_bad;
@verify(static_only)
fn strict_nonlin(s: Slice<i32>, n: u32) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..n { acc += s[i * i]; }
    return acc;
}
"#;
    let r_so_bad = check_source(static_only_bad).expect("static_only_bad lowers");
    assert!(!r_so_bad.is_ok());
    assert!(r_so_bad.has_code("E_STATIC_ONLY_UNPROVEN"));

    let static_only_ok = r#"
module test::static_only_ok;
@verify(static_only)
fn strict_guarded(s: Slice<i32>, n: u32) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..n {
        let idx = i * i;
        if idx < s.len() {
            acc += s[idx];
        }
    }
    return acc;
}
"#;
    let r_so_ok = check_source(static_only_ok).expect("static_only_ok lowers");
    assert!(r_so_ok.is_ok(), "unexpected errors: {:?}", r_so_ok.diagnostics);
    assert!(r_so_ok.sites.iter().any(|s| s.kind == CheckKind::Bounds && s.status == CheckStatus::StaticProven));
}

#[test]
fn test_auto_soa_table_push_bounds_and_combined_all_four_bugs_json() {
    let soa_src = r#"
module test::soa_bounds;
struct Vec2 { x: f32, y: f32 }
struct Particle { pos: Vec2, mass: f32 }

fn step_ok(inout ps: Table<Particle>, dt: f32) -> f32 effect(pure) {
    for i in 0..ps.len() {
        ps[i].pos.x += ps.mass[i] * dt;
    }
    return reduce_sum(ps.pos.x);
}

fn push_then_oob() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec2 { x: 1.0, y: 2.0 }, mass: 3.0 });
    let ok0 = ps[0].pos.x;
    let bad1 = ps[1].pos.x;
    return ok0 + bad1;
}
"#;
    let rep_soa = check_source(soa_src).expect("soa lowers");
    assert!(rep_soa.sites_for_fn("step_ok").iter().filter(|s| s.kind == CheckKind::Bounds).all(|s| s.status == CheckStatus::StaticProven));
    assert_eq!(rep_soa.diagnostics.len(), 1);
    assert_eq!(rep_soa.diagnostics[0].code, "E_BOUNDS_PROVEN_OOB");
    assert_eq!(rep_soa.diagnostics[0].fn_name, "push_then_oob");

    // All 4 Hero 5 bug classes in a SINGLE module report all 4 codes in structured JSON!
    let all_four = r#"
module hero5::all_four;
extern "c" fn host_io(x: i32) -> void effect(io);
fn mid_io(x: i32) -> void effect(pure) { host_io(x); }
fn pure_caller(x: i32) -> void effect(pure) { mid_io(x); }
fn oob_fn(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut a = 0;
    for i in 0..len { a += s[i + 1]; }
    return a;
}
fn lease_fn(mut buf: Buffer<u8>) -> void effect(pure) {
    lease(buf) { buf.push(1u8); }
}
fn shared_fn(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() > 0u32) {
    sh[0] = 5u32;
}
"#;
    let rep4 = check_source(all_four).expect("all_four lowers");
    assert!(rep4.has_code("E_BOUNDS_PROVEN_OOB"));
    assert!(rep4.has_code("E_LEASE_MUTATION_OR_DETACH"));
    assert!(rep4.has_code("E_SHARED_NON_ATOMIC_WRITE"));
    assert!(rep4.has_code("E_TRANSITIVE_IMPURE_CALL"));

    let js = rep4.to_json();
    for key in [
        "\"status\":\"error\"",
        "\"elapsed_us\":",
        "\"code\":",
        "\"severity\":\"error\"",
        "\"fn_name\":",
        "\"line\":",
        "\"col\":",
        "\"message\":",
        "\"fix_hint\":",
        "\"provenance\":",
        "\"sites\":[",
        "\"summary\":{",
    ] {
        assert!(js.contains(key), "JSON missing key `{}`: {}", key, js);
    }
}

#[test]
fn test_50_function_1000_line_module_under_15ms_latency() {
    let mut src = String::from(
        "module bench::fifty_fns;\n\
         struct Vec3 { x: f32, y: f32, z: f32 }\n\
         struct Body { pos: Vec3, vel: Vec3, mass: f32 }\n\
         fn helper_scale(v: i32, d: i32) -> i32 effect(pure) pre(d != 0) { return (v * 3) / d; }\n",
    );
    for k in 0..50 {
        src.push_str(&format!(
            "fn kernel_{k}(a: Slice<i32>, inout b: Slice<i32>, buf: Buffer<u8>, inout ps: Table<Body>, d: i32) -> i32 \
             effect(pure) pre(a.len() == b.len()) pre(a.len() >= 2u32) pre(buf.len() >= 2u32) pre(d != 0) {{\n\
             \tlet len = a.len();\n\
             \tlet mut acc = 0;\n\
             \tfor i in 0..(len - 1u32) {{\n\
             \t\tlet pair = a[i] + a[i + 1u32];\n\
             \t\tlet q = helper_scale(pair, d) + pair / d;\n\
             \t\tb[i] = q;\n\
             \t\tacc += q;\n\
             \t}}\n\
             \tlease(buf) {{\n\
             \t\tlet mut j = 0u32;\n\
             \t\twhile j < buf.len() {{\n\
             \t\t\tlet byte = buf[j];\n\
             \t\t\tif j + 1u32 < buf.len() {{\n\
             \t\t\t\tacc += i32(buf[j + 1u32]) + i32(byte);\n\
             \t\t\t}}\n\
             \t\t\tj += 1u32;\n\
             \t\t}}\n\
             \t}}\n\
             \tfor r in 0..ps.len() {{\n\
             \t\tps[r].pos.x += ps[r].vel.x;\n\
             \t\tps.pos.y[r] = ps.pos.y[r] + ps.vel.y[r];\n\
             \t}}\n\
             \treturn acc;\n\
             }}\n",
            k = k
        ));
    }
    let line_count = src.lines().count();
    assert!(line_count >= 1000, "expected >=1000 lines synthetic module, got {}", line_count);

    let hir = compile_source(&src).expect("50-fn synthetic module compiles");
    let report = check_module(&hir);
    assert!(report.is_ok(), "unexpected errors: {:?}", report.diagnostics);
    assert_eq!(report.summary.functions_checked, 51);
    assert_eq!(report.summary.checked_at_runtime, 0, "expected 0 runtime fallbacks on fully linear 50-fn module");
    assert!(report.summary.static_proven >= 500, "expected >=500 static_proven sites, got {}", report.summary.static_proven);
    assert!(
        report.elapsed_ms() < 15.0,
        "latency budget violated: {:.3} ms >= 15.0 ms ({} lines, {} sites)",
        report.elapsed_ms(),
        line_count,
        report.summary.total_sites
    );
    eprintln!(
        "[LATENCY] {} lines, {} fns, {} static_proven sites checked in {} us ({:.3} ms < 15 ms)",
        line_count,
        report.summary.functions_checked,
        report.summary.static_proven,
        report.elapsed_us,
        report.elapsed_ms()
    );
}

#[test]
fn test_negative_frontend_errors_propagate_as_err() {
    let parse_err = check_source("module bad::syntax; fn (").unwrap_err();
    assert!(parse_err.iter().any(|d| d.code == "E_PARSE"));

    let type_err = check_source("module bad::ty; fn f() -> i32 effect(pure) { let x: i32 = true; return x; }").unwrap_err();
    assert!(type_err.iter().any(|d| d.code == "E_TYPE"));

    let law1_err = check_source("module bad::law1; enum E { A, B(E) } fn f(t: Table<E>) -> u32 effect(pure) { return t.len(); }").unwrap_err();
    assert!(law1_err.iter().any(|d| d.code == "E_RECURSIVE_IN_TABLE"));
}

#[test]
fn test_lease_table_pool_duplicate_await_and_indirect_mutation() {
    let src = r#"
module test::lease_edge;
struct Row { v: i32 }
fn read_only(b: Buffer<u8>) -> u32 effect(pure) { return b.len(); }
fn do_push(inout b: Buffer<u8>) -> void effect(pure) { b.push(1u8); }
fn wrap_push(inout b: Buffer<u8>) -> void effect(pure) { do_push(b); }

fn ok_readonly_lease(buf: Buffer<u8>) -> u32 effect(pure) {
    lease(buf) { return read_only(buf); }
}
fn bad_table_push(mut t: Table<Row>) -> void effect(pure) {
    lease(t) { t.push(Row { v: 1 }); }
}
fn bad_pool_alloc(mut p: Pool<i32>) -> void effect(pure) {
    lease(p) { let _h = p.alloc(7); }
}
fn bad_dup_lease(buf: Buffer<u8>) -> u32 effect(pure) {
    lease(buf, buf) { return buf.len(); }
}
fn bad_indirect_mut(mut buf: Buffer<u8>) -> void effect(pure) {
    lease(buf) { wrap_push(buf); }
}
fn bad_lease_await(buf: Buffer<u8>) -> void effect(io) {
    lease(buf) { __v2_await(); }
}
"#;
    let rep = check_source(src).expect("lease_edge lowers");
    assert!(rep.sites_for_fn("ok_readonly_lease").iter().any(|s| s.kind == CheckKind::LeaseNonAliasing && s.status == CheckStatus::StaticProven));
    for fname in ["bad_table_push", "bad_pool_alloc", "bad_dup_lease", "bad_indirect_mut"] {
        assert!(
            rep.diagnostics.iter().any(|d| d.fn_name == fname && d.code == "E_LEASE_MUTATION_OR_DETACH"),
            "expected E_LEASE_MUTATION_OR_DETACH in {}, got {:?}",
            fname,
            rep.diagnostics
        );
    }
    assert!(rep.diagnostics.iter().any(|d| d.fn_name == "bad_lease_await" && d.code == "E_LEASE_ACROSS_AWAIT"));
}

#[test]
fn test_divisor_edge_cases_and_hoisted_off_by_one() {
    let src = r#"
module test::div_hoist;
fn mod_proven(a: i32, d: i32) -> i32 effect(pure) pre(d != 0) { return a % d; }
fn diff_div_proven(a: i32, x: i32, y: i32) -> i32 effect(pure) {
    if x != y { return a / (x - y); }
    return 0;
}
fn attained_shifted_zero(a: i32) -> i32 effect(pure) {
    let mut s = 0;
    for d in 1..10 { s += a / (d - 1); }
    return s;
}
@verify(static_only)
fn strict_div_bad(a: i32, d: i32) -> i32 effect(pure) { return a / d; }
@verify(static_only)
fn strict_div_ok(a: i32, d: i32) -> i32 effect(pure) pre(d != 0) { return a / d; }

fn hoisted_oob(s: Slice<i32>) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..s.len() {
        let j = i + 1u32;
        acc += s[j];
    }
    return acc;
}
fn shifted_oob(s: Slice<i32>) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..s.len() {
        let mut k = i;
        k += 1u32;
        acc += s[k];
    }
    return acc;
}
fn const_ok_and_oob() -> i32 effect(pure) {
    let s = Slice::<i32>::new(4u32);
    return s[3] + s[4];
}
fn dead_empty_loop(s: Slice<i32>) -> i32 effect(pure) pre(s.len() == 0u32) {
    let mut a = 0;
    for i in 0..s.len() { a += s[i + 1u32]; }
    return a;
}
"#;
    let rep = check_source(src).expect("div_hoist lowers");
    for ok_fn in ["mod_proven", "diff_div_proven", "strict_div_ok"] {
        assert!(
            rep.sites_for_fn(ok_fn).iter().any(|s| s.kind == CheckKind::Divisor && s.status == CheckStatus::StaticProven),
            "expected StaticProven divisor in {}",
            ok_fn
        );
    }
    assert!(rep.diagnostics.iter().any(|d| d.fn_name == "attained_shifted_zero" && d.code == "E_DIV_BY_ZERO_POSSIBLE"));
    assert!(rep.diagnostics.iter().any(|d| d.fn_name == "strict_div_bad" && d.code == "E_STATIC_ONLY_UNPROVEN"));
    for oob_fn in ["hoisted_oob", "shifted_oob", "const_ok_and_oob"] {
        assert!(
            rep.diagnostics.iter().any(|d| d.fn_name == oob_fn && d.code == "E_BOUNDS_PROVEN_OOB"),
            "expected E_BOUNDS_PROVEN_OOB in {}",
            oob_fn
        );
    }
    assert!(rep.sites_for_fn("const_ok_and_oob").iter().any(|s| s.status == CheckStatus::StaticProven));
    assert!(rep.diagnostics.iter().all(|d| d.fn_name != "dead_empty_loop"));
}
