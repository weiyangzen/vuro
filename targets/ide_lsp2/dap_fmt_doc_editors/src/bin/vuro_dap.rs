// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stdio entry point for `vuro-dap` (Vuro v2.0 Debug Adapter Protocol Server).

use std::io;
use std::process::ExitCode;
use vuro_dap_fmt_doc::DapServer;

fn main() -> ExitCode {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("vuro-dap 2.0.0 (DAP 1.65)");
        return ExitCode::SUCCESS;
    }
    let (stdin, stdout) = (io::stdin(), io::stdout());
    let mut srv = DapServer::new();
    match srv.run_stdio(stdin.lock(), stdout.lock()) {
        Ok(0) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
