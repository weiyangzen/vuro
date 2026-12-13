// SPDX-License-Identifier: Apache-2.0
//! Comprehensive end-to-end, differential (`WGSL == RefEval`), and adversarial tests
//! for the Ring-0 Pure-Rust General `VuroHIR v1.5 -> WebGPU WGSL` backend.

use std::collections::BTreeMap;

use vuro_v15_unified::{compile_source, EffectKind, EvalConfig, ReduceOp, RefEval, TableVal, Value};
use wgsl_backend::{
    compile_source_to_wgsl, emit_wgsl, eval_wgsl_bindings, finalize_reduce_partials,
    validate_artifact, validate_wgsl, SimValue, UniformValue, ValidationError, WgslAccess,
    WgslBindingKind, WgslBufferData, WgslEntryKind, WgslError,
};

fn build_particle_table(n: usize) -> (TableVal, Vec<Vec<f32>>) {
    let paths = ["pos.x", "pos.y", "pos.z", "vel.x", "vel.y", "vel.z", "mass"];
    let mut raw = vec![Vec::with_capacity(n); 7];
    for i in 0..n {
        let f = i as f32;
        raw[0].push(f * 0.5 - 10.0);
        raw[1].push(f * 0.25 + 1.0);
        raw[2].push(-f * 0.125 + 3.0);
        raw[3].push(((i % 7) as f32) - 3.0);
        raw[4].push(((i % 5) as f32) * 0.5 - 1.0);
        raw[5].push(((i % 11) as f32) * 0.25 - 1.25);
        raw[6].push(1.0 + (i % 9) as f32);
    }
    let cols = raw.iter().map(|c| c.iter().copied().map(Value::F32).collect()).collect();
    let tv = TableVal {
        struct_name: "Particle".into(),
        col_paths: paths.iter().map(|s| s.to_string()).collect(),
        columns: cols,
        len: n,
    };
    (tv, raw)
}

#[test]
fn test_kernel1_auto_soa_3d_particle_integrator_7_columns() {
    let src = r#"
module gpu::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }

@shader(workgroup = 64)
fn integrate_particles(inout particles: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {
    for i in 0..particles.len() {
        particles.pos.x[i] = particles.pos.x[i] + particles.vel.x[i] * dt;
        particles[i].pos.y += particles[i].vel.y * dt;
        particles.pos.z[i] = particles.pos.z[i] + particles.vel.z[i] * dt;
        particles.vel.z[i] = particles.vel.z[i] * damping;
    }
}
"#;
    let art = compile_source_to_wgsl(src).expect("particle integrator WGSL");
    assert!(art.emit_us < 50_000, "emit latency exceeded 50 ms: {} us", art.emit_us);
    assert_eq!(art.workgroup_size, 64);
    assert_eq!(art.entry_points.len(), 1);
    assert_eq!(art.entry_points[0].kind, WgslEntryKind::ElementWise);
    assert!(art.wgsl_source.contains("@compute @workgroup_size(64, 1, 1)"));
    assert!(art.wgsl_source.contains("if (idx >= params.len) { return; }"));
    // 7 Auto-SoA columns + 1 uniform params binding = 8 total sequential bindings.
    assert_eq!(art.bindings.len(), 8);
    for (idx, b) in art.bindings.iter().enumerate() {
        assert_eq!(b.group, 0);
        assert_eq!(b.binding, idx as u32);
    }
    // Written columns (pos.x, pos.y, pos.z, vel.z) are read_write; untouched (vel.x, vel.y, mass) are read.
    let accesses: Vec<WgslAccess> = art.bindings[..7].iter().map(|b| b.access).collect();
    assert_eq!(
        accesses,
        vec![
            WgslAccess::ReadWrite, WgslAccess::ReadWrite, WgslAccess::ReadWrite,
            WgslAccess::Read, WgslAccess::Read, WgslAccess::ReadWrite, WgslAccess::Read,
        ]
    );
    validate_artifact(&art).expect("valid WGSL artifact");

    // Differential check: RefEval vs live CPU WGSL simulator over non-multiple-of-64 count (N = 137).
    let n = 137usize;
    let (dt, damping) = (0.016_f32, 0.98_f32);
    let (tv, raw_cols) = build_particle_table(n);
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_res = ev.call("integrate_particles", vec![Value::Table(tv), Value::F32(dt), Value::F32(damping)]).unwrap();
    let Value::Table(ref_tv) = &ref_res.inout_outs[0].1 else { panic!("expected Table inout") };

    let mut bufs = BTreeMap::new();
    for (ci, col) in raw_cols.iter().enumerate() {
        bufs.insert(ci as u32, WgslBufferData::F32(col.clone()));
    }
    let ubytes = art.pack_uniform_bytes("integrate_particles", n as u32, &[
        ("dt", UniformValue::F32(dt)),
        ("damping", UniformValue::F32(damping)),
    ]).unwrap();
    bufs.insert(7, WgslBufferData::UniformBytes(ubytes));

    let num_wg = (n as u32).div_ceil(64);
    let sim = eval_wgsl_bindings(&art, "integrate_particles", num_wg, bufs).unwrap();
    assert_eq!(sim.total_invocations, (num_wg * 64) as u64);
    for ci in 0..7 {
        let WgslBufferData::F32(got) = &sim.bindings[&(ci as u32)] else { panic!("expected F32") };
        for i in 0..n {
            let Value::F32(exp) = ref_tv.columns[ci][i] else { unreachable!() };
            assert!((got[i] - exp).abs() < 1e-6, "col {} row {}: wgsl={} ref={}", ci, i, got[i], exp);
        }
    }
}

#[test]
fn test_kernel2_axpy_affine_clamp_elementwise() {
    let src = r#"
module gpu::axpy;
@shader(workgroup = 256)
@fast_math
fn axpy_clamp(a: f32, b: f32, lo: f32, hi: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) {
    for i in 0..x.len() {
        let mut v = a * x[i] + y[i] + b;
        if v < lo {
            v = lo;
        } else {
            if v > hi { v = hi; }
        }
        y[i] = v;
    }
}
"#;
    let art = compile_source_to_wgsl(src).expect("axpy_clamp WGSL");
    assert_eq!(art.workgroup_size, 256);
    assert!(art.emit_us < 50_000);
    assert_eq!(art.bindings.len(), 3); // x (read), y (read_write), params (uniform)
    assert_eq!(art.bindings[0].access, WgslAccess::Read);
    assert_eq!(art.bindings[1].access, WgslAccess::ReadWrite);
    assert_eq!(art.bindings[2].access, WgslAccess::Uniform);

    let n = 300usize;
    let xs: Vec<f32> = (0..n).map(|i| (i as f32 - 150.0) * 0.1).collect();
    let ys: Vec<f32> = (0..n).map(|i| ((i % 13) as f32) - 6.0).collect();
    let (a, b, lo, hi) = (2.5_f32, -1.25_f32, -5.0_f32, 8.0_f32);

    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_res = ev.call("axpy_clamp", vec![
        Value::F32(a), Value::F32(b), Value::F32(lo), Value::F32(hi),
        Value::Slice(xs.iter().copied().map(Value::F32).collect()),
        Value::Slice(ys.iter().copied().map(Value::F32).collect()),
    ]).unwrap();
    let Value::Slice(ref_y) = &ref_res.inout_outs[0].1 else { unreachable!() };

    let mut bufs = BTreeMap::new();
    bufs.insert(0, WgslBufferData::F32(xs));
    bufs.insert(1, WgslBufferData::F32(ys));
    bufs.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("axpy_clamp", n as u32, &[
        ("a", UniformValue::F32(a)), ("b", UniformValue::F32(b)),
        ("lo", UniformValue::F32(lo)), ("hi", UniformValue::F32(hi)),
    ]).unwrap()));
    let sim = eval_wgsl_bindings(&art, "axpy_clamp", (n as u32).div_ceil(256), bufs).unwrap();
    let WgslBufferData::F32(got_y) = &sim.bindings[&1] else { unreachable!() };
    for i in 0..n {
        let Value::F32(exp) = ref_y[i] else { unreachable!() };
        assert!((got_y[i] - exp).abs() < 1e-6, "idx {}: wgsl={} ref={}", i, got_y[i], exp);
    }
}

#[test]
fn test_kernel3_piecewise_polynomial_with_generic_helper_and_loops() {
    let src = r#"
module gpu::piecewise;
fn clamp<T>(x: T, lo: T, hi: T) -> T effect(pure) {
    if x < lo { return lo; }
    if x > hi { return hi; }
    return x;
}

fn horner_step(x: f32, steps: u32) -> f32 effect(pure) {
    let mut acc = 1.0f32;
    let mut k = 0u32;
    while k < steps {
        acc = acc * x + 0.5f32;
        k += 1u32;
    }
    return acc;
}

@shader(workgroup = 64)
fn piecewise_eval(xs: Slice<f32>, inout out: Slice<f32>, scale: f32, steps: u32) -> void effect(pure) {
    for i in 0..xs.len() {
        let target = xs[i] * scale;
        let mut res = 0.0f32;
        if target >= 0.0f32 {
            res = horner_step(target, steps);
        } else {
            let mut sum = 0.0f32;
            for j in 0..3u32 {
                sum += target * (f32(j) + 1.0f32);
            }
            res = -sum;
        }
        out[i] = clamp(res, -50.0f32, 50.0f32);
    }
}
"#;
    // Notice `target` and `out` are WGSL reserved words — sanitized cleanly!
    let art = compile_source_to_wgsl(src).expect("piecewise_eval WGSL");
    assert!(art.wgsl_source.contains("fn clamp__f32("));
    assert!(art.wgsl_source.contains("fn horner_step("));
    assert!(art.wgsl_source.contains("while ("));
    assert!(art.wgsl_source.contains("for (var j: u32"));
    validate_artifact(&art).expect("valid WGSL with helpers & sanitized reserved words");

    let n = 100usize;
    let xs: Vec<f32> = (0..n).map(|i| (i as f32 - 50.0) * 0.05).collect();
    let out_init = vec![0.0_f32; n];
    let (scale, steps) = (0.75_f32, 4u32);

    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_res = ev.call("piecewise_eval", vec![
        Value::Slice(xs.iter().copied().map(Value::F32).collect()),
        Value::Slice(out_init.iter().copied().map(Value::F32).collect()),
        Value::F32(scale), Value::U32(steps),
    ]).unwrap();
    let Value::Slice(ref_out) = &ref_res.inout_outs[0].1 else { unreachable!() };

    let mut bufs = BTreeMap::new();
    bufs.insert(0, WgslBufferData::F32(xs));
    bufs.insert(1, WgslBufferData::F32(out_init));
    bufs.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("piecewise_eval", n as u32, &[
        ("scale", UniformValue::F32(scale)), ("steps", UniformValue::U32(steps)),
    ]).unwrap()));
    let sim = eval_wgsl_bindings(&art, "piecewise_eval", (n as u32).div_ceil(64), bufs).unwrap();
    let WgslBufferData::F32(got) = &sim.bindings[&1] else { unreachable!() };
    for i in 0..n {
        let Value::F32(exp) = ref_out[i] else { unreachable!() };
        assert!((got[i] - exp).abs() < 1e-5, "idx {}: wgsl={} ref={}", i, got[i], exp);
    }
}

#[test]
fn test_kernel4_workgroup_reduce_sum_f32_multi_and_single_wg() {
    let src = r#"
module gpu::red_sum;
@shader(workgroup = 64)
fn total_energy(xs: Slice<f32>) -> f32 effect(pure) {
    return reduce_sum(xs);
}
"#;
    let art = compile_source_to_wgsl(src).expect("reduce_sum WGSL");
    assert_eq!(art.entry_points[0].kind, WgslEntryKind::WorkgroupReduce { op: ReduceOp::Sum, elem_ty: wgsl_backend::WgslScalarTy::F32 });
    assert!(art.entry_points[0].uses_workgroup_barrier);
    assert!(art.wgsl_source.contains("var<workgroup> vuro_wg_buf: array<f32, 64>;"));
    assert!(art.wgsl_source.contains("workgroupBarrier();"));
    assert!(art.wgsl_source.contains("v_stride = v_stride >> 1u;"));
    assert!(art.wgsl_source.contains("out_partials[wid.x] = vuro_wg_buf[0u];"));
    let vrep = validate_artifact(&art).expect("valid uniform-barrier reduction WGSL");
    assert_eq!(vrep.barrier_count, 2); // 1 after load + 1 inside uniform stride loop

    let n = 300usize;
    let xs: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.375) - 40.0).collect();
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let Value::F32(ref_sum) = ev.call("total_energy", vec![Value::Slice(xs.iter().copied().map(Value::F32).collect())]).unwrap().value else { unreachable!() };

    // Test both multi-workgroup (5 workgroups -> 5 partials -> stage-2 finalize) AND single-workgroup grid-stride (1 wg).
    for num_wg in [5u32, 1u32] {
        let mut bufs = BTreeMap::new();
        bufs.insert(0, WgslBufferData::F32(xs.clone()));
        bufs.insert(1, WgslBufferData::F32(vec![0.0; num_wg as usize]));
        bufs.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("total_energy", n as u32, &[]).unwrap()));
        let sim = eval_wgsl_bindings(&art, "total_energy", num_wg, bufs).unwrap();
        // Each workgroup of 64 executes 1 load barrier + log2(64)=6 tree barriers = 7 barriers.
        assert_eq!(sim.barriers_executed, (num_wg as u64) * 7);
        let SimValue::F32(got) = finalize_reduce_partials(ReduceOp::Sum, &sim.bindings[&1]).unwrap() else { unreachable!() };
        assert!((got - ref_sum).abs() < 1e-2, "num_wg={}: wgsl={} ref={}", num_wg, got, ref_sum);
    }
}

#[test]
fn test_kernel5_workgroup_reduce_max_i32_including_all_negative() {
    let src = r#"
module gpu::red_max;
@shader(workgroup = 32)
fn peak_score(scores: Slice<i32>) -> i32 effect(pure) {
    let best = reduce_max(scores);
    return best;
}
"#;
    let art = compile_source_to_wgsl(src).expect("reduce_max WGSL");
    assert_eq!(art.entry_points[0].kind, WgslEntryKind::WorkgroupReduce { op: ReduceOp::Max, elem_ty: wgsl_backend::WgslScalarTy::I32 });
    assert!(art.wgsl_source.contains("var<workgroup> vuro_wg_buf: array<i32, 32>;"));
    assert!(art.wgsl_source.contains("(-2147483647i - 1i)"));
    validate_artifact(&art).expect("valid i32 reduce_max WGSL");

    let hir = compile_source(src).unwrap();
    // Case A: all-negative array (catches broken 0-identity bugs!)
    let negs: Vec<i32> = (0..105).map(|i| -10_000 + ((i * 73) % 9000) as i32).collect();
    // Case B: mixed signs with i32::MIN + 1 and large positive peak
    let mut mixed: Vec<i32> = (0..105).map(|i| (i as i32) * 19 - 800).collect();
    mixed[0] = i32::MIN + 1;
    mixed[97] = 777_777;

    for data in [negs, mixed] {
        let mut ev = RefEval::new(&hir, EvalConfig::default());
        let Value::I32(ref_max) = ev.call("peak_score", vec![Value::Slice(data.iter().copied().map(Value::I32).collect())]).unwrap().value else { unreachable!() };
        let num_wg = (data.len() as u32).div_ceil(32);
        let mut bufs = BTreeMap::new();
        bufs.insert(0, WgslBufferData::I32(data.clone()));
        bufs.insert(1, WgslBufferData::I32(vec![0; num_wg as usize]));
        bufs.insert(2, WgslBufferData::UniformBytes(art.pack_uniform_bytes("peak_score", data.len() as u32, &[]).unwrap()));
        let sim = eval_wgsl_bindings(&art, "peak_score", num_wg, bufs).unwrap();
        let SimValue::I32(got) = finalize_reduce_partials(ReduceOp::Max, &sim.bindings[&1]).unwrap() else { unreachable!() };
        assert_eq!(got, ref_max, "exact i32 reduce_max parity");
    }
}

#[test]
fn test_kernel6_fused_soa_reduce_interior_stencil_and_shared_atomics() {
    // 6a: Fused Auto-SoA update + workgroup reduce_sum on Table column
    let fused_src = r#"
module gpu::fused;
struct Body { x: f32, vx: f32 }
@shader(workgroup = 64)
fn advance_and_sum(inout bs: Table<Body>, dt: f32) -> f32 effect(pure) {
    for i in 0..bs.len() {
        bs.x[i] = bs.x[i] + bs.vx[i] * dt;
    }
    return reduce_sum(bs.x);
}
"#;
    let fart = compile_source_to_wgsl(fused_src).expect("fused WGSL");
    assert_eq!(fart.entry_points[0].kind, WgslEntryKind::FusedElementWiseAndReduce { op: ReduceOp::Sum, elem_ty: wgsl_backend::WgslScalarTy::F32 });
    validate_artifact(&fart).expect("valid fused WGSL");
    let n = 150usize;
    let xs: Vec<f32> = (0..n).map(|i| i as f32 * 0.5).collect();
    let vxs: Vec<f32> = (0..n).map(|i| (i % 5) as f32 - 2.0).collect();
    let dt = 0.25_f32;
    let tv = TableVal {
        struct_name: "Body".into(), col_paths: vec!["x".into(), "vx".into()],
        columns: vec![xs.iter().copied().map(Value::F32).collect(), vxs.iter().copied().map(Value::F32).collect()],
        len: n,
    };
    let fhir = compile_source(fused_src).unwrap();
    let mut fev = RefEval::new(&fhir, EvalConfig::default());
    let fres = fev.call("advance_and_sum", vec![Value::Table(tv), Value::F32(dt)]).unwrap();
    let Value::F32(ref_sum) = fres.value else { unreachable!() };
    let num_wg = (n as u32).div_ceil(64);
    let mut fbufs = BTreeMap::new();
    fbufs.insert(0, WgslBufferData::F32(xs));
    fbufs.insert(1, WgslBufferData::F32(vxs));
    fbufs.insert(2, WgslBufferData::F32(vec![0.0; num_wg as usize]));
    fbufs.insert(3, WgslBufferData::UniformBytes(fart.pack_uniform_bytes("advance_and_sum", n as u32, &[("dt", UniformValue::F32(dt))]).unwrap()));
    let fsim = eval_wgsl_bindings(&fart, "advance_and_sum", num_wg, fbufs).unwrap();
    let SimValue::F32(got_sum) = finalize_reduce_partials(ReduceOp::Sum, &fsim.bindings[&2]).unwrap() else { unreachable!() };
    assert!((got_sum - ref_sum).abs() < 1e-2, "fused sum: wgsl={} ref={}", got_sum, ref_sum);

    // 6b: General non-zero interior 1D stencil `for i in 1..(xs.len() - 1u32)` (ZERO stencil templates!)
    let stencil_src = r#"
module gpu::stencil;
@shader(workgroup = 64)
fn blur1d(xs: Slice<f32>, inout ys: Slice<f32>) -> void effect(pure) pre(xs.len() >= 2u32) pre(xs.len() == ys.len()) {
    for i in 1u32..(xs.len() - 1u32) {
        ys[i] = 0.25f32 * xs[i - 1u32] + 0.5f32 * xs[i] + 0.25f32 * xs[i + 1u32];
    }
}
"#;
    let sart = compile_source_to_wgsl(stencil_src).expect("general stencil WGSL");
    let sx: Vec<f32> = (0..80).map(|i| (i * i) as f32).collect();
    let sy = vec![-99.0_f32; 80];
    let shir = compile_source(stencil_src).unwrap();
    let mut sev = RefEval::new(&shir, EvalConfig::default());
    let sres = sev.call("blur1d", vec![
        Value::Slice(sx.iter().copied().map(Value::F32).collect()),
        Value::Slice(sy.iter().copied().map(Value::F32).collect()),
    ]).unwrap();
    let Value::Slice(ref_sy) = &sres.inout_outs[0].1 else { unreachable!() };
    let mut sbufs = BTreeMap::new();
    sbufs.insert(0, WgslBufferData::F32(sx));
    sbufs.insert(1, WgslBufferData::F32(sy));
    sbufs.insert(2, WgslBufferData::UniformBytes(sart.pack_uniform_bytes("blur1d", 80, &[]).unwrap()));
    let ssim = eval_wgsl_bindings(&sart, "blur1d", 2, sbufs).unwrap();
    let WgslBufferData::F32(got_sy) = &ssim.bindings[&1] else { unreachable!() };
    assert_eq!(got_sy[0], -99.0);
    assert_eq!(got_sy[79], -99.0);
    for i in 0..80 {
        let Value::F32(exp) = ref_sy[i] else { unreachable!() };
        assert!((got_sy[i] - exp).abs() < 1e-4, "stencil[{}]: wgsl={} ref={}", i, got_sy[i], exp);
    }

    // 6c: SharedSlice<u32> atomic operations + ScalarReturn
    let atom_src = r#"
module gpu::atomics;
@shader(workgroup = 64)
fn atomic_accum(inout sh: SharedSlice<u32>, n: u32) -> u32 effect(pure) {
    sh.atomic_store(0u32, 10u32);
    for i in 0..n {
        let _old = sh.atomic_add(0u32, i);
    }
    return sh.atomic_load(0u32);
}
"#;
    let aart = compile_source_to_wgsl(atom_src).expect("atomic WGSL");
    assert!(aart.wgsl_source.contains("array<atomic<u32>>"));
    let mut abufs = BTreeMap::new();
    abufs.insert(0, WgslBufferData::U32(vec![0; 4]));
    abufs.insert(1, WgslBufferData::U32(vec![0; 1]));
    abufs.insert(2, WgslBufferData::UniformBytes(aart.pack_uniform_bytes("atomic_accum", 4, &[("n", UniformValue::U32(6))]).unwrap()));
    let asim = eval_wgsl_bindings(&aart, "atomic_accum", 1, abufs).unwrap();
    // 10 + (0+1+2+3+4+5) = 25
    assert_eq!(asim.bindings[&1], WgslBufferData::U32(vec![25]));
    assert!(aart.to_manifest_json().contains("\"shared_atomic\""));
}

#[test]
fn test_adversarial_rejects_io_f64_pool_bad_workgroup_and_recursion() {
    // 1. effect(io) on @shader (both via source and via direct HIR mutation!)
    let io_src = "module adv::io; @shader(workgroup = 64) fn k(inout xs: Slice<f32>) -> void effect(io) { for i in 0..xs.len() { xs[i] = 1.0f32; } }";
    let errs = compile_source_to_wgsl(io_src).unwrap_err();
    assert!(errs.iter().any(|e| matches!(e, WgslError::ForbiddenEffectInShader { .. }) && !e.fix_hint().is_empty()));

    let mut clean_hir = compile_source("module adv::hir_io; @shader(workgroup = 64) fn k(inout xs: Slice<f32>) -> void effect(pure) { for i in 0..xs.len() { xs[i] = 1.0f32; } }").unwrap();
    clean_hir.functions[0].effect = EffectKind::Io;
    let hir_errs = emit_wgsl(&clean_hir).unwrap_err();
    assert!(hir_errs.iter().any(|e| matches!(e, WgslError::ForbiddenEffectInShader { .. })));

    // 2. Transitive extern IO call from @shader
    let trans_io = "module adv::tio; extern \"c\" fn host_print(x: i32) -> void effect(io); fn h(x: i32) -> void effect(io) { host_print(x); } @shader(workgroup = 64) fn k(xs: Slice<i32>) -> void effect(pure) { for i in 0..xs.len() { h(xs[i]); } }";
    assert!(compile_source_to_wgsl(trans_io).unwrap_err().iter().any(|e| matches!(e, WgslError::ForbiddenEffectInShader { .. })));

    // 3. f64 rejected cleanly with exact UnsupportedF64InWgsl + actionable fix_hint!
    let f64_src = "module adv::f64; @shader(workgroup = 64) fn k(inout xs: Slice<f64>) -> void effect(pure) { for i in 0..xs.len() { xs[i] = xs[i] * 2.0; } }";
    let f64_errs = compile_source_to_wgsl(f64_src).unwrap_err();
    assert!(f64_errs.iter().any(|e| matches!(
        e, WgslError::UnsupportedF64InWgsl { fix_hint, .. } if fix_hint == "Use f32 inside @shader kernels for universal WebGPU compatibility"
    )), "got: {:?}", f64_errs);

    // 4. Pool / heap allocation inside @shader rejected
    let pool_src = "module adv::pool; @shader(workgroup = 64) fn k() -> void effect(pure) { let mut p = Pool::<i32>::new(); let _h = p.alloc(1); }";
    assert!(compile_source_to_wgsl(pool_src).unwrap_err().iter().any(|e| matches!(e, WgslError::HeapAllocInShader { .. })));

    // 5. Non-power-of-two workgroup size on reduction & out-of-range workgroup size (512)
    let npot_src = "module adv::npot; @shader(workgroup = 48) fn k(xs: Slice<f32>) -> f32 effect(pure) { return reduce_sum(xs); }";
    assert!(compile_source_to_wgsl(npot_src).unwrap_err().iter().any(|e| matches!(e, WgslError::InvalidWorkgroupSize { workgroup_size: 48, .. })));
    let big_wg = "module adv::bigwg; @shader(workgroup = 512) fn k(inout xs: Slice<f32>) -> void effect(pure) { for i in 0..xs.len() { xs[i] = 0.0f32; } }";
    assert!(compile_source_to_wgsl(big_wg).unwrap_err().iter().any(|e| matches!(e, WgslError::InvalidWorkgroupSize { workgroup_size: 512, .. })));

    // 6. Recursive helper called from @shader rejected
    let rec_src = "module adv::rec; fn fact(n: i32) -> i32 effect(pure) { if n <= 1 { return 1; } return n * fact(n - 1); } @shader(workgroup = 64) fn k(inout xs: Slice<i32>) -> void effect(pure) { for i in 0..xs.len() { xs[i] = fact(xs[i]); } }";
    assert!(compile_source_to_wgsl(rec_src).unwrap_err().iter().any(|e| matches!(e, WgslError::RecursionUnsupportedInWgsl { .. })));
}

#[test]
fn test_validator_rejects_malformed_wgsl_and_non_uniform_barriers() {
    assert!(validate_wgsl("@compute @workgroup_size(64,1,1) fn f() { let x = (1u + 2u; }").unwrap_err()
        .iter().any(|e| matches!(e, ValidationError::UnbalancedDelimiter { .. })));
    assert!(validate_wgsl("@group(0) @binding(0) var<storage, read> a: array<f32>; @group(0) @binding(0) var<storage, read> b: array<f32>; @compute @workgroup_size(64,1,1) fn f() {}").unwrap_err()
        .iter().any(|e| matches!(e, ValidationError::DuplicateBinding { group: 0, binding: 0, .. })));
    assert!(validate_wgsl("@compute @workgroup_size(512,1,1) fn f() {}").unwrap_err()
        .iter().any(|e| matches!(e, ValidationError::InvalidWorkgroupSize { x: 512, .. })));
    assert!(validate_wgsl("fn helper(x: f32) -> f32 { return x; }").unwrap_err()
        .iter().any(|e| matches!(e, ValidationError::MissingComputeEntryPoint)));
    assert!(validate_wgsl("@compute @workgroup_size(64,1,1) fn f(@builtin(global_invocation_id) gid: vec3<u32>) { if (gid.x < 10u) { workgroupBarrier(); } }").unwrap_err()
        .iter().any(|e| matches!(e, ValidationError::NonUniformBarrier { .. })));
    assert!(validate_wgsl("struct P { len: u32, } @group(0) @binding(0) var<uniform> params: P; @compute @workgroup_size(64,1,1) fn f(@builtin(global_invocation_id) gid: vec3<u32>) { let idx: u32 = gid.x; if (idx >= params.len) { return; } workgroupBarrier(); }").unwrap_err()
        .iter().any(|e| matches!(e, ValidationError::NonUniformBarrier { .. })));
    assert!(validate_wgsl("@compute @workgroup_size(64,1,1) fn f() { let __bad: f64 = 1.0f; }").unwrap_err()
        .iter().any(|e| matches!(e, ValidationError::IllegalKeywordOrIdent { .. })));
}

#[test]
fn test_emit_latency_and_manifest_metadata() {
    let src = r#"
module gpu::bench_emit;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Agent { p: Vec3, v: Vec3, energy: f32 }
@shader(workgroup = 128)
fn step_agents(inout ag: Table<Agent>, dt: f32, decay: f32) -> void effect(pure) {
    for i in 0..ag.len() {
        ag.p.x[i] = ag.p.x[i] + ag.v.x[i] * dt;
        ag.p.y[i] = ag.p.y[i] + ag.v.y[i] * dt;
        ag.p.z[i] = ag.p.z[i] + ag.v.z[i] * dt;
        ag.energy[i] = ag.energy[i] * decay;
    }
}
"#;
    let art = compile_source_to_wgsl(src).unwrap();
    assert!(art.emit_us < 50_000, "emit latency must be < 50 ms, got {} us", art.emit_us);
    let manifest = art.to_manifest_json();
    assert!(manifest.contains("\"table_column\"") && manifest.contains("\"uniform_params\""));
    assert!(art.bindings.iter().filter(|b| matches!(b.kind, WgslBindingKind::TableColumn { .. })).count() == 7);
}

#[test]
fn test_kernel7_table_row_inout_helper_bool_uniform_and_multi_entry() {
    let src = r#"
module gpu::multi_row;
struct Point { x: f32, y: f32 }

fn bump_x(inout v: f32, delta: f32) -> void effect(pure) {
    v += delta;
}

@shader(workgroup = 64)
fn shift_rows(inout pts: Table<Point>, dx: f32, flip_y: bool, mode: i32) -> void effect(pure) {
    for i in 0..pts.len() {
        let p = pts[i];
        let mut nx = p.x;
        bump_x(nx, dx);
        let sign = match mode {
            0 => 1.0f32,
            1 => -1.0f32,
            _ => 2.0f32,
        };
        let ny = if flip_y { -p.y * sign } else { p.y * sign };
        pts[i] = Point { x: nx, y: ny };
    }
}

@shader(workgroup = 64)
fn sum_x(pts: Table<Point>) -> f32 effect(pure) {
    return reduce_sum(pts.x);
}
"#;
    let art = compile_source_to_wgsl(src).expect("multi-entry WGSL");
    assert_eq!(art.entry_points.len(), 2);
    assert!(art.wgsl_source.contains("ptr<function, f32>"));
    assert!(art.wgsl_source.contains("struct Point"));
    // Verify unique sequential @group(0) @binding(k) across BOTH entry points!
    for (idx, b) in art.bindings.iter().enumerate() {
        assert_eq!(b.binding, idx as u32);
    }
    validate_artifact(&art).expect("valid multi-entry WGSL");

    let n = 40usize;
    let xs: Vec<f32> = (0..n).map(|i| i as f32).collect();
    let ys: Vec<f32> = (0..n).map(|i| (i as f32) * 0.5 + 1.0).collect();
    let tv = TableVal {
        struct_name: "Point".into(), col_paths: vec!["x".into(), "y".into()],
        columns: vec![xs.iter().copied().map(Value::F32).collect(), ys.iter().copied().map(Value::F32).collect()],
        len: n,
    };
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_res = ev.call("shift_rows", vec![Value::Table(tv), Value::F32(3.5), Value::Bool(true), Value::I32(1)]).unwrap();
    let Value::Table(ref_tv) = &ref_res.inout_outs[0].1 else { unreachable!() };
    let Value::F32(ref_sum_x) = ev.call("sum_x", vec![Value::Table(ref_tv.clone())]).unwrap().value else { unreachable!() };

    // Run shift_rows in WGSL simulator
    let ep0_b = art.bindings_for_entry("shift_rows");
    let mut b0 = BTreeMap::new();
    b0.insert(ep0_b[0].binding, WgslBufferData::F32(xs));
    b0.insert(ep0_b[1].binding, WgslBufferData::F32(ys));
    b0.insert(ep0_b[2].binding, WgslBufferData::UniformBytes(art.pack_uniform_bytes("shift_rows", n as u32, &[
        ("dx", UniformValue::F32(3.5)), ("flip_y", UniformValue::Bool(true)), ("mode", UniformValue::I32(1)),
    ]).unwrap()));
    let sim0 = eval_wgsl_bindings(&art, "shift_rows", 1, b0).unwrap();
    let WgslBufferData::F32(got_x) = &sim0.bindings[&ep0_b[0].binding] else { unreachable!() };
    let WgslBufferData::F32(got_y) = &sim0.bindings[&ep0_b[1].binding] else { unreachable!() };
    for i in 0..n {
        let (Value::F32(ex), Value::F32(ey)) = (&ref_tv.columns[0][i], &ref_tv.columns[1][i]) else { unreachable!() };
        assert!((got_x[i] - ex).abs() < 1e-6 && (got_y[i] - ey).abs() < 1e-6);
    }

    // Feed updated x column into second entry point `sum_x`!
    let ep1_b = art.bindings_for_entry("sum_x");
    let mut b1 = BTreeMap::new();
    b1.insert(ep1_b[0].binding, WgslBufferData::F32(got_x.clone()));
    b1.insert(ep1_b[1].binding, WgslBufferData::F32(got_y.clone()));
    b1.insert(ep1_b[2].binding, WgslBufferData::F32(vec![0.0; 1]));
    b1.insert(ep1_b[3].binding, WgslBufferData::UniformBytes(art.pack_uniform_bytes("sum_x", n as u32, &[]).unwrap()));
    let sim1 = eval_wgsl_bindings(&art, "sum_x", 1, b1).unwrap();
    let SimValue::F32(wgsl_sum_x) = finalize_reduce_partials(ReduceOp::Sum, &sim1.bindings[&ep1_b[2].binding]).unwrap() else { unreachable!() };
    assert!((wgsl_sum_x - ref_sum_x).abs() < 1e-3);
}
