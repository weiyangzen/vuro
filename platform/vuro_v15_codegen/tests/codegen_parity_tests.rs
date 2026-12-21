// SPDX-License-Identifier: Apache-2.0
//! Comprehensive Live Out-of-Process Cross-Backend Parity & Adversarial Test Suite:
//! Verifies 5-way bit-exact parity across:
//!   RefEval == Wasm32 (Node.js WebAssembly.instantiate) == VRB2 unpacked \0asm
//!           == ISO C11 (-O0 & -O3) == Zero-node-gyp N-API v8 (.node via Node require)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use linear_contract_checker::check_module;
use vuro_v15_codegen::*;
use vuro_v15_unified::{compile_source, EvalConfig, EvalError, RefEval, Value};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vuro_plt029_{}_{}_{}", std::process::id(), id, tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn node_bin() -> String {
    let nvm = format!("{}/.nvm/versions/node/v22.14.0/bin/node", std::env::var("HOME").unwrap_or_default());
    if Path::new(&nvm).is_file() { nvm } else { "node".into() }
}

fn run_node(js: &str, args: &[&str]) -> std::process::Output {
    Command::new(node_bin())
        .arg("-e")
        .arg(js)
        .args(args)
        .output()
        .expect("execute node")
}

fn run_node_ok(js: &str, args: &[&str]) -> String {
    let out = run_node(js, args);
    assert!(
        out.status.success(),
        "node failed ({}):\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn run_c11_harness(dir: &Path, name: &str, c_src: &str, main_body: &str, profile: C11BuildProfile) -> std::process::Output {
    let bin = dir.join(format!("{}_{}", name, profile.label()));
    let full = format!("{}\nint main(void) {{\n{}\n    return 0;\n}}\n", c_src, main_body);
    let rec = compile_c11_executable(&full, &bin, profile).expect("compile C11 harness");
    assert!(rec.artifact_bytes > 0);
    Command::new(&bin).output().expect("run native C11 binary")
}

fn run_c11_ok(dir: &Path, name: &str, c_src: &str, main_body: &str, profile: C11BuildProfile) -> String {
    let out = run_c11_harness(dir, name, c_src, main_body, profile);
    assert!(
        out.status.success(),
        "C11 {} failed ({}):\nstdout: {}\nstderr: {}",
        profile.label(), out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

// ---------------------------------------------------------------------------
// 1. Auto-SoA Particle Update + reduce_sum + reduce_max + Proof Elision
// ---------------------------------------------------------------------------

#[test]
fn test_parity_auto_soa_particles_and_proof_elision() {
    let src = r#"
module parity::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }

fn step_particles(inout ps: Table<Particle>, dt: f32) -> f32 effect(pure) {
    for i in 0..ps.len() {
        ps[i].pos.x += ps[i].vel.x * dt;
        ps.pos.y[i] = ps.pos.y[i] + ps.vel.y[i] * dt;
        ps[i].pos.z += ps[i].vel.z * dt;
    }
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass);
}

fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.0 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: 0.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.5 }, mass: 12.5 });
    let s = step_particles(ps, 0.5);
    let p0 = ps[0];
    return s + p0.pos.y;
}
"#;
    let dir = scratch_dir("particles");
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();

    // Size <= 10 KB, compile time < 50 ms, StaticProven bounds elision verified!
    assert!(w.wasm.bytes.len() <= 10 * 1024, "particle wasm too large: {} B", w.wasm.bytes.len());
    assert!(w.emit_ms() < 50.0, "wasm emit took {:.3} ms (>= 50 ms)", w.emit_ms());
    // All 9 loop accesses inside step_particles are StaticProven & elided; 1 check on ps[0] after inout call stays runtime!
    assert_eq!(w.wasm.stats.elided_bounds_checks, 9);
    assert_eq!(w.wasm.stats.runtime_bounds_checks, 1);
    assert_eq!(w.wasm.stats.elided_bounds_checks, c.c11.stats.elided_bounds_checks);
    assert_eq!(w.wasm.stats.runtime_bounds_checks, c.c11.stats.runtime_bounds_checks);
    assert!(c.c11.source.contains("bounds elided (StaticProven)"));

    // RefEval exact IEEE-754 f32 bits
    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    let Value::F32(ref_val) = ev.call("run_sim", vec![]).unwrap().value else { panic!("expected F32") };
    let expected_hex = format!("0x{:08x}", ref_val.to_bits());
    assert_eq!(ref_val, 26.5_f32);

    // Wasm32 + VRB2 unpacked Wasm live in Node.js WebAssembly.instantiate
    let wasm_path = dir.join("particles.wasm");
    let vrb_wasm_path = dir.join("particles_vrb.wasm");
    fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let verified = unpack_and_verify_vrb2(&w.vrb2).unwrap();
    assert_eq!(verified.wasm_bytes, w.wasm.bytes);
    fs::write(&vrb_wasm_path, &verified.wasm_bytes).unwrap();

    let js = r#"
const fs = require('fs');
const bytes = fs.readFileSync(process.argv[1]);
WebAssembly.instantiate(bytes).then(({ instance }) => {
  const f = instance.exports.run_sim();
  const dv = new DataView(new ArrayBuffer(4));
  dv.setFloat32(0, f, true);
  console.log('0x' + dv.getUint32(0, true).toString(16).padStart(8, '0'));
});
"#;
    assert_eq!(run_node_ok(js, &[wasm_path.to_str().unwrap()]), expected_hex);
    assert_eq!(run_node_ok(js, &[vrb_wasm_path.to_str().unwrap()]), expected_hex);

    // C11 -O0 and -O3 bit-exact IEEE-754 parity
    let main_c = "float r = vf_run_sim(); uint32_t bits; memcpy(&bits, &r, 4); printf(\"0x%08x\\n\", bits);";
    assert_eq!(run_c11_ok(&dir, "particles", &c.c11.source, main_c, C11BuildProfile::DevO0), expected_hex);
    assert_eq!(run_c11_ok(&dir, "particles", &c.c11.source, main_c, C11BuildProfile::ReleaseO3), expected_hex);
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 2. Flat ADT Exhaustive Match + Generics + Table<Enum>
// ---------------------------------------------------------------------------

#[test]
fn test_parity_flat_adt_generics_and_table_enum() {
    let src = r#"
module parity::adt_gen;
struct Pair<A, B> { first: A, second: B }
enum Token { Word(u32), Num(i64), Eof }

fn clamp<T>(x: T, lo: T, hi: T) -> T effect(pure) {
    if x < lo { return lo; }
    if x > hi { return hi; }
    return x;
}

fn score_token(t: Token) -> i64 effect(pure) {
    return match t {
        Token::Word(len) => i64(len) * 10,
        Token::Num(v) => v,
        Token::Eof => -1,
    };
}

fn run_all() -> i64 effect(pure) {
    let a = clamp(15, 0, 10);
    let b = clamp::<f32>(-2.5, 0.0, 1.0);
    let p = Pair::<i32, f32> { first: a, second: b };
    let mut toks = Table::<Token>::with_capacity(3);
    toks.push(Token::Word(4u32));
    toks.push(Token::Num(7));
    toks.push(Token::Eof);
    let mut total = i64(p.first);
    for i in 0..toks.len() {
        total += score_token(toks[i]);
    }
    return total;
}
"#;
    let dir = scratch_dir("adt_gen");
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();
    assert!(w.wasm.bytes.len() <= 10 * 1024, "adt wasm too large: {} B", w.wasm.bytes.len());
    assert!(w.emit_ms() < 50.0);

    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    let Value::I64(ref_val) = ev.call("run_all", vec![]).unwrap().value else { panic!("expected I64") };
    assert_eq!(ref_val, 56);

    let wasm_path = dir.join("adt.wasm");
    fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let js = r#"
const fs = require('fs');
WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({ instance }) => {
  console.log(instance.exports.run_all().toString());
});
"#;
    assert_eq!(run_node_ok(js, &[wasm_path.to_str().unwrap()]), "56");
    let main_c = "printf(\"%lld\\n\", (long long)vf_run_all());";
    assert_eq!(run_c11_ok(&dir, "adt", &c.c11.source, main_c, C11BuildProfile::DevO0), "56");
    assert_eq!(run_c11_ok(&dir, "adt", &c.c11.source, main_c, C11BuildProfile::ReleaseO3), "56");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 3. Lambda-Lifted Closures + map / filter / reduce + Generics
// ---------------------------------------------------------------------------

#[test]
fn test_parity_lifted_closures_and_hof() {
    let src = r#"
module parity::closures;
fn apply_twice<T>(x: T, f: fn(T) -> T) -> T effect(pure) {
    return f(f(x));
}
fn run_closures(scale: i32, bias: i32) -> i32 effect(pure) {
    let twice = apply_twice(3, |v| v * scale + bias);
    let mut xs = Slice::<i32>::new(5);
    for i in 0..5 { xs[i] = i32(i) + 1; }
    let doubled = xs.map(|x| x * scale);
    let big = doubled.filter(|x| x > 4);
    let sum = big.reduce(0, |acc, x| acc + x);
    return twice + sum;
}
"#;
    let dir = scratch_dir("closures");
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();
    assert!(w.wasm.bytes.len() <= 10 * 1024);

    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    let Value::I32(ref_val) = ev.call("run_closures", vec![Value::I32(2), Value::I32(1)]).unwrap().value else { panic!() };
    assert_eq!(ref_val, 39);

    let wasm_path = dir.join("closures.wasm");
    fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let js = r#"
const fs = require('fs');
WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({ instance }) => {
  console.log(instance.exports.run_closures(2, 1));
});
"#;
    assert_eq!(run_node_ok(js, &[wasm_path.to_str().unwrap()]), "39");
    let main_c = "printf(\"%d\\n\", vf_run_closures(2, 1));";
    assert_eq!(run_c11_ok(&dir, "closures", &c.c11.source, main_c, C11BuildProfile::DevO0), "39");
    assert_eq!(run_c11_ok(&dir, "closures", &c.c11.source, main_c, C11BuildProfile::ReleaseO3), "39");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 4. RFC 5322 Byte Scanner + Checksum + Live Zero-`node-gyp` N-API v8 `.node`
// ---------------------------------------------------------------------------

#[test]
fn test_parity_rfc5322_scanner_and_live_zero_node_gyp_napi_addon() {
    let src = r#"
module parity::rfc5322_napi;
struct ScanSummary { header_count: u32, body_offset: u32 }

@export(napi)
fn scan_headers(buf: Buffer<u8>) -> ScanSummary effect(pure) pre(buf.len() > 0u32) {
    let mut headers = 0u32;
    let mut body_off = buf.len();
    let mut i = 0u32;
    let mut line_has_colon = false;
    let mut line_len = 0u32;
    lease(buf) {
        while i < buf.len() {
            let b = buf[i];
            if b == b':' { line_has_colon = true; }
            if b == b'\r' && i + 1u32 < buf.len() && buf[i + 1u32] == b'\n' {
                if line_len == 0u32 {
                    body_off = i + 2u32;
                    return ScanSummary { header_count: headers, body_offset: body_off };
                }
                if line_has_colon { headers += 1u32; }
                line_has_colon = false;
                line_len = 0u32;
                i += 2u32;
            } else {
                line_len += 1u32;
                i += 1u32;
            }
        }
    }
    return ScanSummary { header_count: headers, body_offset: body_off };
}

@export(napi)
fn byte_checksum(buf: Buffer<u8>) -> u32 effect(pure) {
    let mut h = 2166136261u32;
    for i in 0..buf.len() {
        h = (h ^ u32(buf[i])) * 16777619u32;
    }
    return h;
}

@export(napi)
fn scale_sum_f32(xs: Slice<f32>, k: f32) -> f32 effect(pure) {
    let mut acc = 0.0;
    for i in 0..xs.len() {
        acc += xs[i] * k;
    }
    return acc;
}
"#;
    let dir = scratch_dir("rfc5322_napi");
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();
    assert!(w.wasm.bytes.len() <= 10 * 1024, "scanner wasm too large: {} B", w.wasm.bytes.len());
    assert!(w.emit_ms() < 50.0);

    let msg = b"From: alice@example.com\r\nSubject: Vuro v1.5\r\nX-Tag: ok\r\n\r\nHello!".to_vec();
    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    let res = ev.call("scan_headers", vec![Value::Buffer(msg.clone())]).unwrap();
    let (ref_hdrs, ref_off) = match res.value {
        Value::Struct { fields, .. } => (fields["header_count"].clone(), fields["body_offset"].clone()),
        _ => panic!("expected struct"),
    };
    assert_eq!(ref_hdrs, Value::U32(3));
    assert_eq!(ref_off, Value::U32(58));
    let Value::U32(ref_hash) = ev.call("byte_checksum", vec![Value::Buffer(msg.clone())]).unwrap().value else { panic!() };
    let f32_in = vec![Value::F32(1.5), Value::F32(2.25), Value::F32(4.0)];
    let Value::F32(ref_f32) = ev.call("scale_sum_f32", vec![Value::Slice(f32_in), Value::F32(2.0)]).unwrap().value else { panic!() };
    assert_eq!(ref_f32, 15.5_f32);

    // 1. Live Wasm32 in Node.js (zero-copy memory write + vuro_buf_wrap + vuro_slice_wrap)
    let wasm_path = dir.join("scanner.wasm");
    fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let wasm_js = r#"
const fs = require('fs');
const msg = Buffer.from("From: alice@example.com\r\nSubject: Vuro v1.5\r\nX-Tag: ok\r\n\r\nHello!");
WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({ instance }) => {
  const ex = instance.exports;
  const ptr = ex.vuro_alloc(msg.length);
  new Uint8Array(ex.memory.buffer, ptr, msg.length).set(msg);
  const bhdr = ex.vuro_buf_wrap(ptr, msg.length);
  const sptr = ex.scan_headers(bhdr);
  const dv = new DataView(ex.memory.buffer);
  const hc = dv.getUint32(sptr, true);
  const bo = dv.getUint32(sptr + 4, true);
  const hash = ex.byte_checksum(bhdr) >>> 0;
  const fptr = ex.vuro_alloc(12);
  new Float32Array(ex.memory.buffer, fptr, 3).set([1.5, 2.25, 4.0]);
  const shdr = ex.vuro_slice_wrap(fptr, 3);
  const fsum = ex.scale_sum_f32(shdr, 2.0);
  // Also verify precondition traps on empty buffer:
  const emptyHdr = ex.vuro_buf_wrap(ptr, 0);
  let trapped = false;
  try { ex.scan_headers(emptyHdr); } catch (_) { trapped = true; }
  console.log(JSON.stringify({ hc, bo, hash, fsum, trapped }));
});
"#;
    let expected_json = format!("{{\"hc\":3,\"bo\":58,\"hash\":{},\"fsum\":15.5,\"trapped\":true}}", ref_hash);
    assert_eq!(run_node_ok(wasm_js, &[wasm_path.to_str().unwrap()]), expected_json);

    // 2. Live C11 (-O0 and -O3)
    let main_c = r#"
const char *raw = "From: alice@example.com\r\nSubject: Vuro v1.5\r\nX-Tag: ok\r\n\r\nHello!";
VuroBuffer_u8 b; b.data = (uint8_t*)raw; b.len = (uint32_t)strlen(raw); b.cap = b.len;
VuroStruct_ScanSummary s = vf_scan_headers(b);
uint32_t h = vf_byte_checksum(b);
float arr[3] = { 1.5f, 2.25f, 4.0f };
VuroSlice_f32 sl; sl.data = arr; sl.len = 3;
float fs = vf_scale_sum_f32(sl, 2.0f);
printf("%u %u %u %.6g\n", s.f_header_count, s.f_body_offset, h, (double)fs);
"#;
    let exp_c = format!("3 58 {} 15.5", ref_hash);
    assert_eq!(run_c11_ok(&dir, "scanner", &c.c11.source, main_c, C11BuildProfile::DevO0), exp_c);
    assert_eq!(run_c11_ok(&dir, "scanner", &c.c11.source, main_c, C11BuildProfile::ReleaseO3), exp_c);

    // 3. LIVE Zero-`node-gyp` N-API v8 `.node` addon loaded directly by Node.js `require(...)`!
    let node_path = dir.join("scanner_addon.node");
    let (rec, art) = compile_napi_addon(&w.module, Some(&w.report), &node_path, C11BuildProfile::ReleaseO3).unwrap();
    assert!(rec.zero_node_gyp && rec.artifact_bytes > 0);
    assert_eq!(art.exported_fns, vec!["scan_headers", "byte_checksum", "scale_sum_f32"]);

    let napi_js = r#"
const addon = require(process.argv[1]);
const msgBuf = Buffer.from("From: alice@example.com\r\nSubject: Vuro v1.5\r\nX-Tag: ok\r\n\r\nHello!");
const msgU8 = new Uint8Array(msgBuf.buffer, msgBuf.byteOffset, msgBuf.byteLength);
const r1 = addon.scan_headers(msgBuf);
const r2 = addon.scan_headers(msgU8);
const h1 = addon.byte_checksum(msgBuf);
const h2 = addon.byte_checksum(msgU8);
const fsum = addon.scale_sum_f32(new Float32Array([1.5, 2.25, 4.0]), 2.0);
console.log(JSON.stringify({ r1, r2, h1, h2, fsum }));
"#;
    let exp_napi = format!(
        "{{\"r1\":{{\"header_count\":3,\"body_offset\":58}},\"r2\":{{\"header_count\":3,\"body_offset\":58}},\"h1\":{0},\"h2\":{0},\"fsum\":15.5}}",
        ref_hash
    );
    assert_eq!(run_node_ok(napi_js, &[node_path.to_str().unwrap()]), exp_napi);
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 5. Generational Pool<T> Parity + Stale-Handle Use-After-Free Trap
// ---------------------------------------------------------------------------

#[test]
fn test_parity_pool_and_generational_uaf_trap() {
    let src = r#"
module parity::pool;
fn pool_ok() -> i32 effect(pure) {
    let mut p = Pool::<i32>::with_capacity(4);
    let h1 = p.alloc(10);
    let h2 = p.alloc(20);
    p.set(h1, 15);
    let s = p.get(h1) + p.get(h2);
    p.free(h1);
    let h3 = p.alloc(99);
    return s + p.get(h3) + i32(p.len());
}
fn pool_uaf() -> i32 effect(pure) {
    let mut p = Pool::<i32>::new();
    let h1 = p.alloc(42);
    p.free(h1);
    let _h2 = p.alloc(77);
    return p.get(h1);
}
"#;
    let dir = scratch_dir("pool");
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();

    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    assert_eq!(ev.call("pool_ok", vec![]).unwrap().value, Value::I32(136));
    assert!(matches!(ev.call("pool_uaf", vec![]), Err(EvalError::UseAfterFree { slot: 0, expected_gen: 2, got_gen: 1 })));

    let wasm_path = dir.join("pool.wasm");
    fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let js = r#"
const fs = require('fs');
WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({ instance }) => {
  const ok = instance.exports.pool_ok();
  let uafTrapped = false;
  try { instance.exports.pool_uaf(); } catch (e) { uafTrapped = e instanceof WebAssembly.RuntimeError; }
  console.log(JSON.stringify({ ok, uafTrapped }));
});
"#;
    assert_eq!(run_node_ok(js, &[wasm_path.to_str().unwrap()]), r#"{"ok":136,"uafTrapped":true}"#);

    assert_eq!(run_c11_ok(&dir, "pool_ok", &c.c11.source, "printf(\"%d\\n\", vf_pool_ok());", C11BuildProfile::DevO0), "136");
    assert_eq!(run_c11_ok(&dir, "pool_ok", &c.c11.source, "printf(\"%d\\n\", vf_pool_ok());", C11BuildProfile::ReleaseO3), "136");
    let trap_out = run_c11_harness(&dir, "pool_uaf", &c.c11.source, "printf(\"%d\\n\", vf_pool_uaf());", C11BuildProfile::ReleaseO3);
    assert!(!trap_out.status.success(), "expected C11 pool_uaf to trap/abort");
    assert!(String::from_utf8_lossy(&trap_out.stderr).contains("pool use-after-free"));
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 6. Bounds-Check & Div-Zero Elision vs Runtime Trap Parity + SharedSlice/inout
// ---------------------------------------------------------------------------

#[test]
fn test_bounds_div_elision_runtime_traps_and_shared_inout() {
    let src = r#"
module parity::safety;
fn elided_sum(s: Slice<i32>, d: i32) -> i32 effect(pure) pre(d != 0) {
    let mut acc = 0;
    for i in 0..s.len() { acc += s[i] / d; }
    return acc;
}
fn unchecked_quad(n: u32) -> i32 effect(pure) {
    let mut s = Slice::<i32>::new(4);
    for i in 0..4 { s[i] = i32(i) * 10; }
    let mut acc = 0;
    for i in 0..n { acc += s[i * i]; }
    return acc;
}
fn unchecked_div(a: i32, b: i32) -> i32 effect(pure) { return a / b; }
fn bump_scalar(inout x: i32, delta: i32) -> void effect(pure) { x = x + delta; }
fn test_shared_and_inout() -> u32 effect(pure) {
    let mut sh = SharedSlice::<u32>::new(4);
    sh.atomic_store(0u32, 10u32);
    for i in 0..5u32 { let _old = sh.atomic_add(0u32, i); }
    let mut v = 7;
    bump_scalar(v, 5);
    return sh.atomic_load(0u32) + u32(v);
}
"#;
    let dir = scratch_dir("safety");
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();

    // Verify both elided AND runtime-checked sites are tracked honestly!
    assert!(w.wasm.stats.elided_bounds_checks >= 5 && w.wasm.stats.runtime_bounds_checks >= 1);
    assert!(w.wasm.stats.elided_div_checks >= 1 && w.wasm.stats.runtime_div_checks >= 1);
    assert!(c.c11.source.contains("vuro_div_i32_elided("));
    assert!(c.c11.source.contains("vuro_div_i32_checked("));

    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    assert_eq!(ev.call("unchecked_quad", vec![Value::U32(2)]).unwrap().value, Value::I32(10));
    assert!(matches!(ev.call("unchecked_quad", vec![Value::U32(3)]), Err(EvalError::IndexOutOfBounds { .. })));
    assert_eq!(ev.call("unchecked_div", vec![Value::I32(i32::MIN), Value::I32(-1)]).unwrap().value, Value::I32(i32::MIN));
    assert!(matches!(ev.call("unchecked_div", vec![Value::I32(10), Value::I32(0)]), Err(EvalError::DivisionByZero)));
    assert_eq!(ev.call("test_shared_and_inout", vec![]).unwrap().value, Value::U32(32));

    let wasm_path = dir.join("safety.wasm");
    fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let js = r#"
const fs = require('fs');
WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({ instance }) => {
  const ex = instance.exports;
  const qOk = ex.unchecked_quad(2);
  let qTrap = false; try { ex.unchecked_quad(3); } catch (_) { qTrap = true; }
  const divWrap = ex.unchecked_div(-2147483648, -1);
  let divTrap = false; try { ex.unchecked_div(10, 0); } catch (_) { divTrap = true; }
  const shInout = ex.test_shared_and_inout() >>> 0;
  console.log(JSON.stringify({ qOk, qTrap, divWrap, divTrap, shInout }));
});
"#;
    assert_eq!(
        run_node_ok(js, &[wasm_path.to_str().unwrap()]),
        r#"{"qOk":10,"qTrap":true,"divWrap":-2147483648,"divTrap":true,"shInout":32}"#
    );

    let main_ok = "printf(\"%d %d %u\\n\", vf_unchecked_quad(2), vf_unchecked_div((-2147483647 - 1), -1), vf_test_shared_and_inout());";
    assert_eq!(run_c11_ok(&dir, "safety_ok", &c.c11.source, main_ok, C11BuildProfile::ReleaseO3), "10 -2147483648 32");
    assert!(!run_c11_harness(&dir, "safety_oob", &c.c11.source, "printf(\"%d\\n\", vf_unchecked_quad(3));", C11BuildProfile::ReleaseO3).status.success());
    assert!(!run_c11_harness(&dir, "safety_div0", &c.c11.source, "printf(\"%d\\n\", vf_unchecked_div(10, 0));", C11BuildProfile::ReleaseO3).status.success());
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 7. VRB2 SHA-256 Golden Vectors, Tamper Rejection, Legacy VMOD Retirement,
//    Dead-Function Stripping & .d.ts Emission
// ---------------------------------------------------------------------------

#[test]
fn test_vrb2_integrity_tamper_legacy_vmod_dead_strip_and_dts() {
    // NIST FIPS 180-4 SHA-256 golden vectors
    assert_eq!(to_hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(to_hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");

    let src = r#"
module parity::deadstrip;
struct Point { x: i32, y: i32 }
@export(napi)
fn used_fn(a: i32, b: i32) -> i32 effect(pure) { return a + b; }
fn unused_big(n: i32) -> i32 effect(pure) {
    let mut s = 0;
    for i in 0..n { s += i * i + 3; }
    return s;
}
"#;
    let full = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let stripped = compile_to_wasm(src, &WasmEmitOptions {
        export_filter: Some(vec!["used_fn".into()]),
        ..WasmEmitOptions::default()
    }).unwrap();
    assert_eq!(stripped.wasm.stats.stripped_functions, 1);
    assert!(stripped.wasm.bytes.len() < full.wasm.bytes.len());
    assert_eq!(stripped.wasm.exported_fns, vec!["used_fn"]);

    // Verify VRB2 unpack + real \0asm payload + capability manifest
    let verified = unpack_and_verify_vrb2(&stripped.vrb2).unwrap();
    assert_eq!(&verified.wasm_bytes[0..8], &WASM_MAGIC_VERSION);
    assert_eq!(verified.capability_mask, CAP_NAPI_EXPORT);
    assert!(verified.manifest_json.contains("\"effect:pure\""));
    assert!(verified.manifest_json.contains("\"export:napi\""));

    // Reject single-bit tamper in header, manifest, and Wasm payload!
    for &idx in &[10usize, VRB2_HEADER_LEN + 5, stripped.vrb2.len() - 1] {
        let mut tampered = stripped.vrb2.clone();
        tampered[idx] ^= 0x01;
        assert_eq!(unpack_and_verify_vrb2(&tampered), Err(Vrb2Error::IntegrityMismatch));
    }

    // Permanently reject legacy `VMOD` magic!
    assert_eq!(unpack_and_verify_vrb2(b"VMOD\x01\x00\x00\x00fakehash"), Err(Vrb2Error::LegacyVmodRetired));

    // Reject non-\0asm payload at pack time!
    let bad_art = WasmArtifact { bytes: b"NOT_WASM_BYTES!!".to_vec(), exported_fns: vec![], stats: CodegenStats::default() };
    assert_eq!(pack_vrb2(&stripped.module, &bad_art), Err(Vrb2Error::InvalidWasmPayload));

    // Verify .d.ts emission for both Wasm32 and N-API
    assert!(stripped.dts.contains("readonly memory: WebAssembly.Memory;"));
    assert!(stripped.dts.contains("vuro_alloc(size: number): number;"));
    assert!(stripped.dts.contains("vuro_buf_wrap(dataPtr: number, len: number): number;"));
    assert!(stripped.dts.contains("used_fn(a: number, b: number): number;"));
    let napi_dts = emit_napi_dts(&stripped.module);
    assert!(napi_dts.contains("export interface Point"));
    assert!(napi_dts.contains("export function used_fn(a: number, b: number): number;"));

    // Check module & report compile cleanly
    let hir = compile_source(src).unwrap();
    assert!(check_module(&hir).is_ok());
}

// ---------------------------------------------------------------------------
// 8. Full HIR Edge-Case Coverage: u8/i64/u64/f64, TableRowSet, FieldSet,
//    BufferPush Growth + Buffer Reduce, Inclusive ForRange, IfExpr/BlockExpr,
//    Match Stmt, N-API BigInt i64 + Buffer Return (`napi_create_buffer_copy`)
// ---------------------------------------------------------------------------

#[test]
fn test_parity_edge_cases_u8_i64_f64_rowset_buf_growth_and_napi_buf_copy() {
    let src = r#"
module parity::edges;
struct Box2 { a: i64, b: u8 }

@export(napi)
fn make_xor_buf(inp: Buffer<u8>, key: u8) -> Buffer<u8> effect(pure) {
    let mut out = Buffer::<u8>::with_capacity(2u32);
    for i in 0..inp.len() {
        out.push((inp[i] ^ key) + 1u8);
    }
    return out;
}

@export(napi)
fn big_mix(seed: i64) -> i64 effect(pure) {
    let mut b = Box2 { a: seed, b: 250u8 };
    b.b = b.b + 10u8; // wraps to 4u8
    b.a = b.a + i64(~b.b); // ~4u8 = 251
    let mut tbl = Table::<Box2>::with_capacity(1u32);
    tbl.push(b);
    tbl.push(Box2 { a: 100, b: 2u8 });
    tbl[1] = Box2 { a: 200, b: 3u8 }; // TableRowSet
    let mut buf = Buffer::<u8>::with_capacity(1u32);
    for k in 0u8..=5u8 { buf.push(k * 3u8); } // grows past cap 1; bytes = [0,3,6,9,12,15]
    let bsum = reduce_sum(buf); // 45u64
    let bmax = reduce_max(buf); // 15u8
    let mut bonus = 0i64;
    match bmax {
        15u8 => { bonus = 7; }
        _ => { bonus = -99; }
    }
    let cond_v = if bonus > 0 { 10i64 } else { -10i64 };
    return tbl[0].a + tbl[1].a + i64(bsum) + i64(bmax) + bonus + cond_v;
}
"#;
    let dir = scratch_dir("edges");
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();
    assert!(w.wasm.bytes.len() <= 10 * 1024);

    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    let Value::I64(ref_big) = ev.call("big_mix", vec![Value::I64(1000)]).unwrap().value else { panic!() };
    // b.a = 1000 + 251 = 1251, tbl[1].a = 200, bsum = 45, bmax = 15, bonus = 7, cond_v = 10 -> 1528
    assert_eq!(ref_big, 1528);
    let Value::Buffer(ref_buf) = ev.call("make_xor_buf", vec![Value::Buffer(vec![10, 20, 30, 255]), Value::U8(0x5A)]).unwrap().value else { panic!() };

    // Live Wasm32 in Node.js
    let wasm_path = dir.join("edges.wasm");
    fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let wasm_js = r#"
const fs = require('fs');
WebAssembly.instantiate(fs.readFileSync(process.argv[1])).then(({ instance }) => {
  const ex = instance.exports;
  const big = ex.big_mix(1000n).toString();
  const p = ex.vuro_alloc(4);
  new Uint8Array(ex.memory.buffer, p, 4).set([10, 20, 30, 255]);
  const ob = ex.make_xor_buf(ex.vuro_buf_wrap(p, 4), 0x5a);
  const dv = new DataView(ex.memory.buffer);
  const odata = dv.getUint32(ob, true);
  const olen = dv.getUint32(ob + 4, true);
  const bytes = Array.from(new Uint8Array(ex.memory.buffer, odata, olen));
  console.log(JSON.stringify({ big, bytes }));
});
"#;
    let exp_json = format!("{{\"big\":\"{}\",\"bytes\":{:?}}}", ref_big, ref_buf).replace(' ', "");
    assert_eq!(run_node_ok(wasm_js, &[wasm_path.to_str().unwrap()]), exp_json);

    // Live C11 -O3
    let main_c = "uint8_t inp[4]={10,20,30,255}; VuroBuffer_u8 ib={inp,4,4}; VuroBuffer_u8 ob=vf_make_xor_buf(ib,0x5a); printf(\"%lld %u %u %u %u %u\\n\",(long long)vf_big_mix(1000LL),ob.len,ob.data[0],ob.data[1],ob.data[2],ob.data[3]);";
    let exp_c = format!("{} 4 {} {} {} {}", ref_big, ref_buf[0], ref_buf[1], ref_buf[2], ref_buf[3]);
    assert_eq!(run_c11_ok(&dir, "edges", &c.c11.source, main_c, C11BuildProfile::ReleaseO3), exp_c);

    // Live N-API .node with BigInt i64 + Buffer return (`napi_create_buffer_copy`)
    let node_path = dir.join("edges_addon.node");
    compile_napi_addon(&w.module, Some(&w.report), &node_path, C11BuildProfile::ReleaseO3).unwrap();
    let napi_js = r#"
const m = require(process.argv[1]);
const big = m.big_mix(1000n).toString();
const out = m.make_xor_buf(Buffer.from([10, 20, 30, 255]), 0x5a);
if (!Buffer.isBuffer(out)) throw new Error('expected Buffer');
console.log(JSON.stringify({ big, bytes: Array.from(out) }));
"#;
    assert_eq!(run_node_ok(napi_js, &[node_path.to_str().unwrap()]), exp_json);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_v16_math_intrinsics_saturating_casts_shadowing_and_rt_v1() {
    let dir = scratch_dir("v16_math_sat");
    let src = "module test::v16_math;\n\
fn sat_casts(x: f32) -> u32 effect(pure) { return u32(x) ^ u32(u8(x * 300.0)) ^ u32(i32(x * 1e20)); }\n\
fn math_all(x: f32, y: f32) -> f32 effect(pure) {\n\
  return sin(x) + cos(y) + atan2(y, x) + exp(clamp(x, -2.0, 2.0)) + sqrt(abs(x) + 1.0) + floor(x) + ceil(y) + fract(x) + mix(x, y, 0.25) + smoothstep(0.0, 1.0, x) + fast_sin(x) + fast_cos(y) + min(x, y) + max(x, y);\n\
}\n\
fn rgba_test(r: f32, g: f32, b: f32, a: f32) -> u32 effect(pure) { return pack_rgba8(r, g, b, a); }\n\
fn sum_hoist(xs: Slice<i32>, n: u32) -> i32 effect(pure) { pre(n <= xs.len()); let mut acc: i32 = 0; for i in 0..n { acc += clamp(xs[i], -10, 10) + abs(min(xs[i], 0)); } return acc; }\n";
    let w = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let c = compile_to_c11(src).unwrap();
    let wasm_path = dir.join("v16_math.wasm"); fs::write(&wasm_path, &w.wasm.bytes).unwrap();
    let mut ev = RefEval::new(&w.module, EvalConfig::default());
    let Value::U32(ref_sat_neg) = ev.call("sat_casts", vec![Value::F32(-1.5)]).unwrap().value else { panic!() };
    let Value::U32(ref_sat_big) = ev.call("sat_casts", vec![Value::F32(2.5)]).unwrap().value else { panic!() };
    let Value::F32(ref_math) = ev.call("math_all", vec![Value::F32(0.75), Value::F32(-0.4)]).unwrap().value else { panic!() };
    let Value::U32(ref_rgba) = ev.call("rgba_test", vec![Value::F32(1.0), Value::F32(0.5), Value::F32(-0.2), Value::F32(1.5)]).unwrap().value else { panic!() };
    let js = "const fs=require('fs');(async()=>{const{instance}=await WebAssembly.instantiate(fs.readFileSync(process.argv[1]));const ex=instance.exports;\
const p1=ex.vuro_alloc(1),p2=ex.vuro_alloc(1);if((p1&15)!==0||(p2&15)!==0)throw new Error('align');\
const m0=ex.vuro_mark(),p3=ex.vuro_alloc(64);ex.vuro_rewind();const p4=ex.vuro_alloc(64);if(p3!==p4||m0<4096)throw new Error('mark');\
const ptr=ex.vuro_alloc(16);new Int32Array(ex.memory.buffer,ptr,4).set([-20,-3,5,40]);const sh=ex.vuro_slice_wrap(ptr,4);\
console.log(JSON.stringify({sat_neg:ex.sat_casts(-1.5)>>>0,sat_big:ex.sat_casts(2.5)>>>0,math:ex.math_all(0.75,-0.4),rgba:ex.rgba_test(1.0,0.5,-0.2,1.5)>>>0,hoist:ex.sum_hoist(sh,4)}));})().catch(e=>{console.error(e);process.exit(1);});";
    let out = run_node_ok(js, &[wasm_path.to_str().unwrap()]);
    assert!(out.contains(&format!("\"sat_neg\":{}", ref_sat_neg)) && out.contains(&format!("\"sat_big\":{}", ref_sat_big)) && out.contains(&format!("\"rgba\":{}", ref_rgba)) && out.contains("\"hoist\":25"), "{out}");
    let wasm_math: f32 = out.split("\"math\":").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    assert!((wasm_math - ref_math).abs() < 2e-5, "math drift: wasm={wasm_math} ref={ref_math}");
    let mut c_full = c.c11.source.clone();
    c_full.push_str("\nint main(void){ printf(\"%u %u %u %.6f\\n\", vf_sat_casts(-1.5f), vf_sat_casts(2.5f), vf_rgba_test(1.0f,0.5f,-0.2f,1.5f), (double)vf_math_all(0.75f,-0.4f)); return 0; }\n");
    let bin = dir.join("v16_math_bin"); compile_c11_executable(&c_full, &bin, C11BuildProfile::ReleaseO3).unwrap();
    let cout = String::from_utf8(Command::new(&bin).output().unwrap().stdout).unwrap();
    assert!(cout.starts_with(&format!("{} {} {} ", ref_sat_neg, ref_sat_big, ref_rgba)), "c11 mismatch: {cout}");
    let shadow_src = "module test::shadow;\nfn fast_sin(x: f32) -> f32 effect(pure) { return x + 42.0; }\nfn pack_rgba8(r: f32, g: f32, b: f32, a: f32) -> u32 effect(pure) { return u32(r + g + b + a); }\nfn call_both() -> u32 effect(pure) { return u32(fast_sin(1.0)) + pack_rgba8(1.0, 2.0, 3.0, 4.0); }\n";
    let sw = compile_to_wasm(shadow_src, &WasmEmitOptions::default()).unwrap();
    assert_eq!(sw.module.warnings.len(), 2); assert!(sw.module.warnings.iter().all(|d| d.code == "W_SHADOW_INTRINSIC"));
    let mut sev = RefEval::new(&sw.module, EvalConfig::default());
    assert_eq!(sev.call("call_both", vec![]).unwrap().value, Value::U32(53));
    let _ = fs::remove_dir_all(&dir);
}
