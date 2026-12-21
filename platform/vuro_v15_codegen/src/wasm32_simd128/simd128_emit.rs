// SPDX-License-Identifier: Apache-2.0
//! Authentic Wasm32 `SIMD128` (`0xFD` prefix, `v128 = 0x7B`) & Bulk-Memory (`0xFC`)
//! Binary Module Emitter + Bounded 4..256 MiB Freelist Allocator Engine (`VUR-Z-009`).

use vuro_v15_unified::{HirModule, HirStmt};

use crate::wasm32_simd128::freelist::{
    build_fl_alloc_body, build_fl_free_body, build_fl_getter_body, build_fl_init_body,
    build_fl_page_count_body, emit_i32_const, emit_local_get, emit_local_set,
    encode_func_body, push_uleb, FreelistConfig, OFF_HIGH_WATER, OFF_LIVE_BLOCKS, OFF_LIVE_BYTES,
    OFF_REUSE_HITS,
};

/// WebAssembly value type encodings.
pub const TY_I32: u8 = 0x7F;
pub const TY_F32: u8 = 0x7D;
pub const TY_V128: u8 = 0x7B;

/// Emitted Wasm32 `SIMD128` + Freelist module artifact with exact telemetry.
#[derive(Debug, Clone)]
pub struct WasmSimd128Artifact {
    pub bytes: Vec<u8>,
    pub exported_fns: Vec<String>,
    pub min_pages: u32,
    pub max_pages: u32,
    pub simd128_ops_emitted: usize,
    pub bulk_mem_ops_emitted: usize,
    pub vectorized_soa_loops_detected: usize,
}

/// Low-level Wasm32 `SIMD128` (`0xFD`) instruction encoder.
pub struct Simd128Encoder<'a> {
    pub code: &'a mut Vec<u8>,
    pub simd_ops: usize,
    pub bulk_ops: usize,
}

impl<'a> Simd128Encoder<'a> {
    pub fn new(code: &'a mut Vec<u8>) -> Self {
        Self { code, simd_ops: 0, bulk_ops: 0 }
    }

    pub fn v128_load(&mut self, offset: u32) {
        self.code.push(0xFD);
        push_uleb(self.code, 0); // v128.load
        push_uleb(self.code, 2); // align = 2^2 = 4B (natural f32/i32 array alignment)
        push_uleb(self.code, offset);
        self.simd_ops += 1;
    }

    pub fn v128_store(&mut self, offset: u32) {
        self.code.push(0xFD);
        push_uleb(self.code, 11); // v128.store
        push_uleb(self.code, 2);
        push_uleb(self.code, offset);
        self.simd_ops += 1;
    }

    pub fn v128_const_zero(&mut self) {
        self.code.push(0xFD);
        push_uleb(self.code, 12); // v128.const
        self.code.extend_from_slice(&[0u8; 16]);
        self.simd_ops += 1;
    }

    pub fn f32x4_splat(&mut self) {
        self.code.push(0xFD);
        push_uleb(self.code, 0x13);
        self.simd_ops += 1;
    }

    pub fn f32x4_extract_lane(&mut self, lane: u8) {
        self.code.push(0xFD);
        push_uleb(self.code, 0x1F);
        self.code.push(lane);
        self.simd_ops += 1;
    }

    pub fn f32x4_add(&mut self) {
        self.code.push(0xFD);
        push_uleb(self.code, 0xE4);
        self.simd_ops += 1;
    }

    pub fn f32x4_mul(&mut self) {
        self.code.push(0xFD);
        push_uleb(self.code, 0xE6);
        self.simd_ops += 1;
    }

    pub fn i32x4_add(&mut self) {
        self.code.push(0xFD);
        push_uleb(self.code, 0xAE);
        self.simd_ops += 1;
    }

    pub fn memory_copy(&mut self) {
        self.code.extend_from_slice(&[0xFC, 0x0A, 0x00, 0x00]);
        self.bulk_ops += 1;
    }
}

/// Emit `vuro_simd_saxpy_f32(a: f32, x_ptr: i32, y_ptr: i32, len: i32) -> ()`:
/// 4-wide `f32x4` SIMD128 main loop (`y[i..i+4] = a * x[i..i+4] + y[i..i+4]`) + scalar tail.
fn build_simd_saxpy_f32() -> (Vec<u8>, usize) {
    // params: 0: a (f32), 1: x_ptr (i32), 2: y_ptr (i32), 3: len (i32)
    // locals: 4: i (i32), 5: vec_end (i32), 6: off (i32), 7: va (v128)
    let mut c = Vec::new();
    let mut simd = Simd128Encoder::new(&mut c);

    // va = f32x4.splat(a)
    emit_local_get(simd.code, 0);
    simd.f32x4_splat();
    emit_local_set(simd.code, 7);

    // vec_end = len & !3
    emit_local_get(simd.code, 3);
    emit_i32_const(simd.code, !3i32);
    simd.code.push(0x71); // i32.and
    emit_local_set(simd.code, 5);

    // i = 0
    emit_i32_const(simd.code, 0);
    emit_local_set(simd.code, 4);

    // 4-wide SIMD128 loop
    simd.code.extend_from_slice(&[0x02, 0x40]); // block $done_vec
    simd.code.extend_from_slice(&[0x03, 0x40]); // loop $vec
    emit_local_get(simd.code, 4);
    emit_local_get(simd.code, 5);
    simd.code.push(0x4F); // i32.ge_u
    simd.code.extend_from_slice(&[0x0D, 0x01]); // br_if $done_vec

    // off = i << 2
    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    emit_local_set(simd.code, 6);

    // dst_addr = y_ptr + off
    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);

    // val = f32x4.add(f32x4.mul(va, v128.load(x_ptr + off)), v128.load(y_ptr + off))
    emit_local_get(simd.code, 7);
    emit_local_get(simd.code, 1);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.v128_load(0);
    simd.f32x4_mul();

    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.v128_load(0);
    simd.f32x4_add();

    simd.v128_store(0);

    // i += 4
    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 4);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 4);
    simd.code.extend_from_slice(&[0x0C, 0x00]); // br $vec
    simd.code.push(0x0B); // end loop
    simd.code.push(0x0B); // end block

    // Scalar tail loop for remaining (len % 4) elements
    simd.code.extend_from_slice(&[0x02, 0x40]);
    simd.code.extend_from_slice(&[0x03, 0x40]);
    emit_local_get(simd.code, 4);
    emit_local_get(simd.code, 3);
    simd.code.push(0x4F); // i32.ge_u
    simd.code.extend_from_slice(&[0x0D, 0x01]);

    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    emit_local_set(simd.code, 6);

    // y[i] = a * x[i] + y[i]
    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);

    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 1);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x2A, 0x02, 0x00]); // f32.load
    simd.code.push(0x94); // f32.mul

    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x2A, 0x02, 0x00]); // f32.load
    simd.code.push(0x92); // f32.add
    simd.code.extend_from_slice(&[0x38, 0x02, 0x00]); // f32.store

    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 1);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 4);
    simd.code.extend_from_slice(&[0x0C, 0x00]);
    simd.code.push(0x0B);
    simd.code.push(0x0B);

    let ops = simd.simd_ops;
    (encode_func_body(&[(3, TY_I32), (1, TY_V128)], &c), ops)
}

/// Emit `vuro_simd_reduce_sum_f32(ptr: i32, len: i32) -> f32`:
/// 4-wide `f32x4.add` accumulator + horizontal lane extraction + scalar tail!
fn build_simd_reduce_sum_f32() -> (Vec<u8>, usize) {
    // params: 0: ptr (i32), 1: len (i32)
    // locals: 2: i (i32), 3: vec_end (i32), 4: acc_v (v128), 5: acc_s (f32)
    let mut c = Vec::new();
    let mut simd = Simd128Encoder::new(&mut c);

    simd.v128_const_zero();
    emit_local_set(simd.code, 4);

    emit_local_get(simd.code, 1);
    emit_i32_const(simd.code, !3i32);
    simd.code.push(0x71);
    emit_local_set(simd.code, 3);

    emit_i32_const(simd.code, 0);
    emit_local_set(simd.code, 2);

    simd.code.extend_from_slice(&[0x02, 0x40]);
    simd.code.extend_from_slice(&[0x03, 0x40]);
    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 3);
    simd.code.push(0x4F);
    simd.code.extend_from_slice(&[0x0D, 0x01]);

    emit_local_get(simd.code, 4);
    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 2);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    simd.code.push(0x6A);
    simd.v128_load(0);
    simd.f32x4_add();
    emit_local_set(simd.code, 4);

    emit_local_get(simd.code, 2);
    emit_i32_const(simd.code, 4);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 2);
    simd.code.extend_from_slice(&[0x0C, 0x00]);
    simd.code.push(0x0B);
    simd.code.push(0x0B);

    // Horizontal sum across 4 lanes
    emit_local_get(simd.code, 4);
    simd.f32x4_extract_lane(0);
    emit_local_get(simd.code, 4);
    simd.f32x4_extract_lane(1);
    simd.code.push(0x92);
    emit_local_get(simd.code, 4);
    simd.f32x4_extract_lane(2);
    simd.code.push(0x92);
    emit_local_get(simd.code, 4);
    simd.f32x4_extract_lane(3);
    simd.code.push(0x92);
    emit_local_set(simd.code, 5);

    // Scalar tail
    simd.code.extend_from_slice(&[0x02, 0x40]);
    simd.code.extend_from_slice(&[0x03, 0x40]);
    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 1);
    simd.code.push(0x4F);
    simd.code.extend_from_slice(&[0x0D, 0x01]);

    emit_local_get(simd.code, 5);
    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 2);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x2A, 0x02, 0x00]);
    simd.code.push(0x92);
    emit_local_set(simd.code, 5);

    emit_local_get(simd.code, 2);
    emit_i32_const(simd.code, 1);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 2);
    simd.code.extend_from_slice(&[0x0C, 0x00]);
    simd.code.push(0x0B);
    simd.code.push(0x0B);

    emit_local_get(simd.code, 5);
    let ops = simd.simd_ops;
    (encode_func_body(&[(2, TY_I32), (1, TY_V128), (1, TY_F32)], &c), ops)
}

/// Emit `vuro_simd_dot_f32(x_ptr: i32, y_ptr: i32, len: i32) -> f32`:
/// 4-wide `f32x4.mul` + `f32x4.add` dot product + scalar tail.
fn build_simd_dot_f32() -> (Vec<u8>, usize) {
    // params: 0: x_ptr, 1: y_ptr, 2: len
    // locals: 3: i, 4: vec_end, 5: off, 6: acc_v (v128), 7: acc_s (f32)
    let mut c = Vec::new();
    let mut simd = Simd128Encoder::new(&mut c);

    simd.v128_const_zero();
    emit_local_set(simd.code, 6);

    emit_local_get(simd.code, 2);
    emit_i32_const(simd.code, !3i32);
    simd.code.push(0x71);
    emit_local_set(simd.code, 4);

    emit_i32_const(simd.code, 0);
    emit_local_set(simd.code, 3);

    simd.code.extend_from_slice(&[0x02, 0x40]);
    simd.code.extend_from_slice(&[0x03, 0x40]);
    emit_local_get(simd.code, 3);
    emit_local_get(simd.code, 4);
    simd.code.push(0x4F);
    simd.code.extend_from_slice(&[0x0D, 0x01]);

    emit_local_get(simd.code, 3);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    emit_local_set(simd.code, 5);

    emit_local_get(simd.code, 6);
    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 5);
    simd.code.push(0x6A);
    simd.v128_load(0);
    emit_local_get(simd.code, 1);
    emit_local_get(simd.code, 5);
    simd.code.push(0x6A);
    simd.v128_load(0);
    simd.f32x4_mul();
    simd.f32x4_add();
    emit_local_set(simd.code, 6);

    emit_local_get(simd.code, 3);
    emit_i32_const(simd.code, 4);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 3);
    simd.code.extend_from_slice(&[0x0C, 0x00]);
    simd.code.push(0x0B);
    simd.code.push(0x0B);

    // Horizontal reduce
    emit_local_get(simd.code, 6);
    simd.f32x4_extract_lane(0);
    emit_local_get(simd.code, 6);
    simd.f32x4_extract_lane(1);
    simd.code.push(0x92);
    emit_local_get(simd.code, 6);
    simd.f32x4_extract_lane(2);
    simd.code.push(0x92);
    emit_local_get(simd.code, 6);
    simd.f32x4_extract_lane(3);
    simd.code.push(0x92);
    emit_local_set(simd.code, 7);

    // Tail
    simd.code.extend_from_slice(&[0x02, 0x40]);
    simd.code.extend_from_slice(&[0x03, 0x40]);
    emit_local_get(simd.code, 3);
    emit_local_get(simd.code, 2);
    simd.code.push(0x4F);
    simd.code.extend_from_slice(&[0x0D, 0x01]);

    emit_local_get(simd.code, 3);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    emit_local_set(simd.code, 5);

    emit_local_get(simd.code, 7);
    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 5);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x2A, 0x02, 0x00]);
    emit_local_get(simd.code, 1);
    emit_local_get(simd.code, 5);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x2A, 0x02, 0x00]);
    simd.code.push(0x94);
    simd.code.push(0x92);
    emit_local_set(simd.code, 7);

    emit_local_get(simd.code, 3);
    emit_i32_const(simd.code, 1);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 3);
    simd.code.extend_from_slice(&[0x0C, 0x00]);
    simd.code.push(0x0B);
    simd.code.push(0x0B);

    emit_local_get(simd.code, 7);
    let ops = simd.simd_ops;
    (encode_func_body(&[(3, TY_I32), (1, TY_V128), (1, TY_F32)], &c), ops)
}

/// Emit `vuro_simd_vec_add_i32(x_ptr: i32, y_ptr: i32, out_ptr: i32, len: i32) -> ()`:
/// 4-wide `i32x4.add` + scalar tail.
fn build_simd_vec_add_i32() -> (Vec<u8>, usize) {
    // params: 0: x_ptr, 1: y_ptr, 2: out_ptr, 3: len
    // locals: 4: i, 5: vec_end, 6: off
    let mut c = Vec::new();
    let mut simd = Simd128Encoder::new(&mut c);

    emit_local_get(simd.code, 3);
    emit_i32_const(simd.code, !3i32);
    simd.code.push(0x71);
    emit_local_set(simd.code, 5);

    emit_i32_const(simd.code, 0);
    emit_local_set(simd.code, 4);

    simd.code.extend_from_slice(&[0x02, 0x40]);
    simd.code.extend_from_slice(&[0x03, 0x40]);
    emit_local_get(simd.code, 4);
    emit_local_get(simd.code, 5);
    simd.code.push(0x4F);
    simd.code.extend_from_slice(&[0x0D, 0x01]);

    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    emit_local_set(simd.code, 6);

    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);

    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.v128_load(0);

    emit_local_get(simd.code, 1);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.v128_load(0);

    simd.i32x4_add();
    simd.v128_store(0);

    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 4);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 4);
    simd.code.extend_from_slice(&[0x0C, 0x00]);
    simd.code.push(0x0B);
    simd.code.push(0x0B);

    // Scalar tail
    simd.code.extend_from_slice(&[0x02, 0x40]);
    simd.code.extend_from_slice(&[0x03, 0x40]);
    emit_local_get(simd.code, 4);
    emit_local_get(simd.code, 3);
    simd.code.push(0x4F);
    simd.code.extend_from_slice(&[0x0D, 0x01]);

    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 2);
    simd.code.push(0x74);
    emit_local_set(simd.code, 6);

    emit_local_get(simd.code, 2);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);

    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x28, 0x02, 0x00]);
    emit_local_get(simd.code, 1);
    emit_local_get(simd.code, 6);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x28, 0x02, 0x00]);
    simd.code.push(0x6A);
    simd.code.extend_from_slice(&[0x36, 0x02, 0x00]);

    emit_local_get(simd.code, 4);
    emit_i32_const(simd.code, 1);
    simd.code.push(0x6A);
    emit_local_set(simd.code, 4);
    simd.code.extend_from_slice(&[0x0C, 0x00]);
    simd.code.push(0x0B);
    simd.code.push(0x0B);

    let ops = simd.simd_ops;
    (encode_func_body(&[(3, TY_I32)], &c), ops)
}

/// Emit `vuro_simd_memcpy(dst: i32, src: i32, len: i32) -> ()` via bulk-memory `memory.copy`.
fn build_bulk_memcpy() -> (Vec<u8>, usize) {
    let mut c = Vec::new();
    let mut simd = Simd128Encoder::new(&mut c);
    emit_local_get(simd.code, 0);
    emit_local_get(simd.code, 1);
    emit_local_get(simd.code, 2);
    simd.memory_copy();
    let bops = simd.bulk_ops;
    (encode_func_body(&[], &c), bops)
}

fn push_section(wasm: &mut Vec<u8>, sec_id: u8, payload: &[u8]) {
    wasm.push(sec_id);
    push_uleb(wasm, payload.len() as u32);
    wasm.extend_from_slice(payload);
}

fn encode_sig(out: &mut Vec<u8>, params: &[u8], results: &[u8]) {
    out.push(0x60);
    push_uleb(out, params.len() as u32);
    out.extend_from_slice(params);
    push_uleb(out, results.len() as u32);
    out.extend_from_slice(results);
}

fn count_vectorizable_soa_loops(module: &HirModule) -> usize {
    let mut count = 0usize;
    for f in &module.functions {
        for s in &f.body {
            if let HirStmt::ForRange { body, .. } = s {
                let has_col_or_idx = body.iter().any(|b| {
                    matches!(
                        b,
                        HirStmt::TableColSet { .. } | HirStmt::IndexSet { .. }
                    )
                });
                if has_col_or_idx {
                    count += 1;
                }
            }
        }
    }
    count
}

/// Emit a complete, standalone, valid WebAssembly 2.0 (`\0asm`) binary containing:
/// - Bounded `4..256 MiB` (`min_pages..=max_pages`) linear memory
/// - O(1) segregated freelist allocator (`vuro_fl_init`, `vuro_fl_alloc`, `vuro_fl_free` + telemetry)
/// - Authentic `SIMD128` (`0xFD`) vectorized kernels (`saxpy_f32`, `reduce_sum_f32`, `dot_f32`, `vec_add_i32`)
/// - Bulk-memory `memory.copy` (`vuro_simd_memcpy`)
pub fn emit_wasm32_simd128(
    module: Option<&HirModule>,
    cfg: FreelistConfig,
) -> Result<WasmSimd128Artifact, String> {
    cfg.validate()?;
    let vectorized_soa_loops_detected = module.map(count_vectorizable_soa_loops).unwrap_or(0);

    let mut wasm = Vec::with_capacity(4096);
    wasm.extend_from_slice(&[0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00]); // \0asm v1

    // 1. Type section (9 unique function signatures)
    let mut ty_sec = Vec::new();
    push_uleb(&mut ty_sec, 9);
    encode_sig(&mut ty_sec, &[], &[]);                                 // 0: () -> ()
    encode_sig(&mut ty_sec, &[TY_I32], &[TY_I32]);                     // 1: (i32) -> i32
    encode_sig(&mut ty_sec, &[TY_I32], &[]);                           // 2: (i32) -> ()
    encode_sig(&mut ty_sec, &[], &[TY_I32]);                           // 3: () -> i32
    encode_sig(&mut ty_sec, &[TY_F32, TY_I32, TY_I32, TY_I32], &[]);   // 4: saxpy
    encode_sig(&mut ty_sec, &[TY_I32, TY_I32], &[TY_F32]);             // 5: reduce_sum
    encode_sig(&mut ty_sec, &[TY_I32, TY_I32, TY_I32], &[TY_F32]);     // 6: dot
    encode_sig(&mut ty_sec, &[TY_I32, TY_I32, TY_I32, TY_I32], &[]);   // 7: vec_add_i32
    encode_sig(&mut ty_sec, &[TY_I32, TY_I32, TY_I32], &[]);           // 8: memcpy
    push_section(&mut wasm, 1, &ty_sec);

    // 2. Function section (13 functions)
    let fn_type_indices: [(u32, &str); 13] = [
        (0, "vuro_fl_init"),
        (1, "vuro_fl_alloc"),
        (2, "vuro_fl_free"),
        (3, "vuro_fl_live_bytes"),
        (3, "vuro_fl_live_blocks"),
        (3, "vuro_fl_high_water"),
        (3, "vuro_fl_reuse_hits"),
        (3, "vuro_fl_page_count"),
        (4, "vuro_simd_saxpy_f32"),
        (5, "vuro_simd_reduce_sum_f32"),
        (6, "vuro_simd_dot_f32"),
        (7, "vuro_simd_vec_add_i32"),
        (8, "vuro_simd_memcpy"),
    ];
    let mut fn_sec = Vec::new();
    push_uleb(&mut fn_sec, fn_type_indices.len() as u32);
    for &(tid, _) in &fn_type_indices {
        push_uleb(&mut fn_sec, tid);
    }
    push_section(&mut wasm, 3, &fn_sec);

    // 3. Memory section: 1 memory with explicit [min_pages, max_pages] (4..256 MiB!)
    let mut mem_sec = Vec::new();
    push_uleb(&mut mem_sec, 1);
    mem_sec.push(0x01); // flags: has maximum
    push_uleb(&mut mem_sec, cfg.min_pages);
    push_uleb(&mut mem_sec, cfg.max_pages);
    push_section(&mut wasm, 5, &mem_sec);

    // 4. Export section: memory + all 13 functions
    let mut exp_sec = Vec::new();
    push_uleb(&mut exp_sec, (1 + fn_type_indices.len()) as u32);
    // Export memory
    push_uleb(&mut exp_sec, 6);
    exp_sec.extend_from_slice(b"memory");
    exp_sec.push(0x02); // kind = memory
    push_uleb(&mut exp_sec, 0);
    let mut exported_fns = Vec::with_capacity(fn_type_indices.len());
    for (idx, &(_, name)) in fn_type_indices.iter().enumerate() {
        push_uleb(&mut exp_sec, name.len() as u32);
        exp_sec.extend_from_slice(name.as_bytes());
        exp_sec.push(0x00); // kind = func
        push_uleb(&mut exp_sec, idx as u32);
        exported_fns.push(name.to_string());
    }
    push_section(&mut wasm, 7, &exp_sec);

    // 5. Code section
    let (saxpy_body, ops1) = build_simd_saxpy_f32();
    let (sum_body, ops2) = build_simd_reduce_sum_f32();
    let (dot_body, ops3) = build_simd_dot_f32();
    let (iadd_body, ops4) = build_simd_vec_add_i32();
    let (mcpy_body, bops) = build_bulk_memcpy();

    let bodies: Vec<Vec<u8>> = vec![
        build_fl_init_body(),
        build_fl_alloc_body(0),
        build_fl_free_body(),
        build_fl_getter_body(OFF_LIVE_BYTES),
        build_fl_getter_body(OFF_LIVE_BLOCKS),
        build_fl_getter_body(OFF_HIGH_WATER),
        build_fl_getter_body(OFF_REUSE_HITS),
        build_fl_page_count_body(),
        saxpy_body,
        sum_body,
        dot_body,
        iadd_body,
        mcpy_body,
    ];
    let mut code_sec = Vec::new();
    push_uleb(&mut code_sec, bodies.len() as u32);
    for b in bodies {
        code_sec.extend_from_slice(&b);
    }
    push_section(&mut wasm, 10, &code_sec);

    Ok(WasmSimd128Artifact {
        bytes: wasm,
        exported_fns,
        min_pages: cfg.min_pages,
        max_pages: cfg.max_pages,
        simd128_ops_emitted: ops1 + ops2 + ops3 + ops4,
        bulk_mem_ops_emitted: bops + 1, // +1 memory.fill in vuro_fl_init
        vectorized_soa_loops_detected,
    })
}
