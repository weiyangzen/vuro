// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-wgsl-oracle` for live Apple Metal / WebGPU differential verification
//! (`WGSL_GPU == RefEval`) and fair ABBA/BAAB `.vuro WGSL` vs `hand-written WGSL` benchmarks.

use std::fs;
use std::path::PathBuf;
use std::process;

use wgsl_general_oracle::diff_oracle::run_oracle_suite;
use wgsl_general_oracle::fair_bench::{
    run_fair_bench_suite, DEFAULT_BENCH_ITERS, DEFAULT_BENCH_N,
};
use wgsl_general_oracle::wgpu_runner::GpuContext;
use wgsl_general_oracle::{run_negative_probes, FullOracleReceipt, DEFAULT_ORACLE_SEED};

fn main() {
    if let Err(err) = run_cli() {
        eprintln!("ERROR: {err}");
        process::exit(1);
    }
}

fn run_cli() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut do_oracle = false;
    let mut do_bench = false;
    let mut seed = DEFAULT_ORACLE_SEED;
    let mut bench_n = DEFAULT_BENCH_N;
    let mut bench_iters = DEFAULT_BENCH_ITERS;
    let mut json_out: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--all" => {
                do_oracle = true;
                do_bench = true;
            }
            "--oracle" => do_oracle = true,
            "--bench" => do_bench = true,
            "--seed" => {
                i += 1;
                let s = args.get(i).ok_or("--seed requires u64 argument")?;
                seed = if let Some(hex) = s.strip_prefix("0x") {
                    u64::from_str_radix(hex, 16).map_err(|e| format!("bad hex seed: {e}"))?
                } else {
                    s.parse::<u64>().map_err(|e| format!("bad seed: {e}"))?
                };
            }
            "--bench-n" => {
                i += 1;
                let s = args.get(i).ok_or("--bench-n requires u32 argument")?;
                bench_n = s.parse::<u32>().map_err(|e| format!("bad --bench-n: {e}"))?;
            }
            "--iters" => {
                i += 1;
                let s = args.get(i).ok_or("--iters requires usize argument")?;
                bench_iters = s.parse::<usize>().map_err(|e| format!("bad --iters: {e}"))?;
            }
            "--json-out" => {
                i += 1;
                let s = args.get(i).ok_or("--json-out requires path")?;
                json_out = Some(PathBuf::from(s));
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
        i += 1;
    }
    if !do_oracle && !do_bench {
        do_oracle = true;
        do_bench = true;
    }

    let ctx = GpuContext::new_headless()?;
    println!(
        "[GPU] Adapter: {} | Backend: {} | Type: {} | TimestampQuery: {} ({:.3} ns/tick)",
        ctx.info.name,
        ctx.info.backend,
        ctx.info.device_type,
        ctx.info.supports_timestamp_query,
        ctx.info.timestamp_period_ns
    );

    let negative_probes = run_negative_probes(&ctx)?;
    println!(
        "[NEG] Tamper detected: {} | Invalid WGSL rejected: {} | f64/io rejected: {}/{}",
        negative_probes.tamper_detected,
        negative_probes.invalid_wgsl_rejected,
        negative_probes.f64_shader_rejected,
        negative_probes.io_shader_rejected
    );

    let differential_oracle = if do_oracle {
        let summary = run_oracle_suite(&ctx, seed);
        println!(
            "[ORACLE] WGSL_GPU == RefEval: {}/{} passed | {} mismatches | {} elements verified | max_f32_abs={:.3e} max_f32_rel={:.3e} max_ulp={}",
            summary.passed_workloads,
            summary.total_workloads,
            summary.total_mismatches,
            summary.total_elements_verified,
            summary.max_f32_abs_diff,
            summary.max_f32_rel_diff,
            summary.max_f32_ulp_diff
        );
        for r in &summary.results {
            if !r.passed {
                eprintln!("  [FAIL] {}: {:?}", r.name, r.error);
            }
        }
        if summary.failed_workloads > 0 || summary.total_mismatches > 0 {
            return Err(format!(
                "differential oracle failed: {}/{} failed ({} mismatches)",
                summary.failed_workloads, summary.total_workloads, summary.total_mismatches
            ));
        }
        Some(summary)
    } else {
        None
    };

    let fair_benchmark = if do_bench {
        let report = run_fair_bench_suite(&ctx, bench_n, bench_iters)?;
        println!(
            "[BENCH] Fair WGSL-vs-WGSL ({}, N={}, iters={} per arm):",
            report.schedule, report.n, report.iters_per_side
        );
        for c in &report.cases {
            let dw = &c.dispatch_wall;
            let e2e = &c.e2e_h2d_dispatch_d2h;
            println!(
                "  - {:24} | emit={:4} us | parity_max_diff={:.2e}",
                c.name, c.vuro_wgsl_emit_us, c.parity_max_abs_diff
            );
            println!(
                "      dispatch_wall: vuro={:.3}ms (p95={:.3}, +/-{:.3}) vs hand={:.3}ms (p95={:.3}, +/-{:.3}) | ratio={:.3}x | {:.1} GB/s",
                dw.vuro_wgsl.median_ms, dw.vuro_wgsl.p95_ms, dw.vuro_wgsl.ci95_half_ms,
                dw.hand_wgsl.median_ms, dw.hand_wgsl.p95_ms, dw.hand_wgsl.ci95_half_ms,
                dw.ratio_vuro_over_hand, dw.vuro_wgsl.effective_gb_s
            );
            if let Some(ts) = &c.dispatch_gpu_timestamp {
                println!(
                    "      gpu_hw_ts    : vuro={:.3}ms (p95={:.3}, +/-{:.3}) vs hand={:.3}ms (p95={:.3}, +/-{:.3}) | ratio={:.3}x | {:.1} GB/s",
                    ts.vuro_wgsl.median_ms, ts.vuro_wgsl.p95_ms, ts.vuro_wgsl.ci95_half_ms,
                    ts.hand_wgsl.median_ms, ts.hand_wgsl.p95_ms, ts.hand_wgsl.ci95_half_ms,
                    ts.ratio_vuro_over_hand, ts.vuro_wgsl.effective_gb_s
                );
            }
            println!(
                "      e2e_h2d_d2h  : vuro={:.3}ms (p95={:.3}, +/-{:.3}) vs hand={:.3}ms (p95={:.3}, +/-{:.3}) | ratio={:.3}x",
                e2e.vuro_wgsl.median_ms, e2e.vuro_wgsl.p95_ms, e2e.vuro_wgsl.ci95_half_ms,
                e2e.hand_wgsl.median_ms, e2e.hand_wgsl.p95_ms, e2e.hand_wgsl.ci95_half_ms,
                e2e.ratio_vuro_over_hand
            );
        }
        Some(report)
    } else {
        None
    };

    let receipt = FullOracleReceipt {
        schema: "vuro.gpu005_wgsl_general_oracle.v1".into(),
        blueprint_item: "GPU-005".into(),
        host_os: std::env::consts::OS.into(),
        host_arch: std::env::consts::ARCH.into(),
        adapter: ctx.info.clone(),
        negative_probes,
        differential_oracle,
        fair_benchmark,
    };

    if let Some(path) = json_out {
        let pretty = serde_json::to_string_pretty(&receipt)
            .map_err(|e| format!("failed to serialize receipt JSON: {e}"))?;
        fs::write(&path, pretty).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
        println!("[RECEIPT] Wrote {}", path.display());
    }
    Ok(())
}
