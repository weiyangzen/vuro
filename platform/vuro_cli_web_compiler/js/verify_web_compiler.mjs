// SPDX-License-Identifier: Apache-2.0
// Live Node.js self-hosting & adversarial verifier for `vuro_web_compiler.wasm`.

import assert from "node:assert/strict";
import fs from "node:fs";
import zlib from "node:zlib";
import { loadVuroWebCompiler } from "./vuro_web_compiler.mjs";

const wasmPath = process.argv[2];
const expectedNativeBits = process.argv[3] || null;
assert.ok(wasmPath, "usage: node verify_web_compiler.mjs <vuro_web_compiler.wasm> [expected_bits_hex]");

const compilerBytes = fs.readFileSync(wasmPath);
const gzipBytes = zlib.gzipSync(compilerBytes, { level: 9 });

// Verify real compiler size: strictly > 20 KiB (not 112-byte stub) and < 1.5 MiB gzipped.
assert.equal(compilerBytes[0], 0x00, "wasm magic byte 0");
assert.equal(compilerBytes[1], 0x61, "wasm magic byte 1");
assert.equal(compilerBytes[2], 0x73, "wasm magic byte 2");
assert.equal(compilerBytes[3], 0x6d, "wasm magic byte 3");
assert.ok(compilerBytes.length > 20_480, `compiler wasm too small (stub?): ${compilerBytes.length}`);
assert.ok(gzipBytes.length < 1_572_864, `compiler wasm.gz exceeded 1.5 MiB: ${gzipBytes.length}`);

const compiler = await loadVuroWebCompiler(compilerBytes);
assert.equal(compiler.version(), "1.5.0");

// Unified Auto-SoA particle + @shader(workgroup = 64) Vuro v1.5 source
const PARTICLE_SHADER_SRC = `
module browser::particles;

struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }

@shader(workgroup = 64)
fn integrate_particles(inout ps: Table<Particle>, dt: f32, damping: f32) -> void effect(pure) {
    for i in 0..ps.len() {
        ps.pos.x[i] = ps.pos.x[i] + ps.vel.x[i] * dt;
        ps[i].pos.y += ps[i].vel.y * dt;
        ps.pos.z[i] = ps.pos.z[i] + ps.vel.z[i] * dt;
        ps.vel.z[i] = ps.vel.z[i] * damping;
    }
}

fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.5 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: -1.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.25 }, mass: 12.5 });
    integrate_particles(ps, 0.5, 0.9);
    let p0 = ps[0];
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass) + p0.pos.y + ps[1].vel.z;
}
`;

// 1. Check + verify-ir + canonical format INSIDE Wasm compiler
const chk = compiler.checkJson(PARTICLE_SHADER_SRC);
assert.equal(chk.ok, true, `expected valid particle+shader check: ${JSON.stringify(chk)}`);
assert.equal(chk.report.status, "ok");
assert.ok(chk.report.summary.static_proven >= 1, "expected statically proven bounds in browser check");

const ir = compiler.verifyIrJson(PARTICLE_SHADER_SRC);
assert.equal(ir.ok, true, `verifyIrJson failed: ${JSON.stringify(ir)}`);
assert.equal(ir.report.anti_cartesian_verified, true);
assert.ok(ir.report.structs.some((s) => s.name === "Particle" && s.soa_columns.length === 7));

const fmt1 = compiler.formatSource(PARTICLE_SHADER_SRC);
assert.equal(fmt1.ok, true);
const fmt2 = compiler.formatSource(fmt1.formatted);
assert.equal(fmt2.ok, true);
assert.equal(fmt1.formatted, fmt2.formatted, "browser formatter must be idempotent");

// 2. Compile .vuro -> user_particles.wasm + .d.ts + VRB2 + .wgsl INSIDE Wasm compiler
const t0 = performance.now();
const wasmOut = compiler.compileWasm(PARTICLE_SHADER_SRC);
const wasmCompileMs = performance.now() - t0;
assert.equal(wasmOut.ok, true, `browser compileWasm failed: ${JSON.stringify(wasmOut.error)}`);
assert.ok(wasmOut.wasmBytes.length > 100 && wasmOut.wasmBytes.length <= 10_240,
  `user_particles.wasm size out of expected <=10KB range: ${wasmOut.wasmBytes.length}`);
assert.deepEqual(Array.from(wasmOut.wasmBytes.slice(0, 8)), [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);
assert.ok(wasmOut.meta.elided_bounds >= 1, "expected elided bounds checks in user wasm");

const dtsOut = compiler.compileDts(PARTICLE_SHADER_SRC);
assert.equal(dtsOut.ok, true);
assert.ok(dtsOut.dts.includes("run_sim"), "d.ts must declare run_sim");

const vrbOut = compiler.compileVrb2(PARTICLE_SHADER_SRC);
assert.equal(vrbOut.ok, true);
assert.equal(Buffer.from(vrbOut.vrb2Bytes.slice(0, 4)).toString("ascii"), "VRB2");

const t1 = performance.now();
const wgslOut = compiler.compileWgsl(PARTICLE_SHADER_SRC);
const wgslCompileMs = performance.now() - t1;
assert.equal(wgslOut.ok, true, `browser compileWgsl failed: ${JSON.stringify(wgslOut.error)}`);
assert.ok(wgslOut.wgsl.includes("@compute @workgroup_size(64, 1, 1)"));
assert.ok(wgslOut.wgsl.includes("if (idx >= params.len) { return; }"));
assert.equal(wgslOut.manifest.bindings.length, 8, "7 Auto-SoA columns + 1 uniform params binding");

// 3. INSTANTIATE & EXECUTE THE BROWSER-COMPILED user_particles.wasm LIVE!
const { instance: userInstance } = await WebAssembly.instantiate(wasmOut.wasmBytes);
const wasmVal = userInstance.exports.run_sim();
const dv = new DataView(new ArrayBuffer(4));
dv.setFloat32(0, wasmVal, true);
const wasmBitsHex = "0x" + dv.getUint32(0, true).toString(16).padStart(8, "0");

// Compare bit-exact against RefEval inside browser compiler AND native CLI RefEval (when supplied)
const refOut = compiler.evalRef(PARTICLE_SHADER_SRC, "run_sim");
assert.equal(refOut.ok, true, `browser evalRef failed: ${JSON.stringify(refOut.error)}`);
assert.equal(wasmBitsHex, refOut.result.bits_hex,
  `bit mismatch user.wasm (${wasmBitsHex}) vs browser RefEval (${refOut.result.bits_hex})`);
if (expectedNativeBits) {
  assert.equal(wasmBitsHex, expectedNativeBits,
    `bit mismatch user.wasm (${wasmBitsHex}) vs native RefEval (${expectedNativeBits})`);
}

// 4. Adversarial Hero 5 checks INSIDE vuro_web_compiler.wasm
const HERO5_CASES = [
  {
    name: "oob_i_plus_1",
    expectedCode: "E_BOUNDS_PROVEN_OOB",
    src: `module hero5::bug1;
fn bad(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..len { acc += s[i + 1]; }
    return acc;
}`,
  },
  {
    name: "lease_detach",
    expectedCode: "E_LEASE_MUTATION_OR_DETACH",
    src: `module hero5::bug2;
fn bad(mut buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    lease(buf) {
        buf.push(65u8);
        return buf[0];
    }
}`,
  },
  {
    name: "shared_non_atomic",
    expectedCode: "E_SHARED_NON_ATOMIC_WRITE",
    src: `module hero5::bug3;
fn bad(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() > 0u32) {
    sh[0] = 7u32;
}`,
  },
  {
    name: "transitive_impure",
    expectedCode: "E_TRANSITIVE_IMPURE_CALL",
    src: `module hero5::bug4;
extern "c" fn host_log(x: i32) -> void effect(io);
fn hop(x: i32) -> void effect(pure) { host_log(x); }
fn entry(x: i32) -> void effect(pure) { hop(x); }`,
  },
];

const hero5Verified = [];
for (const tc of HERO5_CASES) {
  const res = compiler.checkJson(tc.src);
  assert.equal(res.ok, false, `Hero 5 case ${tc.name} must fail`);
  const diag = res.report.diagnostics.find((d) => d.code === tc.expectedCode);
  assert.ok(diag, `Hero 5 case ${tc.name} missing ${tc.expectedCode}: ${JSON.stringify(res.report)}`);
  assert.ok(diag.fix_hint && diag.fix_hint.length > 5, `Hero 5 case ${tc.name} missing fix_hint`);
  // Ensure buggy code is also refused by compileWasm inside browser!
  const badWasm = compiler.compileWasm(tc.src);
  assert.equal(badWasm.ok, false, `Hero 5 case ${tc.name} must be rejected by compileWasm`);
  hero5Verified.push({ name: tc.name, code: diag.code, fix_hint: diag.fix_hint });
}

// 5. Adversarial WGSL f64 rejection inside browser compiler
const badWgsl = compiler.compileWgsl(`
module hero5::bad_f64;
@shader(workgroup = 64)
fn bad(inout xs: Slice<f64>) -> void effect(pure) {
    for i in 0..xs.len() { xs[i] = xs[i] + 1.0; }
}
`);
assert.equal(badWgsl.ok, false, "WGSL f64 must fail inside browser compiler");
assert.ok(badWgsl.error.errors.some((e) => e.code === "E_WGSL_UNSUPPORTED_F64"));

// 6. Post-error recovery: compiler remains clean across sequential compilations
const recWasm = compiler.compileWasm("module rec; fn answer() -> i32 effect(pure) { return 42; }");
assert.equal(recWasm.ok, true, "post-error recovery compileWasm failed");
const { instance: recInst } = await WebAssembly.instantiate(recWasm.wasmBytes);
assert.equal(recInst.exports.answer(), 42);

console.log(JSON.stringify({
  status: "ok",
  compiler_version: compiler.version(),
  compiler_wasm_raw_bytes: compilerBytes.length,
  compiler_wasm_gzip_bytes: gzipBytes.length,
  compiler_wasm_gzip_kib: Number((gzipBytes.length / 1024).toFixed(2)),
  user_particles_wasm_bytes: wasmOut.wasmBytes.length,
  user_particles_wgsl_bytes: wgslOut.wgsl.length,
  user_particles_wgsl_bindings: wgslOut.manifest.bindings.length,
  user_particles_vrb2_bytes: vrbOut.vrb2Bytes.length,
  browser_compile_wasm_ms: Number(wasmCompileMs.toFixed(3)),
  browser_compile_wgsl_ms: Number(wgslCompileMs.toFixed(3)),
  user_wasm_run_sim_value: wasmVal,
  user_wasm_run_sim_bits: wasmBitsHex,
  browser_ref_eval_bits: refOut.result.bits_hex,
  native_ref_eval_bits: expectedNativeBits,
  bit_exact_match: true,
  hero5_bugs_caught_in_wasm: hero5Verified.length,
  wgsl_f64_rejected_in_wasm: true,
}));
