// SPDX-License-Identifier: Apache-2.0
//! Comprehensive unit, structural PTX ISA 7.8, Translation Validation, and negative/adversarial
//! tests for the Ring-0 `VuroHIR v1.5 -> CUDA sm_86 PTX` compiler (`GPU-006`).

use ptx_general_roofline::{
    build_benchmark_suite, build_oracle_suite, compile_source_to_ptx,
    compile_source_to_ptx_for_fn, compile_source_to_ptx_with_options, eval_workload_ref,
    stage_rtx3090_bundle, EmitOptions, PtxEntryKind, PtxError, PtxParamKind,
};

#[test]
fn all_13_oracle_and_3_bench_kernels_emit_fast_valid_sm86_ptx() {
    let oracle = build_oracle_suite(0xB3E6_2026_0006);
    assert!(oracle.len() >= 13, "expected >=13 diverse oracle workloads");
    for w in &oracle {
        let art = compile_source_to_ptx_for_fn(&w.vuro_source, &w.entry_point)
            .unwrap_or_else(|e| panic!("oracle `{}` failed: {e:?}", w.name));
        assert!(art.ptx_source.contains(".version 7.8"));
        assert!(art.ptx_source.contains(".target sm_86"));
        assert!(art.ptx_source.contains(".address_size 64"));
        assert!(art.ptx_source.contains(&format!(".visible .entry {}", w.entry_point)));
        assert!(art.emit_us < 50_000, "emit latency >= 50ms for {}: {} us", w.name, art.emit_us);
        let _ = eval_workload_ref(w).unwrap_or_else(|e| panic!("RefEval `{}` failed: {e}", w.name));
    }
    let benches = build_benchmark_suite();
    assert_eq!(benches.len(), 3);
    for b in &benches {
        let art = compile_source_to_ptx_for_fn(&b.vuro_source, &b.entry_point)
            .unwrap_or_else(|e| panic!("bench `{}` failed: {e:?}", b.name));
        assert!(art.ptx_source.contains(".reqntid 256, 1, 1"));
        assert!(art.emit_us < 50_000);
    }
}

#[test]
fn arbitrary_unseen_kernel_with_nested_soa_and_helpers_lowers_without_templates() {
    let src = r#"
module user::completely_novel_physics_99;
struct Sub2 { a: f32, b: f32 }
struct NovelCell { sub: Sub2, weight: f32, tag: i32 }
fn blend_gain(x: f32, y: f32, k: f32) -> f32 effect(pure) {
    let mut acc = x * k + y;
    let mut t = 0u32;
    while t < 3u32 {
        acc = acc * 0.5f32 + x;
        t += 1u32;
    }
    return acc;
}
@shader(workgroup = 128)
fn novel_unseen_kernel_42(inout cells: Table<NovelCell>, gain: f32) -> void effect(pure) {
    for idx in 0..cells.len() {
        let g = blend_gain(cells.sub.a[idx], cells.sub.b[idx], gain);
        cells.sub.a[idx] = g - cells.weight[idx] * 0.25f32;
        if cells.tag[idx] > 0 {
            cells.sub.b[idx] = g + 1.0f32;
        }
    }
}
"#;
    let art = compile_source_to_ptx(src).expect("arbitrary unseen shader must compile");
    let ep = art.find_entry("novel_unseen_kernel_42").unwrap();
    assert_eq!(ep.workgroup_size, 128);
    assert_eq!(ep.kind, PtxEntryKind::ElementWise);
    assert!(art.ptx_source.contains(".visible .entry novel_unseen_kernel_42("));
    assert!(art.ptx_source.contains("p_cells_sub_a"));
    assert!(art.ptx_source.contains("p_cells_sub_b"));
    assert!(art.ptx_source.contains("p_cells_weight"));
    assert!(art.ptx_source.contains("p_cells_tag"));
    assert!(art.ptx_source.contains("fma.rn.f32"), "expected fma.rn.f32 in lowered arithmetic");
    assert!(art.ptx_source.contains("ld.global.nc.f32"), "read-only weight column must use ld.global.nc");
    assert!(art.ptx_source.contains("ld.global.nc.s32"), "read-only tag column must use ld.global.nc");
}

#[test]
fn warp_reduce_emits_shfl_bfly_and_shared_barrier_only_when_multi_warp() {
    let src_256 = r#"
module test::red256;
@shader(workgroup = 256)
fn sum256(xs: Slice<f32>) -> f32 effect(pure) { return reduce_sum(xs); }
"#;
    let art256 = compile_source_to_ptx(src_256).unwrap();
    let ep256 = art256.find_entry("sum256").unwrap();
    assert!(ep256.uses_warp_shfl && ep256.uses_shared_barrier);
    assert!(art256.ptx_source.contains("shfl.sync.bfly.b32"));
    assert!(art256.ptx_source.contains(".shared .align 4 .b32 smem_red_0[8];"));
    assert!(art256.ptx_source.contains("bar.sync 0;"));

    let src_32 = r#"
module test::red32;
@shader(workgroup = 32)
fn max32(xs: Slice<i32>) -> i32 effect(pure) { return reduce_max(xs); }
"#;
    let art32 = compile_source_to_ptx(src_32).unwrap();
    let ep32 = art32.find_entry("max32").unwrap();
    assert!(ep32.uses_warp_shfl && !ep32.uses_shared_barrier);
    assert!(art32.ptx_source.contains("shfl.sync.bfly.b32"));
    assert!(art32.ptx_source.contains("0x80000000"), "i32 reduce_max identity must be i32::MIN");
    assert!(!art32.ptx_source.contains(".shared"), "wg=32 single-warp reduction needs no shared mem");
    assert!(!art32.ptx_source.contains("bar.sync 0;"));
}

#[test]
fn particles_benchmark_uses_fma_and_store_to_load_forwarding() {
    let b = &build_benchmark_suite()[0];
    let art = compile_source_to_ptx_for_fn(&b.vuro_source, &b.entry_point).unwrap();
    let ptx = &art.ptx_source;
    assert!(ptx.contains("fma.rn.f32"), "particles kernel must emit fma.rn.f32");
    assert!(ptx.contains("ld.global.nc.f32"), "read-only mass col must use ld.global.nc.f32");
    // 6 rw loads (pos.xyz, vel.xyz) + 1 ro load (mass) = 7 loads total (no redundant vel reload!)
    let rw_loads = ptx.matches("ld.global.f32").count();
    let ro_loads = ptx.matches("ld.global.nc.f32").count();
    assert_eq!(ro_loads, 1, "expected 1 read-only load (mass), got {ro_loads}");
    assert_eq!(rw_loads, 6, "store-to-load forwarding should eliminate redundant vel reloads (expected 6, got {rw_loads})");
}

#[test]
fn shared_atomic_and_multi_entry_and_manifest_json() {
    let src = r#"
module test::multi_atomic;
struct Item { v: f32, k: u32 }
@shader(workgroup = 64)
fn count_bins(xs: Table<Item>, inout hist: SharedSlice<u32>, mask: u32) -> void effect(pure) {
    for i in 0..xs.len() {
        let idx = xs.k[i] & mask;
        let _old = hist.atomic_add(idx, 1u32);
    }
}
@shader(workgroup = 64)
fn sum_vals(xs: Table<Item>) -> f32 effect(pure) {
    return reduce_sum(xs.v);
}
"#;
    let art = compile_source_to_ptx(src).unwrap();
    assert_eq!(art.entry_points.len(), 2);
    assert!(art.ptx_source.contains("atom.global.add.u32"));
    assert!(art.ptx_source.contains("shfl.sync.bfly.b32"));
    let json = art.to_manifest_json();
    assert!(json.contains("\"target_arch\":\"sm_86\""));
    assert!(json.contains("\"count_bins\"") && json.contains("\"sum_vals\""));
    let ep0 = art.find_entry("count_bins").unwrap();
    assert!(ep0.params.iter().any(|p| matches!(p.kind, PtxParamKind::SharedAtomic { .. })));
}

#[test]
fn verify_ir_tv_optimizes_and_validates_pure_int_shader() {
    let src = r#"
module test::tv_int;
fn helper_mul8(x: i32) -> i32 effect(pure) {
    return (x * 8) + 0;
}
@shader(workgroup = 64)
fn scale_int(xs: Slice<i32>, inout out: Slice<i32>) -> void effect(pure) {
    for i in 0..xs.len() {
        out[i] = helper_mul8(xs[i]);
    }
}
"#;
    let opts = EmitOptions { optimize_and_verify_tv: true, ..EmitOptions::default() };
    let art = compile_source_to_ptx_with_options(src, None, opts).expect("TV-verified PTX emit must succeed");
    assert!(art.tv_verified_fns >= 1, "expected >=1 TV-verified function");
    assert!(art.tv_opt_rewrites >= 1, "expected strength-reduce/algebraic rewrites");
    assert!(art.ptx_source.contains("shl.b32"), "strength reduction x*8 -> x<<3 must lower to shl.b32");
}

#[test]
fn negative_rejects_non_shader_io_pool_recursion_nonuniform_and_bad_wg() {
    // 1. Non-shader module
    let no_shader = "module neg::no_sh;\nfn add(a: i32, b: i32) -> i32 effect(pure) { return a + b; }";
    let e1 = compile_source_to_ptx(no_shader).unwrap_err();
    assert!(matches!(e1[0], PtxError::NoShaderEntryPoints { .. }));

    // 2. effect(io) shader
    let io_shader = "module neg::io_sh;\n@shader(workgroup = 64)\nfn bad(inout xs: Slice<f32>) -> void effect(io) { for i in 0..xs.len() { xs[i] = 1.0f32; } }";
    assert!(compile_source_to_ptx(io_shader).is_err(), "effect(io) shader must be rejected");

    // 3. Pool<T> inside shader
    let pool_shader = "module neg::pool_sh;\nstruct Node { x: f32 }\n@shader(workgroup = 64)\nfn bad(p: Pool<Node>) -> void effect(pure) { return; }";
    assert!(compile_source_to_ptx(pool_shader).is_err(), "Pool<T> shader param must be rejected");

    // 4. Non-atomic write to SharedSlice
    let non_atomic = "module neg::na;\n@shader(workgroup = 64)\nfn bad(inout sh: SharedSlice<u32>) -> void effect(pure) { for i in 0..sh.len() { sh[i] = 1u32; } }";
    assert!(compile_source_to_ptx(non_atomic).is_err(), "non-atomic SharedSlice write must be rejected");

    // 5. Recursion in shader helper
    let rec = "module neg::rec;\nfn f(n: i32) -> i32 effect(pure) { if n <= 0 { return 1; } return f(n - 1); }\n@shader(workgroup = 64)\nfn bad(xs: Slice<i32>, inout out: Slice<i32>) -> void effect(pure) { for i in 0..xs.len() { out[i] = f(xs[i]); } }";
    let e5 = compile_source_to_ptx(rec).unwrap_err();
    assert!(e5.iter().any(|e| matches!(e, PtxError::RecursionUnsupported { .. })));

    // 6. Non-uniform reduction inside branch
    let non_unif = "module neg::nu;\n@shader(workgroup = 64)\nfn bad(xs: Slice<f32>, flag: bool) -> f32 effect(pure) { if flag { return reduce_sum(xs); } return 0.0f32; }";
    let e6 = compile_source_to_ptx(non_unif).unwrap_err();
    assert!(e6.iter().any(|e| matches!(e, PtxError::NonUniformReduce { .. })));

    // 7. Unsupported f64 in shader
    let f64_sh = "module neg::f64;\n@shader(workgroup = 64)\nfn bad(xs: Slice<f64>, inout ys: Slice<f64>) -> void effect(pure) { for i in 0..xs.len() { ys[i] = xs[i]; } }";
    let e7 = compile_source_to_ptx(f64_sh).unwrap_err();
    assert!(e7.iter().any(|e| matches!(e, PtxError::UnsupportedType { .. })));

    // 8. Non-power-of-two workgroup for warp reduction
    let bad_wg = "module neg::wg;\n@shader(workgroup = 48)\nfn bad(xs: Slice<f32>) -> f32 effect(pure) { return reduce_sum(xs); }";
    let e8 = compile_source_to_ptx(bad_wg).unwrap_err();
    assert!(e8.iter().any(|e| matches!(e, PtxError::InvalidWorkgroupSize { .. })));
}

#[test]
fn stage_rtx3090_bundle_generates_all_16_ptx_and_ref_eval_bins() {
    let dir = std::env::temp_dir().join(format!("vuro_gpu006_test_stage_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let m = stage_rtx3090_bundle(&dir, 0xB3E6_2026_0006).expect("staging must succeed");
    assert_eq!(m.oracle_cases, 13);
    assert_eq!(m.bench_kernels, 3);
    assert_eq!(m.ptx_files.len(), 16);
    assert!(m.max_emit_us < 50_000);
    assert!(dir.join("oracle_manifest.tsv").is_file());
    assert!(dir.join("bench_manifest.tsv").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}
