// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic randomized Vuro v2.0 program generator covering generics, trait bounds,
//! associated types, Auto-SoA `Table<T>`, saturating float-to-int casts, wrapping/edge
//! arithmetic, generational `Pool<T>`, ADTs, stackless `async` FSMs, and adversarial traps.

use std::fmt::Write as _;

/// Deterministic SplitMix64 PRNG for 100% reproducible fuzz campaigns.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self { Self(seed) }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn range(&mut self, lo: i64, hi_excl: i64) -> i64 {
        let span = (hi_excl - lo).max(1) as u64;
        lo + (self.next_u64() % span) as i64
    }
    pub fn usize(&mut self, n: usize) -> usize { (self.next_u64() as usize) % n.max(1) }
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T { &xs[self.usize(xs.len())] }
    pub fn bool(&mut self) -> bool { (self.next_u64() & 1) != 0 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceRet { I32, I64, U32, U64, U8, F32, F64 }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceFamily {
    GenericsTraits,
    SoaTable,
    SatCastAndEdgeArith,
    PoolSliceAdt,
}

#[derive(Debug, Clone)]
pub struct GeneratedTraceMeta {
    pub id: usize,
    pub fn_name: String,
    pub ret: TraceRet,
    pub family: TraceFamily,
}

#[derive(Debug, Clone)]
pub struct ValueBatch {
    pub batch_id: usize,
    pub source: String,
    pub traces: Vec<GeneratedTraceMeta>,
}

const V2_GENERICS_SOA_PRELUDE: &str = r#"
trait Scale {
    type Scalar;
    fn scale_by(self, k: Self::Scalar) -> Self effect(pure);
}
trait Combine {
    fn score(self) -> i32 effect(pure);
}
struct Vec2<T> { x: T, y: T }
struct Body<T> { pos: Vec2<T>, vel: Vec2<T>, mass: T }
struct Pair<A, B> { a: A, b: B }

impl Scale for Vec2<f32> {
    type Scalar = f32;
    fn scale_by(self, k: f32) -> Vec2<f32> effect(pure) {
        return Vec2::<f32> { x: self.x * k, y: self.y * k };
    }
}
impl Scale for Vec2<i32> {
    type Scalar = i32;
    fn scale_by(self, k: i32) -> Vec2<i32> effect(pure) {
        return Vec2::<i32> { x: self.x * k, y: self.y * k };
    }
}
impl Combine for Vec2<i32> {
    fn score(self) -> i32 effect(pure) {
        return (self.x * 3) - (self.y + 7);
    }
}
fn g_scale_score<T: Scale + Combine>(v: T, k: T::Scalar) -> i32 effect(pure) {
    return v.scale_by(k).score();
}
fn g_clamp<T>(x: T, lo: T, hi: T) -> T effect(pure) {
    if x < lo { return lo; }
    if x > hi { return hi; }
    return x;
}
fn step_soa(inout bs: Table<Body<f32>>, dt: f32) -> f32 effect(pure) {
    for i in 0u32..bs.len() {
        bs[i].pos.x += bs[i].vel.x * dt;
        bs[i].pos.y += bs[i].vel.y * dt;
    }
    return reduce_sum(bs.pos.x) + reduce_max(bs.mass);
}
"#;

const V16_CORE_SAT_POOL_PRELUDE: &str = r#"
struct Node { val: i32, tag: u32 }
enum Op { Add(i32), Mul(i32), Zero }
fn eval_op(op: Op, base: i32) -> i32 effect(pure) {
    return match op {
        Op::Add(d) => base + d,
        Op::Mul(m) => base * m,
        Op::Zero => 0,
    };
}
"#;

/// Generate a batch of `count` unique randomized valid Vuro v2.0 value traces.
pub fn generate_value_batch(batch_id: usize, start_id: usize, count: usize, rng: &mut Rng) -> ValueBatch {
    let is_v2_gen_batch = (batch_id % 2) == 0;
    let mut src = String::with_capacity(count * 380 + 1600);
    let _ = writeln!(src, "module fuzz::vb_{batch_id};");
    if is_v2_gen_batch {
        src.push_str(V2_GENERICS_SOA_PRELUDE);
    } else {
        src.push_str(V16_CORE_SAT_POOL_PRELUDE);
    }
    let mut traces = Vec::with_capacity(count);

    for offset in 0..count {
        let id = start_id + offset;
        let fname = format!("t_{id}");
        let (family, ret) = if is_v2_gen_batch {
            if rng.bool() {
                emit_generics_trace(&mut src, &fname, rng)
            } else {
                emit_soa_trace(&mut src, &fname, rng)
            }
        } else if rng.usize(100) < 55 {
            emit_sat_cast_and_arith_trace(&mut src, &fname, rng)
        } else {
            emit_pool_slice_adt_trace(&mut src, &fname, rng)
        };
        traces.push(GeneratedTraceMeta { id, fn_name: fname, ret, family });
    }
    ValueBatch { batch_id, source: src, traces }
}

fn emit_generics_trace(out: &mut String, fname: &str, rng: &mut Rng) -> (TraceFamily, TraceRet) {
    let variant = rng.usize(3);
    match variant {
        0 => {
            let (x, y, k) = (rng.range(-400, 400), rng.range(-400, 400), rng.range(-19, 20));
            let (lo, hi) = (rng.range(-50, 0), rng.range(10, 80));
            let cval = rng.range(-100, 120);
            let _ = writeln!(
                out,
                "fn {fname}() -> i32 effect(pure) {{\n\
                 let v = Vec2::<i32> {{ x: {x}, y: {y} }};\n\
                 let s = g_scale_score(v, {k});\n\
                 let p = Pair::<i32, i32> {{ a: s, b: g_clamp({cval}, {lo}, {hi}) }};\n\
                 return p.a + p.b;\n\
                 }}"
            );
            (TraceFamily::GenericsTraits, TraceRet::I32)
        }
        1 => {
            let x = (rng.range(-80, 80) as f32) * 0.25;
            let y = (rng.range(-80, 80) as f32) * 0.25;
            let k = (rng.range(-16, 17) as f32) * 0.5;
            let _ = writeln!(
                out,
                "fn {fname}() -> f32 effect(pure) {{\n\
                 let v = Vec2::<f32> {{ x: {x:.4}f32, y: {y:.4}f32 }}.scale_by({k:.4}f32);\n\
                 return g_clamp::<f32>(v.x + v.y, -500.0f32, 500.0f32);\n\
                 }}"
            );
            (TraceFamily::GenericsTraits, TraceRet::F32)
        }
        _ => {
            let (a, b, lo, hi) = (rng.range(-10000, 10000), rng.range(-10000, 10000), rng.range(-5000, 0), rng.range(1, 5000));
            let _ = writeln!(
                out,
                "fn {fname}() -> i64 effect(pure) {{\n\
                 let p = Pair::<i64, i64> {{ a: {a}i64 * 100003i64, b: {b}i64 }};\n\
                 return g_clamp::<i64>(p.a + p.b, {lo}i64, {hi}i64) + (p.a % 97i64);\n\
                 }}"
            );
            (TraceFamily::GenericsTraits, TraceRet::I64)
        }
    }
}

fn emit_soa_trace(out: &mut String, fname: &str, rng: &mut Rng) -> (TraceFamily, TraceRet) {
    let rows = rng.range(2, 9) as usize;
    let dt = *rng.pick(&[0.25_f32, 0.5_f32, 0.125_f32, 1.0_f32]);
    if rng.bool() {
        let _ = writeln!(out, "fn {fname}() -> f32 effect(pure) {{");
        let _ = writeln!(out, "let mut bs = Table::<Body<f32>>::with_capacity({rows}u32);");
        for _ in 0..rows {
            let px = (rng.range(-32, 33) as f32) * 0.5;
            let py = (rng.range(-32, 33) as f32) * 0.5;
            let vx = (rng.range(-16, 17) as f32) * 0.25;
            let vy = (rng.range(-16, 17) as f32) * 0.25;
            let m = (rng.range(1, 40) as f32) * 0.5;
            let _ = writeln!(
                out,
                "bs.push(Body {{ pos: Vec2 {{ x: {px:.4}f32, y: {py:.4}f32 }}, vel: Vec2 {{ x: {vx:.4}f32, y: {vy:.4}f32 }}, mass: {m:.4}f32 }});"
            );
        }
        let idx = rng.usize(rows);
        let _ = writeln!(out, "let s = step_soa(bs, {dt:.4}f32);\nlet row = bs[{idx}u32];\nreturn s + row.pos.y;\n}}");
        (TraceFamily::SoaTable, TraceRet::F32)
    } else {
        let _ = writeln!(out, "fn {fname}() -> i32 effect(pure) {{");
        let _ = writeln!(out, "let mut t = Table::<Vec2<i32>>::with_capacity(2u32);");
        for r in 0..rows {
            let x = rng.range(-500, 500);
            let y = rng.range(-500, 500);
            let _ = writeln!(out, "t.push(Vec2::<i32> {{ x: {x}, y: {y} }});");
            if r == 1 {
                let d = rng.range(-30, 30);
                let _ = writeln!(out, "t[0u32].x += {d};");
            }
        }
        let _ = writeln!(out, "let mut out = 0; lease(t) {{ out = reduce_sum(t.x) + reduce_max(t.y); }} return out;\n}}");
        (TraceFamily::SoaTable, TraceRet::I32)
    }
}

fn emit_sat_cast_and_arith_trace(out: &mut String, fname: &str, rng: &mut Rng) -> (TraceFamily, TraceRet) {
    let edge_f32s: &[f32] = &[
        0.0, -0.0, 1.5, -1.5, 254.9, 255.0, 256.5, -42.75, 1.0e12, -1.0e12,
        2147483648.0, -2147483648.0, 4294967296.0, 1.0e25, -1.0e25, 0.0001220703125,
    ];
    let edge_f64s: &[f64] = &[
        0.0, -0.5, 42.9, 255.9, -999.25, 1.0e15, -1.0e15, 1.0e30, -1.0e30,
        2147483647.0, -2147483648.0, 4294967295.0,
    ];
    match rng.usize(5) {
        0 => {
            // Saturating f32 -> i32 / u32 / u8 (including NaN from 0.0/0.0 when selected)
            let a = *rng.pick(edge_f32s);
            let b = *rng.pick(edge_f32s);
            let use_nan = rng.usize(6) == 0;
            if use_nan {
                let _ = writeln!(
                    out,
                    "fn {fname}() -> i32 effect(pure) {{\n\
                     let z: f32 = 0.0f32;\nlet n = z / z;\n\
                     return (i32(n) ^ i32({a:.6}f32)) + i32(u32({b:.6}f32)) + i32(u8({a:.6}f32));\n\
                     }}"
                );
            } else {
                let _ = writeln!(
                    out,
                    "fn {fname}() -> i32 effect(pure) {{\n\
                     let x: f32 = {a:.6}f32;\nlet y: f32 = {b:.6}f32;\n\
                     return i32(x) + i32(u32(y)) + i32(u8(x)) - i32(u8(y));\n\
                     }}"
                );
            }
            (TraceFamily::SatCastAndEdgeArith, TraceRet::I32)
        }
        1 => {
            // Saturating f64 -> i64 / u64 / i32 / u8
            let a = *rng.pick(edge_f64s);
            let b = *rng.pick(edge_f64s);
            let _ = writeln!(
                out,
                "fn {fname}() -> i64 effect(pure) {{\n\
                 let x: f64 = {a:.6}f64;\nlet y: f64 = {b:.6}f64;\n\
                 let s1 = i64(x) ^ i64(u64(y));\n\
                 let s2 = i64(i32(y)) + i64(u8(x));\n\
                 return s1 + s2;\n\
                 }}"
            );
            (TraceFamily::SatCastAndEdgeArith, TraceRet::I64)
        }
        2 => {
            // Wrapping i32 arithmetic + MIN / -1 & MIN % -1 + shifts & bitwise
            let a = if rng.usize(4) == 0 { i32::MIN } else { rng.range(-1_000_000, 1_000_000) as i32 };
            let mut b = if a == i32::MIN && rng.bool() { -1 } else { rng.range(-200, 200) as i32 };
            if b == 0 { b = 7; }
            let sh = rng.range(0, 31) as i32;
            let a_expr = if a == i32::MIN { "(-2147483647 - 1)".to_string() } else { a.to_string() };
            let _ = writeln!(
                out,
                "fn {fname}() -> i32 effect(pure) {{\n\
                 let a: i32 = {a_expr};\nlet b: i32 = {b};\n\
                 let q = a / b;\nlet r = a % b;\n\
                 let w = (a * 1103515245) + 12345;\n\
                 return (q ^ r) + ((w >> {sh}) | (b << ({sh} & 7)));\n\
                 }}"
            );
            (TraceFamily::SatCastAndEdgeArith, TraceRet::I32)
        }
        3 => {
            // Unsigned u32 + u8 + pack_rgba8 + integer min/max/clamp
            let r = (rng.range(-4, 20) as f32) * 0.1;
            let g = (rng.range(-4, 20) as f32) * 0.1;
            let b = (rng.range(-4, 20) as f32) * 0.1;
            let k = rng.range(1, 5000) as u32;
            let _ = writeln!(
                out,
                "fn {fname}() -> u32 effect(pure) {{\n\
                 let pk = pack_rgba8({r:.4}f32, {g:.4}f32, {b:.4}f32, 1.0f32);\n\
                 let u: u32 = {k}u32;\n\
                 return (pk ^ (u * 2654435761u32)) + clamp(u, 10u32, 999u32);\n\
                 }}"
            );
            (TraceFamily::SatCastAndEdgeArith, TraceRet::U32)
        }
        _ => {
            // u8 wrapping + bitnot + shift
            let a = rng.range(0, 256) as u8;
            let b = rng.range(0, 256) as u8;
            let sh = rng.range(0, 7) as u8;
            let _ = writeln!(
                out,
                "fn {fname}() -> u8 effect(pure) {{\n\
                 let x: u8 = {a}u8;\nlet y: u8 = {b}u8;\n\
                 return ((x + y) ^ (~x)) - ((y >> {sh}u8) + (x << {sh}u8));\n\
                 }}"
            );
            (TraceFamily::SatCastAndEdgeArith, TraceRet::U8)
        }
    }
}

fn emit_pool_slice_adt_trace(out: &mut String, fname: &str, rng: &mut Rng) -> (TraceFamily, TraceRet) {
    match rng.usize(4) {
        0 => {
            // Pool<Node> alloc/set/free/slot-reuse
            let (v1, v2, v3, v4) = (rng.range(-200, 200), rng.range(-200, 200), rng.range(-200, 200), rng.range(-200, 200));
            let _ = writeln!(
                out,
                "fn {fname}() -> i32 effect(pure) {{\n\
                 let mut p = Pool::<Node>::with_capacity(2u32);\n\
                 let h1 = p.alloc(Node {{ val: {v1}, tag: 1u32 }});\n\
                 let h2 = p.alloc(Node {{ val: {v2}, tag: 2u32 }});\n\
                 p.set(h1, Node {{ val: {v3}, tag: 3u32 }});\n\
                 p.free(h1);\n\
                 let h3 = p.alloc(Node {{ val: {v4}, tag: 4u32 }});\n\
                 return p.get(h2).val + p.get(h3).val + i32(p.len());\n\
                 }}"
            );
            (TraceFamily::PoolSliceAdt, TraceRet::I32)
        }
        1 => {
            // Slice<i32> + Buffer<u8> + reduce_sum / reduce_max
            let n = rng.range(3, 12) as u32;
            let seed = rng.range(1, 50);
            let _ = writeln!(
                out,
                "fn {fname}() -> u64 effect(pure) {{\n\
                 let mut b = Buffer::<u8>::with_capacity(2u32);\n\
                 for i in 0u32..{n}u32 {{ b.push(u8((i * {seed}u32) + 3u32)); }}\n\
                 return reduce_sum(b) + u64(reduce_max(b)) + u64(b.len());\n\
                 }}"
            );
            (TraceFamily::PoolSliceAdt, TraceRet::U64)
        }
        2 => {
            // SharedSlice<i32> hardware atomics
            let (a, b, c) = (rng.range(-500, 500), rng.range(-500, 500), rng.range(-500, 500));
            let _ = writeln!(
                out,
                "fn {fname}() -> i32 effect(pure) {{\n\
                 let mut sh = SharedSlice::<i32>::new(4u32);\n\
                 sh.atomic_store(0u32, {a});\n\
                 sh.atomic_store(2u32, {b});\n\
                 let old = sh.atomic_add(0u32, {c});\n\
                 return old + sh.atomic_load(0u32) + sh.atomic_load(2u32);\n\
                 }}"
            );
            (TraceFamily::PoolSliceAdt, TraceRet::I32)
        }
        _ => {
            // Enum ADT match + loop + f64 intrinsics
            let (base, d1, m1) = (rng.range(-100, 100), rng.range(-50, 50), rng.range(-9, 10));
            let f1 = (rng.range(1, 64) as f64) * 0.5;
            if rng.bool() {
                let _ = writeln!(
                    out,
                    "fn {fname}() -> i32 effect(pure) {{\n\
                     let a = eval_op(Op::Add({d1}), {base});\n\
                     let b = eval_op(Op::Mul({m1}), a);\n\
                     let c = eval_op(Op::Zero, b);\n\
                     return a + b + c;\n\
                     }}"
                );
                (TraceFamily::PoolSliceAdt, TraceRet::I32)
            } else {
                let _ = writeln!(
                    out,
                    "fn {fname}() -> f64 effect(pure) {{\n\
                     let x: f64 = {f1:.4}f64;\n\
                     return sqrt(x) + floor(x * 0.75f64) + ceil(x * 0.25f64);\n\
                     }}"
                );
                (TraceFamily::PoolSliceAdt, TraceRet::F64)
            }
        }
    }
}

/// Randomized stackless `async fn` FSM trace spec.
#[derive(Debug, Clone)]
pub struct AsyncTraceSpec {
    pub id: usize,
    pub fn_name: String,
    pub num_suspends: usize,
    pub cancel_after_polls: usize,
    pub handle_ids: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct AsyncBatch {
    pub batch_id: usize,
    pub source: String,
    pub specs: Vec<AsyncTraceSpec>,
}

/// Generate a batch of `count` unique randomized stackless `async fn` state machines.
pub fn generate_async_batch(batch_id: usize, start_id: usize, count: usize, rng: &mut Rng) -> AsyncBatch {
    let mut src = String::with_capacity(count * 260 + 64);
    let _ = writeln!(src, "module fuzz::async_b{batch_id};");
    let mut specs = Vec::with_capacity(count);
    let open_ops = ["open_tcp", "open_file", "open_timer"];

    for offset in 0..count {
        let id = start_id + offset;
        let fname = format!("af_{id}");
        let n_susp = rng.range(1, 5) as usize;
        let cancel_after = rng.range(1, (n_susp + 2) as i64) as usize;
        let mut hids = Vec::with_capacity(n_susp);
        let _ = writeln!(src, "async fn {fname}(seed: i32) -> i32 effect(async) {{");
        for s in 0..n_susp {
            let op = *rng.pick(&open_ops);
            let hid = 1000 + (id as u64) * 16 + (s as u64) + (rng.next_u64() & 7);
            hids.push(hid);
            let _ = writeln!(src, "    let h{s} = {op}(seed);");
            let _ = writeln!(src, "    let _w{s} = await wait(h{s});");
        }
        for s in (0..n_susp).rev() {
            let _ = writeln!(src, "    close(h{s});");
        }
        let _ = writeln!(src, "    return seed;\n}}");
        specs.push(AsyncTraceSpec {
            id,
            fn_name: fname,
            num_suspends: n_susp,
            cancel_after_polls: cancel_after,
            handle_ids: hids,
        });
    }
    AsyncBatch { batch_id, source: src, specs }
}

/// Randomized adversarial trap-parity batch (div-by-zero, dynamic OOB, Pool UAF, precond fail).
#[derive(Debug, Clone)]
pub struct TrapBatch {
    pub batch_id: usize,
    pub source: String,
    pub fn_names: Vec<String>,
}

pub fn generate_trap_batch(batch_id: usize, start_id: usize, count: usize, rng: &mut Rng) -> TrapBatch {
    let mut src = String::with_capacity(count * 220 + 400);
    let _ = writeln!(src, "module fuzz::trap_b{batch_id};");
    src.push_str(
        "struct Item { x: i32 }\n\
         fn dyn_div(a: i32, b: i32) -> i32 effect(pure) { return a / b; }\n\
         fn dyn_rem(a: i32, b: i32) -> i32 effect(pure) { return a % b; }\n\
         fn dyn_get(s: Slice<i32>, idx: u32) -> i32 effect(pure) { return s[idx]; }\n\
         fn dyn_pre(x: i32) -> i32 effect(pure) { pre(x > 0); return x; }\n",
    );
    let mut fn_names = Vec::with_capacity(count);
    for offset in 0..count {
        let id = start_id + offset;
        let fname = format!("tr_{id}");
        match rng.usize(5) {
            0 => {
                let n = rng.range(-500, 500);
                let _ = writeln!(src, "fn {fname}() -> i32 effect(pure) {{ return dyn_div({n}, 0); }}");
            }
            1 => {
                let n = rng.range(-500, 500);
                let _ = writeln!(src, "fn {fname}() -> i32 effect(pure) {{ return dyn_rem({n}, 0); }}");
            }
            2 => {
                let len = rng.range(1, 8) as u32;
                let idx = len + rng.range(0, 6) as u32;
                let _ = writeln!(src, "fn {fname}() -> i32 effect(pure) {{ let s = Slice::<i32>::new({len}u32); return dyn_get(s, {idx}u32); }}");
            }
            3 => {
                let v = rng.range(1, 200);
                let _ = writeln!(src, "fn {fname}() -> i32 effect(pure) {{ let mut p = Pool::<Item>::with_capacity(2u32); let h = p.alloc(Item {{ x: {v} }}); p.free(h); return p.get(h).x; }}");
            }
            _ => {
                let neg = rng.range(-100, 1);
                let _ = writeln!(src, "fn {fname}() -> i32 effect(pure) {{ return dyn_pre({neg}); }}");
            }
        }
        fn_names.push(fname);
    }
    TrapBatch { batch_id, source: src, fn_names }
}
