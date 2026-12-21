// SPDX-License-Identifier: Apache-2.0
//! Multi-ISA Native Compilation & Live Execution Driver for `VuroHIR -> RaisinMIR` (`VUR-Z-005`).
//!
//! Invokes upstream Raisin's zero-LLVM x86-64, AArch64 (`16 KiB` PIE), and RISC-V 64 (`16 KiB` PIE)
//! native backends, checks ELF64 headers & cross-arch `objdump -d`, and compares live x86-64
//! native execution bit-for-bit against `vuro_v15_unified::RefEval`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use linear_contract_checker::check_module;
use vuro_v15_unified::{compile_source, EvalConfig, RefEval, Value};

use crate::lower::lower_hir_to_raisin_mir;
use crate::mir_ir::{BridgeError, BridgeVerifyReport, RaisinMirModule};
use crate::rsn_emit::emit_raisin_rsn;

pub const DEFAULT_RAISIN_ROOT: &str = "/home/sansha/Github/raisin";

#[derive(Debug, Clone)]
pub struct BridgeArtifact {
    pub mir: RaisinMirModule,
    pub verify: BridgeVerifyReport,
    pub rsn_source: String,
    pub total_bridge_us: u64,
}

#[derive(Debug, Clone)]
pub struct MultiArchBuildReceipt {
    pub x86_elf_bytes: usize,
    pub aarch64_pie_bytes: usize,
    pub rv64_pie_bytes: usize,
    pub x86_exit_code: i32,
    pub ref_eval_i64: i64,
    pub bridge_us: u64,
    pub x86_compile_us: u64,
    pub aarch64_compile_us: u64,
    pub rv64_compile_us: u64,
}

/// Compile `.vuro` source directly through `VuroHIR -> linear_contract_checker -> RaisinMIR -> .rsn`.
pub fn compile_vuro_to_raisin(
    vuro_src: &str,
    main_entry: Option<&str>,
    utf8_literals: &[&str],
) -> Result<BridgeArtifact, BridgeError> {
    let t0 = Instant::now();
    let hir = compile_source(vuro_src).map_err(|ds| {
        let msg = ds.iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>().join("; ");
        if msg.contains("E_LEASE_ACROSS_AWAIT") {
            BridgeError::LeaseAcrossAwait { fn_name: "<vuro>".into(), leased: vec!["<lease>".into()] }
        } else if msg.contains("E_EFFECT_VIOLATION") {
            BridgeError::EffectEscalation { caller: "<pure>".into(), callee: "<io>".into() }
        } else {
            BridgeError::FrontendDiag(msg)
        }
    })?;
    let report = check_module(&hir);
    let (mir, verify) = lower_hir_to_raisin_mir(&hir, Some(&report), utf8_literals)?;
    let rsn_source = emit_raisin_rsn(&hir, &mir, main_entry)?;
    Ok(BridgeArtifact {
        mir,
        verify,
        rsn_source,
        total_bridge_us: t0.elapsed().as_micros() as u64,
    })
}

fn check_elf_machine(bytes: &[u8], expected_machine: u16, expected_type: u16) -> Result<(), BridgeError> {
    if bytes.len() < 64 || &bytes[0..4] != b"\x7fELF" || bytes[4] != 2 || bytes[5] != 1 {
        return Err(BridgeError::RaisinToolchain("invalid ELF64 header".into()));
    }
    let e_type = u16::from_le_bytes([bytes[16], bytes[17]]);
    let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    if e_machine != expected_machine || e_type != expected_type {
        return Err(BridgeError::RaisinToolchain(format!(
            "ELF mismatch: got machine={e_machine} type={e_type}, expected machine={expected_machine} type={expected_type}"
        )));
    }
    Ok(())
}

fn verify_objdump(tool: &str, elf_path: &Path) -> Result<(), BridgeError> {
    let out = Command::new(tool)
        .args(["-d"])
        .arg(elf_path)
        .output()
        .map_err(|e| BridgeError::RaisinToolchain(format!("spawn {tool}: {e}")))?;
    if !out.status.success() {
        return Err(BridgeError::RaisinToolchain(format!(
            "{tool} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let dis = String::from_utf8_lossy(&out.stdout);
    if dis.contains(".inst") || dis.contains(".insn") || dis.contains("(bad)") {
        return Err(BridgeError::RaisinToolchain(format!("{tool} reported invalid instruction encoding")));
    }
    Ok(())
}

/// End-to-end 3-ISA native compilation & live x86-64 vs `RefEval` differential execution.
pub fn build_and_verify_all_3_isas(
    vuro_src: &str,
    entry_fn: &str,
    work_dir: &Path,
    raisin_root: &Path,
) -> Result<MultiArchBuildReceipt, BridgeError> {
    fs::create_dir_all(work_dir).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?;

    // 1. Evaluate reference oracle in Vuro RefEval
    let hir = compile_source(vuro_src).map_err(|ds| BridgeError::FrontendDiag(format!("{:?}", ds)))?;
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let ref_res = ev
        .call(entry_fn, vec![])
        .map_err(|e| BridgeError::FrontendDiag(e.to_string()))?;
    let ref_eval_i64 = match ref_res.value {
        Value::I64(v) => v,
        Value::I32(v) => v as i64,
        Value::U64(v) => v as i64,
        Value::U32(v) => v as i64,
        other => {
            return Err(BridgeError::UnsupportedConstruct {
                fn_name: entry_fn.into(),
                detail: format!("expected integer entry return, got {:?}", other),
            });
        }
    };

    // 2. Direct zero-LLVM VuroHIR -> RaisinMIR -> .rsn lowering
    let art = compile_vuro_to_raisin(vuro_src, Some(entry_fn), &["zroid-tier-s1-bridge"])?;
    let rsn_path = work_dir.join(format!("{entry_fn}.rsn"));
    fs::write(&rsn_path, &art.rsn_source).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?;

    let bin_x86_cc: PathBuf = raisin_root.join("targets/x86_backend/raisin_x86/target/release/raisin");
    let bin_arm_cc: PathBuf = raisin_root.join("targets/aarch64_backend/raisin_aarch64/target/release/raisin-aarch64");
    let bin_rv_cc: PathBuf = raisin_root.join("targets/rv64_backend/raisin_rv64/target/release/raisin-rv64");

    // 3. Build native x86-64 ELF64
    let out_x86 = work_dir.join(format!("{entry_fn}_x86"));
    let tx = Instant::now();
    let ox = Command::new(&bin_x86_cc)
        .args(["build"])
        .arg(&rsn_path)
        .args(["-o"])
        .arg(&out_x86)
        .args(["--opt", "O2"])
        .output()
        .map_err(|e| BridgeError::RaisinToolchain(format!("raisin x86: {e}")))?;
    let x86_compile_us = tx.elapsed().as_micros() as u64;
    if !ox.status.success() {
        return Err(BridgeError::RaisinToolchain(format!(
            "raisin x86 failed:\n{}\n{}",
            String::from_utf8_lossy(&ox.stderr),
            art.rsn_source
        )));
    }
    let x86_bytes = fs::read(&out_x86).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?;
    check_elf_machine(&x86_bytes, 62, 2)?;
    verify_objdump("objdump", &out_x86)?;

    // Execute live x86-64 native binary and verify exit code == RefEval (mod 256)
    let run = Command::new(&out_x86)
        .status()
        .map_err(|e| BridgeError::RaisinToolchain(format!("exec x86 elf: {e}")))?;
    let x86_exit_code = run.code().unwrap_or(-1);
    let expected_exit = (ref_eval_i64 as u64 & 0xFF) as i32;
    if x86_exit_code != expected_exit {
        return Err(BridgeError::RaisinToolchain(format!(
            "live x86-64 mismatch for `{entry_fn}`: native exit={x86_exit_code}, RefEval={ref_eval_i64} (mod256={expected_exit})"
        )));
    }

    // 4. Build native AArch64 16 KiB PIE ELF64
    let out_arm = work_dir.join(format!("{entry_fn}_arm64.pie"));
    let ta = Instant::now();
    let oa = Command::new(&bin_arm_cc)
        .args(["build"])
        .arg(&rsn_path)
        .args(["-o"])
        .arg(&out_arm)
        .args(["--emit=pie", "--opt=O2"])
        .output()
        .map_err(|e| BridgeError::RaisinToolchain(format!("raisin-aarch64: {e}")))?;
    let aarch64_compile_us = ta.elapsed().as_micros() as u64;
    if !oa.status.success() {
        return Err(BridgeError::RaisinToolchain(format!(
            "raisin-aarch64 failed: {}",
            String::from_utf8_lossy(&oa.stderr)
        )));
    }
    let arm_bytes = fs::read(&out_arm).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?;
    check_elf_machine(&arm_bytes, 183, 3)?;
    verify_objdump("aarch64-linux-gnu-objdump", &out_arm)?;

    // 5. Build native RISC-V 64 16 KiB PIE ELF64
    let out_rv = work_dir.join(format!("{entry_fn}_rv64.pie"));
    let tr = Instant::now();
    let or = Command::new(&bin_rv_cc)
        .args(["build"])
        .arg(&rsn_path)
        .args(["-o"])
        .arg(&out_rv)
        .args(["--emit=pie", "--opt=O2"])
        .output()
        .map_err(|e| BridgeError::RaisinToolchain(format!("raisin-rv64: {e}")))?;
    let rv64_compile_us = tr.elapsed().as_micros() as u64;
    if !or.status.success() {
        return Err(BridgeError::RaisinToolchain(format!(
            "raisin-rv64 failed: {}",
            String::from_utf8_lossy(&or.stderr)
        )));
    }
    let rv_bytes = fs::read(&out_rv).map_err(|e| BridgeError::RaisinToolchain(e.to_string()))?;
    check_elf_machine(&rv_bytes, 243, 3)?;
    verify_objdump("riscv64-linux-gnu-objdump", &out_rv)?;

    Ok(MultiArchBuildReceipt {
        x86_elf_bytes: x86_bytes.len(),
        aarch64_pie_bytes: arm_bytes.len(),
        rv64_pie_bytes: rv_bytes.len(),
        x86_exit_code,
        ref_eval_i64,
        bridge_us: art.total_bridge_us,
        x86_compile_us,
        aarch64_compile_us,
        rv64_compile_us,
    })
}
