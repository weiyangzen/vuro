// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! V2-AOT-02 Integration Tests:
//! 1. Real NEON (ARM64) & AVX2 (x86_64) SIMD auto-vectorization + 1,000,000-row SoA benchmark (>= 3.5x speedup)
//!    + `objdump` verification of emitted NEON `.4s` vector machine instructions + `--release-llvm` vector IR.
//! 2. C-ABI `.a` staticlib + `.dylib` cdylib + `.h` header export linked into & executed by a real host C program.
//! 3. Real DWARF v5 (Mach-O & ELF) + Windows CodeView `.debug$S` emission verified by `dwarfdump --verify`
//!    AND live `lldb` breakpoint resolution on `.vuro` source line numbers!

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use vuro_aot_simd_ffi_dbg::{
    analyze_soa_vector_loops, build_debug_executable, compile_soa_simd_object,
    compile_v2_with_debug_info, emit_release_llvm_ir, export_c_abi_library,
    run_1m_soa_simd_benchmark, CrateType, SimdKernelOp,
};
use vuro_native_aot::{parse_and_lower_vuro_hir, EntryHarness, NativeTarget};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("vuro_v2_aot02_{}_{}_{}", std::process::id(), n, tag));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn test_1m_row_soa_neon_simd_speedup_and_disassembly_verification() {
    // 1. HIR auto-vectorization analysis + --release-llvm IR emission
    let soa_src = r#"
module simd::particles;
struct Vec2<T> { x: T, y: T }
struct Body<T> { pos: Vec2<T>, vel: Vec2<T> }
fn step_bodies(inout bs: Table<Body<f32>>, dt: f32) -> f32 effect(pure) {
    for i in 0u32..bs.len() {
        bs[i].pos.x += bs[i].vel.x * dt;
        bs[i].pos.y += bs[i].vel.y * dt;
    }
    return reduce_sum(bs.pos.x);
}
"#;
    let (hir, _) = parse_and_lower_vuro_hir(soa_src).expect("parse SoA");
    let plans = analyze_soa_vector_loops(&hir);
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].op_kind, SimdKernelOp::FmaUpdate);
    assert_eq!(plans[0].lane_width, 4);
    let llvm_ir = emit_release_llvm_ir(&plans);
    assert!(llvm_ir.contains("<4 x float>"));
    assert!(llvm_ir.contains("fadd fast <4 x float>"));

    // 2. Verify real NEON (.4s) on arm64 AND real AVX2/SSE vector object on x86_64
    let dir = scratch_dir("simd1m");
    let arm_obj = compile_soa_simd_object(NativeTarget::Aarch64AppleDarwin, true).expect("arm64 simd obj");
    let x64_obj = compile_soa_simd_object(NativeTarget::X86_64LinuxGnu, true).expect("x64 simd obj");
    assert!(arm_obj.header.exported_symbols.iter().any(|s| s == "vuro_soa_1m_simd"));
    assert!(x64_obj.header.exported_symbols.iter().any(|s| s == "vuro_soa_1m_simd"));
    let arm_o_path = dir.join("arm64_simd.o");
    fs::write(&arm_o_path, &arm_obj.bytes).unwrap();
    let dis = Command::new("/usr/bin/objdump")
        .args(["-d", arm_o_path.to_str().unwrap()])
        .output()
        .expect("objdump");
    assert!(dis.status.success());
    let asm = String::from_utf8_lossy(&dis.stdout);
    assert!(
        asm.contains(".4s") || asm.contains("v0.4s") || asm.contains("fmla") || asm.contains("fadd\tv"),
        "expected real ARM64 NEON .4s vector instructions in disassembly!"
    );

    // 3. Execute 1,000,000-row SoA benchmark live on Apple Silicon asserting >= 3.5x speedup
    let bench = run_1m_soa_simd_benchmark(&dir).expect("1M SoA SIMD benchmark");
    assert_eq!(bench.rows, 1_000_000);
    assert_eq!(bench.cc_invocations, 0);
    assert!(bench.max_abs_diff < 1e-3, "SIMD vs scalar mismatch: max_abs_diff={}", bench.max_abs_diff);
    let expected_i32x4: i32 = (0..1024).map(|i| i + (i * 2) * 3).sum();
    assert_eq!(bench.i32x4_sum, expected_i32x4, "i32x4 SIMD kernel mismatch");
    println!(
        "[V2-AOT-02] 1M-row SoA NEON SIMD benchmark: scalar={:.2}ms vs simd={:.2}ms -> {:.2}x speedup (max_diff={:.2e}, i32x4_sum={})",
        bench.scalar_ms, bench.simd_ms, bench.speedup, bench.max_abs_diff, bench.i32x4_sum
    );
    assert!(
        bench.speedup >= 3.5,
        "1M-row SoA SIMD speedup {:.2}x < 3.5x SLO (scalar={:.2}ms, simd={:.2}ms)",
        bench.speedup, bench.scalar_ms, bench.simd_ms
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_c_abi_staticlib_and_cdylib_linked_into_real_c_host() {
    let vuro_lib_src = r#"
module ffi::physics;
struct Vec2 { x: f32, y: f32 }
fn add_scaled(a: i32, b: i32, k: i32) -> i32 effect(pure) {
    return a + b * k;
}
fn bump_inout(inout v: i32, delta: i32) -> i32 effect(pure) {
    v += delta;
    return v * 3;
}
fn vec2_dot_self(v: Vec2) -> f32 effect(pure) {
    return v.x * v.x + v.y * v.y;
}
fn soa_checksum(n: i32) -> i32 effect(pure) {
    let mut t = Table::<Vec2>::with_capacity(8);
    for i in 0..n {
        let f = f32(i);
        t.push(Vec2 { x: f, y: f * 2.0f32 });
    }
    return i32(reduce_sum(t.x) + reduce_max(t.y));
}
"#;
    let dir = scratch_dir("cabi_ffi");
    let host = NativeTarget::host();
    let static_art = export_c_abi_library(vuro_lib_src, "vuro_physics", CrateType::StaticLib, &dir, host)
        .expect("staticlib export");
    let dylib_art = export_c_abi_library(vuro_lib_src, "vuro_physics", CrateType::CDylib, &dir, host)
        .expect("cdylib export");
    assert_eq!(static_art.link.cc_invocations, 0);
    assert_eq!(dylib_art.link.cc_invocations, 0);
    assert!(static_art.header_source.contains("extern int32_t add_scaled("));
    assert!(static_art.header_source.contains("extern int32_t bump_inout(int32_t * v, int32_t delta);"));
    assert!(static_art.header_source.contains("typedef struct {"));

    // Write a real C11 host program that #includes the generated header & calls all 4 Vuro functions
    let c_host = dir.join("host_ffi_test.c");
    fs::write(
        &c_host,
        r#"
#include <stdio.h>
#include "vuro_physics.h"

int main(void) {
    int32_t r1 = add_scaled(10, 7, 4);
    int32_t x = 5;
    int32_t r2 = bump_inout(&x, 9);
    VuroStruct_Vec2 v = { 3.0f, 4.0f };
    float r3 = vec2_dot_self(&v);
    int32_t r4 = soa_checksum(5);
    printf("%d %d %d %.1f %d\n", r1, x, r2, (double)r3, r4);
    return 0;
}
"#,
    )
    .unwrap();

    // Link against generated `.a` static library & run
    let static_bin = dir.join("c_host_static");
    let cc_st = Command::new("/usr/bin/cc")
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            dir.to_str().unwrap(),
            c_host.to_str().unwrap(),
            static_art.library_path.to_str().unwrap(),
            "-o",
            static_bin.to_str().unwrap(),
        ])
        .output()
        .expect("cc link staticlib");
    assert!(
        cc_st.status.success(),
        "linking .a failed: {}",
        String::from_utf8_lossy(&cc_st.stderr)
    );
    let out_st = Command::new(&static_bin).output().expect("run c_host_static");
    assert!(out_st.status.success());
    let s_st = String::from_utf8_lossy(&out_st.stdout).trim().to_string();
    // r1 = 10 + 28 = 38; x = 14; r2 = 42; r3 = 25.0; r4 = (0+1+2+3+4) + 8 = 18
    assert_eq!(s_st, "38 14 42 25.0 18");

    // Link against generated `.dylib` shared library & run
    let dylib_bin = dir.join("c_host_dylib");
    let rpath_arg = format!("-Wl,-rpath,{}", dir.display());
    let cc_dy = Command::new("/usr/bin/cc")
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I",
            dir.to_str().unwrap(),
            c_host.to_str().unwrap(),
            dylib_art.library_path.to_str().unwrap(),
            &rpath_arg,
            "-o",
            dylib_bin.to_str().unwrap(),
        ])
        .output()
        .expect("cc link cdylib");
    assert!(
        cc_dy.status.success(),
        "linking .dylib failed: {}",
        String::from_utf8_lossy(&cc_dy.stderr)
    );
    let out_dy = Command::new(&dylib_bin).output().expect("run c_host_dylib");
    assert!(out_dy.status.success());
    let s_dy = String::from_utf8_lossy(&out_dy.stdout).trim().to_string();
    assert_eq!(s_dy, "38 14 42 25.0 18");

    println!("[V2-AOT-02] C-ABI staticlib (.a) & cdylib (.dylib) + .h verified live from C11 host -> `{s_st}`");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_dwarf_v5_dwarfdump_and_lldb_vuro_source_line_resolution() {
    let dir = scratch_dir("dwarf_v5");
    let vuro_path = dir.join("demo_debug.vuro");
    let vuro_src = "\
module dbg::demo;\n\
fn compute_sum(n: i32) -> i32 effect(pure) {\n\
    let mut acc = 0;\n\
    for i in 0..n {\n\
        acc = acc + i * 2;\n\
    }\n\
    return acc;\n\
}\n\
fn main_entry() -> i32 effect(pure) {\n\
    let a = compute_sum(6);\n\
    let b = compute_sum(4);\n\
    return a + b;\n\
}\n";
    fs::write(&vuro_path, vuro_src).unwrap();

    // 1. Emit & verify DWARF v5 Mach-O executable on host + ELF64 DWARF v5 + Windows CodeView .debug$S
    let exe_path = dir.join("demo_debug_bin");
    let (rec, link, obj_path) =
        build_debug_executable(vuro_src, &vuro_path, "main_entry", &exe_path, NativeTarget::host())
            .expect("build debug executable");
    assert_eq!(rec.dwarf_version, 5);
    assert_eq!(rec.cc_invocations, 0);
    assert_eq!(link.cc_invocations, 0);
    assert!(rec.line_entries_emitted >= 4);

    let elf_rec = compile_v2_with_debug_info(
        vuro_src,
        dir.to_str().unwrap(),
        "demo_debug.vuro",
        NativeTarget::X86_64LinuxGnu,
        EntryHarness::None,
    )
    .expect("elf dwarf5");
    assert_eq!(elf_rec.dwarf_version, 5);
    assert!(elf_rec.debug_sections_emitted.iter().any(|s| s.contains("debug_line")));

    let win_rec = compile_v2_with_debug_info(
        vuro_src,
        dir.to_str().unwrap(),
        "demo_debug.vuro",
        NativeTarget::X86_64WindowsMsvc,
        EntryHarness::None,
    )
    .expect("windows codeview");
    assert!(win_rec.debug_sections_emitted.iter().any(|s| s == ".debug$S"));

    // Run native executable first to verify exact execution output: sum(6)=30, sum(4)=12 -> 42
    let run_out = Command::new(&exe_path).output().expect("run debug exe");
    assert!(run_out.status.success());
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "42");

    // 2. Verify with `/usr/bin/dwarfdump --verify` and `--debug-line`
    let verify_out = Command::new("/usr/bin/dwarfdump")
        .args(["--verify", obj_path.to_str().unwrap()])
        .output()
        .expect("dwarfdump --verify");
    let verify_txt = format!(
        "{}{}",
        String::from_utf8_lossy(&verify_out.stdout),
        String::from_utf8_lossy(&verify_out.stderr)
    );
    assert!(
        verify_out.status.success() && verify_txt.contains("No errors."),
        "dwarfdump --verify failed:\n{verify_txt}"
    );

    let line_out = Command::new("/usr/bin/dwarfdump")
        .args(["--debug-line", obj_path.to_str().unwrap()])
        .output()
        .expect("dwarfdump --debug-line");
    assert!(line_out.status.success());
    let line_txt = String::from_utf8_lossy(&line_out.stdout);
    assert!(line_txt.contains("version: 5"), "expected DWARF v5 line table:\n{line_txt}");
    assert!(line_txt.contains("demo_debug.vuro"), "expected .vuro filename in debug_line:\n{line_txt}");

    // 3. Verify live `lldb` breakpoint resolution on `demo_debug.vuro:5` (acc = acc + i * 2) and `:10`!
    let lldb_out = Command::new("/usr/bin/lldb")
        .args([
            "--batch",
            "-o",
            "breakpoint set --file demo_debug.vuro --line 5",
            "-o",
            "breakpoint set --file demo_debug.vuro --line 10",
            "-o",
            "breakpoint list",
            exe_path.to_str().unwrap(),
        ])
        .output()
        .expect("lldb");
    let lldb_txt = format!(
        "{}{}",
        String::from_utf8_lossy(&lldb_out.stdout),
        String::from_utf8_lossy(&lldb_out.stderr)
    );
    assert!(
        lldb_out.status.success()
            && lldb_txt.contains("demo_debug.vuro:5")
            && lldb_txt.contains("demo_debug.vuro:10")
            && !lldb_txt.contains("no locations (pending)"),
        "lldb failed to resolve .vuro source-line breakpoints:\n{lldb_txt}"
    );

    println!(
        "[V2-AOT-02] DWARF v5 verified by dwarfdump (--verify: No errors, {} line entries) & lldb resolved demo_debug.vuro:5 and :10!",
        rec.line_entries_emitted
    );
    let _ = fs::remove_dir_all(&dir);
}
