// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-raisin-bridge`: zero-LLVM `VuroHIR -> RaisinMIR -> 3-ISA Native ELF` (`VUR-Z-005`).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use vuro_raisin_bridge::{
    build_and_verify_all_3_isas, compile_vuro_to_raisin, DEFAULT_RAISIN_ROOT,
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage:");
        eprintln!("  vuro-raisin-bridge --emit-rsn <in.vuro> <out.rsn> [--entry <fn>]");
        eprintln!("  vuro-raisin-bridge --verify-3isa <in.vuro> <entry_fn> <work_dir> [--raisin-root <dir>]");
        return ExitCode::from(2);
    }

    if args[1] == "--emit-rsn" && args.len() >= 4 {
        let src = match fs::read_to_string(&args[2]) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("read {}: {e}", args[2]);
                return ExitCode::from(1);
            }
        };
        let entry = args.windows(2).find(|w| w[0] == "--entry").map(|w| w[1].as_str());
        match compile_vuro_to_raisin(&src, entry, &[]) {
            Ok(art) => {
                if let Err(e) = fs::write(&args[3], &art.rsn_source) {
                    eprintln!("write {}: {e}", args[3]);
                    return ExitCode::from(1);
                }
                println!(
                    "VUR-Z-005 emit OK -> {} (funcs={}, drops={}, bridge_us={})",
                    args[3], art.verify.functions_verified, art.verify.perceus_drops_balanced, art.total_bridge_us
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("bridge lower failed: {e}");
                ExitCode::from(1)
            }
        }
    } else if args[1] == "--verify-3isa" && args.len() >= 5 {
        let src = match fs::read_to_string(&args[2]) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("read {}: {e}", args[2]);
                return ExitCode::from(1);
            }
        };
        let entry = &args[3];
        let work_dir = PathBuf::from(&args[4]);
        let rroot = args
            .windows(2)
            .find(|w| w[0] == "--raisin-root")
            .map(|w| PathBuf::from(&w[1]))
            .unwrap_or_else(|| PathBuf::from(DEFAULT_RAISIN_ROOT));
        match build_and_verify_all_3_isas(&src, entry, &work_dir, &rroot) {
            Ok(rec) => {
                println!(
                    "VUR-Z-005 3-ISA PASS [{}]: RefEval={} == x86_exit={} | x86={}B arm64={}B rv64={}B | bridge={}us x86={}us arm64={}us rv64={}us",
                    entry, rec.ref_eval_i64, rec.x86_exit_code, rec.x86_elf_bytes, rec.aarch64_pie_bytes,
                    rec.rv64_pie_bytes, rec.bridge_us, rec.x86_compile_us, rec.aarch64_compile_us, rec.rv64_compile_us
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("3-ISA verify failed: {e}");
                ExitCode::from(1)
            }
        }
    } else {
        eprintln!("invalid arguments");
        ExitCode::from(2)
    }
}
