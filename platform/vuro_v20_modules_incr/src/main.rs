// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI driver for `vuro-v20-modules` (`--selftest`, `--build <dir>`, `--bench-50`).

use std::env;
use std::fs;
use std::path::Path;
use std::process;
use vuro_v20_modules_incr::{build_project_incremental, generate_50_module_project};

fn run_bench_50() -> Result<String, String> {
    let tmp = std::env::temp_dir().join(format!("vuro_v20_bench50_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let leaf_file = generate_50_module_project(&tmp).map_err(|e| e.to_string())?;

    // 1. Cold build (50 modules)
    let cold = build_project_incremental(&tmp, None).map_err(|ds| vuro_v15_unified::diagnostics_to_json(&ds))?;
    if cold.total_modules != 50 || cold.recompiled_modules != 50 {
        return Err(format!("cold build mismatch: {:?}", cold.total_modules));
    }

    // 2. Warm no-op build
    let warm = build_project_incremental(&tmp, None).map_err(|ds| vuro_v15_unified::diagnostics_to_json(&ds))?;
    if warm.cache_hits != 50 || warm.recompiled_modules != 0 {
        return Err(format!("warm build had unexpected misses: hits={}", warm.cache_hits));
    }

    // 3. Single-leaf body edit incremental rebuilds across 15 iterations (measure exact P50 & P95)
    let mut samples_ms: Vec<f64> = Vec::with_capacity(15);
    let mut last_incr_hash = String::new();
    for iter in 0..15u32 {
        let edited = format!(
            "module bench50::m48;\nuse bench50::m47::compute_47;\nuse bench50::m43::compute_43;\npub fn compute_48(x: i32) -> i32 effect(pure) {{\n    return x * 3 + {};\n}}\n",
            100 + iter
        );
        fs::write(&leaf_file, &edited).map_err(|e| e.to_string())?;
        let incr = build_project_incremental(&tmp, None).map_err(|ds| vuro_v15_unified::diagnostics_to_json(&ds))?;
        if incr.recompiled_modules != 1 || incr.cache_hits != 49 {
            return Err(format!(
                "expected early-cutoff 1 recompiled / 49 hits, got {} / {}",
                incr.recompiled_modules, incr.cache_hits
            ));
        }
        samples_ms.push(incr.elapsed_ms());
        last_incr_hash = incr.bundle_blake3;
    }

    // 4. Clean build on the final edited state must produce byte-identical BLAKE3 bundle!
    let clean_cache = tmp.join(".vuro_cache_clean");
    let clean = build_project_incremental(&tmp, Some(&clean_cache))
        .map_err(|ds| vuro_v15_unified::diagnostics_to_json(&ds))?;
    let byte_identical = last_incr_hash == clean.bundle_blake3;
    let _ = fs::remove_dir_all(&tmp);
    if !byte_identical {
        return Err(format!("incremental vs clean hash drift: {} vs {}", last_incr_hash, clean.bundle_blake3));
    }

    samples_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = samples_ms[samples_ms.len() / 2];
    let p95 = samples_ms[(samples_ms.len() * 95 / 100).min(samples_ms.len() - 1)];

    Ok(format!(
        "{{\"status\":\"ok\",\"modules\":50,\"cold_ms\":{:.3},\"warm_ms\":{:.3},\"incr_p50_ms\":{:.3},\"incr_p95_ms\":{:.3},\"incr_recompiled\":1,\"incr_cache_hits\":49,\"byte_identical_vs_clean\":true,\"bundle_blake3\":\"{}\"}}",
        cold.elapsed_ms(),
        warm.elapsed_ms(),
        p50,
        p95,
        last_incr_hash
    ))
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: vuro-v20-modules --selftest | --bench-50 | --build <project_dir>");
        process::exit(2);
    }
    match args[1].as_str() {
        "--selftest" | "--bench-50" => match run_bench_50() {
            Ok(json) => println!("{}", json),
            Err(e) => { eprintln!("FAIL: {}", e); process::exit(1); }
        },
        "--build" => match build_project_incremental(Path::new(&args[2]), None) {
            Ok(r) => println!(
                "{{\"status\":\"ok\",\"modules\":{},\"hits\":{},\"recompiled\":{},\"elapsed_ms\":{:.3},\"bundle_blake3\":\"{}\"}}",
                r.total_modules, r.cache_hits, r.recompiled_modules, r.elapsed_ms(), r.bundle_blake3
            ),
            Err(ds) => {
                eprintln!("{}", vuro_v15_unified::diagnostics_to_json(&ds));
                process::exit(1);
            }
        },
        other => {
            eprintln!("unknown option: {}", other);
            process::exit(2);
        }
    }
}
