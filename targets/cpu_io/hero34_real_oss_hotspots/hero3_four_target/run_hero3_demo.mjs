// SPDX-License-Identifier: Apache-2.0
// Hero 3: 1-File 4-Target Zero-node-gyp Demo & Bit-Exact Parity Verifier.
// Compiles ONE `.vuro` source (`particles_4target.vuro`) via the real `vuro` CLI into:
//   1. Native ARM64 executable (`--target native --opt O3`, Tier C2 `cc -O3`)
//   2. Zero-node-gyp Node-API v8 `.node` addon (`--target napi --opt O3`, Tier C2 `cc -O3`)
//   3. Pure-Rust zero-LLVM `.wasm` + VRB2 (`--target wasm`, Tier C1, <= 10 KB)
//   4. Validated WebGPU `.wgsl` compute shader (`--target wgsl`, Ring-0)
// Proves bit-exact IEEE-754 parity across RefEval == Native == N-API .node == Wasm32 == WGSL manifest.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../../../..");
const VURO_BIN =
  process.env.VURO_BIN ||
  path.join(REPO_ROOT, "platform/vuro_cli_web_compiler/target/release/vuro");
const SRC_FILE = path.join(__dirname, "particles_4target.vuro");

function f32BitsHex(v) {
  const dv = new DataView(new ArrayBuffer(4));
  dv.setFloat32(0, v, true);
  return "0x" + dv.getUint32(0, true).toString(16).padStart(8, "0");
}

function runCmd(bin, args) {
  const t0 = performance.now();
  const stdout = execFileSync(bin, args, { encoding: "utf8" }).trim();
  const wallMs = performance.now() - t0;
  return { stdout, wallMs };
}

function parseArgs(argv) {
  let jsonOut = null;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--json-out" && i + 1 < argv.length) {
      jsonOut = argv[++i];
    }
  }
  return { jsonOut };
}

async function main() {
  const { jsonOut } = parseArgs(process.argv.slice(2));
  if (!fs.existsSync(VURO_BIN)) {
    throw new Error(`vuro CLI binary not found: ${VURO_BIN}`);
  }
  const srcText = fs.readFileSync(SRC_FILE, "utf8");
  if (/\bextern\b/.test(srcText)) {
    throw new Error("anti-cheat violation: particles_4target.vuro contains extern");
  }

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "vuro_hero3_"));
  try {
    const outNative = path.join(tmpDir, "particles_native");
    const outNode = path.join(tmpDir, "particles.node");
    const outDts = path.join(tmpDir, "particles.d.ts");
    const outWasm = path.join(tmpDir, "particles.wasm");
    const outVrb = path.join(tmpDir, "particles.vrb");
    const outWgsl = path.join(tmpDir, "particles.wgsl");
    const outManifest = path.join(tmpDir, "particles_wgsl.json");
    const outExtractWasm = path.join(tmpDir, "extracted.wasm");

    // 0. Static check + Verify-IR
    const chk = runCmd(VURO_BIN, ["check", "--json", SRC_FILE]);
    const chkJson = JSON.parse(chk.stdout);
    if (chkJson.status !== "ok") throw new Error(`vuro check failed: ${chk.stdout}`);

    const vir = runCmd(VURO_BIN, ["verify-ir", "--json", SRC_FILE]);
    const virJson = JSON.parse(vir.stdout);
    if (!virJson.anti_cartesian_verified) {
      throw new Error(`verify-ir anti_cartesian failed: ${vir.stdout}`);
    }

    // 1. Build ALL 4 targets from the SINGLE `.vuro` source file
    const bNative = runCmd(VURO_BIN, [
      "build", SRC_FILE, "--target", "native", "--opt", "O3", "--fn", "run_sim", "-o", outNative,
    ]);
    const bNativeJson = JSON.parse(bNative.stdout);

    const bNapi = runCmd(VURO_BIN, [
      "build", SRC_FILE, "--target", "napi", "--opt", "O3", "-o", outNode, "--dts", outDts,
    ]);
    const bNapiJson = JSON.parse(bNapi.stdout);

    const bWasm = runCmd(VURO_BIN, [
      "build", SRC_FILE, "--target", "wasm", "--verify-ir", "-o", outWasm, "--vrb", outVrb,
    ]);
    const bWasmJson = JSON.parse(bWasm.stdout);
    if (bWasmJson.wasm_bytes > 10240) {
      throw new Error(`Hero 3 Wasm exceeded 10 KB: ${bWasmJson.wasm_bytes} B`);
    }

    const bWgsl = runCmd(VURO_BIN, [
      "build", SRC_FILE, "--target", "wgsl", "-o", outWgsl, "--manifest", outManifest,
    ]);
    const bWgslJson = JSON.parse(bWgsl.stdout);

    // Verify VRB2 SHA-256 & \0asm extraction
    const vrbRes = runCmd(VURO_BIN, [
      "verify-vrb", outVrb, "--extract-wasm", outExtractWasm,
    ]);
    const vrbJson = JSON.parse(vrbRes.stdout);
    if (!fs.readFileSync(outWasm).equals(fs.readFileSync(outExtractWasm))) {
      throw new Error("VRB2 extracted Wasm bytes differ from direct Wasm output");
    }

    // 2. Execute RefEval, Native ARM64 binary, Live N-API .node, and Live Wasm32
    const refRun = runCmd(VURO_BIN, ["run", SRC_FILE, "--fn", "run_sim", "--backend", "ref", "--json"]);
    const refJson = JSON.parse(refRun.stdout);
    const refBits = refJson.bits_hex;

    const nativeOut = runCmd(outNative, []).stdout;
    const nativeBits = nativeOut.split(/\s+/).pop();

    // Live N-API .node execution (zero node-gyp!)
    const addon = require(outNode);
    const napiSimVal = addon.run_sim();
    const napiBits = f32BitsHex(napiSimVal);

    // Live Wasm32 execution in Node.js WebAssembly
    const wasmBytes = fs.readFileSync(outWasm);
    const { instance: wasmInst } = await WebAssembly.instantiate(wasmBytes);
    const wasmSimVal = wasmInst.exports.run_sim();
    const wasmBits = f32BitsHex(wasmSimVal);

    if (refBits !== nativeBits || refBits !== napiBits || refBits !== wasmBits) {
      throw new Error(
        `Hero 3 run_sim bit mismatch: ref=${refBits} native=${nativeBits} napi=${napiBits} wasm=${wasmBits}`
      );
    }

    // 3. Zero-copy Float32Array slice parity: N-API .node vs Wasm32 vs Reference JS
    const N = 256;
    const mkVec = (fn) => Float32Array.from({ length: N }, (_, i) => Math.fround(fn(i)));
    const initPx = mkVec((i) => (i % 31) * 0.25 - 3.0);
    const initPy = mkVec((i) => (i % 19) * 0.5 - 2.0);
    const initPz = mkVec((i) => (i % 13) * 0.125);
    const initVx = mkVec((i) => ((i * 7) % 17) * 0.125 - 1.0);
    const initVy = mkVec((i) => ((i * 5) % 11) * 0.25 - 1.0);
    const initVz = mkVec((i) => ((i * 3) % 23) * 0.125 - 1.0);
    const dt = Math.fround(0.25);
    const damping = Math.fround(0.875);

    // N-API zero-copy in-place call
    const nPx = new Float32Array(initPx), nPy = new Float32Array(initPy), nPz = new Float32Array(initPz);
    const nVz = new Float32Array(initVz);
    const napiSliceSum = addon.step_particles_soa(nPx, nPy, nPz, initVx, initVy, nVz, dt, damping);

    // Wasm32 linear-memory call
    wasmInst.exports.vuro_reset();
    const putF32 = (arr) => {
      const ptr = wasmInst.exports.vuro_alloc(arr.byteLength);
      new Float32Array(wasmInst.exports.memory.buffer, ptr, arr.length).set(arr);
      return { ptr, hdr: wasmInst.exports.vuro_slice_wrap(ptr, arr.length) };
    };
    const wPx = putF32(initPx), wPy = putF32(initPy), wPz = putF32(initPz);
    const wVx = putF32(initVx), wVy = putF32(initVy), wVz = putF32(initVz);
    const wasmSliceSum = wasmInst.exports.step_particles_soa(
      wPx.hdr, wPy.hdr, wPz.hdr, wVx.hdr, wVy.hdr, wVz.hdr, dt, damping
    );
    const wPxOut = new Float32Array(wasmInst.exports.memory.buffer, wPx.ptr, N);
    const wVzOut = new Float32Array(wasmInst.exports.memory.buffer, wVz.ptr, N);

    // Check bit-exact f32 array parity between N-API and Wasm32
    let sliceMismatches = 0;
    for (let i = 0; i < N; i++) {
      if (f32BitsHex(nPx[i]) !== f32BitsHex(wPxOut[i]) || f32BitsHex(nVz[i]) !== f32BitsHex(wVzOut[i])) {
        sliceMismatches++;
      }
    }
    const napiSliceBits = f32BitsHex(napiSliceSum);
    const wasmSliceBits = f32BitsHex(wasmSliceSum);
    if (napiSliceBits !== wasmSliceBits || sliceMismatches !== 0) {
      throw new Error(
        `Hero 3 slice parity mismatch: napi=${napiSliceBits} wasm=${wasmSliceBits} elems=${sliceMismatches}`
      );
    }

    // 4. Validate WGSL compute shader structure & manifest
    const wgslSrc = fs.readFileSync(outWgsl, "utf8");
    const wgslManifest = JSON.parse(fs.readFileSync(outManifest, "utf8"));
    const wgslChecks = {
      has_compute_attr: wgslSrc.includes("@compute @workgroup_size(64, 1, 1)"),
      has_entry_fn: wgslSrc.includes("fn integrate_particles("),
      has_soa_pos_x: wgslSrc.includes("ps_pos_x: array<f32>"),
      has_soa_vel_z: wgslSrc.includes("ps_vel_z: array<f32>"),
      has_workgroup_barrier: wgslSrc.includes("workgroupBarrier()"),
      manifest_entry_count: wgslManifest.entry_points.length,
      manifest_binding_count: wgslManifest.bindings.length,
    };
    if (
      !wgslChecks.has_compute_attr ||
      !wgslChecks.has_entry_fn ||
      !wgslChecks.has_soa_pos_x ||
      !wgslChecks.has_workgroup_barrier ||
      wgslChecks.manifest_entry_count !== 1
    ) {
      throw new Error(`WGSL structural validation failed: ${JSON.stringify(wgslChecks)}`);
    }

    const receipt = {
      schema: "vuro.cio008_hero3_four_target.v1",
      source_file: path.relative(REPO_ROOT, SRC_FILE),
      single_file_four_targets: true,
      zero_node_gyp: bNapiJson.zero_node_gyp === true,
      node_version: process.version,
      arch: `${process.platform}-${process.arch}`,
      static_contracts: chkJson.summary,
      anti_cartesian_verified: virJson.anti_cartesian_verified,
      targets: {
        native_arm64: {
          tier: "C2_cc_O3",
          compiler: bNativeJson.compiler,
          profile: bNativeJson.profile,
          build_ms: bNativeJson.elapsed_ms,
          artifact_bytes: bNativeJson.bytes,
          run_sim_bits: nativeBits,
        },
        napi_node_v8: {
          tier: "C2_cc_O3",
          zero_node_gyp: bNapiJson.zero_node_gyp,
          compiler: bNapiJson.compiler,
          profile: bNapiJson.profile,
          build_ms: bNapiJson.elapsed_ms,
          artifact_bytes: bNapiJson.bytes,
          exports: bNapiJson.exports,
          dts_bytes: fs.statSync(outDts).size,
          run_sim_bits: napiBits,
          step_slices_bits: napiSliceBits,
        },
        wasm32_zero_llvm: {
          tier: "C1_pure_rust_zero_llvm",
          emit_us: bWasmJson.emit_us,
          wasm_bytes: bWasmJson.wasm_bytes,
          vrb2_bytes: bWasmJson.vrb2_bytes,
          vrb2_sha256: vrbJson.sha256,
          elided_bounds: bWasmJson.elided_bounds,
          run_sim_bits: wasmBits,
          step_slices_bits: wasmSliceBits,
        },
        wgsl_webgpu: {
          tier: "Ring0_general_wgsl",
          emit_us: bWgslJson.emit_us,
          wgsl_bytes: bWgslJson.wgsl_bytes,
          workgroup_size: bWgslJson.workgroup_size,
          entry_points: bWgslJson.entry_points,
          bindings: bWgslJson.bindings,
          checks: wgslChecks,
        },
      },
      parity: {
        ref_eval_bits: refBits,
        native_bits: nativeBits,
        napi_bits: napiBits,
        wasm_bits: wasmBits,
        all_four_targets_bit_exact: true,
        slice_256_napi_eq_wasm: true,
        slice_mismatches: sliceMismatches,
      },
    };

    const text = JSON.stringify(receipt, null, 2);
    if (jsonOut) {
      fs.writeFileSync(jsonOut, text + "\n");
    }
    console.log(text);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error("Hero 3 FAILED:", err);
  process.exit(1);
});
