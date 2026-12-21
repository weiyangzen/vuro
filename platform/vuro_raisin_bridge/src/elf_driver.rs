// SPDX-License-Identifier: Apache-2.0
//! Direct `vuro-raisin-bridge -> raisin` Linux x86-64 ELF64 Compilation Driver (`VUR-Z-013`).
//!
//! Invokes the wired `raisin` zero-LLVM compiler directly to emit standalone x86-64 ELF64
//! binaries, passing `--lang-note VURO_V16_BRIDGE` when supported and auto-selecting
//! `RawSyscall` (`os::syscall*`) vs `OsBuiltin` hostcall lowering.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use linear_contract_checker::check_module;
use crate::hostcall_emit::HostcallMode;
use crate::lower::lower_hir_to_raisin_mir;
use crate::mir_ir::BridgeError;
use crate::mod_linker::link_vuro_file;
use crate::rsn_emit::{emit_raisin_rsn_with_options, EmitOptions};

pub const DEFAULT_RAISIN_BIN: &str =
    "/home/sansha/Github/raisin/targets/x86_backend/raisin_x86/target/release/raisin";
pub const DEFAULT_LANG_NOTE: &str = "VURO_V16_BRIDGE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaisinCapabilities {
    pub supports_lang_note: bool,
    pub supports_raw_syscalls: bool,
}

#[derive(Debug, Clone)]
pub struct ElfCompileOptions {
    pub include_dirs: Vec<PathBuf>,
    pub emit_rsn: Option<PathBuf>,
    pub emit_elf: Option<PathBuf>,
    pub raisin_bin: PathBuf,
    pub opt_level: String,
    pub lang_note: Option<String>,
    pub hostcall_mode: HostcallMode,
    pub main_entry: Option<String>,
}

impl Default for ElfCompileOptions {
    fn default() -> Self {
        let raisin_bin = std::env::var("RAISIN_BIN").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(DEFAULT_RAISIN_BIN));
        Self {
            include_dirs: Vec::new(), emit_rsn: None, emit_elf: None, raisin_bin,
            opt_level: "O2".into(), lang_note: Some(DEFAULT_LANG_NOTE.into()),
            hostcall_mode: HostcallMode::Auto, main_entry: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ElfBuildReceipt {
    pub rsn_source: String,
    pub rsn_bytes: usize,
    pub elf_bytes: usize,
    pub lang_note_applied: Option<String>,
    pub effective_hostcall_mode: HostcallMode,
    pub linked_modules: Vec<String>,
    pub rodata_strings: usize,
    pub async_machines: usize,
    pub extern_hostcalls: usize,
    pub bridge_us: u64,
    pub raisin_us: u64,
}

fn fresh_probe_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    std::env::temp_dir().join(format!("vuro_rsn_{tag}_{}_{ns}", std::process::id()))
}

/// Probe a `raisin` compiler binary to detect `--lang-note` and `os::syscall*` support.
pub fn probe_raisin_capabilities(raisin_bin: &Path) -> RaisinCapabilities {
    let none = RaisinCapabilities { supports_lang_note: false, supports_raw_syscalls: false };
    if !raisin_bin.is_file() { return none; }
    let dir = fresh_probe_dir("cap");
    if fs::create_dir_all(&dir).is_err() { return none; }
    let (probe_min, probe_out, probe_sys) = (dir.join("min.rsn"), dir.join("min.elf"), dir.join("sys.rsn"));
    let _ = fs::write(&probe_min, "module cap_probe;\n@verify(checked)\nfn main() -> u64 effect(pure) { return 0u64; }\n");
    let supports_lang_note = Command::new(raisin_bin)
        .args(["build"]).arg(&probe_min).args(["-o"]).arg(&probe_out).args(["--lang-note", DEFAULT_LANG_NOTE])
        .output().map(|o| o.status.success()).unwrap_or(false);
    let _ = fs::write(&probe_sys, "module sys_probe;\n@verify(checked)\nfn main() -> u64 effect(io) { let r: i64 = os::syscall0(39u64); return (r >= 0i64) as u64; }\n");
    let supports_raw_syscalls = Command::new(raisin_bin).args(["check"]).arg(&probe_sys)
        .output().map(|o| o.status.success()).unwrap_or(false);
    let _ = fs::remove_dir_all(&dir);
    RaisinCapabilities { supports_lang_note, supports_raw_syscalls }
}

/// Validate that `bytes` is a standalone little-endian ELF64 x86-64 binary (`EM_X86_64 = 62`).
pub fn verify_x86_elf64(bytes: &[u8]) -> Result<(), BridgeError> {
    if bytes.len() < 64 || &bytes[0..4] != b"\x7fELF" || bytes[4] != 2 || bytes[5] != 1 {
        return Err(BridgeError::RaisinToolchain("output is not a valid ELF64 binary".into()));
    }
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    if e_machine != 62 {
        return Err(BridgeError::RaisinToolchain(format!("expected EM_X86_64 (62), got e_machine={e_machine}")));
    }
    Ok(())
}

/// Invoke `raisin build` directly on `rsn_path` to produce a standalone x86-64 ELF64 binary.
pub fn compile_rsn_to_elf(
    rsn_path: &Path, out_elf: &Path, raisin_bin: &Path, opt_level: &str,
    lang_note: Option<&str>, caps: RaisinCapabilities,
) -> Result<(usize, Option<String>, u64), BridgeError> {
    if let Some(parent) = out_elf.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| BridgeError::RaisinToolchain(format!("mkdir {}: {e}", parent.display())))?;
        }
    }
    let mut cmd = Command::new(raisin_bin);
    cmd.args(["build"]).arg(rsn_path).args(["-o"]).arg(out_elf).args(["--opt", opt_level]);
    let applied_note = match (lang_note, caps.supports_lang_note) {
        (Some(tag), true) if !tag.is_empty() => { cmd.args(["--lang-note", tag]); Some(tag.to_string()) }
        _ => None,
    };
    let t0 = Instant::now();
    let out = cmd.output().map_err(|e| BridgeError::RaisinToolchain(format!("spawn {}: {e}", raisin_bin.display())))?;
    let elapsed_us = t0.elapsed().as_micros() as u64;
    if !out.status.success() {
        return Err(BridgeError::RaisinToolchain(format!(
            "raisin build failed ({}):\n{}\n{}", out.status,
            String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout)
        )));
    }
    let elf_bytes = fs::read(out_elf).map_err(|e| BridgeError::RaisinToolchain(format!("read {}: {e}", out_elf.display())))?;
    verify_x86_elf64(&elf_bytes)?;
    #[cfg(unix)]
    let _ = fs::set_permissions(out_elf, fs::Permissions::from_mode(0o755));
    Ok((elf_bytes.len(), applied_note, elapsed_us))
}

/// End-to-end compilation: multi-file `.vuro` DAG -> HIR -> RaisinMIR -> `.rsn` -> ELF64.
pub fn compile_vuro_project(entry_path: &Path, opts: &ElfCompileOptions) -> Result<ElfBuildReceipt, BridgeError> {
    let t0 = Instant::now();
    let caps = if opts.emit_elf.is_some() || opts.hostcall_mode == HostcallMode::Auto {
        probe_raisin_capabilities(&opts.raisin_bin)
    } else {
        RaisinCapabilities { supports_lang_note: false, supports_raw_syscalls: false }
    };
    let effective_mode = match opts.hostcall_mode {
        HostcallMode::Auto => if caps.supports_raw_syscalls { HostcallMode::RawSyscall } else { HostcallMode::OsBuiltin },
        other => other,
    };
    let linked = link_vuro_file(entry_path, &opts.include_dirs)?;
    let report = check_module(&linked.hir);
    let (mir, _) = lower_hir_to_raisin_mir(&linked.hir, Some(&report), &[])?;
    let rsn_source = emit_raisin_rsn_with_options(&linked.hir, &mir, &EmitOptions {
        main_entry: opts.main_entry.clone(), hostcall_mode: effective_mode,
    })?;
    let bridge_us = t0.elapsed().as_micros() as u64;

    let tmp_dir = if opts.emit_rsn.is_none() && opts.emit_elf.is_some() {
        let d = fresh_probe_dir("build");
        fs::create_dir_all(&d).map_err(|e| BridgeError::RaisinToolchain(format!("mkdir {}: {e}", d.display())))?;
        Some(d)
    } else { None };
    let rsn_path = if let Some(ref p) = opts.emit_rsn {
        if let Some(par) = p.parent() { if !par.as_os_str().is_empty() { fs::create_dir_all(par).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?; } }
        fs::write(p, &rsn_source).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?;
        Some(p.clone())
    } else if let Some(ref d) = tmp_dir {
        let p = d.join("bridge_out.rsn");
        fs::write(&p, &rsn_source).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?;
        Some(p)
    } else { None };

    let (elf_bytes, lang_note_applied, raisin_us) = if let Some(ref out_elf) = opts.emit_elf {
        let rp = rsn_path.as_ref().ok_or_else(|| BridgeError::RaisinToolchain("missing .rsn path".into()))?;
        compile_rsn_to_elf(rp, out_elf, &opts.raisin_bin, &opts.opt_level, opts.lang_note.as_deref(), caps)?
    } else { (0, None, 0) };
    if let Some(d) = tmp_dir { let _ = fs::remove_dir_all(&d); }

    Ok(ElfBuildReceipt {
        rsn_bytes: rsn_source.len(), rsn_source, elf_bytes, lang_note_applied,
        effective_hostcall_mode: effective_mode, linked_modules: linked.topo_order,
        rodata_strings: mir.rodata_utf8.len(), async_machines: linked.hir.async_fns.len(),
        extern_hostcalls: linked.hir.externs.len(), bridge_us, raisin_us,
    })
}
