// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI entry point for `vuro-fmt` (canonical idempotent Vuro formatter).

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use vuro_dap_fmt_doc::format_vuro;

fn collect_vuro(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_file() {
        if p.extension().and_then(|e| e.to_str()) == Some("vuro") { out.push(p.to_path_buf()); }
    } else if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            let ep = e.path();
            if ep.is_dir() {
                let n = ep.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if !n.starts_with('.') && n != "target" { collect_vuro(&ep, out); }
            } else if ep.extension().and_then(|s| s.to_str()) == Some("vuro") {
                out.push(ep);
            }
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let check = args.iter().any(|a| a == "--check");
    let write = args.iter().any(|a| a == "--write" || a == "-w");
    let use_stdin = args.iter().any(|a| a == "--stdin");
    if use_stdin {
        let mut buf = String::new();
        if io::stdin().read_to_string(&mut buf).is_err() { return ExitCode::FAILURE; }
        print!("{}", format_vuro(&buf));
        return ExitCode::SUCCESS;
    }
    let paths: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with('-')).map(PathBuf::from).collect();
    let mut files = Vec::new();
    for p in &paths { collect_vuro(p, &mut files); }
    files.sort();
    let mut unformatted = 0usize;
    for f in &files {
        let Ok(src) = fs::read_to_string(f) else { eprintln!("failed to read {}", f.display()); return ExitCode::FAILURE; };
        let formatted = format_vuro(&src);
        if check {
            if src != formatted {
                eprintln!("needs formatting: {}", f.display());
                unformatted += 1;
            }
        } else if write {
            if src != formatted && fs::write(f, &formatted).is_err() {
                eprintln!("failed to write {}", f.display());
                return ExitCode::FAILURE;
            }
        } else {
            print!("{}", formatted);
        }
    }
    if check && unformatted > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}
