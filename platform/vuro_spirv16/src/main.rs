// SPDX-License-Identifier: Apache-2.0
//! CLI driver `vuro-spirv16-emit` emitting Vulkan SPIR-V 1.6 `.spv` binaries & JSON manifests.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use vuro_spirv16::{
    compile_source_to_spirv16, emit_rounded_rect_sdf_fragment, emit_subgroup_reduce_compute,
    emit_textured_alpha_fragment, emit_vurosoa2_instanced_vertex, emit_vurosoa2_std430_compute,
    run_spirv_val, validate_spirv16_binary, SpirvArtifact, SpirvScalarTy,
};
use vuro_v15_unified::ReduceOp;

fn write_and_validate(out_dir: &PathBuf, art: &SpirvArtifact, do_val: bool) -> Result<String, String> {
    validate_spirv16_binary(&art.bytes)?;
    if do_val {
        run_spirv_val(&art.bytes, &art.name, "vulkan1.3")?;
    }
    let path = out_dir.join(format!("{}.spv", art.name));
    fs::write(&path, &art.bytes).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(art.to_manifest_json())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage:");
        eprintln!("  vuro-spirv16-emit --emit-suite <out_dir> [--validate]");
        eprintln!("  vuro-spirv16-emit --vuro <src.vuro> <out_dir> [--validate]");
        return ExitCode::from(2);
    }
    let do_val = args.iter().any(|a| a == "--validate");

    if args[1] == "--emit-suite" {
        let out_dir = PathBuf::from(&args[2]);
        if let Err(e) = fs::create_dir_all(&out_dir) {
            eprintln!("mkdir failed: {e}");
            return ExitCode::from(1);
        }
        let mut arts = vec![
            emit_vurosoa2_instanced_vertex(),
            emit_textured_alpha_fragment(),
            emit_rounded_rect_sdf_fragment(),
            emit_vurosoa2_std430_compute(64),
            emit_subgroup_reduce_compute(ReduceOp::Sum, SpirvScalarTy::F32, 64),
            emit_subgroup_reduce_compute(ReduceOp::Max, SpirvScalarTy::F32, 64),
            emit_subgroup_reduce_compute(ReduceOp::Sum, SpirvScalarTy::I32, 64),
        ];

        // Also compile real Vuro .vuro Auto-SoA & atomic compute kernels into SPIR-V 1.6
        let particle_src = r#"
module gpu::vurosoa2_particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }

@shader(workgroup = 64)
fn vuro_hir_particles(inout particles: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {
    for i in 0..particles.len() {
        particles.pos.x[i] = particles.pos.x[i] + particles.vel.x[i] * dt;
        particles.pos.y[i] = particles.pos.y[i] + particles.vel.y[i] * dt;
        particles.pos.z[i] = particles.pos.z[i] + particles.vel.z[i] * dt;
        particles.vel.z[i] = particles.vel.z[i] * damping;
    }
}
"#;
        match compile_source_to_spirv16(particle_src) {
            Ok(mut v) => arts.append(&mut v),
            Err(e) => {
                eprintln!("compile particle kernel failed: {:?}", e);
                return ExitCode::from(1);
            }
        }

        let mut manifests = Vec::new();
        for art in &arts {
            match write_and_validate(&out_dir, art, do_val) {
                Ok(m) => manifests.push(m),
                Err(e) => {
                    eprintln!("ERROR [{}]: {e}", art.name);
                    return ExitCode::from(1);
                }
            }
        }
        let json = format!("{{\"spirv_version\":\"1.6\",\"target_env\":\"vulkan1.3\",\"shaders\":[{}]}}\n", manifests.join(","));
        if let Err(e) = fs::write(out_dir.join("manifest.json"), &json) {
            eprintln!("write manifest failed: {e}");
            return ExitCode::from(1);
        }
        println!("Emitted {} SPIR-V 1.6 shaders to {}", arts.len(), out_dir.display());
        ExitCode::SUCCESS
    } else if args[1] == "--vuro" && args.len() >= 4 {
        let src_path = PathBuf::from(&args[2]);
        let out_dir = PathBuf::from(&args[3]);
        if let Err(e) = fs::create_dir_all(&out_dir) {
            eprintln!("mkdir failed: {e}");
            return ExitCode::from(1);
        }
        let src = match fs::read_to_string(&src_path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("read {}: {e}", src_path.display());
                return ExitCode::from(1);
            }
        };
        let arts = match compile_source_to_spirv16(&src) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("compile failed: {:?}", e);
                return ExitCode::from(1);
            }
        };
        for art in &arts {
            if let Err(e) = write_and_validate(&out_dir, art, do_val) {
                eprintln!("ERROR [{}]: {e}", art.name);
                return ExitCode::from(1);
            }
        }
        println!("Compiled {} SPIR-V 1.6 shader(s) from {}", arts.len(), src_path.display());
        ExitCode::SUCCESS
    } else {
        eprintln!("unknown mode: {}", args[1]);
        ExitCode::from(2)
    }
}
