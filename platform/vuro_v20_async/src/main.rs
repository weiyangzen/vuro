// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI driver for `vuro-v20-async` (`--selftest`, `--check <file>`, `--bench-500`).

use std::env;
use std::fs;
use std::process;
use vuro_v20_async::{
    emit_c11_fsm_source, lower_async_source, run_500_concurrent_structured_cancel_workload,
};

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: vuro-v20-async --selftest | --check <file> | --bench-500");
        process::exit(2);
    }
    match args[1].as_str() {
        "--selftest" | "--bench-500" => {
            let sample = r#"
module selftest::async_core;
async fn handle_conn(port: i32) -> i32 effect(async) {
    let sock = tcp_connect(port);
    let tmr = timer_arm(100);
    await sock_send(sock);
    await sock_recv(sock);
    timer_cancel(tmr);
    sock_close(sock);
    return 0;
}
"#;
            let lowered = lower_async_source(sample).unwrap_or_else(|ds| {
                eprintln!("{}", vuro_v15_unified::diagnostics_to_json(&ds));
                process::exit(1);
            });
            let c11 = emit_c11_fsm_source(&lowered.fsms[0]);
            let rec = run_500_concurrent_structured_cancel_workload().unwrap_or_else(|e| {
                eprintln!("reactor error: {}", e);
                process::exit(1);
            });
            if rec.leaked_handles != 0 || rec.reactor_live_sockets_after != 0 || rec.double_frees != 0 {
                eprintln!("FAIL: handle leak or double-free detected: {:?}", rec);
                process::exit(1);
            }
            println!(
                "{{\"status\":\"ok\",\"backend\":\"{:?}\",\"fsm_states\":{},\"fsm_frame_bytes\":{},\"c11_fsm_bytes\":{},\"tasks_spawned\":{},\"tasks_completed\":{},\"tasks_cancelled\":{},\"handles_acquired\":{},\"handles_dropped_cancel\":{},\"leaked_handles\":{},\"double_frees\":{},\"reactor_live_sockets_after\":{},\"tcp_echo_bytes\":{},\"heap_allocs_per_poll\":{}}}",
                rec.backend,
                lowered.fsms[0].states.len(),
                lowered.fsms[0].total_frame_bytes,
                c11.len(),
                rec.tasks_spawned,
                rec.tasks_completed_normal,
                rec.tasks_cancelled,
                rec.total_handles_acquired,
                rec.total_handles_dropped_on_cancel,
                rec.leaked_handles,
                rec.double_frees,
                rec.reactor_live_sockets_after,
                rec.tcp_echo_bytes_verified,
                rec.heap_allocs_per_poll_step
            );
        }
        "--check" => {
            let src = fs::read_to_string(&args[2]).unwrap_or_else(|e| { eprintln!("{}", e); process::exit(1); });
            match lower_async_source(&src) {
                Ok(m) => println!(
                    "{{\"status\":\"ok\",\"fsms\":{},\"suspend_points\":{}}}",
                    m.fsms.len(),
                    m.report.total_suspend_points
                ),
                Err(ds) => {
                    eprintln!("{}", vuro_v15_unified::diagnostics_to_json(&ds));
                    process::exit(1);
                }
            }
        }
        other => {
            eprintln!("unknown option: {}", other);
            process::exit(2);
        }
    }
}
