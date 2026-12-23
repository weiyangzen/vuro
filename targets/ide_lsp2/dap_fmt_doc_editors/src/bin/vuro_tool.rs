// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unified `vuro` developer subcommand dispatcher (`vuro fmt`, `vuro doc`, `vuro dap`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use vuro_dap_fmt_doc::{format_vuro, generate_docs, DapServer, DocFormat};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("dap") => {
            let (stdin, stdout) = (io::stdin(), io::stdout());
            let mut srv = DapServer::new();
            if srv.run_stdio(stdin.lock(), stdout.lock()).unwrap_or(1) == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        Some("fmt") => run_fmt(&args[1..]),
        Some("doc") => run_doc(&args[1..]),
        _ => {
            eprintln!("Usage: vuro <fmt [--check|--write] <paths...> | doc [--out <dir>] <paths...> | dap>");
            ExitCode::FAILURE
        }
    }
}

fn run_fmt(args: &[String]) -> ExitCode {
    let check = args.iter().any(|a| a == "--check");
    let write = args.iter().any(|a| a == "--write" || a == "-w");
    let mut files = Vec::new();
    for p in args.iter().filter(|a| !a.starts_with('-')).map(Path::new) {
        collect(p, &mut files);
    }
    files.sort();
    let mut dirty = 0usize;
    for f in &files {
        let Ok(src) = fs::read_to_string(f) else { return ExitCode::FAILURE; };
        let out = format_vuro(&src);
        if check { if src != out { eprintln!("diff: {}", f.display()); dirty += 1; } }
        else if write { if src != out && fs::write(f, &out).is_err() { return ExitCode::FAILURE; } }
        else { print!("{}", out); }
    }
    if check && dirty > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn run_doc(args: &[String]) -> ExitCode {
    let (mut out_dir, mut fmt, mut inputs, mut i) = (PathBuf::from("target/vuro_doc"), DocFormat::Both, Vec::new(), 0);
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" if i + 1 < args.len() => { out_dir = PathBuf::from(&args[i + 1]); i += 2; }
            "--format" if i + 1 < args.len() => {
                fmt = match args[i + 1].as_str() { "html" => DocFormat::Html, "md" => DocFormat::Markdown, _ => DocFormat::Both };
                i += 2;
            }
            s if !s.starts_with('-') => { inputs.push(PathBuf::from(s)); i += 1; }
            _ => { i += 1; }
        }
    }
    if inputs.is_empty() { inputs.push(PathBuf::from(".")); }
    match generate_docs(&inputs, &out_dir, fmt) {
        Ok(sum) => {
            println!("{{\"status\":\"ok\",\"modules\":{},\"items\":{},\"html_files\":{},\"md_files\":{}}}", sum.modules_documented, sum.items_documented, sum.html_files.len(), sum.md_files.len());
            ExitCode::SUCCESS
        }
        Err(e) => { eprintln!("{}", e); ExitCode::FAILURE }
    }
}

fn collect(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_file() {
        if p.extension().and_then(|e| e.to_str()) == Some("vuro") { out.push(p.to_path_buf()); }
    } else if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            let ep = e.path();
            if ep.is_dir() {
                let n = ep.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if !n.starts_with('.') && n != "target" { collect(&ep, out); }
            } else if ep.extension().and_then(|s| s.to_str()) == Some("vuro") { out.push(ep); }
        }
    }
}
