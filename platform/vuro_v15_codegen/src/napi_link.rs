// SPDX-License-Identifier: Apache-2.0
//! Tier C2: Inline Self-Contained Zero-`node-gyp` N-API v8 Header, Wrapper Emitter,
//! and Native ISO C11 / `.node` Linker (`cc -O0/-O1/-O3`, zero external Node headers).

use std::fmt::Write as _;
use linear_contract_checker::CheckReport;
use vuro_v15_unified::{HirFn, HirModule, HirType, PrimType};
use crate::c11_emit::{c_fn_name, c_type, emit_c11};
use crate::layout::CodegenStats;

/// Self-contained ~100-line Node-API v8 C11 ABI header (ZERO `node-gyp`, ZERO Python, ZERO `node-addon-api`).
pub const VURO_NAPI_MIN_H: &str = r#"/* Vuro inline Node-API v8 minimal C11 header (zero node-gyp / zero external headers) */
#ifndef VURO_NAPI_MIN_H
#define VURO_NAPI_MIN_H
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>

#define NAPI_VERSION 8
#define NAPI_MODULE_VERSION 1
#define NAPI_AUTO_LENGTH ((size_t)-1)

typedef struct napi_env__* napi_env;
typedef struct napi_value__* napi_value;
typedef struct napi_callback_info__* napi_callback_info;
typedef napi_value (*napi_callback)(napi_env env, napi_callback_info info);
typedef napi_value (*napi_addon_register_func)(napi_env env, napi_value exports);

typedef enum {
    napi_ok = 0,
    napi_invalid_arg = 1,
    napi_object_expected = 2,
    napi_string_expected = 3,
    napi_name_expected = 4,
    napi_function_expected = 5,
    napi_number_expected = 6,
    napi_boolean_expected = 7,
    napi_array_expected = 8,
    napi_generic_failure = 9,
    napi_pending_exception = 10,
    napi_bigint_expected = 17
} napi_status;

typedef enum {
    napi_int8_array = 0,
    napi_uint8_array = 1,
    napi_uint8_clamped_array = 2,
    napi_int16_array = 3,
    napi_uint16_array = 4,
    napi_int32_array = 5,
    napi_uint32_array = 6,
    napi_float32_array = 7,
    napi_float64_array = 8,
    napi_bigint64_array = 9,
    napi_biguint64_array = 10
} napi_typedarray_type;

typedef struct napi_module {
    int nm_version;
    unsigned int nm_flags;
    const char* nm_filename;
    napi_addon_register_func nm_register_func;
    const char* nm_modname;
    void* nm_priv;
    void* reserved[4];
} napi_module;

extern void napi_module_register(napi_module* mod);
extern napi_status napi_create_function(napi_env env, const char* utf8name, size_t length, napi_callback cb, void* data, napi_value* result);
extern napi_status napi_set_named_property(napi_env env, napi_value object, const char* utf8name, napi_value value);
extern napi_status napi_get_cb_info(napi_env env, napi_callback_info cbinfo, size_t* argc, napi_value* argv, napi_value* this_arg, void** data);
extern napi_status napi_get_value_int32(napi_env env, napi_value value, int32_t* result);
extern napi_status napi_get_value_uint32(napi_env env, napi_value value, uint32_t* result);
extern napi_status napi_get_value_int64(napi_env env, napi_value value, int64_t* result);
extern napi_status napi_get_value_bigint_int64(napi_env env, napi_value value, int64_t* result, bool* lossless);
extern napi_status napi_get_value_bigint_uint64(napi_env env, napi_value value, uint64_t* result, bool* lossless);
extern napi_status napi_get_value_double(napi_env env, napi_value value, double* result);
extern napi_status napi_get_value_bool(napi_env env, napi_value value, bool* result);
extern napi_status napi_create_int32(napi_env env, int32_t value, napi_value* result);
extern napi_status napi_create_uint32(napi_env env, uint32_t value, napi_value* result);
extern napi_status napi_create_int64(napi_env env, int64_t value, napi_value* result);
extern napi_status napi_create_bigint_int64(napi_env env, int64_t value, napi_value* result);
extern napi_status napi_create_bigint_uint64(napi_env env, uint64_t value, napi_value* result);
extern napi_status napi_create_double(napi_env env, double value, napi_value* result);
extern napi_status napi_get_boolean(napi_env env, bool value, napi_value* result);
extern napi_status napi_get_undefined(napi_env env, napi_value* result);
extern napi_status napi_create_object(napi_env env, napi_value* result);
extern napi_status napi_is_buffer(napi_env env, napi_value value, bool* result);
extern napi_status napi_get_buffer_info(napi_env env, napi_value value, void** data, size_t* length);
extern napi_status napi_is_typedarray(napi_env env, napi_value value, bool* result);
extern napi_status napi_get_typedarray_info(napi_env env, napi_value typedarray, napi_typedarray_type* type, size_t* length, void** data, napi_value* arraybuffer, size_t* byte_offset);
extern napi_status napi_create_buffer_copy(napi_env env, size_t length, const void* data, void** result_data, napi_value* result);
extern napi_status napi_throw_type_error(napi_env env, const char* code, const char* msg);
extern napi_status napi_throw_error(napi_env env, const char* code, const char* msg);
#endif
"#;

/// Windows `.def` import-symbol definition for zero-`node-gyp` linking against `node.exe`.
pub fn emit_windows_napi_def() -> &'static str {
    "LIBRARY node.exe\nEXPORTS\n  napi_module_register\n  napi_create_function\n  napi_set_named_property\n  napi_get_cb_info\n  napi_get_value_int32\n  napi_get_value_uint32\n  napi_get_value_int64\n  napi_get_value_bigint_int64\n  napi_get_value_bigint_uint64\n  napi_get_value_double\n  napi_get_value_bool\n  napi_create_int32\n  napi_create_uint32\n  napi_create_int64\n  napi_create_bigint_int64\n  napi_create_bigint_uint64\n  napi_create_double\n  napi_get_boolean\n  napi_get_undefined\n  napi_create_object\n  napi_is_buffer\n  napi_get_buffer_info\n  napi_is_typedarray\n  napi_get_typedarray_info\n  napi_create_buffer_copy\n  napi_throw_type_error\n  napi_throw_error\n"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum C11BuildProfile {
    DevO0,
    DevO1,
    ReleaseO3,
}

impl C11BuildProfile {
    pub const fn opt_flag(self) -> &'static str {
        match self { Self::DevO0 => "-O0", Self::DevO1 => "-O1", Self::ReleaseO3 => "-O3" }
    }
    pub const fn label(self) -> &'static str {
        match self { Self::DevO0 => "dev-O0", Self::DevO1 => "dev-O1", Self::ReleaseO3 => "release-O3" }
    }
}

#[derive(Debug, Clone)]
pub struct NapiSourceArtifact {
    pub c_source: String,
    pub exported_fns: Vec<String>,
    pub stats: CodegenStats,
}

/// Emit a complete, self-contained ISO C11 + inline N-API v8 `.c` source for all `@export(napi)` functions.
pub fn emit_napi_c11_source(
    module: &HirModule,
    report: Option<&CheckReport>,
) -> Result<NapiSourceArtifact, String> {
    let c11 = emit_c11(module, report)?;
    let napi_fns: Vec<&HirFn> = module.functions.iter()
        .filter(|f| f.attrs.export.as_deref() == Some("napi"))
        .collect();
    if napi_fns.is_empty() {
        return Err("no `@export(napi)` functions found in module".into());
    }

    let mut out = String::with_capacity(c11.source.len() + 4096);
    out.push_str(&c11.source);
    out.push_str("\n/* === Inline Zero-node-gyp N-API v8 Bindings === */\n");
    out.push_str(VURO_NAPI_MIN_H);
    out.push_str(NAPI_HELPERS);

    // Emit forward declarations & JS object serializers for all structs.
    for st in &module.structs {
        let _ = writeln!(out, "VURO_FN napi_value vuro_napi_pack_struct_{0}(napi_env env, VuroStruct_{0} v);", st.name);
    }
    for st in &module.structs {
        let _ = writeln!(out, "VURO_FN napi_value vuro_napi_pack_struct_{}(napi_env env, VuroStruct_{} v) {{", st.name, st.name);
        out.push_str("    napi_value obj = NULL; napi_create_object(env, &obj); (void)v;\n");
        for f in &st.fields {
            let _ = writeln!(out, "    {{ napi_value fv = {}; napi_set_named_property(env, obj, \"{}\", fv); }}",
                napi_pack_expr(&f.ty, &format!("v.f_{}", f.name)), f.name);
        }
        out.push_str("    return obj;\n}\n");
    }

    // Emit one N-API callback wrapper per `@export(napi)` function.
    for f in &napi_fns {
        emit_napi_wrapper(&mut out, f)?;
    }

    // Emit module initializer + constructor calling `napi_module_register`.
    out.push_str("static napi_value vuro_napi_init(napi_env env, napi_value exports) {\n");
    for f in &napi_fns {
        let _ = writeln!(out, "    {{ napi_value fn_val = NULL; napi_create_function(env, \"{0}\", NAPI_AUTO_LENGTH, vuro_napi_cb_{0}, NULL, &fn_val); napi_set_named_property(env, exports, \"{0}\", fn_val); }}", f.name);
    }
    out.push_str("    return exports;\n}\n");
    let mod_name = module.name.replace("::", "_");
    let _ = write!(out, r#"#if defined(_WIN32)
__declspec(dllexport) napi_value napi_register_module_v1(napi_env env, napi_value exports) {{
    return vuro_napi_init(env, exports);
}}
#else
static napi_module vuro_napi_mod = {{
    NAPI_MODULE_VERSION, 0, __FILE__, vuro_napi_init, "{mod_name}", NULL, {{ NULL, NULL, NULL, NULL }}
}};
static void __attribute__((constructor)) vuro_napi_register_ctor(void) {{
    napi_module_register(&vuro_napi_mod);
}}
#endif
"#);

    Ok(NapiSourceArtifact {
        c_source: out,
        exported_fns: napi_fns.iter().map(|f| f.name.clone()).collect(),
        stats: c11.stats,
    })
}

fn emit_napi_wrapper(out: &mut String, f: &HirFn) -> Result<(), String> {
    let _ = writeln!(out, "static napi_value vuro_napi_cb_{}(napi_env env, napi_callback_info info) {{", f.name);
    let params: Vec<_> = f.params.iter().filter(|p| p.ty != HirType::Prim(PrimType::Void)).collect();
    if params.is_empty() {
        out.push_str("    (void)info;\n");
    } else {
        let n = params.len();
        let _ = writeln!(out, "    size_t argc = {n}; napi_value argv[{n}];");
        let _ = writeln!(out, "    if (napi_get_cb_info(env, info, &argc, argv, NULL, NULL) != napi_ok || argc < {n}) {{");
        let _ = writeln!(out, "        napi_throw_type_error(env, \"ERR_VURO_ARGC\", \"{} expects {n} argument(s)\"); return NULL;\n    }}", f.name);
    }

    let mut cargs = Vec::with_capacity(params.len());
    for (i, p) in params.iter().enumerate() {
        let an = format!("arg_{i}");
        match &p.ty {
            HirType::Prim(PrimType::I32) => {
                let _ = writeln!(out, "    int32_t {an} = 0; if (napi_get_value_int32(env, argv[{i}], &{an}) != napi_ok) {{ napi_throw_type_error(env, NULL, \"expected i32\"); return NULL; }}");
            }
            HirType::Prim(PrimType::U32) => {
                let _ = writeln!(out, "    uint32_t {an} = 0; if (napi_get_value_uint32(env, argv[{i}], &{an}) != napi_ok) {{ napi_throw_type_error(env, NULL, \"expected u32\"); return NULL; }}");
            }
            HirType::Prim(PrimType::U8) => {
                let _ = writeln!(out, "    uint32_t {an}_u = 0; if (napi_get_value_uint32(env, argv[{i}], &{an}_u) != napi_ok) {{ napi_throw_type_error(env, NULL, \"expected u8\"); return NULL; }} uint8_t {an} = (uint8_t){an}_u;");
            }
            HirType::Prim(PrimType::I64) => {
                let _ = writeln!(out, "    int64_t {an} = 0; if (!vuro_napi_read_i64(env, argv[{i}], &{an})) {{ napi_throw_type_error(env, NULL, \"expected i64\"); return NULL; }}");
            }
            HirType::Prim(PrimType::U64) => {
                let _ = writeln!(out, "    uint64_t {an} = 0; if (!vuro_napi_read_u64(env, argv[{i}], &{an})) {{ napi_throw_type_error(env, NULL, \"expected u64\"); return NULL; }}");
            }
            HirType::Prim(PrimType::F32) => {
                let _ = writeln!(out, "    double {an}_d = 0.0; if (napi_get_value_double(env, argv[{i}], &{an}_d) != napi_ok) {{ napi_throw_type_error(env, NULL, \"expected f32\"); return NULL; }} float {an} = (float){an}_d;");
            }
            HirType::Prim(PrimType::F64) => {
                let _ = writeln!(out, "    double {an} = 0.0; if (napi_get_value_double(env, argv[{i}], &{an}) != napi_ok) {{ napi_throw_type_error(env, NULL, \"expected f64\"); return NULL; }}");
            }
            HirType::Prim(PrimType::Bool) => {
                let _ = writeln!(out, "    bool {an} = false; if (napi_get_value_bool(env, argv[{i}], &{an}) != napi_ok) {{ napi_throw_type_error(env, NULL, \"expected bool\"); return NULL; }}");
            }
            HirType::Buffer => {
                let _ = writeln!(out, "    VuroBuffer_u8 {an}; if (!vuro_napi_read_buffer(env, argv[{i}], &{an})) {{ napi_throw_type_error(env, NULL, \"expected Buffer or Uint8Array\"); return NULL; }}");
            }
            HirType::Slice(el) | HirType::SharedSlice(el) => {
                let ta = typedarray_tag(el)?;
                let _ = writeln!(out, "    void *{an}_ptr = NULL; size_t {an}_len = 0; napi_typedarray_type {an}_ty = napi_uint8_array;");
                let _ = writeln!(out, "    if (napi_get_typedarray_info(env, argv[{i}], &{an}_ty, &{an}_len, &{an}_ptr, NULL, NULL) != napi_ok || {an}_ty != {ta}) {{ napi_throw_type_error(env, NULL, \"expected matching TypedArray\"); return NULL; }}");
                let _ = writeln!(out, "    {} {an}; {an}.data = ({}*){an}_ptr; {an}.len = (uint32_t){an}_len;", c_type(&p.ty), c_type(el));
            }
            other => return Err(format!("napi: unsupported param type `{}` on `{}`", other.display_name(), f.name)),
        }
        cargs.push(if p.is_inout { format!("&{an}") } else { an });
    }

    let call = format!("{}({})", c_fn_name(&f.name), cargs.join(", "));
    if f.ret == HirType::Prim(PrimType::Void) {
        let _ = writeln!(out, "    {call}; napi_value undef = NULL; napi_get_undefined(env, &undef); return undef;");
    } else {
        let _ = writeln!(out, "    {} res = {call};", c_type(&f.ret));
        let _ = writeln!(out, "    return {};", napi_pack_expr(&f.ret, "res"));
    }
    out.push_str("}\n");
    Ok(())
}

fn typedarray_tag(el: &HirType) -> Result<&'static str, String> {
    match el {
        HirType::Prim(PrimType::I32) => Ok("napi_int32_array"),
        HirType::Prim(PrimType::U32) => Ok("napi_uint32_array"),
        HirType::Prim(PrimType::U8) => Ok("napi_uint8_array"),
        HirType::Prim(PrimType::F32) => Ok("napi_float32_array"),
        HirType::Prim(PrimType::F64) => Ok("napi_float64_array"),
        HirType::Prim(PrimType::I64) => Ok("napi_bigint64_array"),
        HirType::Prim(PrimType::U64) => Ok("napi_biguint64_array"),
        other => Err(format!("napi: unsupported TypedArray element `{}`", other.display_name())),
    }
}

fn napi_pack_expr(ty: &HirType, expr: &str) -> String {
    match ty {
        HirType::Prim(PrimType::I32) => format!("vuro_napi_make_i32(env, {expr})"),
        HirType::Prim(PrimType::U32) => format!("vuro_napi_make_u32(env, {expr})"),
        HirType::Prim(PrimType::U8) => format!("vuro_napi_make_u32(env, (uint32_t)({expr}))"),
        HirType::Prim(PrimType::I64) => format!("vuro_napi_make_i64(env, {expr})"),
        HirType::Prim(PrimType::U64) => format!("vuro_napi_make_u64(env, {expr})"),
        HirType::Prim(PrimType::F32) => format!("vuro_napi_make_f64(env, (double)({expr}))"),
        HirType::Prim(PrimType::F64) => format!("vuro_napi_make_f64(env, {expr})"),
        HirType::Prim(PrimType::Bool) => format!("vuro_napi_make_bool(env, {expr})"),
        HirType::Buffer => format!("vuro_napi_make_buf(env, {expr})"),
        HirType::Struct(n) => format!("vuro_napi_pack_struct_{n}(env, {expr})"),
        HirType::Enum(_) => format!("vuro_napi_make_u32(env, ({expr}).tag)"),
        _ => "NULL".into(),
    }
}

const NAPI_HELPERS: &str = r#"
VURO_FN napi_value vuro_napi_make_i32(napi_env env, int32_t v) { napi_value r = NULL; napi_create_int32(env, v, &r); return r; }
VURO_FN napi_value vuro_napi_make_u32(napi_env env, uint32_t v) { napi_value r = NULL; napi_create_uint32(env, v, &r); return r; }
VURO_FN napi_value vuro_napi_make_i64(napi_env env, int64_t v) { napi_value r = NULL; napi_create_bigint_int64(env, v, &r); return r; }
VURO_FN napi_value vuro_napi_make_u64(napi_env env, uint64_t v) { napi_value r = NULL; napi_create_bigint_uint64(env, v, &r); return r; }
VURO_FN napi_value vuro_napi_make_f64(napi_env env, double v) { napi_value r = NULL; napi_create_double(env, v, &r); return r; }
VURO_FN napi_value vuro_napi_make_bool(napi_env env, bool v) { napi_value r = NULL; napi_get_boolean(env, v, &r); return r; }
VURO_FN napi_value vuro_napi_make_buf(napi_env env, VuroBuffer_u8 b) {
    napi_value r = NULL; void *copy = NULL;
    napi_create_buffer_copy(env, (size_t)b.len, b.data, &copy, &r);
    return r;
}
VURO_FN bool vuro_napi_read_i64(napi_env env, napi_value v, int64_t *out) {
    bool lossless = false;
    if (napi_get_value_bigint_int64(env, v, out, &lossless) == napi_ok) return true;
    return napi_get_value_int64(env, v, out) == napi_ok;
}
VURO_FN bool vuro_napi_read_u64(napi_env env, napi_value v, uint64_t *out) {
    bool lossless = false;
    if (napi_get_value_bigint_uint64(env, v, out, &lossless) == napi_ok) return true;
    int64_t tmp = 0;
    if (napi_get_value_int64(env, v, &tmp) == napi_ok && tmp >= 0) { *out = (uint64_t)tmp; return true; }
    return false;
}
VURO_FN bool vuro_napi_read_buffer(napi_env env, napi_value v, VuroBuffer_u8 *out) {
    bool is_buf = false;
    if (napi_is_buffer(env, v, &is_buf) == napi_ok && is_buf) {
        void *data = NULL; size_t len = 0;
        if (napi_get_buffer_info(env, v, &data, &len) != napi_ok) return false;
        out->data = (uint8_t*)data; out->len = (uint32_t)len; out->cap = (uint32_t)len;
        return true;
    }
    bool is_ta = false;
    if (napi_is_typedarray(env, v, &is_ta) == napi_ok && is_ta) {
        napi_typedarray_type ty = napi_uint8_array; size_t len = 0; void *data = NULL;
        if (napi_get_typedarray_info(env, v, &ty, &len, &data, NULL, NULL) != napi_ok) return false;
        if (ty != napi_uint8_array && ty != napi_uint8_clamped_array) return false;
        out->data = (uint8_t*)data; out->len = (uint32_t)len; out->cap = (uint32_t)len;
        return true;
    }
    return false;
}
"#;

// ---------------------------------------------------------------------------
// Native `cc` Invocation & Zero-`node-gyp` Linker (guarded out on wasm32)
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct NativeBuildReceipt {
    pub compiler: String,
    pub profile: C11BuildProfile,
    pub flags: Vec<String>,
    pub elapsed_ms: f64,
    pub artifact_bytes: u64,
    pub output_path: String,
    pub zero_node_gyp: bool,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn compile_c11_executable(
    c_source: &str,
    out_bin: &std::path::Path,
    profile: C11BuildProfile,
) -> Result<NativeBuildReceipt, String> {
    let t0 = std::time::Instant::now();
    let c_path = out_bin.with_extension("c");
    std::fs::write(&c_path, c_source).map_err(|e| format!("write c11 source: {e}"))?;
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let flags = vec![
        "-std=c11".into(), "-Wall".into(), "-Wextra".into(), "-Werror".into(),
        profile.opt_flag().into(),
    ];
    let mut cmd = std::process::Command::new(&cc);
    cmd.args(&flags).arg(&c_path).arg("-o").arg(out_bin).arg("-lm");
    let res = cmd.output().map_err(|e| format!("invoke `{cc}`: {e}"))?;
    if !res.status.success() {
        return Err(format!("C11 compile failed ({}):\n{}", res.status, String::from_utf8_lossy(&res.stderr)));
    }
    let bytes = std::fs::metadata(out_bin).map(|m| m.len()).unwrap_or(0);
    Ok(NativeBuildReceipt {
        compiler: cc, profile, flags, elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        artifact_bytes: bytes, output_path: out_bin.display().to_string(), zero_node_gyp: true,
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy)]
pub struct NapiLinkOptions { pub profile: C11BuildProfile, pub universal2: bool, pub dead_strip: bool, pub use_cache: bool }

#[cfg(not(target_arch = "wasm32"))]
impl NapiLinkOptions { pub const fn new(profile: C11BuildProfile) -> Self { Self { profile, universal2: false, dead_strip: true, use_cache: true } } }

#[cfg(not(target_arch = "wasm32"))]
fn fnv1a_hex(parts: &[&[u8]]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for p in parts { for &b in *p { h = (h ^ b as u64).wrapping_mul(0x100000001b3); } h = (h ^ 0xff).wrapping_mul(0x100000001b3); }
    format!("{h:016x}")
}

#[cfg(not(target_arch = "wasm32"))]
pub fn compile_napi_addon(module: &HirModule, report: Option<&CheckReport>, out_node: &std::path::Path, profile: C11BuildProfile) -> Result<(NativeBuildReceipt, NapiSourceArtifact), String> {
    compile_napi_addon_with_options(module, report, out_node, NapiLinkOptions::new(profile))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn compile_napi_addon_with_options(
    module: &HirModule, report: Option<&CheckReport>, out_node: &std::path::Path, opts: NapiLinkOptions,
) -> Result<(NativeBuildReceipt, NapiSourceArtifact), String> {
    let t0 = std::time::Instant::now();
    let art = emit_napi_c11_source(module, report)?;
    let c_path = out_node.with_extension("napi.c");
    std::fs::write(&c_path, &art.c_source).map_err(|e| format!("write napi c11: {e}"))?;
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let mut flags = vec!["-std=c11".into(), "-Wall".into(), "-Wextra".into(), "-Werror".into(), "-shared".into(), "-fPIC".into(), opts.profile.opt_flag().into()];
    if cfg!(target_os = "macos") {
        flags.extend(["-undefined".into(), "dynamic_lookup".into()]);
        if opts.dead_strip { flags.push("-Wl,-dead_strip".into()); }
    } else {
        flags.push("-Wl,--allow-shlib-undefined".into());
        if opts.dead_strip { flags.extend(["-ffunction-sections".into(), "-fdata-sections".into(), "-Wl,--gc-sections".into()]); }
    }
    let cache_path = out_node.with_extension("node.hash");
    let digest = fnv1a_hex(&[art.c_source.as_bytes(), format!("{}:{}:{}", cc, opts.universal2, flags.join(" ")).as_bytes()]);
    let cached = opts.use_cache && out_node.is_file() && std::fs::read_to_string(&cache_path).map(|s| s.trim() == digest).unwrap_or(false);
    if !cached {
        if cfg!(target_os = "macos") && opts.universal2 {
            let (arm_out, x64_out) = (out_node.with_extension("arm64.node"), out_node.with_extension("x86_64.node"));
            for (arch, dst) in [("arm64", &arm_out), ("x86_64", &x64_out)] {
                let res = std::process::Command::new(&cc).arg("-arch").arg(arch).args(&flags).arg(&c_path).arg("-o").arg(dst).arg("-lm").output().map_err(|e| format!("invoke `{cc}` ({arch}): {e}"))?;
                if !res.status.success() { return Err(format!("N-API universal2 ({arch}) failed:\n{}", String::from_utf8_lossy(&res.stderr))); }
            }
            let lipo = std::process::Command::new("lipo").args(["-create", "-output"]).arg(out_node).arg(&arm_out).arg(&x64_out).output().map_err(|e| format!("lipo: {e}"))?;
            let _ = std::fs::remove_file(&arm_out); let _ = std::fs::remove_file(&x64_out);
            if !lipo.status.success() { return Err(format!("lipo failed:\n{}", String::from_utf8_lossy(&lipo.stderr))); }
        } else {
            let res = std::process::Command::new(&cc).args(&flags).arg(&c_path).arg("-o").arg(out_node).arg("-lm").output().map_err(|e| format!("invoke `{cc}`: {e}"))?;
            if !res.status.success() { return Err(format!("N-API link failed ({}):\n{}", res.status, String::from_utf8_lossy(&res.stderr))); }
        }
        if opts.use_cache { let _ = std::fs::write(&cache_path, &digest); }
    }
    let bytes = std::fs::metadata(out_node).map(|m| m.len()).unwrap_or(0);
    Ok((NativeBuildReceipt { compiler: cc, profile: opts.profile, flags, elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0, artifact_bytes: bytes, output_path: out_node.display().to_string(), zero_node_gyp: true }, art))
}
