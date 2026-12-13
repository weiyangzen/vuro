// SPDX-License-Identifier: Apache-2.0
// Headless Node.js end-to-end verifier for the staged `vurolang.com` Hero 1 playground bundle (`dist/`).
// Proves real in-Wasm compilation, zero-copy Auto-SoA linear memory canvas readout, bit-exact 3-way
// CRC32 parity (Native C11 == Browser Wasm32 == TypedArray SoA JS), live edit reactivity, and <15ms
// Hero 5 static-bug fix_hint rejection right inside `vuro_web_compiler.wasm`.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import zlib from "node:zlib";
import { loadVuroWebCompiler } from "./vuro_web_compiler.mjs";
import {
  createSoaParticles,
  crc32Particles as jsCrc32Particles,
  initParticlesInto as jsInitParticlesInto,
  integrateParticles as jsIntegrateParticles,
  rawFloatColumnsCrc32,
} from "../bench/typedarray_peer.mjs";

const SCRIPT_DIR = path.dirname(new URL(import.meta.url).pathname);
const HERO_DIR = path.resolve(SCRIPT_DIR, "..");
const DIST_DIR = process.argv[2] ? path.resolve(process.argv[2]) : path.join(HERO_DIR, "dist");
const { HERO5_PRESETS } = await import(pathToFileURL(path.join(DIST_DIR, "playground.mjs")).href);

function hex32(u) {
  return "0x" + (u >>> 0).toString(16).padStart(8, "0");
}

// 1. Verify complete deployable static bundle exists in `dist/`
const REQUIRED_BUNDLE_FILES = [
  "index.html",
  "styles.css",
  "playground.mjs",
  "vuro_web_compiler.mjs",
  "typedarray_peer.mjs",
  "vuro_web_compiler.wasm",
  "vuro_web_compiler.wasm.gz",
  "particles_10k.vuro",
  "WHERE_VURO_LOSES.md",
  "hero1_receipt.json",
];
for (const f of REQUIRED_BUNDLE_FILES) {
  const full = path.join(DIST_DIR, f);
  assert.ok(fs.existsSync(full) && fs.statSync(full).size > 0, `missing staged playground asset: ${full}`);
}

const compilerBytes = fs.readFileSync(path.join(DIST_DIR, "vuro_web_compiler.wasm"));
const compilerGz = zlib.gzipSync(compilerBytes, { level: 9 });
assert.ok(compilerBytes.length > 20 * 1024, `compiler wasm looks like stub: ${compilerBytes.length}`);
assert.ok(compilerGz.length < 1536 * 1024, `compiler wasm.gz exceeded 1.5 MiB: ${compilerGz.length}`);

const receipt = JSON.parse(fs.readFileSync(path.join(DIST_DIR, "hero1_receipt.json"), "utf-8"));
const vuroSrc = fs.readFileSync(path.join(DIST_DIR, "particles_10k.vuro"), "utf-8");

// 2. Load real `vuro_web_compiler.wasm` and compile canonical 10,000-particle source
const compiler = await loadVuroWebCompiler(compilerBytes);
assert.equal(compiler.version(), "1.5.0");

const tChk0 = performance.now();
const chk = compiler.checkJson(vuroSrc);
const chkMs = performance.now() - tChk0;
assert.equal(chk.ok, true, "canonical source failed browser checkJson");
assert.equal(chk.report.summary.checked_at_runtime, 0);

const ir = compiler.verifyIrJson(vuroSrc);
assert.equal(ir.ok, true);
assert.equal(ir.report.anti_cartesian_verified, true);
assert.ok(ir.report.structs.some((s) => s.name === "Particle" && s.soa_columns.length === 7));

const tWasm0 = performance.now();
const wasmOut = compiler.compileWasm(vuroSrc);
const wasmMs = performance.now() - tWasm0;
assert.equal(wasmOut.ok, true);
assert.ok(wasmOut.wasmBytes.length > 256 && wasmOut.wasmBytes.length <= 10 * 1024);
assert.ok(wasmMs < 50, `browser compileWasm exceeded 50ms: ${wasmMs.toFixed(2)}ms`);

const wgslOut = compiler.compileWgsl(vuroSrc);
assert.equal(wgslOut.ok, true);
assert.ok(wgslOut.wgsl.includes("@compute @workgroup_size(64, 1, 1)"));
assert.equal(wgslOut.manifest.bindings.length, 8);

const dtsOut = compiler.compileDts(vuroSrc);
assert.equal(dtsOut.ok, true);
assert.ok(dtsOut.dts.includes("integrate_particles") && dtsOut.dts.includes("crc32_particles"));

// 3. Drive 64 interactive frames identically to the browser canvas loop & verify 3-way bit-exact CRC32
const { instance } = await WebAssembly.instantiate(wasmOut.wasmBytes);
instance.exports.vuro_reset();
const tblPtr = instance.exports.init_particles(10000);
const jsPs = createSoaParticles(10000);
jsInitParticlesInto(jsPs, 10000);

for (let frame = 0; frame < 64; frame++) {
  instance.exports.integrate_particles(tblPtr, 0.015625, 0.015625);
  jsIntegrateParticles(jsPs, 0.015625, 0.015625);
}

const wasmCrc = instance.exports.crc32_particles(tblPtr) >>> 0;
const jsCrc = jsCrc32Particles(jsPs) >>> 0;
const nativeGolden = receipt.parity.golden_crc32_hex;
assert.equal(hex32(wasmCrc), hex32(jsCrc), "Browser Wasm32 vs TypedArray JS frame-loop CRC32 mismatch");
assert.equal(hex32(wasmCrc), nativeGolden, "Browser Wasm32 vs Native C11 golden CRC32 mismatch");

// Verify zero-copy Auto-SoA linear memory readout matches TypedArray JS byte-for-byte
const mem = instance.exports.memory.buffer;
const hdr = new Uint32Array(mem, tblPtr, 9);
assert.equal(hdr[0], 10000, "Table<Particle>.len header must equal 10000");
const wasmColsCrc = rawFloatColumnsCrc32(
  new Float32Array(mem, hdr[2], 10000),
  new Float32Array(mem, hdr[3], 10000),
  new Float32Array(mem, hdr[4], 10000),
  new Float32Array(mem, hdr[5], 10000),
);
const jsColsCrc = rawFloatColumnsCrc32(jsPs.posX, jsPs.posY, jsPs.posZ, jsPs.velX);
assert.equal(hex32(wasmColsCrc), hex32(jsColsCrc), "Zero-copy Wasm linear memory SoA columns diverged from JS");
assert.equal(hex32(wasmColsCrc), receipt.parity.raw_f32_columns_crc32_hex);

// 4. Prove live-edit reactivity (non-hardcoded): tweak drag constant -> recompile in Wasm -> different valid CRC32
const editedSrc = vuroSrc.replace("0.015625f32, 0.015625f32", "0.015625f32, 0.03125f32");
assert.notEqual(editedSrc, vuroSrc);
const editedWasm = compiler.compileWasm(editedSrc);
assert.equal(editedWasm.ok, true);
const { instance: editInst } = await WebAssembly.instantiate(editedWasm.wasmBytes);
const editedCrc = editInst.exports.run_bench_10k() >>> 0;
assert.notEqual(editedCrc, wasmCrc, "Edited .vuro must produce a distinct live CRC32 (proves non-hardcoded)");

// 5. Verify all 4 Hero 5 static-bug toggles inside `vuro_web_compiler.wasm` (<15ms, fix_hint, compile refused)
const hero5Summary = [];
for (const [key, preset] of Object.entries(HERO5_PRESETS)) {
  const t0 = performance.now();
  const res = compiler.checkJson(preset.source);
  const dt = performance.now() - t0;
  assert.equal(res.ok, false, `Hero 5 preset ${key} must fail checkJson`);
  assert.ok(dt < 15.0, `Hero 5 preset ${key} check took ${dt.toFixed(2)} ms (>= 15 ms)`);
  const diag = res.report.diagnostics.find((d) => d.code === preset.expectedCode);
  assert.ok(diag && diag.fix_hint && diag.fix_hint.length > 5, `Hero 5 preset ${key} missing ${preset.expectedCode} fix_hint`);
  assert.equal(compiler.compileWasm(preset.source).ok, false, `Hero 5 preset ${key} must be refused by compileWasm`);
  hero5Summary.push({ key, code: diag.code, check_ms: Number(dt.toFixed(3)) });
}

console.log(
  JSON.stringify({
    status: "ok",
    dist_dir: DIST_DIR,
    compiler_wasm_raw_bytes: compilerBytes.length,
    compiler_wasm_gzip9_kib: Number((compilerGz.length / 1024).toFixed(2)),
    kernel_wasm_bytes: wasmOut.wasmBytes.length,
    browser_check_ms: Number(chkMs.toFixed(3)),
    browser_compile_wasm_ms: Number(wasmMs.toFixed(3)),
    frame64_crc32_hex: hex32(wasmCrc),
    native_c11_golden_hex: nativeGolden,
    raw_160kb_f32_columns_crc32_hex: hex32(wasmColsCrc),
    edited_live_crc32_hex: hex32(editedCrc),
    live_edit_reactive: true,
    hero5_toggles_verified: hero5Summary,
  }),
);
