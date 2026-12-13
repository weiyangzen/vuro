// SPDX-License-Identifier: Apache-2.0
//! Cross-OS kernel memory instrumentation reporting ALL THREE metrics honestly:
//! - `footprint_kib`: macOS kernel `phys_footprint` (`proc_pid_rusage(RUSAGE_INFO_V2)`) — Apple's
//!   kernel counterpart to Linux PSS — or Linux `/proc/<pid>/smaps_rollup` `Pss:` KiB.
//! - `rss_kib`: resident set size in KiB (`ri_resident_size` / `ps -o rss=` / `VmRSS:`).
//! - `vsz_kib`: virtual address space reservation in KiB (`ps -o vsz=` / `VmSize:`).
//!
//! All MiB conversions divide strictly by `1024.0` (binary MiB), never `1000.0`.

use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemSample {
    pub pid: u32,
    pub footprint_kib: u64,
    pub rss_kib: u64,
    pub vsz_kib: u64,
    pub footprint_metric_label: String,
    pub host_os: String,
}

impl MemSample {
    pub fn footprint_mib(&self) -> f64 {
        self.footprint_kib as f64 / 1024.0
    }
    pub fn rss_mib(&self) -> f64 {
        self.rss_kib as f64 / 1024.0
    }
    pub fn vsz_mib(&self) -> f64 {
        self.vsz_kib as f64 / 1024.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AggregateMemSample {
    pub pid_count: usize,
    pub footprint_kib: u64,
    pub rss_kib: u64,
    pub vsz_kib: u64,
    pub footprint_mib: f64,
    pub rss_mib: f64,
    pub vsz_mib: f64,
    pub footprint_metric_label: String,
}

/// Honest OS-specific label for the footprint column (never falsely calling macOS RSS "PSS").
pub fn footprint_metric_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos_phys_footprint_kib (kernel RUSAGE_INFO_V2; macOS counterpart to Linux PSS)"
    }
    #[cfg(target_os = "linux")]
    {
        "linux_smaps_rollup_pss_kib"
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        "posix_ps_rss_fallback_kib"
    }
}

#[cfg(target_os = "macos")]
mod darwin_rusage {
    const RUSAGE_INFO_V2: i32 = 2;

    /// Exact ABI layout of `struct rusage_info_v2` from `<sys/resource.h>` (160 bytes).
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct RusageInfoV2 {
        pub ri_uuid: [u8; 16],
        pub ri_user_time: u64,
        pub ri_system_time: u64,
        pub ri_pkg_idle_wkups: u64,
        pub ri_interrupt_wkups: u64,
        pub ri_pageins: u64,
        pub ri_wired_size: u64,
        pub ri_resident_size: u64,
        pub ri_phys_footprint: u64,
        pub ri_proc_start_abstime: u64,
        pub ri_proc_exit_abstime: u64,
        pub ri_child_user_time: u64,
        pub ri_child_system_time: u64,
        pub ri_child_pkg_idle_wkups: u64,
        pub ri_child_interrupt_wkups: u64,
        pub ri_child_pageins: u64,
        pub ri_child_elapsed_abstime: u64,
        pub ri_diskio_bytesread: u64,
        pub ri_diskio_byteswritten: u64,
    }

    extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV2) -> i32;
    }

    /// Queries macOS kernel `(phys_footprint_bytes, resident_size_bytes)` via `libproc`.
    pub fn query_phys_footprint_and_rss(pid: u32) -> Result<(u64, u64), String> {
        let mut info = RusageInfoV2 {
            ri_uuid: [0; 16],
            ri_user_time: 0,
            ri_system_time: 0,
            ri_pkg_idle_wkups: 0,
            ri_interrupt_wkups: 0,
            ri_pageins: 0,
            ri_wired_size: 0,
            ri_resident_size: 0,
            ri_phys_footprint: 0,
            ri_proc_start_abstime: 0,
            ri_proc_exit_abstime: 0,
            ri_child_user_time: 0,
            ri_child_system_time: 0,
            ri_child_pkg_idle_wkups: 0,
            ri_child_interrupt_wkups: 0,
            ri_child_pageins: 0,
            ri_child_elapsed_abstime: 0,
            ri_diskio_bytesread: 0,
            ri_diskio_byteswritten: 0,
        };
        let rc = unsafe { proc_pid_rusage(pid as i32, RUSAGE_INFO_V2, &mut info as *mut RusageInfoV2) };
        if rc != 0 {
            return Err(format!(
                "proc_pid_rusage(pid={}, RUSAGE_INFO_V2) failed: rc={} errno={:?}",
                pid,
                rc,
                std::io::Error::last_os_error()
            ));
        }
        Ok((info.ri_phys_footprint, info.ri_resident_size))
    }
}

/// Samples `(rss_kib, vsz_kib)` for one or more PIDs via POSIX `ps -o pid=,rss=,vsz= -p <pids>`.
pub fn query_ps_rss_vsz(pids: &[u32]) -> Result<Vec<(u32, u64, u64)>, String> {
    if pids.is_empty() {
        return Ok(Vec::new());
    }
    let joined = pids
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let out = Command::new("ps")
        .args(["-o", "pid=,rss=,vsz=", "-p", &joined])
        .output()
        .map_err(|e| format!("failed to run ps: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ps exited {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::with_capacity(pids.len());
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 {
            let pid = parts[0].parse::<u32>().map_err(|e| format!("bad ps pid: {e}"))?;
            let rss = parts[1].parse::<u64>().map_err(|e| format!("bad ps rss: {e}"))?;
            let vsz = parts[2].parse::<u64>().map_err(|e| format!("bad ps vsz: {e}"))?;
            rows.push((pid, rss, vsz));
        }
    }
    Ok(rows)
}

#[cfg(target_os = "linux")]
fn parse_proc_kib(content: &str, prefix: &str) -> Option<u64> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix(prefix) {
            return rest.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

/// Samples live OS memory metrics (`phys_footprint`/`PSS`, `RSS`, `VSZ`) for a running PID.
pub fn sample_pid_memory(pid: u32) -> Result<MemSample, String> {
    #[cfg(target_os = "macos")]
    {
        let (fp_bytes, rss_bytes) = darwin_rusage::query_phys_footprint_and_rss(pid)?;
        let ps_rows = query_ps_rss_vsz(&[pid])?;
        let (ps_rss_kib, vsz_kib) = ps_rows
            .into_iter()
            .find(|(p, _, _)| *p == pid)
            .map(|(_, r, v)| (r, v))
            .ok_or_else(|| format!("ps did not return live row for pid {pid}"))?;
        let rss_kib = if rss_bytes > 0 { rss_bytes / 1024 } else { ps_rss_kib };
        let footprint_kib = fp_bytes / 1024;
        Ok(MemSample {
            pid,
            footprint_kib,
            rss_kib,
            vsz_kib,
            footprint_metric_label: footprint_metric_label().to_string(),
            host_os: "macos".to_string(),
        })
    }

    #[cfg(target_os = "linux")]
    {
        let smaps = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))
            .map_err(|e| format!("failed to read /proc/{pid}/smaps_rollup: {e}"))?;
        let status = std::fs::read_to_string(format!("/proc/{pid}/status"))
            .map_err(|e| format!("failed to read /proc/{pid}/status: {e}"))?;
        let pss_kib = parse_proc_kib(&smaps, "Pss:")
            .ok_or_else(|| format!("missing Pss: in /proc/{pid}/smaps_rollup"))?;
        let rss_kib = parse_proc_kib(&status, "VmRSS:")
            .ok_or_else(|| format!("missing VmRSS: in /proc/{pid}/status"))?;
        let vsz_kib = parse_proc_kib(&status, "VmSize:")
            .ok_or_else(|| format!("missing VmSize: in /proc/{pid}/status"))?;
        Ok(MemSample {
            pid,
            footprint_kib: pss_kib,
            rss_kib,
            vsz_kib,
            footprint_metric_label: footprint_metric_label().to_string(),
            host_os: "linux".to_string(),
        })
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let ps_rows = query_ps_rss_vsz(&[pid])?;
        let (_, rss_kib, vsz_kib) = ps_rows
            .into_iter()
            .find(|(p, _, _)| *p == pid)
            .ok_or_else(|| format!("ps did not return live row for pid {pid}"))?;
        Ok(MemSample {
            pid,
            footprint_kib: rss_kib,
            rss_kib,
            vsz_kib,
            footprint_metric_label: footprint_metric_label().to_string(),
            host_os: std::env::consts::OS.to_string(),
        })
    }
}

/// Aggregates live OS memory metrics across a set of simultaneously resident worker PIDs.
pub fn sample_pids_aggregate(pids: &[u32]) -> Result<AggregateMemSample, String> {
    if pids.is_empty() {
        return Err("cannot sample aggregate memory for 0 PIDs".into());
    }
    #[cfg(target_os = "macos")]
    {
        let ps_rows = query_ps_rss_vsz(pids)?;
        if ps_rows.len() != pids.len() {
            return Err(format!(
                "expected {} live PIDs in ps output, observed {}",
                pids.len(),
                ps_rows.len()
            ));
        }
        let mut total_fp_kib = 0u64;
        let mut total_rss_kib = 0u64;
        let mut total_vsz_kib = 0u64;
        for (pid, ps_rss_kib, vsz_kib) in ps_rows {
            let (fp_b, rss_b) = darwin_rusage::query_phys_footprint_and_rss(pid)?;
            total_fp_kib = total_fp_kib.saturating_add(fp_b / 1024);
            total_rss_kib = total_rss_kib.saturating_add(if rss_b > 0 { rss_b / 1024 } else { ps_rss_kib });
            total_vsz_kib = total_vsz_kib.saturating_add(vsz_kib);
        }
        Ok(AggregateMemSample {
            pid_count: pids.len(),
            footprint_kib: total_fp_kib,
            rss_kib: total_rss_kib,
            vsz_kib: total_vsz_kib,
            footprint_mib: total_fp_kib as f64 / 1024.0,
            rss_mib: total_rss_kib as f64 / 1024.0,
            vsz_mib: total_vsz_kib as f64 / 1024.0,
            footprint_metric_label: footprint_metric_label().to_string(),
        })
    }

    #[cfg(not(target_os = "macos"))]
    {
        let mut total_fp_kib = 0u64;
        let mut total_rss_kib = 0u64;
        let mut total_vsz_kib = 0u64;
        for &pid in pids {
            let s = sample_pid_memory(pid)?;
            total_fp_kib = total_fp_kib.saturating_add(s.footprint_kib);
            total_rss_kib = total_rss_kib.saturating_add(s.rss_kib);
            total_vsz_kib = total_vsz_kib.saturating_add(s.vsz_kib);
        }
        Ok(AggregateMemSample {
            pid_count: pids.len(),
            footprint_kib: total_fp_kib,
            rss_kib: total_rss_kib,
            vsz_kib: total_vsz_kib,
            footprint_mib: total_fp_kib as f64 / 1024.0,
            rss_mib: total_rss_kib as f64 / 1024.0,
            vsz_mib: total_vsz_kib as f64 / 1024.0,
            footprint_metric_label: footprint_metric_label().to_string(),
        })
    }
}

/// Cross-checks `proc_pid_rusage` against macOS `/usr/bin/footprint -p <pid>` CLI output.
/// Returns parsed footprint in KiB when `/usr/bin/footprint` is present and readable.
#[cfg(target_os = "macos")]
pub fn cross_check_macos_footprint_cli(pid: u32) -> Option<u64> {
    let out = Command::new("/usr/bin/footprint")
        .args(["-p", &pid.to_string()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(idx) = line.find("Footprint:") {
            let after = line[idx + "Footprint:".len()..].trim();
            let mut toks = after.split_whitespace();
            let num: f64 = toks.next()?.parse().ok()?;
            let unit = toks.next()?;
            let kib = match unit {
                "B" => (num / 1024.0).round() as u64,
                "KB" | "KiB" => num.round() as u64,
                "MB" | "MiB" => (num * 1024.0).round() as u64,
                "GB" | "GiB" => (num * 1024.0 * 1024.0).round() as u64,
                _ => return None,
            };
            return Some(kib);
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
pub fn cross_check_macos_footprint_cli(_pid: u32) -> Option<u64> {
    None
}
