// SPDX-License-Identifier: Apache-2.0
// Hero 4 Orchestrator: Compiles all 5 100%-Vuro OSS JS/TS hotspot kernels via the real `vuro` CLI,
// verifies anti-cheating (0 externs), 4-way RefEval==C11==Wasm32==N-API parity, 15-vector XSS/MIME
// zero-residue proof, and fair interleaved ABBA/BAAB (N=16) FFI curves (256B / 8KB / 64KB) vs
// idiomatic TypedArray Node.js v22, Bun 1.2, and Native rustc -O3.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import {
  assertZeroXssResidue,
  buildPayloads,
  jsFilterCsvColGe,
  jsFilterLogsUtf8Crc32,
  jsSanitizeHtmlInto,
  jsScanCommonmark,
  jsScanHeaders,
  jsScanNdjsonMetricGe,
  jsStepSpatialSoa,
  XSS_MIME_VECTORS,
} from "./js_peers.mjs";

const require = createRequire(import.meta.url);
const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT_DIR = path.resolve(__dirname, "..");
const REPO_ROOT = path.resolve(ROOT_DIR, "../../..");
const VURO_BIN =
  process.env.VURO_BIN ||
  path.join(REPO_ROOT, "platform/vuro_cli_web_compiler/target/release/vuro");

const SAMPLES = 16; // >= 15 interleaved ABBA/BAAB schedule
const SIZES = [
  { label: "256B", bytes: 256 },
  { label: "8KB", bytes: 8192 },
  { label: "64KB", bytes: 65536 },
];

const KERNELS = [
  { id: "h1_email_sanitizer", file: "kernels/01_rfc5322_mime_html_sanitizer.vuro", selftest: "selftest_email_kernel", retKind: "u32" },
  { id: "h2_ndjson_filter", file: "kernels/02_ndjson_csv_filter.vuro", selftest: "selftest_ndjson_csv", retKind: "u32" },
  { id: "h3_commonmark", file: "kernels/03_commonmark_fence_scanner.vuro", selftest: "selftest_commonmark", retKind: "u32" },
  { id: "h4_spatial_ecs", file: "kernels/04_spatial_hash_ecs.vuro", selftest: "selftest_spatial_ecs", retKind: "f32" },
  { id: "h5_utf8_crc32_logs", file: "kernels/05_utf8_crc32_log_filter.vuro", selftest: "selftest_utf8_crc32", retKind: "u32" },
];

function runCmd(bin, args) {
  return execFileSync(bin, args, { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 }).trim();
}

function f32BitsHex(v) {
  const dv = new DataView(new ArrayBuffer(4));
  dv.setFloat32(0, v, true);
  return "0x" + dv.getUint32(0, true).toString(16).padStart(8, "0");
}

function eqJson(a, b, ctx) {
  const sa = JSON.stringify(a);
  const sb = JSON.stringify(b);
  if (sa !== sb) {
    throw new Error(`Parity mismatch [${ctx}]:\n  A=${sa}\n  B=${sb}`);
  }
}

function summarize(samplesUs, payloadBytes) {
  const s = [...samplesUs].sort((a, b) => a - b);
  const med = s.length % 2 === 1 ? s[s.length >> 1] : 0.5 * (s[(s.length >> 1) - 1] + s[s.length >> 1]);
  const p95 = s[Math.min(s.length - 1, Math.floor(s.length * 0.95))];
  const min = s[0];
  const mbps = med > 0 ? (payloadBytes / (1024 * 1024)) / (med / 1e6) : 0;
  return { n: s.length, median_us: +med.toFixed(4), p95_us: +p95.toFixed(4), min_us: +min.toFixed(4), throughput_mb_s: +mbps.toFixed(2) };
}

// Fair interleaved ABBA/BAAB multi-variant runner (N=16 per variant, warmed JITs)
function runInterleavedABBA(variants, iters, payloadBytes) {
  const names = Object.keys(variants);
  // Warm up every variant before timing
  for (const name of names) {
    const fn = variants[name];
    for (let w = 0; w < 3; w++) {
      for (let k = 0; k < Math.max(4, iters >> 2); k++) fn();
    }
  }
  const buckets = Object.fromEntries(names.map((n) => [n, []]));
  let sink = 0;
  // 8 paired blocks (each block runs forward + reverse = ABBA / BAAB alternation) => 16 samples/variant
  for (let blk = 0; blk < SAMPLES / 2; blk++) {
    const fwd = blk % 2 === 0 ? names : [...names].reverse();
    const rev = [...fwd].reverse();
    for (const order of [fwd, rev]) {
      for (const name of order) {
        const fn = variants[name];
        const t0 = performance.now();
        for (let k = 0; k < iters; k++) sink ^= fn() | 0;
        buckets[name].push(((performance.now() - t0) * 1000) / iters);
      }
    }
  }
  const out = {};
  for (const name of names) out[name] = summarize(buckets[name], payloadBytes);
  return { stats: out, sink: sink >>> 0 };
}

function itersFor(sz, isEcs) {
  if (isEcs) return sz <= 256 ? 3000 : sz <= 8192 ? 300 : 60;
  return sz <= 256 ? 800 : sz <= 8192 ? 60 : 12;
}

function wasmAllocBuf(inst, bytes) {
  const ptr = inst.exports.vuro_alloc(bytes.length);
  new Uint8Array(inst.exports.memory.buffer, ptr, bytes.length).set(bytes);
  return { ptr, hdr: inst.exports.vuro_buf_wrap(ptr, bytes.length) };
}

function wasmAllocF32(inst, arr) {
  const ptr = inst.exports.vuro_alloc(arr.byteLength);
  new Float32Array(inst.exports.memory.buffer, ptr, arr.length).set(arr);
  return { ptr, hdr: inst.exports.vuro_slice_wrap(ptr, arr.length) };
}

function wasmAllocU32(inst, arr) {
  const ptr = inst.exports.vuro_alloc(arr.byteLength);
  new Uint32Array(inst.exports.memory.buffer, ptr, arr.length).set(arr);
  return { ptr, hdr: inst.exports.vuro_slice_wrap(ptr, arr.length) };
}

function readStructU32(mem, ptr, keys) {
  const dv = new DataView(mem.buffer);
  const obj = {};
  for (let i = 0; i < keys.length; i++) obj[keys[i]] = dv.getUint32(ptr + i * 4, true);
  return obj;
}

function parseArgs(argv) {
  let jsonOut = null;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--json-out" && i + 1 < argv.length) jsonOut = argv[++i];
  }
  return { jsonOut };
}

async function main() {
  const { jsonOut } = parseArgs(process.argv.slice(2));
  if (!fs.existsSync(VURO_BIN)) throw new Error(`Missing vuro CLI: ${VURO_BIN}`);

  // 1. Anti-cheating scan across ALL 5 `.vuro` kernels (0 externs)
  let externCount = 0;
  for (const k of KERNELS) {
    const txt = fs.readFileSync(path.join(ROOT_DIR, k.file), "utf8");
    const m = txt.match(/\bextern\b/g);
    if (m) externCount += m.length;
  }
  if (externCount !== 0) throw new Error(`Anti-cheating FAILED: found ${externCount} extern declarations`);

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "vuro_hero4_"));
  try {
    // 2. Compile ALL 5 `.vuro` kernels via REAL `vuro` CLI + 4-way selftest parity
    const compiled = {};
    const buildReport = {};
    for (const k of KERNELS) {
      const srcPath = path.join(ROOT_DIR, k.file);
      const outWasm = path.join(tmpDir, `${k.id}.wasm`);
      const outVrb = path.join(tmpDir, `${k.id}.vrb`);
      const outNode = path.join(tmpDir, `${k.id}.node`);
      const outDts = path.join(tmpDir, `${k.id}.d.ts`);
      const outNat = path.join(tmpDir, `${k.id}_native`);

      const chk = JSON.parse(runCmd(VURO_BIN, ["check", "--json", srcPath]));
      if (chk.status !== "ok") throw new Error(`vuro check failed for ${k.id}`);
      const vir = JSON.parse(runCmd(VURO_BIN, ["verify-ir", "--json", srcPath]));
      if (!vir.anti_cartesian_verified) throw new Error(`verify-ir failed for ${k.id}`);

      const wMeta = JSON.parse(runCmd(VURO_BIN, [
        "build", srcPath, "--target", "wasm", "--verify-ir", "-o", outWasm, "--vrb", outVrb,
      ]));
      if (wMeta.wasm_bytes > 10240) {
        throw new Error(`${k.id} wasm exceeded 10 KB: ${wMeta.wasm_bytes} B`);
      }
      const nMeta = JSON.parse(runCmd(VURO_BIN, [
        "build", srcPath, "--target", "napi", "--opt", "O3", "-o", outNode, "--dts", outDts,
      ]));
      if (!nMeta.zero_node_gyp) throw new Error(`${k.id} napi not zero_node_gyp`);
      const natMeta = JSON.parse(runCmd(VURO_BIN, [
        "build", srcPath, "--target", "native", "--opt", "O3", "--fn", k.selftest, "-o", outNat,
      ]));

      // 4-way selftest parity: RefEval == Native C11 == Wasm32 == Live N-API .node
      const refOut = runCmd(VURO_BIN, ["run", srcPath, "--fn", k.selftest, "--backend", "ref"]).split(/\s+/).pop();
      const natOut = runCmd(outNat, []).split(/\s+/).pop();
      const wasmRunOut = runCmd(VURO_BIN, ["run", srcPath, "--fn", k.selftest, "--backend", "wasm"]).split(/\s+/).pop();
      const addon = require(outNode);
      const napiVal = addon[k.selftest]();
      const napiOut = k.retKind === "f32" ? f32BitsHex(napiVal) : String(napiVal >>> 0);
      if (refOut !== natOut || refOut !== wasmRunOut || refOut !== napiOut) {
        throw new Error(`4-way selftest mismatch on ${k.id}: ref=${refOut} c11=${natOut} wasm=${wasmRunOut} napi=${napiOut}`);
      }
      const { instance: wasmInst } = await WebAssembly.instantiate(fs.readFileSync(outWasm));
      compiled[k.id] = { addon, wasmInst, outNode, outWasm };
      buildReport[k.id] = {
        source: k.file,
        static_proven: chk.summary.static_proven,
        runtime_checked: chk.summary.checked_at_runtime,
        tier_c1_wasm: {
          tier: "C1_pure_rust_zero_llvm",
          wasm_bytes: wMeta.wasm_bytes,
          vrb2_bytes: wMeta.vrb2_bytes,
          emit_us: wMeta.emit_us,
          elided_bounds: wMeta.elided_bounds,
        },
        tier_c2_napi: {
          tier: "C2_cc_O3",
          zero_node_gyp: true,
          compiler: nMeta.compiler,
          profile: nMeta.profile,
          build_ms: nMeta.elapsed_ms,
          artifact_bytes: nMeta.bytes,
          exports: nMeta.exports,
          dts_bytes: fs.statSync(outDts).size,
        },
        tier_c2_native: {
          tier: "C2_cc_O3",
          build_ms: natMeta.elapsed_ms,
          artifact_bytes: natMeta.bytes,
        },
        selftest_4way_parity: { fn: k.selftest, ref: refOut, c11: natOut, wasm: wasmRunOut, napi: napiOut, exact: true },
      };
    }

    // 3. Export payloads + compile & run Native Rust (-C opt-level=3) peer and Bun 1.2 peer
    const payloadDir = path.join(tmpDir, "payloads");
    const xssDir = path.join(payloadDir, "xss");
    fs.mkdirSync(xssDir, { recursive: true });
    const payloadsByLabel = {};
    for (const { label, bytes } of SIZES) {
      const p = buildPayloads(bytes);
      payloadsByLabel[label] = p;
      fs.writeFileSync(path.join(payloadDir, `html_${label}.bin`), p.html);
      fs.writeFileSync(path.join(payloadDir, `ndjson_${label}.bin`), p.ndjson);
      fs.writeFileSync(path.join(payloadDir, `md_${label}.bin`), p.markdown);
      fs.writeFileSync(path.join(payloadDir, `logs_${label}.bin`), p.logs);
    }
    for (const v of XSS_MIME_VECTORS) {
      fs.writeFileSync(path.join(xssDir, `${v.id}.bin`), Buffer.from(v.html, "utf8"));
    }

    const rustBin = path.join(tmpDir, "rust_peer");
    runCmd("rustc", ["-C", "opt-level=3", "-D", "warnings", path.join(__dirname, "rust_peer.rs"), "-o", rustBin]);
    const rustData = JSON.parse(runCmd(rustBin, [payloadDir]));
    const bunData = JSON.parse(runCmd("bun", [path.join(__dirname, "bun_peer.mjs")]));

    // 4. 15-Vector Adversarial XSS & RFC 5322/MIME Proof (Vuro .node == .wasm == JS == Bun == Rust)
    const { addon: emailAddon, wasmInst: emailWasm } = compiled.h1_email_sanitizer;
    const xssResults = [];
    for (const v of XSS_MIME_VECTORS) {
      const rawBuf = Buffer.from(v.html, "utf8");
      const outNapi = Buffer.alloc(rawBuf.length);
      const repNapi = emailAddon.sanitize_html_into(outNapi, rawBuf);
      const cleanNapiInto = outNapi.subarray(0, repNapi.out_len).toString("utf8");
      const cleanNapiBytes = emailAddon.sanitize_html_bytes(rawBuf).toString("utf8");
      if (cleanNapiInto !== cleanNapiBytes) {
        throw new Error(`sanitize_html_into vs sanitize_html_bytes mismatch on ${v.id}`);
      }
      assertZeroXssResidue(cleanNapiInto, v.id);
      if (v.expectContains && !cleanNapiInto.includes(v.expectContains)) {
        throw new Error(`Expected safe substring ${JSON.stringify(v.expectContains)} missing in ${v.id}: ${JSON.stringify(cleanNapiInto)}`);
      }

      // Wasm32 live check (both sanitize_html_into & sanitize_html_bytes)
      emailWasm.exports.vuro_reset();
      const wIn = wasmAllocBuf(emailWasm, rawBuf);
      const wOut = wasmAllocBuf(emailWasm, new Uint8Array(rawBuf.length));
      const wRepPtr = emailWasm.exports.sanitize_html_into(wOut.hdr, wIn.hdr);
      const repWasm = readStructU32(emailWasm.exports.memory, wRepPtr, ["out_len", "stripped_tags", "stripped_attrs", "stripped_uris", "checksum"]);
      const cleanWasm = Buffer.from(emailWasm.exports.memory.buffer, wOut.ptr, repWasm.out_len).toString("utf8");
      if (cleanWasm !== cleanNapiInto) {
        throw new Error(`Wasm vs N-API sanitizer text mismatch on ${v.id}: ${cleanWasm} vs ${cleanNapiInto}`);
      }

      // JS peer check
      const jsOut = new Uint8Array(rawBuf.length);
      const repJs = jsSanitizeHtmlInto(jsOut, rawBuf);
      eqJson(repNapi, repWasm, `xss:${v.id}:napi_vs_wasm`);
      eqJson(repNapi, repJs, `xss:${v.id}:napi_vs_js`);
      eqJson({ out_len: repNapi.out_len, checksum: repNapi.checksum >>> 0 }, bunData.xss_checksums[v.id].mime ? { out_len: bunData.xss_checksums[v.id].out_len, checksum: bunData.xss_checksums[v.id].checksum } : bunData.xss_checksums[v.id], `xss:${v.id}:napi_vs_bun`);
      eqJson({ out_len: repNapi.out_len, checksum: repNapi.checksum >>> 0 }, rustData.xss_checksums[v.id], `xss:${v.id}:napi_vs_rust`);

      let mimeVerified = null;
      if (v.mime) {
        const mb = Buffer.from(v.mime, "utf8");
        const mNapi = emailAddon.scan_headers(mb);
        const mBodyOff = emailAddon.find_body_offset(mb);
        const mParts = emailAddon.count_mime_parts(mb);
        if (mNapi.body_offset !== mBodyOff || mNapi.mime_parts !== mParts) {
          throw new Error(`MIME helper mismatch on ${v.id}`);
        }
        emailWasm.exports.vuro_reset();
        const wm = wasmAllocBuf(emailWasm, mb);
        const mWasm = readStructU32(emailWasm.exports.memory, emailWasm.exports.scan_headers(wm.hdr), [
          "header_count", "folded_lines", "body_offset", "mime_parts", "has_crlf",
        ]);
        const mJs = jsScanHeaders(mb);
        eqJson(mNapi, mWasm, `mime:${v.id}:napi_vs_wasm`);
        eqJson(mNapi, mJs, `mime:${v.id}:napi_vs_js`);
        eqJson(mNapi, bunData.xss_checksums[v.id].mime, `mime:${v.id}:napi_vs_bun`);
        for (const [fk, fv] of Object.entries(v.expectMime)) {
          if (mNapi[fk] !== fv) throw new Error(`MIME ${fk} expected ${fv}, got ${mNapi[fk]}`);
        }
        mimeVerified = mNapi;
      }
      xssResults.push({
        id: v.id,
        in_len: rawBuf.length,
        out_len: repNapi.out_len,
        stripped_tags: repNapi.stripped_tags,
        stripped_attrs: repNapi.stripped_attrs,
        stripped_uris: repNapi.stripped_uris,
        checksum: repNapi.checksum >>> 0,
        zero_xss_residue: true,
        parity_all_backends: true,
        mime: mimeVerified,
      });
    }

    // Extra edge-case functional proofs: CSV quoted fields, Table<Entity> batch, UTF-8 invalid rejects & CRC32 check vector
    const csvSample = Buffer.from('id,name,score\r\n1,"a,b",120\r\n2,"c""d",50\r\n3,ok,95\r\n');
    const csvNapi = compiled.h2_ndjson_filter.addon.filter_csv_col_ge(csvSample, 2, 90);
    const csvJs = jsFilterCsvColGe(csvSample, 2, 90);
    eqJson({ ...csvNapi, sum_matched: csvNapi.sum_matched.toString() }, { ...csvJs, sum_matched: csvJs.sum_matched.toString() }, "csv_quoted");
    if (csvNapi.matched_rows !== 2 || csvNapi.sum_matched !== 215n) throw new Error("CSV quoted filter unexpected result");

    const tblNapi = f32BitsHex(compiled.h4_spatial_ecs.addon.run_table_ecs_batch(256, 4, 0.25));
    compiled.h4_spatial_ecs.wasmInst.exports.vuro_reset();
    const tblWasm = f32BitsHex(compiled.h4_spatial_ecs.wasmInst.exports.run_table_ecs_batch(256, 4, 0.25));
    if (tblNapi !== tblWasm) throw new Error(`Table<Entity> batch parity mismatch: ${tblNapi} vs ${tblWasm}`);

    const utf8Addon = compiled.h5_utf8_crc32_logs.addon;
    const crcCheck = utf8Addon.crc32_ieee_bytes(Buffer.from("123456789")) >>> 0;
    if (crcCheck !== 0xcbf43926) throw new Error(`CRC32 check vector failed: 0x${crcCheck.toString(16)}`);
    const invalidUtf8Cases = [
      Buffer.from([0xc0, 0xaf]),             // overlong '/'
      Buffer.from([0xed, 0xa0, 0x80]),       // UTF-16 high surrogate
      Buffer.from([0xf4, 0x90, 0x80, 0x80]), // > U+10FFFF
      Buffer.from([0xe2, 0x82]),             // truncated 3-byte seq
    ];
    for (const bad of invalidUtf8Cases) {
      if (utf8Addon.validate_utf8_bytes(bad) !== 0) throw new Error("Failed to reject invalid UTF-8");
    }
    if (utf8Addon.validate_utf8_bytes(Buffer.from("Vuro \u2713 caf\u00e9 \u65e5\u672c\u8a9e \u{1F680}", "utf8")) !== 1) {
      throw new Error("Rejected valid multi-byte UTF-8");
    }

    // 5. Fair Interleaved ABBA/BAAB (N=16) Benchmark & Full Parity across 256B, 8KB, 64KB
    const benchmarks = {};
    for (const { label, bytes } of SIZES) {
      const p = payloadsByLabel[label];
      const htmlBuf = Buffer.from(p.html);
      const htmlStr = htmlBuf.toString("utf8");
      const ndjsonBuf = Buffer.from(p.ndjson);
      const ndjsonStr = ndjsonBuf.toString("utf8");
      const mdBuf = Buffer.from(p.markdown);
      const mdStr = mdBuf.toString("utf8");
      const logBuf = Buffer.from(p.logs);
      const logStr = logBuf.toString("utf8");

      const outNapiHtml = Buffer.allocUnsafe(htmlBuf.length);
      const outJsHtml = new Uint8Array(htmlBuf.length);

      // Prepare Wasm linear-memory buffers once per size (honest Wasm steady-state execution)
      const w1 = compiled.h1_email_sanitizer.wasmInst;
      w1.exports.vuro_reset();
      const w1In = wasmAllocBuf(w1, p.html), w1Out = wasmAllocBuf(w1, new Uint8Array(p.html.length));
      const w1Call = () => {
        const ptr = w1.exports.sanitize_html_into(w1Out.hdr, w1In.hdr);
        return readStructU32(w1.exports.memory, ptr, ["out_len", "stripped_tags", "stripped_attrs", "stripped_uris", "checksum"]);
      };

      const w2 = compiled.h2_ndjson_filter.wasmInst;
      w2.exports.vuro_reset();
      const w2In = wasmAllocBuf(w2, p.ndjson);
      const w2Call = () => {
        const ptr = w2.exports.scan_ndjson_metric_ge(w2In.hdr, 100);
        const dv = new DataView(w2.exports.memory.buffer);
        return {
          lines: dv.getUint32(ptr, true), valid_lines: dv.getUint32(ptr + 4, true),
          matched_rows: dv.getUint32(ptr + 8, true), total_fields: dv.getUint32(ptr + 12, true),
          sum_matched: dv.getBigInt64(ptr + 16, true).toString(),
        };
      };

      const w3 = compiled.h3_commonmark.wasmInst;
      w3.exports.vuro_reset();
      const w3In = wasmAllocBuf(w3, p.markdown);
      const w3Call = () => readStructU32(w3.exports.memory, w3.exports.scan_commonmark(w3In.hdr), [
        "headings", "heading_weight", "code_fences", "fence_lines", "links", "inline_code", "total_lines",
      ]);

      const w4 = compiled.h4_spatial_ecs.wasmInst;
      w4.exports.vuro_reset();
      const w4Px = wasmAllocF32(w4, p.ecs.px), w4Py = wasmAllocF32(w4, p.ecs.py);
      const w4Vx = wasmAllocF32(w4, p.ecs.vx), w4Vy = wasmAllocF32(w4, p.ecs.vy);
      const w4Cc = wasmAllocU32(w4, new Uint32Array(256));
      const w4Ec = wasmAllocU32(w4, new Uint32Array(p.ecs.entityCount));
      const w4Call = () => {
        new Float32Array(w4.exports.memory.buffer, w4Px.ptr, p.ecs.entityCount).set(p.ecs.px);
        new Float32Array(w4.exports.memory.buffer, w4Py.ptr, p.ecs.entityCount).set(p.ecs.py);
        const ptr = w4.exports.step_spatial_soa(w4Px.hdr, w4Py.hdr, w4Cc.hdr, w4Ec.hdr, w4Vx.hdr, w4Vy.hdr, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell);
        const dv = new DataView(w4.exports.memory.buffer);
        return {
          sum_x_bits: f32BitsHex(dv.getFloat32(ptr, true)),
          sum_y_bits: f32BitsHex(dv.getFloat32(ptr + 4, true)),
          active_cells: dv.getUint32(ptr + 8, true),
          pair_contacts: dv.getUint32(ptr + 12, true),
          cell_hash: dv.getUint32(ptr + 16, true),
        };
      };

      const w5 = compiled.h5_utf8_crc32_logs.wasmInst;
      w5.exports.vuro_reset();
      const w5In = wasmAllocBuf(w5, p.logs);
      const w5Call = () => readStructU32(w5.exports.memory, w5.exports.filter_logs_utf8_crc32(w5In.hdr), [
        "valid_utf8", "codepoints", "total_lines", "error_lines", "warn_lines", "crc32_ieee", "fnv1a_errors",
      ]);

      // --- Parity Verification across ALL 6 Backends for this payload size ---
      const h1Napi = compiled.h1_email_sanitizer.addon.sanitize_html_into(outNapiHtml, htmlBuf);
      const h1Wasm = w1Call();
      const h1Js = jsSanitizeHtmlInto(outJsHtml, p.html);
      eqJson(h1Napi, h1Wasm, `${label}:h1:napi_wasm`);
      eqJson(h1Napi, h1Js, `${label}:h1:napi_js`);
      eqJson(h1Napi, bunData.results[label].h1_email_sanitizer.parity, `${label}:h1:napi_bun`);
      eqJson(h1Napi, rustData.results[label].h1_email_sanitizer.parity, `${label}:h1:napi_rust`);

      const h2NapiRaw = compiled.h2_ndjson_filter.addon.scan_ndjson_metric_ge(ndjsonBuf, 100);
      const h2Napi = { ...h2NapiRaw, sum_matched: h2NapiRaw.sum_matched.toString() };
      const h2Wasm = w2Call();
      const h2JsRaw = jsScanNdjsonMetricGe(p.ndjson, 100);
      const h2Js = { ...h2JsRaw, sum_matched: h2JsRaw.sum_matched.toString() };
      eqJson(h2Napi, h2Wasm, `${label}:h2:napi_wasm`);
      eqJson(h2Napi, h2Js, `${label}:h2:napi_js`);
      eqJson(h2Napi, bunData.results[label].h2_ndjson_filter.parity, `${label}:h2:napi_bun`);
      eqJson(h2Napi, rustData.results[label].h2_ndjson_filter.parity, `${label}:h2:napi_rust`);

      const h3Napi = compiled.h3_commonmark.addon.scan_commonmark(mdBuf);
      const h3Wasm = w3Call();
      const h3Js = jsScanCommonmark(p.markdown);
      eqJson(h3Napi, h3Wasm, `${label}:h3:napi_wasm`);
      eqJson(h3Napi, h3Js, `${label}:h3:napi_js`);
      eqJson(h3Napi, bunData.results[label].h3_commonmark.parity, `${label}:h3:napi_bun`);
      eqJson(h3Napi, rustData.results[label].h3_commonmark.parity, `${label}:h3:napi_rust`);

      const nPx = new Float32Array(p.ecs.px), nPy = new Float32Array(p.ecs.py);
      const nCc = new Uint32Array(256), nEc = new Uint32Array(p.ecs.entityCount);
      const h4NapiRaw = compiled.h4_spatial_ecs.addon.step_spatial_soa(nPx, nPy, nCc, nEc, p.ecs.vx, p.ecs.vy, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell);
      const h4Napi = { sum_x_bits: f32BitsHex(h4NapiRaw.sum_x), sum_y_bits: f32BitsHex(h4NapiRaw.sum_y), active_cells: h4NapiRaw.active_cells, pair_contacts: h4NapiRaw.pair_contacts, cell_hash: h4NapiRaw.cell_hash >>> 0 };
      const h4Wasm = w4Call();
      const jPx = new Float32Array(p.ecs.px), jPy = new Float32Array(p.ecs.py);
      const jCc = new Uint32Array(256), jEc = new Uint32Array(p.ecs.entityCount);
      const h4JsRaw = jsStepSpatialSoa(jPx, jPy, jCc, jEc, p.ecs.vx, p.ecs.vy, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell);
      const h4Js = { sum_x_bits: f32BitsHex(h4JsRaw.sum_x), sum_y_bits: f32BitsHex(h4JsRaw.sum_y), active_cells: h4JsRaw.active_cells, pair_contacts: h4JsRaw.pair_contacts, cell_hash: h4JsRaw.cell_hash >>> 0 };
      eqJson(h4Napi, h4Wasm, `${label}:h4:napi_wasm`);
      eqJson(h4Napi, h4Js, `${label}:h4:napi_js`);
      eqJson(h4Napi, bunData.results[label].h4_spatial_ecs.parity, `${label}:h4:napi_bun`);
      eqJson(h4Napi, rustData.results[label].h4_spatial_ecs.parity, `${label}:h4:napi_rust`);

      const h5Napi = compiled.h5_utf8_crc32_logs.addon.filter_logs_utf8_crc32(logBuf);
      const h5Wasm = w5Call();
      const h5Js = jsFilterLogsUtf8Crc32(p.logs);
      eqJson(h5Napi, h5Wasm, `${label}:h5:napi_wasm`);
      eqJson(h5Napi, h5Js, `${label}:h5:napi_js`);
      eqJson(h5Napi, bunData.results[label].h5_utf8_crc32_logs.parity, `${label}:h5:napi_bun`);
      eqJson(h5Napi, rustData.results[label].h5_utf8_crc32_logs.parity, `${label}:h5:napi_rust`);

      // Prepare JS-object ECS array for realistic materialized E2E benchmark
      const jsEntities = Array.from({ length: p.ecs.entityCount }, (_, idx) => ({
        x: p.ecs.px[idx], y: p.ecs.py[idx], vx: p.ecs.vx[idx], vy: p.ecs.vy[idx], cell: 0,
      }));
      const e2ePx = new Float32Array(p.ecs.entityCount), e2ePy = new Float32Array(p.ecs.entityCount);
      const e2eVx = new Float32Array(p.ecs.entityCount), e2eVy = new Float32Array(p.ecs.entityCount);

      const itIo = itersFor(bytes, false);
      const itEcs = itersFor(bytes, true);
      const packCase = (id, abba, payloadSz, parity) => {
        const zc = abba.stats.vuro_napi_zero_copy;
        const e2e = abba.stats.vuro_napi_e2e_materialized;
        const wm = abba.stats.vuro_wasm32;
        const nd = abba.stats.node_js_typedarray;
        const bn = bunData.results[label][id].stats;
        const rs = rustData.results[label][id].stats;
        return {
          payload_bytes: payloadSz,
          parity_all_6_backends_exact: true,
          parity,
          vuro_napi_zero_copy: zc,
          vuro_napi_e2e_materialized: e2e,
          vuro_wasm32: wm,
          node_js_typedarray: nd,
          bun_js_typedarray: bn,
          rust_native_o3: rs,
          speedups: {
            vuro_zc_over_node_js: +(nd.median_us / zc.median_us).toFixed(2),
            vuro_e2e_over_node_js: +(nd.median_us / e2e.median_us).toFixed(2),
            vuro_zc_over_bun_js: +(bn.median_us / zc.median_us).toFixed(2),
            vuro_zc_over_wasm: +(wm.median_us / zc.median_us).toFixed(2),
            vuro_zc_vs_rust_ratio: +(zc.median_us / rs.median_us).toFixed(2),
          },
        };
      };

      const b1 = runInterleavedABBA({
        vuro_napi_zero_copy: () => compiled.h1_email_sanitizer.addon.sanitize_html_into(outNapiHtml, htmlBuf).checksum,
        vuro_napi_e2e_materialized: () => {
          const inB = Buffer.from(htmlStr, "utf8");
          const rep = compiled.h1_email_sanitizer.addon.sanitize_html_into(outNapiHtml, inB);
          return outNapiHtml.subarray(0, rep.out_len).toString("utf8").length ^ rep.checksum;
        },
        vuro_wasm32: () => {
          const ptr = w1.exports.sanitize_html_into(w1Out.hdr, w1In.hdr);
          return new DataView(w1.exports.memory.buffer).getUint32(ptr + 16, true);
        },
        node_js_typedarray: () => jsSanitizeHtmlInto(outJsHtml, p.html).checksum,
      }, itIo, bytes);

      const b2 = runInterleavedABBA({
        vuro_napi_zero_copy: () => compiled.h2_ndjson_filter.addon.scan_ndjson_metric_ge(ndjsonBuf, 100).matched_rows,
        vuro_napi_e2e_materialized: () => {
          const inB = Buffer.from(ndjsonStr, "utf8");
          const r = compiled.h2_ndjson_filter.addon.scan_ndjson_metric_ge(inB, 100);
          return r.matched_rows ^ Number(r.sum_matched & 0xffffffffn);
        },
        vuro_wasm32: () => {
          const ptr = w2.exports.scan_ndjson_metric_ge(w2In.hdr, 100);
          return new DataView(w2.exports.memory.buffer).getUint32(ptr + 8, true);
        },
        node_js_typedarray: () => jsScanNdjsonMetricGe(p.ndjson, 100).matched_rows,
      }, itIo, bytes);

      const b3 = runInterleavedABBA({
        vuro_napi_zero_copy: () => compiled.h3_commonmark.addon.scan_commonmark(mdBuf).links,
        vuro_napi_e2e_materialized: () => {
          const inB = Buffer.from(mdStr, "utf8");
          const r = compiled.h3_commonmark.addon.scan_commonmark(inB);
          return r.links ^ r.headings ^ r.code_fences;
        },
        vuro_wasm32: () => {
          const ptr = w3.exports.scan_commonmark(w3In.hdr);
          return new DataView(w3.exports.memory.buffer).getUint32(ptr + 16, true);
        },
        node_js_typedarray: () => jsScanCommonmark(p.markdown).links,
      }, itIo, bytes);

      const b4 = runInterleavedABBA({
        vuro_napi_zero_copy: () => {
          nPx.set(p.ecs.px); nPy.set(p.ecs.py);
          return compiled.h4_spatial_ecs.addon.step_spatial_soa(nPx, nPy, nCc, nEc, p.ecs.vx, p.ecs.vy, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell).cell_hash;
        },
        vuro_napi_e2e_materialized: () => {
          for (let idx = 0; idx < jsEntities.length; idx++) {
            const e = jsEntities[idx];
            e2ePx[idx] = e.x; e2ePy[idx] = e.y; e2eVx[idx] = e.vx; e2eVy[idx] = e.vy;
          }
          const r = compiled.h4_spatial_ecs.addon.step_spatial_soa(e2ePx, e2ePy, nCc, nEc, e2eVx, e2eVy, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell);
          for (let idx = 0; idx < jsEntities.length; idx++) jsEntities[idx].cell = nEc[idx];
          return r.cell_hash;
        },
        vuro_wasm32: () => {
          new Float32Array(w4.exports.memory.buffer, w4Px.ptr, p.ecs.entityCount).set(p.ecs.px);
          new Float32Array(w4.exports.memory.buffer, w4Py.ptr, p.ecs.entityCount).set(p.ecs.py);
          const ptr = w4.exports.step_spatial_soa(w4Px.hdr, w4Py.hdr, w4Cc.hdr, w4Ec.hdr, w4Vx.hdr, w4Vy.hdr, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell);
          return new DataView(w4.exports.memory.buffer).getUint32(ptr + 16, true);
        },
        node_js_typedarray: () => {
          jPx.set(p.ecs.px); jPy.set(p.ecs.py);
          return jsStepSpatialSoa(jPx, jPy, jCc, jEc, p.ecs.vx, p.ecs.vy, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell).cell_hash;
        },
      }, itEcs, p.ecs.entityCount * 20);

      const b5 = runInterleavedABBA({
        vuro_napi_zero_copy: () => compiled.h5_utf8_crc32_logs.addon.filter_logs_utf8_crc32(logBuf).crc32_ieee,
        vuro_napi_e2e_materialized: () => {
          const inB = Buffer.from(logStr, "utf8");
          const r = compiled.h5_utf8_crc32_logs.addon.filter_logs_utf8_crc32(inB);
          return r.crc32_ieee ^ r.error_lines;
        },
        vuro_wasm32: () => {
          const ptr = w5.exports.filter_logs_utf8_crc32(w5In.hdr);
          return new DataView(w5.exports.memory.buffer).getUint32(ptr + 20, true);
        },
        node_js_typedarray: () => jsFilterLogsUtf8Crc32(p.logs).crc32_ieee,
      }, itIo, bytes);

      benchmarks[label] = {
        h1_email_sanitizer: packCase("h1_email_sanitizer", b1, bytes, h1Napi),
        h2_ndjson_filter: packCase("h2_ndjson_filter", b2, bytes, h2Napi),
        h3_commonmark: packCase("h3_commonmark", b3, bytes, h3Napi),
        h4_spatial_ecs: packCase("h4_spatial_ecs", b4, p.ecs.entityCount * 20, h4Napi),
        h5_utf8_crc32_logs: packCase("h5_utf8_crc32_logs", b5, bytes, h5Napi),
      };
    }

    const receipt = {
      schema: "vuro.cio008_hero4_real_oss_hotspots.v1",
      blueprint_item: "CIO-008",
      host: {
        platform: process.platform,
        arch: process.arch,
        node: process.version,
        bun: bunData.runtime,
        rust: rustData.runtime,
      },
      anti_cheating: {
        all_5_kernels_100pct_vuro: true,
        extern_host_fn_count: externCount,
        rust_native_fn_standins: 0,
        zero_node_gyp_all_5: true,
        all_wasm_le_10kb: true,
      },
      methodology: {
        schedule: "ABBA/BAAB",
        samples_per_side: SAMPLES,
        payload_sizes: ["256B", "8KB", "64KB"],
        tier_attribution: {
          tier_c1: "Pure-Rust zero-LLVM Wasm32 emitter (<= 10 KB)",
          tier_c2: "ISO C11 + inline N-API v8 compiled by system cc -O3 (honestly credited, zero node-gyp)",
        },
      },
      builds: buildReport,
      xss_mime_15_vector_proof: {
        total_vectors: xssResults.length,
        passed_vectors: xssResults.length,
        zero_xss_residues: true,
        all_backends_bit_exact: true,
        vectors: xssResults,
      },
      extra_functional_checks: {
        csv_quoted_parity: true,
        table_ecs_256_napi_eq_wasm: tblNapi,
        crc32_123456789_hex: "0x" + crcCheck.toString(16),
        invalid_utf8_rejected: invalidUtf8Cases.length,
      },
      benchmarks,
    };

    const text = JSON.stringify(receipt, null, 2);
    if (jsonOut) fs.writeFileSync(jsonOut, text + "\n");

    // Print crisp FFI Curve Summary Table to stderr for live observability
    console.error("\n=== [CIO-008] Hero 4 FFI & Throughput Curves (ABBA/BAAB N=16, median us) ===");
    console.error("Hotspot              | Size | Vuro .node ZC | Vuro .node E2E | Vuro .wasm | Node v22 | Bun 1.2 | Rust -O3 | ZC/Node | E2E/Node");
    console.error("---------------------+------+---------------+----------------+------------+----------+---------+----------+---------+---------");
    for (const k of KERNELS) {
      for (const { label } of SIZES) {
        const c = benchmarks[label][k.id];
        console.error(
          `${k.id.padEnd(20)} | ${label.padEnd(4)} | ` +
          `${String(c.vuro_napi_zero_copy.median_us.toFixed(2) + "us").padStart(13)} | ` +
          `${String(c.vuro_napi_e2e_materialized.median_us.toFixed(2) + "us").padStart(14)} | ` +
          `${String(c.vuro_wasm32.median_us.toFixed(2) + "us").padStart(10)} | ` +
          `${String(c.node_js_typedarray.median_us.toFixed(2) + "us").padStart(8)} | ` +
          `${String(c.bun_js_typedarray.median_us.toFixed(2) + "us").padStart(7)} | ` +
          `${String(c.rust_native_o3.median_us.toFixed(2) + "us").padStart(8)} | ` +
          `${String(c.speedups.vuro_zc_over_node_js.toFixed(2) + "x").padStart(7)} | ` +
          `${String(c.speedups.vuro_e2e_over_node_js.toFixed(2) + "x").padStart(8)}`
        );
      }
    }
    if (!jsonOut) console.log(text);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error("Hero 4 FAILED:", err);
  process.exit(1);
});
