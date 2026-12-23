// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI driver `vuro-aot` for direct Cranelift native machine-code emission & zero-`clang` linking.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{self, Command};

use vuro_native_aot::{
    compile_v2_to_executable, compile_v2_to_object, run_50_module_native_benchmark, EntryHarness,
    NativeCompileOptions, NativeTarget, OptLevel, SymbolStyle,
};

fn usage() -> ! {
    eprintln!(
        "usage:\n  \
         vuro-aot --emit-obj <in.vuro> <out.o> [--target <triple>]\n  \
         vuro-aot --build <in.vuro> <out_bin> [--entry <fn>]\n  \
         vuro-aot --bench-50\n  \
         vuro-aot --selftest"
    );
    process::exit(2);
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
    }
    match args[0].as_str() {
        "--emit-obj" => {
            if args.len() < 3 {
                usage();
            }
            let src = fs::read_to_string(&args[1]).unwrap_or_else(|e| {
                eprintln!("read {}: {e}", args[1]);
                process::exit(1);
            });
            let mut target = NativeTarget::host();
            let mut i = 3;
            while i < args.len() {
                if args[i] == "--target" && i + 1 < args.len() {
                    target = NativeTarget::parse_triple(&args[i + 1]).unwrap_or_else(|e| {
                        eprintln!("{e}");
                        process::exit(1);
                    });
                    i += 2;
                } else {
                    i += 1;
                }
            }
            let opts = NativeCompileOptions {
                target,
                opt_level: OptLevel::Speed,
                enable_avx2: true,
                symbol_style: SymbolStyle::Prefixed,
                verify_ir: true,
                emit_io_writers: false,
                harness: EntryHarness::None,
            };
            let art = compile_v2_to_object(&src, &opts).unwrap_or_else(|e| {
                eprintln!("compile failed: {e}");
                process::exit(1);
            });
            fs::write(&args[2], &art.bytes).unwrap_or_else(|e| {
                eprintln!("write {}: {e}", args[2]);
                process::exit(1);
            });
            println!(
                "{{\"status\":\"ok\",\"target\":\"{}\",\"format\":\"{}\",\"magic\":\"{}\",\"bytes\":{},\"compile_ms\":{:.3},\"cc_invocations\":{}}}",
                art.header.target.triple_str(),
                art.header.format_name,
                art.header.magic_hex,
                art.bytes.len(),
                art.compile_ms,
                art.cc_invocations
            );
        }
        "--build" => {
            if args.len() < 3 {
                usage();
            }
            let src = fs::read_to_string(&args[1]).unwrap_or_else(|e| {
                eprintln!("read {}: {e}", args[1]);
                process::exit(1);
            });
            let mut entry = "main_entry".to_string();
            let mut i = 3;
            while i < args.len() {
                if args[i] == "--entry" && i + 1 < args.len() {
                    entry = args[i + 1].clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            let out = PathBuf::from(&args[2]);
            let built = compile_v2_to_executable(&src, &entry, &out, NativeTarget::host())
                .unwrap_or_else(|e| {
                    eprintln!("build failed: {e}");
                    process::exit(1);
                });
            println!(
                "{{\"status\":\"ok\",\"exe\":\"{}\",\"exe_bytes\":{},\"obj_bytes\":{},\"compile_ms\":{:.3},\"link_ms\":{:.3},\"total_ms\":{:.3},\"cc_invocations\":{}}}",
                built.exe_path.display(),
                built.link.output_bytes,
                built.object.bytes.len(),
                built.object.compile_ms,
                built.link.link_ms,
                built.total_ms,
                built.link.cc_invocations
            );
        }
        "--bench-50" => {
            let b = run_50_module_native_benchmark(NativeTarget::host()).unwrap_or_else(|e| {
                eprintln!("bench-50 failed: {e}");
                process::exit(1);
            });
            println!(
                "{{\"status\":\"ok\",\"modules\":{},\"functions\":{},\"object_bytes\":{},\"total_ms\":{:.3},\"cc_invocations\":{}}}",
                b.modules_compiled, b.total_functions, b.total_object_bytes, b.total_ms, b.cc_invocations
            );
        }
        "--selftest" => {
            let src = r#"
module selftest::aot;
trait Scale { type Scalar; fn scale_by(self, k: Self::Scalar) -> Self effect(pure); }
struct Vec2<T> { x: T, y: T }
impl Scale for Vec2<f32> {
    type Scalar = f32;
    fn scale_by(self, k: f32) -> Vec2<f32> effect(pure) {
        return Vec2::<f32> { x: self.x * k, y: self.y * k };
    }
}
fn run_it() -> i32 effect(pure) {
    let mut t = Table::<Vec2<f32>>::with_capacity(2u32);
    t.push(Vec2 { x: 3.0f32, y: 4.0f32 }.scale_by(2.0f32));
    return i32(reduce_sum(t.x) + reduce_max(t.y));
}
"#;
            let mut targets_ok = 0usize;
            for tgt in NativeTarget::ALL {
                let opts = NativeCompileOptions {
                    target: tgt,
                    emit_io_writers: false,
                    ..NativeCompileOptions::default()
                };
                let art = compile_v2_to_object(src, &opts).unwrap_or_else(|e| {
                    eprintln!("target {} failed: {e}", tgt.triple_str());
                    process::exit(1);
                });
                assert_eq!(art.cc_invocations, 0);
                targets_ok += 1;
            }
            let tmp = env::temp_dir().join(format!("vuro_aot_selftest_{}", process::id()));
            let _ = fs::create_dir_all(&tmp);
            let bin = tmp.join("selftest_bin");
            let built = compile_v2_to_executable(src, "run_it", &bin, NativeTarget::host())
                .unwrap_or_else(|e| {
                    eprintln!("native link failed: {e}");
                    process::exit(1);
                });
            let run = Command::new(&bin).output().unwrap_or_else(|e| {
                eprintln!("run selftest bin failed: {e}");
                process::exit(1);
            });
            let out_str = String::from_utf8_lossy(&run.stdout).trim().to_string();
            let _ = fs::remove_dir_all(&tmp);
            if !run.status.success() || out_str != "14" {
                eprintln!("selftest execution mismatch: status={} out={out_str}", run.status);
                process::exit(1);
            }
            println!(
                "{{\"status\":\"ok\",\"targets_verified\":{},\"native_result\":{},\"compile_ms\":{:.3},\"link_ms\":{:.3},\"cc_invocations\":0}}",
                targets_ok, out_str, built.object.compile_ms, built.link.link_ms
            );
        }
        _ => usage(),
    }
}
