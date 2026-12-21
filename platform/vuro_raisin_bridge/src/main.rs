// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-raisin-bridge`: zero-LLVM multi-file `.vuro` -> `.rsn` -> Linux ELF64
//! (`VUR-Z-005`, `VUR-Z-012`, `VUR-Z-013`).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use vuro_raisin_bridge::{
    build_and_verify_all_3_isas, compile_vuro_project, compile_vuro_to_raisin, ElfCompileOptions,
    HostcallMode, DEFAULT_RAISIN_ROOT,
};

fn usage() {
    eprintln!("Usage:");
    eprintln!("  vuro-raisin-bridge compile [-I <dir>]... <app.vuro> [--emit-rsn <out.rsn>] [--emit-elf <out.elf>] [--raisin-bin <path>] [--lang-note <TAG>] [--entry <fn>] [--opt O0|O2|O3] [--hostcall-mode auto|os-builtin|raw-syscall]");
    eprintln!("  vuro-raisin-bridge --emit-rsn <in.vuro> <out.rsn> [--entry <fn>]");
    eprintln!("  vuro-raisin-bridge --verify-3isa <in.vuro> <entry_fn> <work_dir> [--raisin-root <dir>]");
}

fn cmd_compile(args: &[String]) -> ExitCode {
    let mut opts = ElfCompileOptions::default();
    let mut entry_file: Option<PathBuf> = None;
    let mut i = 0usize;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-I" | "--include" => {
                i += 1;
                if i >= args.len() { eprintln!("missing path after {a}"); return ExitCode::from(2); }
                opts.include_dirs.push(PathBuf::from(&args[i]));
            }
            s if s.starts_with("-I") && s.len() > 2 => {
                opts.include_dirs.push(PathBuf::from(&s[2..]));
            }
            "--emit-rsn" => {
                i += 1;
                if i >= args.len() { eprintln!("missing path after --emit-rsn"); return ExitCode::from(2); }
                opts.emit_rsn = Some(PathBuf::from(&args[i]));
            }
            "--emit-elf" => {
                i += 1;
                if i >= args.len() { eprintln!("missing path after --emit-elf"); return ExitCode::from(2); }
                opts.emit_elf = Some(PathBuf::from(&args[i]));
            }
            "--raisin-bin" => {
                i += 1;
                if i >= args.len() { eprintln!("missing path after --raisin-bin"); return ExitCode::from(2); }
                opts.raisin_bin = PathBuf::from(&args[i]);
            }
            "--lang-note" => {
                i += 1;
                if i >= args.len() { eprintln!("missing value after --lang-note"); return ExitCode::from(2); }
                opts.lang_note = Some(args[i].clone());
            }
            "--entry" => {
                i += 1;
                if i >= args.len() { eprintln!("missing fn name after --entry"); return ExitCode::from(2); }
                opts.main_entry = Some(args[i].clone());
            }
            "--opt" => {
                i += 1;
                if i >= args.len() { eprintln!("missing opt level after --opt"); return ExitCode::from(2); }
                opts.opt_level = args[i].clone();
            }
            "--hostcall-mode" => {
                i += 1;
                if i >= args.len() { eprintln!("missing mode after --hostcall-mode"); return ExitCode::from(2); }
                opts.hostcall_mode = match args[i].as_str() {
                    "auto" => HostcallMode::Auto,
                    "os-builtin" => HostcallMode::OsBuiltin,
                    "raw-syscall" => HostcallMode::RawSyscall,
                    other => { eprintln!("invalid --hostcall-mode `{other}`"); return ExitCode::from(2); }
                };
            }
            "--raw-syscalls" => {
                opts.hostcall_mode = HostcallMode::RawSyscall;
            }
            s if s.starts_with('-') => {
                eprintln!("unknown option `{s}`");
                return ExitCode::from(2);
            }
            _ => {
                if entry_file.is_some() {
                    eprintln!("unexpected extra positional argument `{a}`");
                    return ExitCode::from(2);
                }
                entry_file = Some(PathBuf::from(a));
            }
        }
        i += 1;
    }

    let Some(entry_path) = entry_file else {
        eprintln!("compile requires an input `.vuro` file");
        usage();
        return ExitCode::from(2);
    };
    if opts.emit_rsn.is_none() && opts.emit_elf.is_none() {
        eprintln!("compile requires at least `--emit-rsn <path>` or `--emit-elf <path>`");
        return ExitCode::from(2);
    }

    match compile_vuro_project(&entry_path, &opts) {
        Ok(rec) => {
            println!(
                "VURO-BRIDGE COMPILE OK: mods={} rodata={} async={} hostcalls={} mode={:?} rsn={}B elf={}B note={} bridge={}us raisin={}us",
                rec.linked_modules.len(),
                rec.rodata_strings,
                rec.async_machines,
                rec.extern_hostcalls,
                rec.effective_hostcall_mode,
                rec.rsn_bytes,
                rec.elf_bytes,
                rec.lang_note_applied.as_deref().unwrap_or("none"),
                rec.bridge_us,
                rec.raisin_us,
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("vuro-raisin-bridge compile failed: {e}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        usage();
        return ExitCode::from(2);
    }

    if args[1] == "compile" {
        return cmd_compile(&args[2..]);
    }

    if args[1] == "--emit-rsn" && args.len() >= 4 {
        let src = match fs::read_to_string(&args[2]) {
            Ok(s) => s,
            Err(e) => { eprintln!("read {}: {e}", args[2]); return ExitCode::from(1); }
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
            Err(e) => { eprintln!("bridge lower failed: {e}"); ExitCode::from(1) }
        }
    } else if args[1] == "--verify-3isa" && args.len() >= 5 {
        let src = match fs::read_to_string(&args[2]) {
            Ok(s) => s,
            Err(e) => { eprintln!("read {}: {e}", args[2]); return ExitCode::from(1); }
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
            Err(e) => { eprintln!("3-ISA verify failed: {e}"); ExitCode::from(1) }
        }
    } else {
        usage();
        ExitCode::from(2)
    }
}
