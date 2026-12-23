// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stdio entry point for `vuro-lsp` (Vuro v2.0 Language Server Protocol 3.17).

use std::io;
use std::process::ExitCode;
use vuro_lsp_v2::LspServer;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("vuro-lsp 2.0.0 (LSP 3.17)");
        return ExitCode::SUCCESS;
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut server = LspServer::new();
    match server.run_stdio(stdin.lock(), stdout.lock()) {
        Ok(0) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
