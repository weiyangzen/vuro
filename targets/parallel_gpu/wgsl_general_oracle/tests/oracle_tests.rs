// SPDX-License-Identifier: Apache-2.0
//! Integration & adversarial tests for the Ring-1 Headless WebGPU Differential Oracle (`GPU-005`).

use wgsl_general_oracle::diff_oracle::{
    build_oracle_suite, f32_ulp_diff, run_oracle_suite, WorkloadCategory,
};
use wgsl_general_oracle::fair_bench::{
    build_abba_baab_schedule, run_fair_bench_suite, summarize_samples, BenchArm,
};
use wgsl_general_oracle::wgpu_runner::GpuContext;
use wgsl_general_oracle::{run_negative_probes, DEFAULT_ORACLE_SEED};

#[test]
fn test_real_metal_gpu_adapter_and_limits() {
    let ctx = GpuContext::new_headless().expect("hardware GPU context");
    assert!(
        !ctx.info.name.is_empty(),
        "adapter name must be non-empty"
    );
    assert_ne!(
        ctx.info.device_type, "Cpu",
        "must execute on real hardware GPU, not software CPU fallback"
    );
    assert!(
        ctx.info.max_storage_buffer_binding_size >= 4 * 1024 * 1024,
        "storage buffer limit must support >= 4 MiB"
    );
    assert!(ctx.info.max_compute_workgroup_size_x >= 256);
    println!(
        "[TEST] Verified live GPU adapter: {} ({}, {})",
        ctx.info.name, ctx.info.backend, ctx.info.device_type
    );
}

#[test]
fn test_differential_oracle_33_workloads_metal_gpu_equals_ref_eval() {
    let ctx = GpuContext::new_headless().expect("hardware GPU context");
    let suite = build_oracle_suite(DEFAULT_ORACLE_SEED);
    assert!(
        suite.len() >= 33,
        "expected >= 33 randomized/diverse workloads, got {}",
        suite.len()
    );

    // Confirm all 7 required Auto-SoA particle counts are present.
    let particle_lens: Vec<u32> = suite
        .iter()
        .filter(|w| w.category == WorkloadCategory::AutoSoaParticles)
        .map(|w| w.len)
        .collect();
    assert_eq!(particle_lens, vec![1, 63, 64, 65, 257, 4096, 65536]);

    let summary = run_oracle_suite(&ctx, DEFAULT_ORACLE_SEED);
    for r in &summary.results {
        assert!(
            r.passed,
            "workload `{}` failed on {}: {:?}",
            r.name, ctx.info.name, r.error
        );
        assert_eq!(r.mismatches, 0, "workload `{}` had mismatches", r.name);
        assert!(
            r.elements_checked > 0,
            "workload `{}` checked 0 elements",
            r.name
        );
    }
    assert_eq!(summary.passed_workloads, summary.total_workloads);
    assert_eq!(summary.failed_workloads, 0);
    assert_eq!(summary.total_mismatches, 0);
    assert!(summary.category_counts.len() == 6);
    println!(
        "[TEST] Passed {}/{} live GPU==RefEval workloads ({} elements, max_f32_abs={:.3e}, max_f32_rel={:.3e}, max_ulp={})",
        summary.passed_workloads,
        summary.total_workloads,
        summary.total_elements_verified,
        summary.max_f32_abs_diff,
        summary.max_f32_rel_diff,
        summary.max_f32_ulp_diff
    );
}

#[test]
fn test_adversarial_negative_probes_and_ulp_math() {
    assert_eq!(f32_ulp_diff(0.0, -0.0), 0);
    assert_eq!(f32_ulp_diff(1.0, f32::from_bits(1.0_f32.to_bits() + 1)), 1);
    assert_eq!(f32_ulp_diff(f32::from_bits(1), -f32::from_bits(1)), 2);
    assert_eq!(f32_ulp_diff(f32::NAN, 1.0), u32::MAX);

    let ctx = GpuContext::new_headless().expect("hardware GPU context");
    let probes = run_negative_probes(&ctx).expect("negative probes must succeed");
    assert!(probes.tamper_detected);
    assert!(probes.invalid_wgsl_rejected);
    assert!(probes.f64_shader_rejected);
    assert!(probes.io_shader_rejected);
}

#[test]
fn test_fair_abba_baab_schedule_stats_and_live_metal_parity() {
    // Verify ABBA / BAAB schedule balance and rejection of under-sampled runs.
    assert!(build_abba_baab_schedule(10).is_err());
    assert!(build_abba_baab_schedule(15).is_err());
    let sched = build_abba_baab_schedule(16).expect("valid 16-iter schedule");
    assert_eq!(sched.len(), 32);
    assert_eq!(&sched[0..4], &[BenchArm::Vuro, BenchArm::Hand, BenchArm::Hand, BenchArm::Vuro]);
    assert_eq!(&sched[4..8], &[BenchArm::Hand, BenchArm::Vuro, BenchArm::Vuro, BenchArm::Hand]);
    let v_cnt = sched.iter().filter(|&&a| a == BenchArm::Vuro).count();
    let h_cnt = sched.iter().filter(|&&a| a == BenchArm::Hand).count();
    assert_eq!(v_cnt, 16);
    assert_eq!(h_cnt, 16);

    let stats = summarize_samples(&[1.0, 2.0, 3.0, 4.0], 4_000_000);
    assert!((stats.median_ms - 2.5).abs() < 1e-9);
    assert!((stats.mean_ms - 2.5).abs() < 1e-9);
    assert!(stats.ci95_half_ms > 0.0);

    // Live hardware GPU smoke test of fair WGSL-vs-WGSL benchmark (65,536 elements, 16 iters).
    let ctx = GpuContext::new_headless().expect("hardware GPU context");
    let rep = run_fair_bench_suite(&ctx, 65_536, 16).expect("live fair bench");
    assert_eq!(rep.cases.len(), 3);
    for c in &rep.cases {
        assert!(c.parity_passed, "case `{}` parity failed", c.name);
        assert!(c.dispatch_wall.vuro_wgsl.median_ms > 0.0);
        assert!(c.dispatch_wall.hand_wgsl.median_ms > 0.0);
        assert!(c.e2e_h2d_dispatch_d2h.vuro_wgsl.median_ms > 0.0);
        assert!(c.e2e_h2d_dispatch_d2h.hand_wgsl.median_ms > 0.0);
        assert!(c.dispatch_wall.ratio_vuro_over_hand.is_finite());
        assert!(c.e2e_h2d_dispatch_d2h.ratio_vuro_over_hand.is_finite());
    }
}
