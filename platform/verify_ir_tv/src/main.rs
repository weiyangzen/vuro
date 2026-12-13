// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-verify-ir` for Alive2-style per-program Translation Validation
//! (`--verify-ir`, `--verify-lean`, `--mutation-kill`, `--selftest`).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use verify_ir_tv::{run_mutation_kill_suite, verify_program_ir_with_options};

fn usage() {
    eprintln!(
        "Usage:\n  vuro-verify-ir --verify-ir <file.vuro>\n  vuro-verify-ir --verify-lean <file.vuro> [--save-witness <out.lean>]\n  vuro-verify-ir --mutation-kill\n  vuro-verify-ir --selftest"
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        process::exit(2);
    }

    match args[0].as_str() {
        "--verify-ir" | "--verify-lean" => {
            let run_lean = args[0] == "--verify-lean";
            if args.len() < 2 {
                usage();
                process::exit(2);
            }
            let src_path = &args[1];
            let mut save_witness: Option<PathBuf> = None;
            let mut i = 2usize;
            while i < args.len() {
                if args[i] == "--save-witness" && i + 1 < args.len() {
                    save_witness = Some(PathBuf::from(&args[i + 1]));
                    i += 2;
                } else {
                    eprintln!("unknown argument: {}", args[i]);
                    process::exit(2);
                }
            }
            let src = match fs::read_to_string(src_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{{\"status\":\"error\",\"message\":\"read failed: {e}\"}}");
                    process::exit(1);
                }
            };
            match verify_program_ir_with_options(&src, run_lean, save_witness.as_deref()) {
                Ok(cert) => {
                    println!("{}", cert.to_json());
                    let ok = cert.is_ok() && (!run_lean || cert.lean_axioms_clean);
                    process::exit(if ok { 0 } else { 1 });
                }
                Err(err) => {
                    eprintln!("{err}");
                    process::exit(1);
                }
            }
        }
        "--mutation-kill" => {
            let rep = run_mutation_kill_suite();
            println!("{}", rep.to_json());
            process::exit(if rep.killed == 20 && rep.survived == 0 { 0 } else { 1 });
        }
        "--selftest" => {
            let demo_src = r#"
module selftest::tv_demo;
@verify(tv)
fn affine_shift(x: i32, y: i32) -> i32 effect(pure) {
    let k = 4;
    let z = (x * k) + (y + 0);
    if true {
        return z - (y - y);
    } else {
        return 999;
    }
}

@verify(tv)
fn sum_bounded(base: i32) -> i32 effect(pure) {
    let mut acc = base + 0;
    for i in 0..4 {
        acc = acc + (i * 2);
    }
    return acc;
}

@fast_math
fn fast_lerp(a: f32, b: f32, t: f32) -> f32 effect(pure) {
    return a + (b - a) * t;
}
"#;
            let cert = verify_program_ir_with_options(demo_src, true, None).expect("selftest verify_program_ir");
            let mut_rep = run_mutation_kill_suite();
            let ok = cert.verified_fns >= 2
                && cert.skipped_fns >= 1
                && cert.refuted_fns == 0
                && cert.lean_verified_fns >= 2
                && cert.lean_axioms_clean
                && mut_rep.killed == 20
                && mut_rep.survived == 0;
            println!(
                "{{\"status\":\"{}\",\"verified_fns\":{},\"skipped_fns\":{},\"refuted_fns\":{},\"lean_verified_fns\":{},\"lean_axioms_clean\":{},\"opt_rewrites\":{},\"mutants_killed\":{},\"mutants_total\":{}}}",
                if ok { "ok" } else { "failed" },
                cert.verified_fns, cert.skipped_fns, cert.refuted_fns,
                cert.lean_verified_fns, cert.lean_axioms_clean, cert.opt_rewrites,
                mut_rep.killed, mut_rep.total
            );
            process::exit(if ok { 0 } else { 1 });
        }
        _ => {
            usage();
            process::exit(2);
        }
    }
}
