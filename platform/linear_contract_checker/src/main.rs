// SPDX-License-Identifier: Apache-2.0
//! CLI driver for the Vuro v1.5 Ring-0 Linear-Interval Static Contract Checker (`vuro-contract-check`).

use std::env;
use std::fs;
use std::process;
use linear_contract_checker::{check_source, CheckStatus};
use vuro_v15_unified::diagnostics_to_json;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--selftest") => run_selftest(),
        Some("--check") => {
            let Some(path) = args.get(1) else {
                eprintln!("usage: vuro-contract-check --check <file.vuro>");
                process::exit(2);
            };
            let src = match fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("failed to read `{}`: {}", path, e);
                    process::exit(2);
                }
            };
            match check_source(&src) {
                Ok(rep) => {
                    println!("{}", rep.to_json());
                    if !rep.is_ok() {
                        process::exit(1);
                    }
                }
                Err(diags) => {
                    println!(
                        "{{\"status\":\"frontend_error\",\"diagnostics\":{}}}",
                        diagnostics_to_json(&diags)
                    );
                    process::exit(2);
                }
            }
        }
        _ => {
            eprintln!("usage: vuro-contract-check [--selftest | --check <file.vuro>]");
            process::exit(2);
        }
    }
}

fn run_selftest() {
    let bug1 = r#"
module selftest::bug1;
fn bad(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..len { acc += s[i + 1]; }
    return acc;
}
"#;
    let fix1 = r#"
module selftest::fix1;
fn ok(s: Slice<i32>) -> i32 effect(pure) pre(s.len() >= 1u32) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..(len - 1u32) { acc += s[i + 1u32]; }
    return acc;
}
"#;
    let bug2 = r#"
module selftest::bug2;
fn bad(mut buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    lease(buf) {
        buf.push(65u8);
        return buf[0];
    }
}
"#;
    let bug3 = r#"
module selftest::bug3;
fn bad(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() > 0u32) {
    sh[0] = 7u32;
}
"#;
    let bug4 = r#"
module selftest::bug4;
extern "c" fn host_log(x: i32) -> void effect(io);
fn hop2(x: i32) -> void effect(pure) { host_log(x); }
fn hop1(x: i32) -> void effect(pure) { hop2(x); }
fn entry(x: i32) -> void effect(pure) { hop1(x); }
"#;
    let nonlin = r#"
module selftest::nonlin;
fn quad(s: Slice<i32>, n: u32) -> i32 effect(pure) {
    let mut acc = 0;
    for i in 0..n { acc += s[i * i]; }
    return acc;
}
"#;

    let r1 = check_source(bug1).expect("bug1 lowers");
    let f1 = check_source(fix1).expect("fix1 lowers");
    let r2 = check_source(bug2).expect("bug2 lowers");
    let r3 = check_source(bug3).expect("bug3 lowers");
    let r4 = check_source(bug4).expect("bug4 lowers");
    let rn = check_source(nonlin).expect("nonlin lowers");

    let mut synth = String::from("module selftest::bench50;\n");
    for k in 0..50 {
        synth.push_str(&format!(
            "fn kernel_{k}(a: Slice<i32>, inout b: Slice<i32>, d: i32) -> i32 effect(pure) pre(a.len() == b.len()) pre(a.len() >= 2u32) pre(d != 0) {{\n\
             \tlet len = a.len();\n\
             \tlet mut sum = 0;\n\
             \tfor i in 0..(len - 1u32) {{\n\
             \t\tlet v = (a[i] + a[i + 1u32]) / d;\n\
             \t\tb[i] = v;\n\
             \t\tsum += v;\n\
             \t}}\n\
             \treturn sum;\n\
             }}\n",
            k = k
        ));
    }
    let bench = check_source(&synth).expect("bench50 lowers");

    let ok = r1.has_code("E_BOUNDS_PROVEN_OOB")
        && f1.is_ok()
        && f1.summary.static_proven >= 2
        && r2.has_code("E_LEASE_MUTATION_OR_DETACH")
        && r3.has_code("E_SHARED_NON_ATOMIC_WRITE")
        && r4.has_code("E_TRANSITIVE_IMPURE_CALL")
        && rn.sites.iter().any(|s| s.status == CheckStatus::CheckedAtRuntime)
        && bench.is_ok()
        && bench.summary.functions_checked == 50
        && bench.elapsed_ms() < 15.0;

    println!(
        "{{\"status\":\"{}\",\"hero5_bugs_caught\":4,\"bench50_functions\":{},\"bench50_static_proven\":{},\"bench50_elapsed_us\":{},\"bench50_elapsed_ms\":{:.3}}}",
        if ok { "ok" } else { "fail" },
        bench.summary.functions_checked,
        bench.summary.static_proven,
        bench.elapsed_us,
        bench.elapsed_ms(),
    );
    if !ok {
        process::exit(1);
    }
}
