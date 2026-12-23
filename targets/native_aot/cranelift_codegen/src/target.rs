// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cross-target ISA configuration and Mach-O / PE-COFF / ELF64 binary header validation
//! for all 4 Vuro v2.0 native AOT target triples.

use std::str::FromStr;
use std::sync::Arc;

use cranelift_codegen::isa::{self, CallConv, TargetIsa};
use cranelift_codegen::settings::{self, Configurable};
use object::{Architecture, BinaryFormat, Object, ObjectSymbol};
use target_lexicon::Triple;

/// Supported Vuro v2.0 Native AOT target triples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NativeTarget {
    Aarch64AppleDarwin,
    X86_64WindowsMsvc,
    X86_64LinuxGnu,
    Aarch64LinuxGnu,
}

impl NativeTarget {
    pub const ALL: [NativeTarget; 4] = [
        Self::Aarch64AppleDarwin,
        Self::X86_64WindowsMsvc,
        Self::X86_64LinuxGnu,
        Self::Aarch64LinuxGnu,
    ];

    pub fn host() -> Self {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Self::Aarch64AppleDarwin
        }
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Self::X86_64WindowsMsvc
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            Self::Aarch64LinuxGnu
        }
        #[cfg(not(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
        )))]
        {
            Self::X86_64LinuxGnu
        }
    }

    pub fn parse_triple(s: &str) -> Result<Self, String> {
        match s {
            "aarch64-apple-darwin" | "arm64-apple-darwin" => Ok(Self::Aarch64AppleDarwin),
            "x86_64-pc-windows-msvc" => Ok(Self::X86_64WindowsMsvc),
            "x86_64-unknown-linux-gnu" => Ok(Self::X86_64LinuxGnu),
            "aarch64-unknown-linux-gnu" => Ok(Self::Aarch64LinuxGnu),
            other => Err(format!("unsupported Vuro native target triple `{other}`")),
        }
    }

    pub const fn triple_str(self) -> &'static str {
        match self {
            Self::Aarch64AppleDarwin => "aarch64-apple-darwin",
            Self::X86_64WindowsMsvc => "x86_64-pc-windows-msvc",
            Self::X86_64LinuxGnu => "x86_64-unknown-linux-gnu",
            Self::Aarch64LinuxGnu => "aarch64-unknown-linux-gnu",
        }
    }

    pub fn triple(self) -> Triple {
        Triple::from_str(self.triple_str()).expect("valid static target triple")
    }

    pub const fn default_call_conv(self) -> CallConv {
        match self {
            Self::Aarch64AppleDarwin => CallConv::AppleAarch64,
            Self::X86_64WindowsMsvc => CallConv::WindowsFastcall,
            Self::X86_64LinuxGnu | Self::Aarch64LinuxGnu => CallConv::SystemV,
        }
    }

    pub const fn is_windows(self) -> bool {
        matches!(self, Self::X86_64WindowsMsvc)
    }

    pub const fn is_darwin(self) -> bool {
        matches!(self, Self::Aarch64AppleDarwin)
    }

    pub const fn is_aarch64(self) -> bool {
        matches!(self, Self::Aarch64AppleDarwin | Self::Aarch64LinuxGnu)
    }

    pub const fn posix_write_symbol(self) -> &'static str {
        if self.is_windows() { "_write" } else { "write" }
    }

    pub const fn format_label(self) -> &'static str {
        match self {
            Self::Aarch64AppleDarwin => "Mach-O 64-bit (ARM64)",
            Self::X86_64WindowsMsvc => "PE/COFF (x86_64)",
            Self::X86_64LinuxGnu => "ELF64 (EM_X86_64)",
            Self::Aarch64LinuxGnu => "ELF64 (EM_AARCH64)",
        }
    }
}

/// Cranelift optimization level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptLevel {
    None,
    Speed,
    SpeedAndSize,
}

impl OptLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Speed => "speed",
            Self::SpeedAndSize => "speed_and_size",
        }
    }
}

/// Build a configured Cranelift `TargetIsa` for `target` with SIMD enabled.
pub fn build_isa(
    target: NativeTarget,
    opt_level: OptLevel,
    enable_avx2: bool,
) -> Result<Arc<dyn TargetIsa>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("opt_level", opt_level.as_str())
        .map_err(|e| format!("set opt_level: {e}"))?;
    flag_builder
        .set("is_pic", "true")
        .map_err(|e| format!("set is_pic: {e}"))?;
    let mut isa_builder =
        isa::lookup(target.triple()).map_err(|e| format!("isa lookup {}: {e}", target.triple_str()))?;
    if !target.is_aarch64() && enable_avx2 {
        let _ = isa_builder.set("has_avx", "true");
        let _ = isa_builder.set("has_avx2", "true");
        let _ = isa_builder.set("has_fma", "true");
    }
    isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| format!("finish isa {}: {e}", target.triple_str()))
}

/// Verified header metadata parsed from an emitted native `.o` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedObjectHeader {
    pub target: NativeTarget,
    pub format_name: &'static str,
    pub magic_hex: String,
    pub machine_id: u32,
    pub section_count: usize,
    pub symbol_count: usize,
    pub exported_symbols: Vec<String>,
}

/// Verify both the exact raw binary header magic/machine bytes AND full `object::File` parse.
pub fn verify_object_header(target: NativeTarget, bytes: &[u8]) -> Result<VerifiedObjectHeader, String> {
    if bytes.len() < 24 {
        return Err(format!("object too small ({} B) for {}", bytes.len(), target.triple_str()));
    }
    let (magic_hex, machine_id, expected_fmt, expected_arch) = match target {
        NativeTarget::Aarch64AppleDarwin => {
            let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if magic != 0xfeed_facf {
                return Err(format!("expected Mach-O 64 magic 0xfeedfacf, got 0x{magic:08x}"));
            }
            let cputype = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            if cputype != 0x0100_000c {
                return Err(format!("expected Mach-O CPU_TYPE_ARM64 0x0100000c, got 0x{cputype:08x}"));
            }
            (format!("0x{magic:08x}"), cputype, BinaryFormat::MachO, Architecture::Aarch64)
        }
        NativeTarget::X86_64WindowsMsvc => {
            let machine = u16::from_le_bytes([bytes[0], bytes[1]]);
            if machine != 0x8664 {
                return Err(format!("expected PE/COFF IMAGE_FILE_MACHINE_AMD64 0x8664, got 0x{machine:04x}"));
            }
            (format!("0x{machine:04x}"), machine as u32, BinaryFormat::Coff, Architecture::X86_64)
        }
        NativeTarget::X86_64LinuxGnu => {
            if &bytes[0..4] != b"\x7fELF" || bytes[4] != 2 {
                return Err("expected ELF64 magic 0x7f ELF class 2".into());
            }
            let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
            if e_machine != 62 {
                return Err(format!("expected ELF EM_X86_64 (62), got {e_machine}"));
            }
            ("0x7f454c46".into(), e_machine as u32, BinaryFormat::Elf, Architecture::X86_64)
        }
        NativeTarget::Aarch64LinuxGnu => {
            if &bytes[0..4] != b"\x7fELF" || bytes[4] != 2 {
                return Err("expected ELF64 magic 0x7f ELF class 2".into());
            }
            let e_machine = u16::from_le_bytes([bytes[18], bytes[19]]);
            if e_machine != 183 {
                return Err(format!("expected ELF EM_AARCH64 (183), got {e_machine}"));
            }
            ("0x7f454c46".into(), e_machine as u32, BinaryFormat::Elf, Architecture::Aarch64)
        }
    };

    let parsed = object::File::parse(bytes)
        .map_err(|e| format!("object::File::parse failed for {}: {e}", target.triple_str()))?;
    if parsed.format() != expected_fmt {
        return Err(format!("object format mismatch: expected {expected_fmt:?}, got {:?}", parsed.format()));
    }
    if parsed.architecture() != expected_arch {
        return Err(format!("object arch mismatch: expected {expected_arch:?}, got {:?}", parsed.architecture()));
    }
    let exported_symbols: Vec<String> = parsed
        .symbols()
        .filter(|s| s.is_global() && s.is_definition())
        .filter_map(|s| s.name().ok().map(|n| n.trim_start_matches('_').to_string()))
        .collect();
    Ok(VerifiedObjectHeader {
        target,
        format_name: target.format_label(),
        magic_hex,
        machine_id,
        section_count: parsed.sections().count(),
        symbol_count: parsed.symbols().count(),
        exported_symbols,
    })
}
