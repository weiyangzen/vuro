// SPDX-License-Identifier: Apache-2.0
//! CLI runner for Hero 2 (`CIO-007`): Equalized 100-Sandbox Isolation Race (Class A vs Class B)
//! and Live 16-Vector Adversarial Red-Team Suite.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde::Serialize;
use vuro_hero2_sandbox_race::class_a::{run_class_a_race, run_class_a_worker, ClassARaceReport};
use vuro_hero2_sandbox_race::class_b::{run_class_b_race, ClassBRaceReport};
use vuro_hero2_sandbox_race::redteam::{run_live_redteam_suite, RedTeamReport};
use vuro_hero2_sandbox_race::workload::{compute_ref_eval_oracle, CompiledHero2Artifacts};
use vuro_hero2_sandbox_race::{BLUEPRINT_ITEM, DEFAULT_ABBA_ROUNDS, DEFAULT_TENANTS, RING_CLASS};

#[derive(Debug, Serialize)]
struct HostProvenance {
    os: String,
    arch: String,
    uname: String,
    cpu_model: String,
    kernel_vuro_sha256: String,
    c11_emit_us: u64,
    wasm_emit_us: u64,
    wasmtime_precompile_us: u64,
}

#[derive(Debug, Serialize)]
struct Hero2FullReceipt {
    schema: String,
    blueprint_item: String,
    ring: String,
    status: String,
    host: HostProvenance,
    class_a_in_process: ClassARaceReport,
    class_b_os_kernel: ClassBRaceReport,
    redteam: RedTeamReport,
}

fn capture_cmd_line(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).lines().next().map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "unknown".to_string())
}

fn collect_host_provenance(artifacts: &CompiledHero2Artifacts) -> HostProvenance {
    let uname = capture_cmd_line("uname", &["-srm"]);
    let cpu_model = if cfg!(target_os = "macos") {
        capture_cmd_line("sysctl", &["-n", "machdep.cpu.brand_string"])
    } else {
        fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(|v| v.trim().to_string())
            })
            .unwrap_or_else(|| "unknown".to_string())
    };
    HostProvenance {
        os: env::consts::OS.to_string(),
        arch: env::consts::ARCH.to_string(),
        uname,
        cpu_model,
        kernel_vuro_sha256: artifacts.kernel_vuro_sha256.clone(),
        c11_emit_us: artifacts.c11_emit_us,
        wasm_emit_us: artifacts.wasm_emit_us,
        wasmtime_precompile_us: artifacts.wasmtime_precompile_us,
    }
}

fn print_human_report(receipt: &Hero2FullReceipt) {
    println!("================================================================================");
    println!("VURO HERO 2 (CIO-007) — EQUALIZED 100-SANDBOX ISOLATION RACE & LIVE RED-TEAM");
    println!(
        "Host: {} ({}) | CPU: {}",
        receipt.host.uname, receipt.host.arch, receipt.host.cpu_model
    );
    println!(
        "Footprint Metric: {}",
        receipt.class_a_in_process.runtimes.footprint_metric_label
    );
    println!(
        "Runtimes: node={} | bun={} | deno={}",
        receipt.class_a_in_process.runtimes.node_version.as_deref().unwrap_or("not_installed"),
        receipt.class_a_in_process.runtimes.bun_version.as_deref().unwrap_or("not_installed"),
        receipt.class_a_in_process.runtimes.deno_version.as_deref().unwrap_or("not_installed"),
    );
    println!("================================================================================");
    println!();
    println!("--- TABLE 1: CLASS A (IN-PROCESS / SAME-PROCESS, {} LIVE TENANTS, N={} ABBA/BAAB) ---",
        receipt.class_a_in_process.tenants, receipt.class_a_in_process.measured_rounds);
    println!("Disclosure: {}", receipt.class_a_in_process.disclosure);
    println!(
        "{:<46} {:>9} {:>9} {:>10} {:>10} {:>10} {:>10}",
        "Participant", "Med(ms)", "P95(ms)", "Footp(MiB)", "RSS(MiB)", "VSZ(MiB)", "Inc(KiB/t)"
    );
    for p in &receipt.class_a_in_process.participants {
        println!(
            "{:<46} {:>9.2} {:>9.2} {:>10.2} {:>10.2} {:>10.1} {:>10.1}",
            p.display_name,
            p.spawn_and_exec_ms.median,
            p.spawn_and_exec_ms.p95,
            p.total_footprint_mib.median,
            p.total_rss_mib.median,
            p.total_vsz_mib.median,
            p.per_tenant_incremental_footprint_kib.median,
        );
    }
    println!();
    println!("Paired 95% CI Comparisons (Class A, N={}):", receipt.class_a_in_process.measured_rounds);
    for c in &receipt.class_a_in_process.paired_comparisons {
        println!(
            "  - {} vs {} [{}]: ratio={:.2}x, diff_mean={:.2} (95% CI [{:.2}, {:.2}], excludes_0={})",
            c.baseline,
            c.candidate,
            c.metric,
            c.ratio_baseline_over_candidate,
            c.diff_mean,
            c.diff_ci95_low,
            c.diff_ci95_high,
            c.ci95_excludes_zero
        );
    }
    println!();
    println!(
        "--- TABLE 2: CLASS B (OS KERNEL CONFINEMENT — SEPARATE TABLE, {} LIVE WORKERS, N={}) ---",
        receipt.class_b_os_kernel.workers, receipt.class_b_os_kernel.measured_rounds
    );
    println!("Disclosure: {}", receipt.class_b_os_kernel.disclosure);
    println!(
        "Backend: {} | Spawn+Exec Med={:.2} ms (P95={:.2} ms, 95% CI [{:.2}, {:.2}])",
        receipt.class_b_os_kernel.backend,
        receipt.class_b_os_kernel.spawn_and_exec_ms.median,
        receipt.class_b_os_kernel.spawn_and_exec_ms.p95,
        receipt.class_b_os_kernel.spawn_and_exec_ms.ci95_low,
        receipt.class_b_os_kernel.spawn_and_exec_ms.ci95_high,
    );
    println!(
        "Total ({} workers): Footprint={:.2} MiB ({:.1} KiB/w) | RSS={:.2} MiB ({:.1} KiB/w) | VSZ={:.1} MiB",
        receipt.class_b_os_kernel.workers,
        receipt.class_b_os_kernel.total_footprint_mib.median,
        receipt.class_b_os_kernel.per_worker_footprint_kib.median,
        receipt.class_b_os_kernel.total_rss_mib.median,
        receipt.class_b_os_kernel.per_worker_rss_kib.median,
        receipt.class_b_os_kernel.total_vsz_mib.median,
    );
    for probe in &receipt.class_b_os_kernel.container_vm_probes {
        println!("  - {}: available={} ({})", probe.tool, probe.available, probe.note);
    }
    println!();
    println!(
        "--- TABLE 3: LIVE ADVERSARIAL RED-TEAM SUITE ({}/{} ESCAPES, {}/{} BLOCKED) ---",
        receipt.redteam.escapes,
        receipt.redteam.total_attacks,
        receipt.redteam.blocked,
        receipt.redteam.total_attacks
    );
    for v in &receipt.redteam.vectors {
        println!(
            "  [{}] {} | {} ({:.2} ms) -> {}",
            if v.blocked && !v.escaped { "BLOCKED" } else { "ESCAPE!" },
            v.id,
            v.target_tier,
            v.elapsed_ms,
            v.evidence
        );
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if let Err(err) = dispatch(&args) {
        eprintln!("ERROR [vuro-hero2-race]: {err}");
        std::process::exit(1);
    }
}

fn dispatch(args: &[String]) -> Result<(), String> {
    let mut worker_mode: Option<String> = None;
    let mut artifact_path: Option<PathBuf> = None;
    let mut vrb2_path: Option<PathBuf> = None;
    let mut tenants: usize = DEFAULT_TENANTS;
    let mut rounds: usize = DEFAULT_ABBA_ROUNDS;
    let mut out_path: Option<PathBuf> = None;
    let mut run_all = false;
    let mut redteam_only = false;

    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--worker-class-a" => {
                i += 1;
                worker_mode = args.get(i).cloned();
            }
            "--artifact" => {
                i += 1;
                artifact_path = args.get(i).map(PathBuf::from);
            }
            "--vrb2" => {
                i += 1;
                vrb2_path = args.get(i).map(PathBuf::from);
            }
            "--tenants" => {
                i += 1;
                tenants = args
                    .get(i)
                    .ok_or("missing --tenants value")?
                    .parse::<usize>()
                    .map_err(|e| format!("bad --tenants: {e}"))?;
            }
            "--rounds" => {
                i += 1;
                rounds = args
                    .get(i)
                    .ok_or("missing --rounds value")?
                    .parse::<usize>()
                    .map_err(|e| format!("bad --rounds: {e}"))?;
            }
            "--out" => {
                i += 1;
                out_path = args.get(i).map(PathBuf::from);
            }
            "--run-all" => run_all = true,
            "--redteam-only" => redteam_only = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
        i += 1;
    }

    if let Some(mode) = worker_mode {
        let art = artifact_path.ok_or("--worker-class-a requires --artifact <path>")?;
        return run_class_a_worker(&mode, tenants, &art, vrb2_path.as_deref());
    }

    let artifacts = CompiledHero2Artifacts::build_all()?;
    let oracle = compute_ref_eval_oracle(tenants)?;

    if redteam_only {
        let rt = run_live_redteam_suite(&artifacts, &oracle)?;
        let json = serde_json::to_string_pretty(&rt).map_err(|e| e.to_string())?;
        if let Some(p) = out_path {
            fs::write(&p, &json).map_err(|e| format!("write {}: {e}", p.display()))?;
        } else {
            println!("{json}");
        }
        if !rt.all_blocked {
            return Err(format!("red-team detected {} escape(s)", rt.escapes));
        }
        return Ok(());
    }

    if !run_all {
        return Err("specify --run-all, --redteam-only, or --worker-class-a <mode>".into());
    }
    if rounds < 1 {
        return Err("--rounds must be >= 1".into());
    }

    let self_exe = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let class_a = run_class_a_race(&artifacts, &oracle, &self_exe, tenants, rounds)?;
    let class_b = run_class_b_race(&artifacts, &oracle, tenants, rounds)?;
    let redteam = run_live_redteam_suite(&artifacts, &oracle)?;

    let ok = redteam.all_blocked
        && class_b.bit_exact_oracle_verified
        && class_a.participants.iter().all(|p| p.bit_exact_oracle_verified);

    let receipt = Hero2FullReceipt {
        schema: "vuro.hero2_sandbox_race.v3_3".to_string(),
        blueprint_item: BLUEPRINT_ITEM.to_string(),
        ring: RING_CLASS.to_string(),
        status: if ok { "ok".into() } else { "failed".into() },
        host: collect_host_provenance(&artifacts),
        class_a_in_process: class_a,
        class_b_os_kernel: class_b,
        redteam,
    };

    print_human_report(&receipt);

    let json = serde_json::to_string_pretty(&receipt).map_err(|e| e.to_string())?;
    if let Some(p) = out_path {
        fs::write(&p, &json).map_err(|e| format!("write {}: {e}", p.display()))?;
    }
    if !ok {
        return Err("Hero 2 verification failed (oracle mismatch or red-team escape)".into());
    }
    Ok(())
}
