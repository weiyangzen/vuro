// SPDX-License-Identifier: Apache-2.0
//! Unified Ring-0 Native `vuro` CLI (`check`, `run`, `build`, `fmt`, `verify-ir`, `verify-vrb`, `version`).

use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{self, Command};

use linear_contract_checker::{check_module, check_source};
use vuro_v15_codegen::{
    c_fn_name, compile_c11_executable, compile_napi_addon_with_options, emit_napi_dts,
    unpack_and_verify_vrb2, C11BuildProfile, NapiLinkOptions,
};
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::{compile_source, diagnostics_to_json, verify_hir_module, HirType, PrimType};
use vuro_web_compiler::fmt::format_source;
#[cfg(feature = "webgl2-simd")]
use vuro_web_compiler::pipeline::{compile_glsl300_source, compile_simd_wasm};
use vuro_web_compiler::pipeline::{
    check_vuro_json, compile_c11_source, compile_wasm_bundle, compile_wgsl_source, eval_ref_fn,
    resolve_entry_fn, verify_ir_json, wasm_meta_json,
};
use vuro_web_compiler::VURO_VERSION;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_help();
        process::exit(0);
    }
    let code = match args[0].as_str() {
        "check" => cmd_check(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "build" => cmd_build(&args[1..]),
        "fmt" => cmd_fmt(&args[1..]),
        "verify-ir" => cmd_verify_ir(&args[1..]),
        "verify-vrb" => cmd_verify_vrb(&args[1..]),
        "version" | "--version" | "-V" => {
            println!("vuro {} (Ring-0 unified Vuro v1.6 CLI)", VURO_VERSION);
            0
        }
        "help" | "--help" | "-h" => {
            print_help();
            0
        }
        other => {
            eprintln!("error: unknown subcommand `{}` (run `vuro --help`)", other);
            2
        }
    };
    process::exit(code);
}

fn print_help() {
    println!(
        "vuro {} — Unified Ring-0 Vuro v1.6 Compiler & Contract Checker\n\n\
USAGE:\n\
    vuro <COMMAND> [OPTIONS]\n\n\
COMMANDS:\n\
    check [--json] <file.vuro>\n\
        Type-check, verify Anti-Cartesian laws, and run <15 ms linear-interval contract checker.\n\
    run <file.vuro> [--fn <name>] [--backend ref|c11|wasm] [--json]\n\
        Compile and execute a zero-arg entry function via RefEval, ISO C11, or Wasm32 (Node.js).\n\
    build <file.vuro> --target <wasm|wasm32-simd128|wasm32-scalar|glsl300|wgsl|c11|native|napi|vrb>[,...] -o <out|dir> [OPTIONS]\n\
        Emit Wasm32/SIMD128/Scalar/VRB2, GLSL ES 3.00, WebGPU WGSL, or ISO C11/native/N-API v8.\n\
        Options: --interface <spec.web.json> --dts <out.d.ts> --vrb <out.vrb> --manifest <out.json> --opt O0|O1|O3 --universal2 --fn <entry> --verify-ir\n\
    fmt [--check] [--stdout] [-w|--write] <file.vuro | ->\n\
        Deterministic canonical formatter for Vuro source files.\n\
    verify-ir [--json] <file.vuro>\n\
        Verify typed VuroHIR, Auto-SoA layouts, Anti-Cartesian laws, and static contracts.\n\
    verify-vrb <file.vrb> [--extract-wasm <out.wasm>]\n\
        Verify SHA-256 integrity, capability mask, and \\0asm payload of a VRB2 envelope.\n\
    version | --version | -V\n\
        Print CLI version.\n\
    help | --help | -h\n\
        Show this help text.",
        VURO_VERSION
    );
}

fn read_source_arg(path: &str) -> Result<String, i32> {
    if path == "-" {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf).map_err(|e| {
            eprintln!("error: failed to read stdin: {}", e);
            2
        })?;
        return Ok(buf);
    }
    fs::read_to_string(path).map_err(|e| {
        eprintln!("error: failed to read `{}`: {}", path, e);
        2
    })
}

fn cmd_check(args: &[String]) -> i32 {
    let (mut json_mode, mut file) = (false, None::<String>);
    for a in args {
        match a.as_str() {
            "--json" => json_mode = true,
            s if s.starts_with('-') && s != "-" => {
                eprintln!("error: unknown `check` flag `{}`", s);
                return 2;
            }
            s => file = Some(s.to_string()),
        }
    }
    let Some(path) = file else {
        eprintln!("usage: vuro check [--json] <file.vuro>");
        return 2;
    };
    let Ok(src) = read_source_arg(&path) else { return 2; };

    if json_mode {
        let (ok, json) = check_vuro_json(&src);
        println!("{}", json);
        return if ok { 0 } else if json.contains("\"frontend_error\"") { 2 } else { 1 };
    }

    match check_source(&src) {
        Ok(report) => {
            if report.is_ok() {
                println!(
                    "ok: `{}` ({} fns, {} static_proven, {} checked_at_runtime, {:.3} ms)",
                    report.module_name,
                    report.summary.functions_checked,
                    report.summary.static_proven,
                    report.summary.checked_at_runtime,
                    report.elapsed_ms(),
                );
                0
            } else {
                for d in &report.diagnostics {
                    eprintln!("error {}", d);
                }
                1
            }
        }
        Err(diags) => {
            for d in &diags {
                eprintln!("error {}", d);
            }
            2
        }
    }
}

fn cmd_verify_ir(args: &[String]) -> i32 {
    let (mut json_mode, mut file) = (false, None::<String>);
    for a in args {
        match a.as_str() {
            "--json" => json_mode = true,
            s if s.starts_with('-') && s != "-" => {
                eprintln!("error: unknown `verify-ir` flag `{}`", s);
                return 2;
            }
            s => file = Some(s.to_string()),
        }
    }
    let Some(path) = file else {
        eprintln!("usage: vuro verify-ir [--json] <file.vuro>");
        return 2;
    };
    let Ok(src) = read_source_arg(&path) else { return 2; };
    let (ok, json) = verify_ir_json(&src);
    if json_mode || !ok {
        println!("{}", json);
    } else {
        println!("ok: verify-ir passed ({})", json);
    }
    if ok { 0 } else { 1 }
}

fn cmd_verify_vrb(args: &[String]) -> i32 {
    let (mut vrb_path, mut extract_wasm) = (None::<String>, None::<String>);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--extract-wasm" if i + 1 < args.len() => {
                extract_wasm = Some(args[i + 1].clone());
                i += 2;
            }
            s if s.starts_with('-') => {
                eprintln!("error: unknown `verify-vrb` flag `{}`", s);
                return 2;
            }
            s => {
                vrb_path = Some(s.to_string());
                i += 1;
            }
        }
    }
    let Some(path) = vrb_path else {
        eprintln!("usage: vuro verify-vrb <file.vrb> [--extract-wasm <out.wasm>]");
        return 2;
    };
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: read `{}`: {}", path, e);
            return 2;
        }
    };
    match unpack_and_verify_vrb2(&bytes) {
        Ok(v) => {
            if let Some(out_p) = extract_wasm {
                if let Err(e) = fs::write(&out_p, &v.wasm_bytes) {
                    eprintln!("error: write `{}`: {}", out_p, e);
                    return 2;
                }
            }
            println!(
                "{{\"status\":\"ok\",\"version\":{},\"target_isa\":{},\"capability_mask\":{},\"wasm_bytes\":{},\"sha256\":\"{}\"}}",
                v.version, v.target_isa, v.capability_mask, v.wasm_bytes.len(), v.sha256_hex,
            );
            0
        }
        Err(e) => {
            eprintln!("error: VRB2 verification failed: {}", e);
            1
        }
    }
}

fn cmd_fmt(args: &[String]) -> i32 {
    let (mut check_only, mut to_stdout, mut file) = (false, false, None::<String>);
    for a in args {
        match a.as_str() {
            "--check" => check_only = true,
            "--stdout" => to_stdout = true,
            "-w" | "--write" => to_stdout = false,
            s if s.starts_with('-') && s != "-" => {
                eprintln!("error: unknown `fmt` flag `{}`", s);
                return 2;
            }
            s => file = Some(s.to_string()),
        }
    }
    let Some(path) = file else {
        eprintln!("usage: vuro fmt [--check] [--stdout] [-w|--write] <file.vuro | ->");
        return 2;
    };
    let Ok(src) = read_source_arg(&path) else { return 2; };
    let formatted = match format_source(&src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: format failed: {}", e);
            return 2;
        }
    };
    if check_only {
        if src == formatted {
            println!("ok: `{}` is canonically formatted", path);
            return 0;
        }
        eprintln!("error: `{}` is not canonically formatted (run `vuro fmt {}`)", path, path);
        return 1;
    }
    if to_stdout || path == "-" {
        print!("{}", formatted);
        return 0;
    }
    if let Err(e) = fs::write(&path, formatted) {
        eprintln!("error: write `{}`: {}", path, e);
        return 2;
    }
    println!("formatted `{}`", path);
    0
}

fn make_temp_path(stem: &str, ext: &str) -> PathBuf {
    let pid = process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!("vuro_cli_{}_{}_{}.{}", stem, pid, nanos, ext))
}

fn wrap_c11_main(c_src: &str, fn_name: &str, ret: &HirType) -> Result<String, String> {
    let cf = c_fn_name(fn_name);
    let mut full = c_src.to_string();
    full.push_str("\nint main(void) {\n");
    match ret {
        HirType::Prim(PrimType::I32) => full.push_str(&format!("    printf(\"%d\\n\", {cf}());\n")),
        HirType::Prim(PrimType::I64) => full.push_str(&format!("    printf(\"%lld\\n\", (long long){cf}());\n")),
        HirType::Prim(PrimType::U32) | HirType::Prim(PrimType::U8) => {
            full.push_str(&format!("    printf(\"%u\\n\", (unsigned){cf}());\n"))
        }
        HirType::Prim(PrimType::U64) => full.push_str(&format!("    printf(\"%llu\\n\", (unsigned long long){cf}());\n")),
        HirType::Prim(PrimType::F32) => full.push_str(&format!(
            "    float r = {cf}(); uint32_t b; memcpy(&b, &r, 4); printf(\"%.9g 0x%08x\\n\", (double)r, b);\n"
        )),
        HirType::Prim(PrimType::F64) => full.push_str(&format!(
            "    double r = {cf}(); uint64_t b; memcpy(&b, &r, 8); printf(\"%.17g 0x%016llx\\n\", r, (unsigned long long)b);\n"
        )),
        HirType::Prim(PrimType::Bool) => {
            full.push_str(&format!("    printf(\"%s\\n\", {cf}() ? \"true\" : \"false\");\n"))
        }
        HirType::Prim(PrimType::Void) => full.push_str(&format!("    {cf}();\n    printf(\"void\\n\");\n")),
        other => {
            return Err(format!(
                "native C11 runner requires primitive return type, got `{}`",
                other.display_name()
            ))
        }
    }
    full.push_str("    return 0;\n}\n");
    Ok(full)
}

fn cmd_run(args: &[String]) -> i32 {
    let (mut file, mut entry_fn, mut backend, mut json_mode) =
        (None::<String>, None::<String>, "ref".to_string(), false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fn" if i + 1 < args.len() => { entry_fn = Some(args[i + 1].clone()); i += 2; }
            "--backend" if i + 1 < args.len() => { backend = args[i + 1].clone(); i += 2; }
            "--json" => { json_mode = true; i += 1; }
            s if s.starts_with('-') && s != "-" => {
                eprintln!("error: unknown `run` flag `{}`", s);
                return 2;
            }
            s => { file = Some(s.to_string()); i += 1; }
        }
    }
    let Some(path) = file else {
        eprintln!("usage: vuro run <file.vuro> [--fn <name>] [--backend ref|c11|wasm] [--json]");
        return 2;
    };
    let Ok(src) = read_source_arg(&path) else { return 2; };

    match backend.as_str() {
        "ref" => match eval_ref_fn(&src, entry_fn.as_deref()) {
            Ok(sum) => {
                if json_mode { println!("{}", sum.to_json()); } else { println!("{}", sum.display_line()); }
                0
            }
            Err(e) => { eprintln!("error: {}", e); 1 }
        },
        "c11" => {
            let out = match compile_c11_source(&src) {
                Ok(o) => o,
                Err(e) => { eprintln!("error: {}", e); return 1; }
            };
            let fn_name = match resolve_entry_fn(&out.module, entry_fn.as_deref()) {
                Ok(n) => n,
                Err(e) => { eprintln!("error: {}", e); return 1; }
            };
            let f = out.module.find_fn(&fn_name).unwrap();
            let full = match wrap_c11_main(&out.c11.source, &f.name, &f.ret) {
                Ok(c) => c,
                Err(e) => { eprintln!("error: {}", e); return 1; }
            };
            let bin = make_temp_path("run_c11", "bin");
            if let Err(e) = compile_c11_executable(&full, &bin, C11BuildProfile::DevO1) {
                eprintln!("error: C11 compile failed: {}", e);
                return 1;
            }
            let exec = Command::new(&bin).output();
            let _ = fs::remove_file(&bin);
            match exec {
                Ok(o) if o.status.success() => {
                    let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if json_mode {
                        println!(
                            "{{\"status\":\"ok\",\"backend\":\"c11\",\"fn\":\"{}\",\"output\":\"{}\"}}",
                            json_escape(&fn_name), json_escape(&stdout)
                        );
                    } else {
                        println!("{}", stdout);
                    }
                    0
                }
                Ok(o) => { eprintln!("error: C11 run failed: {}", String::from_utf8_lossy(&o.stderr)); 1 }
                Err(e) => { eprintln!("error: exec C11 binary: {}", e); 1 }
            }
        }
        "wasm" => {
            let out = match compile_wasm_bundle(&src) {
                Ok(o) => o,
                Err(e) => { eprintln!("error: {}", e); return 1; }
            };
            let fn_name = match resolve_entry_fn(&out.module, entry_fn.as_deref()) {
                Ok(n) => n,
                Err(e) => { eprintln!("error: {}", e); return 1; }
            };
            let ret_kind = match &out.module.find_fn(&fn_name).unwrap().ret {
                HirType::Prim(PrimType::F32) => "f32",
                HirType::Prim(PrimType::F64) => "f64",
                HirType::Prim(PrimType::U32) | HirType::Prim(PrimType::U8) => "u32",
                HirType::Prim(PrimType::U64) => "u64",
                HirType::Prim(PrimType::Bool) => "bool",
                HirType::Prim(PrimType::Void) => "void",
                _ => "i32",
            };
            let wasm_tmp = make_temp_path("run_wasm", "wasm");
            if let Err(e) = fs::write(&wasm_tmp, &out.wasm.bytes) {
                eprintln!("error: write temp wasm: {}", e);
                return 2;
            }
            let js = r#"
const fs = require("fs");
(async () => {
  const { instance } = await WebAssembly.instantiate(fs.readFileSync(process.argv[1]));
  const r = instance.exports[process.argv[2]]();
  const k = process.argv[3];
  if (k === "f32") {
    const dv = new DataView(new ArrayBuffer(4)); dv.setFloat32(0, r, true);
    console.log(r + " 0x" + dv.getUint32(0, true).toString(16).padStart(8, "0"));
  } else if (k === "f64") {
    const dv = new DataView(new ArrayBuffer(8)); dv.setFloat64(0, r, true);
    console.log(r + " 0x" + dv.getBigUint64(0, true).toString(16).padStart(16, "0"));
  } else if (k === "u32") console.log(String(r >>> 0));
  else if (k === "u64") console.log(String(BigInt.asUintN(64, r)));
  else if (k === "bool") console.log(r ? "true" : "false");
  else if (k === "void") console.log("void");
  else console.log(String(r));
})().catch((e) => { console.error(e); process.exit(1); });
"#;
            let exec = Command::new("node")
                .arg("-e")
                .arg(js)
                .arg(&wasm_tmp)
                .arg(&fn_name)
                .arg(ret_kind)
                .output();
            let _ = fs::remove_file(&wasm_tmp);
            match exec {
                Ok(o) if o.status.success() => {
                    let stdout = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if json_mode {
                        println!(
                            "{{\"status\":\"ok\",\"backend\":\"wasm\",\"fn\":\"{}\",\"output\":\"{}\",\"wasm_bytes\":{}}}",
                            json_escape(&fn_name), json_escape(&stdout), out.wasm.bytes.len()
                        );
                    } else {
                        println!("{}", stdout);
                    }
                    0
                }
                Ok(o) => { eprintln!("error: node wasm run failed: {}", String::from_utf8_lossy(&o.stderr)); 1 }
                Err(e) => { eprintln!("error: failed to spawn node: {}", e); 1 }
            }
        }
        other => {
            eprintln!("error: unknown backend `{}` (expected ref|c11|wasm)", other);
            2
        }
    }
}

fn cmd_build(args: &[String]) -> i32 {
    let (mut file, mut target, mut out_path) = (None::<String>, None::<String>, None::<String>);
    let (mut dts_path, mut vrb_path, mut manifest_path, mut iface_path) =
        (None::<String>, None::<String>, None::<String>, None::<String>);
    let (mut entry_fn, mut verify_ir, mut universal2) = (None::<String>, false, false);
    let mut profile = C11BuildProfile::ReleaseO3;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--target" | "-t" if i + 1 < args.len() => { target = Some(args[i + 1].clone()); i += 2; }
            "-o" | "--out" if i + 1 < args.len() => { out_path = Some(args[i + 1].clone()); i += 2; }
            "--interface" if i + 1 < args.len() => { iface_path = Some(args[i + 1].clone()); i += 2; }
            "--dts" if i + 1 < args.len() => { dts_path = Some(args[i + 1].clone()); i += 2; }
            "--vrb" if i + 1 < args.len() => { vrb_path = Some(args[i + 1].clone()); i += 2; }
            "--manifest" if i + 1 < args.len() => { manifest_path = Some(args[i + 1].clone()); i += 2; }
            "--fn" | "--entry" if i + 1 < args.len() => { entry_fn = Some(args[i + 1].clone()); i += 2; }
            "--opt" if i + 1 < args.len() => {
                profile = match args[i + 1].as_str() {
                    "O0" | "-O0" => C11BuildProfile::DevO0,
                    "O1" | "-O1" => C11BuildProfile::DevO1,
                    "O3" | "-O3" => C11BuildProfile::ReleaseO3,
                    other => { eprintln!("error: unknown --opt `{}`", other); return 2; }
                };
                i += 2;
            }
            "--verify-ir" => { verify_ir = true; i += 1; }
            "--universal2" => { universal2 = true; i += 1; }
            s if s.starts_with('-') && s != "-" => {
                eprintln!("error: unknown `build` flag `{}`", s);
                return 2;
            }
            s => { file = Some(s.to_string()); i += 1; }
        }
    }
    let (Some(path), Some(tgt_raw), Some(out_p)) = (file, target, out_path) else {
        eprintln!("usage: vuro build <file.vuro> --target <wasm|wasm32-simd128|wasm32-scalar|glsl300|wgsl|c11|native|napi|vrb>[,...] -o <out|dir>");
        return 2;
    };
    let Ok(src) = read_source_arg(&path) else { return 2; };
    let iface_src = match iface_path {
        Some(ref ip) => match fs::read_to_string(ip) {
            Ok(s) => Some(s),
            Err(e) => { eprintln!("error: read --interface `{}`: {}", ip, e); return 2; }
        },
        None => None,
    };

    if verify_ir {
        let (ok, ir_json) = verify_ir_json(&src);
        if !ok {
            eprintln!("error: --verify-ir failed: {}", ir_json);
            return 1;
        }
    }

    let targets: Vec<&str> = tgt_raw.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    let multi = targets.len() > 1 || out_p.ends_with('/') || PathBuf::from(&out_p).is_dir();
    let stem = PathBuf::from(&path).file_stem().and_then(|s| s.to_str()).unwrap_or("module").to_string();
    if multi {
        if let Err(e) = fs::create_dir_all(&out_p) { eprintln!("error: mkdir `{}`: {}", out_p, e); return 2; }
    }
    let resolve_out = |default_ext: &str| -> String {
        if !multi { out_p.clone() } else { PathBuf::from(&out_p).join(format!("{stem}.{default_ext}")).display().to_string() }
    };

    for tgt in targets {
        let rc = match tgt {
            "wasm" => match compile_wasm_bundle(&src) {
                Ok(out) => {
                    let dst = resolve_out("wasm");
                    if let Err(e) = fs::write(&dst, &out.wasm.bytes) { eprintln!("error: write `{}`: {}", dst, e); return 2; }
                    if let Some(ref dp) = dts_path {
                        if let Err(e) = fs::write(dp, &out.dts) { eprintln!("error: write `{}`: {}", dp, e); return 2; }
                    }
                    if let Some(ref vp) = vrb_path {
                        if let Err(e) = fs::write(vp, &out.vrb2) { eprintln!("error: write `{}`: {}", vp, e); return 2; }
                    }
                    println!("{}", wasm_meta_json(&out));
                    0
                }
                Err(e) => { eprintln!("error: {}", e); 1 }
            },
            #[cfg(feature = "webgl2-simd")]
            "wasm32-simd128" | "wasm32-scalar" => {
                let simd = tgt == "wasm32-simd128";
                match compile_simd_wasm(&src, iface_src.as_deref(), entry_fn.as_deref(), simd) {
                    Ok((bytes, n)) => {
                        let dst = resolve_out(if simd { "simd128.wasm" } else { "scalar.wasm" });
                        if let Err(e) = fs::write(&dst, &bytes) { eprintln!("error: write `{}`: {}", dst, e); return 2; }
                        println!("{{\"status\":\"ok\",\"target\":\"{}\",\"out\":\"{}\",\"wasm_bytes\":{},\"kernels\":{}}}", tgt, json_escape(&dst), bytes.len(), n);
                        0
                    }
                    Err(e) => { eprintln!("error: {}", e); 1 }
                }
            }
            #[cfg(feature = "webgl2-simd")]
            "glsl300" => {
                let Some(ref isrc) = iface_src else {
                    eprintln!("error: --target glsl300 requires --interface <spec.web.json>");
                    return 2;
                };
                match compile_glsl300_source(&src, isrc) {
                    Ok(stages) => {
                        let dst = resolve_out("glsl");
                        let text = stages.iter().map(|(e, st, gl)| format!("// stage: {st} ({e})\n{gl}")).collect::<Vec<_>>().join("\n");
                        if let Err(e) = fs::write(&dst, &text) { eprintln!("error: write `{}`: {}", dst, e); return 2; }
                        println!("{{\"status\":\"ok\",\"target\":\"glsl300\",\"out\":\"{}\",\"stages\":{},\"glsl_bytes\":{}}}", json_escape(&dst), stages.len(), text.len());
                        0
                    }
                    Err(e) => { eprintln!("error: {}", e); 1 }
                }
            }
            "vrb" => match compile_wasm_bundle(&src) {
                Ok(out) => {
                    let dst = resolve_out("vrb");
                    if let Err(e) = fs::write(&dst, &out.vrb2) { eprintln!("error: write `{}`: {}", dst, e); return 2; }
                    if let Some(ref dp) = dts_path {
                        if let Err(e) = fs::write(dp, &out.dts) { eprintln!("error: write `{}`: {}", dp, e); return 2; }
                    }
                    println!("{}", wasm_meta_json(&out));
                    0
                }
                Err(e) => { eprintln!("error: {}", e); 1 }
            },
            "c11" => match compile_c11_source(&src) {
                Ok(out) => {
                    let dst = resolve_out("c");
                    if let Err(e) = fs::write(&dst, &out.c11.source) { eprintln!("error: write `{}`: {}", dst, e); return 2; }
                    println!(
                        "{{\"status\":\"ok\",\"target\":\"c11\",\"c11_bytes\":{},\"emit_us\":{},\"elided_bounds\":{},\"runtime_bounds\":{}}}",
                        out.c11.source.len(), out.emit_us,
                        out.c11.stats.elided_bounds_checks, out.c11.stats.runtime_bounds_checks,
                    );
                    0
                }
                Err(e) => { eprintln!("error: {}", e); 1 }
            },
            "native" => match compile_c11_source(&src) {
                Ok(out) => {
                    let fn_name = match resolve_entry_fn(&out.module, entry_fn.as_deref()) {
                        Ok(n) => n,
                        Err(e) => { eprintln!("error: {}", e); return 1; }
                    };
                    let f = out.module.find_fn(&fn_name).unwrap();
                    let full = match wrap_c11_main(&out.c11.source, &f.name, &f.ret) {
                        Ok(c) => c,
                        Err(e) => { eprintln!("error: {}", e); return 1; }
                    };
                    let dst = resolve_out("bin");
                    match compile_c11_executable(&full, &PathBuf::from(&dst), profile) {
                        Ok(rec) => {
                            println!(
                                "{{\"status\":\"ok\",\"target\":\"native\",\"fn\":\"{}\",\"compiler\":\"{}\",\"profile\":\"{}\",\"elapsed_ms\":{:.3},\"bytes\":{}}}",
                                json_escape(&fn_name), rec.compiler, rec.profile.label(), rec.elapsed_ms, rec.artifact_bytes,
                            );
                            0
                        }
                        Err(e) => { eprintln!("error: {}", e); 1 }
                    }
                }
                Err(e) => { eprintln!("error: {}", e); 1 }
            },
            "napi" => {
                let module = match compile_source(&src) {
                    Ok(m) => m,
                    Err(ds) => { eprintln!("error: {}", diagnostics_to_json(&ds)); return 1; }
                };
                if let Err(ir_diags) = verify_hir_module(&module) {
                    eprintln!("error: {}", diagnostics_to_json(&ir_diags));
                    return 1;
                }
                let report = check_module(&module);
                if !report.is_ok() {
                    eprintln!("error: {}", report.to_json());
                    return 1;
                }
                let dst = resolve_out("node");
                let nopts = NapiLinkOptions { profile, universal2, dead_strip: true, use_cache: true };
                match compile_napi_addon_with_options(&module, Some(&report), &PathBuf::from(&dst), nopts) {
                    Ok((rec, art)) => {
                        if let Some(ref dp) = dts_path {
                            if let Err(e) = fs::write(dp, emit_napi_dts(&module)) {
                                eprintln!("error: write `{}`: {}", dp, e);
                                return 2;
                            }
                        }
                        println!(
                            "{{\"status\":\"ok\",\"target\":\"napi\",\"zero_node_gyp\":true,\"universal2\":{},\"compiler\":\"{}\",\"profile\":\"{}\",\"elapsed_ms\":{:.3},\"bytes\":{},\"exports\":{}}}",
                            universal2, rec.compiler, rec.profile.label(), rec.elapsed_ms, rec.artifact_bytes, art.exported_fns.len(),
                        );
                        0
                    }
                    Err(e) => { eprintln!("error: {}", e); 1 }
                }
            }
            "wgsl" => match compile_wgsl_source(&src) {
                Ok(art) => {
                    let dst = resolve_out("wgsl");
                    if let Err(e) = fs::write(&dst, &art.wgsl_source) { eprintln!("error: write `{}`: {}", dst, e); return 2; }
                    let manifest = art.to_manifest_json();
                    if let Some(ref mp) = manifest_path {
                        if let Err(e) = fs::write(mp, &manifest) { eprintln!("error: write `{}`: {}", mp, e); return 2; }
                    }
                    println!(
                        "{{\"status\":\"ok\",\"target\":\"wgsl\",\"wgsl_bytes\":{},\"workgroup_size\":{},\"entry_points\":{},\"bindings\":{},\"emit_us\":{}}}",
                        art.wgsl_source.len(), art.workgroup_size, art.entry_points.len(), art.bindings.len(), art.emit_us,
                    );
                    0
                }
                Err(e) => { eprintln!("error: {}", e); 1 }
            },
            other => {
                eprintln!("error: unknown target `{}` (expected wasm|wasm32-simd128|wasm32-scalar|glsl300|wgsl|c11|native|napi|vrb)", other);
                2
            }
        };
        if rc != 0 { return rc; }
    }
    0
}
