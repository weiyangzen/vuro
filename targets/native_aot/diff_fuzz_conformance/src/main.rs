// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI `vuro-diff-fuzz` running the 10,000-trace 4-backend differential conformance campaign.

use std::env;
use std::process;

use vuro_aot_diff_fuzz::{run_diff_fuzz_campaign, DiffFuzzConfig};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut cfg = DiffFuzzConfig::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--traces" if i + 1 < args.len() => {
                cfg.total_traces = args[i + 1].parse().unwrap_or(10_000);
                i += 2;
            }
            "--seed" if i + 1 < args.len() => {
                cfg.seed = args[i + 1].parse().unwrap_or(20_260_401);
                i += 2;
            }
            "--threads" if i + 1 < args.len() => {
                cfg.threads = args[i + 1].parse().unwrap_or(4);
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }
    match run_diff_fuzz_campaign(&cfg) {
        Ok(r) => {
            println!(
                "{{\"status\":\"ok\",\"total_traces\":{},\"value_traces\":{},\"async_fsm_traces\":{},\"trap_traces\":{},\"asan_ubsan_traces\":{},\"divergences\":{},\"ub_errors\":{},\"ir_verified_functions\":{},\"native_aot_cc_invocations\":{},\"elapsed_ms\":{:.2}}}",
                r.total_traces,
                r.value_traces_verified,
                r.async_fsm_traces_verified,
                r.trap_traces_verified,
                r.asan_ubsan_traces_verified,
                r.divergences,
                r.ub_errors,
                r.ir_verified_functions,
                r.native_aot_cc_invocations,
                r.elapsed_ms
            );
        }
        Err(e) => {
            eprintln!("diff-fuzz failed: {e}");
            process::exit(1);
        }
    }
}
