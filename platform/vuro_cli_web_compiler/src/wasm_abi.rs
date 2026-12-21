// SPDX-License-Identifier: Apache-2.0
//! Zero-`wasm-bindgen` C-ABI WebAssembly exports for `vuro_web_compiler.wasm`.
//!
//! Compiles unified `Vuro v1.5` source directly inside the browser / Node.js Wasm32 runtime
//! into executable `Wasm32` (`\0asm\x01\x00\x00\x00`), `.d.ts`, `VRB2`, validated WebGPU
//! `.wgsl`, canonical formatted `.vuro`, HIR verification JSON, and linear-interval contract
//! diagnostics JSON (`fix_hint`).

use std::alloc::{alloc, dealloc, Layout};
use std::cell::RefCell;

use vuro_v15_unified::diag::json_escape;

use crate::fmt::format_source;
use crate::pipeline::{
    check_vuro_json, compile_wasm_bundle, compile_wgsl_source, eval_ref_fn, verify_ir_json,
    wasm_meta_json,
};
use crate::VURO_VERSION;

thread_local! {
    static RESULT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static META_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn set_result(bytes: Vec<u8>) {
    RESULT_BUF.with(|b| {
        *b.borrow_mut() = bytes;
    });
}

fn set_meta(bytes: Vec<u8>) {
    META_BUF.with(|b| {
        *b.borrow_mut() = bytes;
    });
}

fn set_error_json(code: &str, msg: &str) {
    let json = format!(
        "{{\"status\":\"error\",\"code\":\"{}\",\"message\":\"{}\"}}",
        json_escape(code),
        json_escape(msg),
    );
    set_result(json.into_bytes());
    set_meta(Vec::new());
}

fn read_utf8<'a>(ptr: *const u8, len: usize) -> Result<&'a str, i32> {
    if len == 0 {
        return Ok("");
    }
    if ptr.is_null() {
        set_error_json("E_NULL_PTR", "null source pointer with non-zero length");
        return Err(2);
    }
    // SAFETY: Caller allocated `ptr..ptr+len` in Wasm linear memory via `vuro_web_alloc`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).map_err(|e| {
        set_error_json("E_INVALID_UTF8", &format!("invalid UTF-8 input: {}", e));
        2
    })
}

/// Allocate `len` bytes in Wasm linear memory for passing UTF-8 source from JS.
#[no_mangle]
pub extern "C" fn vuro_web_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 1) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `len > 0` and alignment is 1 (power of two).
    unsafe { alloc(layout) }
}

/// Free a buffer previously allocated by `vuro_web_alloc`.
#[no_mangle]
pub extern "C" fn vuro_web_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len, 1) {
        // SAFETY: `ptr` and `len` match the prior `vuro_web_alloc(len)` call.
        unsafe { dealloc(ptr, layout) };
    }
}

/// Pointer to the byte slice produced by the most recent `vuro_web_*` call.
#[no_mangle]
pub extern "C" fn vuro_web_result_ptr() -> *const u8 {
    RESULT_BUF.with(|b| b.borrow().as_ptr())
}

/// Byte length of the result produced by the most recent `vuro_web_*` call.
#[no_mangle]
pub extern "C" fn vuro_web_result_len() -> usize {
    RESULT_BUF.with(|b| b.borrow().len())
}

/// Pointer to auxiliary JSON metadata produced by the most recent compile call.
#[no_mangle]
pub extern "C" fn vuro_web_meta_ptr() -> *const u8 {
    META_BUF.with(|b| b.borrow().as_ptr())
}

/// Byte length of auxiliary JSON metadata produced by the most recent compile call.
#[no_mangle]
pub extern "C" fn vuro_web_meta_len() -> usize {
    META_BUF.with(|b| b.borrow().len())
}

/// Pointer to the UTF-8 compiler version string (`"1.6.0"`).
#[no_mangle]
pub extern "C" fn vuro_web_version_ptr() -> *const u8 {
    VURO_VERSION.as_ptr()
}

/// Byte length of the UTF-8 compiler version string.
#[no_mangle]
pub extern "C" fn vuro_web_version_len() -> usize {
    VURO_VERSION.len()
}

/// Compile Vuro v1.5 source to executable `Wasm32` (`\0asm\x01\x00\x00\x00`).
/// Returns `0` on success (result buffer = `.wasm` bytes, meta buffer = JSON stats),
/// or non-zero on error (result buffer = UTF-8 error/diagnostic JSON).
#[no_mangle]
pub extern "C" fn vuro_web_compile_wasm(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    match compile_wasm_bundle(src) {
        Ok(out) => {
            set_meta(wasm_meta_json(&out).into_bytes());
            set_result(out.wasm.bytes);
            0
        }
        Err(err) => {
            set_meta(Vec::new());
            set_result(err.into_bytes());
            1
        }
    }
}

/// Compile Vuro v1.5 source to TypeScript `.d.ts` declarations for its Wasm32 exports.
#[no_mangle]
pub extern "C" fn vuro_web_compile_dts(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    match compile_wasm_bundle(src) {
        Ok(out) => {
            set_meta(wasm_meta_json(&out).into_bytes());
            set_result(out.dts.into_bytes());
            0
        }
        Err(err) => {
            set_meta(Vec::new());
            set_result(err.into_bytes());
            1
        }
    }
}

/// Compile Vuro v1.5 source to an executable `\0asm` `VRB2` capability envelope.
#[no_mangle]
pub extern "C" fn vuro_web_compile_vrb2(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    match compile_wasm_bundle(src) {
        Ok(out) => {
            set_meta(wasm_meta_json(&out).into_bytes());
            set_result(out.vrb2);
            0
        }
        Err(err) => {
            set_meta(Vec::new());
            set_result(err.into_bytes());
            1
        }
    }
}

/// Compile Vuro v1.5 `@shader` source to validated WebGPU `.wgsl`.
/// Returns `0` on success (result buffer = WGSL text, meta buffer = manifest JSON),
/// or non-zero on error (result buffer = UTF-8 error JSON).
#[no_mangle]
pub extern "C" fn vuro_web_compile_wgsl(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    match compile_wgsl_source(src) {
        Ok(art) => {
            set_meta(art.to_manifest_json().into_bytes());
            set_result(art.wgsl_source.into_bytes());
            0
        }
        Err(err_json) => {
            set_meta(Vec::new());
            set_result(err_json.into_bytes());
            1
        }
    }
}

/// Run the full frontend + `<15 ms` linear-interval static contract checker.
/// Always writes structured JSON (`CheckReport` with `fix_hint`s) into result buffer.
/// Returns `0` when all checks pass, `1` when contract/frontend diagnostics exist.
#[no_mangle]
pub extern "C" fn vuro_web_check_json(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    let (ok, json) = check_vuro_json(src);
    set_meta(Vec::new());
    set_result(json.into_bytes());
    if ok { 0 } else { 1 }
}

/// Run HIR lowering, Auto-SoA layout inspection, Anti-Cartesian law verification,
/// and contract summary, writing structured JSON to the result buffer.
#[no_mangle]
pub extern "C" fn vuro_web_verify_ir_json(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    let (ok, json) = verify_ir_json(src);
    set_meta(Vec::new());
    set_result(json.into_bytes());
    if ok { 0 } else { 1 }
}

/// Format Vuro v1.5 source into canonical deterministic form.
#[no_mangle]
pub extern "C" fn vuro_web_fmt(src_ptr: *const u8, src_len: usize) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    match format_source(src) {
        Ok(formatted) => {
            set_meta(Vec::new());
            set_result(formatted.into_bytes());
            0
        }
        Err(err) => {
            set_meta(Vec::new());
            set_result(err.into_bytes());
            1
        }
    }
}

/// Evaluate a zero-argument Vuro v1.5 entry function via `RefEval` inside Wasm32.
/// If `fn_len == 0`, resolves default entry (`main`, `run_sim`, or first 0-arg fn).
#[no_mangle]
pub extern "C" fn vuro_web_eval_json(
    src_ptr: *const u8,
    src_len: usize,
    fn_ptr: *const u8,
    fn_len: usize,
) -> i32 {
    let src = match read_utf8(src_ptr, src_len) {
        Ok(s) => s,
        Err(rc) => return rc,
    };
    let fn_name = match read_utf8(fn_ptr, fn_len) {
        Ok("") => None,
        Ok(s) => Some(s),
        Err(rc) => return rc,
    };
    match eval_ref_fn(src, fn_name) {
        Ok(summary) => {
            set_meta(Vec::new());
            set_result(summary.to_json().into_bytes());
            0
        }
        Err(err) => {
            set_error_json("E_EVAL", &err);
            1
        }
    }
}

/// Compile Vuro v1.6 kernel to `wasm32-simd128` (`simd=1`) or `wasm32-scalar` (`simd=0`) inside the browser.
#[cfg(feature = "webgl2-simd")]
#[no_mangle]
pub extern "C" fn vuro_web_compile_simd(
    src_ptr: *const u8, src_len: usize, if_ptr: *const u8, if_len: usize, simd: i32,
) -> i32 {
    let Ok(src) = read_utf8(src_ptr, src_len) else { return 2; };
    let iface = match read_utf8(if_ptr, if_len) { Ok("") => None, Ok(s) => Some(s), Err(rc) => return rc };
    match crate::pipeline::compile_simd_wasm(src, iface, None, simd != 0) {
        Ok((bytes, n)) => {
            let mode = if simd != 0 { "wasm32-simd128" } else { "wasm32-scalar" };
            set_meta(format!("{{\"status\":\"ok\",\"target\":\"{}\",\"wasm_bytes\":{},\"kernels\":{}}}", mode, bytes.len(), n).into_bytes());
            set_result(bytes);
            0
        }
        Err(err) => { set_error_json("E_SIMD", &err); 1 }
    }
}

/// Compile Vuro v1.6 shader stages to `#version 300 es` GLSL inside the browser.
#[cfg(feature = "webgl2-simd")]
#[no_mangle]
pub extern "C" fn vuro_web_compile_glsl300(
    src_ptr: *const u8, src_len: usize, if_ptr: *const u8, if_len: usize,
) -> i32 {
    let Ok(src) = read_utf8(src_ptr, src_len) else { return 2; };
    let Ok(iface) = read_utf8(if_ptr, if_len) else { return 2; };
    match crate::pipeline::compile_glsl300_source(src, iface) {
        Ok(stages) => {
            let joined = stages.iter().map(|(e, st, gl)| format!("// stage: {st} ({e})\n{gl}")).collect::<Vec<_>>().join("\n");
            set_meta(format!("{{\"status\":\"ok\",\"target\":\"glsl300\",\"stages\":{}}}", stages.len()).into_bytes());
            set_result(joined.into_bytes());
            0
        }
        Err(err) => { set_error_json("E_GLSL300", &err); 1 }
    }
}
