// SPDX-License-Identifier: Apache-2.0
//! Comprehensive unit, cooperative executor, live C11 parity, and adversarial tests for `VUR-Z-003`.

use std::process::Command;

use crate::diag::diagnostics_to_json;
use crate::stackless_async::*;
use crate::{compile_source, Value};

#[test]
fn test_stackless_async_multi_await_frame_layout_and_executor() {
    let src = r#"
module test::async_io;
fn double_it(v: i32) -> i32 effect(pure) { return v * 2; }

async fn fetch_and_sum(seed: i32, chan: u32) -> i32 effect(async_io, ipc) {
    let local_tmp = seed + 1;
    let keep_across = double_it(local_tmp);
    let a: i32 = await chan;
    let b: i32 = await (chan + 1u32);
    return keep_across + a + b;
}
"#;
    let hir = compile_source(src).expect("valid async fn failed to compile");
    let machines = lower_async_module(&hir).expect("async lowering failed");
    assert_eq!(machines.len(), 1);
    let m = &machines[0];
    assert_eq!(m.fn_name, "fetch_and_sum");
    assert_eq!(m.frame.await_count, 2);
    assert_eq!(m.state_count(), 3);
    assert!(
        m.frame.total_bytes <= MAX_ASYNC_FRAME_BYTES,
        "frame {}B > 256B",
        m.frame.total_bytes
    );
    // `local_tmp` is NOT live across any await -> kept stack-only!
    assert!(m.frame.field("local_tmp").is_none());
    assert!(m.frame.field("keep_across").is_some());
    assert!(m.frame.field("a").is_some());
    assert!(m.frame.stack_only_locals >= 1);

    // Execute via cooperative zero-heap StacklessExecutor
    let exec = StacklessExecutor::new(&hir, machines.clone());
    let mut t1 = exec
        .spawn("fetch_and_sum", vec![Value::I32(4), Value::U32(10)])
        .unwrap();
    let mut t2 = exec
        .spawn("fetch_and_sum", vec![Value::I32(9), Value::U32(20)])
        .unwrap();

    // Interleave t1 and t2 cooperatively (simulating concurrent zbus/io_uring completions)
    assert_eq!(
        exec.poll_once(&mut t1, None).unwrap(),
        PollOutcome::Pending { wait_token: 10, next_state: 1 }
    );
    assert_eq!(
        exec.poll_once(&mut t2, None).unwrap(),
        PollOutcome::Pending { wait_token: 20, next_state: 1 }
    );
    // Polling without readiness stays pending on same wait_token
    assert_eq!(
        exec.poll_once(&mut t1, None).unwrap(),
        PollOutcome::Pending { wait_token: 10, next_state: 1 }
    );
    // Deliver first completion to t1 (100) and t2 (200)
    assert_eq!(
        exec.poll_once(&mut t1, Some(Value::I32(100))).unwrap(),
        PollOutcome::Pending { wait_token: 11, next_state: 2 }
    );
    assert_eq!(
        exec.poll_once(&mut t2, Some(Value::I32(200))).unwrap(),
        PollOutcome::Pending { wait_token: 21, next_state: 2 }
    );
    // Deliver second completion:
    // t1: keep_across = (4+1)*2 = 10; 10 + 100 + 50 = 160
    // t2: keep_across = (9+1)*2 = 20; 20 + 200 + 70 = 290
    assert_eq!(
        exec.poll_once(&mut t1, Some(Value::I32(50))).unwrap(),
        PollOutcome::Ready(Value::I32(160))
    );
    assert_eq!(
        exec.poll_once(&mut t2, Some(Value::I32(70))).unwrap(),
        PollOutcome::Ready(Value::I32(290))
    );
    // Repolling completed future triggers deterministic trap
    assert_eq!(exec.poll_once(&mut t1, None).unwrap(), PollOutcome::RepollTrap);

    // Live C11 compile-and-run parity with `clang -std=c11 -Wall -Wextra -Werror`
    let c11 = emit_async_c11(&machines, &hir);
    assert!(c11.contains("_Static_assert(sizeof(VuroAsync_fetch_and_sum) <= 256"));
    let mut harness = c11;
    harness.push_str(
        r#"
#include <stdio.h>
int main(void) {
    VuroAsync_fetch_and_sum f = vuro_async_init_fetch_and_sum(4, 10u);
    VuroPollResult_fetch_and_sum r0 = vuro_async_poll_fetch_and_sum(&f, 0, false);
    if (r0.tag != VURO_POLL_PENDING || r0.wait_token != 10u) return 11;
    VuroPollResult_fetch_and_sum r1 = vuro_async_poll_fetch_and_sum(&f, 100, true);
    if (r1.tag != VURO_POLL_PENDING || r1.wait_token != 11u) return 12;
    VuroPollResult_fetch_and_sum r2 = vuro_async_poll_fetch_and_sum(&f, 50, true);
    if (r2.tag != VURO_POLL_READY || r2.value != 160) return 13;
    VuroPollResult_fetch_and_sum r3 = vuro_async_poll_fetch_and_sum(&f, 0, false);
    if (r3.tag != VURO_POLL_PANIC_REPOLL) return 14;
    printf("PARITY_OK:%d:%zu\n", r2.value, sizeof(VuroAsync_fetch_and_sum));
    return 0;
}
"#,
    );
    let tmp = std::env::temp_dir().join(format!("vur_z003_c11_{}", std::process::id()));
    let c_path = tmp.with_extension("c");
    let bin_path = tmp.with_extension("bin");
    std::fs::write(&c_path, &harness).unwrap();
    let cc = Command::new("clang")
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-o"])
        .arg(&bin_path)
        .arg(&c_path)
        .output()
        .expect("clang must be available");
    assert!(
        cc.status.success(),
        "clang failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let run = Command::new(&bin_path).output().unwrap();
    let _ = std::fs::remove_file(&c_path);
    let _ = std::fs::remove_file(&bin_path);
    assert!(run.status.success(), "C11 binary exited {:?}", run.status);
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("PARITY_OK:160:"), "stdout={}", stdout);
}

#[test]
fn test_law2_lease_across_await_rejected_and_released_before_await_accepted() {
    // Lean trace mirror check
    assert!(!check_no_lease_across_await_trace(&[
        AsyncOp::AcquireLease,
        AsyncOp::AwaitYield,
        AsyncOp::ReleaseLease,
    ]));
    assert!(check_no_lease_across_await_trace(&[
        AsyncOp::AcquireLease,
        AsyncOp::Compute,
        AsyncOp::ReleaseLease,
        AsyncOp::AwaitYield,
    ]));

    // Negative: `await` inside active `lease(buf)` MUST be rejected with E_LEASE_ACROSS_AWAIT!
    let bad_lease = r#"
module bad::lease_await;
async fn hold_lease(buf: Buffer<u8>, ch: u32) -> u32 effect(async_io) {
    let mut out = 0u32;
    lease(buf) {
        let got: u32 = await ch;
        out = got + buf.len();
    }
    return out;
}
"#;
    let err = compile_source(bad_lease).unwrap_err();
    assert!(
        err.iter().any(|d| d.code == "E_LEASE_ACROSS_AWAIT"),
        "expected E_LEASE_ACROSS_AWAIT, got {:?}",
        err
    );
    assert!(diagnostics_to_json(&err).contains("fix_hint"));

    // Positive: releasing `lease(buf)` BEFORE `await` MUST pass!
    let good_lease = r#"
module ok::lease_released;
async fn safe_lease(buf: Buffer<u8>, ch: u32) -> u32 effect(async_io) {
    let mut snap = 0u32;
    lease(buf) {
        snap = buf.len();
    }
    let got: u32 = await ch;
    return snap + got;
}
"#;
    let hir = compile_source(good_lease).expect("lease released before await must pass");
    let ms = lower_async_module(&hir).expect("lowering must succeed");
    assert_eq!(ms.len(), 1);
    assert!(ms[0].frame.total_bytes <= MAX_ASYNC_FRAME_BYTES);
}

#[test]
fn test_oversized_async_frame_and_non_async_await_and_shader_async_rejected() {
    // Negative 1: > 256B live coroutine frame rejected with E_ASYNC_FRAME_TOO_LARGE
    let mut big = String::from("module bad::big_frame;\nstruct Big64 { a: u64, b: u64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64 }\nasync fn too_big(ch: u32) -> u64 effect(async_io) {\n");
    for i in 0..5 {
        big.push_str(&format!("    let s{i} = Big64 {{ a: 1u64, b: 2u64, c: 3u64, d: 4u64, e: 5u64, f: 6u64, g: 7u64, h: 8u64 }};\n"));
    }
    big.push_str("    let r: u64 = await ch;\n    return r + s0.a + s1.a + s2.a + s3.a + s4.a;\n}\n");
    let err_big = compile_source(&big).unwrap_err();
    assert!(
        err_big.iter().any(|d| d.code == "E_ASYNC_FRAME_TOO_LARGE"),
        "expected E_ASYNC_FRAME_TOO_LARGE, got {:?}",
        err_big
    );

    // Negative 2: `await` inside non-async `fn` rejected with E_AWAIT_OUTSIDE_ASYNC
    let err_sync = compile_source(
        "module bad::sync_await; fn f(ch: u32) -> u32 effect(io) { let x: u32 = await ch; return x; }",
    )
    .unwrap_err();
    assert!(err_sync.iter().any(|d| d.code == "E_AWAIT_OUTSIDE_ASYNC"));

    // Negative 3: `@shader async fn` rejected with E_SHADER_FORBIDDEN_EFFECT
    let err_sh = compile_source(
        "module bad::shader_async; @shader(workgroup = 64) async fn k(ch: u32) -> void effect(pure) { await ch; }",
    )
    .unwrap_err();
    assert!(err_sh.iter().any(|d| d.code == "E_SHADER_FORBIDDEN_EFFECT"));
}
