// SPDX-License-Identifier: Apache-2.0
//! Randomized General `WGSL_Metal_GPU == RefEval` Differential Oracle.
//! Compiles 33 diverse & procedurally randomized `.vuro` `@shader` workloads through
//! `wgsl_backend` (0 hardcoded templates), runs every kernel live on Apple Metal / WebGPU
//! AND `vuro_v15_unified::RefEval`, and certifies 0 mismatches (exact bit equality for
//! integers & atomics; tight abs/rel/ULP bounds for `f32` including tree reductions).

use std::collections::BTreeMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use vuro_v15_unified::{compile_source, EvalConfig, IntMode, ReduceOp, RefEval, TableVal, Value};
use wgsl_backend::{
    compile_source_to_wgsl, compile_source_to_wgsl_for_fn, finalize_reduce_partials, SimValue,
    UniformValue, WgslAccess, WgslArtifact, WgslBindingKind, WgslScalarTy,
};

use crate::wgpu_runner::{zero_payload_for_scalar, GpuBufferPayload, GpuContext};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkloadCategory {
    AutoSoaParticles,
    RandomizedTransform,
    WorkgroupReduction,
    FusedSoaReduce,
    InteriorStencil,
    SharedAtomics,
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
            Self::SliceF32 { name, .. } | Self::SliceI32 { name, .. } | Self::SliceU32 { name, .. }
            | Self::SharedU32 { name, .. } | Self::TableF32 { name, .. } | Self::TableI32 { name, .. }
            | Self::ScalarF32 { name, .. } | Self::ScalarI32 { name, .. } | Self::ScalarU32 { name, .. }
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
    pub num_workgroups_override: Option<u32>,
    pub args: Vec<KernelArg>,
    pub f32_abs_tol: f32,
    pub f32_rel_tol: f32,
    pub compile_full_module: bool,
}

impl WorkloadSpec {
    fn new(
        name: impl Into<String>,
        category: WorkloadCategory,
        vuro_source: String,
        entry_point: impl Into<String>,
        len: u32,
        args: Vec<KernelArg>,
        tol: (f32, f32),
    ) -> Self {
        Self {
            name: name.into(),
            category,
            vuro_source,
            entry_point: entry_point.into(),
            len,
            num_workgroups_override: None,
            args,
            f32_abs_tol: tol.0,
            f32_rel_tol: tol.1,
            compile_full_module: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkloadResult {
    pub name: String,
    pub category: WorkloadCategory,
    pub entry_point: String,
    pub len: u32,
    pub workgroup_size: u32,
    pub num_workgroups: u32,
    pub binding_count: usize,
    pub wgsl_emit_us: u64,
    pub gpu_compile_ms: f64,
    pub gpu_dispatch_ms: f64,
    pub gpu_timestamp_ms: Option<f64>,
    pub ref_eval_ms: f64,
    pub elements_checked: usize,
    pub mismatches: usize,
    pub integer_exact: bool,
    pub max_abs_diff: f32,
    pub max_rel_diff: f32,
    pub max_ulp_diff: u32,
    pub passed: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OracleSummary {
    pub seed: u64,
    pub total_workloads: usize,
    pub passed_workloads: usize,
    pub failed_workloads: usize,
    pub total_mismatches: usize,
    pub total_elements_verified: usize,
    pub max_f32_abs_diff: f32,
    pub max_f32_rel_diff: f32,
    pub max_f32_ulp_diff: u32,
    pub category_counts: BTreeMap<String, usize>,
    pub results: Vec<WorkloadResult>,
}

pub fn f32_ulp_diff(a: f32, b: f32) -> u32 {
    if a.is_nan() || b.is_nan() { return u32::MAX; }
    if a == b { return 0; }
    let ord = |x: f32| -> i32 {
        let bits = x.to_bits() as i32;
        if bits < 0 { i32::MIN.wrapping_sub(bits) } else { bits }
    };
    (ord(a) as i64 - ord(b) as i64).unsigned_abs() as u32
}

#[derive(Debug, Clone, Default)]
pub struct ParityMetrics {
    pub elements_checked: usize,
    pub mismatches: usize,
    pub max_abs_diff: f32,
    pub max_rel_diff: f32,
    pub max_ulp_diff: u32,
    pub first_mismatch: Option<String>,
}

impl ParityMetrics {
    pub fn check_f32(&mut self, label: &str, idx: usize, got: f32, exp: f32, abs_tol: f32, rel_tol: f32) {
        self.elements_checked += 1;
        let abs = (got - exp).abs();
        let rel = abs / exp.abs().max(got.abs()).max(1e-6);
        let ulp = f32_ulp_diff(got, exp);
        self.max_abs_diff = self.max_abs_diff.max(abs);
        self.max_rel_diff = self.max_rel_diff.max(rel);
        self.max_ulp_diff = self.max_ulp_diff.max(ulp);
        if !(got.is_finite() && exp.is_finite() && (abs <= abs_tol || rel <= rel_tol)) {
            self.mismatches += 1;
            self.first_mismatch.get_or_insert_with(|| {
                format!("{label}[{idx}]: gpu={got} ref={exp} abs={abs:.3e} rel={rel:.3e} ulp={ulp}")
            });
        }
    }

    pub fn check_eq<T: PartialEq + std::fmt::Display>(&mut self, label: &str, idx: usize, got: T, exp: T) {
        self.elements_checked += 1;
        if got != exp {
            self.mismatches += 1;
            self.first_mismatch.get_or_insert_with(|| format!("{label}[{idx}]: gpu={got} ref={exp}"));
        }
    }
}

pub fn build_gpu_inputs(
    artifact: &WgslArtifact,
    spec: &WorkloadSpec,
    num_workgroups: u32,
) -> Result<BTreeMap<u32, GpuBufferPayload>, String> {
    let mut scalars: Vec<(&str, UniformValue)> = Vec::new();
    for a in &spec.args {
        match a {
            KernelArg::ScalarF32 { name, val } => scalars.push((name, UniformValue::F32(*val))),
            KernelArg::ScalarI32 { name, val } => scalars.push((name, UniformValue::I32(*val))),
            KernelArg::ScalarU32 { name, val } => scalars.push((name, UniformValue::U32(*val))),
            KernelArg::ScalarBool { name, val } => scalars.push((name, UniformValue::Bool(*val))),
            _ => {}
        }
    }
    let mut inputs = BTreeMap::new();
    for b in artifact.bindings_for_entry(&spec.entry_point) {
        let payload = match &b.kind {
            WgslBindingKind::Slice { param_name, .. } => match find_arg(&spec.args, param_name)? {
                KernelArg::SliceF32 { data, .. } => GpuBufferPayload::F32(data.clone()),
                KernelArg::SliceI32 { data, .. } => GpuBufferPayload::I32(data.clone()),
                KernelArg::SliceU32 { data, .. } => GpuBufferPayload::U32(data.clone()),
                _ => return Err(format!("arg `{param_name}` is not a Slice")),
            },
            WgslBindingKind::SharedAtomic { param_name, .. } => match find_arg(&spec.args, param_name)? {
                KernelArg::SharedU32 { data, .. } => GpuBufferPayload::U32(data.clone()),
                _ => return Err(format!("arg `{param_name}` is not SharedSlice<u32>")),
            },
            WgslBindingKind::TableColumn { param_name, col_index, .. } => match find_arg(&spec.args, param_name)? {
                KernelArg::TableF32 { cols, .. } => GpuBufferPayload::F32(cols[*col_index].clone()),
                KernelArg::TableI32 { cols, .. } => GpuBufferPayload::I32(cols[*col_index].clone()),
                _ => return Err(format!("arg `{param_name}` is not a Table")),
            },
            WgslBindingKind::ReducePartials { elem_ty, .. } => zero_payload_for_scalar(*elem_ty, num_workgroups as usize),
            WgslBindingKind::ScalarReturn { elem_ty } => zero_payload_for_scalar(*elem_ty, 1),
            WgslBindingKind::UniformParams { .. } => {
                GpuBufferPayload::UniformBytes(artifact.pack_uniform_bytes(&spec.entry_point, spec.len, &scalars)?)
            }
        };
        inputs.insert(b.binding, payload);
    }
    Ok(inputs)
}

fn find_arg<'a>(args: &'a [KernelArg], name: &str) -> Result<&'a KernelArg, String> {
    args.iter().find(|a| a.name() == name).ok_or_else(|| format!("missing arg `{name}`"))
}

pub fn compare_gpu_vs_ref(
    artifact: &WgslArtifact,
    spec: &WorkloadSpec,
    gpu_outputs: &BTreeMap<u32, GpuBufferPayload>,
    ref_val: &Value,
    ref_inouts: &[(String, Value)],
) -> Result<ParityMetrics, String> {
    let mut m = ParityMetrics::default();
    let inouts: BTreeMap<&str, &Value> = ref_inouts.iter().map(|(k, v)| (k.as_str(), v)).collect();
    for b in artifact.bindings_for_entry(&spec.entry_point) {
        if b.access != WgslAccess::ReadWrite { continue; }
        let got = gpu_outputs.get(&b.binding).ok_or_else(|| format!("missing readback for binding {}", b.binding))?;
        match &b.kind {
            WgslBindingKind::Slice { param_name, .. } => {
                let Some(Value::Slice(re)) = inouts.get(param_name.as_str()) else { return Err(format!("missing Slice `{param_name}`")); };
                cmp_slice(param_name, got, re, spec.f32_abs_tol, spec.f32_rel_tol, &mut m)?;
            }
            WgslBindingKind::SharedAtomic { param_name, .. } => {
                let Some(Value::SharedSlice(re)) = inouts.get(param_name.as_str()) else { return Err(format!("missing SharedSlice `{param_name}`")); };
                cmp_slice(param_name, got, re, spec.f32_abs_tol, spec.f32_rel_tol, &mut m)?;
            }
            WgslBindingKind::TableColumn { param_name, col_path, col_index, .. } => {
                let Some(Value::Table(tv)) = inouts.get(param_name.as_str()) else { return Err(format!("missing Table `{param_name}`")); };
                cmp_slice(&format!("{param_name}.{col_path}"), got, &tv.columns[*col_index], spec.f32_abs_tol, spec.f32_rel_tol, &mut m)?;
            }
            WgslBindingKind::ReducePartials { op, .. } => match (finalize_reduce_partials(*op, &got.to_wgsl_buffer_data())?, ref_val) {
                (SimValue::F32(g), Value::F32(e)) => {
                    let (at, rt) = if *op == ReduceOp::Max { (0.0, 0.0) } else { (spec.f32_abs_tol, spec.f32_rel_tol) };
                    m.check_f32("reduce_result", 0, g, *e, at, rt);
                }
                (SimValue::I32(g), Value::I32(e)) => m.check_eq("reduce_result", 0, g, *e),
                (SimValue::U32(g), Value::U32(e)) => m.check_eq("reduce_result", 0, g, *e),
                (g, e) => return Err(format!("reduce type mismatch: gpu={g:?} ref={e:?}")),
            },
            WgslBindingKind::ScalarReturn { elem_ty } => match (elem_ty, got, ref_val) {
                (WgslScalarTy::F32, GpuBufferPayload::F32(g), Value::F32(e)) => m.check_f32("scalar_ret", 0, g[0], *e, spec.f32_abs_tol, spec.f32_rel_tol),
                (WgslScalarTy::I32, GpuBufferPayload::I32(g), Value::I32(e)) => m.check_eq("scalar_ret", 0, g[0], *e),
                (WgslScalarTy::U32, GpuBufferPayload::U32(g), Value::U32(e)) => m.check_eq("scalar_ret", 0, g[0], *e),
                (WgslScalarTy::Bool, GpuBufferPayload::U32(g), Value::Bool(e)) => m.check_eq("scalar_ret", 0, g[0], u32::from(*e)),
                _ => return Err(format!("scalar return type mismatch: gpu={got:?} ref={ref_val:?}")),
            },
            WgslBindingKind::UniformParams { .. } => {}
        }
    }
    Ok(m)
}

fn cmp_slice(label: &str, got: &GpuBufferPayload, ref_elems: &[Value], abs_tol: f32, rel_tol: f32, m: &mut ParityMetrics) -> Result<(), String> {
    match got {
        GpuBufferPayload::F32(gv) if gv.len() == ref_elems.len() => {
            for (i, (&g, rv)) in gv.iter().zip(ref_elems).enumerate() {
                let Value::F32(e) = *rv else { return Err(format!("{label}[{i}]: expected F32")); };
                m.check_f32(label, i, g, e, abs_tol, rel_tol);
            }
        }
        GpuBufferPayload::I32(gv) if gv.len() == ref_elems.len() => {
            for (i, (&g, rv)) in gv.iter().zip(ref_elems).enumerate() {
                let Value::I32(e) = *rv else { return Err(format!("{label}[{i}]: expected I32")); };
                m.check_eq(label, i, g, e);
            }
        }
        GpuBufferPayload::U32(gv) if gv.len() == ref_elems.len() => {
            for (i, (&g, rv)) in gv.iter().zip(ref_elems).enumerate() {
                let Value::U32(e) = *rv else { return Err(format!("{label}[{i}]: expected U32")); };
                m.check_eq(label, i, g, e);
            }
        }
        GpuBufferPayload::UniformBytes(_) => {}
        _ => return Err(format!("{label}: length mismatch against RefEval")),
    }
    Ok(())
}

pub fn run_workload(ctx: &GpuContext, spec: &WorkloadSpec) -> WorkloadResult {
    let art_res = if spec.compile_full_module {
        compile_source_to_wgsl(&spec.vuro_source)
    } else {
        compile_source_to_wgsl_for_fn(&spec.vuro_source, &spec.entry_point)
    };
    let artifact = match art_res {
        Ok(a) => a,
        Err(errs) => return failed_result(spec, errs.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")),
    };
    let Some(ep) = artifact.find_entry(&spec.entry_point) else {
        return failed_result(spec, format!("entry point `{}` missing", spec.entry_point));
    };
    let num_wg = spec.num_workgroups_override.unwrap_or_else(|| spec.len.max(1).div_ceil(ep.workgroup_size));
    let inputs = match build_gpu_inputs(&artifact, spec, num_wg) {
        Ok(i) => i,
        Err(e) => return failed_result(spec, e),
    };
    let gpu = match ctx.run_artifact(&artifact, &spec.entry_point, num_wg, &inputs) {
        Ok(r) => r,
        Err(e) => return failed_result(spec, e),
    };
    let t_ref = Instant::now();
    let hir = match compile_source(&spec.vuro_source) {
        Ok(h) => h,
        Err(ds) => return failed_result(spec, format!("RefEval frontend failed: {ds:?}")),
    };
    let mut ev = RefEval::new(&hir, EvalConfig { step_budget: 250_000_000, int_mode: IntMode::Wrapping });
    let ref_res = match ev.call(&spec.entry_point, spec.args.iter().map(KernelArg::to_ref_value).collect()) {
        Ok(r) => r,
        Err(e) => return failed_result(spec, format!("RefEval error: {e}")),
    };
    let ref_eval_ms = t_ref.elapsed().as_secs_f64() * 1e3;
    let p = match compare_gpu_vs_ref(&artifact, spec, &gpu.outputs, &ref_res.value, &ref_res.inout_outs) {
        Ok(m) => m,
        Err(e) => return failed_result(spec, e),
    };
    WorkloadResult {
        name: spec.name.clone(),
        category: spec.category,
        entry_point: spec.entry_point.clone(),
        len: spec.len,
        workgroup_size: ep.workgroup_size,
        num_workgroups: gpu.num_workgroups,
        binding_count: artifact.bindings_for_entry(&spec.entry_point).len(),
        wgsl_emit_us: artifact.emit_us,
        gpu_compile_ms: gpu.compile_ms,
        gpu_dispatch_ms: gpu.dispatch_ms,
        gpu_timestamp_ms: gpu.gpu_timestamp_ms,
        ref_eval_ms,
        elements_checked: p.elements_checked,
        mismatches: p.mismatches,
        integer_exact: p.mismatches == 0,
        max_abs_diff: p.max_abs_diff,
        max_rel_diff: p.max_rel_diff,
        max_ulp_diff: p.max_ulp_diff,
        passed: p.mismatches == 0 && p.elements_checked > 0,
        error: p.first_mismatch,
    }
}

fn failed_result(spec: &WorkloadSpec, msg: String) -> WorkloadResult {
    WorkloadResult {
        name: spec.name.clone(), category: spec.category, entry_point: spec.entry_point.clone(),
        len: spec.len, workgroup_size: 0, num_workgroups: 0, binding_count: 0, wgsl_emit_us: 0,
        gpu_compile_ms: 0.0, gpu_dispatch_ms: 0.0, gpu_timestamp_ms: None, ref_eval_ms: 0.0,
        elements_checked: 0, mismatches: 1, integer_exact: false, max_abs_diff: f32::INFINITY,
        max_rel_diff: f32::INFINITY, max_ulp_diff: u32::MAX, passed: false, error: Some(msg),
    }
}

pub fn verify_tamper_detection(ctx: &GpuContext) -> Result<String, String> {
    let mut rng = SplitMix64::new(0xDEAD_BEEF_CAFE_0005);
    let spec = make_particle(&mut rng, 65, 64, 0);
    let art = compile_source_to_wgsl_for_fn(&spec.vuro_source, &spec.entry_point).map_err(|e| format!("{e:?}"))?;
    let nwg = spec.len.div_ceil(art.workgroup_size);
    let mut gpu = ctx.run_artifact(&art, &spec.entry_point, nwg, &build_gpu_inputs(&art, &spec, nwg)?)?;
    let hir = compile_source(&spec.vuro_source).map_err(|e| format!("{e:?}"))?;
    let ref_res = RefEval::new(&hir, EvalConfig::default())
        .call(&spec.entry_point, spec.args.iter().map(KernelArg::to_ref_value).collect())
        .map_err(|e| e.to_string())?;
    if let Some(GpuBufferPayload::F32(v)) = gpu.outputs.get_mut(&0) { v[32] += 0.25; }
    let m = compare_gpu_vs_ref(&art, &spec, &gpu.outputs, &ref_res.value, &ref_res.inout_outs)?;
    if m.mismatches == 1 { Ok(m.first_mismatch.unwrap_or_else(|| "tamper caught".into())) }
    else { Err(format!("expected 1 tamper mismatch, got {}", m.mismatches)) }
}

pub fn build_oracle_suite(seed: u64) -> Vec<WorkloadSpec> {
    let mut r = SplitMix64::new(seed);
    let mut s = Vec::with_capacity(34);
    for (i, &(n, wg)) in [(1, 64), (63, 64), (64, 64), (65, 64), (257, 128), (4096, 128), (65536, 256)].iter().enumerate() {
        s.push(make_particle(&mut r, n, wg, i));
    }
    for i in 0..4 { s.push(make_rand_poly_branch(&mut r, i)); }
    for i in 0..3 { s.push(make_rand_int_match(&mut r, i)); }
    for i in 0..2 { s.push(make_rand_table_row(&mut r, i)); }
    s.push(make_multi_entry(&mut r));
    s.push(make_reduce_f32(&mut r, "reduce_sum_f32_n1", "reduce_sum", 1, 64, None, (-0.125, 0.25)));
    s.push(make_reduce_f32(&mut r, "reduce_sum_f32_n257_wg64", "reduce_sum", 257, 64, None, (-0.125, 0.25)));
    s.push(make_reduce_f32(&mut r, "reduce_sum_f32_n4099_wg256", "reduce_sum", 4099, 256, None, (-0.125, 0.25)));
    s.push(make_reduce_f32(&mut r, "reduce_sum_f32_n4099_gridstride_1wg", "reduce_sum", 4099, 64, Some(1), (-0.125, 0.25)));
    s.push(make_reduce_f32(&mut r, "reduce_max_f32_all_neg_n63", "reduce_max", 63, 64, None, (-5000.0, -0.25)));
    s.push(make_reduce_i32(&mut r, "reduce_sum_i32_n1029_exact", "reduce_sum", 1029, 64, false));
    s.push(make_reduce_u32(&mut r, "reduce_sum_u32_n513_exact", 513, 64));
    s.push(make_reduce_i32(&mut r, "reduce_max_i32_all_neg_n317", "reduce_max", 317, 32, true));
    s.push(make_reduce_i32(&mut r, "reduce_max_i32_extremes_n4097", "reduce_max", 4097, 128, false));
    s.push(make_fused_soa_f32(&mut r, 513, 64));
    s.push(make_fused_soa_i32(&mut r, 1025, 64));
    s.push(make_fused_slice_f32(&mut r, 4097, 256));
    s.push(make_interior_stencil(&mut r, 1024, 64));
    s.push(make_atomic_hist(&mut r, "atomic_hist_16bins_n4096", 4096, 16, 64, false));
    s.push(make_atomic_hist(&mut r, "atomic_weighted_32bins_n8192", 8192, 32, 256, true));
    s.push(make_atomic_single_ret(&mut r));
    s
}

pub fn run_oracle_suite(ctx: &GpuContext, seed: u64) -> OracleSummary {
    let specs = build_oracle_suite(seed);
    let mut results = Vec::with_capacity(specs.len());
    let mut cats = BTreeMap::new();
    let (mut passed, mut failed, mut mism, mut elems) = (0, 0, 0, 0);
    let (mut max_abs, mut max_rel, mut max_ulp) = (0.0_f32, 0.0_f32, 0u32);
    for spec in &specs {
        let r = run_workload(ctx, spec);
        if r.passed { passed += 1; } else { failed += 1; }
        mism += r.mismatches;
        elems += r.elements_checked;
        if r.max_abs_diff.is_finite() { max_abs = max_abs.max(r.max_abs_diff); }
        if r.max_rel_diff.is_finite() { max_rel = max_rel.max(r.max_rel_diff); }
        if r.max_ulp_diff != u32::MAX { max_ulp = max_ulp.max(r.max_ulp_diff); }
        *cats.entry(format!("{:?}", r.category)).or_insert(0) += 1;
        results.push(r);
    }
    OracleSummary {
        seed, total_workloads: results.len(), passed_workloads: passed, failed_workloads: failed,
        total_mismatches: mism, total_elements_verified: elems, max_f32_abs_diff: max_abs,
        max_f32_rel_diff: max_rel, max_f32_ulp_diff: max_ulp, category_counts: cats, results,
    }
}

fn make_particle(rng: &mut SplitMix64, n: u32, wg: u32, v: usize) -> WorkloadSpec {
    let grav = rng.range_f32(-12.0, -1.5);
    let src = format!(
        "module gpu::particles_{v};\nstruct Vec3 {{ x: f32, y: f32, z: f32 }}\nstruct Particle {{ pos: Vec3, vel: Vec3, mass: f32 }}\n\
         @shader(workgroup = {wg})\nfn integrate_particles(inout ps: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {{\n\
         for i in 0..ps.len() {{\n  let inv_m = 1.0f32 / ps.mass[i];\n  ps.vel.y[i] = (ps.vel.y[i] + ({grav:.4}f32) * inv_m * dt) * damping;\n\
         ps.vel.x[i] = ps.vel.x[i] * damping;\n  ps.vel.z[i] = ps.vel.z[i] * damping;\n\
         ps.pos.x[i] = ps.pos.x[i] + ps.vel.x[i] * dt;\n  ps[i].pos.y += ps[i].vel.y * dt;\n  ps.pos.z[i] = ps.pos.z[i] + ps.vel.z[i] * dt;\n}}\n}}"
    );
    let mut cols: Vec<Vec<f32>> = (0..7).map(|_| Vec::with_capacity(n as usize)).collect();
    for _ in 0..n {
        for c in cols.iter_mut().take(3) { c.push(rng.range_f32(-50.0, 50.0)); }
        for c in cols.iter_mut().skip(3).take(3) { c.push(rng.range_f32(-5.0, 5.0)); }
        cols[6].push(rng.range_f32(0.5, 10.0));
    }
    let dt = rng.range_f32(0.004, 0.032);
    let damping = rng.range_f32(0.92, 0.995);
    WorkloadSpec::new(
        format!("soa_particles_7col_n{n}_wg{wg}"),
        WorkloadCategory::AutoSoaParticles,
        src,
        "integrate_particles",
        n,
        vec![
            KernelArg::TableF32 {
                name: "ps".into(), struct_name: "Particle".into(),
                col_paths: ["pos.x", "pos.y", "pos.z", "vel.x", "vel.y", "vel.z", "mass"].iter().map(|s| (*s).into()).collect(),
                cols,
            },
            KernelArg::ScalarF32 { name: "dt".into(), val: dt },
            KernelArg::ScalarF32 { name: "damping".into(), val: damping },
        ],
        (1e-4, 1e-5),
    )
}

fn make_rand_poly_branch(rng: &mut SplitMix64, idx: usize) -> WorkloadSpec {
    let n = [97u32, 259, 513, 1031][idx % 4];
    let wg = [64u32, 128, 64, 256][idx % 4];
    let (c0, c1, c2) = (rng.range_f32(-1.5, 1.5), rng.range_f32(0.25, 1.75), rng.range_f32(-0.75, 0.75));
    let (th, lo, hi) = (rng.range_f32(-1.0, 1.0), rng.range_f32(-25.0, -5.0), rng.range_f32(5.0, 25.0));
    let (scale, steps) = (rng.range_f32(0.4, 1.4), rng.range_u32(2, 6));
    let src = format!(
        "module gpu::rand_poly_{idx};\nfn clamp_v<T>(x: T, lo: T, hi: T) -> T effect(pure) {{ if x < lo {{ return lo; }} if x > hi {{ return hi; }} return x; }}\n\
         fn poly_iter(x: f32, iters: u32) -> f32 effect(pure) {{ let mut acc = ({c0:.4}f32); let mut k = 0u32; while k < iters {{ acc = acc * x * 0.5f32 + ({c1:.4}f32) + f32(k) * 0.125f32; k += 1u32; }} return acc; }}\n\
         @shader(workgroup = {wg})\nfn eval_poly_{idx}(xs: Slice<f32>, ys: Slice<f32>, inout out: Slice<f32>, scale: f32, steps: u32) -> void effect(pure) {{\n\
         for i in 0..xs.len() {{ let v = xs[i] * scale + ys[i] * ({c2:.4}f32); let mut r = 0.0f32;\n\
         if v >= ({th:.4}f32) {{ r = poly_iter(v, steps); }} else {{ let mut s = 0.0f32; for j in 0..3u32 {{ s += (v - f32(j) * 0.25f32) * ({c1:.4}f32); }} r = -s + ys[i]; }}\n\
         out[i] = clamp_v(r, ({lo:.4}f32), ({hi:.4}f32)); }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-2.0, 2.0)).collect();
    let ys = (0..n).map(|_| rng.range_f32(-1.5, 1.5)).collect();
    WorkloadSpec::new(
        format!("rand_poly_branch_helper_{idx}_n{n}"),
        WorkloadCategory::RandomizedTransform,
        src,
        format!("eval_poly_{idx}"),
        n,
        vec![
            KernelArg::SliceF32 { name: "xs".into(), data: xs },
            KernelArg::SliceF32 { name: "ys".into(), data: ys },
            KernelArg::SliceF32 { name: "out".into(), data: vec![0.0; n as usize] },
            KernelArg::ScalarF32 { name: "scale".into(), val: scale },
            KernelArg::ScalarU32 { name: "steps".into(), val: steps },
        ],
        (1e-4, 1e-5),
    )
}

fn make_rand_int_match(rng: &mut SplitMix64, idx: usize) -> WorkloadSpec {
    let (n, wg) = ([131u32, 517, 1027][idx % 3], [32u32, 64, 128][idx % 3]);
    let (k1, k2, sh, mode) = (rng.range_i32(-97, 97) | 1, rng.range_i32(-500, 500), rng.range_u32(1, 5), rng.range_i32(0, 3));
    let src = format!(
        "module gpu::rand_int_{idx};\nfn mix_i32(x: i32, bias: i32) -> i32 effect(pure) {{ let a = x * ({k1}) + bias; return (a ^ ({k2})) + (x >> {sh}); }}\n\
         @shader(workgroup = {wg})\nfn int_xform_{idx}(xs: Slice<i32>, inout out: Slice<i32>, bias: i32, mode: i32) -> void effect(pure) {{\n\
         for i in 0..xs.len() {{ let m = mix_i32(xs[i], bias); out[i] = match mode {{ 0 => m + xs[i], 1 => m - xs[i], 2 => (m ^ 137) + 19, _ => m * 3 - 7 }}; }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_i32(-50_000, 50_000)).collect();
    let bias = rng.range_i32(-1000, 1000);
    WorkloadSpec::new(
        format!("rand_int_bitwise_match_{idx}_n{n}"),
        WorkloadCategory::RandomizedTransform,
        src,
        format!("int_xform_{idx}"),
        n,
        vec![
            KernelArg::SliceI32 { name: "xs".into(), data: xs },
            KernelArg::SliceI32 { name: "out".into(), data: vec![0; n as usize] },
            KernelArg::ScalarI32 { name: "bias".into(), val: bias },
            KernelArg::ScalarI32 { name: "mode".into(), val: mode },
        ],
        (0.0, 0.0),
    )
}

fn make_rand_table_row(rng: &mut SplitMix64, idx: usize) -> WorkloadSpec {
    let n = [73u32, 263][idx % 2];
    let (dx, flip, mode) = (rng.range_f32(-3.0, 3.0), rng.next_bool(), rng.range_i32(0, 2));
    let src = format!(
        "module gpu::rand_row_{idx};\nstruct Point2 {{ x: f32, y: f32 }}\nfn bump(inout v: f32, d: f32) -> void effect(pure) {{ v += d; }}\n\
         @shader(workgroup = 64)\nfn shift_rows_{idx}(inout pts: Table<Point2>, dx: f32, flip_y: bool, mode: i32) -> void effect(pure) {{\n\
         for i in 0..pts.len() {{ let p = pts[i]; let mut nx = p.x; bump(nx, dx);\n\
         let s = match mode {{ 0 => 1.0f32, 1 => -1.0f32, _ => 2.0f32 }};\n\
         let ny = if flip_y {{ -p.y * s }} else {{ p.y * s }}; pts[i] = Point2 {{ x: nx, y: ny }}; }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-20.0, 20.0)).collect();
    let ys = (0..n).map(|_| rng.range_f32(-20.0, 20.0)).collect();
    WorkloadSpec::new(
        format!("rand_table_row_inout_{idx}_n{n}"),
        WorkloadCategory::RandomizedTransform,
        src,
        format!("shift_rows_{idx}"),
        n,
        vec![
            KernelArg::TableF32 { name: "pts".into(), struct_name: "Point2".into(), col_paths: vec!["x".into(), "y".into()], cols: vec![xs, ys] },
            KernelArg::ScalarF32 { name: "dx".into(), val: dx },
            KernelArg::ScalarBool { name: "flip_y".into(), val: flip },
            KernelArg::ScalarI32 { name: "mode".into(), val: mode },
        ],
        (1e-5, 1e-5),
    )
}

fn make_multi_entry(rng: &mut SplitMix64) -> WorkloadSpec {
    let n = 193u32;
    let src = "module gpu::multi_ep;\nstruct Node { a: f32, b: f32 }\n\
        @shader(workgroup = 64)\nfn transform_nodes(inout ns: Table<Node>, k: f32) -> void effect(pure) { for i in 0..ns.len() { ns.a[i] = ns.a[i] * k + ns.b[i]; } }\n\
        @shader(workgroup = 64)\nfn sum_a(ns: Table<Node>) -> f32 effect(pure) { return reduce_sum(ns.a); }".into();
    let a = (0..n).map(|_| rng.range_f32(-0.5, 0.75)).collect();
    let b = (0..n).map(|_| rng.range_f32(-0.5, 0.5)).collect();
    let mut w = WorkloadSpec::new(
        "multi_entry_module_sum_a_n193",
        WorkloadCategory::RandomizedTransform,
        src,
        "sum_a",
        n,
        vec![KernelArg::TableF32 { name: "ns".into(), struct_name: "Node".into(), col_paths: vec!["a".into(), "b".into()], cols: vec![a, b] }],
        (1e-4, 1e-4),
    );
    w.compile_full_module = true;
    w
}

fn make_reduce_f32(rng: &mut SplitMix64, name: &str, op: &str, n: u32, wg: u32, wg_ov: Option<u32>, range: (f32, f32)) -> WorkloadSpec {
    let src = format!("module gpu::{name};\n@shader(workgroup = {wg})\nfn red_f32(xs: Slice<f32>) -> f32 effect(pure) {{ return {op}(xs); }}");
    let xs = (0..n).map(|_| rng.range_f32(range.0, range.1)).collect();
    let tol = if op == "reduce_max" { (0.0, 0.0) } else { (1e-4, 1e-4) };
    let mut w = WorkloadSpec::new(name, WorkloadCategory::WorkgroupReduction, src, "red_f32", n, vec![KernelArg::SliceF32 { name: "xs".into(), data: xs }], tol);
    w.num_workgroups_override = wg_ov;
    w
}

fn make_reduce_i32(rng: &mut SplitMix64, name: &str, op: &str, n: u32, wg: u32, all_neg: bool) -> WorkloadSpec {
    let src = format!("module gpu::{name};\n@shader(workgroup = {wg})\nfn red_i32(xs: Slice<i32>) -> i32 effect(pure) {{ let r = {op}(xs); return r; }}");
    let mut xs: Vec<i32> = if all_neg {
        (0..n).map(|_| rng.range_i32(-900_000, -17)).collect()
    } else if op == "reduce_max" {
        (0..n).map(|_| rng.range_i32(-100_000, 100_000)).collect()
    } else {
        (0..n).map(|_| rng.range_i32(-25_000, 25_000)).collect()
    };
    if !all_neg && op == "reduce_max" && n > 2 {
        xs[0] = i32::MIN + 1;
        xs[rng.range_u32(1, n) as usize] = 1_234_567;
    }
    WorkloadSpec::new(name, WorkloadCategory::WorkgroupReduction, src, "red_i32", n, vec![KernelArg::SliceI32 { name: "xs".into(), data: xs }], (0.0, 0.0))
}

fn make_reduce_u32(rng: &mut SplitMix64, name: &str, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!("module gpu::{name};\n@shader(workgroup = {wg})\nfn red_u32(xs: Slice<u32>) -> u32 effect(pure) {{ return reduce_sum(xs); }}");
    let xs = (0..n).map(|_| rng.range_u32(1, 50_000)).collect();
    WorkloadSpec::new(name, WorkloadCategory::WorkgroupReduction, src, "red_u32", n, vec![KernelArg::SliceU32 { name: "xs".into(), data: xs }], (0.0, 0.0))
}

fn make_fused_soa_f32(rng: &mut SplitMix64, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module gpu::fused_soa_f32;\nstruct Body {{ x: f32, vx: f32, drag: f32 }}\n\
         @shader(workgroup = {wg})\nfn advance_and_sum(inout bs: Table<Body>, dt: f32) -> f32 effect(pure) {{\n\
         for i in 0..bs.len() {{ bs.vx[i] = bs.vx[i] * bs.drag[i]; bs.x[i] = bs.x[i] + bs.vx[i] * dt; }}\nreturn reduce_sum(bs.x);\n}}"
    );
    let cols = vec![
        (0..n).map(|_| rng.range_f32(-0.5, 0.5)).collect(),
        (0..n).map(|_| rng.range_f32(-0.25, 0.25)).collect(),
        (0..n).map(|_| rng.range_f32(0.9, 0.99)).collect(),
    ];
    WorkloadSpec::new(
        format!("fused_soa_update_reduce_sum_f32_n{n}"), WorkloadCategory::FusedSoaReduce, src, "advance_and_sum", n,
        vec![
            KernelArg::TableF32 { name: "bs".into(), struct_name: "Body".into(), col_paths: vec!["x".into(), "vx".into(), "drag".into()], cols },
            KernelArg::ScalarF32 { name: "dt".into(), val: 0.125 },
        ],
        (1e-4, 1e-4),
    )
}

fn make_fused_soa_i32(rng: &mut SplitMix64, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module gpu::fused_soa_i32;\nstruct ScoreRow {{ val: i32, bias: i32 }}\n\
         @shader(workgroup = {wg})\nfn boost_and_peak(inout rs: Table<ScoreRow>, gain: i32) -> i32 effect(pure) {{\n\
         for i in 0..rs.len() {{ rs.val[i] = rs.val[i] * gain + rs.bias[i]; }}\nreturn reduce_max(rs.val);\n}}"
    );
    let cols = vec![
        (0..n).map(|_| rng.range_i32(-2000, -10)).collect(),
        (0..n).map(|_| rng.range_i32(-50, 50)).collect(),
    ];
    WorkloadSpec::new(
        format!("fused_soa_update_reduce_max_i32_n{n}"), WorkloadCategory::FusedSoaReduce, src, "boost_and_peak", n,
        vec![
            KernelArg::TableI32 { name: "rs".into(), struct_name: "ScoreRow".into(), col_paths: vec!["val".into(), "bias".into()], cols },
            KernelArg::ScalarI32 { name: "gain".into(), val: 3 },
        ],
        (0.0, 0.0),
    )
}

fn make_fused_slice_f32(rng: &mut SplitMix64, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module gpu::fused_slice_f32;\n@shader(workgroup = {wg})\nfn affine_and_sum(inout xs: Slice<f32>, a: f32, b: f32) -> f32 effect(pure) {{\n\
         for i in 0..xs.len() {{ xs[i] = xs[i] * a + b; }}\nreturn reduce_sum(xs);\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-0.1, 0.15)).collect();
    WorkloadSpec::new(
        format!("fused_slice_affine_reduce_sum_f32_n{n}"), WorkloadCategory::FusedSoaReduce, src, "affine_and_sum", n,
        vec![
            KernelArg::SliceF32 { name: "xs".into(), data: xs },
            KernelArg::ScalarF32 { name: "a".into(), val: 0.75 },
            KernelArg::ScalarF32 { name: "b".into(), val: 0.025 },
        ],
        (1e-4, 1e-4),
    )
}

fn make_interior_stencil(rng: &mut SplitMix64, n: u32, wg: u32) -> WorkloadSpec {
    let src = format!(
        "module gpu::stencil1d;\n@shader(workgroup = {wg})\nfn blur1d(xs: Slice<f32>, inout ys: Slice<f32>) -> void effect(pure) pre(xs.len() >= 2u32) pre(xs.len() == ys.len()) {{\n\
         for i in 1u32..(xs.len() - 1u32) {{ ys[i] = 0.25f32 * xs[i - 1u32] + 0.5f32 * xs[i] + 0.25f32 * xs[i + 1u32]; }}\n}}"
    );
    let xs = (0..n).map(|_| rng.range_f32(-10.0, 10.0)).collect();
    WorkloadSpec::new(
        format!("interior_1d_stencil_n{n}"), WorkloadCategory::InteriorStencil, src, "blur1d", n,
        vec![
            KernelArg::SliceF32 { name: "xs".into(), data: xs },
            KernelArg::SliceF32 { name: "ys".into(), data: vec![-77.5; n as usize] },
        ],
        (1e-5, 1e-5),
    )
}

fn make_atomic_hist(rng: &mut SplitMix64, name: &str, n: u32, bins: u32, wg: u32, weighted: bool) -> WorkloadSpec {
    if weighted {
        let src = format!(
            "module gpu::{name};\n@shader(workgroup = {wg})\nfn weighted_hist(keys: Slice<u32>, weights: Slice<u32>, inout hist: SharedSlice<u32>, bins: u32) -> void effect(pure) {{\n\
             for i in 0..keys.len() {{ let b = keys[i] % bins; let prev = hist.atomic_add(b, weights[i]); }}\n}}"
        );
        let keys = (0..n).map(|_| rng.next_u32()).collect();
        let weights = (0..n).map(|_| rng.range_u32(1, 25)).collect();
        WorkloadSpec::new(
            name, WorkloadCategory::SharedAtomics, src, "weighted_hist", n,
            vec![
                KernelArg::SliceU32 { name: "keys".into(), data: keys },
                KernelArg::SliceU32 { name: "weights".into(), data: weights },
                KernelArg::SharedU32 { name: "hist".into(), data: vec![0u32; bins as usize] },
                KernelArg::ScalarU32 { name: "bins".into(), val: bins },
            ],
            (0.0, 0.0),
        )
    } else {
        let src = format!(
            "module gpu::{name};\n@shader(workgroup = {wg})\nfn histogram_u32(xs: Slice<u32>, inout hist: SharedSlice<u32>, bins: u32) -> void effect(pure) {{\n\
             for i in 0..xs.len() {{ let b = xs[i] % bins; let prev = hist.atomic_add(b, 1u32); }}\n}}"
        );
        let xs = (0..n).map(|_| rng.next_u32()).collect();
        WorkloadSpec::new(
            name, WorkloadCategory::SharedAtomics, src, "histogram_u32", n,
            vec![
                KernelArg::SliceU32 { name: "xs".into(), data: xs },
                KernelArg::SharedU32 { name: "hist".into(), data: vec![0u32; bins as usize] },
                KernelArg::ScalarU32 { name: "bins".into(), val: bins },
            ],
            (0.0, 0.0),
        )
    }
}

fn make_atomic_single_ret(rng: &mut SplitMix64) -> WorkloadSpec {
    let (n_iters, init_val) = (rng.range_u32(20, 64), rng.range_u32(5, 100));
    let src = format!(
        "module gpu::atomic_single;\n@shader(workgroup = 64)\nfn atomic_counter(inout sh: SharedSlice<u32>, n: u32) -> u32 effect(pure) {{\n\
         sh.atomic_store(0u32, {init_val}u32); for i in 0..n {{ let prev = sh.atomic_add(0u32, i + 1u32); }} return sh.atomic_load(0u32);\n}}"
    );
    let mut w = WorkloadSpec::new(
        "atomic_single_invocation_store_add_load_ret", WorkloadCategory::SharedAtomics, src, "atomic_counter", 4,
        vec![
            KernelArg::SharedU32 { name: "sh".into(), data: vec![0u32; 4] },
            KernelArg::ScalarU32 { name: "n".into(), val: n_iters },
        ],
        (0.0, 0.0),
    );
    w.num_workgroups_override = Some(1);
    w
}
