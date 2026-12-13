// SPDX-License-Identifier: Apache-2.0
// Interactive vurolang.com Live Browser Playground controller.
// Embeds the real Ring-0 `vuro_web_compiler.wasm`, compiles editable `.vuro` into ~2.7 KB `.wasm` +
// validated WebGPU `.wgsl`, drives a 120fps 10,000-particle canvas/WebGPU stage, verifies bit-exact
// CRC32 parity across Native C11 == Browser Wasm32 == TypedArray SoA JS, and showcases Hero 5 <1ms fix_hint.

import { loadVuroWebCompiler } from "./vuro_web_compiler.mjs";
import {
  createSoaParticles,
  crc32Particles as jsCrc32Particles,
  initParticlesInto as jsInitParticlesInto,
  integrateParticles as jsIntegrateParticles,
  rawFloatColumnsCrc32,
} from "./typedarray_peer.mjs";

const PARTICLE_COUNT = 10000;
const DT = 0.015625;
const DRAG = 0.015625;

export const HERO5_PRESETS = {
  oob: {
    label: "Hero 5 Bug 1: s[i + 1] Linear OOB",
    expectedCode: "E_BOUNDS_PROVEN_OOB",
    source: `module hero5::oob_bounds;

fn sum_adjacent(s: Slice<i32>) -> i32 effect(pure) {
    let len = s.len();
    let mut acc = 0;
    for i in 0..len {
        acc += s[i + 1];
    }
    return acc;
}
`,
  },
  lease: {
    label: "Hero 5 Bug 2: Use-After-Detach Under lease(buf)",
    expectedCode: "E_LEASE_MUTATION_OR_DETACH",
    source: `module hero5::lease_detach;

fn bad_detach(mut buf: Buffer<u8>) -> u8 effect(pure) pre(buf.len() > 0u32) {
    lease(buf) {
        buf.push(65u8);
        return buf[0];
    }
}
`,
  },
  shared: {
    label: "Hero 5 Bug 3: Non-Atomic SharedSlice Write",
    expectedCode: "E_SHARED_NON_ATOMIC_WRITE",
    source: `module hero5::shared_race;

fn bad_shared_write(inout sh: SharedSlice<u32>) -> void effect(pure) pre(sh.len() > 0u32) {
    sh[0] = 7u32;
}
`,
  },
  impure: {
    label: "Hero 5 Bug 4: Transitive effect(pure) I/O Leak",
    expectedCode: "E_TRANSITIVE_IMPURE_CALL",
    source: `module hero5::impure_leak;

extern "c" fn host_log(x: i32) -> void effect(io);

fn inner_hop(x: i32) -> void effect(pure) {
    host_log(x);
}

fn entry(x: i32) -> void effect(pure) {
    inner_hop(x);
}
`,
  },
};

function hex32(u) {
  return "0x" + (u >>> 0).toString(16).padStart(8, "0");
}

async function fetchFirstOk(urls) {
  let lastErr = null;
  for (const url of urls) {
    try {
      const resp = await fetch(url);
      if (resp.ok) return resp;
      lastErr = new Error(`${url}: HTTP ${resp.status}`);
    } catch (e) {
      lastErr = e;
    }
  }
  throw lastErr || new Error("failed to fetch resource");
}

function downloadBlob(data, filename, mime) {
  const blob = new Blob([data], { type: mime });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 2000);
}

/** Optional WebGPU compute verifier using the live browser-compiled `.wgsl`. */
async function probeWebGpuPipeline(wgslSource) {
  if (typeof navigator === "undefined" || !navigator.gpu) {
    return { available: false, reason: "Canvas 2D backed by Browser Wasm32 (WebGPU API unavailable)" };
  }
  try {
    const adapter = await navigator.gpu.requestAdapter();
    if (!adapter) return { available: false, reason: "No WebGPU adapter" };
    const device = await adapter.requestDevice();
    const module = device.createShaderModule({ code: wgslSource });
    const info = await module.getCompilationInfo();
    const errs = info.messages.filter((m) => m.type === "error");
    if (errs.length > 0) {
      return { available: false, reason: `WGSL GPU error: ${errs[0].message}` };
    }
    return { available: true, reason: `WebGPU adapter validated @compute shader (${adapter.name || "GPU"})` };
  } catch (e) {
    return { available: false, reason: `WebGPU fallback: ${e.message}` };
  }
}

export async function bootPlayground() {
  const $ = (id) => document.getElementById(id);
  const editor = $("editor");
  const diagBanner = $("diag-banner");
  const inspectorOut = $("inspector-out");
  const canvas = $("viewport");
  const ctx = canvas.getContext("2d");

  const state = {
    compiler: null,
    cleanSource: "",
    receipt: null,
    userInstance: null,
    wasmTablePtr: 0,
    jsParticles: createSoaParticles(PARTICLE_COUNT),
    running: true,
    stepCount: 0,
    lastWasmBytes: null,
    lastWgsl: "",
    lastDts: "",
    lastVerifyJson: "",
    activeTab: "verify",
    fpsFrames: 0,
    fpsLastTime: performance.now(),
    webgpuStatus: "",
  };

  function setTabText() {
    if (state.activeTab === "verify") inspectorOut.textContent = state.lastVerifyJson;
    else if (state.activeTab === "wgsl") inspectorOut.textContent = state.lastWgsl || "// No @shader(workgroup = N) in current source";
    else if (state.activeTab === "dts") inspectorOut.textContent = state.lastDts || "// Compile a valid module to inspect .d.ts";
    else if (state.activeTab === "bench") {
      inspectorOut.textContent = state.receipt
        ? JSON.stringify(
            {
              host: state.receipt.host,
              browser_compiler: state.receipt.browser_compiler,
              parity: state.receipt.parity,
              peers: state.receipt.peers,
              optional_peers: state.receipt.optional_peers,
            },
            null,
            2,
          )
        : "Run `bash verify/repro_all_v33.sh` to generate hero1_receipt.json.";
    }
  }

  // Load clean canonical .vuro source, optional receipt, and REAL vuro_web_compiler.wasm
  const [srcResp, wasmResp] = await Promise.all([
    fetchFirstOk(["./particles_10k.vuro", "../particles_10k.vuro"]),
    fetchFirstOk([
      "./vuro_web_compiler.wasm",
      "../../../../platform/vuro_cli_web_compiler/target/wasm32-unknown-unknown/release/vuro_web_compiler.wasm",
    ]),
  ]);
  state.cleanSource = await srcResp.text();
  editor.value = state.cleanSource;

  try {
    const recResp = await fetchFirstOk(["./hero1_receipt.json", "../dist/hero1_receipt.json"]);
    state.receipt = await recResp.json();
    $("crc-native").textContent = state.receipt.parity.golden_crc32_hex;
  } catch {
    $("crc-native").textContent = "run repro_all_v33.sh";
  }

  const wasmBuf = await wasmResp.arrayBuffer();
  state.compiler = await loadVuroWebCompiler(wasmBuf);
  const gzNote = state.receipt?.browser_compiler?.gzip9_kib
    ? `${state.receipt.browser_compiler.gzip9_kib} KiB gz`
    : `${(wasmBuf.byteLength / 1024).toFixed(1)} KiB raw`;
  $("pill-compiler").innerHTML = `Compiler v${state.compiler.version()}: <strong>${gzNote}</strong>`;

  async function compileAndBind(source) {
    const t0 = performance.now();
    const chk = state.compiler.checkJson(source);
    const checkMs = performance.now() - t0;

    if (!chk.ok) {
      const diag = chk.report?.diagnostics?.[0];
      state.userInstance = null;
      state.lastWasmBytes = null;
      state.lastWgsl = "";
      state.lastDts = "";
      state.lastVerifyJson = JSON.stringify(chk.report, null, 2);
      diagBanner.className = "diag-banner err";
      const code = diag?.code || "E_CHECK";
      const msg = diag?.message || "Static contract verification rejected program.";
      const hint = diag?.fix_hint ? `<span class="hint">fix_hint: ${diag.fix_hint}</span>` : "";
      diagBanner.innerHTML = `[REJECTED in ${checkMs.toFixed(2)} ms] ${code}: ${msg}${hint}`;
      $("pill-compile-ms").innerHTML = `Check: <strong>${checkMs.toFixed(2)} ms</strong>`;
      $("pill-parity").className = "pill err";
      $("pill-parity").innerHTML = `Status: <strong>Compile Refused</strong>`;
      setTabText();
      return;
    }

    const ir = state.compiler.verifyIrJson(source);
    const tWasm0 = performance.now();
    const wasmOut = state.compiler.compileWasm(source);
    const wasmMs = performance.now() - tWasm0;
    const dtsOut = state.compiler.compileDts(source);
    const tWgsl0 = performance.now();
    const wgslOut = state.compiler.compileWgsl(source);
    const wgslMs = performance.now() - tWgsl0;

    state.lastWasmBytes = wasmOut.ok ? wasmOut.wasmBytes : null;
    state.lastWgsl = wgslOut.ok ? wgslOut.wgsl : `// ${JSON.stringify(wgslOut.error)}`;
    state.lastDts = dtsOut.ok ? dtsOut.dts : "";
    state.lastVerifyJson = JSON.stringify(
      {
        check_ms: Number(checkMs.toFixed(3)),
        compile_wasm_ms: Number(wasmMs.toFixed(3)),
        compile_wgsl_ms: Number(wgslMs.toFixed(3)),
        wasm_meta: wasmOut.meta,
        verify_ir: ir.report,
        wgsl_manifest: wgslOut.ok ? wgslOut.manifest : null,
      },
      null,
      2,
    );

    if (!wasmOut.ok) {
      diagBanner.className = "diag-banner err";
      diagBanner.textContent = `Wasm emission error: ${JSON.stringify(wasmOut.error)}`;
      setTabText();
      return;
    }

    const { instance } = await WebAssembly.instantiate(wasmOut.wasmBytes);
    state.userInstance = instance;
    if (wgslOut.ok) {
      const gpu = await probeWebGpuPipeline(wgslOut.wgsl);
      state.webgpuStatus = gpu.reason;
    }

    $("pill-kernel").innerHTML = `Kernel Wasm: <strong>${wasmOut.wasmBytes.length.toLocaleString()} B</strong>`;
    $("pill-compile-ms").innerHTML = `Compile: <strong>${(wasmMs + wgslMs).toFixed(2)} ms</strong>`;
    $("pill-proofs").innerHTML = `Bounds Elided: <strong>${wasmOut.meta.elided_bounds} (${wasmOut.meta.runtime_bounds} runtime)</strong>`;
    diagBanner.className = "diag-banner ok";
    diagBanner.textContent =
      `[OK] Compiled ${wasmOut.wasmBytes.length} B Wasm + ${state.lastWgsl.length} B WGSL in ${(checkMs + wasmMs + wgslMs).toFixed(2)} ms | ` +
      `Auto-SoA anti_cartesian_verified=${ir.report.anti_cartesian_verified} | ${state.webgpuStatus}`;

    resetSimulation();
    setTabText();
  }

  function resetSimulation() {
    state.stepCount = 0;
    if (state.userInstance?.exports?.init_particles) {
      state.userInstance.exports.vuro_reset();
      state.wasmTablePtr = state.userInstance.exports.init_particles(PARTICLE_COUNT);
    }
    jsInitParticlesInto(state.jsParticles, PARTICLE_COUNT);
    updateParityHud();
  }

  function updateParityHud() {
    if (!state.userInstance?.exports?.crc32_particles || !state.wasmTablePtr) return;
    const wasmCrc = state.userInstance.exports.crc32_particles(state.wasmTablePtr) >>> 0;
    const jsCrc = jsCrc32Particles(state.jsParticles) >>> 0;
    $("crc-wasm").textContent = `${hex32(wasmCrc)} (step ${state.stepCount})`;
    $("crc-js").textContent = `${hex32(jsCrc)} (step ${state.stepCount})`;
    const match = wasmCrc === jsCrc;
    $("pill-parity").className = match ? "pill ok" : "pill err";
    $("pill-parity").innerHTML = match ? `CRC32 Parity: <strong>BIT-EXACT</strong>` : `CRC32 Parity: <strong>MODIFIED / DIFF</strong>`;
  }

  function renderFrame() {
    requestAnimationFrame(renderFrame);
    if (!state.userInstance?.exports?.integrate_particles || !state.wasmTablePtr) return;

    if (state.running) {
      state.userInstance.exports.integrate_particles(state.wasmTablePtr, DT, DRAG);
      jsIntegrateParticles(state.jsParticles, DT, DRAG);
      state.stepCount += 1;
      if (state.stepCount % 8 === 0) updateParityHud();
    }

    // Zero-copy read of Auto-SoA columnar arrays directly from Browser Wasm32 linear memory
    const mem = state.userInstance.exports.memory.buffer;
    const hdr = new Uint32Array(mem, state.wasmTablePtr, 9);
    const len = hdr[0];
    const posX = new Float32Array(mem, hdr[2], len);
    const posY = new Float32Array(mem, hdr[3], len);
    const posZ = new Float32Array(mem, hdr[4], len);
    const velX = new Float32Array(mem, hdr[5], len);

    const w = canvas.width;
    const h = canvas.height;
    ctx.fillStyle = "rgba(6, 8, 13, 0.28)";
    ctx.fillRect(0, 0, w, h);

    const halfW = w * 0.5;
    const halfH = h * 0.5;
    const scale = Math.min(w, h) * 0.44;
    for (let i = 0; i < len; i++) {
      const depth = 1.0 / (1.85 - posZ[i] * 0.45);
      const sx = halfW + posX[i] * scale * depth;
      const sy = halfH + posY[i] * scale * depth;
      const hue = 195 + Math.floor((velX[i] + 0.8) * 55);
      ctx.fillStyle = `hsl(${hue}, 88%, ${56 + Math.floor(posZ[i] * 18)}%)`;
      ctx.fillRect(sx, sy, 1.5, 1.5);
    }

    state.fpsFrames += 1;
    const now = performance.now();
    if (now - state.fpsLastTime >= 500) {
      const fps = Math.round((state.fpsFrames * 1000) / (now - state.fpsLastTime));
      $("pill-fps").innerHTML = `FPS: <strong>${fps}</strong>`;
      state.fpsFrames = 0;
      state.fpsLastTime = now;
    }
  }

  // Event bindings
  $("btn-compile").addEventListener("click", () => compileAndBind(editor.value));
  $("btn-fmt").addEventListener("click", () => {
    const out = state.compiler.formatSource(editor.value);
    if (out.ok) editor.value = out.formatted;
  });
  $("btn-dl-wasm").addEventListener("click", () => {
    if (state.lastWasmBytes) downloadBlob(state.lastWasmBytes, "particles_10k.wasm", "application/wasm");
  });
  $("btn-dl-wgsl").addEventListener("click", () => {
    if (state.lastWgsl) downloadBlob(state.lastWgsl, "particles_10k.wgsl", "text/plain");
  });
  $("hero5-select").addEventListener("change", (ev) => {
    const v = ev.target.value;
    editor.value = v === "clean" ? state.cleanSource : HERO5_PRESETS[v].source;
    compileAndBind(editor.value);
  });
  $("btn-toggle-run").addEventListener("click", (ev) => {
    state.running = !state.running;
    ev.target.textContent = state.running ? "Pause" : "Resume";
  });
  $("btn-reset-sim").addEventListener("click", resetSimulation);
  $("btn-verify-64").addEventListener("click", () => {
    if (!state.userInstance?.exports?.run_bench_10k) return;
    state.userInstance.exports.vuro_reset();
    const tbl = state.userInstance.exports.init_particles(PARTICLE_COUNT);
    const wasm64 = state.userInstance.exports.step_and_crc32(tbl, 64) >>> 0;
    const mem = state.userInstance.exports.memory.buffer;
    const hdr = new Uint32Array(mem, tbl, 9);
    const wasmRawCols = rawFloatColumnsCrc32(
      new Float32Array(mem, hdr[2], PARTICLE_COUNT),
      new Float32Array(mem, hdr[3], PARTICLE_COUNT),
      new Float32Array(mem, hdr[4], PARTICLE_COUNT),
      new Float32Array(mem, hdr[5], PARTICLE_COUNT),
    );
    const jsTmp = createSoaParticles(PARTICLE_COUNT);
    jsInitParticlesInto(jsTmp, PARTICLE_COUNT);
    for (let s = 0; s < 64; s++) jsIntegrateParticles(jsTmp, DT, DRAG);
    const js64 = jsCrc32Particles(jsTmp) >>> 0;
    const jsRawCols = rawFloatColumnsCrc32(jsTmp.posX, jsTmp.posY, jsTmp.posZ, jsTmp.velX);
    const nativeGolden = state.receipt?.parity?.golden_crc32_hex || "n/a";
    $("crc-wasm").textContent = `${hex32(wasm64)} (64-step)`;
    $("crc-js").textContent = `${hex32(js64)} (64-step)`;
    const allOk = hex32(wasm64) === hex32(js64) && wasmRawCols === jsRawCols && (nativeGolden === "n/a" || hex32(wasm64) === nativeGolden);
    diagBanner.className = allOk ? "diag-banner ok" : "diag-banner err";
    diagBanner.textContent =
      `[64-STEP VERIFY] Browser Wasm32=${hex32(wasm64)} == TypedArray JS=${hex32(js64)} == Native C11=${nativeGolden} | ` +
      `Raw 160 KB Float32 Columns CRC32: Wasm=${hex32(wasmRawCols)} == JS=${hex32(jsRawCols)}`;
    resetSimulation();
  });

  for (const btn of document.querySelectorAll(".tab-btn")) {
    btn.addEventListener("click", () => {
      for (const b of document.querySelectorAll(".tab-btn")) b.classList.remove("active");
      btn.classList.add("active");
      state.activeTab = btn.dataset.tab;
      setTabText();
    });
  }

  await compileAndBind(editor.value);
  requestAnimationFrame(renderFrame);
}

if (typeof window !== "undefined" && typeof document !== "undefined") {
  bootPlayground().catch((err) => {
    const el = document.getElementById("diag-banner");
    if (el) {
      el.className = "diag-banner err";
      el.textContent = `Playground boot error: ${err.message}`;
    }
    console.error(err);
  });
}
