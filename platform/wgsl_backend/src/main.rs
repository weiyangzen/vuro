// SPDX-License-Identifier: Apache-2.0
//! CLI driver for the Ring-0 Pure-Rust General `VuroHIR -> WebGPU WGSL` compiler.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::process;

use vuro_v15_unified::{compile_source, EvalConfig, ReduceOp, RefEval, Value};
use wgsl_backend::{
    compile_source_to_wgsl, eval_wgsl_bindings, finalize_reduce_partials, SimValue, UniformValue,
    WgslBindingKind, WgslBufferData,
};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--emit") => {
            let Some(path) = args.get(1) else {
                eprintln!("usage: vuro-wgsl-emit --emit <file.vuro>");
                process::exit(2);
            };
            let src = fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("read error `{}`: {}", path, e);
                process::exit(2);
            });
            match compile_source_to_wgsl(&src) {
                Ok(art) => print!("{}", art.wgsl_source),
                Err(errs) => {
                    let js: Vec<String> = errs.iter().map(|e| e.to_json()).collect();
                    println!("[{}]", js.join(","));
                    process::exit(1);
                }
            }
        }
        Some("--manifest") => {
            let Some(path) = args.get(1) else {
                eprintln!("usage: vuro-wgsl-emit --manifest <file.vuro>");
                process::exit(2);
            };
            let src = fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("read error `{}`: {}", path, e);
                process::exit(2);
            });
            match compile_source_to_wgsl(&src) {
                Ok(art) => println!("{}", art.to_manifest_json()),
                Err(errs) => {
                    let js: Vec<String> = errs.iter().map(|e| e.to_json()).collect();
                    println!("{{\"status\":\"error\",\"errors\":[{}]}}", js.join(","));
                    process::exit(1);
                }
            }
        }
        Some("--selftest") => run_selftest(),
        _ => {
            eprintln!("usage: vuro-wgsl-emit [--emit <file.vuro> | --manifest <file.vuro> | --selftest]");
            process::exit(2);
        }
    }
}

fn run_selftest() {
    let src = r#"
module selftest::reduce;
@shader(workgroup = 64)
fn sum_slice(xs: Slice<f32>) -> f32 effect(pure) {
    return reduce_sum(xs);
}
"#;
    let art = compile_source_to_wgsl(src).unwrap_or_else(|e| {
        eprintln!("selftest compile failed: {:?}", e);
        process::exit(1);
    });
    let n = 200usize;
    let data: Vec<f32> = (0..n).map(|i| (i as f32) * 0.5 - 25.0).collect();
    let hir = compile_source(src).unwrap();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_val = match ev
        .call("sum_slice", vec![Value::Slice(data.iter().copied().map(Value::F32).collect())])
        .unwrap()
        .value
    {
        Value::F32(v) => v,
        _ => unreachable!(),
    };

    let num_wg = (n as u32).div_ceil(art.workgroup_size);
    let mut bufs = BTreeMap::new();
    let mut partial_binding = 0u32;
    for b in &art.bindings {
        match &b.kind {
            WgslBindingKind::Slice { .. } => {
                bufs.insert(b.binding, WgslBufferData::F32(data.clone()));
            }
            WgslBindingKind::ReducePartials { .. } => {
                partial_binding = b.binding;
                bufs.insert(b.binding, WgslBufferData::F32(vec![0.0; num_wg as usize]));
            }
            WgslBindingKind::UniformParams { .. } => {
                let ubytes = art.pack_uniform_bytes("sum_slice", n as u32, &[]).unwrap();
                bufs.insert(b.binding, WgslBufferData::UniformBytes(ubytes));
            }
            _ => {}
        }
    }
    let sim = eval_wgsl_bindings(&art, "sum_slice", num_wg, bufs).unwrap();
    let SimValue::F32(wgsl_val) = finalize_reduce_partials(ReduceOp::Sum, &sim.bindings[&partial_binding]).unwrap() else {
        unreachable!();
    };
    let diff = (wgsl_val - ref_val).abs();
    assert!(diff < 1e-3, "selftest mismatch: wgsl={} vs ref={}", wgsl_val, ref_val);
    let _ = UniformValue::F32(0.0);
    println!(
        "{{\"status\":\"ok\",\"emit_us\":{},\"workgroup_size\":{},\"num_workgroups\":{},\"barriers_executed\":{},\"ref_sum\":{:.3},\"wgsl_sum\":{:.3},\"abs_diff\":{:.6}}}",
        art.emit_us, art.workgroup_size, num_wg, sim.barriers_executed, ref_val, wgsl_val, diff
    );
}
