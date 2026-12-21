// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-codegen` for Tier C1 Wasm32, Tier C2 ISO C11 / zero-`node-gyp` N-API v8,
//! and real executable `\0asm` `VRB2` packing & verification.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;
use linear_contract_checker::check_module;
use vuro_v15_codegen::{
    c_fn_name, compile_c11_executable, compile_napi_addon, compile_to_c11, compile_to_wasm,
    emit_napi_dts, unpack_and_verify_vrb2, C11BuildProfile, WasmEmitOptions,
};
use vuro_v15_unified::{compile_source, diagnostics_to_json, HirType, PrimType};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: vuro-codegen (--selftest | --emit-wasm <in> <out.wasm> [--dts <out.d.ts>] [--vrb <out.vrb>] | --emit-c11 <in> <out.c> | --build-native <in> <out.bin> [--opt O0|O1|O3] [--entry <fn>] | --build-napi <in> <out.node> [--dts <out.d.ts>] | --verify-vrb <in.vrb> [--extract-wasm <out.wasm>])");
        process::exit(2);
    }
    let res = match args[0].as_str() {
        "--selftest" => run_selftest(),
        "--emit-wasm" => run_emit_wasm(&args[1..]),
        "--emit-c11" => run_emit_c11(&args[1..]),
        "--emit-perceus-c11" => run_emit_perceus_c11(&args[1..]),
        "--emit-wasm-simd128" => run_emit_wasm_simd128(&args[1..]),
        "--build-native" => run_build_native(&args[1..]),
        "--build-napi" => run_build_napi(&args[1..]),
        "--verify-vrb" => run_verify_vrb(&args[1..]),
        other => Err(format!("unknown flag `{other}`")),
    };
    if let Err(e) = res {
        eprintln!("ERROR: {e}");
        process::exit(1);
    }
}

fn run_emit_wasm(args: &[String]) -> Result<(), String> {
    if args.len() < 2 { return Err("--emit-wasm requires <in.vuro> <out.wasm>".into()); }
    let src = fs::read_to_string(&args[0]).map_err(|e| format!("read {}: {e}", args[0]))?;
    let out = compile_to_wasm(&src, &WasmEmitOptions::default())?;
    fs::write(&args[1], &out.wasm.bytes).map_err(|e| format!("write {}: {e}", args[1]))?;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--dts" if i + 1 < args.len() => {
                fs::write(&args[i + 1], &out.dts).map_err(|e| format!("write dts: {e}"))?;
                i += 2;
            }
            "--vrb" if i + 1 < args.len() => {
                fs::write(&args[i + 1], &out.vrb2).map_err(|e| format!("write vrb: {e}"))?;
                i += 2;
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    println!(
        "{{\"status\":\"ok\",\"tier\":\"C1-wasm32\",\"wasm_bytes\":{},\"vrb2_bytes\":{},\"emit_ms\":{:.3},\"elided_bounds\":{},\"runtime_bounds\":{},\"exports\":{}}}",
        out.wasm.bytes.len(), out.vrb2.len(), out.emit_ms(),
        out.wasm.stats.elided_bounds_checks, out.wasm.stats.runtime_bounds_checks,
        out.wasm.exported_fns.len(),
    );
    Ok(())
}

fn run_emit_c11(args: &[String]) -> Result<(), String> {
    if args.len() < 2 { return Err("--emit-c11 requires <in.vuro> <out.c>".into()); }
    let src = fs::read_to_string(&args[0]).map_err(|e| format!("read {}: {e}", args[0]))?;
    let out = compile_to_c11(&src)?;
    fs::write(&args[1], &out.c11.source).map_err(|e| format!("write {}: {e}", args[1]))?;
    println!(
        "{{\"status\":\"ok\",\"tier\":\"C2-c11\",\"c11_bytes\":{},\"emit_ms\":{:.3},\"elided_bounds\":{},\"runtime_bounds\":{}}}",
        out.c11.source.len(), out.emit_ms(),
        out.c11.stats.elided_bounds_checks, out.c11.stats.runtime_bounds_checks,
    );
    Ok(())
}

fn run_build_native(args: &[String]) -> Result<(), String> {
    if args.len() < 2 { return Err("--build-native requires <in.vuro> <out.bin>".into()); }
    let src = fs::read_to_string(&args[0]).map_err(|e| format!("read {}: {e}", args[0]))?;
    let mut profile = C11BuildProfile::ReleaseO3;
    let mut entry = "main".to_string();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--opt" if i + 1 < args.len() => {
                profile = match args[i + 1].as_str() {
                    "O0" | "-O0" => C11BuildProfile::DevO0,
                    "O1" | "-O1" => C11BuildProfile::DevO1,
                    "O3" | "-O3" => C11BuildProfile::ReleaseO3,
                    other => return Err(format!("unknown opt `{other}`")),
                };
                i += 2;
            }
            "--entry" if i + 1 < args.len() => { entry = args[i + 1].clone(); i += 2; }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    let out = compile_to_c11(&src)?;
    let f = out.module.find_fn(&entry).ok_or_else(|| format!("entry fn `{entry}` not found"))?;
    let mut full = out.c11.source.clone();
    let cf = c_fn_name(&f.name);
    full.push_str("\nint main(void) {\n");
    match &f.ret {
        HirType::Prim(PrimType::I32) => full.push_str(&format!("    printf(\"%d\\n\", {cf}());\n")),
        HirType::Prim(PrimType::I64) => full.push_str(&format!("    printf(\"%lld\\n\", (long long){cf}());\n")),
        HirType::Prim(PrimType::U32) | HirType::Prim(PrimType::U8) => full.push_str(&format!("    printf(\"%u\\n\", (unsigned){cf}());\n")),
        HirType::Prim(PrimType::U64) => full.push_str(&format!("    printf(\"%llu\\n\", (unsigned long long){cf}());\n")),
        HirType::Prim(PrimType::F32) => full.push_str(&format!("    float r = {cf}(); uint32_t b; memcpy(&b, &r, 4); printf(\"%.9g 0x%08x\\n\", (double)r, b);\n")),
        HirType::Prim(PrimType::F64) => full.push_str(&format!("    double r = {cf}(); uint64_t b; memcpy(&b, &r, 8); printf(\"%.17g 0x%016llx\\n\", r, (unsigned long long)b);\n")),
        HirType::Prim(PrimType::Bool) => full.push_str(&format!("    printf(\"%s\\n\", {cf}() ? \"true\" : \"false\");\n")),
        HirType::Prim(PrimType::Void) => full.push_str(&format!("    {cf}();\n")),
        other => return Err(format!("--build-native CLI wrapper only prints primitive return, got {}", other.display_name())),
    }
    full.push_str("    return 0;\n}\n");
    let rec = compile_c11_executable(&full, &PathBuf::from(&args[1]), profile)?;
    println!(
        "{{\"status\":\"ok\",\"tier\":\"C2-native\",\"compiler\":\"{}\",\"profile\":\"{}\",\"elapsed_ms\":{:.3},\"bytes\":{}}}",
        rec.compiler, rec.profile.label(), rec.elapsed_ms, rec.artifact_bytes
    );
    Ok(())
}

fn run_build_napi(args: &[String]) -> Result<(), String> {
    if args.len() < 2 { return Err("--build-napi requires <in.vuro> <out.node>".into()); }
    let src = fs::read_to_string(&args[0]).map_err(|e| format!("read {}: {e}", args[0]))?;
    let module = compile_source(&src).map_err(|ds| diagnostics_to_json(&ds))?;
    let report = check_module(&module);
    if !report.is_ok() { return Err(report.to_json()); }
    let (rec, art) = compile_napi_addon(&module, Some(&report), &PathBuf::from(&args[1]), C11BuildProfile::ReleaseO3)?;
    let mut i = 2;
    while i < args.len() {
        if args[i] == "--dts" && i + 1 < args.len() {
            fs::write(&args[i + 1], emit_napi_dts(&module)).map_err(|e| format!("write dts: {e}"))?;
            i += 2;
        } else {
            return Err(format!("unknown option `{}`", args[i]));
        }
    }
    println!(
        "{{\"status\":\"ok\",\"tier\":\"C2-napi-v8\",\"zero_node_gyp\":true,\"compiler\":\"{}\",\"profile\":\"{}\",\"elapsed_ms\":{:.3},\"bytes\":{},\"exports\":{}}}",
        rec.compiler, rec.profile.label(), rec.elapsed_ms, rec.artifact_bytes, art.exported_fns.len(),
    );
    Ok(())
}

fn run_verify_vrb(args: &[String]) -> Result<(), String> {
    if args.is_empty() { return Err("--verify-vrb requires <in.vrb>".into()); }
    let bytes = fs::read(&args[0]).map_err(|e| format!("read {}: {e}", args[0]))?;
    let v = unpack_and_verify_vrb2(&bytes).map_err(|e| e.to_string())?;
    if args.len() >= 3 && args[1] == "--extract-wasm" {
        fs::write(&args[2], &v.wasm_bytes).map_err(|e| format!("write {}: {e}", args[2]))?;
    }
    println!(
        "{{\"status\":\"ok\",\"version\":{},\"target_isa\":{},\"capability_mask\":{},\"wasm_bytes\":{},\"sha256\":\"{}\"}}",
        v.version, v.target_isa, v.capability_mask, v.wasm_bytes.len(), v.sha256_hex,
    );
    Ok(())
}

fn run_selftest() -> Result<(), String> {
    const PARTICLE_SRC: &str = r#"
module selftest::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
fn step_particles(inout ps: Table<Particle>, dt: f32) -> f32 effect(pure) {
    for i in 0..ps.len() {
        ps[i].pos.x += ps[i].vel.x * dt;
        ps.pos.y[i] = ps.pos.y[i] + ps.vel.y[i] * dt;
        ps[i].pos.z += ps[i].vel.z * dt;
    }
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass);
}
fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.0 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: 0.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.5 }, mass: 12.5 });
    let s = step_particles(ps, 0.5);
    let p0 = ps[0];
    return s + p0.pos.y;
}
"#;
    let w = compile_to_wasm(PARTICLE_SRC, &WasmEmitOptions::default())?;
    let v = unpack_and_verify_vrb2(&w.vrb2).map_err(|e| e.to_string())?;
    let c = compile_to_c11(PARTICLE_SRC)?;
    println!(
        "{{\"status\":\"ok\",\"particle_wasm_bytes\":{},\"particle_vrb2_bytes\":{},\"wasm_emit_ms\":{:.3},\"c11_emit_ms\":{:.3},\"elided_bounds_wasm\":{},\"elided_bounds_c11\":{},\"vrb2_sha256\":\"{}\"}}",
        w.wasm.bytes.len(), w.vrb2.len(), w.emit_ms(), c.emit_ms(),
        w.wasm.stats.elided_bounds_checks, c.c11.stats.elided_bounds_checks, v.sha256_hex,
    );
    Ok(())
}

fn run_emit_perceus_c11(args: &[String]) -> Result<(), String> {
    if args.len() < 2 { return Err("--emit-perceus-c11 requires <in.vuro> <out.c>".into()); }
    let src = fs::read_to_string(&args[0]).map_err(|e| format!("read {}: {e}", args[0]))?;
    let module = compile_source(&src).map_err(|ds| diagnostics_to_json(&ds))?;
    let report = linear_contract_checker::check_module(&module);
    if !report.is_ok() { return Err(report.to_json()); }
    let art = vuro_v15_codegen::emit_c11_with_perceus(&module, Some(&report))?;
    fs::write(&args[1], &art.source).map_err(|e| format!("write {}: {e}", args[1]))?;
    println!(
        "{{\"status\":\"ok\",\"tier\":\"C2-perceus-c11\",\"c11_bytes\":{},\"drop_helpers\":{},\"drop_calls\":{},\"reuse_sites\":{}}}",
        art.source.len(), art.drop_helpers_emitted, art.drop_calls_injected, art.reuse_sites_lowered
    );
    Ok(())
}

fn run_emit_wasm_simd128(args: &[String]) -> Result<(), String> {
    if args.len() < 2 { return Err("--emit-wasm-simd128 requires <in.vuro> <out.wasm>".into()); }
    let src = fs::read_to_string(&args[0]).map_err(|e| format!("read {}: {e}", args[0]))?;
    let module = compile_source(&src).map_err(|ds| diagnostics_to_json(&ds))?;
    let art = vuro_v15_codegen::emit_wasm32_simd128(Some(&module), vuro_v15_codegen::FreelistConfig::default())?;
    fs::write(&args[1], &art.bytes).map_err(|e| format!("write {}: {e}", args[1]))?;
    println!(
        "{{\"status\":\"ok\",\"tier\":\"C1-wasm32-simd128\",\"wasm_bytes\":{},\"min_pages\":{},\"max_pages\":{},\"simd128_ops\":{},\"bulk_mem_ops\":{},\"soa_loops\":{}}}",
        art.bytes.len(), art.min_pages, art.max_pages, art.simd128_ops_emitted, art.bulk_mem_ops_emitted, art.vectorized_soa_loops_detected
    );
    Ok(())
}
