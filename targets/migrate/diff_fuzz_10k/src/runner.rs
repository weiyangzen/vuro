// SPDX-License-Identifier: Apache-2.0
//! High-Throughput 4-Way Out-of-Process Differential Execution Engine:
//!   `RefEval == ISO C11 (real cc -O0/-O1/-O3) == Wasm32 (real Node.js V8) == WGSL (validate + lockstep sim)`
//! plus `VRB2` SHA-256 pack/unpack verification and `verify_ir_tv::optimize_hir` IR parity!
//!
//! Uses batched out-of-process C11 compilation + persistent parallel Node.js worker subprocesses
//! so 10,000+ genuine distinct programs execute end-to-end out-of-process in seconds.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use linear_contract_checker::check_module;
use verify_ir_tv::optimize_hir;
use vuro_v15_codegen::{
    compile_c11_executable, emit_c11, emit_wasm32, pack_vrb2, unpack_and_verify_vrb2,
    C11BuildProfile, ProofIndex, WasmEmitOptions,
};
use vuro_v15_unified::{compile_source, EvalConfig, RefEval, Value};
use wgsl_backend::{
    emit_wgsl_with_options, eval_wgsl_bindings, finalize_reduce_partials, validate_artifact,
    EmitOptions, SimValue, WgslBufferData,
};

use crate::gen::{generate_program, GeneratedProgram, ProgramFamily, ShaderCheckMode};
use crate::shrink::shrink_program;

static RUN_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct DiffRunConfig {
    pub programs: usize,
    pub seed: u64,
    pub batch_size: usize,
    pub threads: usize,
    pub counterexample_dir: Option<PathBuf>,
}

impl Default for DiffRunConfig {
    fn default() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8)
            .clamp(1, 16);
        Self {
            programs: 10_000,
            seed: 0x5655_524F_1500_0011,
            batch_size: 125,
            threads,
            counterexample_dir: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MismatchRecord {
    pub program_id: usize,
    pub family: ProgramFamily,
    pub backend: String,
    pub ref_val: i64,
    pub actual_detail: String,
    pub shrunk_path: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct FamilyCounts {
    pub scalar_control: usize,
    pub soa_slice_buffer: usize,
    pub adt_generics_closure: usize,
    pub wgsl_shader: usize,
}

#[derive(Debug, Clone)]
pub struct DiffRunReport {
    pub programs_tested: usize,
    pub unique_programs: usize,
    pub family_counts: FamilyCounts,
    pub ref_eval_verified: usize,
    pub ir_opt_verified: usize,
    pub vrb2_verified: usize,
    pub out_of_process_c11_verified: usize,
    pub out_of_process_node_wasm_verified: usize,
    pub wgsl_shaders_verified: usize,
    pub c11_batches_compiled: usize,
    pub node_workers_used: usize,
    pub total_elided_bounds_checks: usize,
    pub total_elided_div_checks: usize,
    pub mismatches: Vec<MismatchRecord>,
    pub stage1_secs: f64,
    pub c11_secs: f64,
    pub node_wasm_secs: f64,
    pub total_secs: f64,
}

struct CompiledItem {
    id: usize,
    family: ProgramFamily,
    source_hash: u64,
    entry_fn: String,
    ref_val: i64,
    c11_source: String,
    unpacked_wasm: Vec<u8>,
    elided_bounds: usize,
    elided_div: usize,
    wgsl_verified: bool,
    ir_opt_verified: bool,
    vrb2_verified: bool,
}

fn node_bin() -> String {
    let nvm = format!(
        "{}/.nvm/versions/node/v22.14.0/bin/node",
        std::env::var("HOME").unwrap_or_default()
    );
    if Path::new(&nvm).is_file() {
        nvm
    } else {
        "node".into()
    }
}

/// Evaluate a single generated program through Stage 1:
/// frontend -> linear contract checker -> RefEval -> IR-TV optimize_hir -> Wasm32 + VRB2 -> C11 -> WGSL.
fn compile_and_check_stage1(prog: &GeneratedProgram) -> Result<CompiledItem, MismatchRecord> {
    let mk_err = |backend: &str, ref_val: i64, detail: String| MismatchRecord {
        program_id: prog.id,
        family: prog.family,
        backend: backend.into(),
        ref_val,
        actual_detail: detail,
        shrunk_path: None,
    };

    let hir = compile_source(&prog.source)
        .map_err(|ds| mk_err("frontend", 0, format!("compile error: {:?}", ds)))?;
    let report = check_module(&hir);
    if !report.is_ok() {
        return Err(mk_err("contract_checker", 0, report.to_json()));
    }

    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_val = match ev.call(&prog.entry_fn, vec![]) {
        Ok(r) => match r.value {
            Value::I64(v) => v,
            other => return Err(mk_err("ref_eval", 0, format!("expected I64, got {:?}", other))),
        },
        Err(e) => return Err(mk_err("ref_eval", 0, format!("eval error: {e}"))),
    };

    // Verify IR optimizer preserves exact RefEval semantics!
    let proof_idx = ProofIndex::from_report(Some(&report));
    let (opt_hir, _traces) = optimize_hir(&hir, &proof_idx);
    let mut opt_ev = RefEval::new(&opt_hir, EvalConfig::default());
    let opt_val = match opt_ev.call(&prog.entry_fn, vec![]) {
        Ok(r) => match r.value {
            Value::I64(v) => v,
            other => return Err(mk_err("ir_opt", ref_val, format!("expected I64, got {:?}", other))),
        },
        Err(e) => return Err(mk_err("ir_opt", ref_val, format!("opt eval error: {e}"))),
    };
    if opt_val != ref_val {
        return Err(mk_err("ir_opt", ref_val, format!("opt_val={opt_val} != ref_val={ref_val}")));
    }

    // Emit Wasm32 + pack VRB2 + unpack & verify SHA-256 integrity!
    let wasm = emit_wasm32(&hir, Some(&report), &WasmEmitOptions::default())
        .map_err(|e| mk_err("wasm32_emit", ref_val, e))?;
    let vrb2_bytes = pack_vrb2(&hir, &wasm)
        .map_err(|e| mk_err("vrb2_pack", ref_val, e.to_string()))?;
    let verified_vrb2 = unpack_and_verify_vrb2(&vrb2_bytes)
        .map_err(|e| mk_err("vrb2_verify", ref_val, e.to_string()))?;
    if verified_vrb2.wasm_bytes != wasm.bytes {
        return Err(mk_err("vrb2_verify", ref_val, "unpacked wasm bytes diverged".into()));
    }

    // Emit ISO C11
    let c11 = emit_c11(&hir, Some(&report))
        .map_err(|e| mk_err("c11_emit", ref_val, e))?;

    // For Family D (`@shader`), compile to WGSL, validate structurally/uniformity, and lockstep-eval!
    let mut wgsl_verified = false;
    if let Some(spec) = &prog.shader_spec {
        let art = emit_wgsl_with_options(
            &hir,
            Some(&spec.kernel_name),
            EmitOptions { run_contract_checker: false },
        )
        .map_err(|es| mk_err("wgsl_emit", ref_val, format!("{:?}", es)))?;
        validate_artifact(&art)
            .map_err(|es| mk_err("wgsl_validate", ref_val, format!("{:?}", es)))?;

        let mut bufs: BTreeMap<u32, WgslBufferData> = BTreeMap::new();
        for (bid, data) in &spec.storage_inputs {
            bufs.insert(*bid, data.clone());
        }
        let uargs: Vec<(&str, wgsl_backend::UniformValue)> =
            spec.uniform_args.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let ubytes = art
            .pack_uniform_bytes(&spec.kernel_name, spec.elem_len, &uargs)
            .map_err(|e| mk_err("wgsl_uniform", ref_val, e))?;
        bufs.insert(spec.uniform_binding, WgslBufferData::UniformBytes(ubytes));

        let sim = eval_wgsl_bindings(&art, &spec.kernel_name, spec.num_workgroups, bufs)
            .map_err(|e| mk_err("wgsl_sim", ref_val, e))?;

        let wgsl_val: i64 = match spec.check_mode {
            ShaderCheckMode::WrapSumI32Binding(bid) => {
                let Some(WgslBufferData::I32(vals)) = sim.bindings.get(&bid) else {
                    return Err(mk_err("wgsl_sim", ref_val, format!("missing i32 binding {bid}")));
                };
                vals.iter().copied().fold(0i32, i32::wrapping_add) as i64
            }
            ShaderCheckMode::WrapSumU32Binding(bid) => {
                let Some(WgslBufferData::U32(vals)) = sim.bindings.get(&bid) else {
                    return Err(mk_err("wgsl_sim", ref_val, format!("missing u32 binding {bid}")));
                };
                vals.iter().copied().fold(0u32, u32::wrapping_add) as i64
            }
            ShaderCheckMode::FinalizeReduce { binding_id, op, is_signed } => {
                let Some(partials) = sim.bindings.get(&binding_id) else {
                    return Err(mk_err("wgsl_sim", ref_val, format!("missing partials binding {binding_id}")));
                };
                let fin = finalize_reduce_partials(op, partials)
                    .map_err(|e| mk_err("wgsl_reduce", ref_val, e))?;
                match (is_signed, fin) {
                    (true, SimValue::I32(v)) => v as i64,
                    (false, SimValue::U32(v)) => v as i64,
                    (_, other) => return Err(mk_err("wgsl_reduce", ref_val, format!("unexpected {:?}", other))),
                }
            }
            ShaderCheckMode::ScalarReturnU32(bid) => {
                let Some(WgslBufferData::U32(vals)) = sim.bindings.get(&bid) else {
                    return Err(mk_err("wgsl_sim", ref_val, format!("missing u32 return binding {bid}")));
                };
                vals.first().copied().unwrap_or(0) as i64
            }
        };

        if wgsl_val != ref_val {
            return Err(mk_err(
                "wgsl_parity",
                ref_val,
                format!("wgsl_val={wgsl_val} != ref_val={ref_val}"),
            ));
        }
        wgsl_verified = true;
    }

    Ok(CompiledItem {
        id: prog.id,
        family: prog.family,
        source_hash: prog.source_hash,
        entry_fn: prog.entry_fn.clone(),
        ref_val,
        c11_source: c11.source,
        unpacked_wasm: verified_vrb2.wasm_bytes,
        elided_bounds: wasm.stats.elided_bounds_checks,
        elided_div: wasm.stats.elided_div_checks,
        wgsl_verified,
        ir_opt_verified: true,
        vrb2_verified: true,
    })
}

// ---------------------------------------------------------------------------
// Stage 2: Batched Out-of-Process ISO C11 Execution (`cc -std=c11 -Wall -Wextra -Werror`)
// ---------------------------------------------------------------------------

const C11_PRELUDE_MARKER: &str = "b->data[b->len++] = v; }\n";

fn split_c11_prelude(src: &str) -> (&str, &str) {
    if let Some(pos) = src.find(C11_PRELUDE_MARKER) {
        let cut = pos + C11_PRELUDE_MARKER.len();
        (&src[..cut], &src[cut..])
    } else {
        ("", src)
    }
}

/// Namespace per-module symbols in a single `emit_c11` body so `B` independent programs compile
/// cleanly inside one C11 translation unit with zero symbol collisions and zero logic alteration.
fn namespace_c11_body(body: &str, slot: usize) -> String {
    let mut s = body.to_string();
    let tag = format!("b{slot}_");
    for prefix in [
        "VuroStruct_",
        "VuroEnum_",
        "VuroTable_",
        "vuro_table_",
        "VuroSlice_",
        "vuro_slice_",
        "VuroSharedSlice_",
        "vuro_shared_",
        "VuroPool_",
        "vuro_pool_",
        "vf_",
    ] {
        let repl = format!("{prefix}{tag}");
        s = s.replace(prefix, &repl);
    }
    s
}

fn run_c11_batch(
    batch: &[&CompiledItem],
    batch_idx: usize,
    tmp_dir: &Path,
    profile: C11BuildProfile,
) -> Result<usize, Vec<MismatchRecord>> {
    if batch.is_empty() {
        return Ok(0);
    }
    let (prelude, _) = split_c11_prelude(&batch[0].c11_source);
    let mut combined = String::with_capacity(batch.len() * 2048 + prelude.len() + 2048);
    combined.push_str(prelude);
    combined.push('\n');

    for (slot, item) in batch.iter().enumerate() {
        let (_, body) = split_c11_prelude(&item.c11_source);
        combined.push_str(&namespace_c11_body(body, slot));
        combined.push('\n');
    }

    combined.push_str("int main(void) {\n");
    for (slot, item) in batch.iter().enumerate() {
        let _ = writeln!(
            combined,
            "    printf(\"{} %lld\\n\", (long long)vf_b{}_{}());",
            item.id, slot, item.entry_fn
        );
    }
    combined.push_str("    return 0;\n}\n");

    let bin_path = tmp_dir.join(format!("c11_batch_{batch_idx}"));
    if let Err(compile_err) = compile_c11_executable(&combined, &bin_path, profile) {
        return Err(isolate_c11_batch(batch, tmp_dir, profile, &compile_err));
    }

    let out = Command::new(&bin_path).output();
    let _ = fs::remove_file(&bin_path);
    let _ = fs::remove_file(bin_path.with_extension("c"));

    let out = match out {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            let msg = format!(
                "batch {batch_idx} crashed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr)
            );
            return Err(isolate_c11_batch(batch, tmp_dir, profile, &msg));
        }
        Err(e) => return Err(isolate_c11_batch(batch, tmp_dir, profile, &e.to_string())),
    };

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut verified = 0usize;
    let mut mismatches = Vec::new();
    let mut lines = stdout.lines();
    for item in batch {
        match lines.next() {
            Some(line) => {
                let mut parts = line.split_whitespace();
                let parsed_id = parts.next().and_then(|s| s.parse::<usize>().ok());
                let parsed_val = parts.next().and_then(|s| s.parse::<i64>().ok());
                if parsed_id == Some(item.id) && parsed_val == Some(item.ref_val) {
                    verified += 1;
                } else {
                    mismatches.push(MismatchRecord {
                        program_id: item.id,
                        family: item.family,
                        backend: format!("c11_{}", profile.label()),
                        ref_val: item.ref_val,
                        actual_detail: format!("line=`{line}`"),
                        shrunk_path: None,
                    });
                }
            }
            None => mismatches.push(MismatchRecord {
                program_id: item.id,
                family: item.family,
                backend: format!("c11_{}", profile.label()),
                ref_val: item.ref_val,
                actual_detail: "missing stdout line".into(),
                shrunk_path: None,
            }),
        }
    }
    if mismatches.is_empty() {
        Ok(verified)
    } else {
        Err(mismatches)
    }
}

fn isolate_c11_batch(
    batch: &[&CompiledItem],
    tmp_dir: &Path,
    profile: C11BuildProfile,
    reason: &str,
) -> Vec<MismatchRecord> {
    let mut errs = Vec::new();
    for item in batch {
        let single_c = format!(
            "{}\nint main(void) {{\n    printf(\"%lld\\n\", (long long)vf_{}());\n    return 0;\n}}\n",
            item.c11_source, item.entry_fn
        );
        let bin = tmp_dir.join(format!("c11_iso_{}", item.id));
        match compile_c11_executable(&single_c, &bin, profile) {
            Err(e) => errs.push(MismatchRecord {
                program_id: item.id,
                family: item.family,
                backend: format!("c11_{}", profile.label()),
                ref_val: item.ref_val,
                actual_detail: format!("compile fail: {e}"),
                shrunk_path: None,
            }),
            Ok(_) => {
                let out = Command::new(&bin).output();
                let _ = fs::remove_file(&bin);
                let _ = fs::remove_file(bin.with_extension("c"));
                match out {
                    Ok(o) if o.status.success() => {
                        let got = String::from_utf8_lossy(&o.stdout).trim().parse::<i64>().ok();
                        if got != Some(item.ref_val) {
                            errs.push(MismatchRecord {
                                program_id: item.id,
                                family: item.family,
                                backend: format!("c11_{}", profile.label()),
                                ref_val: item.ref_val,
                                actual_detail: format!("got={got:?}"),
                                shrunk_path: None,
                            });
                        }
                    }
                    Ok(o) => errs.push(MismatchRecord {
                        program_id: item.id,
                        family: item.family,
                        backend: format!("c11_{}", profile.label()),
                        ref_val: item.ref_val,
                        actual_detail: format!("exit {} stderr={}", o.status, String::from_utf8_lossy(&o.stderr)),
                        shrunk_path: None,
                    }),
                    Err(e) => errs.push(MismatchRecord {
                        program_id: item.id,
                        family: item.family,
                        backend: format!("c11_{}", profile.label()),
                        ref_val: item.ref_val,
                        actual_detail: format!("exec error: {e} ({reason})"),
                        shrunk_path: None,
                    }),
                }
            }
        }
    }
    if errs.is_empty() {
        errs.push(MismatchRecord {
            program_id: batch[0].id,
            family: batch[0].family,
            backend: format!("c11_{}", profile.label()),
            ref_val: batch[0].ref_val,
            actual_detail: format!("batch-only error: {reason}"),
            shrunk_path: None,
        });
    }
    errs
}

// ---------------------------------------------------------------------------
// Stage 3: Persistent Parallel Out-of-Process Node.js WebAssembly Worker Pool
// ---------------------------------------------------------------------------

const NODE_WASM_WORKER_JS: &str = r#"
let buf = Buffer.alloc(0);
let done = false;
function drain() {
  if (done) return;
  let off = 0;
  const out = [];
  while (buf.length - off >= 4) {
    const id = buf.readUInt32LE(off);
    if (id === 0xffffffff) {
      done = true;
      if (out.length > 0) process.stdout.write(out.join(''));
      process.stdin.pause();
      process.stdout.end();
      return;
    }
    if (buf.length - off < 8) break;
    const wlen = buf.readUInt32LE(off + 4);
    if (buf.length - off < 8 + wlen + 2) break;
    const flen = buf.readUInt16LE(off + 8 + wlen);
    const frameLen = 8 + wlen + 2 + flen;
    if (buf.length - off < frameLen) break;
    const wasmBytes = buf.subarray(off + 8, off + 8 + wlen);
    const fnName = buf.subarray(off + 8 + wlen + 2, off + frameLen).toString('utf8');
    off += frameLen;
    try {
      const mod = new WebAssembly.Module(wasmBytes);
      const inst = new WebAssembly.Instance(mod);
      const val = inst.exports[fnName]();
      out.push(id + ' ok ' + val.toString() + '\n');
    } catch (e) {
      out.push(id + ' err ' + String(e).replace(/\r?\n/g, ' ') + '\n');
    }
  }
  if (out.length > 0) process.stdout.write(out.join(''));
  if (off > 0) buf = buf.subarray(off);
}
process.stdin.on('data', (chunk) => {
  buf = buf.length === 0 ? chunk : Buffer.concat([buf, chunk]);
  drain();
});
process.stdin.on('end', () => { drain(); });
"#;

fn run_node_wasm_worker(items: &[&CompiledItem]) -> (usize, Vec<MismatchRecord>) {
    if items.is_empty() {
        return (0, Vec::new());
    }
    let mut child = match Command::new(node_bin())
        .arg("-e")
        .arg(NODE_WASM_WORKER_JS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return (
                0,
                vec![MismatchRecord {
                    program_id: items[0].id,
                    family: items[0].family,
                    backend: "node_wasm32".into(),
                    ref_val: items[0].ref_val,
                    actual_detail: format!("spawn node failed: {e}"),
                    shrunk_path: None,
                }],
            );
        }
    };

    let stdin = child.stdin.take().expect("node stdin");
    let stdout = child.stdout.take().expect("node stdout");

    // Full-duplex streaming: writer thread pipes binary frames while reader consumes responses.
    let (verified, mut mismatches) = std::thread::scope(|s| {
        let writer = s.spawn(move || {
            let mut w = BufWriter::with_capacity(64 * 1024, stdin);
            for item in items {
                let id_u32 = item.id as u32;
                let wlen = item.unpacked_wasm.len() as u32;
                let fn_bytes = item.entry_fn.as_bytes();
                let flen = fn_bytes.len() as u16;
                let _ = w.write_all(&id_u32.to_le_bytes());
                let _ = w.write_all(&wlen.to_le_bytes());
                let _ = w.write_all(&item.unpacked_wasm);
                let _ = w.write_all(&flen.to_le_bytes());
                let _ = w.write_all(fn_bytes);
            }
            let _ = w.write_all(&0xFFFF_FFFFu32.to_le_bytes());
            let _ = w.flush();
        });

        let mut reader = BufReader::with_capacity(64 * 1024, stdout);
        let mut line = String::new();
        let mut ok_count = 0usize;
        let mut errs = Vec::new();
        for item in items {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(n) if n > 0 => {
                    let trimmed = line.trim();
                    let mut parts = trimmed.splitn(3, ' ');
                    let pid = parts.next().and_then(|p| p.parse::<usize>().ok());
                    let status = parts.next().unwrap_or("");
                    let rest = parts.next().unwrap_or("");
                    if pid == Some(item.id) && status == "ok" {
                        if let Ok(got) = rest.parse::<i64>() {
                            if got == item.ref_val {
                                ok_count += 1;
                                continue;
                            }
                            errs.push(MismatchRecord {
                                program_id: item.id,
                                family: item.family,
                                backend: "node_wasm32".into(),
                                ref_val: item.ref_val,
                                actual_detail: format!("wasm_val={got} != ref_val={}", item.ref_val),
                                shrunk_path: None,
                            });
                            continue;
                        }
                    }
                    errs.push(MismatchRecord {
                        program_id: item.id,
                        family: item.family,
                        backend: "node_wasm32".into(),
                        ref_val: item.ref_val,
                        actual_detail: format!("node response=`{trimmed}`"),
                        shrunk_path: None,
                    });
                }
                _ => errs.push(MismatchRecord {
                    program_id: item.id,
                    family: item.family,
                    backend: "node_wasm32".into(),
                    ref_val: item.ref_val,
                    actual_detail: "unexpected EOF from node worker".into(),
                    shrunk_path: None,
                }),
            }
        }
        let _ = writer.join();
        (ok_count, errs)
    });

    if let Ok(status) = child.wait() {
        if !status.success() && mismatches.is_empty() {
            mismatches.push(MismatchRecord {
                program_id: items[0].id,
                family: items[0].family,
                backend: "node_wasm32".into(),
                ref_val: items[0].ref_val,
                actual_detail: format!("node worker exited with {status}"),
                shrunk_path: None,
            });
        }
    }
    (verified, mismatches)
}

// ---------------------------------------------------------------------------
// Master 4-Way Orchestrator
// ---------------------------------------------------------------------------

pub fn run_differential_suite(config: &DiffRunConfig) -> DiffRunReport {
    let t_total = Instant::now();
    let threads = config.threads.max(1).min(16);
    let n = config.programs;
    let seed = config.seed;

    // Stage 1: Parallel generate + frontend + contract check + RefEval + IR-TV + Wasm/VRB2 + C11 + WGSL
    let t1 = Instant::now();
    let chunk_sz = n.div_ceil(threads).max(1);
    let stage1_out: Vec<(Vec<CompiledItem>, Vec<MismatchRecord>)> = std::thread::scope(|s| {
        let mut handles = Vec::new();
        for t in 0..threads {
            let start = t * chunk_sz;
            if start >= n {
                break;
            }
            let end = (start + chunk_sz).min(n);
            handles.push(s.spawn(move || {
                let mut ok_items = Vec::with_capacity(end - start);
                let mut errs = Vec::new();
                for id in start..end {
                    let prog = generate_program(seed, id);
                    match compile_and_check_stage1(&prog) {
                        Ok(item) => ok_items.push(item),
                        Err(err) => errs.push(err),
                    }
                }
                (ok_items, errs)
            }));
        }
        handles.into_iter().map(|h| h.join().expect("stage1 worker")).collect()
    });
    let stage1_secs = t1.elapsed().as_secs_f64();

    let mut compiled: Vec<CompiledItem> = Vec::with_capacity(n);
    let mut mismatches: Vec<MismatchRecord> = Vec::new();
    for (ok_v, err_v) in stage1_out {
        compiled.extend(ok_v);
        mismatches.extend(err_v);
    }

    let mut hashes = HashSet::with_capacity(compiled.len());
    let mut family_counts = FamilyCounts::default();
    let mut wgsl_shaders_verified = 0usize;
    let mut ir_opt_verified = 0usize;
    let mut vrb2_verified = 0usize;
    let mut total_elided_bounds_checks = 0usize;
    let mut total_elided_div_checks = 0usize;

    for it in &compiled {
        hashes.insert(it.source_hash);
        match it.family {
            ProgramFamily::ScalarControl => family_counts.scalar_control += 1,
            ProgramFamily::SoaSliceBuffer => family_counts.soa_slice_buffer += 1,
            ProgramFamily::AdtGenericsClosure => family_counts.adt_generics_closure += 1,
            ProgramFamily::WgslShader => family_counts.wgsl_shader += 1,
        }
        if it.wgsl_verified {
            wgsl_shaders_verified += 1;
        }
        if it.ir_opt_verified {
            ir_opt_verified += 1;
        }
        if it.vrb2_verified {
            vrb2_verified += 1;
        }
        total_elided_bounds_checks += it.elided_bounds;
        total_elided_div_checks += it.elided_div;
    }

    // Stage 2: Parallel Batched Out-of-Process Native ISO C11 Execution (`cc -O0/-O1/-O3`)
    let t2 = Instant::now();
    let tmp_dir = std::env::temp_dir().join(format!(
        "vuro_mig011_c11_{}_{}",
        std::process::id(),
        RUN_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::create_dir_all(&tmp_dir);

    let batch_size = config.batch_size.max(1);
    let item_refs: Vec<&CompiledItem> = compiled.iter().collect();
    let batches: Vec<&[&CompiledItem]> = item_refs.chunks(batch_size).collect();
    let c11_batches_compiled = batches.len();

    let c11_results: Vec<(usize, Vec<MismatchRecord>)> = std::thread::scope(|s| {
        let mut handles = Vec::new();
        let b_per_thread = batches.len().div_ceil(threads).max(1);
        for t in 0..threads {
            let b_start = t * b_per_thread;
            if b_start >= batches.len() {
                break;
            }
            let b_end = (b_start + b_per_thread).min(batches.len());
            let slice = &batches[b_start..b_end];
            let dir_ref = &tmp_dir;
            handles.push(s.spawn(move || {
                let mut ok = 0usize;
                let mut errs = Vec::new();
                for (offset, batch) in slice.iter().enumerate() {
                    let bidx = b_start + offset;
                    let profile = match bidx % 3 {
                        0 => C11BuildProfile::DevO0,
                        1 => C11BuildProfile::DevO1,
                        _ => C11BuildProfile::ReleaseO3,
                    };
                    match run_c11_batch(batch, bidx, dir_ref, profile) {
                        Ok(cnt) => ok += cnt,
                        Err(e) => errs.extend(e),
                    }
                }
                (ok, errs)
            }));
        }
        handles.into_iter().map(|h| h.join().expect("c11 worker")).collect()
    });
    let _ = fs::remove_dir_all(&tmp_dir);
    let c11_secs = t2.elapsed().as_secs_f64();

    let mut out_of_process_c11_verified = 0usize;
    for (ok, errs) in c11_results {
        out_of_process_c11_verified += ok;
        mismatches.extend(errs);
    }

    // Stage 3: Parallel Persistent Out-of-Process Real Node.js WebAssembly Worker Pool
    let t3 = Instant::now();
    let node_workers_used = threads.min(8).min(item_refs.len().max(1));
    let n_per_worker = item_refs.len().div_ceil(node_workers_used).max(1);
    let wasm_results: Vec<(usize, Vec<MismatchRecord>)> = std::thread::scope(|s| {
        let mut handles = Vec::new();
        for w in 0..node_workers_used {
            let start = w * n_per_worker;
            if start >= item_refs.len() {
                break;
            }
            let end = (start + n_per_worker).min(item_refs.len());
            let slice = &item_refs[start..end];
            handles.push(s.spawn(move || run_node_wasm_worker(slice)));
        }
        handles.into_iter().map(|h| h.join().expect("node wasm worker")).collect()
    });
    let node_wasm_secs = t3.elapsed().as_secs_f64();

    let mut out_of_process_node_wasm_verified = 0usize;
    for (ok, errs) in wasm_results {
        out_of_process_node_wasm_verified += ok;
        mismatches.extend(errs);
    }

    // Automatically delta-shrink & permanently persist any real counterexample if mismatches > 0!
    if !mismatches.is_empty() {
        if let Some(dir) = &config.counterexample_dir {
            let _ = fs::create_dir_all(dir);
            for mm in mismatches.iter_mut().take(10) {
                let prog = generate_program(seed, mm.program_id);
                let sr = shrink_program(&prog.source, |cand| {
                    let Some(hir) = compile_source(cand).ok() else { return false };
                    let rep = check_module(&hir);
                    if !rep.is_ok() {
                        return false;
                    }
                    let mut ev = RefEval::new(&hir, EvalConfig::default());
                    let Ok(rv) = ev.call("entry", vec![]) else { return false };
                    let pidx = ProofIndex::from_report(Some(&rep));
                    let (opt_mod, _) = optimize_hir(&hir, &pidx);
                    let mut ev2 = RefEval::new(&opt_mod, EvalConfig::default());
                    matches!(ev2.call("entry", vec![]), Ok(ov) if ov.value != rv.value)
                });
                let out_file = dir.join(format!("counterexample_{}_{}.vuro", mm.program_id, mm.backend));
                if fs::write(&out_file, &sr.shrunk_source).is_ok() {
                    mm.shrunk_path = Some(out_file.display().to_string());
                }
            }
        }
    }

    DiffRunReport {
        programs_tested: n,
        unique_programs: hashes.len(),
        family_counts,
        ref_eval_verified: compiled.len(),
        ir_opt_verified,
        vrb2_verified,
        out_of_process_c11_verified,
        out_of_process_node_wasm_verified,
        wgsl_shaders_verified,
        c11_batches_compiled,
        node_workers_used,
        total_elided_bounds_checks,
        total_elided_div_checks,
        mismatches,
        stage1_secs,
        c11_secs,
        node_wasm_secs,
        total_secs: t_total.elapsed().as_secs_f64(),
    }
}
