// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `vuro-pm` CLI binary (`publish`, `add`, `install --locked`, `vendor`, `bench-120`).
//! Architecturally executes zero child processes (`0` subprocess spawns).

#![forbid(unsafe_code)]

use std::env;
use std::path::PathBuf;
use vuro_pm_cli::{cmd_add, cmd_bench_120, cmd_install_locked, cmd_publish, cmd_vendor};

fn usage() -> ! {
    eprintln!(
        "Usage:
  vuro-pm publish <PKG_DIR> --registry <URL> [--key-hex <64-HEX>] [--oidc-token <JWT>]
  vuro-pm add <PKG[@REQ]> --project <DIR> --registry <URL> [--allowed-effects <CSV>]
  vuro-pm install --locked --project <DIR> [--registry <URL>] [--vendor-dir <DIR>] [--registry-pubkey <HEX>]
  vuro-pm vendor --project <DIR> --out <VENDOR_DIR> [--registry <URL>]
  vuro-pm bench-120"
    );
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        usage();
    }
    match args[1].as_str() {
        "publish" => {
            if args.len() < 3 {
                usage();
            }
            let pkg_dir = PathBuf::from(&args[2]);
            let mut registry = None;
            let mut key_hex = None;
            let mut oidc_token = None;
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--registry" => {
                        i += 1;
                        registry = args.get(i).cloned();
                    }
                    "--key-hex" => {
                        i += 1;
                        key_hex = args.get(i).cloned();
                    }
                    "--oidc-token" => {
                        i += 1;
                        oidc_token = args.get(i).cloned();
                    }
                    _ => usage(),
                }
                i += 1;
            }
            let reg = registry.unwrap_or_else(|| usage());
            match cmd_publish(&pkg_dir, &reg, key_hex.as_deref(), oidc_token.as_deref()) {
                Ok(resp) => println!("{}", serde_json::to_string(&resp).unwrap()),
                Err(e) => {
                    eprintln!("FAIL: {e}");
                    std::process::exit(1);
                }
            }
        }
        "add" => {
            if args.len() < 3 {
                usage();
            }
            let pkg_spec = &args[2];
            let mut project = PathBuf::from(".");
            let mut registry = None;
            let mut allowed_effects = None;
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--project" => {
                        i += 1;
                        project = PathBuf::from(args.get(i).unwrap_or_else(|| usage()));
                    }
                    "--registry" => {
                        i += 1;
                        registry = args.get(i).cloned();
                    }
                    "--allowed-effects" => {
                        i += 1;
                        let csv = args.get(i).unwrap_or_else(|| usage());
                        allowed_effects =
                            Some(csv.split(',').map(|s| s.trim().to_string()).collect());
                    }
                    _ => usage(),
                }
                i += 1;
            }
            let reg = registry.unwrap_or_else(|| usage());
            match cmd_add(&project, pkg_spec, &reg, allowed_effects) {
                Ok(lf) => println!(
                    "{}",
                    serde_json::json!({
                        "status": "ok",
                        "added": pkg_spec,
                        "locked_packages": lf.packages.len(),
                        "lockfile_blake3": lf.lockfile_blake3,
                    })
                ),
                Err(e) => {
                    eprintln!("FAIL: {e}");
                    std::process::exit(1);
                }
            }
        }
        "install" => {
            let mut locked = false;
            let mut project = PathBuf::from(".");
            let mut registry = None;
            let mut vendor_dir = None;
            let mut reg_pubkey = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--locked" => locked = true,
                    "--project" => {
                        i += 1;
                        project = PathBuf::from(args.get(i).unwrap_or_else(|| usage()));
                    }
                    "--registry" => {
                        i += 1;
                        registry = args.get(i).cloned();
                    }
                    "--vendor-dir" => {
                        i += 1;
                        vendor_dir = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--registry-pubkey" => {
                        i += 1;
                        reg_pubkey = args.get(i).cloned();
                    }
                    _ => usage(),
                }
                i += 1;
            }
            if !locked {
                eprintln!("FAIL: vuro-pm install requires `--locked` for deterministic supply-chain integrity");
                std::process::exit(2);
            }
            match cmd_install_locked(
                &project,
                registry.as_deref(),
                vendor_dir.as_deref(),
                reg_pubkey.as_deref(),
            ) {
                Ok(rep) => println!("{}", serde_json::to_string(&rep).unwrap()),
                Err(e) => {
                    eprintln!("FAIL: {e}");
                    std::process::exit(1);
                }
            }
        }
        "vendor" => {
            let mut project = PathBuf::from(".");
            let mut out_dir = None;
            let mut registry = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--project" => {
                        i += 1;
                        project = PathBuf::from(args.get(i).unwrap_or_else(|| usage()));
                    }
                    "--out" => {
                        i += 1;
                        out_dir = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--registry" => {
                        i += 1;
                        registry = args.get(i).cloned();
                    }
                    _ => usage(),
                }
                i += 1;
            }
            let out = out_dir.unwrap_or_else(|| usage());
            match cmd_vendor(&project, &out, registry.as_deref()) {
                Ok(rep) => println!("{}", serde_json::to_string(&rep).unwrap()),
                Err(e) => {
                    eprintln!("FAIL: {e}");
                    std::process::exit(1);
                }
            }
        }
        "bench-120" => match cmd_bench_120() {
            Ok(rep) => println!("{}", serde_json::to_string(&rep).unwrap()),
            Err(e) => {
                eprintln!("FAIL: {e}");
                std::process::exit(1);
            }
        },
        _ => usage(),
    }
}
