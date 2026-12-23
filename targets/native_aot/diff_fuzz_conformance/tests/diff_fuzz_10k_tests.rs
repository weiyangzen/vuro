// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! V2-AOT-03 Integration Test: 10,000-Trace 4-Backend Differential Conformance
//! (`RefEval` == `Wasm32` == `C11` == `Native AOT`) + ASan/UBSan + `--verify-ir`.

use vuro_aot_diff_fuzz::{run_diff_fuzz_campaign, DiffFuzzConfig};

#[test]
fn test_10000_trace_4way_differential_conformance_zero_divergences_zero_ub() {
    let cfg = DiffFuzzConfig {
        total_traces: 10_000,
        seed: 20_260_401,
        batch_size: 100,
        asan_ubsan_batches: 5,
        verify_ir: true,
        threads: std::thread::available_parallelism().map(|n| n.get().min(8)).unwrap_or(4),
    };
    let r = run_diff_fuzz_campaign(&cfg).expect("10,000-trace diff-fuzz campaign");
    assert_eq!(r.total_traces, 10_000);
    assert_eq!(r.divergences, 0);
    assert_eq!(r.ub_errors, 0);
    assert_eq!(r.native_aot_cc_invocations, 0);
    assert!(r.value_traces_verified >= 8_000);
    assert!(r.async_fsm_traces_verified >= 1_000);
    assert!(r.trap_traces_verified >= 500);
    assert!(r.asan_ubsan_traces_verified >= 1_500);
    assert!(r.ir_verified_functions >= 10_000);
    println!(
        "[V2-AOT-03] 10,000-trace 4-way conformance PASSED in {:.2}s | value={} async_fsm={} trap={} asan_ubsan={} ir_fns={} divergences=0 ub=0",
        r.elapsed_ms / 1000.0,
        r.value_traces_verified,
        r.async_fsm_traces_verified,
        r.trap_traces_verified,
        r.asan_ubsan_traces_verified,
        r.ir_verified_functions
    );
}
