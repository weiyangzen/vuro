// SPDX-License-Identifier: Apache-2.0
//! Integration & Adversarial Conformance Tests for Hero 2 (`CIO-007`).

use std::fs;
use std::process::Command;

use ring1_net_wasm_hitl::{CapabilityGate, SandboxLimits, WasmtimeSandboxHost, DEFAULT_FUEL_BUDGET};
use vuro_hero2_sandbox_race::class_a::{
    build_js_harness_source, detect_runtimes, TierS1KernelLib, TierS1Tenant,
};
use vuro_hero2_sandbox_race::class_b::run_single_class_b_trial;
use vuro_hero2_sandbox_race::mem_probe::{
    cross_check_macos_footprint_cli, footprint_metric_label, sample_pid_memory,
};
use vuro_hero2_sandbox_race::redteam::run_live_redteam_suite;
use vuro_hero2_sandbox_race::stats::{abba_baab_schedule, paired_compare, summarize};
use vuro_hero2_sandbox_race::workload::{
    build_json_bomb, compute_ref_eval_oracle, fold_tenant_digests, tenant_payload,
    CompiledHero2Artifacts,
};
use vuro_hero2_sandbox_race::{JSON_BOMB_DEPTH, MAX_TENANT_MEMORY_BYTES};
use vuro_os_sandbox::{compile_sbpl_profile, SandboxPolicy};

#[test]
fn test_bit_exact_100_tenant_parity_across_ref_eval_s1_s2_class_b_node_bun() {
    let tenants = 100usize;
    let oracle = compute_ref_eval_oracle(tenants).expect("RefEval oracle");
    assert_eq!(oracle.digests.len(), tenants);
    assert_eq!(oracle.bomb_10k_result, 0);

    let artifacts = CompiledHero2Artifacts::build_all().expect("build Hero 2 artifacts");

    // 1. Tier S1 (`VirtualCage` + `vuroc` AOT C11 dylib)
    let s1_lib = TierS1KernelLib::load(&artifacts.tier_s1_dylib_path).expect("load S1 dylib");
    let mut s1_digests = Vec::with_capacity(tenants);
    for tid in 0..tenants {
        let mut t = TierS1Tenant::spawn(tid, &tenant_payload(tid)).expect("spawn S1 tenant");
        assert!(t.cage.meta_is_out_of_band(), "VirtualCage metadata must be out-of-band");
        assert!(!t.cage.is_executable(), "VirtualCage pages must be non-executable");
        let d = t.execute(&s1_lib).expect("exec S1 tenant");
        assert_eq!(d, oracle.digests[tid], "Tier S1 mismatch on tenant {tid}");
        s1_digests.push(d);
    }
    assert_eq!(format!("{:016x}", fold_tenant_digests(&s1_digests)), oracle.aggregate_hash_hex);

    // 2. Tier S2 (`wasmtime` AOT no-JIT `.cwasm` from verified `VRB2`)
    let host = WasmtimeSandboxHost::new().expect("wasmtime host");
    let gate = CapabilityGate::strict_pure();
    let limits = SandboxLimits::default()
        .with_fuel(DEFAULT_FUEL_BUDGET)
        .with_max_memory_bytes(MAX_TENANT_MEMORY_BYTES);
    let mut s2_digests = Vec::with_capacity(tenants);
    for tid in 0..tenants {
        let mut inst = host
            .instantiate_aot(&artifacts.tier_s2_aot, &gate, limits)
            .expect("instantiate S2 AOT");
        let rec = inst
            .call_u32_with_buffer("tenant_kernel", &tenant_payload(tid))
            .expect("call S2 tenant");
        assert!(rec.aot_no_jit);
        assert_eq!(rec.value, oracle.digests[tid], "Tier S2 mismatch on tenant {tid}");
        s2_digests.push(rec.value);
    }
    assert_eq!(format!("{:016x}", fold_tenant_digests(&s2_digests)), oracle.aggregate_hash_hex);

    // 3. Class B (OS Seatbelt workers — 8 simultaneous workers quick parity check)
    let small_oracle = compute_ref_eval_oracle(8).expect("small oracle");
    let sbpl = compile_sbpl_profile(&SandboxPolicy::strict_compute(), &artifacts.class_b_worker_bin)
        .expect("compile SBPL");
    let b_row = run_single_class_b_trial(1, 8, &artifacts, &small_oracle, &sbpl)
        .expect("Class B parity trial");
    assert_eq!(b_row.workers_verified, 8);
    assert_eq!(b_row.aggregate_hash_hex, small_oracle.aggregate_hash_hex);
    assert!(b_row.total_footprint_kib > 0 && b_row.total_rss_kib > 0 && b_row.total_vsz_kib > 0);

    // 4. Node.js and Bun bit-exact parity via the shared JS harness
    let runtimes = detect_runtimes();
    let js_path = artifacts.work_dir.join("parity_harness.cjs");
    fs::write(&js_path, build_js_harness_source()).expect("write JS harness");
    for (bin, present) in [
        ("node", runtimes.node_version.is_some()),
        ("bun", runtimes.bun_version.is_some()),
    ] {
        if !present {
            continue;
        }
        let mut child = Command::new(bin)
            .arg(&js_path)
            .args(["vm", &tenants.to_string()])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn JS runtime");
        use std::io::{BufRead, BufReader, Write};
        let mut sin = child.stdin.take().unwrap();
        let mut rdr = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        rdr.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "BASELINE_READY");
        writeln!(sin, "GO").unwrap();
        sin.flush().unwrap();
        line.clear();
        rdr.read_line(&mut line).unwrap();
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts[0], "TENANTS_READY");
        assert_eq!(parts[2].parse::<usize>().unwrap(), tenants);
        assert_eq!(parts[3], oracle.aggregate_hash_hex, "{bin} oracle mismatch");
        writeln!(sin, "DONE").unwrap();
        sin.flush().unwrap();
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn test_os_memory_probe_phys_footprint_rss_vsz_and_macos_cli_crosscheck() {
    let pid = std::process::id();
    let sample = sample_pid_memory(pid).expect("sample self memory");
    assert!(sample.footprint_kib > 0, "footprint must be > 0 KiB");
    assert!(sample.rss_kib > 0, "RSS must be > 0 KiB");
    assert!(sample.vsz_kib > 0, "VSZ must be > 0 KiB");
    assert_eq!(sample.footprint_metric_label, footprint_metric_label());

    #[cfg(target_os = "macos")]
    {
        assert!(sample.footprint_metric_label.contains("macos_phys_footprint"));
        if let Some(cli_kib) = cross_check_macos_footprint_cli(pid) {
            assert!(cli_kib > 0);
            // Both measure the same live process; allow generous tolerance for transient allocations
            // during `/usr/bin/footprint` subprocess spawn.
            let ratio = cli_kib as f64 / sample.footprint_kib as f64;
            assert!(
                (0.25..=4.0).contains(&ratio),
                "proc_pid_rusage ({} KiB) diverged wildly from /usr/bin/footprint ({} KiB)",
                sample.footprint_kib,
                cli_kib
            );
        }
    }
}

#[test]
fn test_abba_baab_schedule_symmetry_and_paired_ci_negative_control() {
    let sched = abba_baab_schedule(16, 6);
    assert_eq!(sched.len(), 16);
    let fwd_count = sched.iter().filter(|(l, _)| l.ends_with("FWD")).count();
    let rev_count = sched.iter().filter(|(l, _)| l.ends_with("REV")).count();
    assert_eq!(fwd_count, 8);
    assert_eq!(rev_count, 8);
    assert_eq!(sched[0].0, "ABBA:FWD");
    assert_eq!(sched[1].0, "ABBA:REV");
    assert_eq!(sched[2].0, "ABBA:REV");
    assert_eq!(sched[3].0, "ABBA:FWD");
    assert_eq!(sched[4].0, "BAAB:REV");
    assert_eq!(sched[5].0, "BAAB:FWD");
    assert_eq!(sched[6].0, "BAAB:FWD");
    assert_eq!(sched[7].0, "BAAB:REV");

    // Positive separation: CI excludes 0.
    let base = vec![100.0, 102.0, 99.0, 101.0, 98.0, 103.0, 100.5, 99.5];
    let cand = vec![10.0, 11.0, 9.5, 10.2, 10.1, 10.8, 9.9, 10.4];
    let pos = paired_compare("base", "cand", "ms", &base, &cand);
    assert!(pos.ci95_excludes_zero);
    assert!(pos.ratio_baseline_over_candidate > 9.0);

    // Negative control: noise centered at 0 MUST NOT claim exclusion of 0!
    let a = vec![10.0, 11.0, 9.0, 10.5, 9.5, 10.2, 9.8, 10.0];
    let b = vec![10.2, 10.8, 9.3, 10.1, 9.9, 10.0, 10.1, 9.7];
    let neg = paired_compare("a", "b", "ms", &a, &b);
    assert!(!neg.ci95_excludes_zero, "noise around 0 must include 0 in 95% CI");

    let s = summarize(&base);
    assert_eq!(s.n, 8);
    assert!(s.p95 >= s.median && s.ci95_low < s.mean && s.mean < s.ci95_high);
}

#[test]
fn test_live_16_vector_redteam_suite_zero_escapes() {
    let bomb = build_json_bomb(JSON_BOMB_DEPTH);
    assert_eq!(bomb.len(), 60_001);
    let artifacts = CompiledHero2Artifacts::build_all().expect("build artifacts");
    let oracle = compute_ref_eval_oracle(100).expect("oracle");
    let report = run_live_redteam_suite(&artifacts, &oracle).expect("redteam suite");

    assert_eq!(report.total_attacks, 16);
    assert_eq!(report.escapes, 0, "red-team escapes detected: {:#?}", report.vectors);
    assert_eq!(report.blocked, 16);
    assert!(report.all_blocked);
}

#[test]
fn test_negative_malformed_json_and_tampered_artifacts_rejected() {
    let artifacts = CompiledHero2Artifacts::build_all().expect("build artifacts");
    let s1_lib = TierS1KernelLib::load(&artifacts.tier_s1_dylib_path).expect("load S1");
    let host = WasmtimeSandboxHost::new().expect("wasmtime host");
    let gate = CapabilityGate::strict_pure();
    let limits = SandboxLimits::default()
        .with_fuel(DEFAULT_FUEL_BUDGET)
        .with_max_memory_bytes(MAX_TENANT_MEMORY_BYTES);
    let mut inst = host
        .instantiate_aot(&artifacts.tier_s2_aot, &gate, limits)
        .expect("instantiate S2");

    let bad_inputs: Vec<Vec<u8>> = vec![
        b"".to_vec(),
        b"{\"unclosed\":[1,2".to_vec(),
        b"{\"a\":\"unterminated".to_vec(),
        b"{}}".to_vec(),
        build_json_bomb(65),
        build_json_bomb(JSON_BOMB_DEPTH),
    ];
    for (idx, bad) in bad_inputs.iter().enumerate() {
        assert_eq!(s1_lib.invoke(bad), 0, "Tier S1 failed to reject malformed input #{idx}");
        inst.reset_heap_and_refuel(DEFAULT_FUEL_BUDGET).expect("refuel");
        let rec = inst
            .call_u32_with_buffer("tenant_kernel", bad)
            .expect("wasmtime call malformed");
        assert_eq!(rec.value, 0, "Tier S2 failed to reject malformed input #{idx}");
    }

    // 1-byte tampered VRB2 MUST fail before precompile.
    let mut bad_vrb2 = artifacts.tier_s2_vrb2_bytes.clone();
    *bad_vrb2.last_mut().unwrap() ^= 0x01;
    assert!(host.precompile_vrb2(&bad_vrb2, &gate).is_err());

    // 1-byte tampered AOT .cwasm MUST fail SHA-256 check before unsafe deserialize.
    let mut bad_aot = artifacts.tier_s2_aot.clone();
    bad_aot.cwasm_bytes[0] ^= 0xFF;
    assert!(host.instantiate_aot(&bad_aot, &gate, limits).is_err());
}

#[test]
fn test_class_a_and_class_b_disclosures_strictly_separated() {
    use vuro_hero2_sandbox_race::class_a::{ClassAParticipantKind, CLASS_A_ISOLATION_DISCLOSURE};
    use vuro_hero2_sandbox_race::class_b::CLASS_B_ISOLATION_DISCLOSURE;

    assert!(CLASS_A_ISOLATION_DISCLOSURE.contains("single OS process") || CLASS_A_ISOLATION_DISCLOSURE.contains("one OS process"));
    assert!(CLASS_A_ISOLATION_DISCLOSURE.contains("Class B"));
    assert!(CLASS_B_ISOLATION_DISCLOSURE.contains("MMU"));
    assert!(CLASS_B_ISOLATION_DISCLOSURE.contains("Seatbelt"));

    let s1 = ClassAParticipantKind::TierS1VirtualCage.threat_model();
    let s2 = ClassAParticipantKind::TierS2WasmtimeAot.threat_model();
    let nvm = ClassAParticipantKind::NodeV8VmContexts.threat_model();
    assert!(s1.contains("trusted vuroc") && s1.contains("VirtualCage"));
    assert!(s2.contains("third-party") && s2.contains("wasmtime") && s2.contains("no-JIT"));
    assert!(nvm.contains("NOT a security boundary"));
}
