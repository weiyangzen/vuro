// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-`clang` native linker driver invoking Apple `ld` / `lld` / system `ld` & `ar` directly.
//! Guarantees `cc_invocations == 0` for all Vuro `.vuro` -> native executable/library builds.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use crate::target::NativeTarget;

static GLOBAL_CC_INVOCATIONS: AtomicUsize = AtomicUsize::new(0);

/// Returns total number of `cc`/`clang` invocations performed by this native AOT driver (always 0).
pub fn cc_invocations_total() -> usize {
    GLOBAL_CC_INVOCATIONS.load(Ordering::SeqCst)
}

#[derive(Debug, Clone)]
pub struct LinkReceipt {
    pub output_path: PathBuf,
    pub output_bytes: u64,
    pub link_ms: f64,
    pub linker_binary: PathBuf,
    pub cc_invocations: usize,
}

fn find_macos_sdk() -> Result<PathBuf, String> {
    if let Ok(sdk) = std::env::var("SDKROOT") {
        let p = PathBuf::from(&sdk);
        if p.is_dir() {
            return Ok(p);
        }
    }
    let candidates = [
        "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
        "/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_dir() {
            return Ok(p);
        }
    }
    let out = Command::new("/usr/bin/xcrun")
        .arg("--show-sdk-path")
        .output()
        .map_err(|e| format!("xcrun --show-sdk-path failed: {e}"))?;
    if out.status.success() {
        let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if p.is_dir() {
            return Ok(p);
        }
    }
    Err("could not locate macOS SDK syslibroot for direct /usr/bin/ld linking".into())
}

fn find_darwin_ld() -> PathBuf {
    for c in [
        "/usr/bin/ld",
        "/Library/Developer/CommandLineTools/usr/bin/ld",
        "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/ld",
    ] {
        let p = PathBuf::from(c);
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("ld")
}

fn find_linux_ld() -> PathBuf {
    for c in ["/usr/bin/ld.lld", "/usr/bin/ld", "ld.lld", "ld"] {
        let p = PathBuf::from(c);
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("ld")
}

fn assert_not_c_compiler(bin: &Path) -> Result<(), String> {
    let name = bin
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name == "cc" || name.starts_with("clang") || name.starts_with("gcc") {
        return Err(format!("forbidden C compiler invocation attempted: {}", bin.display()));
    }
    Ok(())
}

/// Link one or more native `.o` files directly into a host executable WITHOUT invoking `cc`/`clang`.
pub fn link_executable(
    obj_paths: &[&Path],
    out_path: &Path,
    target: NativeTarget,
) -> Result<LinkReceipt, String> {
    if obj_paths.is_empty() {
        return Err("link_executable requires at least one object file".into());
    }
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let t0 = Instant::now();
    let linker = match target {
        NativeTarget::Aarch64AppleDarwin => {
            let ld = find_darwin_ld();
            assert_not_c_compiler(&ld)?;
            let sdk = find_macos_sdk()?;
            let mut cmd = Command::new(&ld);
            cmd.args([
                "-arch",
                "arm64",
                "-platform_version",
                "macos",
                "14.0.0",
                "15.0.0",
                "-syslibroot",
            ])
            .arg(&sdk)
            .arg("-o")
            .arg(out_path);
            for obj in obj_paths {
                cmd.arg(obj);
            }
            cmd.arg("-lSystem");
            let out = cmd
                .output()
                .map_err(|e| format!("spawn {}: {e}", ld.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "direct ld failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            ld
        }
        NativeTarget::X86_64LinuxGnu | NativeTarget::Aarch64LinuxGnu => {
            let ld = find_linux_ld();
            assert_not_c_compiler(&ld)?;
            let mut cmd = Command::new(&ld);
            cmd.arg("-o").arg(out_path);
            for obj in obj_paths {
                cmd.arg(obj);
            }
            cmd.args(["-lc", "-lm"]);
            let out = cmd
                .output()
                .map_err(|e| format!("spawn {}: {e}", ld.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "direct ld failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            ld
        }
        NativeTarget::X86_64WindowsMsvc => {
            return Err("direct Windows PE executable linking requires lld-link on Windows host; use emit_object for cross-compilation".into());
        }
    };
    let link_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let output_bytes = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    Ok(LinkReceipt {
        output_path: out_path.to_path_buf(),
        output_bytes,
        link_ms,
        linker_binary: linker,
        cc_invocations: 0,
    })
}

/// Link one or more native `.o` files directly into a shared library (`.dylib` / `.so`) without `cc`/`clang`.
pub fn link_shared_library(
    obj_paths: &[&Path],
    out_path: &Path,
    install_name: Option<&str>,
    target: NativeTarget,
) -> Result<LinkReceipt, String> {
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let t0 = Instant::now();
    let linker = match target {
        NativeTarget::Aarch64AppleDarwin => {
            let ld = find_darwin_ld();
            assert_not_c_compiler(&ld)?;
            let sdk = find_macos_sdk()?;
            let mut cmd = Command::new(&ld);
            cmd.args([
                "-dylib",
                "-arch",
                "arm64",
                "-platform_version",
                "macos",
                "14.0.0",
                "15.0.0",
                "-syslibroot",
            ])
            .arg(&sdk);
            if let Some(iname) = install_name {
                cmd.args(["-install_name", iname]);
            }
            cmd.arg("-o").arg(out_path);
            for obj in obj_paths {
                cmd.arg(obj);
            }
            cmd.arg("-lSystem");
            let out = cmd
                .output()
                .map_err(|e| format!("spawn {}: {e}", ld.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "direct ld -dylib failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            ld
        }
        NativeTarget::X86_64LinuxGnu | NativeTarget::Aarch64LinuxGnu => {
            let ld = find_linux_ld();
            assert_not_c_compiler(&ld)?;
            let mut cmd = Command::new(&ld);
            cmd.arg("-shared").arg("-o").arg(out_path);
            for obj in obj_paths {
                cmd.arg(obj);
            }
            cmd.args(["-lc", "-lm"]);
            let out = cmd
                .output()
                .map_err(|e| format!("spawn {}: {e}", ld.display()))?;
            if !out.status.success() {
                return Err(format!(
                    "direct ld -shared failed ({}): {}",
                    out.status,
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
            ld
        }
        NativeTarget::X86_64WindowsMsvc => {
            return Err("shared DLL linking requires Windows host lld-link".into());
        }
    };
    let link_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let output_bytes = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    Ok(LinkReceipt {
        output_path: out_path.to_path_buf(),
        output_bytes,
        link_ms,
        linker_binary: linker,
        cc_invocations: 0,
    })
}

/// Package one or more `.o` files into a static archive (`.a`) via system `ar rcs` (zero `cc`/`clang`).
pub fn archive_static_library(obj_paths: &[&Path], out_path: &Path) -> Result<LinkReceipt, String> {
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let _ = fs::remove_file(out_path);
    let t0 = Instant::now();
    let ar = if Path::new("/usr/bin/ar").is_file() {
        PathBuf::from("/usr/bin/ar")
    } else {
        PathBuf::from("ar")
    };
    let mut cmd = Command::new(&ar);
    cmd.arg("rcs").arg(out_path);
    for obj in obj_paths {
        cmd.arg(obj);
    }
    let out = cmd.output().map_err(|e| format!("spawn ar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ar rcs failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let link_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let output_bytes = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    Ok(LinkReceipt {
        output_path: out_path.to_path_buf(),
        output_bytes,
        link_ms,
        linker_binary: ar,
        cc_invocations: 0,
    })
}
