// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-adapt` implementing honest profiling-driven `profile`,
//! Ring-1 `oxc_parser` `adapt`, and full live `e2e` workflows.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

use vuro_profile_oxc_adapt::{
    adapt_typescript_source, analyze_cpuprofile_file, format_profile_table,
    materialize_and_verify_harness, profile_node_script, AdaptOptions, EndToEndReceipt,
    HotspotHint, ProfileOptions, ProfileReport,
};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help") {
        print_usage();
        process::exit(if args.is_empty() { 2 } else { 0 });
    }
    let res = match args[0].as_str() {
        "profile" => cmd_profile(&args[1..]),
        "adapt" => cmd_adapt(&args[1..]),
        "e2e" => cmd_e2e(&args[1..]),
        other => Err(format!("unknown subcommand `{other}`")),
    };
    if let Err(e) = res {
        eprintln!("ERROR: {e}");
        process::exit(1);
    }
}

fn print_usage() {
    eprintln!(
        "vuro-adapt (MIG-014: V8 --cpu-prof Profiler + Ring-1 oxc_parser Hot-Kernel Adapter)\n\
Usage:\n\
  vuro-adapt profile [--cpuprofile <file.cpuprofile>] [--json] [--out <report.json>]\n\
                     [--interval-us <N>] [--payload-bytes <fn=bytes>] [--default-payload <bytes>]\n\
                     [-- [node] <script.js|mjs|ts> [args...]]\n\
  vuro-adapt adapt   <input.ts> --out-dir <dir> [--profile <report.json>] [--module <name>]\n\
                     [--functions <f1,f2>] [--build-napi] [--no-profile-filter] [--json]\n\
  vuro-adapt e2e     <input.ts> --workload <script.mjs|ts> --out-dir <dir> [--json]"
    );
}

fn cmd_profile(args: &[String]) -> Result<(), String> {
    let mut opts = ProfileOptions::default();
    let mut cpuprof_file: Option<PathBuf> = None;
    let mut out_json_path: Option<PathBuf> = None;
    let mut as_json = false;
    let mut script_args: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                let mut rest = &args[i + 1..];
                if rest.first().is_some_and(|s| s == "node" || s.ends_with("/node")) {
                    if rest[0].ends_with("/node") {
                        opts.node_bin = Some(rest[0].clone());
                    }
                    rest = &rest[1..];
                }
                script_args = rest.to_vec();
                break;
            }
            "--cpuprofile" if i + 1 < args.len() => {
                cpuprof_file = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--out" if i + 1 < args.len() => {
                out_json_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--interval-us" if i + 1 < args.len() => {
                opts.sample_interval_us = args[i + 1]
                    .parse()
                    .map_err(|_| format!("invalid --interval-us `{}`", args[i + 1]))?;
                i += 2;
            }
            "--default-payload" if i + 1 < args.len() => {
                opts.default_payload_bytes = Some(
                    args[i + 1]
                        .parse()
                        .map_err(|_| format!("invalid --default-payload `{}`", args[i + 1]))?,
                );
                i += 2;
            }
            "--payload-bytes" if i + 1 < args.len() => {
                let spec = &args[i + 1];
                let (fname, bytes_s) = spec
                    .split_once('=')
                    .ok_or_else(|| format!("expected fn=bytes for --payload-bytes, got `{spec}`"))?;
                let bytes: usize = bytes_s
                    .parse()
                    .map_err(|_| format!("invalid byte size `{bytes_s}`"))?;
                opts.payload_hints
                    .entry(fname.to_string())
                    .or_insert_with(HotspotHint::default)
                    .payload_bytes = Some(bytes);
                i += 2;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            other if !other.starts_with('-') => {
                let mut rest = &args[i..];
                if rest[0] == "node" || rest[0].ends_with("/node") {
                    if rest[0].ends_with("/node") {
                        opts.node_bin = Some(rest[0].clone());
                    }
                    rest = &rest[1..];
                }
                script_args = rest.to_vec();
                break;
            }
            other => return Err(format!("unknown profile option `{other}`")),
        }
    }

    let report = if let Some(path) = cpuprof_file {
        analyze_cpuprofile_file(&path, &opts)?
    } else {
        profile_node_script(&script_args, &opts)?
    };

    let json_text = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("serialize profile report: {e}"))?;
    if let Some(out_p) = out_json_path {
        fs::write(&out_p, &json_text)
            .map_err(|e| format!("write {}: {e}", out_p.display()))?;
    }
    if as_json {
        println!("{json_text}");
    } else {
        print!("{}", format_profile_table(&report, 15));
    }
    Ok(())
}

fn cmd_adapt(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("adapt requires <input.ts>".into());
    }
    let input_path = PathBuf::from(&args[0]);
    let mut out_dir: Option<PathBuf> = None;
    let mut profile_path: Option<PathBuf> = None;
    let mut build_napi = false;
    let mut as_json = false;
    let mut opts = AdaptOptions::default();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--out-dir" if i + 1 < args.len() => {
                out_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--profile" if i + 1 < args.len() => {
                profile_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--module" if i + 1 < args.len() => {
                opts.module_name = args[i + 1].clone();
                i += 2;
            }
            "--functions" if i + 1 < args.len() => {
                opts.target_functions = Some(
                    args[i + 1]
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                );
                i += 2;
            }
            "--build-napi" => {
                build_napi = true;
                i += 1;
            }
            "--no-profile-filter" => {
                opts.respect_profile = false;
                i += 1;
            }
            "--include-unexported" => {
                opts.include_unexported = true;
                i += 1;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            other => return Err(format!("unknown adapt option `{other}`")),
        }
    }

    let profile: Option<ProfileReport> = if let Some(pp) = profile_path {
        let raw = fs::read_to_string(&pp).map_err(|e| format!("read {}: {e}", pp.display()))?;
        Some(serde_json::from_str(&raw).map_err(|e| format!("parse profile JSON: {e}"))?)
    } else {
        None
    };

    if let Some(dir) = &out_dir {
        fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        if build_napi {
            opts.compile_napi_to = Some(dir.join("hot_kernels.node").display().to_string());
        }
    }
    opts.source_file_for_harness = Some(input_path.display().to_string());

    let ts_src = fs::read_to_string(&input_path)
        .map_err(|e| format!("read {}: {e}", input_path.display()))?;
    let report = adapt_typescript_source(&ts_src, &input_path, profile.as_ref(), &opts)?;

    if let Some(dir) = &out_dir {
        fs::write(dir.join("hot_kernels.vuro"), &report.vuro_source)
            .map_err(|e| format!("write hot_kernels.vuro: {e}"))?;
        if !report.napi_dts.is_empty() {
            fs::write(dir.join("hot_kernels.d.ts"), &report.napi_dts)
                .map_err(|e| format!("write hot_kernels.d.ts: {e}"))?;
        }
        fs::write(dir.join("diff_harness.mjs"), &report.diff_harness_mjs)
            .map_err(|e| format!("write diff_harness.mjs: {e}"))?;
        let rep_json = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("serialize adapt report: {e}"))?;
        fs::write(dir.join("adapt_report.json"), &rep_json)
            .map_err(|e| format!("write adapt_report.json: {e}"))?;
    }

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report)
                .map_err(|e| format!("serialize adapt report: {e}"))?
        );
    } else {
        println!(
            "vuro-adapt ({}) | source={} | adapted={} (lowered={}, stubs={}) | skip_dynamic={} | keep_in_js={} | elided_bounds={}",
            report.parser,
            report.source_file,
            report.adapted_count,
            report.lowered_kernel_count,
            report.stub_count,
            report.skipped_dynamic_count,
            report.kept_in_js_count,
            report.elided_bounds_checks,
        );
        for f in &report.functions {
            println!("  - {} ({}:{}) -> {}", f.name, f.line, f.column, f.disposition.as_str());
            for r in &f.skip_reasons {
                println!("      [{}] line {}: {}", r.code, r.line, r.message);
            }
        }
    }
    Ok(())
}

fn cmd_e2e(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("e2e requires <input.ts> --workload <script> --out-dir <dir>".into());
    }
    let ts_path = PathBuf::from(&args[0]);
    let mut workload: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut as_json = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--workload" if i + 1 < args.len() => {
                workload = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--out-dir" if i + 1 < args.len() => {
                out_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            other => return Err(format!("unknown e2e option `{other}`")),
        }
    }

    let workload_p = workload.ok_or("e2e requires --workload <script>")?;
    let out_p = out_dir.ok_or("e2e requires --out-dir <dir>")?;
    let prof_opts = ProfileOptions::default();
    let profile = profile_node_script(&[workload_p.display().to_string()], &prof_opts)?;

    let (adapt, diff_harness) = materialize_and_verify_harness(
        &ts_path,
        &out_p,
        Some(&profile),
        AdaptOptions::default(),
        None,
    )?;

    let receipt = EndToEndReceipt {
        profile,
        adapt,
        diff_harness,
        output_dir: Path::new(&out_p).display().to_string(),
    };
    let json_text =
        serde_json::to_string_pretty(&receipt).map_err(|e| format!("serialize e2e receipt: {e}"))?;
    fs::write(out_p.join("e2e_receipt.json"), &json_text)
        .map_err(|e| format!("write e2e_receipt.json: {e}"))?;

    if as_json {
        println!("{json_text}");
    } else {
        print!("{}", format_profile_table(&receipt.profile, 10));
        println!(
            "Adapted: {} kernels (lowered={}, skipped_dynamic={}, kept_in_js={}), elided_bounds={}, addon={}B (zero_node_gyp={}), parity_ok={}",
            receipt.adapt.adapted_count,
            receipt.adapt.lowered_kernel_count,
            receipt.adapt.skipped_dynamic_count,
            receipt.adapt.kept_in_js_count,
            receipt.adapt.elided_bounds_checks,
            receipt.adapt.napi_addon_bytes.unwrap_or(0),
            receipt.adapt.zero_node_gyp,
            receipt.diff_harness.parity_ok,
        );
    }
    Ok(())
}
