// SPDX-License-Identifier: Apache-2.0
//! Fair ABBA/BAAB WGSL Benchmark: `.vuro -> WGSL` (Dynamically Emitted by `wgsl_backend`)
//! vs Idiomatic Hand-Written WGSL on the Exact Same Hardware GPU.
//! STRICT FAIRNESS: NEVER compares GPU kernel-only time to 1-thread CPU JS; reports BOTH
//! dispatch-only (wall + 1-ns hardware GPU timestamp) AND full H2D+dispatch+D2H wall-time.

use serde::{Deserialize, Serialize};
use vuro_v15_unified::ReduceOp;
use wgsl_backend::{
    compile_source_to_wgsl, finalize_reduce_partials, SimValue, UniformValue, WgslAccess,
    WgslBufferData,
};

use crate::diff_oracle::SplitMix64;
use crate::wgpu_runner::{GpuContext, PreparedGpuJob, RawBindingSpec};

pub const DEFAULT_BENCH_N: u32 = 1_048_576;
pub const DEFAULT_BENCH_ITERS: usize = 20;
pub const DEFAULT_WARMUP_PAIRS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchArm { Vuro, Hand }

pub fn build_abba_baab_schedule(iters_per_side: usize) -> Result<Vec<BenchArm>, String> {
    if iters_per_side < 15 || !iters_per_side.is_multiple_of(2) {
        return Err(format!("ABBA/BAAB requires even iters_per_side >= 16, got {iters_per_side}"));
    }
    let mut seq = Vec::with_capacity(iters_per_side * 2);
    for b in 0..(iters_per_side / 2) {
        if b % 2 == 0 {
            seq.extend_from_slice(&[BenchArm::Vuro, BenchArm::Hand, BenchArm::Hand, BenchArm::Vuro]);
        } else {
            seq.extend_from_slice(&[BenchArm::Hand, BenchArm::Vuro, BenchArm::Vuro, BenchArm::Hand]);
        }
    }
    Ok(seq)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchStats {
    pub n: usize,
    pub median_ms: f64,
    pub mean_ms: f64,
    pub p95_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    pub stddev_ms: f64,
    pub ci95_half_ms: f64,
    pub effective_gb_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FairTimingPair {
    pub vuro_wgsl: BenchStats,
    pub hand_wgsl: BenchStats,
    pub ratio_vuro_over_hand: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FairBenchCaseReport {
    pub name: String,
    pub n: u32,
    pub workgroup_size: u32,
    pub num_workgroups: u32,
    pub bytes_moved_per_dispatch: u64,
    pub vuro_wgsl_emit_us: u64,
    pub schedule: String,
    pub iters_per_side: usize,
    pub parity_max_abs_diff: f32,
    pub parity_passed: bool,
    pub dispatch_wall: FairTimingPair,
    pub dispatch_gpu_timestamp: Option<FairTimingPair>,
    pub e2e_h2d_dispatch_d2h: FairTimingPair,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FairBenchSuiteReport {
    pub baseline_policy: String,
    pub n: u32,
    pub iters_per_side: usize,
    pub schedule: String,
    pub cases: Vec<FairBenchCaseReport>,
}

pub fn summarize_samples(samples_ms: &[f64], bytes_moved: u64) -> BenchStats {
    let mut s = samples_ms.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len().max(1);
    let median_ms = if n % 2 == 1 { s[n / 2] } else { 0.5 * (s[n / 2 - 1] + s[n / 2]) };
    let mean_ms = s.iter().sum::<f64>() / (n as f64);
    let p95_idx = (((n as f64) * 0.95).ceil() as usize).saturating_sub(1).min(n - 1);
    let var = if n > 1 { s.iter().map(|x| (x - mean_ms).powi(2)).sum::<f64>() / ((n - 1) as f64) } else { 0.0 };
    let stddev_ms = var.sqrt();
    let ci95_half_ms = student_t_95(n.saturating_sub(1)) * stddev_ms / (n as f64).sqrt();
    let effective_gb_s = if median_ms > 0.0 { (bytes_moved as f64) / (median_ms * 1e-3) / 1e9 } else { 0.0 };
    BenchStats { n, median_ms, mean_ms, p95_ms: s[p95_idx], min_ms: s[0], max_ms: s[n - 1], stddev_ms, ci95_half_ms, effective_gb_s }
}

fn student_t_95(df: usize) -> f64 {
    const T: &[f64] = &[
        12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228,
        2.201, 2.179, 2.160, 2.145, 2.131, 2.120, 2.110, 2.101, 2.093, 2.086,
        2.080, 2.074, 2.069, 2.064, 2.060, 2.056, 2.052, 2.048, 2.045, 2.042,
    ];
    if df == 0 { 0.0 } else if df <= T.len() { T[df - 1] } else { 1.96 }
}

fn make_pair(vuro: &[f64], hand: &[f64], bytes: u64) -> FairTimingPair {
    let (vs, hs) = (summarize_samples(vuro, bytes), summarize_samples(hand, bytes));
    let ratio = if hs.median_ms > 0.0 { vs.median_ms / hs.median_ms } else { 1.0 };
    FairTimingPair { vuro_wgsl: vs, hand_wgsl: hs, ratio_vuro_over_hand: ratio }
}

pub fn run_fair_bench_suite(ctx: &GpuContext, n: u32, iters: usize) -> Result<FairBenchSuiteReport, String> {
    let sched = build_abba_baab_schedule(iters)?;
    Ok(FairBenchSuiteReport {
        baseline_policy: "strict_wgsl_to_wgsl_same_gpu_zero_cpu_js_comparison".into(),
        n,
        iters_per_side: iters,
        schedule: "ABBA/BAAB".into(),
        cases: vec![
            bench_particles_soa_7col(ctx, n, &sched, iters)?,
            bench_axpy_clamp(ctx, n, &sched, iters)?,
            bench_reduce_sum_f32(ctx, n, &sched, iters)?,
        ],
    })
}

fn bench_particles_soa_7col(ctx: &GpuContext, n: u32, sched: &[BenchArm], iters: usize) -> Result<FairBenchCaseReport, String> {
    let vuro_src = r#"
module bench::particles_soa;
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
}"#;
    let hand_wgsl = r#"
struct HandParams { len: u32, dt: f32, damping: f32, _pad0: u32 }
@group(0) @binding(0) var<storage, read_write> pos_x: array<f32>;
@group(0) @binding(1) var<storage, read_write> pos_y: array<f32>;
@group(0) @binding(2) var<storage, read_write> pos_z: array<f32>;
@group(0) @binding(3) var<storage, read_write> vel_x: array<f32>;
@group(0) @binding(4) var<storage, read_write> vel_y: array<f32>;
@group(0) @binding(5) var<storage, read_write> vel_z: array<f32>;
@group(0) @binding(6) var<storage, read> mass: array<f32>;
@group(0) @binding(7) var<uniform> params: HandParams;
@compute @workgroup_size(256, 1, 1)
fn step_particles(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x; if (idx >= params.len) { return; }
    let dt = params.dt; let damp = params.damping; let inv_m = 1.0f / mass[idx];
    let vx = vel_x[idx] * damp; let vy = (vel_y[idx] - 9.81f * inv_m * dt) * damp; let vz = vel_z[idx] * damp;
    vel_x[idx] = vx; vel_y[idx] = vy; vel_z[idx] = vz;
    pos_x[idx] = pos_x[idx] + vx * dt; pos_y[idx] = pos_y[idx] + vy * dt; pos_z[idx] = pos_z[idx] + vz * dt;
}"#;
    let art = compile_source_to_wgsl(vuro_src).map_err(|e| format!("{e:?}"))?;
    let num_wg = n.div_ceil(art.workgroup_size);
    let ubytes = art.pack_uniform_bytes("step_particles", n, &[("dt", UniformValue::F32(0.016)), ("damping", UniformValue::F32(0.985))])?;
    let mut rng = SplitMix64::new(0xB3E5_0001);
    let mut cols: Vec<Vec<f32>> = (0..7).map(|_| Vec::with_capacity(n as usize)).collect();
    for _ in 0..n {
        for c in cols.iter_mut().take(3) { c.push(rng.range_f32(-50.0, 50.0)); }
        for c in cols.iter_mut().skip(3).take(3) { c.push(rng.range_f32(-5.0, 5.0)); }
        cols[6].push(rng.range_f32(0.5, 10.0));
    }
    let init: Vec<&[u8]> = cols.iter().map(|c| bytemuck::cast_slice(c)).chain(std::iter::once(ubytes.as_slice())).collect();
    let specs: Vec<RawBindingSpec> = (0..6).map(|b| RawBindingSpec { binding: b, access: WgslAccess::ReadWrite })
        .chain([RawBindingSpec { binding: 6, access: WgslAccess::Read }, RawBindingSpec { binding: 7, access: WgslAccess::Uniform }])
        .collect();
    let read_slots = [0usize, 1, 2, 3, 4, 5];
    let vj = PreparedGpuJob::new(ctx, ctx.compile_artifact(&art, "step_particles")?, num_wg, &init, &read_slots)?;
    let hj = PreparedGpuJob::new(ctx, ctx.compile_raw_wgsl("hand_particles", hand_wgsl, "step_particles", &specs)?, num_wg, &init, &read_slots)?;

    let _ = vj.run_dispatch_only(ctx)?;
    let _ = hj.run_dispatch_only(ctx)?;
    let mut max_diff = 0.0_f32;
    for &slot in &read_slots {
        let (vb, hb) = (vj.readback_slot(ctx, slot)?, hj.readback_slot(ctx, slot)?);
        for (&a, &b) in bytemuck::cast_slice::<u8, f32>(&vb).iter().zip(bytemuck::cast_slice::<u8, f32>(&hb)) {
            max_diff = max_diff.max((a - b).abs());
        }
    }
    if !(max_diff.is_finite() && max_diff <= 1e-4) { return Err(format!("particles parity failed: {max_diff}")); }
    let uploads: Vec<(usize, &[u8])> = (0..8).map(|i| (i, init[i])).collect();
    let bytes = (n as u64) * 4 * 13;
    let (dw, ts, e2e) = run_abba_baab_pair(ctx, &vj, &hj, sched, &uploads, &read_slots, bytes)?;
    Ok(FairBenchCaseReport {
        name: "particles_soa_7col_1m".into(), n, workgroup_size: art.workgroup_size, num_workgroups: num_wg,
        bytes_moved_per_dispatch: bytes, vuro_wgsl_emit_us: art.emit_us, schedule: "ABBA/BAAB".into(),
        iters_per_side: iters, parity_max_abs_diff: max_diff, parity_passed: true,
        dispatch_wall: dw, dispatch_gpu_timestamp: ts, e2e_h2d_dispatch_d2h: e2e,
    })
}

fn bench_axpy_clamp(ctx: &GpuContext, n: u32, sched: &[BenchArm], iters: usize) -> Result<FairBenchCaseReport, String> {
    let vuro_src = r#"
module bench::axpy_clamp;
@shader(workgroup = 256)
@fast_math
fn axpy_clamp(a: f32, b: f32, lo: f32, hi: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) {
    for i in 0..x.len() {
        let mut v = a * x[i] + y[i] + b;
        if v < lo { v = lo; } else { if v > hi { v = hi; } }
        y[i] = v;
    }
}"#;
    let hand_wgsl = r#"
struct HandAxpyParams { len: u32, a: f32, b: f32, lo: f32, hi: f32, _p0: u32, _p1: u32, _p2: u32 }
@group(0) @binding(0) var<storage, read> x: array<f32>;
@group(0) @binding(1) var<storage, read_write> y: array<f32>;
@group(0) @binding(2) var<uniform> params: HandAxpyParams;
@compute @workgroup_size(256, 1, 1)
fn axpy_clamp(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x; if (idx >= params.len) { return; }
    y[idx] = clamp(params.a * x[idx] + y[idx] + params.b, params.lo, params.hi);
}"#;
    let art = compile_source_to_wgsl(vuro_src).map_err(|e| format!("{e:?}"))?;
    let num_wg = n.div_ceil(art.workgroup_size);
    let ubytes = art.pack_uniform_bytes("axpy_clamp", n, &[
        ("a", UniformValue::F32(1.75)), ("b", UniformValue::F32(-0.5)),
        ("lo", UniformValue::F32(-10.0)), ("hi", UniformValue::F32(10.0)),
    ])?;
    let mut rng = SplitMix64::new(0xB3E5_0002);
    let xs: Vec<f32> = (0..n).map(|_| rng.range_f32(-6.0, 6.0)).collect();
    let ys: Vec<f32> = (0..n).map(|_| rng.range_f32(-6.0, 6.0)).collect();
    let init: Vec<&[u8]> = vec![bytemuck::cast_slice(&xs), bytemuck::cast_slice(&ys), ubytes.as_slice()];
    let specs = [
        RawBindingSpec { binding: 0, access: WgslAccess::Read },
        RawBindingSpec { binding: 1, access: WgslAccess::ReadWrite },
        RawBindingSpec { binding: 2, access: WgslAccess::Uniform },
    ];
    let read_slots = [1usize];
    let vj = PreparedGpuJob::new(ctx, ctx.compile_artifact(&art, "axpy_clamp")?, num_wg, &init, &read_slots)?;
    let hj = PreparedGpuJob::new(ctx, ctx.compile_raw_wgsl("hand_axpy", hand_wgsl, "axpy_clamp", &specs)?, num_wg, &init, &read_slots)?;

    let _ = vj.run_dispatch_only(ctx)?;
    let _ = hj.run_dispatch_only(ctx)?;
    let (vb, hb) = (vj.readback_slot(ctx, 1)?, hj.readback_slot(ctx, 1)?);
    let max_diff = bytemuck::cast_slice::<u8, f32>(&vb).iter().zip(bytemuck::cast_slice::<u8, f32>(&hb))
        .map(|(&p, &q)| (p - q).abs()).fold(0.0_f32, f32::max);
    if !(max_diff.is_finite() && max_diff <= 1e-5) { return Err(format!("axpy parity failed: {max_diff}")); }
    let uploads = [(0usize, init[0]), (1, init[1]), (2, init[2])];
    let bytes = (n as u64) * 4 * 3;
    let (dw, ts, e2e) = run_abba_baab_pair(ctx, &vj, &hj, sched, &uploads, &read_slots, bytes)?;
    Ok(FairBenchCaseReport {
        name: "axpy_clamp_1m".into(), n, workgroup_size: art.workgroup_size, num_workgroups: num_wg,
        bytes_moved_per_dispatch: bytes, vuro_wgsl_emit_us: art.emit_us, schedule: "ABBA/BAAB".into(),
        iters_per_side: iters, parity_max_abs_diff: max_diff, parity_passed: true,
        dispatch_wall: dw, dispatch_gpu_timestamp: ts, e2e_h2d_dispatch_d2h: e2e,
    })
}

fn bench_reduce_sum_f32(ctx: &GpuContext, n: u32, sched: &[BenchArm], iters: usize) -> Result<FairBenchCaseReport, String> {
    let vuro_src = "module bench::reduce_sum_f32;\n@shader(workgroup = 256)\nfn sum_all(xs: Slice<f32>) -> f32 effect(pure) { return reduce_sum(xs); }";
    let hand_wgsl = r#"
struct HandRedParams { len: u32, _p0: u32, _p1: u32, _p2: u32 }
@group(0) @binding(0) var<storage, read> xs: array<f32>;
@group(0) @binding(1) var<storage, read_write> out_partials: array<f32>;
@group(0) @binding(2) var<uniform> params: HandRedParams;
var<workgroup> smem: array<f32, 256>;
@compute @workgroup_size(256, 1, 1)
fn sum_all(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) wid: vec3<u32>, @builtin(num_workgroups) nwg: vec3<u32>) {
    let tid = lid.x; let step = nwg.x * 256u; var acc = 0.0f; var idx = gid.x;
    while (idx < params.len) { acc = acc + xs[idx]; idx = idx + step; }
    smem[tid] = acc; workgroupBarrier();
    var s = 128u;
    while (s > 0u) { if (tid < s) { smem[tid] = smem[tid] + smem[tid + s]; } workgroupBarrier(); s = s >> 1u; }
    if (tid == 0u) { out_partials[wid.x] = smem[0u]; }
}"#;
    let art = compile_source_to_wgsl(vuro_src).map_err(|e| format!("{e:?}"))?;
    let num_wg = 256u32;
    let ubytes = art.pack_uniform_bytes("sum_all", n, &[])?;
    let mut rng = SplitMix64::new(0xB3E5_0003);
    let xs: Vec<f32> = (0..n).map(|_| rng.range_f32(-0.5, 0.75)).collect();
    let partials = vec![0.0_f32; num_wg as usize];
    let init: Vec<&[u8]> = vec![bytemuck::cast_slice(&xs), bytemuck::cast_slice(&partials), ubytes.as_slice()];
    let specs = [
        RawBindingSpec { binding: 0, access: WgslAccess::Read },
        RawBindingSpec { binding: 1, access: WgslAccess::ReadWrite },
        RawBindingSpec { binding: 2, access: WgslAccess::Uniform },
    ];
    let read_slots = [1usize];
    let vj = PreparedGpuJob::new(ctx, ctx.compile_artifact(&art, "sum_all")?, num_wg, &init, &read_slots)?;
    let hj = PreparedGpuJob::new(ctx, ctx.compile_raw_wgsl("hand_reduce", hand_wgsl, "sum_all", &specs)?, num_wg, &init, &read_slots)?;

    let _ = vj.run_dispatch_only(ctx)?;
    let _ = hj.run_dispatch_only(ctx)?;
    let vp: Vec<f32> = bytemuck::cast_slice(&vj.readback_slot(ctx, 1)?).to_vec();
    let hp: Vec<f32> = bytemuck::cast_slice(&hj.readback_slot(ctx, 1)?).to_vec();
    let SimValue::F32(vs) = finalize_reduce_partials(ReduceOp::Sum, &WgslBufferData::F32(vp))? else { unreachable!() };
    let SimValue::F32(hs) = finalize_reduce_partials(ReduceOp::Sum, &WgslBufferData::F32(hp))? else { unreachable!() };
    let max_diff = (vs - hs).abs();
    if !(max_diff.is_finite() && max_diff <= 1e-2) { return Err(format!("reduce parity failed: {vs} vs {hs}")); }
    let uploads = [(0usize, init[0]), (2, init[2])];
    let bytes = (n as u64) * 4 + (num_wg as u64) * 4;
    let (dw, ts, e2e) = run_abba_baab_pair(ctx, &vj, &hj, sched, &uploads, &read_slots, bytes)?;
    Ok(FairBenchCaseReport {
        name: "reduce_sum_f32_1m".into(), n, workgroup_size: art.workgroup_size, num_workgroups: num_wg,
        bytes_moved_per_dispatch: bytes, vuro_wgsl_emit_us: art.emit_us, schedule: "ABBA/BAAB".into(),
        iters_per_side: iters, parity_max_abs_diff: max_diff, parity_passed: true,
        dispatch_wall: dw, dispatch_gpu_timestamp: ts, e2e_h2d_dispatch_d2h: e2e,
    })
}

fn run_abba_baab_pair(
    ctx: &GpuContext,
    vj: &PreparedGpuJob,
    hj: &PreparedGpuJob,
    sched: &[BenchArm],
    uploads: &[(usize, &[u8])],
    read_slots: &[usize],
    bytes: u64,
) -> Result<(FairTimingPair, Option<FairTimingPair>, FairTimingPair), String> {
    for _ in 0..DEFAULT_WARMUP_PAIRS {
        let _ = vj.run_dispatch_only(ctx)?;
        let _ = hj.run_dispatch_only(ctx)?;
    }
    let (mut vd, mut hd, mut vt, mut ht) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for &arm in sched {
        let (w, ts) = match arm { BenchArm::Vuro => vj.run_dispatch_only(ctx)?, BenchArm::Hand => hj.run_dispatch_only(ctx)? };
        match arm {
            BenchArm::Vuro => { vd.push(w); if let Some(t) = ts { vt.push(t); } }
            BenchArm::Hand => { hd.push(w); if let Some(t) = ts { ht.push(t); } }
        }
    }
    let _ = vj.run_e2e(ctx, uploads, read_slots)?;
    let _ = hj.run_e2e(ctx, uploads, read_slots)?;
    let (mut ve, mut he) = (Vec::new(), Vec::new());
    for &arm in sched {
        match arm {
            BenchArm::Vuro => ve.push(vj.run_e2e(ctx, uploads, read_slots)?.0),
            BenchArm::Hand => he.push(hj.run_e2e(ctx, uploads, read_slots)?.0),
        }
    }
    let ts_pair = (vt.len() == vd.len() && ht.len() == hd.len()).then(|| make_pair(&vt, &ht, bytes));
    Ok((make_pair(&vd, &hd, bytes), ts_pair, make_pair(&ve, &he, bytes)))
}
