// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-diff-fuzz` for the `MIG-011` L1/L2 Un-Gameable Coverage Engine:
//! runs `10,000+` 4-way out-of-process cross-backend differential verification, live
//! delta-shrinker self-test against an injected C11 bug, and `10,000,000+` multi-target
//! structure-aware fuzzing.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use diff_fuzz_10k::{
    format_receipt_json, run_differential_suite, run_fuzz_campaign, run_shrinker_self_test,
    DiffRunConfig,
};

fn parse_u64_arg(s: &str) -> Result<u64, String> {
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|e| format!("invalid hex u64 `{s}`: {e}"))
    } else {
        s.parse::<u64>().map_err(|e| format!("invalid u64 `{s}`: {e}"))
    }
}

fn print_usage() {
    eprintln!(
        "Usage: vuro-diff-fuzz [--programs N] [--fuzz-iters M] [--seed S] [--batch-size B] \
         [--threads T] [--out-json PATH] [--counterexample-dir DIR]"
    );
}

fn main() -> ExitCode {
    let mut cfg = DiffRunConfig::default();
    let mut fuzz_iters: u64 = 10_000_000;
    let mut out_json: Option<PathBuf> = None;

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                print_usage();
                return ExitCode::SUCCESS;
            }
            "--programs" => {
                i += 1;
                let Some(v) = args.get(i).and_then(|s| s.parse::<usize>().ok()) else {
                    eprintln!("error: --programs requires integer");
                    return ExitCode::FAILURE;
                };
                cfg.programs = v;
            }
            "--fuzz-iters" => {
                i += 1;
                let Some(v) = args.get(i).and_then(|s| parse_u64_arg(s).ok()) else {
                    eprintln!("error: --fuzz-iters requires integer");
                    return ExitCode::FAILURE;
                };
                fuzz_iters = v;
            }
            "--seed" => {
                i += 1;
                let Some(v) = args.get(i).and_then(|s| parse_u64_arg(s).ok()) else {
                    eprintln!("error: --seed requires u64 (dec or 0x hex)");
                    return ExitCode::FAILURE;
                };
                cfg.seed = v;
            }
            "--batch-size" => {
                i += 1;
                let Some(v) = args.get(i).and_then(|s| s.parse::<usize>().ok()) else {
                    eprintln!("error: --batch-size requires integer");
                    return ExitCode::FAILURE;
                };
                cfg.batch_size = v.max(1);
            }
            "--threads" => {
                i += 1;
                let Some(v) = args.get(i).and_then(|s| s.parse::<usize>().ok()) else {
                    eprintln!("error: --threads requires integer");
                    return ExitCode::FAILURE;
                };
                cfg.threads = v.clamp(1, 32);
            }
            "--out-json" => {
                i += 1;
                let Some(p) = args.get(i) else {
                    eprintln!("error: --out-json requires path");
                    return ExitCode::FAILURE;
                };
                out_json = Some(PathBuf::from(p));
            }
            "--counterexample-dir" => {
                i += 1;
                let Some(p) = args.get(i) else {
                    eprintln!("error: --counterexample-dir requires directory");
                    return ExitCode::FAILURE;
                };
                cfg.counterexample_dir = Some(PathBuf::from(p));
            }
            other => {
                eprintln!("error: unknown argument `{other}`");
                print_usage();
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }

    let t0 = Instant::now();
    let diff = run_differential_suite(&cfg);
    let shrink = run_shrinker_self_test(cfg.counterexample_dir.as_deref());
    let fuzz = run_fuzz_campaign(fuzz_iters, cfg.seed, cfg.threads);
    let total_secs = t0.elapsed().as_secs_f64();

    let receipt = format_receipt_json(cfg.seed, &diff, &shrink, &fuzz, total_secs);
    if let Some(path) = &out_json {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if let Err(e) = fs::write(path, &receipt) {
            eprintln!("error writing {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    }
    print!("{receipt}");

    let all_ok = diff.mismatches.is_empty()
        && diff.out_of_process_c11_verified == diff.programs_tested
        && diff.out_of_process_node_wasm_verified == diff.programs_tested
        && diff.vrb2_verified == diff.programs_tested
        && shrink.passed
        && fuzz.total_executions >= fuzz_iters
        && fuzz.total_panics == 0
        && fuzz.html_invariant_violations == 0;

    if all_ok {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "FAIL: mismatches={}, c11={}/{}, wasm={}/{}, shrink={}, fuzz_panics={}, html_violations={}",
            diff.mismatches.len(),
            diff.out_of_process_c11_verified,
            diff.programs_tested,
            diff.out_of_process_node_wasm_verified,
            diff.programs_tested,
            shrink.passed,
            fuzz.total_panics,
            fuzz.html_invariant_violations,
        );
        ExitCode::FAILURE
    }
}
