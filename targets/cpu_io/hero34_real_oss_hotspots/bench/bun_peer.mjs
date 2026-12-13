// SPDX-License-Identifier: Apache-2.0
// Bun 1.2.21 idiomatic TypedArray peer benchmark & parity verifier for Hero 4.

import {
  buildPayloads,
  jsFilterLogsUtf8Crc32,
  jsSanitizeHtmlInto,
  jsScanCommonmark,
  jsScanHeaders,
  jsScanNdjsonMetricGe,
  jsStepSpatialSoa,
  XSS_MIME_VECTORS,
  assertZeroXssResidue,
} from "./js_peers.mjs";

const SIZES = [256, 8192, 65536];
const SAMPLES = 16;

function itersFor(sz, hotspot) {
  if (hotspot === "h4_spatial_ecs") {
    return sz <= 256 ? 4000 : sz <= 8192 ? 400 : 80;
  }
  return sz <= 256 ? 1200 : sz <= 8192 ? 80 : 16;
}

function summarize(samplesUs, payloadBytes) {
  const s = [...samplesUs].sort((a, b) => a - b);
  const med = s.length % 2 === 1 ? s[s.length >> 1] : 0.5 * (s[(s.length >> 1) - 1] + s[s.length >> 1]);
  const p95 = s[Math.min(s.length - 1, Math.floor(s.length * 0.95))];
  const min = s[0];
  const mbps = med > 0 ? (payloadBytes / (1024 * 1024)) / (med / 1e6) : 0;
  return { n: s.length, median_us: +med.toFixed(4), p95_us: +p95.toFixed(4), min_us: +min.toFixed(4), throughput_mb_s: +mbps.toFixed(2) };
}

function measure(fn, iters) {
  for (let w = 0; w < 3; w++) {
    for (let k = 0; k < Math.max(4, iters >> 2); k++) fn();
  }
  const out = [];
  for (let s = 0; s < SAMPLES; s++) {
    const t0 = performance.now();
    for (let k = 0; k < iters; k++) fn();
    const elapsedUs = ((performance.now() - t0) * 1000) / iters;
    out.push(elapsedUs);
  }
  return out;
}

function f32BitsHex(v) {
  const dv = new DataView(new ArrayBuffer(4));
  dv.setFloat32(0, v, true);
  return "0x" + dv.getUint32(0, true).toString(16).padStart(8, "0");
}

function main() {
  const enc = new TextEncoder();
  const dec = new TextDecoder();

  // Verify 15 XSS/MIME vectors in Bun too
  const xssChecksums = {};
  for (const v of XSS_MIME_VECTORS) {
    const raw = enc.encode(v.html);
    const out = new Uint8Array(raw.length);
    const rep = jsSanitizeHtmlInto(out, raw);
    const clean = dec.decode(out.subarray(0, rep.out_len));
    assertZeroXssResidue(clean, v.id);
    xssChecksums[v.id] = { out_len: rep.out_len, checksum: rep.checksum >>> 0 };
    if (v.mime) {
      const m = jsScanHeaders(enc.encode(v.mime));
      xssChecksums[v.id].mime = m;
    }
  }

  const results = {};
  for (const sz of SIZES) {
    const p = buildPayloads(sz);
    const label = sz === 256 ? "256B" : sz === 8192 ? "8KB" : "64KB";
    const outHtml = new Uint8Array(p.html.length);
    const px = new Float32Array(p.ecs.px);
    const py = new Float32Array(p.ecs.py);
    const cellCounts = new Uint32Array(p.ecs.gridDim * p.ecs.gridDim);
    const entityCells = new Uint32Array(p.ecs.entityCount);

    // Parity snapshots (fresh initial ECS state!)
    const h1Rep = jsSanitizeHtmlInto(outHtml, p.html);
    const h2Rep = jsScanNdjsonMetricGe(p.ndjson, 100);
    const h3Rep = jsScanCommonmark(p.markdown);
    px.set(p.ecs.px); py.set(p.ecs.py);
    const h4Rep = jsStepSpatialSoa(px, py, cellCounts, entityCells, p.ecs.vx, p.ecs.vy, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell);
    const h5Rep = jsFilterLogsUtf8Crc32(p.logs);

    let sink = 0;
    const t1 = measure(() => { sink ^= jsSanitizeHtmlInto(outHtml, p.html).checksum; }, itersFor(sz, "h1"));
    const t2 = measure(() => { sink ^= jsScanNdjsonMetricGe(p.ndjson, 100).matched_rows; }, itersFor(sz, "h2"));
    const t3 = measure(() => { sink ^= jsScanCommonmark(p.markdown).links; }, itersFor(sz, "h3"));
    const t4 = measure(() => {
      px.set(p.ecs.px); py.set(p.ecs.py);
      sink ^= jsStepSpatialSoa(px, py, cellCounts, entityCells, p.ecs.vx, p.ecs.vy, p.ecs.dt, p.ecs.worldSize, p.ecs.gridDim, p.ecs.invCell).cell_hash;
    }, itersFor(sz, "h4_spatial_ecs"));
    const t5 = measure(() => { sink ^= jsFilterLogsUtf8Crc32(p.logs).crc32_ieee; }, itersFor(sz, "h5"));

    results[label] = {
      size_bytes: sz,
      sink: sink >>> 0,
      h1_email_sanitizer: { stats: summarize(t1, sz), parity: h1Rep },
      h2_ndjson_filter: { stats: summarize(t2, sz), parity: { ...h2Rep, sum_matched: h2Rep.sum_matched.toString() } },
      h3_commonmark: { stats: summarize(t3, sz), parity: h3Rep },
      h4_spatial_ecs: {
        stats: summarize(t4, p.ecs.entityCount * 20),
        parity: {
          sum_x_bits: f32BitsHex(h4Rep.sum_x),
          sum_y_bits: f32BitsHex(h4Rep.sum_y),
          active_cells: h4Rep.active_cells,
          pair_contacts: h4Rep.pair_contacts,
          cell_hash: h4Rep.cell_hash >>> 0,
        },
      },
      h5_utf8_crc32_logs: { stats: summarize(t5, sz), parity: h5Rep },
    };
  }

  console.log(JSON.stringify({
    runtime: typeof Bun !== "undefined" ? `bun-${Bun.version}` : `node-${process.version}`,
    samples: SAMPLES,
    xss_checksums: xssChecksums,
    results,
  }));
}

main();
