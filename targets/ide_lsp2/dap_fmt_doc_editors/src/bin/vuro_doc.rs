// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI entry point for `vuro-doc` (HTML + Markdown Vuro documentation generator).

use std::path::PathBuf;
use std::process::ExitCode;
use vuro_dap_fmt_doc::{generate_docs, DocFormat};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out_dir = PathBuf::from("target/vuro_doc");
    let mut fmt = DocFormat::Both;
    let mut inputs = Vec::new();
    let mut i = 0;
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
        Err(e) => { eprintln!("vuro-doc error: {}", e); ExitCode::FAILURE }
    }
}
