// SPDX-License-Identifier: Apache-2.0
//! CLI driver for unified Vuro v1.5 frontend verification and reference evaluation.

use std::{env, fs, process};
use vuro_v15_unified::diag::{diagnostics_to_json, json_escape};
use vuro_v15_unified::{compile_source, EvalConfig, RefEval, Value, KEYWORDS};

fn main() {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--check") => {
            let Some(path) = args.get(2) else {
                eprintln!("usage: vuro-v15-check --check <file.vuro>");
                process::exit(2);
            };
            let src = fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("failed to read {}: {}", path, e);
                process::exit(2);
            });
            match compile_source(&src) {
                Ok(hir) => {
                    let soa_cols: usize = hir.soa_layouts.values().map(|l| l.columns.len()).sum();
                    println!(
                        "{{\"status\":\"ok\",\"module\":\"{}\",\"structs\":{},\"enums\":{},\"functions\":{},\"soa_layouts\":{},\"soa_columns\":{},\"keywords\":{}}}",
                        json_escape(&hir.name), hir.structs.len(), hir.enums.len(),
                        hir.functions.len(), hir.soa_layouts.len(), soa_cols, KEYWORDS.len()
                    );
                }
                Err(diags) => {
                    println!(
                        "{{\"status\":\"error\",\"count\":{},\"diagnostics\":{}}}",
                        diags.len(),
                        diagnostics_to_json(&diags)
                    );
                    process::exit(1);
                }
            }
        }
        Some("--eval") => {
            let (Some(path), Some(entry)) = (args.get(2), args.get(3)) else {
                eprintln!("usage: vuro-v15-check --eval <file.vuro> <entry_fn>");
                process::exit(2);
            };
            let src = fs::read_to_string(path).unwrap_or_else(|e| {
                eprintln!("failed to read {}: {}", path, e);
                process::exit(2);
            });
            match compile_source(&src) {
                Ok(hir) => {
                    let mut ev = RefEval::new(&hir, EvalConfig::default());
                    match ev.call(entry, vec![]) {
                        Ok(res) => {
                            println!(
                                "{{\"status\":\"ok\",\"entry\":\"{}\",\"value\":\"{}\",\"steps\":{}}}",
                                json_escape(entry),
                                json_escape(&format!("{:?}", res.value)),
                                res.steps_used
                            );
                        }
                        Err(e) => {
                            println!("{{\"status\":\"trap\",\"error\":\"{}\"}}", json_escape(&e.to_string()));
                            process::exit(1);
                        }
                    }
                }
                Err(diags) => {
                    println!("{{\"status\":\"error\",\"diagnostics\":{}}}", diagnostics_to_json(&diags));
                    process::exit(1);
                }
            }
        }
        Some("--selftest") => run_selftest(),
        _ => {
            eprintln!("usage: vuro-v15-check [--check <file> | --eval <file> <fn> | --selftest]");
            process::exit(2);
        }
    }
}

fn run_selftest() {
    let sample = r#"
module selftest::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
fn main_sum() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 0.5, y: 0.0, z: 0.0 }, mass: 2.5 });
    ps.push(Particle { pos: Vec3 { x: 4.0, y: 5.0, z: 6.0 }, vel: Vec3 { x: 1.0, y: 0.0, z: 0.0 }, mass: 3.5 });
    let dt = 2.0;
    for i in 0..ps.len() {
        ps[i].pos.x += ps[i].vel.x * dt;
    }
    return reduce_sum(ps.pos.x) + reduce_sum(ps.mass);
}
"#;
    let hir = compile_source(sample).expect("selftest compile failed");
    let cols = hir.soa_layout("Particle").expect("Particle SoA layout").columns.len();
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let res = ev.call("main_sum", vec![]).expect("selftest eval failed");
    assert_eq!(cols, 7);
    assert_eq!(res.value, Value::F32(14.0));
    println!(
        "{{\"status\":\"ok\",\"keywords\":{},\"particle_soa_cols\":{},\"eval_result\":14.0,\"steps\":{}}}",
        KEYWORDS.len(), cols, res.steps_used
    );
}
