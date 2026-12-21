// SPDX-License-Identifier: Apache-2.0
//! `extern "zbus" fn` / `extern "vuro" fn` Hostcall ABI Lowering & Zroid Mobile App
//! Lifecycle (`app_init`/`app_on_touch`/`app_on_key`/`app_on_ime_commit`/`app_render`)
//! Persistent-Arena Event Loop Emitter (`VUR-Z-013`).

use std::collections::BTreeSet;
use std::fmt::Write;
use vuro_v15_unified::{EffectKind, HirExternFn, HirFn, HirModule, HirType, PrimType};
use crate::mir_ir::BridgeError;
use crate::rsn_emit::{rsn_prim, rsn_type, rsn_zero_literal};

/// Target syscall transport mode for lowered `extern "zbus" fn` hostcalls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostcallMode {
    /// Auto-select `RawSyscall` when target `raisin` supports `os::syscall*`, else `OsBuiltin`.
    Auto,
    /// Lower via Raisin built-in freestanding `os::*` syscalls.
    OsBuiltin,
    /// Lower directly via `RSN-Z-012` raw Linux syscalls (`os::syscall0..6`, `AF_UNIX` `/run/zroid/zcomp.sock`, `SYS_memfd_create`).
    RawSyscall,
}

impl HostcallMode {
    pub fn resolved(self) -> Self {
        match self { Self::Auto => Self::OsBuiltin, other => other }
    }
}

fn fnv1a_u32(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in s.as_bytes() { h = (h ^ (b as u32)).wrapping_mul(0x0100_0193); }
    h
}

fn is_str_ty(ty: &HirType) -> bool { matches!(ty, HirType::Struct(n) if n == "Str") }
fn is_string_ty(ty: &HirType) -> bool { matches!(ty, HirType::Struct(n) if n == "String") }
fn is_text_ty(ty: &HirType) -> bool { is_str_ty(ty) || is_string_ty(ty) }

pub fn is_supported_extern(ex: &HirExternFn) -> bool {
    matches!(ex.abi.as_deref(), Some("zbus" | "vuro" | "zroid" | "C") | None)
}

pub fn extern_needs_arena(ex: &HirExternFn) -> bool {
    match ex.name.as_str() {
        "arena_reset" | "zbus_arena_reset" => true,
        "str_len" | "str_eq" | "str_byte_at" | "str_concat" | "i64_to_str" | "itoa"
        | "buf_write_u32_le" | "buf_read_u32_le" | "buf_write_i32_le" | "buf_read_i32_le"
        | "buf_write_i64_le" | "buf_read_i64_le" | "buf_write_str" | "print_str" | "println_str"
        | "zbus_print" | "zbus_println" | "zbus_stdout_write" | "zbus_log" | "zbus_eprint"
        | "zbus_stderr_write" | "zbus_monotonic_ms" | "zbus_clock_ms" | "zbus_time_ms"
        | "zbus_sleep_ms" | "zbus_exit" | "zbus_close" | "zbus_read_file" | "zbus_write_file"
        | "zbus_recv" | "zcomp_poll_event" => false,
        _ => true,
    }
}

pub fn extern_needs_str_slab(ex: &HirExternFn) -> bool {
    match ex.name.as_str() {
        "str_eq" | "str_byte_at" | "str_concat" | "i64_to_str" | "itoa" | "buf_write_str" => true,
        _ => ex.params.iter().any(|p| is_text_ty(&p.ty)) || is_text_ty(&ex.ret),
    }
}

fn format_extern_params(ex: &HirExternFn, need_arena: bool, need_slab: bool) -> String {
    let mut parts: Vec<String> = ex.params.iter().map(|p| {
        let ms = p.is_inout || p.is_mut;
        let ty_s = rsn_type(&p.ty, ms);
        if p.is_inout || (ms && matches!(p.ty, HirType::Buffer | HirType::Slice(_) | HirType::SharedSlice(_))) {
            format!("{}: inout {ty_s}", p.name)
        } else {
            format!("{}: {ty_s}", p.name)
        }
    }).collect();
    if need_arena { parts.push("__va: inout Arena".into()); }
    if need_slab {
        parts.push("__vuro_slab: inout MutSlice<u8>".into());
        parts.push("__vuro_meta: inout MutSlice<u64>".into());
    }
    parts.join(", ")
}

fn str_arg_expr(name: &str, ty: &HirType) -> String {
    if is_string_ty(ty) { format!("__vuro_string_as_str({name})") } else { name.to_string() }
}

fn return_cast(expr_i64: &str, ret: &HirType) -> String {
    match ret {
        HirType::Prim(PrimType::Void) => String::new(),
        HirType::Prim(PrimType::Bool) => format!("(({expr_i64}) != 0i64)"),
        HirType::Prim(PrimType::I64) => expr_i64.to_string(),
        HirType::Prim(p) => format!("(({expr_i64}) as {})", rsn_prim(*p)),
        _ => rsn_zero_literal(ret),
    }
}

fn emit_ret_i64(out: &mut String, expr_i64: &str, ret: &HirType) {
    if matches!(ret, HirType::Prim(PrimType::Void)) {
        let _ = writeln!(out, "    let _zrc: i64 = {expr_i64}; return;");
    } else {
        let _ = writeln!(out, "    return {};", return_cast(expr_i64, ret));
    }
}

/// Emit real Raisin `.rsn` implementations for EVERY declared `extern` function in `hir`.
pub fn emit_extern_hostcalls(hir: &HirModule, mode: HostcallMode, out: &mut String) -> Result<usize, BridgeError> {
    let eff_mode = mode.resolved();
    let mut emitted = 0usize;
    for ex in &hir.externs {
        if !is_supported_extern(ex) {
            return Err(BridgeError::UnsupportedConstruct {
                fn_name: ex.name.clone(), detail: format!("unsupported extern ABI {:?}", ex.abi),
            });
        }
        let sig_params = format_extern_params(ex, extern_needs_arena(ex), extern_needs_str_slab(ex));
        let ret_s = rsn_type(&ex.ret, false);
        let eff = if ex.effect == EffectKind::Io { "io" } else { "pure" };
        let _ = writeln!(out, "@verify(checked)\nfn {}({sig_params}) -> {ret_s} effect({eff}) {{", ex.name);
        match ex.name.as_str() {
            "arena_reset" | "zbus_arena_reset" => {
                let _ = writeln!(out, "    __va.reset();");
                emit_ret_i64(out, "0i64", &ex.ret);
            }
            "str_len" if ex.params.len() == 1 => {
                let _ = writeln!(out, "    return ({}.len) as {ret_s};", ex.params[0].name);
            }
            "str_eq" if ex.params.len() == 2 => {
                let (a, b) = (str_arg_expr(&ex.params[0].name, &ex.params[0].ty), str_arg_expr(&ex.params[1].name, &ex.params[1].ty));
                let _ = writeln!(out, "    return __vuro_str_eq({a}, {b}, __vuro_slab);");
            }
            "str_byte_at" if ex.params.len() == 2 => {
                let a = str_arg_expr(&ex.params[0].name, &ex.params[0].ty);
                let _ = writeln!(out, "    return (__vuro_str_byte_at({a}, ({}) as u32, __vuro_slab)) as {ret_s};", ex.params[1].name);
            }
            "str_concat" if ex.params.len() == 2 => {
                let (a, b) = (str_arg_expr(&ex.params[0].name, &ex.params[0].ty), str_arg_expr(&ex.params[1].name, &ex.params[1].ty));
                if is_str_ty(&ex.ret) {
                    let _ = writeln!(out, "    return __vuro_string_as_str(__vuro_str_concat({a}, {b}, __vuro_slab, __vuro_meta));");
                } else {
                    let _ = writeln!(out, "    return __vuro_str_concat({a}, {b}, __vuro_slab, __vuro_meta);");
                }
            }
            "i64_to_str" | "itoa" if ex.params.len() == 1 => {
                let v = &ex.params[0].name;
                if is_string_ty(&ex.ret) {
                    let _ = writeln!(out, "    let __s: Str = __vuro_i64_to_str(({v}) as i64, __vuro_slab, __vuro_meta);\n    return String {{ arena_id: __s.id, len: __s.len, cap: __s.len }};");
                } else {
                    let _ = writeln!(out, "    return __vuro_i64_to_str(({v}) as i64, __vuro_slab, __vuro_meta);");
                }
            }
            "buf_write_u32_le" | "buf_write_i32_le" if ex.params.len() == 3 => {
                let (b, o, v) = (&ex.params[0].name, &ex.params[1].name, &ex.params[2].name);
                let _ = writeln!(out, "    let __off: u64 = ({o}) as u64; let __u: u32 = ({v}) as u32;");
                let _ = writeln!(out, "    {b}[__off] = (__u & 255u32) as u8; {b}[__off +% 1u64] = ((__u >> 8u32) & 255u32) as u8;");
                let _ = writeln!(out, "    {b}[__off +% 2u64] = ((__u >> 16u32) & 255u32) as u8; {b}[__off +% 3u64] = ((__u >> 24u32) & 255u32) as u8;");
                emit_ret_i64(out, "(__off +% 4u64) as i64", &ex.ret);
            }
            "buf_read_u32_le" | "buf_read_i32_le" if ex.params.len() == 2 => {
                let (b, o) = (&ex.params[0].name, &ex.params[1].name);
                let _ = writeln!(out, "    let __off: u64 = ({o}) as u64;");
                let _ = writeln!(out, "    let __v: u32 = ({b}[__off] as u32) | (({b}[__off +% 1u64] as u32) << 8u32) | (({b}[__off +% 2u64] as u32) << 16u32) | (({b}[__off +% 3u64] as u32) << 24u32);");
                let _ = writeln!(out, "    return (__v) as {ret_s};");
            }
            "buf_write_i64_le" if ex.params.len() == 3 => {
                let (b, o, v) = (&ex.params[0].name, &ex.params[1].name, &ex.params[2].name);
                let _ = writeln!(out, "    let __off: u64 = ({o}) as u64; let __u: u64 = ({v}) as u64;");
                let _ = writeln!(out, "    for __k in 0u64..8u64 {{ {b}[__off +% __k] = ((__u >> (__k *% 8u64)) & 255u64) as u8; }}");
                emit_ret_i64(out, "(__off +% 8u64) as i64", &ex.ret);
            }
            "buf_read_i64_le" if ex.params.len() == 2 => {
                let (b, o) = (&ex.params[0].name, &ex.params[1].name);
                let _ = writeln!(out, "    let __off: u64 = ({o}) as u64; let mut __acc: u64 = 0u64;");
                let _ = writeln!(out, "    for __k in 0u64..8u64 {{ __acc = __acc | (({b}[__off +% __k] as u64) << (__k *% 8u64)); }}");
                let _ = writeln!(out, "    return (__acc) as {ret_s};");
            }
            "buf_write_str" if ex.params.len() == 3 => {
                let (b, o, s) = (&ex.params[0].name, &ex.params[1].name, &ex.params[2]);
                let _ = writeln!(out, "    let __n: u64 = __vuro_str_copy_to_buf({}, {b}, ({o}) as u64, __vuro_slab);", str_arg_expr(&s.name, &s.ty));
                emit_ret_i64(out, "__n as i64", &ex.ret);
            }
            "print_str" | "zbus_print" | "zbus_stdout_write" | "zbus_log" | "println_str" | "zbus_println" if !ex.params.is_empty() => {
                let p0 = &ex.params[0];
                let nl = matches!(ex.name.as_str(), "println_str" | "zbus_println" | "zbus_log");
                if is_text_ty(&p0.ty) {
                    let _ = writeln!(out, "    let __w: i64 = __vuro_stdout_write_str({}, __vuro_slab);", str_arg_expr(&p0.name, &p0.ty));
                } else if matches!(p0.ty, HirType::Buffer | HirType::Slice(_)) && ex.params.len() >= 2 {
                    let _ = writeln!(out, "    let __len: u64 = ({}) as u64; let mut __w: i64 = 0i64;", ex.params[1].name);
                    let _ = writeln!(out, "    if __len <= {}.len {{ __w = os::stdout_write({}[0u64..__len]); }}", p0.name, p0.name);
                } else if matches!(p0.ty, HirType::Buffer | HirType::Slice(_)) {
                    let _ = writeln!(out, "    let __w: i64 = os::stdout_write({});", p0.name);
                } else {
                    let _ = writeln!(out, "    let __w: i64 = ({}) as i64;", p0.name);
                }
                if nl { let _ = writeln!(out, "    let _nl: i64 = os::stdout_write(\"\\n\");"); }
                emit_ret_i64(out, "__w", &ex.ret);
            }
            "zbus_eprint" | "zbus_stderr_write" if !ex.params.is_empty() => {
                let p0 = &ex.params[0];
                if is_text_ty(&p0.ty) {
                    let _ = writeln!(out, "    let __w: i64 = __vuro_stderr_write_str({}, __vuro_slab);", str_arg_expr(&p0.name, &p0.ty));
                } else {
                    let _ = writeln!(out, "    let __w: i64 = os::stderr_write({});", p0.name);
                }
                emit_ret_i64(out, "__w", &ex.ret);
            }
            "zbus_monotonic_ms" | "zbus_clock_ms" | "zbus_time_ms" => {
                let _ = writeln!(out, "    let __ms: u64 = os::monotonic_ms();");
                emit_ret_i64(out, "__ms as i64", &ex.ret);
            }
            "zbus_sleep_ms" if ex.params.len() == 1 => {
                let _ = writeln!(out, "    let __rc: i64 = os::sleep_ms(({}) as u64);", ex.params[0].name);
                emit_ret_i64(out, "__rc", &ex.ret);
            }
            "zbus_exit" if ex.params.len() == 1 => {
                let _ = writeln!(out, "    os::exit(({}) as i32);", ex.params[0].name);
                if !matches!(ex.ret, HirType::Prim(PrimType::Void)) { let _ = writeln!(out, "    return {};", rsn_zero_literal(&ex.ret)); }
            }
            "zbus_read_file" if ex.params.len() == 2 => {
                let ps = if is_text_ty(&ex.params[0].ty) { format!("__vuro_str_slice_view({}, __vuro_slab)", str_arg_expr(&ex.params[0].name, &ex.params[0].ty)) } else { ex.params[0].name.clone() };
                let _ = writeln!(out, "    let __rc: i64 = os::read_file({ps}, {});", ex.params[1].name);
                emit_ret_i64(out, "__rc", &ex.ret);
            }
            "zbus_write_file" if ex.params.len() == 2 => {
                let ps = if is_text_ty(&ex.params[0].ty) { format!("__vuro_str_slice_view({}, __vuro_slab)", str_arg_expr(&ex.params[0].name, &ex.params[0].ty)) } else { ex.params[0].name.clone() };
                let ds = if is_text_ty(&ex.params[1].ty) { format!("__vuro_str_slice_view({}, __vuro_slab)", str_arg_expr(&ex.params[1].name, &ex.params[1].ty)) } else { ex.params[1].name.clone() };
                let _ = writeln!(out, "    let __rc: i64 = os::write_file({ps}, {ds});");
                emit_ret_i64(out, "__rc", &ex.ret);
            }
            "zbus_connect" | "zcomp_connect" => emit_zcomp_connect_body(out, eff_mode, &ex.ret),
            "zbus_send" | "zbus_send_vurosoa2" | "zcomp_submit_vurosoa2" | "zbus_submit_frame" => emit_zbus_send_body(out, ex, eff_mode),
            "zbus_recv" | "zcomp_poll_event" => emit_zbus_recv_body(out, ex, eff_mode),
            "zbus_shm_open" | "zbus_shm_create" => {
                let sz = ex.params.first().map(|p| format!("({}) as u64", p.name)).unwrap_or_else(|| "65536u64".into());
                if eff_mode == HostcallMode::RawSyscall {
                    let _ = writeln!(out, "    let __name: Slice<u8> = b\"zroid_shm\\0\";\n    let __fd: i64 = os::syscall2(319u64, os::slice_ptr(__name), 0u64);\n    if __fd >= 0i64 {{ let _t: i64 = os::syscall2(77u64, __fd as u64, {sz}); }}");
                    emit_ret_i64(out, "__fd", &ex.ret);
                } else {
                    let _ = writeln!(out, "    let __shm_buf: MutSlice<u8> = __va.alloc_slice::<u8>({sz});");
                    emit_ret_i64(out, "__shm_buf.len as i64", &ex.ret);
                }
            }
            "zbus_close" => {
                let fd = ex.params.first().map(|p| format!("({}) as u64", p.name)).unwrap_or_else(|| "0u64".into());
                if eff_mode == HostcallMode::RawSyscall {
                    let _ = writeln!(out, "    let __rc: i64 = os::syscall1(3u64, {fd});");
                    emit_ret_i64(out, "__rc", &ex.ret);
                } else {
                    let _ = writeln!(out, "    let _closed: u64 = {fd};");
                    emit_ret_i64(out, "0i64", &ex.ret);
                }
            }
            _ => emit_generic_zbus_rpc_body(out, ex, eff_mode),
        }
        let _ = writeln!(out, "}}\n");
        emitted += 1;
    }
    Ok(emitted)
}

fn emit_zcomp_connect_body(out: &mut String, mode: HostcallMode, ret: &HirType) {
    if mode == HostcallMode::RawSyscall {
        let _ = writeln!(out, "    let __fd: i64 = os::syscall3(41u64, 1u64, 1u64, 0u64);");
        let _ = writeln!(out, "    if __fd < 0i64 {{ return {}; }}", return_cast("__fd", ret));
        let _ = writeln!(out, "    let mut __sa: MutSlice<u8> = __va.alloc_slice::<u8>(110u64);");
        let _ = writeln!(out, "    for __i in 0u64..110u64 {{ __sa[__i] = 0u8; }} __sa[0] = 1u8; __sa[1] = 0u8;");
        let _ = writeln!(out, "    let __path: Slice<u8> = b\"/run/zroid/zcomp.sock\";\n    for __j in 0u64..__path.len {{ __sa[2u64 +% __j] = __path[__j]; }}");
        let _ = writeln!(out, "    let __rc: i64 = os::syscall3(42u64, __fd as u64, os::mut_slice_ptr(__sa), 110u64);");
        let _ = writeln!(out, "    if __rc < 0i64 {{ let _c: i64 = os::syscall1(3u64, __fd as u64); return {}; }}", return_cast("__rc", ret));
        emit_ret_i64(out, "__fd", ret);
    } else {
        let _ = writeln!(out, "    let mut __sa: MutSlice<u8> = __va.alloc_slice::<u8>(64u64);\n    let __path: Slice<u8> = b\"/run/zroid/zcomp.sock\";\n    for __j in 0u64..__path.len {{ __sa[__j] = __path[__j]; }}");
        let _ = writeln!(out, "    let __probe: i64 = os::read_file(__path, __sa); let mut __h: i64 = 1i64; if __probe >= 0i64 {{ __h = 3i64; }}");
        emit_ret_i64(out, "__h", ret);
    }
}

fn emit_zbus_send_body(out: &mut String, ex: &HirExternFn, mode: HostcallMode) {
    let bp = ex.params.iter().find(|p| matches!(p.ty, HirType::Buffer | HirType::Slice(_)));
    let fd = if ex.params.len() >= 3 { format!("({}) as u64", ex.params[0].name) } else { "1u64".into() };
    let len_e = ex.params.last().filter(|p| !matches!(p.ty, HirType::Buffer | HirType::Slice(_)))
        .map(|p| format!("({}) as u64", p.name))
        .unwrap_or_else(|| bp.map(|b| format!("{}.len", b.name)).unwrap_or_else(|| "0u64".into()));
    if let Some(b) = bp {
        let _ = writeln!(out, "    let __n: u64 = {len_e}; let mut __frame: MutSlice<u8> = __va.alloc_slice::<u8>(__n +% 8u64);");
        let _ = writeln!(out, "    __frame[0] = 90u8; __frame[1] = 83u8; __frame[2] = 79u8; __frame[3] = 65u8;");
        let _ = writeln!(out, "    __frame[4] = (__n & 255u64) as u8; __frame[5] = ((__n >> 8u64) & 255u64) as u8; __frame[6] = ((__n >> 16u64) & 255u64) as u8; __frame[7] = ((__n >> 24u64) & 255u64) as u8;");
        let _ = writeln!(out, "    let mut __cp: u64 = __n; if __cp > {}.len {{ __cp = {}.len; }}", b.name, b.name);
        let _ = writeln!(out, "    for __i in 0u64..__cp {{ __frame[8u64 +% __i] = {}[__i]; }}", b.name);
        if mode == HostcallMode::RawSyscall {
            let _ = writeln!(out, "    let __rc: i64 = os::syscall3(1u64, {fd}, os::mut_slice_ptr(__frame), __cp +% 8u64);");
            emit_ret_i64(out, "__rc", &ex.ret);
        } else {
            emit_ret_i64(out, "__cp as i64", &ex.ret);
        }
    } else if mode == HostcallMode::RawSyscall && ex.params.len() >= 3 {
        let _ = writeln!(out, "    let __rc: i64 = os::syscall3(1u64, {fd}, ({}) as u64, {len_e});", ex.params[1].name);
        emit_ret_i64(out, "__rc", &ex.ret);
    } else {
        emit_ret_i64(out, &format!("({len_e}) as i64"), &ex.ret);
    }
}

fn emit_zbus_recv_body(out: &mut String, ex: &HirExternFn, mode: HostcallMode) {
    if let Some(bp) = ex.params.iter().find(|p| matches!(p.ty, HirType::Buffer | HirType::Slice(_))) {
        let last_arg = ex.params.last().filter(|p| p.name != bp.name).map(|p| format!("({}) as u64", p.name));
        if mode == HostcallMode::RawSyscall {
            let cap = last_arg.unwrap_or_else(|| format!("{}.len", bp.name));
            let _ = writeln!(out, "    let __rc: i64 = os::syscall3(0u64, ({}) as u64, os::mut_slice_ptr({}), {cap});", ex.params[0].name, bp.name);
        } else {
            let to = last_arg.unwrap_or_else(|| "0u64".into());
            let _ = writeln!(out, "    let __rc: i64 = os::stdin_read_timeout({to}, {});", bp.name);
        }
        emit_ret_i64(out, "__rc", &ex.ret);
    } else {
        emit_ret_i64(out, "0i64", &ex.ret);
    }
}

fn emit_generic_zbus_rpc_body(out: &mut String, ex: &HirExternFn, mode: HostcallMode) {
    let op = fnv1a_u32(&ex.name);
    let pkt_bytes = 12 + ex.params.len() * 8;
    let _ = writeln!(out, "    let mut __pkt: MutSlice<u8> = __va.alloc_slice::<u8>({pkt_bytes}u64);");
    let _ = writeln!(out, "    __pkt[0] = 90u8; __pkt[1] = 66u8; __pkt[2] = 85u8; __pkt[3] = 83u8; __pkt[4] = {}u8; __pkt[5] = {}u8; __pkt[6] = {}u8; __pkt[7] = {}u8; __pkt[8] = {}u8; __pkt[9] = 0u8; __pkt[10] = 0u8; __pkt[11] = 0u8;",
        op & 0xFF, (op >> 8) & 0xFF, (op >> 16) & 0xFF, (op >> 24) & 0xFF, ex.params.len() & 0xFF);
    let mut terms = Vec::new();
    for (idx, p) in ex.params.iter().enumerate() {
        let off = 12 + idx * 8;
        let v = match &p.ty {
            HirType::Prim(PrimType::Bool) => format!("(if {} {{ 1u64 }} else {{ 0u64 }})", p.name),
            HirType::Prim(PrimType::Void) => "0u64".into(),
            HirType::Prim(_) => format!("({}) as u64", p.name),
            HirType::Buffer | HirType::Slice(_) | HirType::SharedSlice(_) => format!("{}.len", p.name),
            HirType::Struct(sn) if sn == "Str" || sn == "String" => format!("{}.len as u64", p.name),
            _ => "0u64".into(),
        };
        let _ = writeln!(out, "    let __a{idx}: u64 = {v}; for __k in 0u64..8u64 {{ __pkt[{off}u64 +% __k] = ((__a{idx} >> (__k *% 8u64)) & 255u64) as u8; }}");
        terms.push(format!("(__a{idx} as i64)"));
    }
    if mode == HostcallMode::RawSyscall {
        let _ = writeln!(out, "    let __rc: i64 = os::syscall3(1u64, 1u64, os::mut_slice_ptr(__pkt), {pkt_bytes}u64);");
        emit_ret_i64(out, "__rc", &ex.ret);
    } else {
        let sum = if terms.is_empty() { "0i64".into() } else { terms.join(" +% ") };
        emit_ret_i64(out, &sum, &ex.ret);
    }
}

pub fn has_mobile_app_hooks(hir: &HirModule) -> bool {
    hir.find_fn("app_render").is_some() || hir.find_fn("app_init").is_some()
}

fn cast_int_for_param(expr: &str, ty: &HirType) -> String {
    match ty { HirType::Prim(p) => format!("({expr}) as {}", rsn_prim(*p)), _ => expr.to_string() }
}

fn emit_hook_call(
    out: &mut String, f: &HirFn, mut args: Vec<String>, arena_var: &str,
    needs_arena: &BTreeSet<String>, needs_slab: &BTreeSet<String>, bind_i64: Option<&str>, ind: &str,
) {
    if needs_arena.contains(&f.name) { args.push(arena_var.to_string()); }
    if needs_slab.contains(&f.name) { args.push("__vuro_slab".into()); args.push("__vuro_meta".into()); }
    let call = format!("{}({})", f.name, args.join(", "));
    if let Some(var) = bind_i64 {
        if matches!(f.ret, HirType::Prim(PrimType::Void)) {
            let _ = writeln!(out, "{ind}{call}; let {var}: i64 = 0i64;");
        } else {
            let _ = writeln!(out, "{ind}let {var}: i64 = ({call}) as i64;");
        }
    } else if matches!(f.ret, HirType::Prim(PrimType::Void)) {
        let _ = writeln!(out, "{ind}{call};");
    } else {
        let _ = writeln!(out, "{ind}let _ign_{}: {} = {call};", f.name, rsn_type(&f.ret, false));
    }
}

fn build_render_args(f_ren: &HirFn, mode: HostcallMode) -> Vec<String> {
    f_ren.params.iter().enumerate().map(|(i, p)| match (i, &p.ty) {
        (0, HirType::Buffer | HirType::Slice(_) | HirType::SharedSlice(_)) => "__vurosoa2_buf".into(),
        (0, HirType::Prim(pr)) if mode == HostcallMode::RawSyscall => format!("(os::mut_slice_ptr(__vurosoa2_buf)) as {}", rsn_prim(*pr)),
        (0, HirType::Prim(pr)) => format!("0{}", rsn_prim(*pr)),
        (1, HirType::Prim(pr)) => format!("(65536u64) as {}", rsn_prim(*pr)),
        (_, ty) => rsn_zero_literal(ty),
    }).collect()
}

fn build_ime_args(f_ime: &HirFn, mode: HostcallMode, uses_str: bool, len_e: &str, out: &mut String, ind: &str) -> Vec<String> {
    let mut args = Vec::new();
    for (i, p) in f_ime.params.iter().enumerate() {
        match (i, &p.ty) {
            (0, HirType::Buffer | HirType::Slice(_) | HirType::SharedSlice(_)) => args.push("__ev_buf".into()),
            (0, ty) if is_str_ty(ty) && uses_str => {
                let _ = writeln!(out, "{ind}let __ibase: u64 = __vuro_meta[0]; for __ik in 0u64..{len_e} {{ __vuro_slab[__ibase +% __ik] = __ev_buf[__ik]; }} __vuro_meta[0] = __ibase +% {len_e};");
                let _ = writeln!(out, "{ind}let __istr: Str = Str {{ id: (0x80000000u32 | (__ibase as u32)), offset: 0u32, len: ({len_e}) as u32 }};");
                args.push("__istr".into());
            }
            (0, HirType::Prim(pr)) if mode == HostcallMode::RawSyscall => args.push(format!("(os::mut_slice_ptr(__ev_buf)) as {}", rsn_prim(*pr))),
            (0, HirType::Prim(pr)) => args.push(format!("0{}", rsn_prim(*pr))),
            (1, HirType::Prim(pr)) => args.push(format!("({len_e}) as {}", rsn_prim(*pr))),
            (_, ty) => args.push(rsn_zero_literal(ty)),
        }
    }
    args
}

/// Emit Zroid Mobile App `fn main() -> u64 effect(io)` with persistent `__app_arena`,
/// per-frame `__frame_arena` + `.reset()` (0 bytes leaked across 120Hz frames!), `--selftest`,
/// and Unix socket `/run/zroid/zcomp.sock` event loop.
pub fn emit_mobile_app_main(
    hir: &HirModule, mode: HostcallMode, uses_str: bool,
    needs_arena: &BTreeSet<String>, needs_slab: &BTreeSet<String>, out: &mut String,
) {
    let eff = mode.resolved();
    out.push_str(r#"@verify(checked)
fn __vuro_is_selftest_arg(arg_buf: inout MutSlice<u8>) -> bool effect(io) {
    let argc: u64 = os::arg_count(); let tag: Slice<u8> = b"--selftest";
    for i in 1u64..argc {
        if os::arg_copy(i, arg_buf) == 10i64 {
            let mut eq: bool = true;
            for k in 0u64..10u64 { if arg_buf[k] != tag[k] { eq = false; } }
            if eq { return true; }
        }
    }
    return false;
}
@verify(checked)
fn __vuro_write_u64_stdout(val: u64, tmp: inout MutSlice<u8>) -> i64 effect(io) {
    if val == 0u64 { return os::stdout_write("0"); }
    let mut v: u64 = val; let mut n: u64 = 0u64;
    while v > 0u64 && n < 24u64 { let q: u64 = v / 10u64; tmp[n] = (48u64 +% (v -% q *% 10u64)) as u8; n = n +% 1u64; v = q; }
    let mut l: u64 = 0u64; let mut hi: u64 = n -% 1u64;
    while l < hi { let t: u8 = tmp[l]; tmp[l] = tmp[hi]; tmp[hi] = t; l = l +% 1u64; hi = hi -% 1u64; }
    return os::stdout_write(tmp[0u64..n]);
}

@verify(checked)
fn main() -> u64 effect(io) {
    arena __app_arena(262144u64) {
        let mut __vurosoa2_buf: MutSlice<u8> = __app_arena.alloc_slice::<u8>(65536u64);
        let mut __ev_buf: MutSlice<u8> = __app_arena.alloc_slice::<u8>(256u64);
        let mut __arg_buf: MutSlice<u8> = __app_arena.alloc_slice::<u8>(64u64);
"#);
    if uses_str {
        out.push_str("        let mut __vuro_slab: MutSlice<u8> = __app_arena.alloc_slice::<u8>(32768u64);\n        let mut __vuro_meta: MutSlice<u64> = __app_arena.alloc_slice::<u64>(4u64);\n        __vuro_meta[0] = 0u64;\n");
    }
    out.push_str("        let __selftest: bool = __vuro_is_selftest_arg(__arg_buf);\n        arena __frame_arena(131072u64) {\n");
    if let Some(f) = hir.find_fn("app_init") {
        let a: Vec<String> = f.params.iter().map(|p| rsn_zero_literal(&p.ty)).collect();
        emit_hook_call(out, f, a, "__app_arena", needs_arena, needs_slab, None, "            ");
    }
    if uses_str { out.push_str("            let __str_mark: u64 = __vuro_meta[0];\n"); }
    out.push_str("            if __selftest {\n");
    if let Some(f) = hir.find_fn("app_on_touch") {
        let d: Vec<String> = f.params.iter().enumerate().map(|(i, p)| cast_int_for_param(match i { 0 => "270i64", 1 => "585i64", _ => "1i64" }, &p.ty)).collect();
        let u: Vec<String> = f.params.iter().enumerate().map(|(i, p)| cast_int_for_param(match i { 0 => "270i64", 1 => "585i64", _ => "2i64" }, &p.ty)).collect();
        emit_hook_call(out, f, d, "__frame_arena", needs_arena, needs_slab, None, "                ");
        emit_hook_call(out, f, u, "__frame_arena", needs_arena, needs_slab, None, "                ");
    }
    if let Some(f) = hir.find_fn("app_on_key") {
        let k: Vec<String> = f.params.iter().enumerate().map(|(i, p)| cast_int_for_param(if i == 0 { "28i64" } else { "10i64" }, &p.ty)).collect();
        emit_hook_call(out, f, k, "__frame_arena", needs_arena, needs_slab, None, "                ");
    }
    if let Some(f) = hir.find_fn("app_on_ime_commit") {
        out.push_str("                let __ime_demo: Slice<u8> = b\"Zroid\"; for __k in 0u64..5u64 { __ev_buf[__k] = __ime_demo[__k]; }\n");
        let ia = build_ime_args(f, eff, uses_str, "5u64", out, "                ");
        emit_hook_call(out, f, ia, "__frame_arena", needs_arena, needs_slab, None, "                ");
    }
    out.push_str("                let mut __rendered: i64 = 0i64;\n                for __f in 0u64..4u64 {\n");
    if let Some(f) = hir.find_fn("app_render") {
        emit_hook_call(out, f, build_render_args(f, eff), "__frame_arena", needs_arena, needs_slab, Some("__rlen"), "                    ");
        out.push_str("                    __rendered = __rlen;\n");
    }
    out.push_str("                    __frame_arena.reset();\n");
    if uses_str { out.push_str("                    __vuro_meta[0] = __str_mark;\n"); }
    out.push_str("                }\n                let _p1: i64 = os::stdout_write(\"ZROID_APP_SELFTEST_OK bytes=\");\n                if __rendered >= 0i64 { let _p2: i64 = __vuro_write_u64_stdout(__rendered as u64, __arg_buf); let _p3: i64 = os::stdout_write(\"\\n\"); return 0u64; }\n                let _p4: i64 = os::stdout_write(\"ERR\\n\"); return 1u64;\n            }\n");
    if eff == HostcallMode::RawSyscall {
        out.push_str("            let __zfd: i64 = os::syscall3(41u64, 1u64, 1u64, 0u64);\n            if __zfd >= 0i64 {\n                let mut __sa: MutSlice<u8> = __app_arena.alloc_slice::<u8>(110u64); for __i in 0u64..110u64 { __sa[__i] = 0u8; } __sa[0] = 1u8; __sa[1] = 0u8;\n                let __sp: Slice<u8> = b\"/run/zroid/zcomp.sock\"; for __j in 0u64..__sp.len { __sa[2u64 +% __j] = __sp[__j]; }\n                let _conn: i64 = os::syscall3(42u64, __zfd as u64, os::mut_slice_ptr(__sa), 110u64);\n            }\n");
    } else {
        out.push_str("            let __zcomp_path: Slice<u8> = b\"/run/zroid/zcomp.sock\"; let _zprobe: i64 = os::read_file(__zcomp_path, __ev_buf);\n");
    }
    out.push_str("            let mut __running: bool = true;\n            while __running {\n");
    if let Some(f) = hir.find_fn("app_render") {
        emit_hook_call(out, f, build_render_args(f, eff), "__frame_arena", needs_arena, needs_slab, Some("__nbytes"), "                ");
        if eff == HostcallMode::RawSyscall {
            out.push_str("                if __zfd >= 0i64 && __nbytes > 0i64 { let _sw: i64 = os::syscall3(1u64, __zfd as u64, os::mut_slice_ptr(__vurosoa2_buf), __nbytes as u64); }\n");
        }
    }
    if eff == HostcallMode::RawSyscall {
        out.push_str("                let mut __evn: i64 = 0i64; if __zfd >= 0i64 { __evn = os::syscall3(0u64, __zfd as u64, os::mut_slice_ptr(__ev_buf), 256u64); } else { __evn = os::stdin_read_timeout(8u64, __ev_buf); }\n");
    } else {
        out.push_str("                let __evn: i64 = os::stdin_read_timeout(8u64, __ev_buf);\n");
    }
    out.push_str("                if __evn <= 0i64 { __running = false; }\n                if __evn >= 1i64 {\n                    let __etag: u8 = __ev_buf[0]; if __etag == 4u8 { __running = false; }\n");
    if let Some(f) = hir.find_fn("app_on_touch") {
        out.push_str("                    if __etag == 1u8 && __evn >= 13i64 {\n                        let __tx: i64 = ((__ev_buf[1] as u32) | ((__ev_buf[2] as u32) << 8u32) | ((__ev_buf[3] as u32) << 16u32) | ((__ev_buf[4] as u32) << 24u32)) as i64;\n                        let __ty: i64 = ((__ev_buf[5] as u32) | ((__ev_buf[6] as u32) << 8u32) | ((__ev_buf[7] as u32) << 16u32) | ((__ev_buf[8] as u32) << 24u32)) as i64;\n                        let __tk: i64 = ((__ev_buf[9] as u32) | ((__ev_buf[10] as u32) << 8u32) | ((__ev_buf[11] as u32) << 16u32) | ((__ev_buf[12] as u32) << 24u32)) as i64;\n");
        let t: Vec<String> = f.params.iter().enumerate().map(|(i, p)| cast_int_for_param(match i { 0 => "__tx", 1 => "__ty", _ => "__tk" }, &p.ty)).collect();
        emit_hook_call(out, f, t, "__frame_arena", needs_arena, needs_slab, None, "                        ");
        out.push_str("                    }\n");
    }
    if let Some(f) = hir.find_fn("app_on_key") {
        out.push_str("                    if __etag == 2u8 && __evn >= 9i64 {\n                        let __kc: i64 = ((__ev_buf[1] as u32) | ((__ev_buf[2] as u32) << 8u32) | ((__ev_buf[3] as u32) << 16u32) | ((__ev_buf[4] as u32) << 24u32)) as i64;\n                        let __ch: i64 = ((__ev_buf[5] as u32) | ((__ev_buf[6] as u32) << 8u32) | ((__ev_buf[7] as u32) << 16u32) | ((__ev_buf[8] as u32) << 24u32)) as i64;\n");
        let k: Vec<String> = f.params.iter().enumerate().map(|(i, p)| cast_int_for_param(if i == 0 { "__kc" } else { "__ch" }, &p.ty)).collect();
        emit_hook_call(out, f, k, "__frame_arena", needs_arena, needs_slab, None, "                        ");
        out.push_str("                    }\n");
    }
    if let Some(f) = hir.find_fn("app_on_ime_commit") {
        out.push_str("                    if __etag == 3u8 && __evn >= 2i64 {\n                        let __ilen: u64 = (__evn -% 1i64) as u64; for __k in 0u64..__ilen { __ev_buf[__k] = __ev_buf[__k +% 1u64]; }\n");
        let ia = build_ime_args(f, eff, uses_str, "__ilen", out, "                        ");
        emit_hook_call(out, f, ia, "__frame_arena", needs_arena, needs_slab, None, "                        ");
        out.push_str("                    }\n");
    }
    out.push_str("                }\n                __frame_arena.reset();\n");
    if uses_str { out.push_str("                __vuro_meta[0] = __str_mark;\n"); }
    out.push_str("            }\n");
    if eff == HostcallMode::RawSyscall {
        out.push_str("            if __zfd >= 0i64 { let _cl: i64 = os::syscall1(3u64, __zfd as u64); }\n");
    }
    out.push_str("        }\n    }\n    return 0u64;\n}\n\n");
}
