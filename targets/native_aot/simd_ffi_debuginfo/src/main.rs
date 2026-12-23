// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI `vuro-aot-ext` for V2-AOT-02: 1M-row NEON/AVX2 SIMD bench, C-ABI staticlib/cdylib export,
//! DWARF v5 debug executable build, and `--release-llvm` vector IR emission.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

use vuro_aot_simd_ffi_dbg::{
    analyze_soa_vector_loops, build_debug_executable, emit_release_llvm_ir, export_c_abi_library,
    run_1m_soa_simd_benchmark, CrateType,
};
use vuro_native_aot::{parse_and_lower_vuro_hir, NativeTarget};

fn usage() -> ! {
    eprintln!(
        "usage:\n  \
         vuro-aot-ext --bench-simd-1m\n  \
         vuro-aot-ext --export-cabi <in.vuro> <lib_name> <staticlib|cdylib> <out_dir>\n  \
         vuro-aot-ext --build-debug <in.vuro> <entry_fn> <out_exe>\n  \
         vuro-aot-ext --release-llvm <in.vuro> <out.ll>"
    );
    process::exit(2);
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() { usage(); }
    match args[0].as_str() {
        "--bench-simd-1m" => {
            let tmp = env::temp_dir().join(format!("vuro_simd1m_cli_{}", process::id()));
            let r = run_1m_soa_simd_benchmark(&tmp).unwrap_or_else(|e| {
                eprintln!("bench-simd-1m failed: {e}");
                process::exit(1);
            });
            let _ = fs::remove_dir_all(&tmp);
            println!(
                "{{\"status\":\"ok\",\"rows\":{},\"iterations\":{},\"scalar_ms\":{:.3},\"simd_ms\":{:.3},\"speedup\":{:.2},\"max_abs_diff\":{:.6},\"i32x4_sum\":{},\"cc_invocations\":{}}}",
                r.rows, r.iterations, r.scalar_ms, r.simd_ms, r.speedup, r.max_abs_diff, r.i32x4_sum, r.cc_invocations
            );
        }
        "--export-cabi" => {
            if args.len() < 5 { usage(); }
            let src = fs::read_to_string(&args[1]).unwrap_or_else(|e| { eprintln!("read: {e}"); process::exit(1); });
            let ct = match args[3].as_str() {
                "staticlib" => CrateType::StaticLib,
                "cdylib" => CrateType::CDylib,
                other => { eprintln!("invalid crate-type `{other}`"); process::exit(2); }
            };
            let out_dir = PathBuf::from(&args[4]);
            let art = export_c_abi_library(&src, &args[2], ct, &out_dir, NativeTarget::host())
                .unwrap_or_else(|e| { eprintln!("export failed: {e}"); process::exit(1); });
            println!(
                "{{\"status\":\"ok\",\"lib\":\"{}\",\"header\":\"{}\",\"lib_bytes\":{},\"exported_fns\":{},\"cc_invocations\":{}}}",
                art.library_path.display(), art.header_path.display(), art.link.output_bytes,
                art.exported_functions.len(), art.link.cc_invocations
            );
        }
        "--build-debug" => {
            if args.len() < 4 { usage(); }
            let src_path = PathBuf::from(&args[1]);
            let src = fs::read_to_string(&src_path).unwrap_or_else(|e| { eprintln!("read: {e}"); process::exit(1); });
            let out_exe = PathBuf::from(&args[3]);
            let (rec, link, obj_path) = build_debug_executable(&src, &src_path, &args[2], &out_exe, NativeTarget::host())
                .unwrap_or_else(|e| { eprintln!("build-debug failed: {e}"); process::exit(1); });
            println!(
                "{{\"status\":\"ok\",\"exe\":\"{}\",\"obj\":\"{}\",\"dwarf_version\":{},\"line_entries\":{},\"functions\":{},\"cc_invocations\":{}}}",
                out_exe.display(), obj_path.display(), rec.dwarf_version, rec.line_entries_emitted,
                rec.functions_described, link.cc_invocations
            );
        }
        "--release-llvm" => {
            if args.len() < 3 { usage(); }
            let src = fs::read_to_string(&args[1]).unwrap_or_else(|e| { eprintln!("read: {e}"); process::exit(1); });
            let (hir, _) = parse_and_lower_vuro_hir(&src).unwrap_or_else(|e| { eprintln!("hir: {e}"); process::exit(1); });
            let plans = analyze_soa_vector_loops(&hir);
            let ll = emit_release_llvm_ir(&plans);
            fs::write(&args[2], &ll).unwrap_or_else(|e| { eprintln!("write: {e}"); process::exit(1); });
            println!("{{\"status\":\"ok\",\"vectorized_loops\":{},\"llvm_ir_bytes\":{}}}", plans.len(), ll.len());
        }
        _ => usage(),
    }
}
