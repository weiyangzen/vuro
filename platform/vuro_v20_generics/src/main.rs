// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI driver for `vuro-v20-generics` (check, monomorphize, emit Wasm32/C11, selftest).

use std::env;
use std::fs;
use std::process;
use vuro_v15_codegen::WasmEmitOptions;
use vuro_v15_unified::{EvalConfig, RefEval, Value};
use vuro_v20_generics::{
    compile_v2_generics, compile_v2_generics_to_c11, compile_v2_generics_to_wasm, MAX_MONO_DEPTH,
};

fn run_selftest() -> Result<String, String> {
    let src = r#"
module selftest::generics;
trait Scale {
    type Scalar;
    fn scale_by(self, k: Self::Scalar) -> Self effect(pure);
}
struct Vec2<T> { x: T, y: T }
impl Scale for Vec2<f32> {
    type Scalar = f32;
    fn scale_by(self, k: f32) -> Vec2<f32> effect(pure) {
        return Vec2::<f32> { x: self.x * k, y: self.y * k };
    }
}
fn apply_scale<T: Scale>(v: T, k: T::Scalar) -> T effect(pure) {
    return v.scale_by(k);
}
fn run_entry() -> f32 effect(pure) {
    let mut tbl = Table::<Vec2<f32>>::with_capacity(4);
    let v0 = apply_scale(Vec2 { x: 2.0f32, y: 3.0f32 }, 4.0f32);
    tbl.push(v0);
    tbl.push(Vec2 { x: 1.0f32, y: 5.0f32 });
    return reduce_sum(tbl.x) + reduce_max(tbl.y);
}
"#;
    let w = compile_v2_generics_to_wasm(src, &WasmEmitOptions::default())?;
    let c = compile_v2_generics_to_c11(src)?;
    let mut ev = RefEval::new(&w.mono.hir, EvalConfig::default());
    let Value::F32(res) = ev.call("run_entry", vec![]).map_err(|e| e.to_string())?.value else {
        return Err("expected f32 result".into());
    };
    if (res - 21.0).abs() > 1e-6 {
        return Err(format!("unexpected selftest value: {}", res));
    }
    let soa = w.mono.polymorphic_soa_tables.get("Vec2__f32").ok_or("missing Vec2__f32 SoA layout")?;
    Ok(format!(
        "{{\"status\":\"ok\",\"max_mono_depth\":{},\"specialized_structs\":{},\"specialized_fns\":{},\"devirtualized_trait_calls\":{},\"soa_columns\":{},\"soa_align_bytes\":16,\"wasm_bytes\":{},\"c11_bytes\":{},\"eval_result\":{}}}",
        MAX_MONO_DEPTH,
        w.mono.specialized_structs.len(),
        w.mono.specialized_fns.len(),
        w.mono.devirtualized_trait_calls,
        soa.columns.len(),
        w.wasm_out.wasm.bytes.len(),
        c.c11_out.c11.source.len(),
        res
    ))
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: vuro-v20-generics --selftest | --check <file> | --emit-wasm <file> <out.wasm> | --emit-c11 <file> <out.c>");
        process::exit(2);
    }
    match args[1].as_str() {
        "--selftest" => match run_selftest() {
            Ok(json) => println!("{}", json),
            Err(e) => { eprintln!("FAIL: {}", e); process::exit(1); }
        },
        "--check" => {
            let src = fs::read_to_string(&args[2]).unwrap_or_else(|e| { eprintln!("{}", e); process::exit(1); });
            match compile_v2_generics(&src) {
                Ok(m) => println!(
                    "{{\"status\":\"ok\",\"structs\":{},\"fns\":{},\"devirtualized\":{},\"soa_tables\":{}}}",
                    m.specialized_structs.len(), m.specialized_fns.len(), m.devirtualized_trait_calls, m.polymorphic_soa_tables.len()
                ),
                Err(ds) => { eprintln!("{}", vuro_v15_unified::diagnostics_to_json(&ds)); process::exit(1); }
            }
        }
        "--emit-wasm" => {
            let src = fs::read_to_string(&args[2]).unwrap_or_else(|e| { eprintln!("{}", e); process::exit(1); });
            match compile_v2_generics_to_wasm(&src, &WasmEmitOptions::default()) {
                Ok(w) => {
                    fs::write(&args[3], &w.wasm_out.wasm.bytes).unwrap();
                    println!("{{\"status\":\"ok\",\"wasm_bytes\":{}}}", w.wasm_out.wasm.bytes.len());
                }
                Err(e) => { eprintln!("{}", e); process::exit(1); }
            }
        }
        "--emit-c11" => {
            let src = fs::read_to_string(&args[2]).unwrap_or_else(|e| { eprintln!("{}", e); process::exit(1); });
            match compile_v2_generics_to_c11(&src) {
                Ok(c) => {
                    fs::write(&args[3], &c.c11_out.c11.source).unwrap();
                    println!("{{\"status\":\"ok\",\"c11_bytes\":{}}}", c.c11_out.c11.source.len());
                }
                Err(e) => { eprintln!("{}", e); process::exit(1); }
            }
        }
        other => {
            eprintln!("unknown flag: {}", other);
            process::exit(2);
        }
    }
}
