// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `vuro-audit` CLI binary (`audit`, `verify-seeds`, `sign-advisories`).

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::PathBuf;
use vuro_pm_audit::{
    audit_lockfile, emit_cyclonedx_1_5, emit_spdx_2_3, sign_advisory_feed,
    verify_all_seed_packages, AdvisoryFeedBody, SignedAdvisoryFeed,
};
use vuro_pm_cli::VuroLockfile;
use vuro_pm_registry::decode_hex_exact;

fn usage() -> ! {
    eprintln!(
        "Usage:
  vuro-audit audit --lockfile <vuro.lock> [--advisories <signed.json>] [--advisory-pubkey <64-HEX>] [--sbom-cyclonedx <out.cdx.json>] [--sbom-spdx <out.spdx.json>] [--cap-graph <out.caps.json>] [--fail-on-advisory]
  vuro-audit verify-seeds --seeds-dir <DIR> [--native-exec]
  vuro-audit sign-advisories --in <raw.json> --key-hex <64-HEX> --out <signed.json>"
    );
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        usage();
    }
    match args[1].as_str() {
        "audit" => {
            let mut lockfile_path: Option<PathBuf> = None;
            let mut adv_path: Option<PathBuf> = None;
            let mut adv_pubkey: Option<String> = None;
            let mut cdx_out: Option<PathBuf> = None;
            let mut spdx_out: Option<PathBuf> = None;
            let mut cap_out: Option<PathBuf> = None;
            let mut fail_on_advisory = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--lockfile" => {
                        i += 1;
                        lockfile_path = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--advisories" => {
                        i += 1;
                        adv_path = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--advisory-pubkey" => {
                        i += 1;
                        adv_pubkey = args.get(i).cloned();
                    }
                    "--sbom-cyclonedx" => {
                        i += 1;
                        cdx_out = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--sbom-spdx" => {
                        i += 1;
                        spdx_out = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--cap-graph" => {
                        i += 1;
                        cap_out = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--fail-on-advisory" => fail_on_advisory = true,
                    _ => usage(),
                }
                i += 1;
            }
            let lf_path = lockfile_path.unwrap_or_else(|| usage());
            let raw_lf = fs::read_to_string(&lf_path).unwrap_or_else(|e| {
                eprintln!("FAIL: read lockfile: {e}");
                std::process::exit(1);
            });
            let lf = VuroLockfile::parse_and_verify(&raw_lf).unwrap_or_else(|e| {
                eprintln!("FAIL: verify lockfile: {e}");
                std::process::exit(1);
            });
            let feed_loaded: Option<SignedAdvisoryFeed> = adv_path.map(|p| {
                let raw = fs::read_to_string(&p).unwrap_or_else(|e| {
                    eprintln!("FAIL: read advisories: {e}");
                    std::process::exit(1);
                });
                serde_json::from_str(&raw).unwrap_or_else(|e| {
                    eprintln!("FAIL: parse advisories: {e}");
                    std::process::exit(1);
                })
            });
            let adv_arg = feed_loaded.as_ref().map(|f| (f, adv_pubkey.as_deref()));
            let report = audit_lockfile(&lf, adv_arg).unwrap_or_else(|e| {
                eprintln!("FAIL: audit error: {e}");
                std::process::exit(1);
            });

            if let Some(p) = cdx_out {
                let cdx = emit_cyclonedx_1_5(&lf, &report.capability_graph);
                fs::write(&p, serde_json::to_string_pretty(&cdx).unwrap() + "\n").unwrap_or_else(|e| {
                    eprintln!("FAIL: write CycloneDX SBOM: {e}");
                    std::process::exit(1);
                });
            }
            if let Some(p) = spdx_out {
                let spdx = emit_spdx_2_3(&lf, &report.capability_graph);
                fs::write(&p, serde_json::to_string_pretty(&spdx).unwrap() + "\n").unwrap_or_else(|e| {
                    eprintln!("FAIL: write SPDX SBOM: {e}");
                    std::process::exit(1);
                });
            }
            if let Some(p) = cap_out {
                fs::write(&p, serde_json::to_string_pretty(&report.capability_graph).unwrap() + "\n")
                    .unwrap_or_else(|e| {
                        eprintln!("FAIL: write capability graph: {e}");
                        std::process::exit(1);
                    });
            }

            println!("{}", serde_json::to_string(&report).unwrap());
            if fail_on_advisory && !report.matched_advisories.is_empty() {
                std::process::exit(1);
            }
            if report.unsigned_artifacts > 0 || report.unverified_artifacts > 0 || !report.license_violations.is_empty() {
                std::process::exit(1);
            }
        }
        "verify-seeds" => {
            let mut seeds_dir: Option<PathBuf> = None;
            let mut native_exec = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--seeds-dir" => {
                        i += 1;
                        seeds_dir = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--native-exec" => native_exec = true,
                    _ => usage(),
                }
                i += 1;
            }
            let dir = seeds_dir.unwrap_or_else(|| usage());
            match verify_all_seed_packages(&dir, native_exec) {
                Ok(rep) => println!("{}", serde_json::to_string(&rep).unwrap()),
                Err(e) => {
                    eprintln!("FAIL: {e}");
                    std::process::exit(1);
                }
            }
        }
        "sign-advisories" => {
            let mut in_path: Option<PathBuf> = None;
            let mut key_hex: Option<String> = None;
            let mut out_path: Option<PathBuf> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--in" => {
                        i += 1;
                        in_path = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    "--key-hex" => {
                        i += 1;
                        key_hex = args.get(i).cloned();
                    }
                    "--out" => {
                        i += 1;
                        out_path = Some(PathBuf::from(args.get(i).unwrap_or_else(|| usage())));
                    }
                    _ => usage(),
                }
                i += 1;
            }
            let raw = fs::read_to_string(in_path.unwrap_or_else(|| usage())).unwrap_or_else(|e| {
                eprintln!("FAIL: read raw advisories: {e}");
                std::process::exit(1);
            });
            let body: AdvisoryFeedBody = serde_json::from_str(&raw).unwrap_or_else(|e| {
                eprintln!("FAIL: parse advisory body: {e}");
                std::process::exit(1);
            });
            let seed = decode_hex_exact::<32>(&key_hex.unwrap_or_else(|| usage())).unwrap_or_else(|e| {
                eprintln!("FAIL: key-hex: {e}");
                std::process::exit(1);
            });
            let signed = sign_advisory_feed(body, &seed);
            let out = out_path.unwrap_or_else(|| usage());
            fs::write(&out, serde_json::to_string_pretty(&signed).unwrap() + "\n").unwrap_or_else(|e| {
                eprintln!("FAIL: write signed advisories: {e}");
                std::process::exit(1);
            });
            println!(
                "{}",
                serde_json::json!({
                    "status": "ok",
                    "authority_pubkey": signed.authority_pubkey,
                    "advisories": signed.advisories.len()
                })
            );
        }
        _ => usage(),
    }
}
