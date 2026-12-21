// SPDX-License-Identifier: Apache-2.0
//! Live C11 compile/run leak-counter, Perceus reuse, and double-free trap tests for `VUR-Z-004`.

use std::process::Command;

use linear_contract_checker::check_module;
use vuro_v15_unified::{compile_source, EvalConfig, RefEval, Value};

use crate::perceus_drop::{emit_c11_with_perceus, OwnershipState};

#[test]
fn test_perceus_ownership_state_lean_mirror() {
    assert!(OwnershipState::Live.can_use());
    let dropped = OwnershipState::Live.drop_once().expect("first drop succeeds");
    assert_eq!(dropped, OwnershipState::Dropped);
    assert!(!dropped.can_use());
    assert_eq!(dropped.drop_once(), None); // double-drop rejected!
}

#[test]
fn test_perceus_zero_leak_soak_and_reuse_live_c11() {
    let src = r#"
module test::perceus_soak;
struct Vec2 { x: f32, y: f32 }
struct Particle { pos: Vec2, mass: f32 }

fn step_and_drop(n: u32, early: bool) -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec2 { x: 1.0, y: 2.0 }, mass: 3.0 });
    ps.push(Particle { pos: Vec2 { x: 4.0, y: 5.0 }, mass: 6.0 });

    let mut pool = Pool::<i32>::with_capacity(4);
    let h = pool.alloc(10);
    let pv = pool.get(h);
    pool.free(h);

    let mut b1 = Buffer::<u8>::with_capacity(16);
    b1.push(7u8);
    b1.push(3u8);
    let b1_sum = reduce_sum(b1);

    // Perceus reuse opportunity: `b1` is dead before fresh `b2` Buffer::<u8> alloc!
    let mut b2 = Buffer::<u8>::with_capacity(16);
    b2.push(5u8);
    let b2_sum = reduce_sum(b2);

    if early {
        return reduce_sum(ps.pos.x) + f32(pv);
    }

    let mut loop_acc = 0u64;
    for i in 0..n {
        let mut inner = Buffer::<u8>::with_capacity(8);
        inner.push(u8(i % 10u32));
        loop_acc += reduce_sum(inner);
    }

    return reduce_sum(ps.mass) + f32(pv) + f32(b1_sum + b2_sum + loop_acc);
}
"#;
    let hir = compile_source(src).expect("compile failed");
    let report = check_module(&hir);
    assert!(report.is_ok(), "contract errors: {}", report.to_json());

    // Reference result from RefEval
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let expected_normal = match ev
        .call("step_and_drop", vec![Value::U32(4), Value::Bool(false)])
        .unwrap()
        .value
    {
        Value::F32(v) => v,
        other => panic!("unexpected {:?}", other),
    };
    let expected_early = match ev
        .call("step_and_drop", vec![Value::U32(4), Value::Bool(true)])
        .unwrap()
        .value
    {
        Value::F32(v) => v,
        other => panic!("unexpected {:?}", other),
    };

    let art = emit_c11_with_perceus(&hir, Some(&report)).expect("perceus emit failed");
    assert!(art.drop_calls_injected >= 5, "drops={}", art.drop_calls_injected);
    assert!(art.reuse_sites_lowered >= 1, "reuses={}", art.reuse_sites_lowered);

    // Build live native C11 binary and run 20,000-iteration soak verifying 0 live bytes/allocs!
    let mut c_harness = art.source.clone();
    c_harness.push_str(&format!(
        r#"
int main(void) {{
    float r_norm = vf_step_and_drop(4u, false);
    float r_early = vf_step_and_drop(4u, true);
    if (fabsf(r_norm - ({expected_normal:.6}f)) > 1e-4f) return 11;
    if (fabsf(r_early - ({expected_early:.6}f)) > 1e-4f) return 12;
    if (vuro_mem_live_allocs != 0ULL || vuro_mem_live_bytes != 0ULL) return 13;

    /* 20,000-iteration soak over Table + Pool + Buffer + early-return + nested loop buffers */
    for (uint32_t iter = 0u; iter < 20000u; iter++) {{
        volatile float sink = vf_step_and_drop(3u, (iter & 7u) == 0u);
        (void)sink;
    }}
    if (vuro_mem_live_allocs != 0ULL) return 21;
    if (vuro_mem_live_bytes != 0ULL) return 22;
    if (vuro_mem_total_allocs == 0ULL) return 23;
    if (vuro_mem_total_allocs != vuro_mem_total_frees) return 24;
    if (vuro_mem_reuse_hits == 0ULL) return 25;

    printf("PERCEUS_OK:allocs=%llu:frees=%llu:live=%llu:live_bytes=%llu:reuses=%llu\n",
           (unsigned long long)vuro_mem_total_allocs,
           (unsigned long long)vuro_mem_total_frees,
           (unsigned long long)vuro_mem_live_allocs,
           (unsigned long long)vuro_mem_live_bytes,
           (unsigned long long)vuro_mem_reuse_hits);
    return 0;
}}
"#
    ));

    let tmp = std::env::temp_dir().join(format!("vur_z004_soak_{}", std::process::id()));
    let c_path = tmp.with_extension("c");
    let bin_path = tmp.with_extension("bin");
    std::fs::write(&c_path, &c_harness).unwrap();
    let cc = Command::new("clang")
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-lm", "-o"])
        .arg(&bin_path)
        .arg(&c_path)
        .output()
        .expect("clang required");
    assert!(
        cc.status.success(),
        "clang failed: {}\n--- SOURCE ---\n{}",
        String::from_utf8_lossy(&cc.stderr),
        c_harness
    );
    let run = Command::new(&bin_path).output().unwrap();
    let _ = std::fs::remove_file(&c_path);
    let _ = std::fs::remove_file(&bin_path);
    assert!(
        run.status.success(),
        "perceus soak exited {:?}: {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("PERCEUS_OK:") && stdout.contains("live=0:live_bytes=0:"),
        "stdout={}",
        stdout
    );

    // Negative test: synthetic double-free MUST trigger deterministic perceus double-free trap!
    let mut df_c = art.source;
    df_c.push_str(
        r#"
int main(void) {
    void *p = vuro_xmalloc(32u);
    vuro_xfree(p);
    vuro_xfree(p); /* MUST trap! */
    return 0;
}
"#,
    );
    let df_path = tmp.with_extension("df.c");
    let df_bin = tmp.with_extension("df.bin");
    std::fs::write(&df_path, &df_c).unwrap();
    let cc2 = Command::new("clang")
        .args(["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-lm", "-o"])
        .arg(&df_bin)
        .arg(&df_path)
        .output()
        .unwrap();
    assert!(cc2.status.success(), "df clang failed: {}", String::from_utf8_lossy(&cc2.stderr));
    let run2 = Command::new(&df_bin).output().unwrap();
    let _ = std::fs::remove_file(&df_path);
    let _ = std::fs::remove_file(&df_bin);
    assert!(!run2.status.success(), "double-free MUST trap!");
    assert!(
        String::from_utf8_lossy(&run2.stderr).contains("double-free"),
        "stderr={}",
        String::from_utf8_lossy(&run2.stderr)
    );
}
