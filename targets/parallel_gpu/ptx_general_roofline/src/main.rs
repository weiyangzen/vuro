// SPDX-License-Identifier: Apache-2.0
//! CLI for `GPU-006`: Ring-0 `VuroHIR -> sm_86 PTX` compiler, local self-test,
//! staging bundle generator, and LIVE `sansha-249` RTX 3090 Roofline runner.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

use ptx_general_roofline::{
    build_benchmark_suite, build_oracle_suite, compile_source_to_ptx_for_fn,
    compile_source_to_ptx_with_options, run_live_sansha249, stage_rtx3090_bundle, EmitOptions,
};

fn main() {
    if let Err(e) = run_cli() {
        eprintln!("ERROR: {e}");
        process::exit(1);
    }
}

fn run_cli() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut mode = "self-test".to_string();
    let mut emit_file: Option<PathBuf> = None;
    let mut stage_dir: Option<PathBuf> = None;
    let mut host = "sansha-249".to_string();
    let mut bench_n: u32 = 16_777_216;
    let mut iters: u32 = 20;
    let mut receipt_out = PathBuf::from("rtx3090_verified_receipt.json");
    let mut verify_ir = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--self-test" => mode = "self-test".into(),
            "--run-sansha249" => mode = "run-sansha249".into(),
            "--emit" => {
                i += 1;
                mode = "emit".into();
                emit_file = Some(PathBuf::from(args.get(i).ok_or("--emit requires path")?));
            }
            "--stage" => {
                i += 1;
                mode = "stage".into();
                stage_dir = Some(PathBuf::from(args.get(i).ok_or("--stage requires dir")?));
            }
            "--host" => {
                i += 1;
                host = args.get(i).ok_or("--host requires value")?.clone();
            }
            "--bench-n" => {
                i += 1;
                bench_n = args.get(i).ok_or("--bench-n requires u32")?.parse().map_err(|_| "invalid --bench-n")?;
            }
            "--iters" => {
                i += 1;
                iters = args.get(i).ok_or("--iters requires u32")?.parse().map_err(|_| "invalid --iters")?;
            }
            "--receipt-out" => {
                i += 1;
                receipt_out = PathBuf::from(args.get(i).ok_or("--receipt-out requires path")?);
            }
            "--verify-ir" => verify_ir = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
        i += 1;
    }

    match mode.as_str() {
        "emit" => {
            let p = emit_file.ok_or("missing --emit path")?;
            let src = fs::read_to_string(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
            let opts = EmitOptions { optimize_and_verify_tv: verify_ir, ..EmitOptions::default() };
            let art = compile_source_to_ptx_with_options(&src, None, opts)
                .map_err(|es| es.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))?;
            println!("{}", art.ptx_source);
            eprintln!(
                "[OK] Emitted {} entry point(s) -> PTX {} {} in {} us (tv_verified={}, opt_rewrites={})",
                art.entry_points.len(),
                art.isa_version,
                art.target_arch,
                art.emit_us,
                art.tv_verified_fns,
                art.tv_opt_rewrites
            );
            Ok(())
        }
        "stage" => {
            let dir = stage_dir.ok_or("missing --stage dir")?;
            let m = stage_rtx3090_bundle(&dir, 0xB3E6_2026_0006)?;
            println!(
                "[OK] Staged {} oracle cases + {} bench kernels ({} .ptx files, max_emit={} us) -> {}",
                m.oracle_cases,
                m.bench_kernels,
                m.ptx_files.len(),
                m.max_emit_us,
                m.stage_dir.display()
            );
            Ok(())
        }
        "run-sansha249" => {
            let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let _ = run_live_sansha249(&crate_dir, &host, bench_n, iters, &receipt_out)?;
            println!("[OK] Live RTX 3090 receipt saved -> {}", receipt_out.display());
            Ok(())
        }
        _ => {
            let oracle = build_oracle_suite(0xB3E6_2026_0006);
            let benches = build_benchmark_suite();
            let mut max_us = 0u64;
            for w in &oracle {
                let a = compile_source_to_ptx_for_fn(&w.vuro_source, &w.entry_point)
                    .map_err(|e| format!("{}: {e:?}", w.name))?;
                max_us = max_us.max(a.emit_us);
            }
            for b in &benches {
                let a = compile_source_to_ptx_for_fn(&b.vuro_source, &b.entry_point)
                    .map_err(|e| format!("{}: {e:?}", b.name))?;
                max_us = max_us.max(a.emit_us);
            }
            println!(
                "[OK] Self-test compiled {} oracle + {} bench kernels to PTX 7.8 sm_86 (max_emit={} us, 0 nvcc)",
                oracle.len(),
                benches.len(),
                max_us
            );
            Ok(())
        }
    }
}
