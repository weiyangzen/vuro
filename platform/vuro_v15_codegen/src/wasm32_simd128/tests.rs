// SPDX-License-Identifier: Apache-2.0
//! Live WebAssembly 2.0 `SIMD128` + 4..256 MiB Freelist execution, 72k-cycle zero-growth soak,
//! and double-free trap tests executed via live `node` WebAssembly runtime (`VUR-Z-009`).

use std::process::Command;

use vuro_v15_unified::compile_source;

use crate::wasm32_simd128::{emit_wasm32_simd128, FreelistConfig, DEFAULT_MAX_PAGES, DEFAULT_MIN_PAGES};

#[test]
fn test_wasm32_simd128_and_freelist_live_execution_and_72k_soak() {
    let sample_vuro = r#"
module test::soa_vec;
fn saxpy(a: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) pre(x.len() == y.len()) {
    for i in 0..x.len() { y[i] = a * x[i] + y[i]; }
}
"#;
    let hir = compile_source(sample_vuro).expect("compile sample failed");
    let cfg = FreelistConfig::default();
    assert_eq!(cfg.min_pages, DEFAULT_MIN_PAGES);
    assert_eq!(cfg.max_pages, DEFAULT_MAX_PAGES);

    let art = emit_wasm32_simd128(Some(&hir), cfg).expect("SIMD128 emit failed");
    assert_eq!(&art.bytes[0..8], &[0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00]);
    assert!(art.simd128_ops_emitted >= 20, "simd_ops={}", art.simd128_ops_emitted);
    assert!(art.bulk_mem_ops_emitted >= 2);
    assert_eq!(art.vectorized_soa_loops_detected, 1);

    // Reject invalid configs outside 4..256 MiB
    assert!(emit_wasm32_simd128(None, FreelistConfig { min_pages: 16, max_pages: 64 }).is_err());
    assert!(emit_wasm32_simd128(None, FreelistConfig { min_pages: 64, max_pages: 8192 }).is_err());

    // Live validation & execution in Node.js WebAssembly SIMD128 runtime!
    let tmp = std::env::temp_dir().join(format!("vur_z009_simd_{}", std::process::id()));
    let wasm_path = tmp.with_extension("wasm");
    let js_path = tmp.with_extension("mjs");
    std::fs::write(&wasm_path, &art.bytes).unwrap();

    let js = format!(
        r#"import fs from 'node:fs';
const bytes = fs.readFileSync({:?});
if (!WebAssembly.validate(bytes)) throw new Error('WebAssembly.validate FAILED');
const {{ instance }} = await WebAssembly.instantiate(bytes);
const ex = instance.exports;
ex.vuro_fl_init();
if (ex.vuro_fl_page_count() !== 64) throw new Error('expected 64 initial pages (4 MiB)');

// 1. Test 4-wide f32x4 SAXPY + dot + reduce_sum on non-multiple-of-4 length (len = 19)
const N = 19;
const px = ex.vuro_fl_alloc(N * 4);
const py = ex.vuro_fl_alloc(N * 4);
const f32 = new Float32Array(ex.memory.buffer);
for (let i = 0; i < N; i++) {{
  f32[(px >> 2) + i] = i + 1;
  f32[(py >> 2) + i] = (i + 1) * 2;
}}
const dot = ex.vuro_simd_dot_f32(px, py, N);
// sum_(i=1..19) 2*i^2 = 2 * 19*20*39/6 = 4940
if (Math.abs(dot - 4940.0) > 1e-3) throw new Error('dot mismatch: ' + dot);

ex.vuro_simd_saxpy_f32(3.0, px, py, N);
// y[i] = 3*(i+1) + 2*(i+1) = 5*(i+1); sum = 5 * 19*20/2 = 950
const sum = ex.vuro_simd_reduce_sum_f32(py, N);
if (Math.abs(sum - 950.0) > 1e-3) throw new Error('saxpy/sum mismatch: ' + sum);

// 2. Test 4-wide i32x4 vec_add on len = 17 + bulk-memory copy
const M = 17;
const ix = ex.vuro_fl_alloc(M * 4);
const iy = ex.vuro_fl_alloc(M * 4);
const io = ex.vuro_fl_alloc(M * 4);
const i32v = new Int32Array(ex.memory.buffer);
for (let i = 0; i < M; i++) {{
  i32v[(ix >> 2) + i] = i * 10;
  i32v[(iy >> 2) + i] = i + 5;
}}
ex.vuro_simd_vec_add_i32(ix, iy, io, M);
for (let i = 0; i < M; i++) {{
  if (i32v[(io >> 2) + i] !== i * 11 + 5) throw new Error('i32x4 add mismatch at ' + i);
}}
const icopy = ex.vuro_fl_alloc(M * 4);
ex.vuro_simd_memcpy(icopy, io, M * 4);
if (i32v[(icopy >> 2) + 16] !== 16 * 11 + 5) throw new Error('memcpy mismatch');

ex.vuro_fl_free(px);
ex.vuro_fl_free(py);
ex.vuro_fl_free(ix);
ex.vuro_fl_free(iy);
ex.vuro_fl_free(io);
ex.vuro_fl_free(icopy);
if (ex.vuro_fl_live_bytes() !== 0 || ex.vuro_fl_live_blocks() !== 0) {{
  throw new Error('leak after unit test: ' + ex.vuro_fl_live_bytes());
}}

// 3. 72,000-cycle (10-minute 120Hz equivalent) zero-growth freelist soak!
for (let frame = 0; frame < 72000; frame++) {{
  const p1 = ex.vuro_fl_alloc(256);
  const p2 = ex.vuro_fl_alloc(1024);
  ex.vuro_fl_free(p1);
  ex.vuro_fl_free(p2);
}}
if (ex.vuro_fl_live_bytes() !== 0 || ex.vuro_fl_live_blocks() !== 0) {{
  throw new Error('soak leak: ' + ex.vuro_fl_live_bytes());
}}
if (ex.vuro_fl_page_count() !== 64) {{
  throw new Error('unexpected memory growth during 72k soak: pages=' + ex.vuro_fl_page_count());
}}
if (ex.vuro_fl_reuse_hits() < 140000) {{
  throw new Error('expected high freelist reuse hits, got ' + ex.vuro_fl_reuse_hits());
}}

// 4. Negative trap: double-free MUST trap with WebAssembly.RuntimeError (unreachable)
const dp = ex.vuro_fl_alloc(64);
ex.vuro_fl_free(dp);
let trapped = false;
try {{
  ex.vuro_fl_free(dp);
}} catch (e) {{
  trapped = true;
}}
if (!trapped) throw new Error('double-free failed to trap!');

console.log(`SIMD128_SOAK_OK:dot=${{dot}}:sum=${{sum}}:pages=${{ex.vuro_fl_page_count()}}:live=${{ex.vuro_fl_live_bytes()}}:reuses=${{ex.vuro_fl_reuse_hits()}}`);
"#,
        wasm_path.display().to_string()
    );
    std::fs::write(&js_path, &js).unwrap();
    let out = Command::new("node")
        .arg(&js_path)
        .output()
        .expect("node must be available");
    let _ = std::fs::remove_file(&wasm_path);
    let _ = std::fs::remove_file(&js_path);
    assert!(
        out.status.success(),
        "node SIMD128 execution failed: {}\nstdout: {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("SIMD128_SOAK_OK:dot=4940:sum=950:pages=64:live=0:"),
        "stdout={}",
        stdout
    );
}
