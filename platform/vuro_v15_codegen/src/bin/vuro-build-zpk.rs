// SPDX-License-Identifier: Apache-2.0
//! `vuro-build-zpk` CLI binary (`VUR-Z-015`): packs and fail-closed verifies signed `.zpk`
//! (`112B VRB2` + `148B` Ed25519 `VEAT` + `32`-bit `ZCap` + `SubpageCage` `<= 12 KiB` +
//! optional `Wasm32-SIMD128` fallback).

use std::{env, process};
use vuro_v15_codegen::zpk_cli::run_zpk_cli;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match run_zpk_cli(&args) {
        Ok(out) => {
            println!("{out}");
        }
        Err(err) => {
            eprintln!("vuro-build-zpk error: {err}");
            process::exit(1);
        }
    }
}
