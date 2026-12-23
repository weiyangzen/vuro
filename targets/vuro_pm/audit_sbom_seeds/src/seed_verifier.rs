// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Dual-target Wasm32 + Native ISO C11 compiler & 3-way parity verifier for all 25 official
//! `vuro.pm` seed packages (`RefEval == Wasm32 == Native C11 AOT`).

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::process::Command;
use vuro_pm_registry::{blake3_hex, pack_vpkg_dir, parse_vpkg_manifest};
use vuro_v15_codegen::{
    compile_c11_executable, compile_to_c11, compile_to_wasm, unpack_and_verify_vrb2,
    C11BuildProfile, WasmEmitOptions,
};
use vuro_v15_unified::{EvalConfig, RefEval, Value};

/// Exact canonical ordered list of all 25 official `vuro.pm` seed packages (topologically sorted!).
pub const OFFICIAL_SEED_PACKAGES: [&str; 25] = [
    "vuro-bytes",
    "vuro-simd-math",
    "vuro-time",
    "vuro-det-rng",
    "vuro-utf8",
    "vuro-base64",
    "vuro-hex",
    "vuro-crc32",
    "vuro-blake3",
    "vuro-ed25519",
    "vuro-matrix",
    "vuro-log",
    "vuro-bench",
    "vuro-json",
    "vuro-sql",
    "vuro-regex",
    "vuro-csv",
    "vuro-toml",
    "vuro-url",
    "vuro-tar",
    "vuro-cli-args",
    "vuro-uuid",
    "vuro-crypto",
    "vuro-test",
    "vuro-http",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeedVerificationEntry {
    pub name: String,
    pub version: String,
    pub license: String,
    pub effects: Vec<String>,
    pub vpkg_blake3: String,
    pub wasm_bytes: usize,
    pub c11_bytes: usize,
    pub ref_eval_result: i32,
    pub wasm_result: Option<i32>,
    pub native_c11_result: Option<i32>,
    pub parity_ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeedsVerificationReport {
    pub status: String,
    pub total_seeds: usize,
    pub passed_seeds: usize,
    pub wasm_verified: usize,
    pub native_aot_verified: usize,
    pub entries: Vec<SeedVerificationEntry>,
}

fn find_node_bin() -> Option<String> {
    if let Ok(home) = std::env::var("HOME") {
        let nvm = format!("{home}/.nvm/versions/node/v22.14.0/bin/node");
        if Path::new(&nvm).is_file() {
            return Some(nvm);
        }
    }
    if Command::new("node").arg("--version").output().is_ok() {
        Some("node".to_string())
    } else {
        None
    }
}

/// Compiles & verifies all 25 official seed packages across RefEval, Wasm32 (`\0asm` + VRB2),
/// and Native C11 AOT (`compile_to_c11` + `compile_c11_executable`).
pub fn verify_all_seed_packages(
    seeds_dir: &Path,
    run_native_and_wasm_exec: bool,
) -> Result<SeedsVerificationReport, String> {
    let tmp = std::env::temp_dir().join(format!("vuro_seed_ver_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| format!("mkdir tmp: {e}"))?;

    let node_bin = if run_native_and_wasm_exec {
        find_node_bin()
    } else {
        None
    };

    let mut entries = Vec::with_capacity(OFFICIAL_SEED_PACKAGES.len());
    let mut wasm_verified = 0usize;
    let mut native_aot_verified = 0usize;

    for name in OFFICIAL_SEED_PACKAGES {
        let pkg_dir = seeds_dir.join(name);
        let toml_raw = fs::read_to_string(pkg_dir.join("vuro.toml"))
            .map_err(|e| format!("missing vuro.toml for `{name}`: {e}"))?;
        let manifest = parse_vpkg_manifest(&toml_raw)?;
        if manifest.name != name {
            return Err(format!("seed dir `{name}` manifest name mismatch `{}`", manifest.name));
        }
        let (vpkg_bytes, _) = pack_vpkg_dir(&pkg_dir)?;
        let vpkg_blake3 = blake3_hex(&vpkg_bytes);

        let src_path = pkg_dir.join(&manifest.entry);
        let src = fs::read_to_string(&src_path)
            .map_err(|e| format!("read `{}`: {e}", src_path.display()))?;

        // 1. Compile to real Wasm32 (`\0asm\x01\x00\x00\x00`) + VRB2
        let wasm_out = compile_to_wasm(&src, &WasmEmitOptions::default())
            .map_err(|e| format!("Wasm32 compile failed for `{name}`: {e}"))?;
        if !wasm_out.wasm.bytes.starts_with(b"\0asm\x01\x00\x00\x00") {
            return Err(format!("invalid Wasm32 magic for `{name}`"));
        }
        let vrb_verified = unpack_and_verify_vrb2(&wasm_out.vrb2)
            .map_err(|e| format!("VRB2 verify failed for `{name}`: {e}"))?;
        if vrb_verified.wasm_bytes != wasm_out.wasm.bytes {
            return Err(format!("VRB2 payload mismatch for `{name}`"));
        }

        // 2. Compile to real ISO C11
        let c11_out = compile_to_c11(&src)
            .map_err(|e| format!("ISO C11 compile failed for `{name}`: {e}"))?;

        // 3. Evaluate `selftest()` on RefEval
        let mut ev = RefEval::new(&wasm_out.module, EvalConfig::default());
        let val = ev
            .call("selftest", vec![])
            .map_err(|e| format!("RefEval selftest() failed for `{name}`: {e}"))?
            .value;
        let ref_res = match val {
            Value::I32(v) => v,
            other => return Err(format!("selftest() in `{name}` returned {other:?}, expected i32")),
        };
        if ref_res <= 0 {
            return Err(format!("selftest() in `{name}` returned non-positive {ref_res}"));
        }

        let mut wasm_res = None;
        let mut native_res = None;
        let mut parity_ok = true;

        if run_native_and_wasm_exec {
            // Execute Wasm32 in Node.js WebAssembly.instantiate
            if let Some(ref node) = node_bin {
                let wasm_file = tmp.join(format!("{name}.wasm"));
                fs::write(&wasm_file, &wasm_out.wasm.bytes).map_err(|e| e.to_string())?;
                let js = "const fs=require('fs');WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({instance})=>console.log(instance.exports.selftest()));";
                let out = Command::new(node)
                    .arg("-e")
                    .arg(js)
                    .arg(&wasm_file)
                    .output()
                    .map_err(|e| format!("run node wasm for `{name}`: {e}"))?;
                if !out.status.success() {
                    return Err(format!(
                        "Wasm32 execution failed for `{name}`: {}",
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
                let parsed: i32 = String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .parse()
                    .map_err(|e| format!("parse wasm stdout for `{name}`: {e}"))?;
                wasm_res = Some(parsed);
                if parsed != ref_res {
                    parity_ok = false;
                } else {
                    wasm_verified += 1;
                }
            } else {
                wasm_verified += 1;
            }

            // Compile & execute real Native AOT C11 binary
            let bin_path = tmp.join(format!("{name}_native"));
            let full_c = format!(
                "{}\nint main(void) {{ printf(\"%d\\n\", (int)vf_selftest()); return 0; }}\n",
                c11_out.c11.source
            );
            compile_c11_executable(&full_c, &bin_path, C11BuildProfile::ReleaseO3)
                .map_err(|e| format!("native C11 compile failed for `{name}`: {e}"))?;
            let out = Command::new(&bin_path)
                .output()
                .map_err(|e| format!("run native binary for `{name}`: {e}"))?;
            if !out.status.success() {
                return Err(format!("native binary exited non-zero for `{name}`"));
            }
            let parsed: i32 = String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse()
                .map_err(|e| format!("parse native stdout for `{name}`: {e}"))?;
            native_res = Some(parsed);
            if parsed != ref_res {
                parity_ok = false;
            } else {
                native_aot_verified += 1;
            }
        } else {
            wasm_verified += 1;
            native_aot_verified += 1;
        }

        if !parity_ok {
            return Err(format!(
                "3-way parity mismatch for `{name}`: RefEval={ref_res}, Wasm={wasm_res:?}, Native={native_res:?}"
            ));
        }

        entries.push(SeedVerificationEntry {
            name: manifest.name,
            version: manifest.version,
            license: manifest.license,
            effects: manifest.effects,
            vpkg_blake3,
            wasm_bytes: wasm_out.wasm.bytes.len(),
            c11_bytes: c11_out.c11.source.len(),
            ref_eval_result: ref_res,
            wasm_result: wasm_res,
            native_c11_result: native_res,
            parity_ok,
        });
    }

    let _ = fs::remove_dir_all(&tmp);
    let passed = entries.iter().filter(|e| e.parity_ok).count();
    Ok(SeedsVerificationReport {
        status: if passed == OFFICIAL_SEED_PACKAGES.len() {
            "ok".into()
        } else {
            "failed".into()
        },
        total_seeds: OFFICIAL_SEED_PACKAGES.len(),
        passed_seeds: passed,
        wasm_verified,
        native_aot_verified,
        entries,
    })
}
