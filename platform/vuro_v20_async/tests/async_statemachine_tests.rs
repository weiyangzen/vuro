// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! V2-PLT-03 Comprehensive Stackless `async`/`await`, Linear Handle Conservation,
//! Anti-Cartesian `lease x await` / `@shader x async` Static Rejection,
//! and 500-Concurrent-Task OS `NetReactor` Structured Cancellation Test Suite.

use vuro_v20_async::*;

#[test]
fn test_stackless_fsm_lowering_live_handles_and_lifo_drop_cancel_c11() {
    let src = r#"
module test::fsm_lower;
async fn fetch_pair(addr: i32) -> i32 effect(async) {
    let s1 = tcp_connect(addr);
    await sock_send(s1);
    let s2 = pipe_open(addr);
    let tmr = timer_arm(50);
    await sock_recv(s1);
    timer_cancel(tmr);
    pipe_close(s2);
    sock_close(s1);
    return 1;
}
"#;
    let lowered = lower_async_source(src).expect("valid async fn should lower");
    assert_eq!(lowered.fsms.len(), 1);
    let fsm = &lowered.fsms[0];
    assert!(fsm.zero_heap_per_poll);
    assert_eq!(fsm.states.len(), 3, "Start + Suspended_1 + Suspended_2");
    assert_eq!(fsm.states[1].live_handles.len(), 1);
    assert_eq!(fsm.states[1].live_handles[0].0, "s1");
    // At Suspended_2, s1, s2, tmr are live in acquisition order -> LIFO cancel order is tmr, s2, s1!
    let live2: Vec<&str> = fsm.states[2].live_handles.iter().map(|(n, _)| n.as_str()).collect();
    let lifo2: Vec<&str> = fsm.states[2].cancel_drop_lifo.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(live2, vec!["s1", "s2", "tmr"]);
    assert_eq!(lifo2, vec!["tmr", "s2", "s1"]);

    let c11 = emit_c11_fsm_source(fsm);
    assert!(c11.contains("LIFO drop `tmr`"));
    assert!(c11.contains("LIFO drop `s2`"));
    assert!(c11.contains("LIFO drop `s1`"));
    assert!(c11.contains("__VuroFsm_fetch_pair_CANCELLED"));
}

#[test]
fn test_500_concurrent_async_tcp_timer_channel_structured_cancellation_zero_leaks() {
    let rec = run_500_concurrent_structured_cancel_workload().expect("500-task OS reactor run");
    assert_eq!(rec.tasks_spawned, 500);
    assert_eq!(rec.tasks_completed_normal + rec.tasks_cancelled, 500);
    assert!(rec.tasks_completed_normal >= 50, "expected short tasks to complete normally: {:?}", rec);
    assert!(rec.tasks_cancelled >= 200, "expected mid-flight suspended tasks cancelled: {:?}", rec);
    assert_eq!(rec.leaked_handles, 0, "MUST have 0 leaked linear handles: {:?}", rec);
    assert_eq!(rec.double_frees, 0, "MUST have 0 double-frees: {:?}", rec);
    assert_eq!(rec.reactor_live_sockets_after, 0, "MUST close 100% of OS sockets in NetReactor: {:?}", rec);
    assert_eq!(rec.heap_allocs_per_poll_step, 0);
    assert_eq!(
        rec.total_handles_acquired,
        rec.total_handles_consumed_normal + rec.total_handles_dropped_on_cancel,
        "exact linear conservation law: acquired == consumed_normal + dropped_on_cancel"
    );
    assert!(rec.tcp_echo_bytes_verified > 0, "real loopback TCP bytes must flow over NetReactor");
}

#[test]
fn test_native_reactor_and_wasm_poll_bridge_state_transition_parity() {
    let mut native = StructuredScopeExecutor::new(64).expect("native reactor");
    let mut wasm = WasmPollBridge::new(64);
    let schedule = [0u32, 1, 2, 3, 10, 50, 100, 2, 0, 25];
    for &y in &schedule {
        native.spawn(TaskFsm::ChannelTask { phase: 0, yields_left: y, handle_a: None, handle_b: None, accum: 0 });
        wasm.spawn_channel(y);
    }
    for _ in 0..5 {
        let _ = native.poll_all_once(Some(0)).expect("native poll");
        wasm.poll_once();
    }
    native.cancel_scope();
    wasm.cancel_all();

    let n_rec = native.summary(0);
    assert_eq!(n_rec.leaked_handles, 0);
    assert_eq!(n_rec.double_frees, 0);
    assert_eq!(wasm.tracker.live_count(), 0);
    assert_eq!(wasm.tracker.double_frees, 0);
    assert_eq!(n_rec.total_handles_acquired, wasm.tracker.total_acquired);
    assert_eq!(n_rec.total_handles_consumed_normal, wasm.tracker.total_consumed_normal);
    assert_eq!(n_rec.total_handles_dropped_on_cancel, wasm.tracker.total_dropped_on_cancel);
    assert_eq!(wasm.results().len(), schedule.len());
}

#[test]
fn test_static_rejection_of_lease_across_await_shader_async_and_linear_leaks() {
    let negative_cases: [(&str, &str, &str); 9] = [
        // 1. Direct lease x await (Anti-Cartesian Law 2)
        (
            "lease_across_await_direct",
            "E_LEASE_ACROSS_AWAIT",
            r#"
module neg::lease_await;
async fn bad(buf: i32) -> i32 effect(async) {
    lease(buf) {
        await sleep(10);
    }
    return 0;
}
"#,
        ),
        // 2. Nested lease -> if -> await (Anti-Cartesian Law 2)
        (
            "lease_across_await_nested",
            "E_LEASE_ACROSS_AWAIT",
            r#"
module neg::lease_nested;
async fn bad(buf: i32, flag: i32) -> i32 effect(async) {
    lease(buf) {
        if flag {
            let x = await recv_msg(buf);
        }
    }
    return 0;
}
"#,
        ),
        // 3. @shader async fn (Anti-Cartesian Law 3)
        (
            "shader_with_async_fn",
            "E_SHADER_FORBIDDEN_EFFECT",
            r#"
module neg::shader_async;
@shader(workgroup = 64)
async fn bad_kernel(x: i32) -> i32 effect(async) {
    await yield_now(x);
    return x;
}
"#,
        ),
        // 4. @shader sync fn containing await (Anti-Cartesian Law 3)
        (
            "shader_with_await_stmt",
            "E_SHADER_FORBIDDEN_EFFECT",
            r#"
module neg::shader_await;
@shader(workgroup = 64)
fn bad_kernel(x: i32) -> i32 effect(pure) {
    await yield_now(x);
    return x;
}
"#,
        ),
        // 5. await inside non-async function
        (
            "await_outside_async",
            "E_AWAIT_OUTSIDE_ASYNC",
            r#"
module neg::sync_await;
fn bad_sync(x: i32) -> i32 effect(io) {
    await sleep(x);
    return 0;
}
"#,
        ),
        // 6. Linear socket handle leaked at function return
        (
            "linear_handle_leak",
            "E_LINEAR_HANDLE_LEAK",
            r#"
module neg::leak;
async fn bad_leak(port: i32) -> i32 effect(async) {
    let s = tcp_connect(port);
    await sock_send(s);
    return 1;
}
"#,
        ),
        // 7. Linear handle used after close (use-after-move)
        (
            "linear_use_after_move",
            "E_LINEAR_USE_AFTER_MOVE",
            r#"
module neg::uam;
async fn bad_uam(port: i32) -> i32 effect(async) {
    let s = tcp_connect(port);
    sock_close(s);
    sock_send(s);
    return 0;
}
"#,
        ),
        // 8. Linear handle double-close
        (
            "linear_double_close",
            "E_LINEAR_DOUBLE_CLOSE",
            r#"
module neg::dbl_close;
async fn bad_dbl(port: i32) -> i32 effect(async) {
    let s = tcp_connect(port);
    sock_close(s);
    sock_close(s);
    return 0;
}
"#,
        ),
        // 9. Divergent linear handle consumption across if/else branches
        (
            "linear_branch_divergence",
            "E_LINEAR_HANDLE_LEAK",
            r#"
module neg::branch_div;
async fn bad_branch(port: i32, c: i32) -> i32 effect(async) {
    let s = tcp_connect(port);
    if c {
        sock_close(s);
    } else {
        await sock_send(s);
    }
    return 0;
}
"#,
        ),
    ];

    for (name, expected_code, src) in negative_cases {
        match lower_async_source(src) {
            Ok(_) => panic!("[{}] expected static rejection `{}` but succeeded!", name, expected_code),
            Err(diags) => {
                assert!(
                    diags.iter().any(|d| d.code == expected_code),
                    "[{}] expected `{}`, got {:?}",
                    name,
                    expected_code,
                    diags
                );
            }
        }
    }
}
