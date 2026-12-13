// SPDX-License-Identifier: Apache-2.0
//! Equalized Isolation **Class A** (In-Process / Same-Process Multi-Tenant — 100 Live Tenants).
//!
//! STRICT FAIRNESS DISCLOSURE:
//! Every participant in Class A runs all `N` tenants inside a **single OS process**. None provide
//! OS-kernel MMU address-space fault isolation or hardware Spectre isolation (see `class_b` for
//! OS kernel process confinement). Every participant is tagged with its exact threat model and
//! sampled externally by the same OS kernel instrumentation (`phys_footprint`/`PSS`, `RSS`, `VSZ`).

use std::ffi::{CStr, CString};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use ring1_net_wasm_hitl::{
    AotVrb2Artifact, CapabilityGate, SandboxInstance, SandboxLimits, WasmtimeSandboxHost,
    DEFAULT_FUEL_BUDGET,
};
use serde::{Deserialize, Serialize};
use vuro_hardening::{
    CageRegion, ExternalBufferLease, SandboxQuota, TagRange, TaggedHandle, TaggedHandleTable,
    VirtualCage, VuroStackGuard,
};
use vuro_v15_codegen::{sha256, unpack_and_verify_vrb2};

use crate::mem_probe::{
    cross_check_macos_footprint_cli, footprint_metric_label, sample_pid_memory, MemSample,
};
use crate::stats::{abba_baab_schedule, paired_compare, summarize, PairedComparison, SampleStats};
use crate::workload::{
    fold_tenant_digests, tenant_payload, CompiledHero2Artifacts, OracleExpectations,
    JS_TENANT_KERNEL_FN,
};
use crate::MAX_TENANT_MEMORY_BYTES;

pub const CLASS_A_ISOLATION_DISCLOSURE: &str = "Class A measures in-process multi-tenant isolation \
(100 live tenants sharing one OS process). None of Class A provides OS-kernel MMU fault isolation; \
compare participants strictly by their declared threat model, and inspect Class B separately for \
OS-kernel process confinement.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClassAParticipantKind {
    TierS1VirtualCage,
    TierS2WasmtimeAot,
    NodeV8WorkerIsolates,
    NodeV8VmContexts,
    BunJscWorkerIsolates,
    BunJscVmContexts,
}

impl ClassAParticipantKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::TierS1VirtualCage => "vuro_tier_s1_virtual_cage",
            Self::TierS2WasmtimeAot => "vuro_tier_s2_wasmtime_aot",
            Self::NodeV8WorkerIsolates => "node_v8_worker_isolates",
            Self::NodeV8VmContexts => "node_v8_vm_contexts",
            Self::BunJscWorkerIsolates => "bun_jsc_worker_isolates",
            Self::BunJscVmContexts => "bun_jsc_vm_contexts",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::TierS1VirtualCage => "Vuro Tier S1 (VirtualCage + vuroc AOT C11)",
            Self::TierS2WasmtimeAot => "Vuro Tier S2 (wasmtime AOT no-JIT .cwasm)",
            Self::NodeV8WorkerIsolates => "Node.js v22 (100 worker_threads V8 Isolates)",
            Self::NodeV8VmContexts => "Node.js v22 (100 vm.Context shared V8 Isolate)",
            Self::BunJscWorkerIsolates => "Bun 1.2 (100 worker_threads JSC Isolates)",
            Self::BunJscVmContexts => "Bun 1.2 (100 vm.Context shared JSC VM)",
        }
    }

    pub fn threat_model(self) -> &'static str {
        match self {
            Self::TierS1VirtualCage => {
                "Untrusted .vuro source compiled by trusted vuroc AOT (ISO C11 -O3) into shared \
                 native code + 100 Ring-0 VirtualCage isolated state structs (PROT_NONE guard \
                 pages, out-of-band RegionMeta, VuroStackGuard, 4 MiB SandboxQuota, TaggedHandle)"
            }
            Self::TierS2WasmtimeAot => {
                "Untrusted third-party .vrb (VRB2 \\0asm) bytecode verified + AOT precompiled to \
                 .cwasm, instantiated into 100 isolated wasmtime::Store linear memories (no-JIT, \
                 deterministic !Terminate fuel, hard 4 MiB ceiling, 0 WASI/fs/net imports)"
            }
            Self::NodeV8WorkerIsolates => {
                "Untrusted JS in 100 separate Node.js worker_threads V8 Isolates (distinct JS \
                 heaps, OS threads, resourceLimits, terminate() preemption)"
            }
            Self::NodeV8VmContexts => {
                "Lightweight JS global realms sharing ONE V8 Isolate & GC heap (explicitly NOT a \
                 security boundary per Node.js docs; included for fair shared-runtime reference)"
            }
            Self::BunJscWorkerIsolates => {
                "Untrusted JS in 100 separate Bun worker_threads JavaScriptCore Isolates \
                 (distinct JSC VMs/heaps and OS threads)"
            }
            Self::BunJscVmContexts => {
                "Lightweight JS global contexts sharing ONE Bun JavaScriptCore VM & heap \
                 (included for fair shared-runtime reference)"
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassATrialRow {
    pub round: usize,
    pub schedule_block: String,
    pub participant_id: String,
    pub tenants_verified: usize,
    pub aggregate_hash_hex: String,
    pub spawn_and_exec_ms: f64,
    pub baseline_footprint_kib: u64,
    pub baseline_rss_kib: u64,
    pub baseline_vsz_kib: u64,
    pub live_footprint_kib: u64,
    pub live_rss_kib: u64,
    pub live_vsz_kib: u64,
    pub incremental_footprint_kib: u64,
    pub per_tenant_incremental_footprint_kib: f64,
    pub per_tenant_amortized_footprint_kib: f64,
    pub footprint_cli_crosscheck_kib: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassAParticipantSummary {
    pub participant_id: String,
    pub display_name: String,
    pub threat_model: String,
    pub isolation_class: String,
    pub tenants: usize,
    pub rounds: usize,
    pub bit_exact_oracle_verified: bool,
    pub spawn_and_exec_ms: SampleStats,
    pub total_footprint_mib: SampleStats,
    pub total_rss_mib: SampleStats,
    pub total_vsz_mib: SampleStats,
    pub per_tenant_incremental_footprint_kib: SampleStats,
    pub per_tenant_amortized_footprint_kib: SampleStats,
    pub footprint_cli_crosscheck_kib: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeInventory {
    pub node_version: Option<String>,
    pub bun_version: Option<String>,
    pub deno_version: Option<String>,
    pub footprint_metric_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassARaceReport {
    pub isolation_class: String,
    pub disclosure: String,
    pub tenants: usize,
    pub measured_rounds: usize,
    pub warmup_rounds_excluded: usize,
    pub schedule_pattern: String,
    pub oracle_aggregate_hash_hex: String,
    pub runtimes: RuntimeInventory,
    pub participants: Vec<ClassAParticipantSummary>,
    pub paired_comparisons: Vec<PairedComparison>,
    pub raw_trials: Vec<ClassATrialRow>,
}

/// POSIX dynamic library wrapper (`dlopen`/`dlsym`/`dlclose`) for Tier S1 `vuroc` AOT `.dylib`/`.so`.
pub struct TierS1KernelLib {
    handle: *mut std::ffi::c_void,
    kernel_fn: unsafe extern "C" fn(*const u8, u32) -> u32,
}

#[cfg(unix)]
mod dlfcn {
    use std::ffi::{c_char, c_int, c_void};
    pub const RTLD_NOW: c_int = 0x2;
    extern "C" {
        pub fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub fn dlclose(handle: *mut c_void) -> c_int;
        pub fn dlerror() -> *const c_char;
    }
}

impl TierS1KernelLib {
    pub fn load(path: &Path) -> Result<Self, String> {
        let c_path = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| "dylib path contains NUL".to_string())?;
        let handle = unsafe { dlfcn::dlopen(c_path.as_ptr(), dlfcn::RTLD_NOW) };
        if handle.is_null() {
            let msg = unsafe {
                let e = dlfcn::dlerror();
                if e.is_null() {
                    "unknown dlopen error".to_string()
                } else {
                    CStr::from_ptr(e).to_string_lossy().into_owned()
                }
            };
            return Err(format!("dlopen({}) failed: {msg}", path.display()));
        }
        let sym = CString::new("vuro_s1_tenant_kernel").unwrap();
        let raw_fn = unsafe { dlfcn::dlsym(handle, sym.as_ptr()) };
        if raw_fn.is_null() {
            unsafe { dlfcn::dlclose(handle) };
            return Err("dlsym(vuro_s1_tenant_kernel) returned NULL".into());
        }
        let kernel_fn: unsafe extern "C" fn(*const u8, u32) -> u32 =
            unsafe { std::mem::transmute(raw_fn) };
        Ok(Self { handle, kernel_fn })
    }

    pub fn invoke(&self, bytes: &[u8]) -> u32 {
        unsafe { (self.kernel_fn)(bytes.as_ptr(), bytes.len() as u32) }
    }
}

impl Drop for TierS1KernelLib {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { dlfcn::dlclose(self.handle) };
        }
    }
}

/// Live isolated Tier S1 tenant context owning Ring-0 `VirtualCage` (`PROT_NONE` guard pages),
/// out-of-band `RegionMeta`, `VuroStackGuard`, `SandboxQuota`, `ExternalBufferLease`, and
/// generational `TaggedHandleTable`.
#[allow(dead_code)]
pub struct TierS1Tenant {
    pub tenant_id: usize,
    pub cage: VirtualCage,
    pub region: CageRegion,
    pub payload_len: usize,
    pub guard: VuroStackGuard,
    pub quota: SandboxQuota,
    pub lease: ExternalBufferLease,
    pub handles: TaggedHandleTable<u32>,
    pub result_handle: Option<TaggedHandle>,
    pub last_digest: u32,
}

impl TierS1Tenant {
    pub fn spawn(tenant_id: usize, payload: &[u8]) -> Result<Self, String> {
        let quota = SandboxQuota::new(MAX_TENANT_MEMORY_BYTES, MAX_TENANT_MEMORY_BYTES)
            .map_err(|e| format!("SandboxQuota init failed: {e:?}"))?;
        let mut cage = VirtualCage::new(16 * 1024, 1)
            .map_err(|e| format!("VirtualCage::new failed: {e:?}"))?;
        let region = cage
            .alloc_region(payload.len().max(1))
            .map_err(|e| format!("VirtualCage::alloc_region failed: {e:?}"))?;
        let meta = cage
            .region_meta(region)
            .map_err(|e| format!("VirtualCage::region_meta failed: {e:?}"))?;
        quota
            .try_reserve(meta.mapped_len)
            .map_err(|e| format!("SandboxQuota::try_reserve failed: {e:?}"))?;
        {
            let dst = cage
                .checked_slice_mut(region, 0, payload.len())
                .map_err(|e| format!("VirtualCage::checked_slice_mut failed: {e:?}"))?;
            dst.copy_from_slice(payload);
        }
        Ok(Self {
            tenant_id,
            cage,
            region,
            payload_len: payload.len(),
            guard: VuroStackGuard::new(0x1000),
            quota,
            lease: ExternalBufferLease::new_attached(payload.len()),
            handles: TaggedHandleTable::new(),
            result_handle: None,
            last_digest: 0,
        })
    }

    pub fn execute(&mut self, kernel: &TierS1KernelLib) -> Result<u32, String> {
        let tok = self
            .lease
            .acquire_lease()
            .map_err(|e| format!("lease acquire failed: {e:?}"))?;
        let slice = self
            .cage
            .checked_slice(self.region, 0, self.payload_len)
            .map_err(|e| format!("checked_slice failed: {e:?}"))?;
        let digest = kernel.invoke(slice);
        self.lease
            .release_lease(tok)
            .map_err(|e| format!("lease release failed: {e:?}"))?;
        let h = self
            .handles
            .alloc(digest, 1)
            .map_err(|e| format!("handle alloc failed: {e:?}"))?;
        let stored = *self
            .handles
            .get(h, TagRange::exact(1))
            .map_err(|e| format!("handle verify failed: {e:?}"))?;
        self.result_handle = Some(h);
        self.last_digest = stored;
        Ok(stored)
    }
}

/// Fresh-process worker entry for `--worker-class-a <tier-s1|tier-s2>`.
/// Implements the exact 2-stage `BASELINE_READY -> GO -> TENANTS_READY -> DONE` handshake.
pub fn run_class_a_worker(
    mode: &str,
    tenants: usize,
    artifact_path: &Path,
    vrb2_path: Option<&Path>,
) -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut stdout = std::io::stdout();

    match mode {
        "tier-s1" => {
            let kernel = TierS1KernelLib::load(artifact_path)?;
            writeln!(stdout, "BASELINE_READY").map_err(|e| e.to_string())?;
            stdout.flush().map_err(|e| e.to_string())?;
            wait_for_line(&mut reader, "GO")?;

            let t0 = Instant::now();
            let mut live_tenants: Vec<TierS1Tenant> = Vec::with_capacity(tenants);
            let mut digests: Vec<u32> = Vec::with_capacity(tenants);
            for tid in 0..tenants {
                let payload = tenant_payload(tid);
                let mut t = TierS1Tenant::spawn(tid, &payload)?;
                let d = t.execute(&kernel)?;
                digests.push(d);
                live_tenants.push(t);
            }
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let agg = format!("{:016x}", fold_tenant_digests(&digests));
            writeln!(stdout, "TENANTS_READY {:.4} {} {}", elapsed_ms, live_tenants.len(), agg)
                .map_err(|e| e.to_string())?;
            stdout.flush().map_err(|e| e.to_string())?;
            wait_for_line(&mut reader, "DONE")?;
            std::hint::black_box(&live_tenants);
            drop(live_tenants);
            Ok(())
        }
        "tier-s2" => {
            let vrb2_p = vrb2_path.ok_or_else(|| "tier-s2 requires --vrb2 <path>".to_string())?;
            let vrb2_bytes = fs::read(vrb2_p).map_err(|e| format!("read vrb2: {e}"))?;
            let cwasm_bytes = fs::read(artifact_path).map_err(|e| format!("read cwasm: {e}"))?;
            let verified = unpack_and_verify_vrb2(&vrb2_bytes).map_err(|e| e.to_string())?;
            let aot = AotVrb2Artifact {
                vrb2_sha256_hex: verified.sha256_hex,
                capability_mask: verified.capability_mask,
                manifest_json: verified.manifest_json,
                wasm_bytes_len: verified.wasm_bytes.len(),
                cwasm_sha256: sha256(&cwasm_bytes),
                cwasm_bytes,
                precompile_us: 0,
            };
            let host = WasmtimeSandboxHost::new().map_err(|e| e.to_string())?;
            let gate = CapabilityGate::strict_pure();
            let limits = SandboxLimits::default()
                .with_fuel(DEFAULT_FUEL_BUDGET)
                .with_max_memory_bytes(MAX_TENANT_MEMORY_BYTES);

            writeln!(stdout, "BASELINE_READY").map_err(|e| e.to_string())?;
            stdout.flush().map_err(|e| e.to_string())?;
            wait_for_line(&mut reader, "GO")?;

            let t0 = Instant::now();
            let mut live_instances: Vec<SandboxInstance> = Vec::with_capacity(tenants);
            let mut digests: Vec<u32> = Vec::with_capacity(tenants);
            for tid in 0..tenants {
                let mut inst = host
                    .instantiate_aot(&aot, &gate, limits)
                    .map_err(|e| format!("wasmtime instantiate_aot tenant {tid}: {e}"))?;
                let payload = tenant_payload(tid);
                let rec = inst
                    .call_u32_with_buffer("tenant_kernel", &payload)
                    .map_err(|e| format!("wasmtime call tenant {tid}: {e}"))?;
                digests.push(rec.value);
                live_instances.push(inst);
            }
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let agg = format!("{:016x}", fold_tenant_digests(&digests));
            writeln!(
                stdout,
                "TENANTS_READY {:.4} {} {}",
                elapsed_ms,
                live_instances.len(),
                agg
            )
            .map_err(|e| e.to_string())?;
            stdout.flush().map_err(|e| e.to_string())?;
            wait_for_line(&mut reader, "DONE")?;
            std::hint::black_box(&live_instances);
            drop(live_instances);
            Ok(())
        }
        other => Err(format!("unknown --worker-class-a mode `{other}`")),
    }
}

fn wait_for_line<R: BufRead>(reader: &mut R, expected: &str) -> Result<(), String> {
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("stdin read failed: {e}"))?;
    if line.trim() != expected {
        return Err(format!("expected `{expected}` on stdin, got `{}`", line.trim()));
    }
    Ok(())
}

pub fn detect_runtimes() -> RuntimeInventory {
    RuntimeInventory {
        node_version: probe_version("node", &["--version"]),
        bun_version: probe_version("bun", &["--version"]),
        deno_version: probe_version("deno", &["--version"]),
        footprint_metric_label: footprint_metric_label().to_string(),
    }
}

fn probe_version(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

/// Runs the full equalized Class A 100-sandbox ABBA/BAAB interleaved fresh-process race.
pub fn run_class_a_race(
    artifacts: &CompiledHero2Artifacts,
    oracle: &OracleExpectations,
    self_exe: &Path,
    tenants: usize,
    rounds: usize,
) -> Result<ClassARaceReport, String> {
    let runtimes = detect_runtimes();
    let js_script_path = artifacts.work_dir.join("hero2_js_harness.cjs");
    fs::write(&js_script_path, build_js_harness_source()).map_err(|e| format!("write js: {e}"))?;

    let mut active: Vec<ClassAParticipantKind> = vec![
        ClassAParticipantKind::TierS1VirtualCage,
        ClassAParticipantKind::TierS2WasmtimeAot,
    ];
    if runtimes.node_version.is_some() {
        active.push(ClassAParticipantKind::NodeV8WorkerIsolates);
        active.push(ClassAParticipantKind::NodeV8VmContexts);
    }
    if runtimes.bun_version.is_some() {
        active.push(ClassAParticipantKind::BunJscWorkerIsolates);
        active.push(ClassAParticipantKind::BunJscVmContexts);
    }

    // 1 recorded & excluded warmup round across all active participants.
    for &p in &active {
        let _ = run_single_class_a_trial(
            p,
            0,
            "WARMUP",
            tenants,
            artifacts,
            oracle,
            self_exe,
            &js_script_path,
            false,
        )?;
    }

    let schedule = abba_baab_schedule(rounds, active.len());
    let mut raw_trials: Vec<ClassATrialRow> = Vec::with_capacity(rounds * active.len());
    for (round_idx, (block_label, order)) in schedule.iter().enumerate() {
        for &p_idx in order {
            let p = active[p_idx];
            let do_cli_crosscheck = round_idx == 0;
            let row = run_single_class_a_trial(
                p,
                round_idx + 1,
                block_label,
                tenants,
                artifacts,
                oracle,
                self_exe,
                &js_script_path,
                do_cli_crosscheck,
            )?;
            raw_trials.push(row);
        }
    }

    let mut participants: Vec<ClassAParticipantSummary> = Vec::with_capacity(active.len());
    for &p in &active {
        let rows: Vec<&ClassATrialRow> = raw_trials
            .iter()
            .filter(|r| r.participant_id == p.id())
            .collect();
        let lat: Vec<f64> = rows.iter().map(|r| r.spawn_and_exec_ms).collect();
        let fp_mib: Vec<f64> = rows.iter().map(|r| r.live_footprint_kib as f64 / 1024.0).collect();
        let rss_mib: Vec<f64> = rows.iter().map(|r| r.live_rss_kib as f64 / 1024.0).collect();
        let vsz_mib: Vec<f64> = rows.iter().map(|r| r.live_vsz_kib as f64 / 1024.0).collect();
        let inc_kib: Vec<f64> = rows.iter().map(|r| r.per_tenant_incremental_footprint_kib).collect();
        let amo_kib: Vec<f64> = rows.iter().map(|r| r.per_tenant_amortized_footprint_kib).collect();
        let cli_check = rows.iter().find_map(|r| r.footprint_cli_crosscheck_kib);
        let all_exact = rows.iter().all(|r| {
            r.tenants_verified == tenants && r.aggregate_hash_hex == oracle.aggregate_hash_hex
        });
        participants.push(ClassAParticipantSummary {
            participant_id: p.id().to_string(),
            display_name: p.display_name().to_string(),
            threat_model: p.threat_model().to_string(),
            isolation_class: "Class A (In-Process / Same-Process)".to_string(),
            tenants,
            rounds: rows.len(),
            bit_exact_oracle_verified: all_exact,
            spawn_and_exec_ms: summarize(&lat),
            total_footprint_mib: summarize(&fp_mib),
            total_rss_mib: summarize(&rss_mib),
            total_vsz_mib: summarize(&vsz_mib),
            per_tenant_incremental_footprint_kib: summarize(&inc_kib),
            per_tenant_amortized_footprint_kib: summarize(&amo_kib),
            footprint_cli_crosscheck_kib: cli_check,
        });
    }

    let mut paired_comparisons = Vec::new();
    let pairs: &[(&str, &str)] = &[
        ("node_v8_worker_isolates", "vuro_tier_s1_virtual_cage"),
        ("node_v8_worker_isolates", "vuro_tier_s2_wasmtime_aot"),
        ("bun_jsc_worker_isolates", "vuro_tier_s1_virtual_cage"),
        ("bun_jsc_worker_isolates", "vuro_tier_s2_wasmtime_aot"),
        ("node_v8_vm_contexts", "vuro_tier_s1_virtual_cage"),
        ("bun_jsc_vm_contexts", "vuro_tier_s1_virtual_cage"),
    ];
    for &(base_id, cand_id) in pairs {
        let base_rows = collect_ordered_rows(&raw_trials, base_id);
        let cand_rows = collect_ordered_rows(&raw_trials, cand_id);
        if base_rows.len() == rounds && cand_rows.len() == rounds {
            let b_fp: Vec<f64> = base_rows.iter().map(|r| r.live_footprint_kib as f64 / 1024.0).collect();
            let c_fp: Vec<f64> = cand_rows.iter().map(|r| r.live_footprint_kib as f64 / 1024.0).collect();
            paired_comparisons.push(paired_compare(
                base_id,
                cand_id,
                "total_footprint_mib",
                &b_fp,
                &c_fp,
            ));
            let b_lat: Vec<f64> = base_rows.iter().map(|r| r.spawn_and_exec_ms).collect();
            let c_lat: Vec<f64> = cand_rows.iter().map(|r| r.spawn_and_exec_ms).collect();
            paired_comparisons.push(paired_compare(
                base_id,
                cand_id,
                "spawn_and_exec_ms",
                &b_lat,
                &c_lat,
            ));
        }
    }

    Ok(ClassARaceReport {
        isolation_class: "Class A (In-Process / Same-Process Multi-Tenant)".to_string(),
        disclosure: CLASS_A_ISOLATION_DISCLOSURE.to_string(),
        tenants,
        measured_rounds: rounds,
        warmup_rounds_excluded: 1,
        schedule_pattern: "ABBA/BAAB interleaved fresh-process".to_string(),
        oracle_aggregate_hash_hex: oracle.aggregate_hash_hex.clone(),
        runtimes,
        participants,
        paired_comparisons,
        raw_trials,
    })
}

fn collect_ordered_rows<'a>(rows: &'a [ClassATrialRow], id: &str) -> Vec<&'a ClassATrialRow> {
    let mut matched: Vec<&'a ClassATrialRow> =
        rows.iter().filter(|r| r.participant_id == id).collect();
    matched.sort_by_key(|r| r.round);
    matched
}

#[allow(clippy::too_many_arguments)]
pub fn run_single_class_a_trial(
    kind: ClassAParticipantKind,
    round: usize,
    schedule_block: &str,
    tenants: usize,
    artifacts: &CompiledHero2Artifacts,
    oracle: &OracleExpectations,
    self_exe: &Path,
    js_script_path: &Path,
    cli_crosscheck: bool,
) -> Result<ClassATrialRow, String> {
    let mut cmd = match kind {
        ClassAParticipantKind::TierS1VirtualCage => {
            let mut c = Command::new(self_exe);
            c.args(["--worker-class-a", "tier-s1", "--tenants", &tenants.to_string(), "--artifact"])
                .arg(&artifacts.tier_s1_dylib_path);
            c
        }
        ClassAParticipantKind::TierS2WasmtimeAot => {
            let mut c = Command::new(self_exe);
            c.args(["--worker-class-a", "tier-s2", "--tenants", &tenants.to_string(), "--artifact"])
                .arg(&artifacts.tier_s2_cwasm_path)
                .arg("--vrb2")
                .arg(artifacts.work_dir.join("tenant_kernel.vrb2"));
            c
        }
        ClassAParticipantKind::NodeV8WorkerIsolates => {
            let mut c = Command::new("node");
            c.arg(js_script_path).args(["workers", &tenants.to_string()]);
            c
        }
        ClassAParticipantKind::NodeV8VmContexts => {
            let mut c = Command::new("node");
            c.arg(js_script_path).args(["vm", &tenants.to_string()]);
            c
        }
        ClassAParticipantKind::BunJscWorkerIsolates => {
            let mut c = Command::new("bun");
            c.arg(js_script_path).args(["workers", &tenants.to_string()]);
            c
        }
        ClassAParticipantKind::BunJscVmContexts => {
            let mut c = Command::new("bun");
            c.arg(js_script_path).args(["vm", &tenants.to_string()]);
            c
        }
    };

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", kind.id()))?;
    let pid = child.id();
    let mut child_stdin = child.stdin.take().ok_or("missing child stdin")?;
    let child_stdout = child.stdout.take().ok_or("missing child stdout")?;
    let mut reader = BufReader::new(child_stdout);

    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("{} baseline read failed: {e}", kind.id()))?;
    if line.trim() != "BASELINE_READY" {
        let out = child.wait_with_output().ok();
        let err_s = out
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .unwrap_or_default();
        return Err(format!(
            "{} expected BASELINE_READY, got `{}` (stderr: {})",
            kind.id(),
            line.trim(),
            err_s
        ));
    }

    let baseline: MemSample = sample_pid_memory(pid)?;

    writeln!(child_stdin, "GO").map_err(|e| format!("{} write GO: {e}", kind.id()))?;
    child_stdin.flush().map_err(|e| e.to_string())?;

    line.clear();
    reader
        .read_line(&mut line)
        .map_err(|e| format!("{} TENANTS_READY read failed: {e}", kind.id()))?;
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() != 4 || parts[0] != "TENANTS_READY" {
        let _ = writeln!(child_stdin, "DONE");
        let out = child.wait_with_output().ok();
        let err_s = out
            .map(|o| String::from_utf8_lossy(&o.stderr).into_owned())
            .unwrap_or_default();
        return Err(format!(
            "{} unexpected TENANTS_READY line `{}` (stderr: {})",
            kind.id(),
            line.trim(),
            err_s
        ));
    }
    let spawn_and_exec_ms: f64 = parts[1].parse().map_err(|e| format!("bad ms: {e}"))?;
    let tenants_verified: usize = parts[2].parse().map_err(|e| format!("bad count: {e}"))?;
    let aggregate_hash_hex = parts[3].to_string();

    let live: MemSample = sample_pid_memory(pid)?;
    let cli_check = if cli_crosscheck {
        cross_check_macos_footprint_cli(pid)
    } else {
        None
    };

    let _ = writeln!(child_stdin, "DONE");
    let _ = child_stdin.flush();
    drop(child_stdin);
    let status = child
        .wait()
        .map_err(|e| format!("{} wait failed: {e}", kind.id()))?;
    if !status.success() {
        return Err(format!("{} exited non-zero: {:?}", kind.id(), status.code()));
    }
    if tenants_verified != tenants {
        return Err(format!(
            "{} verified {tenants_verified}/{tenants} tenants",
            kind.id()
        ));
    }
    if aggregate_hash_hex != oracle.aggregate_hash_hex {
        return Err(format!(
            "{} bit-exact oracle mismatch: got {} != expected {}",
            kind.id(),
            aggregate_hash_hex,
            oracle.aggregate_hash_hex
        ));
    }

    let inc_fp_kib = live.footprint_kib.saturating_sub(baseline.footprint_kib);
    Ok(ClassATrialRow {
        round,
        schedule_block: schedule_block.to_string(),
        participant_id: kind.id().to_string(),
        tenants_verified,
        aggregate_hash_hex,
        spawn_and_exec_ms,
        baseline_footprint_kib: baseline.footprint_kib,
        baseline_rss_kib: baseline.rss_kib,
        baseline_vsz_kib: baseline.vsz_kib,
        live_footprint_kib: live.footprint_kib,
        live_rss_kib: live.rss_kib,
        live_vsz_kib: live.vsz_kib,
        incremental_footprint_kib: inc_fp_kib,
        per_tenant_incremental_footprint_kib: inc_fp_kib as f64 / tenants as f64,
        per_tenant_amortized_footprint_kib: live.footprint_kib as f64 / tenants as f64,
        footprint_cli_crosscheck_kib: cli_check,
    })
}

/// Generates the shared Node.js & Bun CommonJS harness implementing the exact 2-stage handshake
/// and bit-exact `tenantKernel` over `N` live `worker_threads` Isolates OR `N` live `vm.Context`s.
pub fn build_js_harness_source() -> String {
    format!(
        r#"'use strict';
const readline = require('node:readline');
const vm = require('node:vm');
const {{ Worker }} = require('node:worker_threads');

const mode = process.argv[2] || 'workers';
const tenants = parseInt(process.argv[3] || '100', 10);

{kernel_fn}

function tenantPayloadBytes(tid) {{
  const s = `{{"tenant":"t${{String(tid).padStart(3, '0')}}","slot":${{tid}},"region":"edge-${{tid % 4}}","quota_mib":4,"active":true,"weights":[${{(tid * 7 + 3) % 97}},${{(tid * 13 + 5) % 89}},${{(tid * 17 + 11) % 83}},${{(tid * 23 + 19) % 79}}]}}`;
  return Buffer.from(s, 'utf8');
}}

function foldDigestsHex(digests) {{
  let acc = 0xcbf29ce484222325n;
  const prime = 0x00000100000001b3n;
  const mask64 = 0xffffffffffffffffn;
  for (let idx = 0; idx < digests.length; idx++) {{
    acc = (acc ^ (BigInt(digests[idx] >>> 0) ^ (BigInt(idx) << 32n))) & mask64;
    acc = (acc * prime) & mask64;
  }}
  return acc.toString(16).padStart(16, '0');
}}

const workerCode = `
const {{ parentPort, workerData }} = require('node:worker_threads');
{kernel_fn}
const payload = new Uint8Array(workerData.payload);
const digest = tenantKernel(payload);
const liveTenantState = {{ tenantId: workerData.tid, payload, digest }};
parentPort.postMessage({{ tid: workerData.tid, digest }});
const keepAlive = setInterval(() => {{ if (liveTenantState.digest === -1) clearInterval(keepAlive); }}, 60000);
`;

const rl = readline.createInterface({{ input: process.stdin, crlfDelay: Infinity }});
let liveHold = [];

async function runTenants() {{
  const t0 = performance.now();
  const digests = new Array(tenants);
  if (mode === 'vm') {{
    const script = new vm.Script(`{kernel_fn}\n__result = tenantKernel(__payload);`);
    for (let tid = 0; tid < tenants; tid++) {{
      const payload = tenantPayloadBytes(tid);
      const ctx = vm.createContext({{ __payload: payload, __result: 0, Math, Uint32Array }});
      script.runInContext(ctx);
      digests[tid] = ctx.__result >>> 0;
      liveHold.push(ctx);
    }}
  }} else {{
    const isBun = typeof Bun !== 'undefined';
    await new Promise((resolve, reject) => {{
      let done = 0;
      for (let tid = 0; tid < tenants; tid++) {{
        const payload = tenantPayloadBytes(tid);
        const opts = {{ eval: true, workerData: {{ tid, payload }} }};
        if (!isBun) {{
          opts.resourceLimits = {{ maxOldGenerationSizeMb: 16, maxYoungGenerationSizeMb: 4 }};
        }}
        const w = new Worker(workerCode, opts);
        w.on('message', (msg) => {{
          digests[msg.tid] = msg.digest >>> 0;
          done++;
          if (done === tenants) resolve();
        }});
        w.on('error', reject);
        liveHold.push(w);
      }}
    }});
  }}
  const dt = performance.now() - t0;
  const agg = foldDigestsHex(digests);
  process.stdout.write(`TENANTS_READY ${{dt.toFixed(4)}} ${{liveHold.length}} ${{agg}}\n`);
}}

process.stdout.write('BASELINE_READY\n');
rl.on('line', (line) => {{
  const cmd = line.trim();
  if (cmd === 'GO') {{
    runTenants().catch((e) => {{
      process.stderr.write(String(e) + '\n');
      process.exit(1);
    }});
  }} else if (cmd === 'DONE') {{
    rl.close();
    if (mode === 'workers') {{
      Promise.all(liveHold.map((w) => w.terminate())).finally(() => process.exit(0));
    }} else {{
      process.exit(0);
    }}
  }}
}});
"#,
        kernel_fn = JS_TENANT_KERNEL_FN
    )
}
