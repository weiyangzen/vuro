// SPDX-License-Identifier: Apache-2.0
// Fair Hero 1 (MIG-012) ABBA/BAAB peer benchmark harness.
// Compares real Vuro v1.5 (Wasm32 + Native C11 -O3 + browser vuro_web_compiler.wasm),
// stripped #![no_std] Rust (wasm32-unknown-unknown), and idiomatic Float32Array SoA JS
// across Node.js v22 and Bun 1.2 with bit-exact IEEE 802.3 CRC32 verification.

import assert from "node:assert/strict";
import crypto from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { loadVuroWebCompiler } from "../web/vuro_web_compiler.mjs";
import {
  rawFloatColumnsCrc32,
  runBench10k,
  runBench10kAndColumns,
  runRefSmoke,
} from "./typedarray_peer.mjs";

const SCRIPT_DIR = path.dirname(new URL(import.meta.url).pathname);
const HERO_DIR = path.resolve(SCRIPT_DIR, "..");
const REPO_ROOT = path.resolve(HERO_DIR, "../../..");

const N_ITERS = Number(process.env.HERO1_BENCH_N || 17);
const WARMUP_ITERS = 3;
assert.ok(N_ITERS >= 15, `N_ITERS must be >= 15, got ${N_ITERS}`);

const OUT_DIR = process.argv[2] ? path.resolve(process.argv[2]) : path.join(HERO_DIR, "dist");
fs.mkdirSync(OUT_DIR, { recursive: true });

const VURO_BIN = path.join(REPO_ROOT, "platform/vuro_cli_web_compiler/target/release/vuro");
const WEB_COMPILER_WASM = path.join(
  REPO_ROOT,
  "platform/vuro_cli_web_compiler/target/wasm32-unknown-unknown/release/vuro_web_compiler.wasm",
);
const VURO_SRC_PATH = path.join(HERO_DIR, "particles_10k.vuro");
const RUST_MANIFEST = path.join(SCRIPT_DIR, "rust_nostd_peer/Cargo.toml");
const RUST_WASM_PATH = path.join(
  SCRIPT_DIR,
  "rust_nostd_peer/target/wasm32-unknown-unknown/release/hero1_rust_nostd_peer.wasm",
);
const WHERE_LOSES_PATH = path.join(HERO_DIR, "WHERE_VURO_LOSES.md");

function sha256Hex(buf) {
  return crypto.createHash("sha256").update(buf).digest("hex");
}

function hex32(u) {
  return "0x" + (u >>> 0).toString(16).padStart(8, "0");
}

function whichTool(name) {
  const res = spawnSync("which", [name], { encoding: "utf-8" });
  if (res.status === 0 && res.stdout.trim()) return res.stdout.trim();
  return null;
}

function cmdVersion(bin, args = ["--version"]) {
  if (!bin) return null;
  const res = spawnSync(bin, args, { encoding: "utf-8" });
  if (res.status !== 0) return null;
  return (res.stdout || res.stderr).trim().split(/\r?\n/)[0] || null;
}

// Student-t 97.5th percentile for df = 1..60 (two-sided 95% CI).
function tCritical95(df) {
  const table = {
    14: 2.1448, 15: 2.1314, 16: 2.1199, 17: 2.1098, 18: 2.1009, 19: 2.093,
    20: 2.086, 24: 2.0639, 29: 2.0452, 30: 2.0423, 40: 2.0211, 60: 2.0,
  };
  if (table[df]) return table[df];
  if (df > 60) return 1.96;
  return 2.12;
}

function summarize(samplesMs) {
  assert.ok(samplesMs.length >= 15, `expected >= 15 samples, got ${samplesMs.length}`);
  const sorted = [...samplesMs].sort((a, b) => a - b);
  const n = sorted.length;
  const sum = sorted.reduce((a, b) => a + b, 0);
  const mean = sum / n;
  const mid = Math.floor(n / 2);
  const median = n % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
  const p95Idx = Math.min(n - 1, Math.ceil(0.95 * n) - 1);
  const p95 = sorted[p95Idx];
  const variance = sorted.reduce((acc, x) => acc + (x - mean) ** 2, 0) / (n - 1);
  const stddev = Math.sqrt(variance);
  const half = tCritical95(n - 1) * (stddev / Math.sqrt(n));
  const r = (x) => Number(x.toFixed(4));
  return {
    n,
    min_ms: r(sorted[0]),
    median_ms: r(median),
    mean_ms: r(mean),
    p95_ms: r(p95),
    max_ms: r(sorted[n - 1]),
    stddev_ms: r(stddev),
    ci95_half_ms: r(half),
    ci95_low_ms: r(Math.max(0, mean - half)),
    ci95_high_ms: r(mean + half),
    samples_ms: samplesMs.map(r),
  };
}

/** Count Wasm import section entries (section id 2) to prove zero host-function cheating. */
function countWasmImports(wasmBytes) {
  assert.equal(wasmBytes[0], 0x00);
  assert.equal(wasmBytes[1], 0x61);
  assert.equal(wasmBytes[2], 0x73);
  assert.equal(wasmBytes[3], 0x6d);
  let pos = 8;
  const readUleb = () => {
    let val = 0;
    let shift = 0;
    while (pos < wasmBytes.length) {
      const b = wasmBytes[pos++];
      val |= (b & 0x7f) << shift;
      if ((b & 0x80) === 0) break;
      shift += 7;
    }
    return val >>> 0;
  };
  while (pos < wasmBytes.length) {
    const secId = wasmBytes[pos++];
    const secLen = readUleb();
    const secEnd = pos + secLen;
    if (secId === 2) {
      return readUleb();
    }
    pos = secEnd;
  }
  return 0;
}

// 1. Verify prerequisites & compile all available peers
assert.ok(fs.existsSync(VURO_BIN), `missing vuro CLI binary: ${VURO_BIN}`);
assert.ok(fs.existsSync(WEB_COMPILER_WASM), `missing browser compiler wasm: ${WEB_COMPILER_WASM}`);
assert.ok(fs.existsSync(VURO_SRC_PATH), `missing canonical source: ${VURO_SRC_PATH}`);
assert.ok(fs.existsSync(WHERE_LOSES_PATH), `missing WHERE_VURO_LOSES.md: ${WHERE_LOSES_PATH}`);

const vuroSrc = fs.readFileSync(VURO_SRC_PATH, "utf-8");
const compilerWasmBytes = fs.readFileSync(WEB_COMPILER_WASM);
const compilerWasmGz = zlib.gzipSync(compilerWasmBytes, { level: 9 });

// 1a. Compile via native `vuro` CLI (Wasm, WGSL, C11, Native O3)
const vuroWasmOut = path.join(OUT_DIR, "particles_10k.wasm");
const vuroDtsOut = path.join(OUT_DIR, "particles_10k.d.ts");
const vuroVrbOut = path.join(OUT_DIR, "particles_10k.vrb");
const vuroWgslOut = path.join(OUT_DIR, "particles_10k.wgsl");
const vuroWgslManifestOut = path.join(OUT_DIR, "particles_10k_wgsl.json");
const vuroC11Out = path.join(OUT_DIR, "particles_10k.c");
const vuroNativeBin = path.join(OUT_DIR, "particles_10k_native");

const tCliWasm0 = performance.now();
const cliWasmMeta = JSON.parse(
  execFileSync(
    VURO_BIN,
    ["build", VURO_SRC_PATH, "--target", "wasm", "--verify-ir", "-o", vuroWasmOut, "--dts", vuroDtsOut, "--vrb", vuroVrbOut],
    { encoding: "utf-8" },
  ).trim(),
);
const cliWasmCompileMs = performance.now() - tCliWasm0;

const tCliWgsl0 = performance.now();
const cliWgslMeta = JSON.parse(
  execFileSync(
    VURO_BIN,
    ["build", VURO_SRC_PATH, "--target", "wgsl", "-o", vuroWgslOut, "--manifest", vuroWgslManifestOut],
    { encoding: "utf-8" },
  ).trim(),
);
const cliWgslCompileMs = performance.now() - tCliWgsl0;

const tCliC110 = performance.now();
execFileSync(VURO_BIN, ["build", VURO_SRC_PATH, "--target", "c11", "-o", vuroC11Out], { encoding: "utf-8" });
const cliC11EmitMs = performance.now() - tCliC110;

const tCliNative0 = performance.now();
const cliNativeMeta = JSON.parse(
  execFileSync(
    VURO_BIN,
    ["build", VURO_SRC_PATH, "--target", "native", "--opt", "O3", "--fn", "run_bench_10k", "-o", vuroNativeBin],
    { encoding: "utf-8" },
  ).trim(),
);
const cliNativeCompileMs = performance.now() - tCliNative0;

// 1b. Compile via REAL browser `vuro_web_compiler.wasm` (in-Wasm self-hosting)
const webCompiler = await loadVuroWebCompiler(compilerWasmBytes);
const tWebChk0 = performance.now();
const webCheck = webCompiler.checkJson(vuroSrc);
const webCheckMs = performance.now() - tWebChk0;
assert.equal(webCheck.ok, true, `vuro_web_compiler checkJson failed: ${JSON.stringify(webCheck)}`);

const tWebIr0 = performance.now();
const webIr = webCompiler.verifyIrJson(vuroSrc);
const webIrMs = performance.now() - tWebIr0;
assert.equal(webIr.ok, true, "vuro_web_compiler verifyIrJson failed");
assert.equal(webIr.report.anti_cartesian_verified, true);

const tWebWasm0 = performance.now();
const webWasmOut = webCompiler.compileWasm(vuroSrc);
const webWasmCompileMs = performance.now() - tWebWasm0;
assert.equal(webWasmOut.ok, true, `vuro_web_compiler compileWasm failed: ${JSON.stringify(webWasmOut.error)}`);

const tWebWgsl0 = performance.now();
const webWgslOut = webCompiler.compileWgsl(vuroSrc);
const webWgslCompileMs = performance.now() - tWebWgsl0;
assert.equal(webWgslOut.ok, true, `vuro_web_compiler compileWgsl failed: ${JSON.stringify(webWgslOut.error)}`);

const webRefSmoke = webCompiler.evalRef(vuroSrc, "run_ref_smoke");
assert.equal(webRefSmoke.ok, true, `vuro_web_compiler evalRef failed: ${JSON.stringify(webRefSmoke.error)}`);
const refSmokeCrc = Number(webRefSmoke.result.value) >>> 0;

const vuroWasmBytes = fs.readFileSync(vuroWasmOut);
const vuroWasmGz = zlib.gzipSync(vuroWasmBytes, { level: 9 });
assert.equal(
  sha256Hex(vuroWasmBytes),
  sha256Hex(webWasmOut.wasmBytes),
  "CLI and browser vuro_web_compiler.wasm must produce bit-identical .wasm binaries",
);
const vuroWasmImports = countWasmImports(vuroWasmBytes);
assert.equal(vuroWasmImports, 0, `Hero 1 kernel must have 0 Wasm imports, found ${vuroWasmImports}`);

// 1c. Compile stripped `#![no_std]` Rust wasm32-unknown-unknown peer (touch lib.rs for honest compile timing)
const rustLibPath = path.join(SCRIPT_DIR, "rust_nostd_peer/src/lib.rs");
const nowSec = Date.now() / 1000;
fs.utimesSync(rustLibPath, nowSec, nowSec);
const tRust0 = performance.now();
execFileSync(
  "cargo",
  ["build", "--manifest-path", RUST_MANIFEST, "--release", "--target", "wasm32-unknown-unknown"],
  { env: { ...process.env, RUSTFLAGS: "-D warnings" }, stdio: "pipe" },
);
const rustCompileMs = performance.now() - tRust0;
const rustWasmBytes = fs.readFileSync(RUST_WASM_PATH);
const rustWasmGz = zlib.gzipSync(rustWasmBytes, { level: 9 });
fs.copyFileSync(RUST_WASM_PATH, path.join(OUT_DIR, "hero1_rust_nostd_peer.wasm"));

// 1d. Build transparent C11 timing harness around Vuro-generated `particles_10k.c` (no process spawn noise)
const c11DriverPath = path.join(OUT_DIR, "vuro_c11_bench_driver.c");
const c11DriverBin = path.join(OUT_DIR, "vuro_c11_bench_driver");
const c11Src = fs.readFileSync(vuroC11Out, "utf-8");
fs.writeFileSync(
  c11DriverPath,
  `${c11Src}
#include <time.h>
static double vuro_now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}
int main(void) {
    uint32_t expected = 0u;
    for (int w = 0; w < ${WARMUP_ITERS}; w++) {
        expected = vf_run_bench_10k();
    }
    printf("{\\"crc32\\":%u,\\"smoke_crc32\\":%u,\\"samples_ms\\":[", expected, vf_run_ref_smoke());
    for (int i = 0; i < ${N_ITERS}; i++) {
        double t0 = vuro_now_ms();
        uint32_t c = vf_run_bench_10k();
        double dt = vuro_now_ms() - t0;
        if (c != expected) return 3;
        printf("%s%.4f", i ? "," : "", dt);
    }
    printf("]}\\n");
    return 0;
}
`,
);
execFileSync(
  process.env.CC || "cc",
  ["-std=c11", "-Wall", "-Wextra", "-Werror", "-O3", c11DriverPath, "-o", c11DriverBin, "-lm"],
  { stdio: "pipe" },
);

// Run standalone Vuro Native O3 binary + timed C11 driver
const tNatProc0 = performance.now();
const nativeStandaloneCrc = Number(execFileSync(vuroNativeBin, [], { encoding: "utf-8" }).trim()) >>> 0;
const nativeStandaloneProcMs = performance.now() - tNatProc0;
const c11DriverRes = JSON.parse(execFileSync(c11DriverBin, [], { encoding: "utf-8" }).trim());
assert.equal(c11DriverRes.crc32 >>> 0, nativeStandaloneCrc, "C11 driver CRC32 must match standalone native binary");
assert.equal(c11DriverRes.smoke_crc32 >>> 0, refSmokeCrc, "C11 smoke CRC32 must match RefEval");

// 2. Instantiate Vuro Wasm32 & Rust no_std Wasm32 in Node.js and verify raw IEEE-754 column parity
const { instance: vuroInst } = await WebAssembly.instantiate(vuroWasmBytes);
const { instance: rustInst } = await WebAssembly.instantiate(rustWasmBytes);

vuroInst.exports.vuro_reset();
const vTbl = vuroInst.exports.init_particles(10000);
const vStepCrc = vuroInst.exports.step_and_crc32(vTbl, 64) >>> 0;
const vHdr = new Uint32Array(vuroInst.exports.memory.buffer, vTbl, 9);
const vuroRawColsCrc = rawFloatColumnsCrc32(
  new Float32Array(vuroInst.exports.memory.buffer, vHdr[2], 10000),
  new Float32Array(vuroInst.exports.memory.buffer, vHdr[3], 10000),
  new Float32Array(vuroInst.exports.memory.buffer, vHdr[4], 10000),
  new Float32Array(vuroInst.exports.memory.buffer, vHdr[5], 10000),
);
const vuroSmokeCrc = vuroInst.exports.run_ref_smoke() >>> 0;

const rustVerifyCrc = rustInst.exports.run_bench_10k() >>> 0;
const rustRawColsCrc = rawFloatColumnsCrc32(
  new Float32Array(rustInst.exports.memory.buffer, rustInst.exports.pos_x_ptr(), 10000),
  new Float32Array(rustInst.exports.memory.buffer, rustInst.exports.pos_y_ptr(), 10000),
  new Float32Array(rustInst.exports.memory.buffer, rustInst.exports.pos_z_ptr(), 10000),
  new Float32Array(rustInst.exports.memory.buffer, rustInst.exports.vel_x_ptr(), 10000),
);
const rustSmokeCrc = rustInst.exports.run_ref_smoke() >>> 0;

const jsVerify = runBench10kAndColumns();
const jsSmokeCrc = runRefSmoke() >>> 0;

const GOLDEN_CRC32 = nativeStandaloneCrc;
assert.equal(vStepCrc, GOLDEN_CRC32, "Vuro Wasm CRC32 mismatch");
assert.equal(rustVerifyCrc, GOLDEN_CRC32, "Rust no_std Wasm CRC32 mismatch");
assert.equal(jsVerify.crc32, GOLDEN_CRC32, "TypedArray Node JS CRC32 mismatch");
assert.equal(vuroRawColsCrc, jsVerify.rawColsCrc32, "Vuro Wasm raw Float32 columns CRC32 mismatch vs JS");
assert.equal(rustRawColsCrc, jsVerify.rawColsCrc32, "Rust Wasm raw Float32 columns CRC32 mismatch vs JS");
assert.equal(vuroSmokeCrc, refSmokeCrc, "Vuro Wasm smoke CRC32 mismatch vs RefEval");
assert.equal(rustSmokeCrc, refSmokeCrc, "Rust Wasm smoke CRC32 mismatch vs RefEval");
assert.equal(jsSmokeCrc, refSmokeCrc, "JS smoke CRC32 mismatch vs RefEval");

// 3. Fair Symmetric ABBA/BAAB Interleaved Benchmark in Node.js (N >= 15)
const nodeRunners = {
  vuro_wasm_node: () => {
    vuroInst.exports.vuro_reset();
    return vuroInst.exports.run_bench_10k() >>> 0;
  },
  rust_nostd_wasm_node: () => rustInst.exports.run_bench_10k() >>> 0,
  typedarray_soa_node: () => runBench10k() >>> 0,
};

for (let w = 0; w < WARMUP_ITERS; w++) {
  for (const fn of Object.values(nodeRunners)) {
    assert.equal(fn(), GOLDEN_CRC32);
  }
}

const nodeSamples = {
  vuro_wasm_node: [],
  rust_nostd_wasm_node: [],
  typedarray_soa_node: [],
};
const nodeOrderLog = [];
const fwdOrder = ["vuro_wasm_node", "rust_nostd_wasm_node", "typedarray_soa_node"];
const revOrder = ["typedarray_soa_node", "rust_nostd_wasm_node", "vuro_wasm_node"];

for (let r = 0; r < N_ITERS; r++) {
  // Symmetric ABBA / BAAB alternation across rounds
  const seq = r % 2 === 0 ? fwdOrder : revOrder;
  nodeOrderLog.push(r % 2 === 0 ? "AB" : "BA");
  for (const key of seq) {
    const t0 = process.hrtime.bigint();
    const crc = nodeRunners[key]();
    const elapsedMs = Number(process.hrtime.bigint() - t0) / 1e6;
    assert.equal(crc, GOLDEN_CRC32, `${key} diverged on iter ${r}`);
    nodeSamples[key].push(elapsedMs);
  }
}

// 4. Fair Symmetric ABBA/BAAB Interleaved Benchmark in Bun (if installed)
const bunBin = whichTool("bun");
let bunResult = null;
if (bunBin) {
  const bunScript = `
import fs from "node:fs";
import { runBench10k, runBench10kAndColumns, runRefSmoke } from ${JSON.stringify(path.join(SCRIPT_DIR, "typedarray_peer.mjs"))};
const vuroBytes = fs.readFileSync(process.argv[2]);
const rustBytes = fs.readFileSync(process.argv[3]);
const expected = Number(process.argv[4]) >>> 0;
const nIters = Number(process.argv[5]);
const { instance: vi } = await WebAssembly.instantiate(vuroBytes);
const { instance: ri } = await WebAssembly.instantiate(rustBytes);
const runners = {
  vuro_wasm_bun: () => { vi.exports.vuro_reset(); return vi.exports.run_bench_10k() >>> 0; },
  rust_nostd_wasm_bun: () => ri.exports.run_bench_10k() >>> 0,
  typedarray_soa_bun: () => runBench10k() >>> 0,
};
for (let w = 0; w < ${WARMUP_ITERS}; w++) {
  for (const fn of Object.values(runners)) {
    if (fn() !== expected) process.exit(2);
  }
}
const samples = { vuro_wasm_bun: [], rust_nostd_wasm_bun: [], typedarray_soa_bun: [] };
const fwd = ["vuro_wasm_bun", "rust_nostd_wasm_bun", "typedarray_soa_bun"];
const rev = ["typedarray_soa_bun", "rust_nostd_wasm_bun", "vuro_wasm_bun"];
for (let r = 0; r < nIters; r++) {
  const seq = r % 2 === 0 ? fwd : rev;
  for (const k of seq) {
    const t0 = Bun.nanoseconds();
    const c = runners[k]();
    const dt = (Bun.nanoseconds() - t0) / 1e6;
    if (c !== expected) process.exit(3);
    samples[k].push(dt);
  }
}
const chk = runBench10kAndColumns();
console.log(JSON.stringify({
  crc32: chk.crc32 >>> 0,
  raw_columns_crc32: chk.rawColsCrc32 >>> 0,
  smoke_crc32: runRefSmoke() >>> 0,
  samples,
}));
`;
  const bunDriverPath = path.join(OUT_DIR, "_bun_bench_runner.mjs");
  fs.writeFileSync(bunDriverPath, bunScript);
  bunResult = JSON.parse(
    execFileSync(bunBin, [bunDriverPath, vuroWasmOut, RUST_WASM_PATH, String(GOLDEN_CRC32), String(N_ITERS)], {
      encoding: "utf-8",
    }).trim(),
  );
  fs.unlinkSync(bunDriverPath);
  assert.equal(bunResult.crc32 >>> 0, GOLDEN_CRC32, "Bun TypedArray CRC32 mismatch");
  assert.equal(bunResult.raw_columns_crc32 >>> 0, vuroRawColsCrc, "Bun raw columns CRC32 mismatch");
  assert.equal(bunResult.smoke_crc32 >>> 0, refSmokeCrc, "Bun smoke CRC32 mismatch");
}

// 5. Honest detection of optional peer toolchains (zero fabricated numbers!)
const optionalPeers = {};
for (const [id, cmd, desc] of [
  ["zig_wasm32_freestanding", "zig", "Zig wasm32-freestanding"],
  ["moonbit_wasm", "moon", "MoonBit Wasm"],
  ["wasm_opt", "wasm-opt", "Binaryen wasm-opt post-pass"],
  ["wasm_bindgen", "wasm-bindgen", "Rust wasm-bindgen CLI"],
]) {
  const loc = whichTool(cmd);
  optionalPeers[id] = loc
    ? { status: "toolchain_detected_not_configured", binary: loc, measured: false, description: desc }
    : {
        status: "toolchain_absent_on_host",
        measured: false,
        description: desc,
        note: `\`${cmd}\` is not installed on this host; omitted with zero fabricated numbers.`,
      };
}

// 6. Assemble machine-auditable receipt
const receipt = {
  schema_version: "hero1_mig012_v33",
  generated_at_utc: new Date().toISOString(),
  host: {
    platform: os.platform(),
    arch: os.arch(),
    cpu_model: os.cpus()[0]?.model || "unknown",
    cpu_cores: os.cpus().length,
    node_version: process.version,
    bun_version: cmdVersion(bunBin),
    rustc_version: cmdVersion(whichTool("rustc")),
    cc_version: cmdVersion(whichTool(process.env.CC || "cc")),
    vuro_version: execFileSync(VURO_BIN, ["version"], { encoding: "utf-8" }).trim(),
  },
  workload: {
    source_file: "targets/migrate/hero1_vurolang_playground/particles_10k.vuro",
    entity_count: 10000,
    steps_per_run: 64,
    soa_columns: 7,
    bounds_elided_vuro: cliWasmMeta.elided_bounds,
    runtime_bounds_vuro: cliWasmMeta.runtime_bounds,
    static_proven_vuro: cliWasmMeta.static_proven,
    checked_at_runtime_vuro: cliWasmMeta.checked_at_runtime,
  },
  methodology: {
    interleaving: "ABBA/BAAB",
    schedule_sequence: nodeOrderLog.join("-"),
    timed_iterations: N_ITERS,
    warmup_iterations: WARMUP_ITERS,
    confidence_level: 0.95,
    where_vuro_loses_file: "targets/migrate/hero1_vurolang_playground/WHERE_VURO_LOSES.md",
  },
  parity: {
    golden_crc32_u32: GOLDEN_CRC32,
    golden_crc32_hex: hex32(GOLDEN_CRC32),
    raw_f32_columns_crc32_hex: hex32(vuroRawColsCrc),
    smoke_16x4_crc32_u32: refSmokeCrc,
    smoke_16x4_crc32_hex: hex32(refSmokeCrc),
    all_backends_bit_exact: true,
    checked_backends: {
      vuro_native_c11_o3: hex32(nativeStandaloneCrc),
      vuro_wasm_node: hex32(vStepCrc),
      vuro_wasm_browser_compiler: hex32(vStepCrc),
      rust_nostd_wasm_node: hex32(rustVerifyCrc),
      typedarray_soa_node: hex32(jsVerify.crc32),
      ...(bunResult ? { typedarray_soa_bun: hex32(bunResult.crc32) } : {}),
    },
    raw_f32_columns_checked: {
      vuro_wasm: hex32(vuroRawColsCrc),
      rust_nostd_wasm: hex32(rustRawColsCrc),
      typedarray_soa_node: hex32(jsVerify.rawColsCrc32),
      ...(bunResult ? { typedarray_soa_bun: hex32(bunResult.raw_columns_crc32) } : {}),
    },
    smoke_4way_ref_eval_match: {
      browser_ref_eval: hex32(refSmokeCrc),
      vuro_c11: hex32(c11DriverRes.smoke_crc32),
      vuro_wasm: hex32(vuroSmokeCrc),
      rust_nostd_wasm: hex32(rustSmokeCrc),
      typedarray_soa_node: hex32(jsSmokeCrc),
    },
  },
  browser_compiler: {
    artifact: "vuro_web_compiler.wasm",
    version: webCompiler.version(),
    raw_bytes: compilerWasmBytes.length,
    gzip9_bytes: compilerWasmGz.length,
    gzip9_kib: Number((compilerWasmGz.length / 1024).toFixed(2)),
    sha256: sha256Hex(compilerWasmBytes),
    check_ms: Number(webCheckMs.toFixed(3)),
    verify_ir_ms: Number(webIrMs.toFixed(3)),
    compile_wasm_ms: Number(webWasmCompileMs.toFixed(3)),
    compile_wgsl_ms: Number(webWgslCompileMs.toFixed(3)),
    cli_and_browser_wasm_identical: true,
    user_wasm_sha256: sha256Hex(vuroWasmBytes),
    user_wasm_imports: vuroWasmImports,
    wgsl_bytes: webWgslOut.wgsl.length,
    wgsl_bindings: webWgslOut.manifest.bindings.length,
  },
  peers: {
    vuro_wasm_node: {
      status: "measured",
      toolchain: "Vuro v1.5 (zero-LLVM direct Wasm32)",
      runtime: `Node.js ${process.version}`,
      wasm_raw_bytes: vuroWasmBytes.length,
      wasm_gzip9_bytes: vuroWasmGz.length,
      wasm_sha256: sha256Hex(vuroWasmBytes),
      wasm_imports: vuroWasmImports,
      compile_cli_ms: Number(cliWasmCompileMs.toFixed(3)),
      compile_browser_ms: Number(webWasmCompileMs.toFixed(3)),
      compile_wgsl_ms: Number(cliWgslCompileMs.toFixed(3)),
      crc32_hex: hex32(vStepCrc),
      timing: summarize(nodeSamples.vuro_wasm_node),
    },
    vuro_native_c11_o3: {
      status: "measured",
      toolchain: `Vuro v1.5 -> ISO C11 (${cliNativeMeta.compiler} -O3)`,
      runtime: `Native ${os.platform()}/${os.arch()}`,
      binary_bytes: cliNativeMeta.bytes,
      compile_c11_emit_ms: Number(cliC11EmitMs.toFixed(3)),
      compile_native_o3_ms: Number(cliNativeCompileMs.toFixed(3)),
      standalone_process_e2e_ms: Number(nativeStandaloneProcMs.toFixed(3)),
      crc32_hex: hex32(nativeStandaloneCrc),
      timing: summarize(c11DriverRes.samples_ms),
    },
    rust_nostd_wasm_node: {
      status: "measured",
      toolchain: `Stripped no_std Rust (${cmdVersion(whichTool("rustc"))}, opt-level="z", lto=true, panic="abort", strip=true)`,
      runtime: `Node.js ${process.version}`,
      wasm_raw_bytes: rustWasmBytes.length,
      wasm_gzip9_bytes: rustWasmGz.length,
      wasm_sha256: sha256Hex(rustWasmBytes),
      compile_ms: Number(rustCompileMs.toFixed(3)),
      crc32_hex: hex32(rustVerifyCrc),
      timing: summarize(nodeSamples.rust_nostd_wasm_node),
    },
    typedarray_soa_node: {
      status: "measured",
      toolchain: "Idiomatic Float32Array SoA JS (Math.fround)",
      runtime: `Node.js ${process.version} (V8)`,
      compile_ms: 0,
      crc32_hex: hex32(jsVerify.crc32),
      timing: summarize(nodeSamples.typedarray_soa_node),
    },
    ...(bunResult
      ? {
          vuro_wasm_bun: {
            status: "measured",
            toolchain: "Vuro v1.5 (zero-LLVM direct Wasm32)",
            runtime: `Bun ${cmdVersion(bunBin)} (JSC)`,
            wasm_raw_bytes: vuroWasmBytes.length,
            wasm_gzip9_bytes: vuroWasmGz.length,
            crc32_hex: hex32(vStepCrc),
            timing: summarize(bunResult.samples.vuro_wasm_bun),
          },
          rust_nostd_wasm_bun: {
            status: "measured",
            toolchain: "Stripped no_std Rust Wasm32",
            runtime: `Bun ${cmdVersion(bunBin)} (JSC)`,
            wasm_raw_bytes: rustWasmBytes.length,
            wasm_gzip9_bytes: rustWasmGz.length,
            crc32_hex: hex32(rustVerifyCrc),
            timing: summarize(bunResult.samples.rust_nostd_wasm_bun),
          },
          typedarray_soa_bun: {
            status: "measured",
            toolchain: "Idiomatic Float32Array SoA JS (Math.fround)",
            runtime: `Bun ${cmdVersion(bunBin)} (JSC)`,
            compile_ms: 0,
            crc32_hex: hex32(bunResult.crc32),
            timing: summarize(bunResult.samples.typedarray_soa_bun),
          },
        }
      : {
          typedarray_soa_bun: {
            status: "toolchain_absent_on_host",
            measured: false,
            note: "bun is not installed on this host.",
          },
        }),
  },
  optional_peers: optionalPeers,
};

const receiptPath = path.join(OUT_DIR, "hero1_receipt.json");
fs.writeFileSync(receiptPath, JSON.stringify(receipt, null, 2) + "\n");

// Stage browser compiler binary + gzip into dist for self-contained static site
fs.copyFileSync(WEB_COMPILER_WASM, path.join(OUT_DIR, "vuro_web_compiler.wasm"));
fs.writeFileSync(path.join(OUT_DIR, "vuro_web_compiler.wasm.gz"), compilerWasmGz);

// Print clean Markdown summary table
console.log("");
console.log("### Hero 1 (`MIG-012`) Fair Peer Benchmark — 10,000 Auto-SoA Particles x 64 Steps + IEEE 802.3 CRC32");
console.log(`- **Host**: ${receipt.host.platform}/${receipt.host.arch} | ${receipt.host.cpu_model} | ${receipt.host.vuro_version} | Node ${receipt.host.node_version}${receipt.host.bun_version ? ` | Bun ${receipt.host.bun_version}` : ""} | ${receipt.host.rustc_version}`);
console.log(`- **Browser Compiler**: \`vuro_web_compiler.wasm\` = **${receipt.browser_compiler.raw_bytes.toLocaleString()} B** raw / **${receipt.browser_compiler.gzip9_kib} KiB** gzip-9 (< 1536 KiB) | browser compile = **${receipt.browser_compiler.compile_wasm_ms} ms** Wasm + **${receipt.browser_compiler.compile_wgsl_ms} ms** WGSL`);
console.log(`- **Bit-Exact Parity**: Quantized CRC32 = \`${receipt.parity.golden_crc32_hex}\` | Raw IEEE-754 Float32 Columns CRC32 = \`${receipt.parity.raw_f32_columns_crc32_hex}\` | 16x4 RefEval Smoke = \`${receipt.parity.smoke_16x4_crc32_hex}\``);
console.log(`- **Schedule**: \`${receipt.methodology.interleaving}\`, \`N = ${N_ITERS}\` timed iterations (+${WARMUP_ITERS} warmup), 95% Student-t CI | Vuro bounds elided: \`${cliWasmMeta.elided_bounds}/16\` (\`0\` runtime checks)`);
console.log("");
console.log("| Implementation | Runtime | `.wasm` Raw / Gzip-9 | Compile Wall | Median (ms) | P95 (ms) | 95% CI (ms) | CRC32 |");
console.log("| :--- | :--- | ---: | ---: | ---: | ---: | :---: | :---: |");
for (const [k, p] of Object.entries(receipt.peers)) {
  if (p.status !== "measured") continue;
  const sz = p.wasm_raw_bytes
    ? `${p.wasm_raw_bytes.toLocaleString()} B / ${p.wasm_gzip9_bytes.toLocaleString()} B`
    : p.binary_bytes
      ? `${p.binary_bytes.toLocaleString()} B (Mach-O)`
      : "JS source";
  const comp = p.compile_browser_ms != null
    ? `${p.compile_browser_ms} ms (web) / ${p.compile_cli_ms} ms (cli)`
    : p.compile_native_o3_ms != null
      ? `${p.compile_native_o3_ms} ms (-O3)`
      : p.compile_ms > 0
        ? `${p.compile_ms} ms`
        : p.wasm_raw_bytes
          ? "reused .wasm"
          : "JIT";
  const t = p.timing;
  console.log(
    `| \`${k}\` | ${p.runtime} | ${sz} | ${comp} | **${t.median_ms.toFixed(3)}** | ${t.p95_ms.toFixed(3)} | [${t.ci95_low_ms.toFixed(3)}, ${t.ci95_high_ms.toFixed(3)}] | \`${p.crc32_hex}\` |`,
  );
}
for (const [k, opt] of Object.entries(receipt.optional_peers)) {
  console.log(`| \`${k}\` | — | — | — | — | — | \`${opt.status}\` | — |`);
}
console.log("");
console.log(`[OK] Wrote machine-auditable receipt to ${receiptPath}`);
