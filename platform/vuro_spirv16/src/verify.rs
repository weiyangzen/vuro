// SPDX-License-Identifier: Apache-2.0
//! Pure-Rust SPIR-V 1.6 structural binary decoder/validator + external Khronos `spirv-val` oracle runner.

use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::spv::{Op, SPIRV_MAGIC, SPIRV_VERSION_1_6};

#[derive(Debug, Clone)]
pub struct SpirvHeaderSummary {
    pub magic: u32,
    pub version: u32,
    pub generator: u32,
    pub bound: u32,
    pub schema: u32,
    pub instruction_count: usize,
    pub capabilities: Vec<u32>,
    pub entry_models: Vec<u32>,
}

/// Decode and structurally validate a little-endian SPIR-V 1.6 binary stream.
pub fn validate_spirv16_binary(bytes: &[u8]) -> Result<SpirvHeaderSummary, String> {
    if bytes.len() < 20 || bytes.len() % 4 != 0 {
        return Err(format!("invalid SPIR-V byte length: {} (must be >=20 and 4-byte aligned)", bytes.len()));
    }
    let mut words = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        words.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    let (magic, version, generator, bound, schema) = (words[0], words[1], words[2], words[3], words[4]);
    if magic != SPIRV_MAGIC {
        return Err(format!("bad SPIR-V magic: 0x{magic:08x} (expected 0x{SPIRV_MAGIC:08x})"));
    }
    if version != SPIRV_VERSION_1_6 {
        return Err(format!("bad SPIR-V version: 0x{version:08x} (expected SPIR-V 1.6 0x{SPIRV_VERSION_1_6:08x})"));
    }
    if bound < 2 {
        return Err(format!("invalid SPIR-V ID bound: {bound}"));
    }
    if schema != 0 {
        return Err(format!("invalid SPIR-V schema: {schema}"));
    }

    let mut pc = 5usize;
    let mut inst_count = 0usize;
    let mut capabilities = Vec::new();
    let mut entry_models = Vec::new();
    let mut saw_memory_model = false;

    while pc < words.len() {
        let hdr = words[pc];
        let wc = (hdr >> 16) as usize;
        let opcode = (hdr & 0xFFFF) as u16;
        if wc == 0 || pc + wc > words.len() {
            return Err(format!("truncated/zero-length instruction at word {pc}: wc={wc}"));
        }
        let ops = &words[pc + 1..pc + wc];
        if opcode == Op::Capability as u16 {
            if ops.len() != 1 {
                return Err("OpCapability requires 1 operand".into());
            }
            capabilities.push(ops[0]);
        } else if opcode == Op::MemoryModel as u16 {
            saw_memory_model = true;
        } else if opcode == Op::EntryPoint as u16 {
            if ops.len() < 3 {
                return Err("OpEntryPoint missing operands".into());
            }
            entry_models.push(ops[0]);
            if ops[1] == 0 || ops[1] >= bound {
                return Err(format!("OpEntryPoint function id {} out of bound {bound}", ops[1]));
            }
        }
        pc += wc;
        inst_count += 1;
    }

    if !saw_memory_model {
        return Err("missing OpMemoryModel".into());
    }
    if entry_models.is_empty() {
        return Err("missing OpEntryPoint".into());
    }

    Ok(SpirvHeaderSummary {
        magic,
        version,
        generator,
        bound,
        schema,
        instruction_count: inst_count,
        capabilities,
        entry_models,
    })
}

/// Run real Khronos `/usr/bin/spirv-val --target-env <env>` against raw SPIR-V 1.6 bytes.
pub fn run_spirv_val(bytes: &[u8], tag: &str, target_env: &str) -> Result<(), String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let path = std::env::temp_dir().join(format!("vuro_spv16_{tag}_{pid}_{ts}.spv"));
    fs::write(&path, bytes).map_err(|e| format!("failed to write temp .spv: {e}"))?;

    let bin = if std::path::Path::new("/usr/bin/spirv-val").exists() {
        "/usr/bin/spirv-val"
    } else {
        "spirv-val"
    };
    let output = Command::new(bin)
        .args(["--target-env", target_env])
        .arg(&path)
        .output()
        .map_err(|e| {
            let _ = fs::remove_file(&path);
            format!("failed to invoke `{bin}`: {e}")
        })?;
    let _ = fs::remove_file(&path);

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        Err(format!("spirv-val failed for `{tag}` ({target_env}): {stderr}{stdout}"))
    }
}
