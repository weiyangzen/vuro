// SPDX-License-Identifier: Apache-2.0
//! CLI entrypoint for unified Vuro v1.6 frontend check, `.vpkg` DAG check,
//! `<15 ms` incremental benchmark, and `RefEval` execution.

use std::path::Path;
use std::{env, fs, process};
use vuro_v15_unified::{
    compile_source, diag::diagnostics_to_json, diag::json_escape, resolve_and_compile_dag,
    EvalConfig, IncrementalFrontend, ModuleSourceMap, RefEval, Value, KEYWORDS,
};

fn main() {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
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
                        "{{\"status\":\"ok\",\"module\":\"{}\",\"structs\":{},\"enums\":{},\"functions\":{},\"soa_layouts\":{},\"soa_columns\":{},\"rodata_strings\":{},\"rodata_bytes\":{},\"keywords\":{}}}",
                        json_escape(&hir.name), hir.structs.len(), hir.enums.len(),
                        hir.functions.len(), hir.soa_layouts.len(), soa_cols,
                        hir.rodata_strings.len(), hir.rodata_strings.blob().len(), KEYWORDS.len()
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
        Some("--check-vpkg") => {
            let Some(dir) = args.get(2) else {
                eprintln!("usage: vuro-v15-check --check-vpkg <pkg_dir> [entry_mod]");
                process::exit(2);
            };
            let t0 = std::time::Instant::now();
            match ModuleSourceMap::load_dir(Path::new(dir)) {
                Ok(sources) => {
                    let entry = args
                        .get(3)
                        .cloned()
                        .unwrap_or_else(|| "app::main".to_string());
                    match resolve_and_compile_dag(&entry, &sources) {
                        Ok(prog) => {
                            let topo_json = prog
                                .topo_order
                                .iter()
                                .map(|m| format!("\"{}\"", json_escape(m)))
                                .collect::<Vec<_>>()
                                .join(",");
                            println!(
                                "{{\"status\":\"ok\",\"entry\":\"{}\",\"topo_order\":[{}],\"functions\":{},\"rodata_strings\":{},\"elapsed_us\":{}}}",
                                json_escape(&prog.entry),
                                topo_json,
                                prog.hir.functions.len(),
                                prog.hir.rodata_strings.len(),
                                t0.elapsed().as_micros()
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
        Some("--bench-incremental") => {
            let num_mods: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(24);
            let iters: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(32);
            run_incremental_bench(num_mods, iters);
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
                            let str_val = ev
                                .read_str_value(&res.value)
                                .ok()
                                .map(|s| format!("\"{}\"", json_escape(&s)))
                                .unwrap_or_else(|| "null".into());
                            println!(
                                "{{\"status\":\"ok\",\"entry\":\"{}\",\"value\":\"{}\",\"text\":{},\"steps\":{}}}",
                                json_escape(entry),
                                json_escape(&format!("{:?}", res.value)),
                                str_val,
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
        Some("--check-async") => {
            let Some(path) = args.get(2) else {
                eprintln!("usage: vuro-v15-check --check-async <file.vuro>");
                process::exit(2);
            };
            let src = fs::read_to_string(path).unwrap_or_else(|e| { eprintln!("read {}: {}", path, e); process::exit(2); });
            match compile_source(&src) {
                Ok(hir) => match vuro_v15_unified::lower_async_module(&hir) {
                    Ok(machines) => {
                        let mjson = machines.iter().map(|m| {
                            format!("{{\"fn\":\"{}\",\"states\":{},\"awaits\":{},\"frame_bytes\":{},\"spilled\":{},\"stack_only\":{}}}",
                                json_escape(&m.fn_name), m.state_count(), m.frame.await_count, m.frame.total_bytes, m.frame.spilled_count, m.frame.stack_only_locals)
                        }).collect::<Vec<_>>().join(",");
                        println!("{{\"status\":\"ok\",\"async_machines\":[{}]}}", mjson);
                    }
                    Err(ds) => { println!("{{\"status\":\"error\",\"diagnostics\":{}}}", diagnostics_to_json(&ds)); process::exit(1); }
                },
                Err(ds) => { println!("{{\"status\":\"error\",\"diagnostics\":{}}}", diagnostics_to_json(&ds)); process::exit(1); }
            }
        }
        Some("--emit-async-c11") => {
            let Some(path) = args.get(2) else {
                eprintln!("usage: vuro-v15-check --emit-async-c11 <file.vuro>");
                process::exit(2);
            };
            let src = fs::read_to_string(path).unwrap_or_else(|e| { eprintln!("read {}: {}", path, e); process::exit(2); });
            match compile_source(&src).and_then(|hir| {
                let machines = vuro_v15_unified::lower_async_module(&hir)?;
                Ok(vuro_v15_unified::emit_async_c11(&machines, &hir))
            }) {
                Ok(c11) => print!("{}", c11),
                Err(ds) => { eprintln!("{}", diagnostics_to_json(&ds)); process::exit(1); }
            }
        }
        Some("--selftest") => run_selftest(),
        _ => {
            eprintln!("usage: vuro-v15-check [--check <file> | --check-vpkg <dir> [entry] | --bench-incremental <mods> <iters> | --eval <file> <fn> | --selftest]");
            process::exit(2);
        }
    }
}

fn run_incremental_bench(num_mods: usize, iters: usize) {
    let mut sources = ModuleSourceMap::new();
    for i in 0..num_mods {
        let mut s = format!("module bench::m{};\n", i);
        if i > 0 {
            s.push_str(&format!("import bench::m{};\n", i - 1));
        }
        s.push_str(&format!(
            "const K_{0}: u32 = {1}u32;\n\
             fn step_{0}(x: u32) -> u32 effect(pure) {{\n\
                 let tag = \"mod_{0}_🚀\";\n\
                 let mut acc = x + K_{0} + tag.len_chars();\n\
                 for j in 0..4u32 {{ acc += j; }}\n\
                 return acc;\n\
             }}\n",
            i,
            i + 1
        ));
        sources.insert(format!("bench::m{}", i), s);
    }
    let entry_src = format!(
        "module bench::entry;\n\
         import bench::m{};\n\
         fn run_entry(v: u32) -> u32 effect(pure) {{ return step_{}(v); }}\n",
        num_mods - 1,
        num_mods - 1
    );
    sources.insert("bench::entry", entry_src);

    let mut inc = IncrementalFrontend::new(sources);
    let cold = inc.check_incremental("bench::entry").expect("cold incremental check failed");
    let mut samples_us = Vec::with_capacity(iters);
    let mut last_hits = 0usize;
    let mut last_reparsed = 0usize;
    for k in 0..iters {
        let updated = format!(
            "module bench::entry;\n\
             import bench::m{};\n\
             fn run_entry(v: u32) -> u32 effect(pure) {{ return step_{}(v) + {}u32; }}\n",
            num_mods - 1,
            num_mods - 1,
            k
        );
        inc.update_module("bench::entry", updated);
        let r = inc.check_incremental("bench::entry").expect("warm incremental check failed");
        samples_us.push(r.elapsed_us);
        last_hits = r.cache_hits;
        last_reparsed = r.reparsed_modules;
    }
    samples_us.sort_unstable();
    let median_us = samples_us[samples_us.len() / 2];
    let p99_us = samples_us[(samples_us.len() * 99 / 100).min(samples_us.len() - 1)];
    let max_us = *samples_us.last().unwrap_or(&0);
    println!(
        "{{\"status\":\"ok\",\"modules\":{},\"iters\":{},\"cold_us\":{},\"median_us\":{},\"p99_us\":{},\"max_us\":{},\"cache_hits\":{},\"reparsed_modules\":{}}}",
        num_mods + 1, iters, cold.elapsed_us, median_us, p99_us, max_us, last_hits, last_reparsed
    );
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
