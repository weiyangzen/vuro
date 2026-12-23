// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! V2-PLT-02 Integration & Adversarial Test Suite:
//! - 40 positive generic, trait-bounded, associated-type, blanket-impl, and polymorphic SoA Table<T>
//!   programs compiled to real Wasm32 (executed live in Node WebAssembly) & real ISO C11 (compiled
//!   with host `cc` and executed live), asserting 3-way bit-exact parity (`RefEval == Wasm == C11`),
//!   16B SoA alignment, 0 vtables, and 0 heap boxing.
//! - 20 negative adversarial tests verifying static rejection of infinite polymorphic recursion
//!   (`E_MONO_DEPTH`), missing/unsatisfied trait bounds, orphan impls, overlapping impls, missing
//!   associated types, Law 1 recursive generic ADTs in `Table<T>`, etc.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use vuro_v15_codegen::{c_fn_name, compile_c11_executable, C11BuildProfile, WasmEmitOptions};
use vuro_v15_unified::{EvalConfig, RefEval, Value};
use vuro_v20_generics::{
    compile_v2_generics, compile_v2_generics_to_c11, compile_v2_generics_to_wasm, MAX_MONO_DEPTH,
    VURO_RT_V1_SOA_ALIGN,
};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("vuro_v2_plt02_{}_{}_{}", std::process::id(), n, tag));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn node_bin() -> String {
    let nvm = format!("{}/.nvm/versions/node/v22.14.0/bin/node", std::env::var("HOME").unwrap_or_default());
    if Path::new(&nvm).is_file() { nvm } else { "node".into() }
}

fn eval_wasm_and_c11_i32(tag: &str, src: &str, entry: &str, expected: i32) {
    let dir = scratch_dir(tag);
    let w = compile_v2_generics_to_wasm(src, &WasmEmitOptions::default())
        .unwrap_or_else(|e| panic!("[{}] wasm compile failed: {}", tag, e));
    let c = compile_v2_generics_to_c11(src)
        .unwrap_or_else(|e| panic!("[{}] c11 compile failed: {}", tag, e));
    assert!(w.mono.zero_vtable_calls && w.mono.zero_heap_boxing);

    let mut ev = RefEval::new(&w.mono.hir, EvalConfig::default());
    let Value::I32(rv) = ev.call(entry, vec![]).expect("RefEval").value else {
        panic!("[{}] expected i32 from RefEval", tag);
    };
    assert_eq!(rv, expected, "[{}] RefEval mismatch", tag);

    let wasm_path = dir.join("mod.wasm");
    fs::write(&wasm_path, &w.wasm_out.wasm.bytes).unwrap();
    let js = format!(
        "const fs=require('fs');const b=fs.readFileSync(process.argv[1]);\
         WebAssembly.instantiate(b,{{}}).then(({{instance}})=>{{console.log(instance.exports['{}']());}});",
        entry
    );
    let out = Command::new(node_bin()).args(["-e", &js, wasm_path.to_str().unwrap()]).output().expect("node");
    assert!(out.status.success(), "[{}] node failed: {}", tag, String::from_utf8_lossy(&out.stderr));
    let wv: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("parse wasm i32");
    assert_eq!(wv, expected, "[{}] Wasm32 parity mismatch", tag);

    let c_bin = dir.join("run_c11");
    let full_c = format!(
        "#include <stdio.h>\n{}\nint main(void) {{ printf(\"%d\\n\", (int){}()); return 0; }}\n",
        c.c11_out.c11.source, c_fn_name(entry)
    );
    compile_c11_executable(&full_c, &c_bin, C11BuildProfile::ReleaseO3).expect("cc compile");
    let cout = Command::new(&c_bin).output().expect("run c11");
    assert!(cout.status.success(), "[{}] C11 failed: {}", tag, String::from_utf8_lossy(&cout.stderr));
    let cv: i32 = String::from_utf8_lossy(&cout.stdout).trim().parse().expect("parse c11 i32");
    assert_eq!(cv, expected, "[{}] C11 parity mismatch", tag);
    let _ = fs::remove_dir_all(&dir);
}

fn eval_wasm_and_c11_f32_bits(tag: &str, src: &str, entry: &str, expected: f32) {
    let dir = scratch_dir(tag);
    let w = compile_v2_generics_to_wasm(src, &WasmEmitOptions::default())
        .unwrap_or_else(|e| panic!("[{}] wasm compile failed: {}", tag, e));
    let c = compile_v2_generics_to_c11(src)
        .unwrap_or_else(|e| panic!("[{}] c11 compile failed: {}", tag, e));
    assert!(w.mono.zero_vtable_calls && w.mono.zero_heap_boxing);

    let mut ev = RefEval::new(&w.mono.hir, EvalConfig::default());
    let Value::F32(rv) = ev.call(entry, vec![]).expect("RefEval").value else {
        panic!("[{}] expected f32 from RefEval", tag);
    };
    assert_eq!(rv.to_bits(), expected.to_bits(), "[{}] RefEval f32 mismatch: got {}", tag, rv);

    let wasm_path = dir.join("mod.wasm");
    fs::write(&wasm_path, &w.wasm_out.wasm.bytes).unwrap();
    let js = format!(
        "const fs=require('fs');const b=fs.readFileSync(process.argv[1]);\
         WebAssembly.instantiate(b,{{}}).then(({{instance}})=>{{const dv=new DataView(new ArrayBuffer(4));\
         dv.setFloat32(0, instance.exports['{}'](), true); console.log(dv.getUint32(0, true));}});",
        entry
    );
    let out = Command::new(node_bin()).args(["-e", &js, wasm_path.to_str().unwrap()]).output().expect("node");
    assert!(out.status.success(), "[{}] node failed: {}", tag, String::from_utf8_lossy(&out.stderr));
    let wbits: u32 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("parse wasm f32 bits");
    assert_eq!(wbits, expected.to_bits(), "[{}] Wasm32 f32 bit mismatch", tag);

    let c_bin = dir.join("run_c11");
    let full_c = format!(
        "#include <stdio.h>\n#include <string.h>\n{}\nint main(void) {{ float r = {}(); unsigned int u = 0; memcpy(&u, &r, 4); printf(\"%u\\n\", u); return 0; }}\n",
        c.c11_out.c11.source, c_fn_name(entry)
    );
    compile_c11_executable(&full_c, &c_bin, C11BuildProfile::ReleaseO3).expect("cc compile");
    let cout = Command::new(&c_bin).output().expect("run c11");
    assert!(cout.status.success(), "[{}] C11 failed: {}", tag, String::from_utf8_lossy(&cout.stderr));
    let cbits: u32 = String::from_utf8_lossy(&cout.stdout).trim().parse().expect("parse c11 f32 bits");
    assert_eq!(cbits, expected.to_bits(), "[{}] C11 f32 bit mismatch", tag);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_flagship_generic_vec2_trait_assoc_and_polymorphic_soa_table_3way_parity() {
    let src = r#"
module test::soa_traits;
trait Scale {
    type Scalar;
    fn scale_by(self, k: Self::Scalar) -> Self effect(pure);
}
trait Metric {
    fn manhattan(self) -> f32 effect(pure);
}
struct Vec2<T> { x: T, y: T }
struct Body<T> { pos: Vec2<T>, vel: Vec2<T>, mass: T }

impl Scale for Vec2<f32> {
    type Scalar = f32;
    fn scale_by(self, k: f32) -> Vec2<f32> effect(pure) {
        return Vec2::<f32> { x: self.x * k, y: self.y * k };
    }
}
impl Metric for Vec2<f32> {
    fn manhattan(self) -> f32 effect(pure) {
        return abs(self.x) + abs(self.y);
    }
}
fn transform_vec<T: Scale + Metric>(v: T, k: T::Scalar) -> f32 effect(pure) {
    let scaled = v.scale_by(k);
    return scaled.manhattan();
}
fn step_bodies(inout bs: Table<Body<f32>>, dt: f32) -> f32 effect(pure) {
    for i in 0u32..bs.len() {
        bs[i].pos.x += bs[i].vel.x * dt;
        bs[i].pos.y += bs[i].vel.y * dt;
    }
    return reduce_sum(bs.pos.x) + reduce_max(bs.mass);
}
fn main_entry() -> f32 effect(pure) {
    let mut bs = Table::<Body<f32>>::with_capacity(4u32);
    bs.push(Body { pos: Vec2 { x: 1.0f32, y: 2.0f32 }, vel: Vec2 { x: 4.0f32, y: -2.0f32 }, mass: 3.0f32 });
    bs.push(Body { pos: Vec2 { x: 5.0f32, y: 1.0f32 }, vel: Vec2 { x: 2.0f32, y: 0.0f32 }, mass: 8.0f32 });
    let s = step_bodies(bs, 0.5f32);
    let m = transform_vec(Vec2 { x: -3.0f32, y: 4.0f32 }, 2.0f32);
    return s + m;
}
"#;
    let mono = compile_v2_generics(src).expect("monomorph");
    let soa = mono.polymorphic_soa_tables.get("Body__f32").expect("Body__f32 SoA");
    assert_eq!(soa.columns.len(), 5, "Body<f32> flattens to 5 SoA columns (pos.x, pos.y, vel.x, vel.y, mass)");
    assert!(soa.columns.iter().all(|c| c.buffer_align_bytes == VURO_RT_V1_SOA_ALIGN));
    assert_eq!(soa.padded_row_stride_16b % 16, 0);
    assert!(mono.devirtualized_trait_calls >= 2);
    // step_bodies: pos.x = (1+2) + (5+1) = 9, max(mass) = 8 => s = 17.0; transform_vec: (6+8) = 14.0 => 31.0
    eval_wasm_and_c11_f32_bits("flagship_soa", src, "main_entry", 31.0_f32);
}

#[test]
fn test_40_positive_generic_trait_and_soa_programs_3way_wasm_c11_parity() {
    // 1..=10: Parametric Vec2<i32> & trait-bounded scalar/vector ops (HM inferred + turbofish)
    for k in 1..=10i32 {
        let src = format!(
            r#"
module pos::p{k};
trait Combine {{ fn combine(self, rhs: Self) -> Self effect(pure); }}
struct Vec2<T> {{ x: T, y: T }}
impl Combine for Vec2<i32> {{
    fn combine(self, rhs: Vec2<i32>) -> Vec2<i32> effect(pure) {{
        return Vec2::<i32> {{ x: self.x + rhs.x, y: self.y + rhs.y }};
    }}
}}
fn join_two<T: Combine>(a: T, b: T) -> T effect(pure) {{ return a.combine(b); }}
fn entry() -> i32 effect(pure) {{
    let v = join_two(Vec2 {{ x: {k}, y: {k2} }}, Vec2 {{ x: 10, y: 20 }});
    return v.x * 2 + v.y;
}}
"#,
            k = k,
            k2 = k * 3
        );
        let expected = (k + 10) * 2 + (k * 3 + 20);
        eval_wasm_and_c11_i32(&format!("pos_comb_{}", k), &src, "entry", expected);
    }

    // 11..=20: Blanket generic impl<T: Num> + associated types + where clauses
    for k in 1..=10i32 {
        let src = format!(
            r#"
module pos::blanket_{k};
trait Double {{ fn dbl(self) -> Self effect(pure); }}
impl Double for i32 {{ fn dbl(self) -> i32 effect(pure) {{ return self + self; }} }}
struct Pair<T> {{ a: T, b: T }}
impl<T: Double> Double for Pair<T> {{
    fn dbl(self) -> Pair<T> effect(pure) {{
        return Pair::<T> {{ a: self.a.dbl(), b: self.b.dbl() }};
    }}
}}
fn twice<T>(x: T) -> T effect(pure) where T: Double {{ return x.dbl(); }}
fn entry() -> i32 effect(pure) {{
    let p = twice(Pair {{ a: {k}, b: {b} }});
    return p.a + p.b;
}}
"#,
            k = k,
            b = k + 5
        );
        let expected = 2 * k + 2 * (k + 5);
        eval_wasm_and_c11_i32(&format!("pos_blanket_{}", k), &src, "entry", expected);
    }

    // 21..=30: Polymorphic Auto-SoA Table<Vec2<f32>> & Table<Cell<i32>> with zero-GC reductions
    for k in 1..=10i32 {
        let kf = k as f32;
        let src = format!(
            r#"
module pos::soa_{k};
struct Vec2<T> {{ x: T, y: T }}
fn sum_table(inout t: Table<Vec2<f32>>, scale: f32) -> f32 effect(pure) {{
    for i in 0u32..t.len() {{
        t[i].x = t[i].x * scale;
    }}
    return reduce_sum(t.x) + reduce_max(t.y);
}}
fn entry() -> f32 effect(pure) {{
    let mut t = Table::<Vec2<f32>>::with_capacity(4u32);
    t.push(Vec2 {{ x: {kf}.0f32, y: 2.0f32 }});
    t.push(Vec2 {{ x: 3.0f32, y: {ky}.0f32 }});
    return sum_table(t, 2.0f32);
}}
"#,
            k = k,
            kf = k,
            ky = k + 4
        );
        let expected = (kf * 2.0_f32) + 6.0_f32 + ((k + 4) as f32);
        eval_wasm_and_c11_f32_bits(&format!("pos_soa_{}", k), &src, "entry", expected);
    }

    // 31..=35: Supertraits + static trait methods `T::unit()` + associated types
    for k in 1..=5i32 {
        let src = format!(
            r#"
module pos::sup_{k};
trait Base {{ fn weight(self) -> i32 effect(pure); }}
trait Weighted: Base {{
    type Out;
    fn score(self, mult: i32) -> Self::Out effect(pure);
}}
struct Node<T> {{ val: T }}
impl Base for Node<i32> {{ fn weight(self) -> i32 effect(pure) {{ return self.val; }} }}
impl Weighted for Node<i32> {{
    type Out = i32;
    fn score(self, mult: i32) -> i32 effect(pure) {{ return self.weight() * mult; }}
}}
fn eval_node<T: Weighted>(n: T, m: i32) -> T::Out effect(pure) {{ return n.score(m); }}
fn entry() -> i32 effect(pure) {{
    return eval_node(Node {{ val: {k} }}, 7);
}}
"#,
            k = k
        );
        eval_wasm_and_c11_i32(&format!("pos_sup_{}", k), &src, "entry", k * 7);
    }

    // 36..=40: Monomorphic recursion on generic fn (reuses memoized specialization without hitting MAX_MONO_DEPTH),
    // multiple generic instantiations in one module, inherent generic impls, and v1.6 compat
    let rec_src = r#"
module pos::mono_rec;
trait Zero { fn is_zero(self) -> bool effect(pure); }
impl Zero for i32 { fn is_zero(self) -> bool effect(pure) { return self == 0; } }
fn sum_down<T: Zero>(n: T, acc: i32) -> i32 effect(pure) {
    if n.is_zero() { return acc; }
    return sum_down::<i32>(n - 1, acc + n);
}
fn entry() -> i32 effect(pure) { return sum_down::<i32>(10, 0); }
"#;
    eval_wasm_and_c11_i32("pos_36_mono_rec", rec_src, "entry", 55);

    let multi_inst = r#"
module pos::multi_inst;
struct Box1<T> { v: T }
impl<T> Box1<T> { fn get(self) -> T effect(pure) { return self.v; } }
fn id<T>(x: T) -> T effect(pure) { return x; }
fn entry() -> i32 effect(pure) {
    let a = id(Box1 { v: 12 }).get();
    let b = i32(id(Box1 { v: 4.0f32 }).get());
    return a + b;
}
"#;
    eval_wasm_and_c11_i32("pos_37_multi_inst", multi_inst, "entry", 16);

    let nested_soa = r#"
module pos::nested_soa;
struct Vec2<T> { x: T, y: T }
struct Rect<T> { min: Vec2<T>, max: Vec2<T> }
fn entry() -> f32 effect(pure) {
    let mut rs = Table::<Rect<f32>>::with_capacity(2u32);
    rs.push(Rect { min: Vec2 { x: 1.0f32, y: 2.0f32 }, max: Vec2 { x: 5.0f32, y: 9.0f32 } });
    return reduce_sum(rs.max.x) + reduce_sum(rs.min.y);
}
"#;
    eval_wasm_and_c11_f32_bits("pos_38_nested_soa", nested_soa, "entry", 7.0_f32);

    let static_call = r#"
module pos::static_trait;
trait One { fn one() -> Self effect(pure); }
impl One for i32 { fn one() -> i32 effect(pure) { return 1; } }
fn add_one<T: One>(x: i32) -> i32 effect(pure) { return x + T::one(); }
fn entry() -> i32 effect(pure) { return add_one::<i32>(41); }
"#;
    eval_wasm_and_c11_i32("pos_39_static_trait", static_call, "entry", 42);

    let v16_compat = r#"
module pos::v16_compat;
struct Plain { a: i32, b: i32 }
fn add_plain(p: Plain) -> i32 effect(pure) { return p.a + p.b; }
fn entry() -> i32 effect(pure) { return add_plain(Plain { a: 19, b: 23 }); }
"#;
    eval_wasm_and_c11_i32("pos_40_v16_compat", v16_compat, "entry", 42);
}

#[test]
fn test_20_negative_adversarial_generics_and_coherence_rejections() {
    let cases: [(&str, &str, &str); 20] = [
        // 1. Infinite polymorphic recursion (> MAX_MONO_DEPTH = 16)
        (
            "neg01_infinite_poly_recursion",
            "E_MONO_DEPTH",
            r#"
module neg::inf_rec;
struct Wrap<T> { v: T }
fn boom<T>(x: T) -> i32 effect(pure) {
    return boom::<Wrap<T>>(Wrap::<T> { v: x });
}
fn entry() -> i32 effect(pure) { return boom::<i32>(1); }
"#,
        ),
        // 2. Mutual infinite polymorphic recursion
        (
            "neg02_mutual_poly_recursion",
            "E_MONO_DEPTH",
            r#"
module neg::mut_rec;
struct BoxA<T> { v: T }
fn ping<T>(x: T) -> i32 effect(pure) { return pong::<BoxA<T>>(BoxA::<T> { v: x }); }
fn pong<T>(x: T) -> i32 effect(pure) { return ping::<BoxA<T>>(BoxA::<T> { v: x }); }
fn entry() -> i32 effect(pure) { return ping::<i32>(0); }
"#,
        ),
        // 3. Unsatisfied single trait bound
        (
            "neg03_unsatisfied_bound",
            "E_TRAIT_UNSATISFIED",
            r#"
module neg::unsat;
trait Metric { fn norm(self) -> f32 effect(pure); }
fn measure<T: Metric>(x: T) -> f32 effect(pure) { return x.norm(); }
fn entry() -> f32 effect(pure) { return measure(5); }
"#,
        ),
        // 4. Unsatisfied second trait in multi-bound `T: A + B`
        (
            "neg04_partial_multi_bound",
            "E_TRAIT_UNSATISFIED",
            r#"
module neg::partial_bound;
trait A { fn a(self) -> i32 effect(pure); }
trait B { fn b(self) -> i32 effect(pure); }
impl A for i32 { fn a(self) -> i32 effect(pure) { return self; } }
fn both<T: A + B>(x: T) -> i32 effect(pure) { return x.a() + x.b(); }
fn entry() -> i32 effect(pure) { return both(3); }
"#,
        ),
        // 5. Unsatisfied `where` clause bound
        (
            "neg05_where_unsatisfied",
            "E_TRAIT_UNSATISFIED",
            r#"
module neg::where_fail;
trait Hashable { fn hash(self) -> i32 effect(pure); }
fn run<T>(x: T) -> i32 effect(pure) where T: Hashable { return x.hash(); }
fn entry() -> i32 effect(pure) { return run(1.0f32); }
"#,
        ),
        // 6. Unsatisfied blanket impl premise (`Pair<f32>` where `f32` lacks `Double`)
        (
            "neg06_blanket_premise_unsatisfied",
            "E_TRAIT_UNSATISFIED",
            r#"
module neg::blanket_fail;
trait Double { fn dbl(self) -> Self effect(pure); }
impl Double for i32 { fn dbl(self) -> i32 effect(pure) { return self + self; } }
struct Pair<T> { a: T, b: T }
impl<T: Double> Double for Pair<T> {
    fn dbl(self) -> Pair<T> effect(pure) { return Pair::<T> { a: self.a.dbl(), b: self.b.dbl() }; }
}
fn go<T: Double>(x: T) -> T effect(pure) { return x.dbl(); }
fn entry() -> f32 effect(pure) {
    let p = go(Pair { a: 1.0f32, b: 2.0f32 });
    return p.a;
}
"#,
        ),
        // 7. Orphan rule: external trait for primitive type
        (
            "neg07_orphan_prim",
            "E_TRAIT_ORPHAN",
            r#"
module neg::orphan1;
@external_trait
trait ForeignShow { fn show(self) -> i32 effect(pure); }
impl ForeignShow for i32 { fn show(self) -> i32 effect(pure) { return self; } }
"#,
        ),
        // 8. Orphan rule: external trait for external struct
        (
            "neg08_orphan_external_struct",
            "E_TRAIT_ORPHAN",
            r#"
module neg::orphan2;
@external_trait
trait ForeignEq { fn eq_v(self) -> bool effect(pure); }
@external_type
struct ForeignPoint { x: i32 }
impl ForeignEq for ForeignPoint { fn eq_v(self) -> bool effect(pure) { return true; } }
"#,
        ),
        // 9. Overlapping concrete trait impls
        (
            "neg09_overlap_concrete",
            "E_TRAIT_OVERLAP",
            r#"
module neg::overlap1;
trait Tag { fn tag(self) -> i32 effect(pure); }
impl Tag for i32 { fn tag(self) -> i32 effect(pure) { return 1; } }
impl Tag for i32 { fn tag(self) -> i32 effect(pure) { return 2; } }
"#,
        ),
        // 10. Overlapping blanket impl and concrete impl
        (
            "neg10_overlap_blanket_concrete",
            "E_TRAIT_OVERLAP",
            r#"
module neg::overlap2;
trait Mark { fn mark(self) -> i32 effect(pure); }
struct Wrap<T> { v: T }
impl<T> Mark for Wrap<T> { fn mark(self) -> i32 effect(pure) { return 1; } }
impl Mark for Wrap<i32> { fn mark(self) -> i32 effect(pure) { return 2; } }
"#,
        ),
        // 11. Missing associated type in impl
        (
            "neg11_missing_assoc_type",
            "E_ASSOC_TYPE_MISSING",
            r#"
module neg::assoc_miss;
trait Container { type Item; fn count(self) -> i32 effect(pure); }
struct Bag { n: i32 }
impl Container for Bag { fn count(self) -> i32 effect(pure) { return self.n; } }
"#,
        ),
        // 12. Missing required trait method
        (
            "neg12_missing_trait_method",
            "E_TRAIT_METHOD_MISSING",
            r#"
module neg::meth_miss;
trait Calc { fn run(self) -> i32 effect(pure); fn reset(self) -> i32 effect(pure); }
struct Cpu { v: i32 }
impl Calc for Cpu { fn run(self) -> i32 effect(pure) { return self.v; } }
"#,
        ),
        // 13. Trait method signature arity mismatch
        (
            "neg13_trait_sig_arity",
            "E_TRAIT_SIG_MISMATCH",
            r#"
module neg::sig_arity;
trait Adder { fn add_v(self, rhs: i32) -> i32 effect(pure); }
impl Adder for i32 { fn add_v(self) -> i32 effect(pure) { return self; } }
"#,
        ),
        // 14. Trait method effect escalation (`pure` -> `io`)
        (
            "neg14_trait_effect_escalation",
            "E_EFFECT_VIOLATION",
            r#"
module neg::eff_esc;
trait PureOp { fn step(self) -> i32 effect(pure); }
impl PureOp for i32 { fn step(self) -> i32 effect(io) { return self; } }
"#,
        ),
        // 15. Missing supertrait implementation
        (
            "neg15_missing_supertrait",
            "E_TRAIT_UNSATISFIED",
            r#"
module neg::super_miss;
trait Base { fn b(self) -> i32 effect(pure); }
trait Sub: Base { fn s(self) -> i32 effect(pure); }
struct Foo { x: i32 }
impl Sub for Foo { fn s(self) -> i32 effect(pure) { return self.x; } }
"#,
        ),
        // 16. Unknown trait name in impl
        (
            "neg16_unknown_trait",
            "E_TRAIT_UNKNOWN",
            r#"
module neg::unk_trait;
impl GhostTrait for i32 { fn f(self) -> i32 effect(pure) { return self; } }
"#,
        ),
        // 17. Type parameter arity mismatch on generic struct
        (
            "neg17_struct_type_arity",
            "E_TYPE_ARITY",
            r#"
module neg::arity;
struct Vec2<T> { x: T, y: T }
fn entry() -> i32 effect(pure) {
    let v = Vec2::<i32, i32> { x: 1, y: 2 };
    return v.x;
}
"#,
        ),
        // 18. Unconstrained ambiguous generic type parameter
        (
            "neg18_ambiguous_type_param",
            "E_TYPE_AMBIGUOUS",
            r#"
module neg::ambig;
fn phantom<T>() -> i32 effect(pure) { return 7; }
fn entry() -> i32 effect(pure) { return phantom(); }
"#,
        ),
        // 19. Anti-Cartesian Law 1: recursive generic ADT inside polymorphic Table<T>
        (
            "neg19_law1_recursive_generic_in_table",
            "E_RECURSIVE_IN_TABLE",
            r#"
module neg::law1_generic;
enum Tree<T> { Leaf(T), Node(Tree<T>, Tree<T>) }
fn bad(t: Table<Tree<i32>>) -> u32 effect(pure) { return t.len(); }
"#,
        ),
        // 20. Struct bound violation on generic struct instantiation
        (
            "neg20_struct_bound_unsatisfied",
            "E_TRAIT_UNSATISFIED",
            r#"
module neg::struct_bound;
trait Scalar { fn zero() -> Self effect(pure); }
impl Scalar for f32 { fn zero() -> f32 effect(pure) { return 0.0f32; } }
struct Vec2<T: Scalar> { x: T, y: T }
fn entry() -> i32 effect(pure) {
    let v = Vec2::<i32> { x: 1, y: 2 };
    return v.x;
}
"#,
        ),
    ];

    assert_eq!(MAX_MONO_DEPTH, 16);
    for (name, expected_code, src) in cases {
        let res = compile_v2_generics(src);
        match res {
            Ok(_) => panic!("[{}] expected static rejection `{}` but compilation succeeded!", name, expected_code),
            Err(diags) => {
                assert!(
                    diags.iter().any(|d| d.code == expected_code),
                    "[{}] expected diagnostic `{}`, got: {:?}",
                    name,
                    expected_code,
                    diags
                );
            }
        }
    }
}
