// SPDX-License-Identifier: Apache-2.0
//! General `PTX_RTX3090 == RefEval` Differential Oracle Workloads (13 diverse `.vuro`
//! shaders) and RTX 3090 Roofline Benchmark `.vuro` Kernels (`GPU-006`).
//!
//! Zero hardcoded templates: every `.vuro` kernel is compiled through `emit_ptx` and
//! evaluated against `vuro_v15_unified::RefEval` for ground-truth parity verification.

use vuro_v15_unified::{
    compile_source, EvalConfig, IntMode, ReduceOp, RefEval, TableVal, Value,
};

#[derive(Debug, Clone)]
pub struct SplitMix64(u64);

impl SplitMix64 {
    pub fn new(seed: u64) -> Self { Self(seed) }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn next_u32(&mut self) -> u32 { (self.next_u64() >> 32) as u32 }
    pub fn range_u32(&mut self, lo: u32, hi_excl: u32) -> u32 { lo + (self.next_u32() % (hi_excl - lo)) }
    pub fn range_i32(&mut self, lo: i32, hi_incl: i32) -> i32 {
        let span = (hi_incl as i64 - lo as i64 + 1) as u64;
        (lo as i64 + (self.next_u64() % span) as i64) as i32
    }
    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)) * (hi - lo)
    }
    pub fn next_bool(&mut self) -> bool { (self.next_u64() & 1) == 1 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkloadCategory {
    AutoSoaParticles,
    AxpyClamp,
    PolyLoopHelper,
    IntBitwiseMatch,
    TableRowSroa,
    WarpReduceF32,
    WarpReduceInt,
    FusedSoaReduce,
    InteriorStencil,
    SharedAtomics,
}

impl WorkloadCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AutoSoaParticles => "AutoSoaParticles",
            Self::AxpyClamp => "AxpyClamp",
            Self::PolyLoopHelper => "PolyLoopHelper",
            Self::IntBitwiseMatch => "IntBitwiseMatch",
            Self::TableRowSroa => "TableRowSroa",
            Self::WarpReduceF32 => "WarpReduceF32",
            Self::WarpReduceInt => "WarpReduceInt",
            Self::FusedSoaReduce => "FusedSoaReduce",
            Self::InteriorStencil => "InteriorStencil",
            Self::SharedAtomics => "SharedAtomics",
        }
    }
}

#[derive(Debug, Clone)]
pub enum KernelArg {
    SliceF32 { name: String, data: Vec<f32> },
    SliceI32 { name: String, data: Vec<i32> },
    SliceU32 { name: String, data: Vec<u32> },
    SharedU32 { name: String, data: Vec<u32> },
    TableF32 { name: String, struct_name: String, col_paths: Vec<String>, cols: Vec<Vec<f32>> },
    TableI32 { name: String, struct_name: String, col_paths: Vec<String>, cols: Vec<Vec<i32>> },
    ScalarF32 { name: String, val: f32 },
    ScalarI32 { name: String, val: i32 },
    ScalarU32 { name: String, val: u32 },
    ScalarBool { name: String, val: bool },
}

impl KernelArg {
    pub fn name(&self) -> &str {
        match self {
            Self::SliceF32 { name, .. }
            | Self::SliceI32 { name, .. }
            | Self::SliceU32 { name, .. }
            | Self::SharedU32 { name, .. }
            | Self::TableF32 { name, .. }
            | Self::TableI32 { name, .. }
            | Self::ScalarF32 { name, .. }
            | Self::ScalarI32 { name, .. }
            | Self::ScalarU32 { name, .. }
            | Self::ScalarBool { name, .. } => name,
        }
    }

    pub fn to_ref_value(&self) -> Value {
        match self {
            Self::SliceF32 { data, .. } => Value::Slice(data.iter().copied().map(Value::F32).collect()),
            Self::SliceI32 { data, .. } => Value::Slice(data.iter().copied().map(Value::I32).collect()),
            Self::SliceU32 { data, .. } => Value::Slice(data.iter().copied().map(Value::U32).collect()),
            Self::SharedU32 { data, .. } => Value::SharedSlice(data.iter().copied().map(Value::U32).collect()),
            Self::TableF32 { struct_name, col_paths, cols, .. } => Value::Table(TableVal {
                struct_name: struct_name.clone(),
                col_paths: col_paths.clone(),
                columns: cols.iter().map(|c| c.iter().copied().map(Value::F32).collect()).collect(),
                len: cols.first().map_or(0, Vec::len),
            }),
            Self::TableI32 { struct_name, col_paths, cols, .. } => Value::Table(TableVal {
                struct_name: struct_name.clone(),
                col_paths: col_paths.clone(),
                columns: cols.iter().map(|c| c.iter().copied().map(Value::I32).collect()).collect(),
                len: cols.first().map_or(0, Vec::len),
            }),
            Self::ScalarF32 { val, .. } => Value::F32(*val),
            Self::ScalarI32 { val, .. } => Value::I32(*val),
            Self::ScalarU32 { val, .. } => Value::U32(*val),
            Self::ScalarBool { val, .. } => Value::Bool(*val),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkloadSpec {
    pub name: String,
    pub category: WorkloadCategory,
    pub vuro_source: String,
    pub entry_point: String,
    pub len: u32,
    pub grid_override: Option<u32>,
    pub args: Vec<KernelArg>,
    pub f32_abs_tol: f32,
    pub f32_rel_tol: f32,
}

#[derive(Debug, Clone)]
pub struct RefExpected {
    pub ret_val: Value,
    pub inout_outs: Vec<(String, Value)>,
}

pub fn eval_workload_ref(spec: &WorkloadSpec) -> Result<RefExpected, String> {
    let hir = compile_source(&spec.vuro_source).map_err(|ds| format!("RefEval frontend failed: {ds:?}"))?;
    let mut ev = RefEval::new(&hir, EvalConfig { step_budget: 250_000_000, int_mode: IntMode::Wrapping });
    let args = spec.args.iter().map(KernelArg::to_ref_value).collect();
    let res = ev.call(&spec.entry_point, args).map_err(|e| format!("RefEval error: {e}"))?;
    Ok(RefExpected { ret_val: res.value, inout_outs: res.inout_outs })
}

pub fn finalize_reduce_f32(op: ReduceOp, partials: &[f32]) -> f32 {
    match op {
        ReduceOp::Sum => partials.iter().copied().fold(0.0_f32, |a, b| a + b),
        ReduceOp::Max => partials.iter().copied().fold(f32::NEG_INFINITY, f32::max),
    }
}

pub fn finalize_reduce_i32(op: ReduceOp, partials: &[i32]) -> i32 {
    match op {
        ReduceOp::Sum => partials.iter().copied().fold(0_i32, i32::wrapping_add),
        ReduceOp::Max => partials.iter().copied().fold(i32::MIN, i32::max),
    }
}

pub fn finalize_reduce_u32(op: ReduceOp, partials: &[u32]) -> u32 {
    match op {
        ReduceOp::Sum => partials.iter().copied().fold(0_u32, u32::wrapping_add),
        ReduceOp::Max => partials.iter().copied().fold(0_u32, u32::max),
    }
}

/// Build the 13 diverse `.vuro` workloads for live `PTX_RTX3090 == RefEval` verification.
pub fn build_oracle_suite(seed: u64) -> Vec<WorkloadSpec> {
    let mut r = SplitMix64::new(seed);
    vec![
        make_particles(&mut r, "soa_particles_7col_n65", 65, 64, 0),
        make_particles(&mut r, "soa_particles_7col_n4099", 4099, 256, 1),
        make_axpy_clamp(&mut r, "axpy_clamp_f32_n2049", 2049, 128),
        make_poly_loop_helper(&mut r, "piecewise_poly_while_helper_n513", 513, 64),
        make_int_bitwise_match(&mut r, "int_bitwise_match_helper_n1027", 1027, 128),
        make_table_row_sroa(&mut r, "table_row_sroa_inout_n263", 263, 64),
        make_reduce_f32(&mut r, "reduce_sum_f32_n4099_wg256", "reduce_sum", 4099, 256, Some(8), (-0.25, 0.35)),
        make_reduce_i32(&mut r, "reduce_sum_i32_n2053_wg128", "reduce_sum", 2053, 128, false),
        make_reduce_i32(&mut r, "reduce_max_i32_all_neg_n773_wg64", "reduce_max", 773, 64, true),
        make_reduce_f32(&mut r, "reduce_max_f32_all_neg_n517_wg32", "reduce_max", 517, 32, None, (-9000.0, -0.125)),
        make_fused_soa_reduce(&mut r, "fused_soa_update_reduce_sum_f32_n1029", 1029, 128),
        make_interior_stencil(&mut r, "interior_1d_stencil_n2048", 2048, 64),
        make_shared_atomic_hist(&mut r, "shared_atomic_hist_u32_n4096", 4096, 32, 128),
    ]
}

#[derive(Debug, Clone)]
pub struct BenchKernelSpec {
    pub name: String,
    pub entry_point: String,
    pub vuro_source: String,
    pub workgroup_size: u32,
}

/// Build the 3 real `.vuro` Roofline benchmark kernels compiled dynamically to `sm_86` PTX (`0` `nvcc`).
pub fn build_benchmark_suite() -> Vec<BenchKernelSpec> {
    vec![
        BenchKernelSpec {
            name: "particles_soa_7col".into(),
            entry_point: "step_particles".into(),
            workgroup_size: 256,
            vuro_source: r#"
module bench::particles_soa_7col;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
@shader(workgroup = 256)
fn step_particles(inout ps: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {
    for i in 0..ps.len() {
        let inv_m = 1.0f32 / ps.mass[i];
        ps.vel.x[i] = ps.vel.x[i] * damping;
        ps.vel.y[i] = (ps.vel.y[i] - 9.81f32 * inv_m * dt) * damping;
        ps.vel.z[i] = ps.vel.z[i] * damping;
        ps.pos.x[i] = ps.pos.x[i] + ps.vel.x[i] * dt;
        ps.pos.y[i] = ps.pos.y[i] + ps.vel.y[i] * dt;
        ps.pos.z[i] = ps.pos.z[i] + ps.vel.z[i] * dt;
    }
}
"#
            .into(),
        },
        BenchKernelSpec {
            name: "axpy_clamp".into(),
            entry_point: "axpy_clamp".into(),
            workgroup_size: 256,
            vuro_source: r#"
module bench::axpy_clamp;
@shader(workgroup = 256)
@fast_math
fn axpy_clamp(a: f32, b: f32, lo: f32, hi: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) {
    for i in 0..x.len() {
        let mut v = a * x[i] + y[i] + b;
        if v < lo { v = lo; } else { if v > hi { v = hi; } }
        y[i] = v;
    }
}
"#
            .into(),
        },
        BenchKernelSpec {
            name: "reduce_sum_f32".into(),
            entry_point: "sum_all".into(),
            workgroup_size: 256,
            vuro_source: r#"
module bench::reduce_sum_f32;
@shader(workgroup = 256)
fn sum_all(xs: Slice<f32>) -> f32 effect(pure) {
    return reduce_sum(xs);
}
"#
            .into(),
        },
    ]
}

fn make_particles(rng: &mut SplitMix64, name: &str, n: u32, wg: u32, v: usize) -> WorkloadSpec {
    let grav = rng.range_f32(-12.0, -2.0);
    let src = format!(
        "module ptx::particles_{v};\nstruct Vec3 {{ x: f32, y: f32, z: f32 }}\nstruct Particle {{ pos: Vec3, vel: Vec3, mass: f32 }}\n\
         @shader(workgroup = {wg})\nfn integrate_particles(inout ps: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {{\n\
         for i in 0..ps.len() {{\n  let inv_m = 1.0f32 / ps.mass[i];\n  ps.vel.x[i] = ps.vel.x[i] * damping;\n\
         ps.vel.y[i] = (ps.vel.y[i] + ({grav:.4}f32) * inv_m * dt) * damping;\n  ps.vel.z[i] = ps.vel.z[i] * damping;\n\
         ps.pos.x[i] = ps.pos.x[i] + ps.vel.x[i] * dt;\n  ps[i].pos.y += ps[i].vel.y * dt;\n  ps.pos.z[i] = ps.pos.z[i] + ps.vel.z[i] * dt;\n}}\n}}"
    );
    let mut cols: Vec<Vec<f32>> = (0..7).map(|_| Vec::with_capacity(n as usize)).collect();
    for _ in 0..n {
        for c in cols.iter_mut().take(3) { c.push(rng.range_f32(-50.0, 50.0)); }
        for c in cols.iter_mut().skip(3).take(3) { c.push(rng.range_f32(-5.0, 5.0)); }
        cols[6].push(rng.range_f32(0.5, 10.0));
    }
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::AutoSoaParticles,
        vuro_source: src,
        entry_point: "integrate_particles".into(),
        len: n,
        grid_override: None,
        args: vec![
            KernelArg::TableF32 {
                name: "ps".into(),
                struct_name: "Particle".into(),
                col_paths: ["pos.x", "pos.y", "pos.z", "vel.x", "vel.y", "vel.z", "mass"]
                    .iter()
                    .map(|s| (*s).into())
                    .collect(),
                cols,
            },
            KernelArg::ScalarF32 { name: "dt".into(), val: rng.range_f32(0.004, 0.032) },
            KernelArg::ScalarF32 { name: "damping".into(), val: rng.range_f32(0.92, 0.995) },
        ],
        f32_abs_tol: 1e-4,
        f32_rel_tol: 1e-5,
    }
}

fn make_axpy_clamp(rng: &mut SplitMix64, name: &str, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module ptx::axpy;\n@shader(workgroup = {wg})\n@fast_math\n\
         fn axpy_clamp(a: f32, b: f32, lo: f32, hi: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) {{\n\
         for i in 0..x.len() {{ let mut v = a * x[i] + y[i] + b; if v < lo {{ v = lo; }} else {{ if v > hi {{ v = hi; }} }} y[i] = v; }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-8.0, 8.0)).collect();
    let ys = (0..n).map(|_| rng.range_f32(-8.0, 8.0)).collect();
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::AxpyClamp,
        vuro_source: src,
        entry_point: "axpy_clamp".into(),
        len: n,
        grid_override: None,
        args: vec![
            KernelArg::ScalarF32 { name: "a".into(), val: 1.75 },
            KernelArg::ScalarF32 { name: "b".into(), val: -0.5 },
            KernelArg::ScalarF32 { name: "lo".into(), val: -10.0 },
            KernelArg::ScalarF32 { name: "hi".into(), val: 10.0 },
            KernelArg::SliceF32 { name: "x".into(), data: xs },
            KernelArg::SliceF32 { name: "y".into(), data: ys },
        ],
        f32_abs_tol: 1e-4,
        f32_rel_tol: 1e-5,
    }
}

fn make_poly_loop_helper(rng: &mut SplitMix64, name: &str, n: u32, wg: u32) -> WorkloadSpec {
    let (c0, c1, c2) = (rng.range_f32(-1.2, 1.2), rng.range_f32(0.3, 1.5), rng.range_f32(-0.8, 0.8));
    let src = format!(
        "module ptx::poly_loop;\nfn clamp_v<T>(x: T, lo: T, hi: T) -> T effect(pure) {{ if x < lo {{ return lo; }} if x > hi {{ return hi; }} return x; }}\n\
         fn poly_iter(x: f32, iters: u32) -> f32 effect(pure) {{ let mut acc = ({c0:.4}f32); let mut k = 0u32; while k < iters {{ acc = acc * x * 0.5f32 + ({c1:.4}f32) + f32(k) * 0.125f32; k += 1u32; }} return acc; }}\n\
         @shader(workgroup = {wg})\nfn eval_poly(xs: Slice<f32>, ys: Slice<f32>, inout out: Slice<f32>, scale: f32, steps: u32) -> void effect(pure) {{\n\
         for i in 0..xs.len() {{ let v = xs[i] * scale + ys[i] * ({c2:.4}f32); let mut r = 0.0f32;\n\
         if v >= 0.0f32 {{ r = poly_iter(v, steps); }} else {{ let mut s = 0.0f32; for j in 0..3u32 {{ s += (v - f32(j) * 0.25f32) * ({c1:.4}f32); }} r = -s + ys[i]; }}\n\
         out[i] = clamp_v(r, -15.0f32, 15.0f32); }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-2.0, 2.0)).collect();
    let ys = (0..n).map(|_| rng.range_f32(-1.5, 1.5)).collect();
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::PolyLoopHelper,
        vuro_source: src,
        entry_point: "eval_poly".into(),
        len: n,
        grid_override: None,
        args: vec![
            KernelArg::SliceF32 { name: "xs".into(), data: xs },
            KernelArg::SliceF32 { name: "ys".into(), data: ys },
            KernelArg::SliceF32 { name: "out".into(), data: vec![0.0; n as usize] },
            KernelArg::ScalarF32 { name: "scale".into(), val: 1.125 },
            KernelArg::ScalarU32 { name: "steps".into(), val: 4 },
        ],
        f32_abs_tol: 1e-4,
        f32_rel_tol: 1e-5,
    }
}

fn make_int_bitwise_match(rng: &mut SplitMix64, name: &str, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module ptx::int_match;\nfn mix_i32(x: i32, bias: i32) -> i32 effect(pure) {{ let a = x * 37 + bias; return (a ^ 211) + (x >> 3); }}\n\
         @shader(workgroup = {wg})\nfn int_xform(xs: Slice<i32>, inout out: Slice<i32>, bias: i32, mode: i32) -> void effect(pure) {{\n\
         for i in 0..xs.len() {{ let m = mix_i32(xs[i], bias); out[i] = match mode {{ 0 => m + xs[i], 1 => m - xs[i], 2 => (m ^ 137) + 19, _ => m * 3 - 7 }}; }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_i32(-50_000, 50_000)).collect();
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::IntBitwiseMatch,
        vuro_source: src,
        entry_point: "int_xform".into(),
        len: n,
        grid_override: None,
        args: vec![
            KernelArg::SliceI32 { name: "xs".into(), data: xs },
            KernelArg::SliceI32 { name: "out".into(), data: vec![0; n as usize] },
            KernelArg::ScalarI32 { name: "bias".into(), val: -317 },
            KernelArg::ScalarI32 { name: "mode".into(), val: 2 },
        ],
        f32_abs_tol: 0.0,
        f32_rel_tol: 0.0,
    }
}

fn make_table_row_sroa(rng: &mut SplitMix64, name: &str, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module ptx::row_sroa;\nstruct Point2 {{ x: f32, y: f32 }}\nfn bump(inout v: f32, d: f32) -> void effect(pure) {{ v += d; }}\n\
         @shader(workgroup = {wg})\nfn shift_rows(inout pts: Table<Point2>, dx: f32, flip_y: bool, mode: i32) -> void effect(pure) {{\n\
         for i in 0..pts.len() {{ let p = pts[i]; let mut nx = p.x; bump(nx, dx);\n\
         let s = match mode {{ 0 => 1.0f32, 1 => -1.0f32, _ => 2.0f32 }};\n\
         let ny = if flip_y {{ -p.y * s }} else {{ p.y * s }}; pts[i] = Point2 {{ x: nx, y: ny }}; }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-20.0, 20.0)).collect();
    let ys = (0..n).map(|_| rng.range_f32(-20.0, 20.0)).collect();
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::TableRowSroa,
        vuro_source: src,
        entry_point: "shift_rows".into(),
        len: n,
        grid_override: None,
        args: vec![
            KernelArg::TableF32 {
                name: "pts".into(),
                struct_name: "Point2".into(),
                col_paths: vec!["x".into(), "y".into()],
                cols: vec![xs, ys],
            },
            KernelArg::ScalarF32 { name: "dx".into(), val: 2.25 },
            KernelArg::ScalarBool { name: "flip_y".into(), val: rng.next_bool() },
            KernelArg::ScalarI32 { name: "mode".into(), val: 1 },
        ],
        f32_abs_tol: 1e-5,
        f32_rel_tol: 1e-5,
    }
}

fn make_reduce_f32(
    rng: &mut SplitMix64,
    name: &str,
    op: &str,
    n: u32,
    wg: u32,
    grid_ov: Option<u32>,
    range: (f32, f32),
) -> WorkloadSpec {
    let src = format!(
        "module ptx::{name};\n@shader(workgroup = {wg})\nfn red_f32(xs: Slice<f32>) -> f32 effect(pure) {{ return {op}(xs); }}"
    );
    let xs = (0..n).map(|_| rng.range_f32(range.0, range.1)).collect();
    let tol = if op == "reduce_max" { (0.0, 0.0) } else { (1e-3, 1e-4) };
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::WarpReduceF32,
        vuro_source: src,
        entry_point: "red_f32".into(),
        len: n,
        grid_override: grid_ov,
        args: vec![KernelArg::SliceF32 { name: "xs".into(), data: xs }],
        f32_abs_tol: tol.0,
        f32_rel_tol: tol.1,
    }
}

fn make_reduce_i32(rng: &mut SplitMix64, name: &str, op: &str, n: u32, wg: u32, all_neg: bool) -> WorkloadSpec {
    let src = format!(
        "module ptx::{name};\n@shader(workgroup = {wg})\nfn red_i32(xs: Slice<i32>) -> i32 effect(pure) {{ let r = {op}(xs); return r; }}"
    );
    let xs = if all_neg {
        (0..n).map(|_| rng.range_i32(-900_000, -19)).collect()
    } else {
        (0..n).map(|_| rng.range_i32(-25_000, 25_000)).collect()
    };
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::WarpReduceInt,
        vuro_source: src,
        entry_point: "red_i32".into(),
        len: n,
        grid_override: Some(6),
        args: vec![KernelArg::SliceI32 { name: "xs".into(), data: xs }],
        f32_abs_tol: 0.0,
        f32_rel_tol: 0.0,
    }
}

fn make_fused_soa_reduce(rng: &mut SplitMix64, name: &str, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module ptx::fused_soa;\nstruct Body {{ x: f32, vx: f32, drag: f32 }}\n\
         @shader(workgroup = {wg})\nfn advance_and_sum(inout bs: Table<Body>, dt: f32) -> f32 effect(pure) {{\n\
         for i in 0..bs.len() {{ bs.vx[i] = bs.vx[i] * bs.drag[i]; bs.x[i] = bs.x[i] + bs.vx[i] * dt; }}\nreturn reduce_sum(bs.x);\n}}"
    );
    let cols = vec![
        (0..n).map(|_| rng.range_f32(-0.5, 0.5)).collect(),
        (0..n).map(|_| rng.range_f32(-0.25, 0.25)).collect(),
        (0..n).map(|_| rng.range_f32(0.9, 0.99)).collect(),
    ];
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::FusedSoaReduce,
        vuro_source: src,
        entry_point: "advance_and_sum".into(),
        len: n,
        grid_override: Some(8),
        args: vec![
            KernelArg::TableF32 {
                name: "bs".into(),
                struct_name: "Body".into(),
                col_paths: vec!["x".into(), "vx".into(), "drag".into()],
                cols,
            },
            KernelArg::ScalarF32 { name: "dt".into(), val: 0.125 },
        ],
        f32_abs_tol: 1e-3,
        f32_rel_tol: 1e-4,
    }
}

fn make_interior_stencil(rng: &mut SplitMix64, name: &str, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module ptx::stencil1d;\n@shader(workgroup = {wg})\n\
         fn blur1d(xs: Slice<f32>, inout ys: Slice<f32>) -> void effect(pure) pre(xs.len() >= 2u32) pre(xs.len() == ys.len()) {{\n\
         for i in 1u32..(xs.len() - 1u32) {{ ys[i] = 0.25f32 * xs[i - 1u32] + 0.5f32 * xs[i] + 0.25f32 * xs[i + 1u32]; }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-10.0, 10.0)).collect();
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::InteriorStencil,
        vuro_source: src,
        entry_point: "blur1d".into(),
        len: n,
        grid_override: None,
        args: vec![
            KernelArg::SliceF32 { name: "xs".into(), data: xs },
            KernelArg::SliceF32 { name: "ys".into(), data: vec![-77.5; n as usize] },
        ],
        f32_abs_tol: 1e-5,
        f32_rel_tol: 1e-5,
    }
}

fn make_shared_atomic_hist(rng: &mut SplitMix64, name: &str, n: u32, bins: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module ptx::atomic_hist;\n@shader(workgroup = {wg})\n\
         fn histogram_u32(xs: Slice<u32>, inout hist: SharedSlice<u32>, bins: u32) -> void effect(pure) {{\n\
         for i in 0..xs.len() {{ let b = xs[i] % bins; let prev = hist.atomic_add(b, 1u32); }}\n}}"
    );
    let xs = (0..n).map(|_| rng.next_u32()).collect();
    WorkloadSpec {
        name: name.into(),
        category: WorkloadCategory::SharedAtomics,
        vuro_source: src,
        entry_point: "histogram_u32".into(),
        len: n,
        grid_override: None,
        args: vec![
            KernelArg::SliceU32 { name: "xs".into(), data: xs },
            KernelArg::SharedU32 { name: "hist".into(), data: vec![0u32; bins as usize] },
            KernelArg::ScalarU32 { name: "bins".into(), val: bins },
        ],
        f32_abs_tol: 0.0,
        f32_rel_tol: 0.0,
    }
}
