// SPDX-License-Identifier: Apache-2.0
//! Structured Seeded `Vuro v1.5` Random Program Generator across 4 orthogonal families:
//!   - Family A (`ScalarControl`): `i32`/`u32`/`i64`/`u8` arithmetic, bitwise, branching,
//!     `for`/`while` loops, `inout` scalar helpers, proven/checked `/` & `%`, `Pool<i32>`.
//!   - Family B (`SoaSliceBuffer`): Nested Auto-SoA `Table<T>` (`t[i].f` & `t.f[i]`),
//!     `Slice<T>`, `Buffer<u8>` + `lease`, `reduce_sum` / `reduce_max`.
//!   - Family C (`AdtGenericsClosure`): Flat ADT `enum` + exhaustive `match`, monomorphized
//!     generic structs/functions, lambda-lifted closures + `.map`/`.filter`/`.reduce`.
//!   - Family D (`WgslShader`): `@shader(workgroup = 32|64)` general compute, Auto-SoA GPU
//!     fused update+reduce, workgroup tree reductions, interior stencils, and `SharedSlice<u32>`
//!     atomics — paired with exact `ShaderEvalSpec` for 4-way `RefEval == C11 == Wasm32 == WGSL`.

use std::fmt::Write as _;
use vuro_v15_unified::ReduceOp;
use wgsl_backend::{UniformValue, WgslBufferData};

/// Deterministic SplitMix64 PRNG (100% reproducible across runs and platforms).
#[derive(Debug, Clone, Copy)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn seeded(base_seed: u64, id: u64) -> Self {
        let mut r = Self {
            state: base_seed.wrapping_add(id.wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ 0xBF58_476D_1CE4_E5B9,
        };
        let _ = r.next_u64();
        r
    }
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    #[inline]
    pub fn range_usize(&mut self, lo: usize, hi_excl: usize) -> usize {
        if hi_excl <= lo { lo } else { lo + (self.next_u64() as usize) % (hi_excl - lo) }
    }
    #[inline]
    pub fn range_i32(&mut self, lo: i32, hi_incl: i32) -> i32 {
        let span = (hi_incl as i64 - lo as i64 + 1).max(1) as u64;
        (lo as i64 + (self.next_u64() % span) as i64) as i32
    }
    #[inline]
    pub fn range_u32(&mut self, lo: u32, hi_incl: u32) -> u32 {
        let span = (hi_incl as u64 - lo as u64 + 1).max(1);
        lo + (self.next_u64() % span) as u32
    }
    #[inline]
    pub fn coin(&mut self) -> bool { (self.next_u64() & 1) == 1 }
    #[inline]
    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> &'a T { &items[self.range_usize(0, items.len())] }
}

pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProgramFamily { ScalarControl, SoaSliceBuffer, AdtGenericsClosure, WgslShader }

impl ProgramFamily {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ScalarControl => "family_a_scalar_control",
            Self::SoaSliceBuffer => "family_b_soa_slice_buffer",
            Self::AdtGenericsClosure => "family_c_adt_generics_closure",
            Self::WgslShader => "family_d_wgsl_shader",
        }
    }
    pub const fn for_index(id: usize) -> Self {
        // 30% A, 25% B, 25% C, 20% D -> 2,000 WGSL shaders per 10,000 programs.
        match id % 20 {
            0..=5 => Self::ScalarControl,
            6..=10 => Self::SoaSliceBuffer,
            11..=15 => Self::AdtGenericsClosure,
            _ => Self::WgslShader,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ShaderCheckMode {
    WrapSumI32Binding(u32),
    WrapSumU32Binding(u32),
    FinalizeReduce { binding_id: u32, op: ReduceOp, is_signed: bool },
    ScalarReturnU32(u32),
}

#[derive(Debug, Clone)]
pub struct ShaderEvalSpec {
    pub kernel_name: String,
    pub workgroup_size: u32,
    pub num_workgroups: u32,
    pub elem_len: u32,
    pub storage_inputs: Vec<(u32, WgslBufferData)>,
    pub uniform_binding: u32,
    pub uniform_args: Vec<(String, UniformValue)>,
    pub check_mode: ShaderCheckMode,
}

#[derive(Debug, Clone)]
pub struct GeneratedProgram {
    pub id: usize,
    pub family: ProgramFamily,
    pub seed: u64,
    pub entry_fn: String,
    pub source: String,
    pub source_hash: u64,
    pub shader_spec: Option<ShaderEvalSpec>,
}

pub fn generate_program(base_seed: u64, id: usize) -> GeneratedProgram {
    generate_program_in_family(base_seed, id, ProgramFamily::for_index(id))
}

pub fn generate_program_in_family(base_seed: u64, id: usize, family: ProgramFamily) -> GeneratedProgram {
    let mut rng = Rng::seeded(base_seed, id as u64);
    let (source, shader_spec) = match family {
        ProgramFamily::ScalarControl => (gen_family_a(id, &mut rng), None),
        ProgramFamily::SoaSliceBuffer => (gen_family_b(id, &mut rng), None),
        ProgramFamily::AdtGenericsClosure => (gen_family_c(id, &mut rng), None),
        ProgramFamily::WgslShader => {
            let (s, spec) = gen_family_d(id, &mut rng);
            (s, Some(spec))
        }
    };
    let source_hash = fnv1a_64(source.as_bytes());
    GeneratedProgram { id, family, seed: base_seed, entry_fn: "entry".into(), source, source_hash, shader_spec }
}

// ===========================================================================
// Family A: Arithmetic / Bitwise / Branching / Loops / Helper Calls / inout / Pool
// ===========================================================================

const INT_BIN_OPS: &[&str] = &["+", "-", "*", "&", "|", "^"];

fn gen_scalar_expr(rng: &mut Rng, vars: &[&str], ty: &str, depth: usize) -> String {
    if depth == 0 {
        if rng.range_usize(0, 4) != 0 {
            return (*rng.choose(vars)).to_string();
        }
        return match ty {
            "i32" => format!("({})", rng.range_i32(-5000, 5000)),
            "u32" => format!("{}u32", rng.range_u32(1, 50000)),
            "i64" => format!("({})", rng.range_i32(-50000, 50000)),
            "u8" => format!("{}u8", rng.range_u32(1, 251)),
            _ => "1".into(),
        };
    }
    match rng.range_usize(0, 10) {
        0 => {
            let e = gen_scalar_expr(rng, vars, ty, depth - 1);
            if (ty == "i32" || ty == "i64") && rng.coin() { format!("(-({e}))") } else { format!("(~({e}))") }
        }
        1 => {
            let lhs = gen_scalar_expr(rng, vars, ty, depth - 1);
            let shift = match ty {
                "u8" => format!("{}u8", rng.range_u32(0, 7)),
                "u32" => format!("{}u32", rng.range_u32(0, 15)),
                "i64" => format!("{}", rng.range_u32(0, 23)),
                _ => format!("{}", rng.range_u32(0, 15)),
            };
            format!("(({lhs}) {} {shift})", if rng.coin() { "<<" } else { ">>" })
        }
        2 => {
            let lhs = gen_scalar_expr(rng, vars, ty, depth - 1);
            let rhs_v = *rng.choose(vars);
            let one = match ty { "u32" => "1u32", "u8" => "1u8", _ => "1" };
            format!("(({lhs}) {} (({rhs_v}) | {one}))", if rng.coin() { "/" } else { "%" })
        }
        _ => {
            let op = *rng.choose(INT_BIN_OPS);
            let lhs = gen_scalar_expr(rng, vars, ty, depth - 1);
            let rhs = gen_scalar_expr(rng, vars, ty, depth - 1);
            format!("(({lhs}) {op} ({rhs}))")
        }
    }
}

fn gen_family_a(id: usize, rng: &mut Rng) -> String {
    match rng.range_usize(0, 4) {
        0 => gen_family_a_typed(id, rng, "i32"),
        1 => gen_family_a_typed(id, rng, "u32"),
        2 => gen_family_a_typed(id, rng, "i64"),
        _ => gen_family_a_u8_pool(id, rng),
    }
}

fn gen_family_a_typed(id: usize, rng: &mut Rng, ty: &str) -> String {
    let lit = |rng: &mut Rng| match ty {
        "i32" => format!("{}", rng.range_i32(-20000, 20000)),
        "u32" => format!("{}u32", rng.range_u32(1, 100000)),
        "i64" => format!("{}", rng.range_i32(-90000, 90000)),
        _ => "1".into(),
    };
    let div_c = if ty == "u32" { format!("{}u32", rng.range_u32(3, 97)) } else { format!("{}", rng.range_i32(3, 97)) };
    let (one, zero) = if ty == "u32" { ("1u32", "0u32") } else { ("1", "0") };
    let cmp = *rng.choose(&["<", "<=", ">", ">=", "==", "!="]);
    let h_expr = gen_scalar_expr(rng, &["a", "b"], ty, 2);
    let step_expr = gen_scalar_expr(rng, &["acc", "x"], ty, 2);
    let (a0, b0, c0) = (lit(rng), lit(rng), lit(rng));
    let n_for = rng.range_u32(3, 10);
    let cast_i = if ty == "u32" { "i".into() } else { format!("{ty}(i)") };
    let loop_e = gen_scalar_expr(rng, &["a", "b", "c", "iv"], ty, 2);
    let w_lim = rng.range_u32(2, 7);
    let while_e = gen_scalar_expr(rng, &["a", "b", "c"], ty, 2);
    let extra = if rng.coin() { "        b = step(c, a);\n" } else { "" };
    let ret = if ty == "i64" { "a ^ b ^ c" } else { "i64(a) * 31 + i64(b) * 7 + i64(c)" };
    format!(
        "module fuzz::a_{id};\n\
         fn mix(a: {ty}, b: {ty}, d: {ty}) -> {ty} effect(pure) pre(d != {zero}) {{\n\
             let t = {h_expr};\n\
             if (t & {one}) == {zero} {{ return (t / d) ^ b; }}\n\
             return (t % d) + a;\n\
         }}\n\
         fn step(inout acc: {ty}, x: {ty}) -> {ty} effect(pure) {{\n\
             acc = {step_expr};\n\
             return acc ^ x;\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut a: {ty} = {a0};\n\
             let mut b: {ty} = {b0};\n\
             let mut c: {ty} = {c0};\n\
             for i in 0u32..{n_for}u32 {{\n\
                 let iv: {ty} = {cast_i};\n\
                 let e1 = {loop_e};\n\
                 if a {cmp} b {{ c = c ^ step(a, e1); }} else {{ b = mix(b, e1, {div_c}); }}\n\
             }}\n\
             let mut k = 0u32;\n\
             while k < {w_lim}u32 {{\n\
                 a = {while_e};\n\
         {extra}        k += 1u32;\n\
             }}\n\
             return {ret};\n\
         }}\n"
    )
}

fn gen_family_a_u8_pool(id: usize, rng: &mut Rng) -> String {
    let expr = gen_scalar_expr(rng, &["x", "y"], "u8", 2);
    let (b0, b1, n, xk) = (rng.range_u32(1, 250), rng.range_u32(1, 250), rng.range_u32(3, 9), rng.range_u32(1, 255));
    let (v1, v2, v3, v4) = (rng.range_i32(-1000, 1000), rng.range_i32(-1000, 1000), rng.range_i32(-1000, 1000), rng.range_i32(-1000, 1000));
    format!(
        "module fuzz::ap_{id};\n\
         fn byte_mix(inout x: u8, y: u8) -> u8 effect(pure) {{ x = {expr}; return x ^ y; }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut b0: u8 = {b0}u8;\n\
             let mut b1: u8 = {b1}u8;\n\
             for i in 0u32..{n}u32 {{\n\
                 let t = byte_mix(b0, u8(i) + b1);\n\
                 b1 = (b1 + t) ^ {xk}u8;\n\
             }}\n\
             let mut p = Pool::<i32>::with_capacity(4);\n\
             let h1 = p.alloc({v1});\n\
             let h2 = p.alloc({v2});\n\
             p.set(h1, p.get(h1) + i32(b0));\n\
             let s1 = p.get(h1) ^ p.get(h2);\n\
             p.free(h1);\n\
             let h3 = p.alloc({v3});\n\
             let h4 = p.alloc({v4});\n\
             let s2 = p.get(h3) + p.get(h4) + i32(p.len());\n\
             return i64(s1) * 17 + i64(s2) + i64(b0) + i64(b1);\n\
         }}\n"
    )
}

// ===========================================================================
// Family B: Auto-SoA Table<T> + Slice<T> + Buffer<u8> + lease + reduce_sum/max
// ===========================================================================

fn gen_family_b(id: usize, rng: &mut Rng) -> String {
    match rng.range_usize(0, 4) {
        0 => gen_family_b_table_int(id, rng),
        1 => gen_family_b_table_f32_dyadic(id, rng),
        2 => gen_family_b_slice(id, rng),
        _ => gen_family_b_buffer_lease(id, rng),
    }
}

fn gen_family_b_table_int(id: usize, rng: &mut Rng) -> String {
    let (n, k1, k2, dt) = (rng.range_usize(3, 9), rng.range_i32(-13, 13), rng.range_i32(-17, 17), rng.range_i32(-7, 7));
    let w_upd = if rng.coin() {
        "bs.w[i] = (bs.w[i] ^ bs.pos.x[i]) + bs[i].pos.y;"
    } else {
        "if bs.pos.x[i] > bs.pos.y[i] { bs.w[i] += bs.pos.x[i]; } else { bs.w[i] -= bs.pos.y[i]; }"
    };
    let mut rows = String::new();
    for _ in 0..n {
        let _ = writeln!(
            rows,
            "    bs.push(Body {{ pos: Vec2 {{ x: {}, y: {} }}, vel: Vec2 {{ x: {}, y: {} }}, w: {} }});",
            rng.range_i32(-200, 200), rng.range_i32(-200, 200), rng.range_i32(-30, 30), rng.range_i32(-30, 30), rng.range_i32(-100, 100)
        );
    }
    format!(
        "module fuzz::b_tbl_{id};\n\
         struct Vec2 {{ x: i32, y: i32 }}\n\
         struct Body {{ pos: Vec2, vel: Vec2, w: i32 }}\n\
         fn step_bodies(inout bs: Table<Body>, k: i32) -> i64 effect(pure) {{\n\
             for i in 0..bs.len() {{\n\
                 bs[i].pos.x += bs[i].vel.x * k + ({k1});\n\
                 bs.pos.y[i] = bs.pos.y[i] + bs.vel.y[i] * ({k2});\n\
                 {w_upd}\n\
             }}\n\
             return i64(reduce_sum(bs.pos.x)) + i64(reduce_max(bs.w)) + i64(reduce_sum(bs.pos.y));\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut bs = Table::<Body>::with_capacity({n});\n\
         {rows}    let s1 = step_bodies(bs, {dt});\n\
             let b0 = bs[0];\n\
             return s1 + i64(b0.pos.x) + i64(b0.w);\n\
         }}\n"
    )
}

fn gen_family_b_table_f32_dyadic(id: usize, rng: &mut Rng) -> String {
    let n = rng.range_usize(3, 8);
    let dt = *rng.choose(&["0.25f32", "0.5f32", "1.0f32", "1.5f32", "-0.5f32"]);
    let mut rows = String::new();
    for _ in 0..n {
        let _ = writeln!(
            rows,
            "    ts.push(Pt {{ p: P2 {{ x: {:.1}f32, y: {:.1}f32 }}, v: P2 {{ x: {:.1}f32, y: {:.1}f32 }}, m: {:.1}f32 }});",
            rng.range_i32(-40, 40) as f32 * 0.5, rng.range_i32(-40, 40) as f32 * 0.5,
            rng.range_i32(-16, 16) as f32 * 0.5, rng.range_i32(-16, 16) as f32 * 0.5, rng.range_i32(1, 40) as f32 * 0.5,
        );
    }
    format!(
        "module fuzz::b_f32_{id};\n\
         struct P2 {{ x: f32, y: f32 }}\n\
         struct Pt {{ p: P2, v: P2, m: f32 }}\n\
         fn advance(inout ts: Table<Pt>, dt: f32) -> f32 effect(pure) {{\n\
             for i in 0..ts.len() {{\n\
                 ts[i].p.x += ts[i].v.x * dt;\n\
                 ts.p.y[i] = ts.p.y[i] + ts.v.y[i] * dt;\n\
             }}\n\
             return reduce_sum(ts.p.x) + reduce_max(ts.m) + reduce_sum(ts.p.y);\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut ts = Table::<Pt>::with_capacity({n});\n\
         {rows}    return i64(advance(ts, {dt}) * 8.0f32);\n\
         }}\n"
    )
}

fn gen_family_b_slice(id: usize, rng: &mut Rng) -> String {
    let (n, mul, bias, thr) = (rng.range_u32(4, 18), rng.range_i32(-19, 23), rng.range_i32(-50, 50), rng.range_i32(-20, 20));
    let (seed_a, seed_b) = (rng.range_i32(-100, 100), rng.range_i32(3, 31));
    format!(
        "module fuzz::b_sl_{id};\n\
         fn transform(xs: Slice<i32>, inout ys: Slice<i32>, m: i32) -> i64 effect(pure) pre(xs.len() == ys.len()) {{\n\
             for i in 0..xs.len() {{\n\
                 let v = xs[i] * m + ({bias});\n\
                 if v > ({thr}) {{ ys[i] = v ^ xs[i]; }} else {{ ys[i] = v - xs[i]; }}\n\
             }}\n\
             return i64(reduce_sum(ys)) * 3 + i64(reduce_max(ys));\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut xs = Slice::<i32>::new({n}u32);\n\
             let mut ys = Slice::<i32>::new({n}u32);\n\
             for i in 0u32..{n}u32 {{ xs[i] = i32(i) * ({seed_b}) + ({seed_a}); ys[i] = i32(i); }}\n\
             return transform(xs, ys, {mul});\n\
         }}\n"
    )
}

fn gen_family_b_buffer_lease(id: usize, rng: &mut Rng) -> String {
    let (n, target_b) = (rng.range_usize(6, 20), rng.range_u32(32, 126));
    let mut pushes = String::new();
    for _ in 0..n {
        let bv = if rng.range_usize(0, 5) == 0 { 58u32 } else { rng.range_u32(10, 126) };
        let _ = writeln!(pushes, "    buf.push({bv}u8);");
    }
    format!(
        "module fuzz::b_buf_{id};\n\
         fn scan(buf: Buffer<u8>) -> i64 effect(pure) pre(buf.len() > 0u32) {{\n\
             let mut h = 2166136261u32;\n\
             let mut hits = 0u32;\n\
             lease(buf) {{\n\
                 for i in 0..buf.len() {{\n\
                     let b = buf[i];\n\
                     h = (h ^ u32(b)) * 16777619u32;\n\
                     if b == {target_b}u8 || b == b':' {{ hits += 1u32; }}\n\
                 }}\n\
             }}\n\
             return i64(h) + i64(hits) * 97 + i64(reduce_sum(buf)) + i64(reduce_max(buf));\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut buf = Buffer::<u8>::with_capacity({n}u32);\n\
         {pushes}    return scan(buf);\n\
         }}\n"
    )
}

// ===========================================================================
// Family C: Flat ADT enum + Exhaustive match + Generics + Lambda-Lifted Closures
// ===========================================================================

fn gen_family_c(id: usize, rng: &mut Rng) -> String {
    match rng.range_usize(0, 3) {
        0 => gen_family_c_adt_generics(id, rng),
        1 => gen_family_c_closures_hof(id, rng),
        _ => gen_family_c_combined(id, rng),
    }
}

fn gen_family_c_adt_generics(id: usize, rng: &mut Rng) -> String {
    let (w_lit, w_dual, w_empty) = (rng.range_i32(2, 17), rng.range_i32(-9, 11), rng.range_i32(-50, 50));
    let (n, a, lo, hi, u) = (rng.range_usize(4, 10), rng.range_i32(-500, 500), rng.range_i32(-200, 0), rng.range_i32(1, 200), rng.range_u32(0, 1000));
    let mut items = String::new();
    for _ in 0..n {
        match rng.range_usize(0, 4) {
            0 => { let _ = writeln!(items, "    ts.push(Item::Lit({}));", rng.range_i32(-400, 400)); }
            1 => { let _ = writeln!(items, "    ts.push(Item::Dual({}, {}));", rng.range_i32(-300, 300), rng.range_i32(-300, 300)); }
            2 => { let _ = writeln!(items, "    ts.push(Item::Tag({}u32));", rng.range_u32(0, 900)); }
            _ => { let _ = writeln!(items, "    ts.push(Item::Empty);"); }
        }
    }
    format!(
        "module fuzz::c_adt_{id};\n\
         struct Pair<A, B> {{ first: A, second: B }}\n\
         enum Item {{ Lit(i32), Dual(i32, i32), Tag(u32), Empty }}\n\
         fn clamp<T>(x: T, lo: T, hi: T) -> T effect(pure) {{ if x < lo {{ return lo; }} if x > hi {{ return hi; }} return x; }}\n\
         fn eval_item(it: Item) -> i64 effect(pure) {{\n\
             return match it {{\n\
                 Item::Lit(v) => i64(v) * ({w_lit}),\n\
                 Item::Dual(a, b) => i64(a) * ({w_dual}) ^ i64(b),\n\
                 Item::Tag(u) => i64(u) + 7,\n\
                 Item::Empty => ({w_empty}),\n\
             }};\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let pr = Pair::<i32, u32> {{ first: clamp({a}, {lo}, {hi}), second: clamp::<u32>({u}u32, 10u32, 500u32) }};\n\
             let mut ts = Table::<Item>::with_capacity({n});\n\
         {items}    let mut acc = i64(pr.first) + i64(pr.second);\n\
             for i in 0..ts.len() {{ acc += eval_item(ts[i]); }}\n\
             return acc;\n\
         }}\n"
    )
}

fn gen_family_c_closures_hof(id: usize, rng: &mut Rng) -> String {
    let (n, scale, bias, thr) = (rng.range_u32(4, 14), rng.range_i32(-9, 11), rng.range_i32(-30, 30), rng.range_i32(-20, 20));
    let (init, start_x, step, off) = (rng.range_i32(-50, 50), rng.range_i32(-40, 40), rng.range_i32(1, 9), rng.range_i32(-25, 25));
    format!(
        "module fuzz::c_cls_{id};\n\
         fn apply2<T>(x: T, f: fn(T) -> T) -> T effect(pure) {{ return f(f(x)); }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let scale = {scale};\n\
             let bias = {bias};\n\
             let t1 = apply2({start_x}, |v| v * scale + bias);\n\
             let mut xs = Slice::<i32>::new({n}u32);\n\
             for i in 0u32..{n}u32 {{ xs[i] = i32(i) * ({step}) + ({off}); }}\n\
             let folded = xs.map(|x| (x * scale) ^ bias).filter(|x| x > ({thr})).reduce({init}, |acc, x| acc + x + bias);\n\
             return i64(t1) * 13 + i64(folded);\n\
         }}\n"
    )
}

fn gen_family_c_combined(id: usize, rng: &mut Rng) -> String {
    let (n, mut_init, k) = (rng.range_usize(4, 9), rng.range_i32(-100, 100), rng.range_i32(2, 9));
    let mut ops = String::new();
    for _ in 0..n {
        match rng.range_usize(0, 4) {
            0 => { let _ = writeln!(ops, "    ops.push(Op::Add({}));", rng.range_i32(-200, 200)); }
            1 => { let _ = writeln!(ops, "    ops.push(Op::Mul({}));", rng.range_i32(-7, 7)); }
            2 => { let _ = writeln!(ops, "    ops.push(Op::Xor({}));", rng.range_i32(-500, 500)); }
            _ => { let _ = writeln!(ops, "    ops.push(Op::Flip);"); }
        }
    }
    format!(
        "module fuzz::c_cmb_{id};\n\
         enum Op {{ Add(i32), Mul(i32), Xor(i32), Flip }}\n\
         fn pick<T>(cond: bool, a: T, b: T) -> T effect(pure) {{ if cond {{ return a; }} return b; }}\n\
         fn apply_op(acc: i32, op: Op) -> i32 effect(pure) {{\n\
             let mut out = acc;\n\
             match op {{\n\
                 Op::Add(k) => {{ out = out + k; }}\n\
                 Op::Mul(k) => {{ out = out * k; }}\n\
                 Op::Xor(k) => {{ out = out ^ k; }}\n\
                 Op::Flip => {{ out = -out; }}\n\
             }}\n\
             return out;\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut ops = Table::<Op>::with_capacity({n});\n\
         {ops}    let mut acc = {mut_init};\n\
             for i in 0..ops.len() {{ acc = apply_op(acc, ops[i]); }}\n\
             let mut xs = Slice::<i32>::new(4u32);\n\
             for i in 0u32..4u32 {{ xs[i] = acc + i32(i) * {k}; }}\n\
             let r = xs.reduce(0, |a, x| pick(x > a, x, a + 1));\n\
             return i64(acc) * 7 + i64(r);\n\
         }}\n"
    )
}

// ===========================================================================
// Family D: `@shader(workgroup = 32|64)` General Compute & Workgroup Reductions
// 4-Way Exact Parity: RefEval == C11 == Wasm32 == WGSL!
// ===========================================================================

fn gen_family_d(id: usize, rng: &mut Rng) -> (String, ShaderEvalSpec) {
    match rng.range_usize(0, 5) {
        0 => gen_family_d_elemwise_i32(id, rng),
        1 => gen_family_d_elemwise_u32(id, rng),
        2 => gen_family_d_table_fused(id, rng),
        3 => gen_family_d_workgroup_reduce(id, rng),
        _ => gen_family_d_stencil_or_atomic(id, rng),
    }
}

fn gen_family_d_elemwise_i32(id: usize, rng: &mut Rng) -> (String, ShaderEvalSpec) {
    let wg = if rng.coin() { 64u32 } else { 32u32 };
    let len = rng.range_u32(wg + 1, wg + 25);
    let (a, b, mask, thr) = (rng.range_i32(-19, 23), rng.range_i32(-100, 100), rng.range_i32(1, 1023), rng.range_i32(-50, 50));
    let (steps, x_mul, x_off, y_off) = (rng.range_u32(1, 4), rng.range_i32(2, 13), rng.range_i32(-80, 80), rng.range_i32(-40, 40));
    let xs: Vec<i32> = (0..len).map(|i| (i as i32).wrapping_mul(x_mul).wrapping_add(x_off)).collect();
    let ys: Vec<i32> = (0..len).map(|i| (i as i32).wrapping_add(y_off)).collect();
    let src = format!(
        "module fuzz::d_i32_{id};\n\
         fn h_step(v: i32, m: i32, steps: u32) -> i32 effect(pure) {{\n\
             let mut acc = v;\n\
             let mut k = 0u32;\n\
             while k < steps {{ acc = (acc * 3) ^ (m + i32(k)); k += 1u32; }}\n\
             return acc;\n\
         }}\n\
         @shader(workgroup = {wg})\n\
         fn k_main(xs: Slice<i32>, inout ys: Slice<i32>, a: i32, b: i32, mask: i32, steps: u32) -> void effect(pure) pre(xs.len() == ys.len()) {{\n\
             for i in 0..xs.len() {{\n\
                 let mut v = xs[i] * a + b;\n\
                 if v > ({thr}) {{ v = h_step(v, mask, steps); }} else {{ v = (v ^ ys[i]) + mask; }}\n\
                 ys[i] = v;\n\
             }}\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut xs = Slice::<i32>::new({len}u32);\n\
             let mut ys = Slice::<i32>::new({len}u32);\n\
             for i in 0u32..{len}u32 {{ xs[i] = i32(i) * ({x_mul}) + ({x_off}); ys[i] = i32(i) + ({y_off}); }}\n\
             k_main(xs, ys, {a}, {b}, {mask}, {steps}u32);\n\
             return i64(reduce_sum(ys));\n\
         }}\n"
    );
    let spec = ShaderEvalSpec {
        kernel_name: "k_main".into(), workgroup_size: wg, num_workgroups: len.div_ceil(wg), elem_len: len,
        storage_inputs: vec![(0, WgslBufferData::I32(xs)), (1, WgslBufferData::I32(ys))],
        uniform_binding: 2,
        uniform_args: vec![("a".into(), UniformValue::I32(a)), ("b".into(), UniformValue::I32(b)), ("mask".into(), UniformValue::I32(mask)), ("steps".into(), UniformValue::U32(steps))],
        check_mode: ShaderCheckMode::WrapSumI32Binding(1),
    };
    (src, spec)
}

fn gen_family_d_elemwise_u32(id: usize, rng: &mut Rng) -> (String, ShaderEvalSpec) {
    let wg = if rng.coin() { 64u32 } else { 32u32 };
    let (len, mul, salt, sh, x_step) = (rng.range_u32(wg + 1, wg + 21), rng.range_u32(3, 997), rng.range_u32(1, 65535), rng.range_u32(1, 7), rng.range_u32(5, 41));
    let xs: Vec<u32> = (0..len).map(|i| i.wrapping_mul(x_step).wrapping_add(salt)).collect();
    let ys: Vec<u32> = (0..len).map(|i| i ^ 0x5Au32).collect();
    let src = format!(
        "module fuzz::d_u32_{id};\n\
         @shader(workgroup = {wg})\n\
         fn k_main(xs: Slice<u32>, inout ys: Slice<u32>, mul: u32, salt: u32) -> void effect(pure) pre(xs.len() == ys.len()) {{\n\
             for i in 0..xs.len() {{\n\
                 let mut v = (xs[i] * mul) ^ salt;\n\
                 if (v & 1u32) == 0u32 {{ v = (v << {sh}u32) ^ ys[i]; }} else {{ v = (v >> {sh}u32) + ys[i]; }}\n\
                 ys[i] = v;\n\
             }}\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut xs = Slice::<u32>::new({len}u32);\n\
             let mut ys = Slice::<u32>::new({len}u32);\n\
             for i in 0u32..{len}u32 {{ xs[i] = i * {x_step}u32 + {salt}u32; ys[i] = i ^ 90u32; }}\n\
             k_main(xs, ys, {mul}u32, {salt}u32);\n\
             return i64(reduce_sum(ys));\n\
         }}\n"
    );
    let spec = ShaderEvalSpec {
        kernel_name: "k_main".into(), workgroup_size: wg, num_workgroups: len.div_ceil(wg), elem_len: len,
        storage_inputs: vec![(0, WgslBufferData::U32(xs)), (1, WgslBufferData::U32(ys))],
        uniform_binding: 2,
        uniform_args: vec![("mul".into(), UniformValue::U32(mul)), ("salt".into(), UniformValue::U32(salt))],
        check_mode: ShaderCheckMode::WrapSumU32Binding(1),
    };
    (src, spec)
}

fn gen_family_d_table_fused(id: usize, rng: &mut Rng) -> (String, ShaderEvalSpec) {
    let wg = if rng.coin() { 64u32 } else { 32u32 };
    let (len, k, bias) = (rng.range_u32(wg + 2, wg + 22), rng.range_i32(-11, 13), rng.range_i32(-40, 40));
    let is_sum = rng.coin();
    let (red_fn, red_op) = if is_sum { ("reduce_sum", ReduceOp::Sum) } else { ("reduce_max", ReduceOp::Max) };
    let (a_step, b_step) = (rng.range_i32(-7, 9), rng.range_i32(-5, 7));
    let col_a: Vec<i32> = (0..len).map(|i| (i as i32).wrapping_mul(a_step).wrapping_sub(25)).collect();
    let col_b: Vec<i32> = (0..len).map(|i| (i as i32).wrapping_mul(b_step).wrapping_add(11)).collect();
    let num_wg = len.div_ceil(wg);
    let src = format!(
        "module fuzz::d_tbl_{id};\n\
         struct Cell {{ a: i32, b: i32 }}\n\
         @shader(workgroup = {wg})\n\
         fn k_main(inout cs: Table<Cell>, k: i32, bias: i32) -> i32 effect(pure) {{\n\
             for i in 0..cs.len() {{ cs.a[i] = cs.a[i] + cs.b[i] * k + bias; }}\n\
             return {red_fn}(cs.a);\n\
         }}\n\
         fn entry() -> i64 effect(pure) {{\n\
             let mut cs = Table::<Cell>::with_capacity({len}u32);\n\
             for i in 0u32..{len}u32 {{ cs.push(Cell {{ a: i32(i) * ({a_step}) - 25, b: i32(i) * ({b_step}) + 11 }}); }}\n\
             return i64(k_main(cs, {k}, {bias}));\n\
         }}\n"
    );
    let spec = ShaderEvalSpec {
        kernel_name: "k_main".into(), workgroup_size: wg, num_workgroups: num_wg, elem_len: len,
        storage_inputs: vec![(0, WgslBufferData::I32(col_a)), (1, WgslBufferData::I32(col_b)), (2, WgslBufferData::I32(vec![0; num_wg as usize]))],
        uniform_binding: 3,
        uniform_args: vec![("k".into(), UniformValue::I32(k)), ("bias".into(), UniformValue::I32(bias))],
        check_mode: ShaderCheckMode::FinalizeReduce { binding_id: 2, op: red_op, is_signed: true },
    };
    (src, spec)
}

fn gen_family_d_workgroup_reduce(id: usize, rng: &mut Rng) -> (String, ShaderEvalSpec) {
    let wg = if rng.coin() { 64u32 } else { 32u32 };
    let len = rng.range_u32(wg + 3, wg * 2 + 17);
    let num_wg = len.div_ceil(wg);
    let (is_signed, is_sum) = (rng.coin(), rng.coin());
    let (red_fn, red_op) = if is_sum { ("reduce_sum", ReduceOp::Sum) } else { ("reduce_max", ReduceOp::Max) };
    if is_signed {
        let base = if !is_sum && rng.coin() { -9000 } else { rng.range_i32(-500, 200) };
        let (step, mod_k) = (rng.range_i32(3, 53), rng.range_i32(17, 199));
        let xs: Vec<i32> = (0..len).map(|i| base + (((i as i32) * step) % mod_k)).collect();
        let src = format!(
            "module fuzz::d_red_{id};\n\
             @shader(workgroup = {wg})\n\
             fn k_main(xs: Slice<i32>) -> i32 effect(pure) {{ return {red_fn}(xs); }}\n\
             fn entry() -> i64 effect(pure) {{\n\
                 let mut xs = Slice::<i32>::new({len}u32);\n\
                 for i in 0u32..{len}u32 {{ xs[i] = ({base}) + ((i32(i) * {step}) % {mod_k}); }}\n\
                 return i64(k_main(xs));\n\
             }}\n"
        );
        let spec = ShaderEvalSpec {
            kernel_name: "k_main".into(), workgroup_size: wg, num_workgroups: num_wg, elem_len: len,
            storage_inputs: vec![(0, WgslBufferData::I32(xs)), (1, WgslBufferData::I32(vec![0; num_wg as usize]))],
            uniform_binding: 2, uniform_args: vec![],
            check_mode: ShaderCheckMode::FinalizeReduce { binding_id: 1, op: red_op, is_signed: true },
        };
        (src, spec)
    } else {
        let (base, step, mod_k) = (rng.range_u32(1, 500), rng.range_u32(5, 73), rng.range_u32(23, 251));
        let xs: Vec<u32> = (0..len).map(|i| base + ((i * step) % mod_k)).collect();
        let src = format!(
            "module fuzz::d_red_{id};\n\
             @shader(workgroup = {wg})\n\
             fn k_main(xs: Slice<u32>) -> u32 effect(pure) {{ return {red_fn}(xs); }}\n\
             fn entry() -> i64 effect(pure) {{\n\
                 let mut xs = Slice::<u32>::new({len}u32);\n\
                 for i in 0u32..{len}u32 {{ xs[i] = {base}u32 + ((i * {step}u32) % {mod_k}u32); }}\n\
                 return i64(k_main(xs));\n\
             }}\n"
        );
        let spec = ShaderEvalSpec {
            kernel_name: "k_main".into(), workgroup_size: wg, num_workgroups: num_wg, elem_len: len,
            storage_inputs: vec![(0, WgslBufferData::U32(xs)), (1, WgslBufferData::U32(vec![0; num_wg as usize]))],
            uniform_binding: 2, uniform_args: vec![],
            check_mode: ShaderCheckMode::FinalizeReduce { binding_id: 1, op: red_op, is_signed: false },
        };
        (src, spec)
    }
}

fn gen_family_d_stencil_or_atomic(id: usize, rng: &mut Rng) -> (String, ShaderEvalSpec) {
    if rng.coin() {
        let wg = 64u32;
        let (len, w0, w1, w2, sent) = (rng.range_u32(66, 86), rng.range_i32(-5, 7), rng.range_i32(1, 9), rng.range_i32(-5, 7), rng.range_i32(-30, 30));
        let xs: Vec<i32> = (0..len).map(|i| (i as i32) * (i as i32) - 40).collect();
        let ys: Vec<i32> = vec![sent; len as usize];
        let src = format!(
            "module fuzz::d_st_{id};\n\
             @shader(workgroup = {wg})\n\
             fn k_main(xs: Slice<i32>, inout ys: Slice<i32>, w0: i32, w1: i32, w2: i32) -> void effect(pure) pre(xs.len() >= 2u32) pre(xs.len() == ys.len()) {{\n\
                 for i in 1u32..(xs.len() - 1u32) {{ ys[i] = w0 * xs[i - 1u32] + w1 * xs[i] + w2 * xs[i + 1u32]; }}\n\
             }}\n\
             fn entry() -> i64 effect(pure) {{\n\
                 let mut xs = Slice::<i32>::new({len}u32);\n\
                 let mut ys = Slice::<i32>::new({len}u32);\n\
                 for i in 0u32..{len}u32 {{ xs[i] = i32(i) * i32(i) - 40; ys[i] = ({sent}); }}\n\
                 k_main(xs, ys, {w0}, {w1}, {w2});\n\
                 return i64(reduce_sum(ys));\n\
             }}\n"
        );
        let spec = ShaderEvalSpec {
            kernel_name: "k_main".into(), workgroup_size: wg, num_workgroups: len.div_ceil(wg), elem_len: len,
            storage_inputs: vec![(0, WgslBufferData::I32(xs)), (1, WgslBufferData::I32(ys))],
            uniform_binding: 2,
            uniform_args: vec![("w0".into(), UniformValue::I32(w0)), ("w1".into(), UniformValue::I32(w1)), ("w2".into(), UniformValue::I32(w2))],
            check_mode: ShaderCheckMode::WrapSumI32Binding(1),
        };
        (src, spec)
    } else {
        let (init, n, mul) = (rng.range_u32(1, 500), rng.range_u32(3, 18), rng.range_u32(1, 13));
        let src = format!(
            "module fuzz::d_at_{id};\n\
             @shader(workgroup = 64)\n\
             fn k_main(inout sh: SharedSlice<u32>, n: u32, init: u32, mul: u32) -> u32 effect(pure) {{\n\
                 sh.atomic_store(0u32, init);\n\
                 for i in 0..n {{ let _old = sh.atomic_add(0u32, i * mul + 1u32); }}\n\
                 return sh.atomic_load(0u32);\n\
             }}\n\
             fn entry() -> i64 effect(pure) {{\n\
                 let mut sh = SharedSlice::<u32>::new(4u32);\n\
                 return i64(k_main(sh, {n}u32, {init}u32, {mul}u32));\n\
             }}\n"
        );
        let spec = ShaderEvalSpec {
            kernel_name: "k_main".into(), workgroup_size: 64, num_workgroups: 1, elem_len: 4,
            storage_inputs: vec![(0, WgslBufferData::U32(vec![0; 4])), (1, WgslBufferData::U32(vec![0; 1]))],
            uniform_binding: 2,
            uniform_args: vec![("n".into(), UniformValue::U32(n)), ("init".into(), UniformValue::U32(init)), ("mul".into(), UniformValue::U32(mul))],
            check_mode: ShaderCheckMode::ScalarReturnU32(1),
        };
        (src, spec)
    }
}
