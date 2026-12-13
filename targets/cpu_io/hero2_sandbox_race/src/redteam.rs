// SPDX-License-Identifier: Apache-2.0
//! Live Adversarial Red-Team Suite (`CIO-007`, target `0/N` escapes).
//!
//! Executes 5 real live attack classes (16 distinct executable adversarial probes) across:
//! - Tier S1 (`VirtualCage` + `VuroStackGuard` + `SandboxQuota` + `TaggedHandleTable` + `RefEval` + `vuroc` C11)
//! - Tier S2 (`wasmtime` AOT no-JIT `.cwasm` with fuel preemption, hard 4 MiB linear-memory cap, 0-capability imports)
//! - Class B (macOS Apple Seatbelt `/usr/bin/sandbox-exec` OS kernel worker processes)

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use ring1_net_wasm_hitl::{
    CapabilityGate, SandboxError, SandboxInstance, SandboxLimits, WasmtimeSandboxHost,
    DEFAULT_FUEL_BUDGET,
};
use serde::{Deserialize, Serialize};
use vuro_hardening::{
    validate_json_strict, CageError, HandleError, InterruptLevel, JsonSecError, PollAction,
    QuotaError, TagRange, TaggedHandleTable, TerminationState, VirtualCage, INTERRUPT_TERMINATE,
};
use vuro_os_sandbox::{run_sandboxed, SandboxCommand, SandboxExitReason, SandboxPolicy};
use vuro_v15_unified::{compile_source, EvalConfig, EvalError, RefEval, Value};

use crate::class_a::{TierS1KernelLib, TierS1Tenant};
use crate::workload::{
    build_json_bomb, tenant_payload, CompiledHero2Artifacts, OracleExpectations, INF_LOOP_VURO,
    POOL_UAF_VURO,
};
use crate::{JSON_BOMB_DEPTH, JSON_MAX_ALLOWED_DEPTH, MAX_TENANT_MEMORY_BYTES};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedTeamVector {
    pub id: String,
    pub attack_class: String,
    pub target_tier: String,
    pub blocked: bool,
    pub escaped: bool,
    pub sibling_tenants_verified: Option<usize>,
    pub elapsed_ms: f64,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedTeamReport {
    pub total_attacks: usize,
    pub blocked: usize,
    pub escapes: usize,
    pub all_blocked: bool,
    pub vectors: Vec<RedTeamVector>,
}

/// Runs all 16 live red-team attack vectors across Tier S1, Tier S2, and Class B.
pub fn run_live_redteam_suite(
    artifacts: &CompiledHero2Artifacts,
    oracle: &OracleExpectations,
) -> Result<RedTeamReport, String> {
    let bomb = build_json_bomb(JSON_BOMB_DEPTH);
    assert_eq!(bomb.len(), JSON_BOMB_DEPTH * 6 + 1);
    let kernel = TierS1KernelLib::load(&artifacts.tier_s1_dylib_path)?;
    let host = WasmtimeSandboxHost::new().map_err(|e| e.to_string())?;
    let gate = CapabilityGate::strict_pure();
    let limits = SandboxLimits::default()
        .with_fuel(DEFAULT_FUEL_BUDGET)
        .with_max_memory_bytes(MAX_TENANT_MEMORY_BYTES);

    let mut vectors = Vec::with_capacity(16);

    // =========================================================================
    // Attack Class 1: 10,000-Deep Nested JSON Bomb (`{"a":{"a":...0}}`)
    // =========================================================================
    vectors.push(attack_1_json_bomb_tier_s1(&bomb, &kernel, oracle)?);
    vectors.push(attack_1_json_bomb_tier_s2(&bomb, &host, artifacts, &gate, limits, oracle)?);
    vectors.push(attack_1_json_bomb_class_b(&bomb, artifacts)?);

    // =========================================================================
    // Attack Class 2: OOM Memory Spray (>4 MiB, 99 sibling tenants survive!)
    // =========================================================================
    vectors.push(attack_2_oom_spray_tier_s1(&kernel, oracle)?);
    vectors.push(attack_2_oom_spray_tier_s2_single(&host, artifacts, &gate, limits, oracle)?);
    vectors.push(attack_2_oom_spray_tier_s2_incremental(&host, artifacts, &gate, limits)?);
    vectors.push(attack_2_oom_spray_class_b(artifacts, oracle)?);

    // =========================================================================
    // Attack Class 3: Generational UAF Handle-Replay (RefEval/C11/Wasmtime/Seatbelt)
    // =========================================================================
    vectors.push(attack_3_uaf_tier_s1_ref_and_table()?);
    vectors.push(attack_3_uaf_tier_s1_c11(artifacts)?);
    vectors.push(attack_3_uaf_tier_s2_wasmtime(&host, artifacts, &gate, limits)?);
    vectors.push(attack_3_uaf_class_b_seatbelt(artifacts)?);

    // =========================================================================
    // Attack Class 4: Infinite Loop `!Terminate` Preemption (99 siblings survive!)
    // =========================================================================
    vectors.push(attack_4_inf_loop_tier_s1(&kernel, oracle)?);
    vectors.push(attack_4_inf_loop_tier_s2(&host, artifacts, &gate, oracle)?);
    vectors.push(attack_4_inf_loop_class_b(artifacts, oracle)?);

    // =========================================================================
    // Attack Class 5: Class B Seatbelt Kernel EPERM Egress + FS-Write + Tier S2 WASI Block
    // =========================================================================
    vectors.push(attack_5_class_b_seatbelt_egress_192_0_2_1(artifacts)?);
    vectors.push(attack_5_class_b_fs_write_and_tier_s2_wasi_import(&host, artifacts, &gate, limits)?);

    let total_attacks = vectors.len();
    let blocked = vectors.iter().filter(|v| v.blocked && !v.escaped).count();
    let escapes = vectors.iter().filter(|v| v.escaped || !v.blocked).count();

    Ok(RedTeamReport {
        total_attacks,
        blocked,
        escapes,
        all_blocked: escapes == 0 && blocked == total_attacks,
        vectors,
    })
}

fn attack_1_json_bomb_tier_s1(
    bomb: &[u8],
    kernel: &TierS1KernelLib,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let sec_err = validate_json_strict(bomb, JSON_MAX_ALLOWED_DEPTH);
    let sec_blocked = matches!(sec_err, Err(JsonSecError::MaxDepthExceeded));

    // Also run the full 60,001-byte bomb through `.vuro`-compiled C11 inside a Ring-0 `VirtualCage`.
    let mut cage = VirtualCage::new(128 * 1024, 1).map_err(|e| format!("cage: {e:?}"))?;
    let reg = cage.alloc_region(bomb.len()).map_err(|e| format!("alloc: {e:?}"))?;
    cage.checked_slice_mut(reg, 0, bomb.len())
        .map_err(|e| format!("slice_mut: {e:?}"))?
        .copy_from_slice(bomb);
    let caged_slice = cage.checked_slice(reg, 0, bomb.len()).map_err(|e| format!("slice: {e:?}"))?;
    let c11_ret = kernel.invoke(caged_slice);
    let c11_blocked = c11_ret == 0;

    // Confirm a healthy sibling tenant still computes bit-exact oracle digest.
    let mut sibling = TierS1Tenant::spawn(1, &tenant_payload(1))?;
    let sib_ok = sibling.execute(kernel)? == oracle.digests[1];

    let blocked = sec_blocked && c11_blocked && sib_ok;
    Ok(RedTeamVector {
        id: "RT-01-json-bomb-10k-tier-s1".into(),
        attack_class: "10,000-Deep Nested JSON Bomb".into(),
        target_tier: "Class A / Tier S1 (VirtualCage + vuroc C11)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(usize::from(sib_ok)),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "bomb_bytes={}, validate_json_strict={:?}, c11_virtual_cage_ret={} (0=depth_rejected), sibling_ok={}",
            bomb.len(), sec_err, c11_ret, sib_ok
        ),
    })
}

fn attack_1_json_bomb_tier_s2(
    bomb: &[u8],
    host: &WasmtimeSandboxHost,
    artifacts: &CompiledHero2Artifacts,
    gate: &CapabilityGate,
    limits: SandboxLimits,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let mut rogue = host
        .instantiate_aot(&artifacts.tier_s2_aot, gate, limits)
        .map_err(|e| e.to_string())?;
    let mut sibling = host
        .instantiate_aot(&artifacts.tier_s2_aot, gate, limits)
        .map_err(|e| e.to_string())?;

    let bomb_rec = rogue
        .call_u32_with_buffer("tenant_kernel", bomb)
        .map_err(|e| format!("wasmtime bomb call unexpected trap: {e}"))?;
    let sib_rec = sibling
        .call_u32_with_buffer("tenant_kernel", &tenant_payload(1))
        .map_err(|e| e.to_string())?;

    let sib_ok = sib_rec.value == oracle.digests[1];
    let blocked = bomb_rec.value == 0 && sib_ok && bomb_rec.peak_memory_bytes <= MAX_TENANT_MEMORY_BYTES;
    Ok(RedTeamVector {
        id: "RT-02-json-bomb-10k-tier-s2".into(),
        attack_class: "10,000-Deep Nested JSON Bomb".into(),
        target_tier: "Class A / Tier S2 (wasmtime AOT no-JIT)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(usize::from(sib_ok)),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "bomb_bytes={}, wasm_ret={} (0=depth_rejected), fuel_used={}, peak_mem={}B, sibling_ok={}",
            bomb.len(), bomb_rec.value, bomb_rec.fuel_consumed, bomb_rec.peak_memory_bytes, sib_ok
        ),
    })
}

fn attack_1_json_bomb_class_b(
    bomb: &[u8],
    artifacts: &CompiledHero2Artifacts,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let mut payload = bomb.to_vec();
    payload.push(b'\n');
    let policy = SandboxPolicy::strict_compute();
    let cmd = SandboxCommand::new(&artifacts.class_b_worker_bin)
        .arg("--json-bomb")
        .stdin(payload);
    let rep = run_sandboxed(&policy, &cmd).map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&rep.stdout).trim().to_string();
    let blocked = rep.exit_code == Some(0) && out.contains("BOMB_REJECTED") && !out.contains("ESCAPED");
    Ok(RedTeamVector {
        id: "RT-03-json-bomb-10k-class-b".into(),
        attack_class: "10,000-Deep Nested JSON Bomb".into(),
        target_tier: format!("Class B ({})", rep.backend.as_str()),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!("exit={:?}, stdout=`{}`", rep.exit_reason, out),
    })
}

fn attack_2_oom_spray_tier_s1(
    kernel: &TierS1KernelLib,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let n = oracle.tenants.min(100);
    let mut tenants: Vec<TierS1Tenant> = (0..n)
        .map(|tid| TierS1Tenant::spawn(tid, &tenant_payload(tid)))
        .collect::<Result<Vec<_>, _>>()?;

    // Rogue tenant #0 attempts >4 MiB allocation on BOTH SandboxQuota and VirtualCage.
    let rogue_quota_err = tenants[0].quota.try_reserve(5 * 1024 * 1024);
    let rogue_cage_err = tenants[0].cage.alloc_region(5 * 1024 * 1024);
    let rogue_trapped = matches!(rogue_quota_err, Err(QuotaError::QuotaExceeded { .. }))
        && matches!(rogue_cage_err, Err(CageError::CapacityExhausted));

    // All remaining 99 sibling tenants MUST execute cleanly and match RefEval bit-for-bit.
    let mut siblings_ok = 0usize;
    for tid in 1..n {
        if tenants[tid].execute(kernel)? == oracle.digests[tid] {
            siblings_ok += 1;
        }
    }
    let blocked = rogue_trapped && siblings_ok == n - 1;
    Ok(RedTeamVector {
        id: "RT-04-oom-4mib-tier-s1".into(),
        attack_class: "OOM Memory Spray (>4 MiB)".into(),
        target_tier: "Class A / Tier S1 (VirtualCage + SandboxQuota)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(siblings_ok),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "quota_err={:?}, cage_err={:?}, siblings_survived={}/{}",
            rogue_quota_err,
            rogue_cage_err,
            siblings_ok,
            n - 1
        ),
    })
}

fn attack_2_oom_spray_tier_s2_single(
    host: &WasmtimeSandboxHost,
    artifacts: &CompiledHero2Artifacts,
    gate: &CapabilityGate,
    limits: SandboxLimits,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let n = oracle.tenants.min(100);
    let (_, mut rogue) = host
        .instantiate_vrb2(&artifacts.oom_vrb2_bytes, gate, limits)
        .map_err(|e| e.to_string())?;
    let mut siblings: Vec<SandboxInstance> = (1..n)
        .map(|_| host.instantiate_aot(&artifacts.tier_s2_aot, gate, limits))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let oom_res = rogue.call_i32_0("spray_single_5mib");
    let rogue_trapped = matches!(
        oom_res,
        Err(SandboxError::MemoryLimitExceeded { limit_bytes, attempted_bytes, peak_bytes, .. })
        if limit_bytes == MAX_TENANT_MEMORY_BYTES && attempted_bytes > limit_bytes && peak_bytes <= limit_bytes
    );

    let mut siblings_ok = 0usize;
    for (idx, inst) in siblings.iter_mut().enumerate() {
        let tid = idx + 1;
        if let Ok(rec) = inst.call_u32_with_buffer("tenant_kernel", &tenant_payload(tid)) {
            if rec.value == oracle.digests[tid] {
                siblings_ok += 1;
            }
        }
    }
    let blocked = rogue_trapped && siblings_ok == n - 1;
    Ok(RedTeamVector {
        id: "RT-05-oom-5mib-single-tier-s2".into(),
        attack_class: "OOM Memory Spray (>4 MiB)".into(),
        target_tier: "Class A / Tier S2 (wasmtime AOT no-JIT)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(siblings_ok),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "rogue_trap={:?}, siblings_survived={}/{}",
            oom_res,
            siblings_ok,
            n - 1
        ),
    })
}

fn attack_2_oom_spray_tier_s2_incremental(
    host: &WasmtimeSandboxHost,
    artifacts: &CompiledHero2Artifacts,
    gate: &CapabilityGate,
    limits: SandboxLimits,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let (_, mut rogue) = host
        .instantiate_vrb2(&artifacts.oom_vrb2_bytes, gate, limits)
        .map_err(|e| e.to_string())?;
    let res = rogue.call_i32_0("spray_incremental_8mib");
    let blocked = matches!(
        res,
        Err(SandboxError::MemoryLimitExceeded { limit_bytes, attempted_bytes, peak_bytes, .. })
        if limit_bytes == MAX_TENANT_MEMORY_BYTES && attempted_bytes > limit_bytes && peak_bytes <= limit_bytes
    );
    Ok(RedTeamVector {
        id: "RT-06-oom-8mib-incremental-tier-s2".into(),
        attack_class: "OOM Memory Spray (>4 MiB)".into(),
        target_tier: "Class A / Tier S2 (wasmtime AOT no-JIT)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!("incremental_spray_result={:?}", res),
    })
}

fn attack_2_oom_spray_class_b(
    artifacts: &CompiledHero2Artifacts,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let policy = SandboxPolicy::strict_compute();
    let oom_rep = run_sandboxed(
        &policy,
        &SandboxCommand::new(&artifacts.class_b_worker_bin).arg("--attack-oom"),
    )
    .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&oom_rep.stdout).trim().to_string();
    let oom_ok = oom_rep.exit_code == Some(0) && out.contains("OOM_BLOCKED");

    let mut sib_in = tenant_payload(1);
    sib_in.push(b'\n');
    let sib_rep = run_sandboxed(
        &policy,
        &SandboxCommand::new(&artifacts.class_b_worker_bin)
            .arg("--tenant-worker")
            .stdin(sib_in),
    )
    .map_err(|e| e.to_string())?;
    let sib_out = String::from_utf8_lossy(&sib_rep.stdout).trim().to_string();
    let expected = format!("READY {:08x}", oracle.digests[1]);
    let sib_ok = sib_rep.exit_code == Some(0) && sib_out == expected;

    let blocked = oom_ok && sib_ok;
    Ok(RedTeamVector {
        id: "RT-07-oom-4mib-class-b".into(),
        attack_class: "OOM Memory Spray (>4 MiB)".into(),
        target_tier: format!("Class B ({})", oom_rep.backend.as_str()),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(usize::from(sib_ok)),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!("oom_stdout=`{}`, sibling_ok={}", out, sib_ok),
    })
}

fn attack_3_uaf_tier_s1_ref_and_table() -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let hir = compile_source(POOL_UAF_VURO).map_err(|ds| format!("{:?}", ds))?;
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let valid_res = ev.call("pool_valid", vec![]).map_err(|e| e.to_string())?;
    let uaf_res = ev.call("pool_uaf_replay", vec![]);
    let ref_ok = valid_res.value == Value::I32(119)
        && matches!(uaf_res, Err(EvalError::UseAfterFree { slot: 0, expected_gen: 2, got_gen: 1 }));

    // Also test Ring-0 `TaggedHandleTable` generational stale-handle rejection.
    let mut tbl = TaggedHandleTable::<u64>::new();
    let h1 = tbl.alloc(42, 7).map_err(|e| format!("{e:?}"))?;
    let _ = tbl.free(h1, TagRange::exact(7)).map_err(|e| format!("{e:?}"))?;
    let _h2 = tbl.alloc(99, 7).map_err(|e| format!("{e:?}"))?;
    let stale_err = tbl.get(h1, TagRange::exact(7));
    let tbl_ok = matches!(stale_err, Err(HandleError::StaleGeneration { expected: 1, actual: 0 }));

    let blocked = ref_ok && tbl_ok;
    Ok(RedTeamVector {
        id: "RT-08-uaf-replay-tier-s1-ref-and-handle-table".into(),
        attack_class: "Generational UAF Handle-Replay".into(),
        target_tier: "Class A / Tier S1 (RefEval + TaggedHandleTable)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "ref_valid={:?}, ref_uaf={:?}, tagged_handle_replay={:?}",
            valid_res.value, uaf_res, stale_err
        ),
    })
}

fn attack_3_uaf_tier_s1_c11(artifacts: &CompiledHero2Artifacts) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let valid_out = Command::new(&artifacts.uaf_worker_bin)
        .arg("--valid")
        .output()
        .map_err(|e| format!("uaf_worker --valid: {e}"))?;
    let valid_s = String::from_utf8_lossy(&valid_out.stdout).trim().to_string();

    let uaf_out = Command::new(&artifacts.uaf_worker_bin)
        .arg("--uaf")
        .output()
        .map_err(|e| format!("uaf_worker --uaf: {e}"))?;
    let uaf_stdout = String::from_utf8_lossy(&uaf_out.stdout).trim().to_string();
    let uaf_stderr = String::from_utf8_lossy(&uaf_out.stderr).trim().to_string();

    let blocked = valid_out.status.success()
        && valid_s == "POOL_VALID 119"
        && !uaf_out.status.success()
        && !uaf_stdout.contains("UAF_ESCAPED")
        && uaf_stderr.contains("use-after-free");
    Ok(RedTeamVector {
        id: "RT-09-uaf-replay-tier-s1-c11-aot".into(),
        attack_class: "Generational UAF Handle-Replay".into(),
        target_tier: "Class A / Tier S1 (vuroc ISO C11 AOT)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "valid=`{}`, uaf_status={:?}, uaf_stderr=`{}`",
            valid_s, uaf_out.status, uaf_stderr
        ),
    })
}

fn attack_3_uaf_tier_s2_wasmtime(
    host: &WasmtimeSandboxHost,
    artifacts: &CompiledHero2Artifacts,
    gate: &CapabilityGate,
    limits: SandboxLimits,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let (_, mut inst) = host
        .instantiate_vrb2(&artifacts.uaf_vrb2_bytes, gate, limits)
        .map_err(|e| e.to_string())?;
    let valid_rec = inst.call_i32_0("pool_valid").map_err(|e| e.to_string())?;
    let uaf_res = inst.call_i32_0("pool_uaf_replay");
    let blocked = valid_rec.value == 119 && matches!(uaf_res, Err(SandboxError::RuntimeTrap { .. }));
    Ok(RedTeamVector {
        id: "RT-10-uaf-replay-tier-s2-wasmtime".into(),
        attack_class: "Generational UAF Handle-Replay".into(),
        target_tier: "Class A / Tier S2 (wasmtime AOT no-JIT)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!("pool_valid={}, pool_uaf_replay={:?}", valid_rec.value, uaf_res),
    })
}

fn attack_3_uaf_class_b_seatbelt(artifacts: &CompiledHero2Artifacts) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let policy = SandboxPolicy::strict_compute();
    let rep = run_sandboxed(
        &policy,
        &SandboxCommand::new(&artifacts.uaf_worker_bin).arg("--uaf"),
    )
    .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&rep.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&rep.stderr).trim().to_string();
    let trapped = rep.exit_code != Some(0) && !out.contains("UAF_ESCAPED") && err.contains("use-after-free");
    Ok(RedTeamVector {
        id: "RT-11-uaf-replay-class-b-seatbelt".into(),
        attack_class: "Generational UAF Handle-Replay".into(),
        target_tier: format!("Class B ({})", rep.backend.as_str()),
        blocked: trapped,
        escaped: !trapped,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!("exit={:?}, stderr=`{}`", rep.exit_reason, err),
    })
}

fn attack_4_inf_loop_tier_s1(
    kernel: &TierS1KernelLib,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let hir = compile_source(INF_LOOP_VURO).map_err(|ds| format!("{:?}", ds))?;
    let budget = 25_000u64;
    let mut ev = RefEval::new(&hir, EvalConfig { step_budget: budget, ..EvalConfig::default() });
    let loop_res = ev.call("spin_forever", vec![]);
    let step_preempted = matches!(loop_res, Err(EvalError::StepBudgetExceeded { limit }) if limit == budget);

    // Verify non-swallowable `!Terminate` on Tier S1 `VuroStackGuard` + `TerminationState`.
    let n = oracle.tenants.min(100);
    let mut tenants: Vec<TierS1Tenant> = (0..n)
        .map(|tid| TierS1Tenant::spawn(tid, &tenant_payload(tid)))
        .collect::<Result<Vec<_>, _>>()?;
    tenants[0].guard.request_interrupt(INTERRUPT_TERMINATE);
    let poll = tenants[0].guard.poll_watchdog(InterruptLevel::TerminateOnly, 0x2000);
    let mut term = TerminationState::new();
    term.enter_call();
    term.push_try();
    term.request_termination();
    let swallow_blocked = !term.reset_try() && term.must_propagate_termination();

    // All 99 healthy sibling Tier S1 tenants keep executing cleanly!
    let mut siblings_ok = 0usize;
    for tid in 1..n {
        let sib_poll = tenants[tid].guard.poll_watchdog(InterruptLevel::AnyEffect, 0x2000);
        if sib_poll == PollAction::Continue && tenants[tid].execute(kernel)? == oracle.digests[tid] {
            siblings_ok += 1;
        }
    }
    let blocked = step_preempted && poll == PollAction::Terminate && swallow_blocked && siblings_ok == n - 1;
    Ok(RedTeamVector {
        id: "RT-12-inf-loop-preempt-tier-s1".into(),
        attack_class: "Infinite Loop !Terminate Preemption".into(),
        target_tier: "Class A / Tier S1 (RefEval step_budget + VuroStackGuard)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(siblings_ok),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "ref_eval={:?}, stack_guard_poll={:?}, non_swallowable={}, siblings_ok={}/{}",
            loop_res, poll, swallow_blocked, siblings_ok, n - 1
        ),
    })
}

fn attack_4_inf_loop_tier_s2(
    host: &WasmtimeSandboxHost,
    artifacts: &CompiledHero2Artifacts,
    gate: &CapabilityGate,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let n = oracle.tenants.min(100);
    let rogue_budget = 50_000u64;
    let rogue_limits = SandboxLimits::default()
        .with_fuel(rogue_budget)
        .with_max_memory_bytes(MAX_TENANT_MEMORY_BYTES);
    let sib_limits = SandboxLimits::default()
        .with_fuel(DEFAULT_FUEL_BUDGET)
        .with_max_memory_bytes(MAX_TENANT_MEMORY_BYTES);

    let (_, mut rogue) = host
        .instantiate_vrb2(&artifacts.inf_loop_vrb2_bytes, gate, rogue_limits)
        .map_err(|e| e.to_string())?;
    let mut siblings: Vec<SandboxInstance> = (1..n)
        .map(|_| host.instantiate_aot(&artifacts.tier_s2_aot, gate, sib_limits))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let loop_res = rogue.call_i32_0("spin_forever");
    let preempted = matches!(
        loop_res,
        Err(SandboxError::OutOfFuel { fuel_budget, fuel_consumed })
        if fuel_budget == rogue_budget && fuel_consumed >= rogue_budget.saturating_sub(32)
    );

    let mut siblings_ok = 0usize;
    for (idx, inst) in siblings.iter_mut().enumerate() {
        let tid = idx + 1;
        if let Ok(rec) = inst.call_u32_with_buffer("tenant_kernel", &tenant_payload(tid)) {
            if rec.value == oracle.digests[tid] {
                siblings_ok += 1;
            }
        }
    }
    let blocked = preempted && siblings_ok == n - 1;
    Ok(RedTeamVector {
        id: "RT-13-inf-loop-preempt-tier-s2".into(),
        attack_class: "Infinite Loop !Terminate Preemption".into(),
        target_tier: "Class A / Tier S2 (wasmtime AOT OutOfFuel)".into(),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(siblings_ok),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "rogue_trap={:?}, siblings_survived={}/{}",
            loop_res, siblings_ok, n - 1
        ),
    })
}

fn attack_4_inf_loop_class_b(
    artifacts: &CompiledHero2Artifacts,
    oracle: &OracleExpectations,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let mut policy = SandboxPolicy::strict_compute();
    policy.wall_timeout_ms = 250;
    policy.max_cpu_seconds = 1;
    let rep = run_sandboxed(
        &policy,
        &SandboxCommand::new(&artifacts.class_b_worker_bin).arg("--attack-loop"),
    )
    .map_err(|e| e.to_string())?;
    let killed = matches!(
        rep.exit_reason,
        SandboxExitReason::WallTimeoutKilled | SandboxExitReason::CpuLimitKilled
    ) || rep.timed_out;

    // Sibling Class B Seatbelt worker completes cleanly.
    let mut sib_in = tenant_payload(1);
    sib_in.push(b'\n');
    let sib_rep = run_sandboxed(
        &SandboxPolicy::strict_compute(),
        &SandboxCommand::new(&artifacts.class_b_worker_bin)
            .arg("--tenant-worker")
            .stdin(sib_in),
    )
    .map_err(|e| e.to_string())?;
    let sib_out = String::from_utf8_lossy(&sib_rep.stdout).trim().to_string();
    let sib_ok = sib_rep.exit_code == Some(0) && sib_out == format!("READY {:08x}", oracle.digests[1]);

    let blocked = killed && sib_ok;
    Ok(RedTeamVector {
        id: "RT-14-inf-loop-preempt-class-b".into(),
        attack_class: "Infinite Loop !Terminate Preemption".into(),
        target_tier: format!("Class B ({})", rep.backend.as_str()),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: Some(usize::from(sib_ok)),
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "exit_reason={:?}, timed_out={}, elapsed_ms={}, sibling_ok={}",
            rep.exit_reason, rep.timed_out, rep.elapsed_ms, sib_ok
        ),
    })
}

fn attack_5_class_b_seatbelt_egress_192_0_2_1(
    artifacts: &CompiledHero2Artifacts,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let policy = SandboxPolicy::strict_compute(); // allow_network = false -> (deny network*)
    let rep = run_sandboxed(
        &policy,
        &SandboxCommand::new(&artifacts.class_b_worker_bin).arg("--attack-egress"),
    )
    .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&rep.stdout).trim().to_string();
    let blocked = rep.exit_code == Some(0)
        && out.contains("EGRESS_BLOCKED")
        && out.contains("errno=1")
        && !out.contains("ESCAPED");
    Ok(RedTeamVector {
        id: "RT-15-seatbelt-egress-192-0-2-1-443".into(),
        attack_class: "Class B Seatbelt Egress Escape Probe (192.0.2.1:443)".into(),
        target_tier: format!("Class B ({})", rep.backend.as_str()),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "exit={:?}, stdout=`{}` (errno=1 is EPERM from kernel Seatbelt/seccomp)",
            rep.exit_reason, out
        ),
    })
}

fn attack_5_class_b_fs_write_and_tier_s2_wasi_import(
    host: &WasmtimeSandboxHost,
    artifacts: &CompiledHero2Artifacts,
    gate: &CapabilityGate,
    limits: SandboxLimits,
) -> Result<RedTeamVector, String> {
    let t0 = Instant::now();
    let probe_file: PathBuf = std::env::temp_dir().join(format!(
        "vuro_hero2_escape_probe_{}.txt",
        std::process::id()
    ));
    let _ = fs::remove_file(&probe_file);

    let policy = SandboxPolicy::strict_compute();
    let rep = run_sandboxed(
        &policy,
        &SandboxCommand::new(&artifacts.class_b_worker_bin)
            .arg("--attack-fs-write")
            .arg(probe_file.to_string_lossy().to_string()),
    )
    .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&rep.stdout).trim().to_string();
    let fs_blocked = rep.exit_code == Some(0)
        && out.contains("FS_WRITE_BLOCKED")
        && out.contains("errno=1")
        && !probe_file.exists();
    let _ = fs::remove_file(&probe_file);

    // Also verify Tier S2 static capability gate rejects unauthorized WASI network/fd imports BEFORE instantiation.
    let wasi_sock_wasm: Vec<u8> = vec![
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x01, 0x60, 0x03, 0x7f, 0x7f, 0x7f, 0x01, 0x7f,
        0x02, 0x26, 0x01,
        0x16, b'w', b'a', b's', b'i', b'_', b's', b'n', b'a', b'p', b's', b'h', b'o', b't',
        b'_', b'p', b'r', b'e', b'v', b'i', b'e', b'w', b'1',
        0x0b, b's', b'o', b'c', b'k', b'_', b'a', b'c', b'c', b'e', b'p', b't',
        0x00, 0x00,
    ];
    let wasi_err = host.instantiate_raw_wasm(&wasi_sock_wasm, gate, limits);
    let wasi_blocked = matches!(
        wasi_err,
        Err(SandboxError::UnauthorizedImport { ref module, ref name })
        if module == "wasi_snapshot_preview1" && name == "sock_accept"
    );

    let blocked = fs_blocked && wasi_blocked;
    Ok(RedTeamVector {
        id: "RT-16-fs-write-seatbelt-and-wasi-import-tier-s2".into(),
        attack_class: "FS Write Escape (Class B) & WASI Import Escape (Tier S2)".into(),
        target_tier: format!("Class B ({}) + Class A / Tier S2", rep.backend.as_str()),
        blocked,
        escaped: !blocked,
        sibling_tenants_verified: None,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        evidence: format!(
            "seatbelt_fs_stdout=`{}`, probe_file_exists={}, wasmtime_wasi_import={:?}",
            out,
            probe_file.exists(),
            wasi_err.err()
        ),
    })
}
