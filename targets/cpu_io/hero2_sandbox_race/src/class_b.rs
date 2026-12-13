// SPDX-License-Identifier: Apache-2.0
//! Equalized Isolation **Class B** (OS Kernel Process Confinement — Honest Separate Table).
//!
//! Spawns `N` simultaneously resident OS worker processes executing the exact same `.vuro`-compiled
//! C11 kernel under macOS Apple Seatbelt (`/usr/bin/sandbox-exec -p <SBPL>` denying network egress
//! and filesystem writes, zero root required) or Linux OS confinement, and samples real kernel
//! `phys_footprint`/`PSS`, `RSS`, and `VSZ` summed across all `N` live worker PIDs.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use vuro_os_sandbox::{
    active_host_backend, compile_sbpl_profile, SandboxPolicy, SEATBELT_EXEC_PATH,
};

use crate::mem_probe::{footprint_metric_label, sample_pids_aggregate};
use crate::stats::{summarize, SampleStats};
use crate::workload::{
    fold_tenant_digests, tenant_payload, CompiledHero2Artifacts, OracleExpectations,
};

pub const CLASS_B_ISOLATION_DISCLOSURE: &str = "Class B runs independent OS worker processes \
confined by hardware MMU page tables and OS kernel mandatory access control (macOS Apple Seatbelt \
SBPL `(deny default)(deny network*)(deny file-write*)` or Linux seccomp-bpf + Landlock). Class B \
costs substantially more RAM and spawn latency than Class A because every tenant owns a dedicated \
kernel task, page tables, and dynamic-linker mappings — trading density for OS-kernel isolation.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassBTrialRow {
    pub round: usize,
    pub workers_verified: usize,
    pub aggregate_hash_hex: String,
    pub spawn_and_exec_ms: f64,
    pub total_footprint_kib: u64,
    pub total_rss_kib: u64,
    pub total_vsz_kib: u64,
    pub per_worker_footprint_kib: f64,
    pub per_worker_rss_kib: f64,
    pub per_worker_vsz_kib: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainerToolProbe {
    pub tool: String,
    pub available: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassBRaceReport {
    pub isolation_class: String,
    pub disclosure: String,
    pub backend: String,
    pub threat_model: String,
    pub workers: usize,
    pub measured_rounds: usize,
    pub warmup_rounds_excluded: usize,
    pub footprint_metric_label: String,
    pub oracle_aggregate_hash_hex: String,
    pub bit_exact_oracle_verified: bool,
    pub spawn_and_exec_ms: SampleStats,
    pub total_footprint_mib: SampleStats,
    pub total_rss_mib: SampleStats,
    pub total_vsz_mib: SampleStats,
    pub per_worker_footprint_kib: SampleStats,
    pub per_worker_rss_kib: SampleStats,
    pub per_worker_vsz_kib: SampleStats,
    pub container_vm_probes: Vec<ContainerToolProbe>,
    pub raw_trials: Vec<ClassBTrialRow>,
}

pub fn probe_container_tools() -> Vec<ContainerToolProbe> {
    let mut out = Vec::new();
    for (tool, reason) in [
        ("docker", "Container runtime (Linux namespaces/cgroups; on macOS requires a Linux VM)"),
        ("firecracker", "KVM microVM VMM (Linux KVM hardware virtualization only)"),
    ] {
        let available = Command::new(tool)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        out.push(ContainerToolProbe {
            tool: tool.to_string(),
            available,
            note: if available {
                format!("{tool} detected on host ({reason})")
            } else {
                format!("{tool} not installed on host — omitted honestly with zero fabricated rows ({reason})")
            },
        });
    }
    out
}

/// Runs Class B OS-kernel confined multi-worker benchmark (1 warmup + `rounds` measured trials).
pub fn run_class_b_race(
    artifacts: &CompiledHero2Artifacts,
    oracle: &OracleExpectations,
    workers: usize,
    rounds: usize,
) -> Result<ClassBRaceReport, String> {
    let policy = SandboxPolicy::strict_compute();
    let sbpl_profile = compile_sbpl_profile(&policy, &artifacts.class_b_worker_bin)
        .map_err(|e| format!("compile_sbpl_profile failed: {e}"))?;

    // 1 recorded & excluded warmup round.
    let _ = run_single_class_b_trial(0, workers, artifacts, oracle, &sbpl_profile)?;

    let mut raw_trials = Vec::with_capacity(rounds);
    for r in 0..rounds {
        let row = run_single_class_b_trial(r + 1, workers, artifacts, oracle, &sbpl_profile)?;
        raw_trials.push(row);
    }

    let lat: Vec<f64> = raw_trials.iter().map(|r| r.spawn_and_exec_ms).collect();
    let fp_mib: Vec<f64> = raw_trials
        .iter()
        .map(|r| r.total_footprint_kib as f64 / 1024.0)
        .collect();
    let rss_mib: Vec<f64> = raw_trials
        .iter()
        .map(|r| r.total_rss_kib as f64 / 1024.0)
        .collect();
    let vsz_mib: Vec<f64> = raw_trials
        .iter()
        .map(|r| r.total_vsz_kib as f64 / 1024.0)
        .collect();
    let pw_fp: Vec<f64> = raw_trials.iter().map(|r| r.per_worker_footprint_kib).collect();
    let pw_rss: Vec<f64> = raw_trials.iter().map(|r| r.per_worker_rss_kib).collect();
    let pw_vsz: Vec<f64> = raw_trials.iter().map(|r| r.per_worker_vsz_kib).collect();

    let all_exact = raw_trials.iter().all(|r| {
        r.workers_verified == workers && r.aggregate_hash_hex == oracle.aggregate_hash_hex
    });

    Ok(ClassBRaceReport {
        isolation_class: "Class B (OS Kernel Process Confinement — Separate Table)".to_string(),
        disclosure: CLASS_B_ISOLATION_DISCLOSURE.to_string(),
        backend: active_host_backend().as_str().to_string(),
        threat_model: "Independent OS process per tenant with hardware MMU address-space \
            isolation + macOS Apple Seatbelt SBPL `(deny default)(deny network*)(deny file-write*)` \
            (or Linux seccomp-bpf + Landlock), running the identical `.vuro`-compiled C11 worker"
            .to_string(),
        workers,
        measured_rounds: rounds,
        warmup_rounds_excluded: 1,
        footprint_metric_label: footprint_metric_label().to_string(),
        oracle_aggregate_hash_hex: oracle.aggregate_hash_hex.clone(),
        bit_exact_oracle_verified: all_exact,
        spawn_and_exec_ms: summarize(&lat),
        total_footprint_mib: summarize(&fp_mib),
        total_rss_mib: summarize(&rss_mib),
        total_vsz_mib: summarize(&vsz_mib),
        per_worker_footprint_kib: summarize(&pw_fp),
        per_worker_rss_kib: summarize(&pw_rss),
        per_worker_vsz_kib: summarize(&pw_vsz),
        container_vm_probes: probe_container_tools(),
        raw_trials,
    })
}

pub fn run_single_class_b_trial(
    round: usize,
    workers: usize,
    artifacts: &CompiledHero2Artifacts,
    oracle: &OracleExpectations,
    sbpl_profile: &str,
) -> Result<ClassBTrialRow, String> {
    let t0 = Instant::now();
    let mut children: Vec<(Child, std::process::ChildStdin, BufReader<std::process::ChildStdout>)> =
        Vec::with_capacity(workers);

    for tid in 0..workers {
        let mut cmd = if cfg!(target_os = "macos") {
            let mut c = Command::new(SEATBELT_EXEC_PATH);
            c.arg("-p")
                .arg(sbpl_profile)
                .arg(&artifacts.class_b_worker_bin)
                .arg("--tenant-worker");
            c
        } else {
            let mut c = Command::new(&artifacts.class_b_worker_bin);
            c.arg("--tenant-worker");
            c
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("spawn Class B worker {tid} failed: {e}"))?;
        let mut stdin = child.stdin.take().ok_or("missing worker stdin")?;
        let stdout = child.stdout.take().ok_or("missing worker stdout")?;
        let mut payload = tenant_payload(tid);
        payload.push(b'\n');
        stdin
            .write_all(&payload)
            .map_err(|e| format!("write payload to Class B worker {tid}: {e}"))?;
        stdin
            .flush()
            .map_err(|e| format!("flush payload to Class B worker {tid}: {e}"))?;
        children.push((child, stdin, BufReader::new(stdout)));
    }

    let mut digests = Vec::with_capacity(workers);
    let mut pids = Vec::with_capacity(workers);
    for (tid, (child, _stdin, reader)) in children.iter_mut().enumerate() {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("read READY from Class B worker {tid}: {e}"))?;
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 2 || parts[0] != "READY" {
            cleanup_children(children);
            return Err(format!(
                "Class B worker {tid} returned unexpected line `{}`",
                line.trim()
            ));
        }
        let digest = u32::from_str_radix(parts[1], 16)
            .map_err(|e| format!("bad hex digest from worker {tid}: {e}"))?;
        digests.push(digest);
        pids.push(child.id());
    }
    let spawn_and_exec_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Sample OS kernel phys_footprint/PSS + RSS + VSZ WHILE all N Seatbelt OS workers are live.
    let agg_mem = sample_pids_aggregate(&pids);

    // Tear down all N workers cleanly and verify exit status.
    let mut exit_failures = 0usize;
    for (mut child, stdin, _reader) in children {
        drop(stdin);
        match child.wait() {
            Ok(st) if st.success() => {}
            _ => exit_failures += 1,
        }
    }

    let mem = agg_mem?;
    if exit_failures != 0 {
        return Err(format!("{exit_failures} Class B workers exited non-zero"));
    }

    let aggregate_hash_hex = format!("{:016x}", fold_tenant_digests(&digests));
    if aggregate_hash_hex != oracle.aggregate_hash_hex {
        return Err(format!(
            "Class B bit-exact oracle mismatch: got {} != expected {}",
            aggregate_hash_hex, oracle.aggregate_hash_hex
        ));
    }

    Ok(ClassBTrialRow {
        round,
        workers_verified: digests.len(),
        aggregate_hash_hex,
        spawn_and_exec_ms,
        total_footprint_kib: mem.footprint_kib,
        total_rss_kib: mem.rss_kib,
        total_vsz_kib: mem.vsz_kib,
        per_worker_footprint_kib: mem.footprint_kib as f64 / workers as f64,
        per_worker_rss_kib: mem.rss_kib as f64 / workers as f64,
        per_worker_vsz_kib: mem.vsz_kib as f64 / workers as f64,
    })
}

fn cleanup_children(
    children: Vec<(Child, std::process::ChildStdin, BufReader<std::process::ChildStdout>)>,
) {
    for (mut child, stdin, _) in children {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
    }
}
