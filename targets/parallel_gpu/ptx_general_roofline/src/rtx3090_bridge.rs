// SPDX-License-Identifier: Apache-2.0
//! Staging & Live `sansha-249` RTX 3090 Execution Bridge for `GPU-006`.
//!
//! Compiles all differential oracle workloads and Roofline benchmarks through our Ring-0
//! `emit_ptx` backend (`0` `nvcc` for `.vuro -> .ptx`), evaluates exact `RefEval` ground
//! truth locally, uploads the bundle + C11 CUDA Driver API harness to `sansha-249`,
//! executes live on RTX 3090, and collects the verified JSON receipt.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use vuro_v15_unified::{ReduceOp, Value};

use crate::compile_source_to_ptx_for_fn;
use crate::emit_ptx::{PtxAccess, PtxParamKind, PtxScalarTy};
use crate::workloads::{
    build_benchmark_suite, build_oracle_suite, eval_workload_ref, KernelArg, WorkloadSpec,
};

#[derive(Debug, Clone)]
pub struct StageManifest {
    pub stage_dir: PathBuf,
    pub oracle_cases: usize,
    pub bench_kernels: usize,
    pub max_emit_us: u64,
    pub ptx_files: Vec<PathBuf>,
}

pub fn build_where_vuro_loses_json() -> &'static str {
    concat!(
        "{",
        "\"summary\":\"Vuro Ring-0 sm_86 PTX targets memory-bandwidth-bound Auto-SoA transforms and warp-shuffle reductions; compute-bound Tensor-Core and multi-stage tiled kernels explicitly hand off to Triton or CUDA C++.\",",
        "\"handoff_targets\":[\"Triton\",\"CUDA C++ / CUTLASS\"],",
        "\"losing_workloads\":[",
        "{\"workload\":\"Tensor-Core FP16/BF16/TF32 GEMM (mma.sync / WMMA)\",\"why_vuro_loses\":\"No tensor-core warp-matrix instruction selection, software pipelining (cp.async), or swizzled shared-memory tile scheduling.\",\"recommended_handoff\":\"CUTLASS / cuBLAS / Triton\"},",
        "{\"workload\":\"FlashAttention / Fused Online-Softmax MatMul\",\"why_vuro_loses\":\"Requires multi-level SRAM tiling across Q/K/V blocks, warp-specialized register tiling, and async TMA/cp.async double buffering.\",\"recommended_handoff\":\"Triton / FlashAttention CUDA C++\"},",
        "{\"workload\":\"Multi-Stage Shared-Memory Tiled 2D/3D Stencils & Halo Exchanges\",\"why_vuro_loses\":\"Vuro lowers direct global loads without automatic 2D halo tiling, temporal blocking, or shared-memory bank-conflict padding.\",\"recommended_handoff\":\"CUDA C++ / Halide / Triton\"}",
        "]",
        "}"
    )
}

fn dtype_code(ty: PtxScalarTy) -> u32 {
    match ty {
        PtxScalarTy::F32 => 0,
        PtxScalarTy::I32 => 1,
        PtxScalarTy::U32 | PtxScalarTy::Bool => 2,
    }
}

fn push_f32_slice(buf: &mut Vec<u8>, data: &[f32]) -> usize {
    let off = buf.len();
    for &v in data { buf.extend_from_slice(&v.to_le_bytes()); }
    off
}

fn push_i32_slice(buf: &mut Vec<u8>, data: &[i32]) -> usize {
    let off = buf.len();
    for &v in data { buf.extend_from_slice(&v.to_le_bytes()); }
    off
}

fn push_u32_slice(buf: &mut Vec<u8>, data: &[u32]) -> usize {
    let off = buf.len();
    for &v in data { buf.extend_from_slice(&v.to_le_bytes()); }
    off
}

fn push_ref_values(buf: &mut Vec<u8>, vals: &[Value], ty: PtxScalarTy) -> Result<usize, String> {
    let off = buf.len();
    for v in vals {
        match (ty, v) {
            (PtxScalarTy::F32, Value::F32(x)) => buf.extend_from_slice(&x.to_le_bytes()),
            (PtxScalarTy::I32, Value::I32(x)) => buf.extend_from_slice(&x.to_le_bytes()),
            (PtxScalarTy::U32, Value::U32(x)) => buf.extend_from_slice(&x.to_le_bytes()),
            (PtxScalarTy::Bool, Value::Bool(b)) => buf.extend_from_slice(&u32::from(*b).to_le_bytes()),
            _ => return Err(format!("RefEval type mismatch: expected {ty:?}, got {v:?}")),
        }
    }
    Ok(off)
}

fn find_arg<'a>(args: &'a [KernelArg], name: &str) -> Result<&'a KernelArg, String> {
    args.iter().find(|a| a.name() == name).ok_or_else(|| format!("missing kernel arg `{name}`"))
}

fn container_len(args: &[KernelArg], name: &str, fallback: u32) -> u32 {
    for a in args {
        if a.name() != name { continue; }
        return match a {
            KernelArg::SliceF32 { data, .. } => data.len() as u32,
            KernelArg::SliceI32 { data, .. } => data.len() as u32,
            KernelArg::SliceU32 { data, .. } => data.len() as u32,
            KernelArg::SharedU32 { data, .. } => data.len() as u32,
            KernelArg::TableF32 { cols, .. } => cols.first().map_or(0, Vec::len) as u32,
            KernelArg::TableI32 { cols, .. } => cols.first().map_or(0, Vec::len) as u32,
            _ => fallback,
        };
    }
    fallback
}

/// Compile all 13 oracle workloads + 3 Roofline benchmarks with our Ring-0 `emit_ptx`
/// compiler and stage `.ptx` files, `RefEval` ground-truth binaries, and TSV manifests.
pub fn stage_rtx3090_bundle(stage_dir: &Path, seed: u64) -> Result<StageManifest, String> {
    let oracle_dir = stage_dir.join("oracle");
    let bench_dir = stage_dir.join("bench");
    fs::create_dir_all(&oracle_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&bench_dir).map_err(|e| e.to_string())?;

    let specs = build_oracle_suite(seed);
    let mut oracle_tsv = String::new();
    let mut ptx_files = Vec::new();
    let mut max_emit_us = 0u64;

    for (idx, spec) in specs.iter().enumerate() {
        let (ptx_path, case_tsv, emit_us) = stage_one_oracle_case(&oracle_dir, idx, spec)?;
        max_emit_us = max_emit_us.max(emit_us);
        ptx_files.push(ptx_path);
        oracle_tsv.push_str(&case_tsv);
    }
    fs::write(stage_dir.join("oracle_manifest.tsv"), &oracle_tsv).map_err(|e| e.to_string())?;

    let benches = build_benchmark_suite();
    let mut bench_tsv = String::new();
    for b in &benches {
        let art = compile_source_to_ptx_for_fn(&b.vuro_source, &b.entry_point)
            .map_err(|es| format!("bench `{}` PTX emit failed: {es:?}", b.name))?;
        max_emit_us = max_emit_us.max(art.emit_us);
        let rel = format!("bench/{}.ptx", b.name);
        let full = stage_dir.join(&rel);
        fs::write(&full, &art.ptx_source).map_err(|e| e.to_string())?;
        ptx_files.push(full);
        let ep = art.find_entry(&b.entry_point).ok_or("missing bench entry")?;
        writeln!(
            bench_tsv,
            "{}\t{}\t{}\t{}\t{}",
            b.name, rel, ep.ptx_name, ep.workgroup_size, art.emit_us
        )
        .unwrap();
    }
    fs::write(stage_dir.join("bench_manifest.tsv"), &bench_tsv).map_err(|e| e.to_string())?;

    Ok(StageManifest {
        stage_dir: stage_dir.to_path_buf(),
        oracle_cases: specs.len(),
        bench_kernels: benches.len(),
        max_emit_us,
        ptx_files,
    })
}

fn stage_one_oracle_case(
    oracle_dir: &Path,
    idx: usize,
    spec: &WorkloadSpec,
) -> Result<(PathBuf, String, u64), String> {
    let art = compile_source_to_ptx_for_fn(&spec.vuro_source, &spec.entry_point)
        .map_err(|es| format!("oracle `{}` PTX emit failed: {es:?}", spec.name))?;
    let ep = art.find_entry(&spec.entry_point).ok_or("missing entry point")?;
    let ref_exp = eval_workload_ref(spec)?;
    let inouts: BTreeMap<&str, &Value> = ref_exp.inout_outs.iter().map(|(k, v)| (k.as_str(), v)).collect();

    let grid_x = spec.grid_override.unwrap_or_else(|| spec.len.max(1).div_ceil(ep.workgroup_size));
    let ptx_rel = format!("oracle/{idx:02}_{}.ptx", spec.name);
    let bin_rel = format!("oracle/{idx:02}_{}.bin", spec.name);
    let ptx_full = oracle_dir.join(format!("{idx:02}_{}.ptx", spec.name));
    let bin_full = oracle_dir.join(format!("{idx:02}_{}.bin", spec.name));
    fs::write(&ptx_full, &art.ptx_source).map_err(|e| e.to_string())?;

    let mut bin_bytes = Vec::new();
    let mut tsv = String::new();
    writeln!(
        tsv,
        "CASE\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.8e}\t{:.8e}\t{}\t{}",
        spec.name,
        spec.category.as_str(),
        ptx_rel,
        ep.ptx_name,
        ep.workgroup_size,
        grid_x,
        spec.len,
        art.emit_us,
        spec.f32_abs_tol,
        spec.f32_rel_tol,
        ep.params.len(),
        bin_rel
    )
    .unwrap();

    for p in &ep.params {
        match &p.kind {
            PtxParamKind::Slice { param_name, elem_ty } => {
                let (ecnt, in_off) = match find_arg(&spec.args, param_name)? {
                    KernelArg::SliceF32 { data, .. } => (data.len(), push_f32_slice(&mut bin_bytes, data)),
                    KernelArg::SliceI32 { data, .. } => (data.len(), push_i32_slice(&mut bin_bytes, data)),
                    KernelArg::SliceU32 { data, .. } => (data.len(), push_u32_slice(&mut bin_bytes, data)),
                    _ => return Err(format!("arg `{param_name}` is not a Slice")),
                };
                let (kcode, exp_off) = if p.access == PtxAccess::ReadWrite {
                    let Some(Value::Slice(re)) = inouts.get(param_name.as_str()) else {
                        return Err(format!("missing inout Slice `{param_name}` in RefEval"));
                    };
                    (0u32, push_ref_values(&mut bin_bytes, re, *elem_ty)?)
                } else {
                    (1u32, 0usize)
                };
                writeln!(tsv, "PARAM_BUF\t{kcode}\t{}\t{ecnt}\t{in_off}\t{exp_off}\t0", dtype_code(*elem_ty)).unwrap();
            }
            PtxParamKind::SharedAtomic { param_name, elem_ty } => {
                let KernelArg::SharedU32 { data, .. } = find_arg(&spec.args, param_name)? else {
                    return Err(format!("arg `{param_name}` is not SharedSlice<u32>"));
                };
                let in_off = push_u32_slice(&mut bin_bytes, data);
                let Some(Value::SharedSlice(re)) = inouts.get(param_name.as_str()) else {
                    return Err(format!("missing inout SharedSlice `{param_name}` in RefEval"));
                };
                let exp_off = push_ref_values(&mut bin_bytes, re, *elem_ty)?;
                writeln!(tsv, "PARAM_BUF\t0\t{}\t{}\t{in_off}\t{exp_off}\t0", dtype_code(*elem_ty), data.len()).unwrap();
            }
            PtxParamKind::TableColumn { param_name, col_index, elem_ty, .. } => {
                let (ecnt, in_off) = match find_arg(&spec.args, param_name)? {
                    KernelArg::TableF32 { cols, .. } => (cols[*col_index].len(), push_f32_slice(&mut bin_bytes, &cols[*col_index])),
                    KernelArg::TableI32 { cols, .. } => (cols[*col_index].len(), push_i32_slice(&mut bin_bytes, &cols[*col_index])),
                    _ => return Err(format!("arg `{param_name}` is not a Table")),
                };
                let (kcode, exp_off) = if p.access == PtxAccess::ReadWrite {
                    let Some(Value::Table(tv)) = inouts.get(param_name.as_str()) else {
                        return Err(format!("missing inout Table `{param_name}` in RefEval"));
                    };
                    (0u32, push_ref_values(&mut bin_bytes, &tv.columns[*col_index], *elem_ty)?)
                } else {
                    (1u32, 0usize)
                };
                writeln!(tsv, "PARAM_BUF\t{kcode}\t{}\t{ecnt}\t{in_off}\t{exp_off}\t0", dtype_code(*elem_ty)).unwrap();
            }
            PtxParamKind::ReducePartials { op, elem_ty, .. } => {
                let exp_off = push_ref_values(&mut bin_bytes, std::slice::from_ref(&ref_exp.ret_val), *elem_ty)?;
                let rop = if *op == ReduceOp::Sum { 1u32 } else { 2u32 };
                writeln!(tsv, "PARAM_BUF\t2\t{}\t{grid_x}\t0\t{exp_off}\t{rop}", dtype_code(*elem_ty)).unwrap();
            }
            PtxParamKind::ScalarReturn { elem_ty } => {
                let exp_off = push_ref_values(&mut bin_bytes, std::slice::from_ref(&ref_exp.ret_val), *elem_ty)?;
                writeln!(tsv, "PARAM_BUF\t3\t{}\t1\t0\t{exp_off}\t0", dtype_code(*elem_ty)).unwrap();
            }
            PtxParamKind::Len { container } => {
                let l = container.as_deref().map(|c| container_len(&spec.args, c, spec.len)).unwrap_or(spec.len);
                writeln!(tsv, "PARAM_SCALAR\t2\t{l}").unwrap();
            }
            PtxParamKind::Scalar { param_name, ty } => {
                let bits = match find_arg(&spec.args, param_name)? {
                    KernelArg::ScalarF32 { val, .. } => val.to_bits(),
                    KernelArg::ScalarI32 { val, .. } => *val as u32,
                    KernelArg::ScalarU32 { val, .. } => *val,
                    KernelArg::ScalarBool { val, .. } => u32::from(*val),
                    _ => return Err(format!("arg `{param_name}` is not a scalar")),
                };
                writeln!(tsv, "PARAM_SCALAR\t{}\t{bits}", dtype_code(*ty)).unwrap();
            }
        }
    }

    fs::write(&bin_full, &bin_bytes).map_err(|e| e.to_string())?;
    Ok((ptx_full, tsv, art.emit_us))
}

/// Upload staged `.ptx` + `RefEval` bundle and C11 CUDA Driver API harness to `sansha-249`,
/// validate all `.ptx` with `ptxas -arch=sm_86`, compile CUDA C++ peers with `nvcc -O3 -arch=sm_86`,
/// execute LIVE on RTX 3090, and save the verified JSON receipt to `receipt_out`.
pub fn run_live_sansha249(
    crate_dir: &Path,
    host: &str,
    bench_n: u32,
    iters: u32,
    receipt_out: &Path,
) -> Result<String, String> {
    let stage_dir = std::env::temp_dir().join(format!("vuro_gpu006_stage_{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    let staged = stage_rtx3090_bundle(&stage_dir, 0xB3E6_2026_0006)?;

    // Copy C11 CUDA Driver API harness and CUDA C++ peer baseline into stage_dir
    let c_dir = crate_dir.join("cuda_driver_bench");
    fs::copy(c_dir.join("vuro_ptx_harness.c"), stage_dir.join("vuro_ptx_harness.c")).map_err(|e| e.to_string())?;
    fs::copy(c_dir.join("cuda_cpp_peers.cu"), stage_dir.join("cuda_cpp_peers.cu")).map_err(|e| e.to_string())?;

    // Stream stage_dir to remote /tmp/vuro_gpu006 in one tar|ssh call
    let mut tar_child = Command::new("tar")
        .args(["-C", stage_dir.to_str().unwrap(), "-cf", "-", "."])
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("tar spawn failed: {e}"))?;
    let tar_stdout = tar_child.stdout.take().ok_or("tar stdout missing")?;
    let ssh_upload = Command::new("ssh")
        .args([host, "rm -rf /tmp/vuro_gpu006 && mkdir -p /tmp/vuro_gpu006 && tar -C /tmp/vuro_gpu006 -xf -"])
        .stdin(Stdio::from(tar_stdout))
        .output()
        .map_err(|e| format!("ssh upload failed: {e}"))?;
    let tar_status = tar_child.wait().map_err(|e| e.to_string())?;
    if !tar_status.success() || !ssh_upload.status.success() {
        return Err(format!("upload failed: {}", String::from_utf8_lossy(&ssh_upload.stderr)));
    }

    // Remote compile & execute LIVE on RTX 3090:
    // 1. Validate EVERY Ring-0 emitted .ptx file with ptxas -arch=sm_86 (syntax/ISA audit ONLY; harness loads raw .ptx text via cuModuleLoadDataEx!)
    // 2. Compile CUDA C++ peer kernels ONLY with nvcc -O3 -arch=sm_86 --cubin
    // 3. Compile pure C11 Driver API harness with gcc -O2 -lcuda -lm
    // 4. Execute harness LIVE on RTX 3090
    let remote_cmd = format!(
        "set -euo pipefail; cd /tmp/vuro_gpu006; \
         for f in oracle/*.ptx bench/*.ptx; do /usr/local/cuda/bin/ptxas -arch=sm_86 \"$f\" -o /dev/null; done; \
         /usr/local/cuda/bin/nvcc -O3 -arch=sm_86 --cubin cuda_cpp_peers.cu -o cuda_cpp_peers.cubin; \
         gcc -O2 -Wall -Wextra -Werror -I/usr/local/cuda/include vuro_ptx_harness.c -o vuro_ptx_harness -lcuda -lm; \
         ./vuro_ptx_harness --dir /tmp/vuro_gpu006 --bench-n {bench_n} --iters {iters} --json-out /tmp/vuro_gpu006/rtx3090_receipt.json >&2; \
         cat /tmp/vuro_gpu006/rtx3090_receipt.json"
    );
    let run = Command::new("ssh")
        .args([host, &remote_cmd])
        .output()
        .map_err(|e| format!("ssh run failed: {e}"))?;
    eprint!("{}", String::from_utf8_lossy(&run.stderr));
    if !run.status.success() {
        return Err(format!("remote RTX 3090 harness failed (exit {:?})", run.status.code()));
    }

    let raw_json = String::from_utf8(run.stdout).map_err(|e| e.to_string())?;
    let trimmed = raw_json.trim_end();
    if !trimmed.ends_with('}') {
        return Err(format!("malformed receipt JSON from {host}: {trimmed}"));
    }
    let body = trimmed[..trimmed.len() - 1].trim_end();
    let final_json = format!(
        "{body},\n  \"ptx_compiler_audit\": {{\"ring\": \"ring0\", \"external_crates\": 0, \"nvcc_used_for_vuro_ptx\": false, \"ptxas_sm86_validated_files\": {}, \"max_vuro_ptx_emit_us\": {}}},\n  \"where_vuro_ptx_loses\": {}\n}}\n",
        staged.ptx_files.len(),
        staged.max_emit_us,
        build_where_vuro_loses_json()
    );
    fs::write(receipt_out, &final_json).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(&stage_dir);
    Ok(final_json)
}
