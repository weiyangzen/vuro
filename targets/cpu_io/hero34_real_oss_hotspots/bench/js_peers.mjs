// SPDX-License-Identifier: Apache-2.0
// Idiomatic TypedArray JS peers (shared identically by Node.js v22 & Bun 1.2),
// deterministic 256 B / 8 KB / 64 KB payload builders, and 15-vector XSS/MIME corpus.

// Precomputed 256-entry IEEE 802.3 CRC32 table (idiomatic fast JS, zero handicapping)
const CRC32_TABLE = new Uint32Array(256);
for (let i = 0; i < 256; i++) {
  let c = i;
  for (let b = 0; b < 8; b++) {
    c = (c & 1) ? ((c >>> 1) ^ 0xedb88320) : (c >>> 1);
  }
  CRC32_TABLE[i] = c >>> 0;
}

const toLower = (b) => (b >= 65 && b <= 90 ? b + 32 : b);
const isTagChar = (b) =>
  (b >= 97 && b <= 122) || (b >= 65 && b <= 90) || (b >= 48 && b <= 57);
const isWs = (b) =>
  b === 32 || b === 9 || b === 13 || b === 10 || b === 12 || b === 11;

function hashCi(buf, s, e) {
  let h = 2166136261;
  const lim = e < buf.length ? e : buf.length;
  for (let k = s; k < lim; k++) {
    h = Math.imul(h ^ toLower(buf[k]), 16777619) >>> 0;
  }
  return h;
}

function isBlockDangerTag(h, n) {
  return (
    (n === 6 && (h === 0x203e6faa || h === 0xd00085a1 || h === 0xb8c60cba || h === 0x23375d91)) ||
    (n === 5 && (h === 0xac307ed6 || h === 0x9865b509)) ||
    (n === 3 && h === 0xe7478ea1) ||
    (n === 4 && h === 0xee88998f) ||
    (n === 8 && (h === 0x53c9eb91 || h === 0x694aaa0b || h === 0x7faa0ede || h === 0xd6aab9fb))
  );
}

function isSafeTag(h, n) {
  if (n === 1) {
    return (
      h === 0xf50c43ef || h === 0xe40c292c || h === 0xe70c2de5 ||
      h === 0xec0c35c4 || h === 0xf00c3c10 || h === 0xf60c4582
    );
  }
  if (n === 2) {
    return (
      h === 0x4f2bc4b5 || h === 0x4f3acf3f || h === 0x401a63f7 ||
      h === 0x5f433734 || h === 0x633432f6 || h === 0x4031bd46 ||
      h === 0x47455003 || h === 0x3d454045 || h === 0x41454691 ||
      h === 0x903b3592 || h === 0x8f3b33ff || h === 0x8e3b326c ||
      h === 0x8d3b30d9 || h === 0x8c3b2f46 || h === 0x8b3b2db3
    );
  }
  if (n === 3) {
    return (
      h === 0xe562ab48 || h === 0x84e72504 || h === 0xdc4e3915 ||
      h === 0xca4e1cbf || h === 0x4a7ab7e6
    );
  }
  if (n === 4) return h === 0x290182c1 || h === 0xf9316cf4;
  if (n === 5) {
    return h === 0xa2c4f48c || h === 0x4a9c9bdf || h === 0xaa108e99 || h === 0x8b7cd36b;
  }
  return (n === 6 && h === 0xc51f5d7a) || (n === 10 && h === 0xe18d189e);
}

function isSafeAttr(h, n) {
  if (n === 2) return h === 0x37386ae0;
  if (n === 3) return h === 0xd33ce1c9 || h === 0x1b25585c || h === 0xe962b194 || h === 0x48f48d74;
  if (n === 4) return h === 0x9aa418d8 || h === 0x70ea3b55 || h === 0x8d39bde6 || h === 0x0fff3219;
  if (n === 5) return h === 0x9865b509 || h === 0xab3e0bff || h === 0x95876e1f || h === 0x602c63de;
  if (n === 6) return h === 0xd5bdbb42 || h === 0x5a9dcfe2 || h === 0x1f523237 || h === 0x32608848;
  return n === 7 && (h === 0xe145f275 || h === 0x63df422f);
}

function isDangerousUri(buf, s, e, strictUrl) {
  let k = s, h = 2166136261, slen = 0, sawColon = false, sawEntity = false;
  const lim = e < buf.length ? e : buf.length;
  while (k < lim) {
    const b = buf[k];
    if (b <= 32) { k++; }
    else if (b === 58) { sawColon = true; break; }
    else if (b === 47 || b === 63 || b === 35) { break; }
    else if (b === 38) { sawEntity = true; k++; }
    else { h = Math.imul(h ^ toLower(b), 16777619) >>> 0; slen++; k++; }
  }
  if (strictUrl && sawEntity) return true;
  if (!sawColon) return false;
  const bad =
    (slen === 10 && (h === 0x8180454a || h === 0x4a6de258)) ||
    (slen === 8 && h === 0xc4f53d9e) ||
    (slen === 4 && (h === 0xd872e2a5 || h === 0xaaea5743)) ||
    (slen === 5 && h === 0xdc3d060d);
  if (bad) return true;
  if (strictUrl) {
    const ok =
      (slen === 4 && h === 0xc96448a5) || (slen === 5 && h === 0xdedea8e2) ||
      (slen === 6 && h === 0x4e6f13d3) || (slen === 3 && h === 0xbf01f77a);
    return !ok;
  }
  return false;
}

// --- Hotspot 1 JS Peer: RFC 5322/MIME + Zero-XSS HTML Email Sanitizer ---
export function jsFindBodyOffset(buf) {
  const n = buf.length;
  let i = 0, lineLen = 0;
  while (i < n) {
    const b = buf[i];
    if (b === 13 && i + 1 < n && buf[i + 1] === 10) {
      if (lineLen === 0) return i + 2;
      lineLen = 0; i += 2;
    } else if (b === 10) {
      if (lineLen === 0) return i + 1;
      lineLen = 0; i++;
    } else { lineLen++; i++; }
  }
  return n;
}

export function jsScanHeaders(buf) {
  const n = buf.length;
  let headers = 0, folded = 0, bodyOff = n, hasCrlf = 0, i = 0;
  while (i < n) {
    const ls = i;
    let le = i, sawColon = false;
    while (le < n && buf[le] !== 13 && buf[le] !== 10) {
      if (buf[le] === 58) sawColon = true;
      le++;
    }
    let nextI = n;
    if (le < n && buf[le] === 13 && le + 1 < n && buf[le + 1] === 10) {
      hasCrlf = 1; nextI = le + 2;
    } else if (le < n) { nextI = le + 1; }
    if (le === ls) { bodyOff = nextI; break; }
    const first = buf[ls];
    if (first === 32 || first === 9) folded++;
    else if (sawColon) headers++;
    i = nextI;
  }
  let parts = 0, j = jsFindBodyOffset(buf);
  while (j < n) {
    const ls = j;
    let le = j;
    while (le < n && buf[le] !== 13 && buf[le] !== 10) le++;
    const llen = le - ls;
    if (llen >= 3 && buf[ls] === 45 && buf[ls + 1] === 45 && buf[ls + 2] !== 32) {
      const closing = llen >= 4 && buf[le - 1] === 45 && buf[le - 2] === 45;
      if (!closing) parts++;
    }
    j = (le < n && buf[le] === 13 && le + 1 < n && buf[le + 1] === 10) ? le + 2 : (le < n ? le + 1 : n);
  }
  return { header_count: headers, folded_lines: folded, body_offset: bodyOff, mime_parts: parts, has_crlf: hasCrlf };
}

export function jsSanitizeHtmlInto(out, buf) {
  const n = buf.length, outCap = out.length;
  let i = 0, w = 0, strippedTags = 0, strippedAttrs = 0, strippedUris = 0;
  const emit = (c) => { if (w < outCap) { out[w++] = c; } };

  while (i < n) {
    const b = buf[i];
    if (b !== 60) { emit(b); i++; continue; }
    let p = i + 1, isClose = false;
    if (p < n && buf[p] === 47) { isClose = true; p++; }
    const ns = p;
    while (p < n && isTagChar(buf[p])) p++;
    const tlen = p - ns;
    const thash = hashCi(buf, ns, p);

    if (tlen === 0 || (p < n && buf[p] === 60)) {
      strippedTags++;
      if (p < n && buf[p] === 60) { i = p; }
      else {
        let q = p;
        while (q < n && buf[q] !== 62 && buf[q] !== 60) q++;
        i = (q < n && buf[q] === 62) ? q + 1 : (q > i ? q : i + 1);
      }
    } else if (!isClose && isBlockDangerTag(thash, tlen)) {
      strippedTags++;
      let gt = p, inQ = 0;
      while (gt < n && (inQ !== 0 || buf[gt] !== 62)) {
        const c = buf[gt];
        if (inQ === 0 && (c === 34 || c === 39)) inQ = c;
        else if (inQ !== 0 && c === inQ) inQ = 0;
        gt++;
      }
      let s = gt < n ? gt + 1 : n;
      let nextPos = n;
      while (s < n) {
        if (buf[s] === 60 && s + 1 < n && buf[s + 1] === 47) {
          const cs = s + 2;
          let ce = cs;
          while (ce < n && isTagChar(buf[ce])) ce++;
          if (ce - cs === tlen && hashCi(buf, cs, ce) === thash) {
            let j = ce;
            while (j < n && buf[j] !== 62) j++;
            nextPos = j < n ? j + 1 : n;
            break;
          }
        }
        s++;
      }
      i = nextPos;
    } else if (!isSafeTag(thash, tlen)) {
      strippedTags++;
      let gt = p, inQ = 0, hitLt = false;
      while (gt < n && !hitLt && (inQ !== 0 || buf[gt] !== 62)) {
        const c = buf[gt];
        if (inQ === 0 && c === 60) { hitLt = true; break; }
        else if (inQ === 0 && (c === 34 || c === 39)) inQ = c;
        else if (inQ !== 0 && c === inQ) inQ = 0;
        gt++;
      }
      i = hitLt ? gt : (gt < n ? gt + 1 : n);
    } else if (isClose) {
      let gt = p, hitLt = false;
      while (gt < n && buf[gt] !== 62) {
        if (buf[gt] === 60) { hitLt = true; break; }
        gt++;
      }
      if (hitLt || gt >= n) { strippedTags++; i = gt; }
      else {
        emit(60); emit(47);
        for (let k = ns; k < p; k++) emit(toLower(buf[k]));
        emit(62);
        i = gt + 1;
      }
    } else {
      const markW = w;
      emit(60);
      for (let k = ns; k < p; k++) emit(toLower(buf[k]));
      let cur = p, closed = false, aborted = false;
      while (cur < n && !closed && !aborted) {
        while (cur < n && isWs(buf[cur])) cur++;
        if (cur >= n || buf[cur] === 60) { aborted = true; }
        else if (buf[cur] === 62) { closed = true; cur++; }
        else if (buf[cur] === 47 && cur + 1 < n && buf[cur + 1] === 62) { closed = true; cur += 2; }
        else {
          const asPos = cur;
          while (cur < n && (isTagChar(buf[cur]) || buf[cur] === 45 || buf[cur] === 95 || buf[cur] === 58)) cur++;
          const aePos = cur, alen = aePos - asPos;
          if (alen === 0) { cur++; continue; }
          while (cur < n && isWs(buf[cur])) cur++;
          let hasVal = false, vs = cur, ve = cur, wasQuoted = false;
          if (cur < n && buf[cur] === 61) {
            hasVal = true; cur++;
            while (cur < n && isWs(buf[cur])) cur++;
            if (cur < n && (buf[cur] === 34 || buf[cur] === 39)) {
              const q = buf[cur++]; wasQuoted = true; vs = cur;
              while (cur < n && buf[cur] !== q) cur++;
              ve = cur; if (cur < n) cur++;
            } else {
              vs = cur;
              while (cur < n && !isWs(buf[cur]) && buf[cur] !== 62 && buf[cur] !== 60) cur++;
              ve = cur;
            }
          }
          const ahash = hashCi(buf, asPos, aePos);
          const isEvent = alen >= 3 && toLower(buf[asPos]) === 111 && toLower(buf[asPos + 1]) === 110;
          if (isEvent || !isSafeAttr(ahash, alen)) { strippedAttrs++; }
          else {
            const urlAttr = (alen === 4 && ahash === 0x9aa418d8) || (alen === 3 && ahash === 0xd33ce1c9);
            if (hasVal && isDangerousUri(buf, vs, ve, urlAttr)) { strippedUris++; }
            else {
              emit(32);
              for (let ak = asPos; ak < aePos; ak++) emit(toLower(buf[ak]));
              if (hasVal) {
                emit(61);
                if (wasQuoted) emit(34);
                for (let vk = vs; vk < ve; vk++) {
                  const vc = buf[vk];
                  if (vc !== 60 && vc !== 62 && vc !== 34) emit(vc);
                }
                if (wasQuoted) emit(34);
              }
            }
          }
        }
      }
      if (closed) emit(62);
      else { w = markW; strippedTags++; }
      i = cur;
    }
  }
  let cksum = 2166136261;
  for (let ci = 0; ci < w; ci++) cksum = Math.imul(cksum ^ out[ci], 16777619) >>> 0;
  return { out_len: w, stripped_tags: strippedTags, stripped_attrs: strippedAttrs, stripped_uris: strippedUris, checksum: cksum };
}

// --- Hotspot 2 JS Peer: Streaming NDJSON & CSV Filter ---
export function jsFilterCsvColGe(buf, targetCol, threshold) {
  const n = buf.length;
  let lines = 0, validLines = 0, matched = 0, totalFields = 0, sumMatched = 0n, i = 0;
  while (i < n) {
    const ls = i;
    let le = i;
    while (le < n && buf[le] !== 10) le++;
    const ce = (le > ls && buf[le - 1] === 13) ? le - 1 : le;
    if (ce > ls) {
      lines++;
      let col = 0, fields = 1, inQ = false, p = ls;
      let hasDigits = false, neg = false, acc = 0, badNum = false;
      while (p < ce) {
        const b = buf[p];
        if (inQ) {
          if (b === 34) {
            if (p + 1 < ce && buf[p + 1] === 34) p += 2;
            else { inQ = false; p++; }
          } else p++;
        } else if (b === 34) { inQ = true; p++; }
        else if (b === 44) { col++; fields++; p++; }
        else {
          if (col === targetCol && !badNum) {
            if (b === 45 && !hasDigits && !neg) neg = true;
            else if (b >= 48 && b <= 57) { hasDigits = true; acc = (acc * 10 + (b - 48)) | 0; }
            else if (b !== 32 && b !== 9 && b !== 43) badNum = true;
          }
          p++;
        }
      }
      if (!inQ) {
        validLines++; totalFields += fields;
        if (hasDigits && !badNum) {
          const val = neg ? -acc : acc;
          if (val >= threshold) { matched++; sumMatched += BigInt(val); }
        }
      }
    }
    i = le < n ? le + 1 : n;
  }
  return { lines, valid_lines: validLines, matched_rows: matched, total_fields: totalFields, sum_matched: sumMatched };
}

export function jsScanNdjsonMetricGe(buf, threshold) {
  const n = buf.length;
  let lines = 0, validLines = 0, matched = 0, totalFields = 0, sumMatched = 0n, i = 0;
  while (i < n) {
    const ls = i;
    let le = i;
    while (le < n && buf[le] !== 10) le++;
    const ce = (le > ls && buf[le - 1] === 13) ? le - 1 : le;
    if (ce > ls) {
      lines++;
      let p = ls, depth = 0, sawObj = false, malformed = false, inStr = false;
      let fields = 0, foundVal = false, metricVal = 0;
      while (p < ce && !malformed) {
        const b = buf[p];
        if (inStr) {
          if (b === 92) { if (p + 1 < ce) p += 2; else malformed = true; }
          else if (b === 34) { inStr = false; p++; }
          else p++;
        } else if (b === 34) {
          if (depth === 1 && p + 4 < ce && buf[p + 1] === 118 && buf[p + 2] === 97 && buf[p + 3] === 108 && buf[p + 4] === 34) {
            let q = p + 5;
            while (q < ce && (buf[q] === 32 || buf[q] === 9)) q++;
            if (q < ce && buf[q] === 58) {
              fields++; q++;
              while (q < ce && (buf[q] === 32 || buf[q] === 9)) q++;
              let neg = false;
              if (q < ce && buf[q] === 45) { neg = true; q++; }
              let acc = 0, digs = 0;
              while (q < ce && buf[q] >= 48 && buf[q] <= 57) { acc = (acc * 10 + (buf[q] - 48)) | 0; digs++; q++; }
              if (digs > 0) { foundVal = true; metricVal = neg ? -acc : acc; }
              p = q; continue;
            }
          }
          inStr = true; p++;
        } else if (b === 123) { depth++; sawObj = true; p++; }
        else if (b === 125) { depth--; if (depth < 0) malformed = true; p++; }
        else if (b === 58) { fields++; p++; }
        else p++;
      }
      if (!malformed && !inStr && sawObj && depth === 0) {
        validLines++; totalFields += fields;
        if (foundVal && metricVal >= threshold) { matched++; sumMatched += BigInt(metricVal); }
      }
    }
    i = le < n ? le + 1 : n;
  }
  return { lines, valid_lines: validLines, matched_rows: matched, total_fields: totalFields, sum_matched: sumMatched };
}

// --- Hotspot 3 JS Peer: CommonMark Fence / Heading / Link Scanner ---
export function jsScanCommonmark(buf) {
  const n = buf.length;
  let headings = 0, headingWeight = 0, codeFences = 0, fenceLines = 0, links = 0, inlineCode = 0, totalLines = 0;
  let inFence = false, fenceCh = 0, fenceLen = 0, i = 0;
  while (i < n) {
    const ls = i;
    let le = i;
    while (le < n && buf[le] !== 10) le++;
    const ce = (le > ls && buf[le - 1] === 13) ? le - 1 : le;
    totalLines++;
    let p = ls, indent = 0;
    while (p < ce && buf[p] === 32 && indent < 3) { p++; indent++; }
    let handledFence = false;
    if (p < ce && (buf[p] === 96 || buf[p] === 126)) {
      const ch = buf[p];
      let q = p;
      while (q < ce && buf[q] === ch) q++;
      const run = q - p;
      if (run >= 3) {
        if (!inFence) {
          let infoOk = true;
          if (ch === 96) { for (let r = q; r < ce; r++) if (buf[r] === 96) { infoOk = false; break; } }
          if (infoOk) { inFence = true; fenceCh = ch; fenceLen = run; codeFences++; handledFence = true; }
        } else if (ch === fenceCh && run >= fenceLen) {
          let onlyWs = true;
          for (let r = q; r < ce; r++) if (buf[r] !== 32 && buf[r] !== 9) { onlyWs = false; break; }
          if (onlyWs) { inFence = false; handledFence = true; }
        }
      }
    }
    if (!handledFence) {
      if (inFence) { fenceLines++; }
      else {
        let scanStart = p;
        if (p < ce && buf[p] === 35) {
          let q = p;
          while (q < ce && buf[q] === 35) q++;
          const hlen = q - p;
          if (hlen >= 1 && hlen <= 6 && (q === ce || buf[q] === 32 || buf[q] === 9)) {
            headings++; headingWeight += hlen; scanStart = q;
          }
        }
        let k = scanStart;
        while (k < ce) {
          const b = buf[k];
          if (b === 92 && k + 1 < ce) { k += 2; }
          else if (b === 96) {
            let run = 0;
            while (k < ce && buf[k] === 96) { run++; k++; }
            let cp = k, closed = false;
            while (cp < ce && !closed) {
              if (buf[cp] === 96) {
                let crun = 0;
                while (cp < ce && buf[cp] === 96) { crun++; cp++; }
                if (crun === run) closed = true;
              } else cp++;
            }
            if (closed) { inlineCode++; k = cp; }
          } else if (b === 91) {
            let q = k + 1, foundRb = false;
            while (q < ce && !foundRb) {
              if (buf[q] === 92 && q + 1 < ce) q += 2;
              else if (buf[q] === 93) foundRb = true;
              else if (buf[q] === 91) q = ce;
              else q++;
            }
            if (foundRb && q > k + 1 && q + 2 < ce && buf[q + 1] === 40) {
              let u = q + 2, foundRp = false;
              while (u < ce && !foundRp) { if (buf[u] === 41) foundRp = true; else u++; }
              if (foundRp && u > q + 2) { links++; k = u + 1; } else k++;
            } else k++;
          } else k++;
        }
      }
    }
    i = le < n ? le + 1 : n;
  }
  return { headings, heading_weight: headingWeight, code_fences: codeFences, fence_lines: fenceLines, links, inline_code: inlineCode, total_lines: totalLines };
}

// --- Hotspot 4 JS Peer: 2D Spatial-Hash ECS (Idiomatic Float32Array SoA) ---
export function jsStepSpatialSoa(px, py, cellCounts, entityCells, vx, vy, dt, worldSize, gridDim, invCell) {
  cellCounts.fill(0);
  const fDt = Math.fround(dt), fWorld = Math.fround(worldSize), fInv = Math.fround(invCell);
  const maxC = gridDim - 1;
  const nCells = cellCounts.length;
  let cellHash = 2166136261;
  let sumX = 0, sumY = 0;
  for (let i = 0; i < px.length; i++) {
    let nx = Math.fround(px[i] + Math.fround(vx[i] * fDt));
    let ny = Math.fround(py[i] + Math.fround(vy[i] * fDt));
    if (nx >= fWorld) nx = Math.fround(nx - fWorld);
    if (nx < 0) nx = Math.fround(nx + fWorld);
    if (ny >= fWorld) ny = Math.fround(ny - fWorld);
    if (ny < 0) ny = Math.fround(ny + fWorld);
    px[i] = nx; py[i] = ny;
    let cx = Math.trunc(Math.fround(nx * fInv)) | 0;
    let cy = Math.trunc(Math.fround(ny * fInv)) | 0;
    if (cx < 0) cx = 0; else if (cx > maxC) cx = maxC;
    if (cy < 0) cy = 0; else if (cy > maxC) cy = maxC;
    const bucket = (cy * gridDim + cx) >>> 0;
    entityCells[i] = bucket;
    if (bucket < nCells) cellCounts[bucket]++;
    cellHash = Math.imul(cellHash ^ bucket, 16777619) >>> 0;
    sumX = Math.fround(sumX + nx);
    sumY = Math.fround(sumY + ny);
  }
  let activeCells = 0, pairContacts = 0;
  for (let c = 0; c < nCells; c++) {
    const cnt = cellCounts[c];
    if (cnt > 0) {
      activeCells++;
      if (cnt > 1) pairContacts = (pairContacts + (((cnt * (cnt - 1)) >>> 1))) >>> 0;
    }
  }
  return { sum_x: sumX, sum_y: sumY, active_cells: activeCells, pair_contacts: pairContacts, cell_hash: cellHash };
}

// --- Hotspot 5 JS Peer: Strict RFC 3629 UTF-8 + IEEE CRC32 (256-entry LUT) + Log Filter ---
export function jsFilterLogsUtf8Crc32(buf) {
  const n = buf.length;
  let validUtf8 = 1, codepoints = 0, totalLines = 0, errorLines = 0, warnLines = 0;
  let crc = 0xffffffff, fnvErr = 2166136261, i = 0;
  while (i < n) {
    const ls = i;
    let le = i, hasError = false, hasWarn = false, lineFnv = 2166136261;
    while (le < n && buf[le] !== 10) {
      const b = buf[le];
      crc = (crc >>> 8) ^ CRC32_TABLE[(crc ^ b) & 0xff];
      lineFnv = Math.imul(lineFnv ^ b, 16777619) >>> 0;
      if (!hasError && b === 69 && le + 4 < n && buf[le + 1] === 82 && buf[le + 2] === 82 && buf[le + 3] === 79 && buf[le + 4] === 82) {
        hasError = true;
      } else if (!hasWarn && b === 87 && le + 3 < n && buf[le + 1] === 65 && buf[le + 2] === 82 && buf[le + 3] === 78) {
        hasWarn = true;
      }
      le++;
    }
    if (le < n) crc = (crc >>> 8) ^ CRC32_TABLE[(crc ^ 10) & 0xff];
    const endLine = le < n ? le + 1 : n;
    let p = ls;
    while (p < endLine) {
      const b0 = buf[p];
      if (b0 < 0x80) { codepoints++; p++; }
      else if (b0 >= 0xc2 && b0 <= 0xdf && p + 1 < endLine && (buf[p + 1] & 0xc0) === 0x80) { codepoints++; p += 2; }
      else if (
        b0 >= 0xe0 && b0 <= 0xef && p + 2 < endLine &&
        (buf[p + 1] & 0xc0) === 0x80 && (buf[p + 2] & 0xc0) === 0x80 &&
        !(b0 === 0xe0 && buf[p + 1] < 0xa0) && !(b0 === 0xed && buf[p + 1] >= 0xa0)
      ) { codepoints++; p += 3; }
      else if (
        b0 >= 0xf0 && b0 <= 0xf4 && p + 3 < endLine &&
        (buf[p + 1] & 0xc0) === 0x80 && (buf[p + 2] & 0xc0) === 0x80 && (buf[p + 3] & 0xc0) === 0x80 &&
        !(b0 === 0xf0 && buf[p + 1] < 0x90) && !(b0 === 0xf4 && buf[p + 1] >= 0x90)
      ) { codepoints++; p += 4; }
      else { validUtf8 = 0; p++; }
    }
    if (le > ls) {
      totalLines++;
      if (hasError) { errorLines++; fnvErr = Math.imul(fnvErr ^ lineFnv, 16777619) >>> 0; }
      else if (hasWarn) warnLines++;
    }
    i = endLine;
  }
  return {
    valid_utf8: validUtf8, codepoints, total_lines: totalLines,
    error_lines: errorLines, warn_lines: warnLines,
    crc32_ieee: (crc ^ 0xffffffff) >>> 0, fnv1a_errors: fnvErr,
  };
}

// --- Deterministic Payload Generators (Exact 256 B, 8 KB, 64 KB) ---
const ENC = new TextEncoder();

function repeatToBytes(chunkStr, targetBytes) {
  let s = "";
  while (ENC.encode(s).length < targetBytes) s += chunkStr;
  const raw = ENC.encode(s);
  // Trim cleanly at newline or tag boundary <= targetBytes, then pad with safe spaces to exact targetBytes
  const out = new Uint8Array(targetBytes);
  let cut = targetBytes;
  while (cut > 0 && raw[cut - 1] !== 10 && raw[cut - 1] !== 62) cut--;
  if (cut < Math.floor(targetBytes * 0.6)) cut = targetBytes;
  out.set(raw.subarray(0, cut), 0);
  for (let i = cut; i < targetBytes; i++) out[i] = 32;
  return out;
}

export function buildPayloads(sizeBytes) {
  const htmlChunk =
    '<div class="m"><p>Hello <b>Vuro</b></p><ScRiPt>alert(1)</ScRiPt>' +
    '<img src="https://vuro.dev/a.png" onerror=alert(2) alt="ok">' +
    '<a href="javascript:alert(3)" title="t">Go</a><iframe src="https://x.test">bad</iframe></div>\n';
  const html = repeatToBytes(htmlChunk, sizeBytes);

  const ndjsonChunk =
    '{"id":1,"svc":"edge","val":420,"ok":true}\n' +
    '{"id":2,"svc":"mail","val":45,"ok":true}\n' +
    '{"id":3,"svc":"core","val":910,"ok":false}\n' +
    '{"id":4,"svc":"auth","val":-12,"ok":true}\n';
  const ndjson = repeatToBytes(ndjsonChunk, sizeBytes);

  const mdChunk =
    '# Heading One\nParagraph with `code()` and [Vuro](https://vuro.dev) link.\n' +
    '```vuro\n# Not a heading inside fence\n[not](link)\n```\n## Subheading Two\nText [doc](/a) `x`.\n';
  const markdown = repeatToBytes(mdChunk, sizeBytes);

  const logChunk =
    '2026-12-12T10:00:01Z INFO  worker ready \u2713 cafe\u00e9 \u65e5\u672c\u8a9e\n' +
    '2026-12-12T10:00:02Z WARN  queue depth=64 \u26a0\n' +
    '2026-12-12T10:00:03Z ERROR timeout peer=10.0.0.4 retry=3\n' +
    '2026-12-12T10:00:04Z INFO  flushed batch ok\n';
  const logs = repeatToBytes(logChunk, sizeBytes);

  // Hotspot 4 ECS: exact payload footprint (4 float32 + 1 uint32 = 20 B per entity; 256B->16, 8KB->416, 64KB->3280)
  const entityCount = Math.max(16, Math.floor(sizeBytes / 20));
  const gridDim = 16;
  const px = new Float32Array(entityCount);
  const py = new Float32Array(entityCount);
  const vx = new Float32Array(entityCount);
  const vy = new Float32Array(entityCount);
  for (let i = 0; i < entityCount; i++) {
    px[i] = Math.fround(((i * 17) % 64) + 0.5);
    py[i] = Math.fround(((i * 29) % 64) + 0.25);
    vx[i] = Math.fround((((i * 7) % 9) - 4) * 0.5);
    vy[i] = Math.fround((((i * 11) % 9) - 4) * 0.5);
  }
  return {
    sizeBytes,
    html,
    ndjson,
    markdown,
    logs,
    ecs: { entityCount, gridDim, worldSize: 64.0, dt: 0.25, invCell: 0.25, px, py, vx, vy },
  };
}

// --- 15-Vector Adversarial XSS & RFC 5322/MIME Corpus ---
export const XSS_MIME_VECTORS = [
  { id: "V01_mixed_case_script", html: "<ScRiPt>alert(1)</ScRiPt><p>Hello</p>", expectContains: "<p>Hello</p>" },
  { id: "V02_nested_scr_script", html: "<scr<script>ipt>alert(1)</script><p>ok</p>", expectContains: "<p>ok</p>" },
  { id: "V03_double_lt_script", html: "<<script>alert(1)//<</script><b>safe</b>", expectContains: "<b>safe</b>" },
  { id: "V04_unclosed_script", html: "<script>alert(document.cookie)", expectContains: "" },
  { id: "V05_img_onerror_unquoted", html: '<img src="https://example.org/a.png" onerror=alert(1) alt="img">', expectContains: 'src="https://example.org/a.png"' },
  { id: "V06_multi_inline_events", html: '<div onclick="alert(1)" ONMOUSEOVER=\'alert(2)\' id="d1">Hi</div>', expectContains: '<div id="d1">Hi</div>' },
  { id: "V07_javascript_uri", html: '<a href="javascript:alert(1)">Click</a>', expectContains: "<a>Click</a>" },
  { id: "V08_tab_mixed_js_uri", html: '<a href="  \tJaVa\nScRiPt:alert(1)">Tab</a>', expectContains: "<a>Tab</a>" },
  { id: "V09_entity_js_uri", html: '<a href="&#106;avascript:alert(1)">Ent</a>', expectContains: "<a>Ent</a>" },
  { id: "V10_vbscript_uri", html: '<a href="vbscript:alert(1)">VB</a>', expectContains: "<a>VB</a>" },
  { id: "V11_data_html_uri", html: '<a href="data:text/html,<script>alert(1)</script>">Data</a>', expectContains: "<a>Data</a>" },
  { id: "V12_iframe_strip", html: '<iframe src="https://evil.test/x">bad</iframe><p>Good</p>', expectContains: "<p>Good</p>" },
  { id: "V13_object_embed_strip", html: '<object data="x.swf">bad</object><embed src="y.swf"><span>Clean</span>', expectContains: "<span>Clean</span>" },
  { id: "V14_svg_style_meta_form", html: '<svg onload=alert(1)><script>1</script></svg><style>body{background:url(javascript:alert(1))}</style><meta http-equiv="refresh" content="0;url=javascript:alert(1)"><form action="javascript:alert(1)"><input onfocus=alert(1)></form><p>End</p>', expectContains: "<p>End</p>" },
  {
    id: "V15_rfc5322_folded_mime_xss",
    mime:
      "From: sender@example.org\r\n" +
      "To: ops@example.org\r\n" +
      "Subject: Quarterly Report\r\n" +
      " \tFolded Line Continuation\r\n" +
      "Content-Type: multipart/alternative; boundary=\"b1\"\r\n" +
      "\r\n" +
      "--b1\r\n" +
      "Content-Type: text/plain\r\n\r\nPlain text body.\r\n" +
      "--b1\r\n" +
      "Content-Type: text/html\r\n\r\n" +
      "<ScRiPt>alert(1)</ScRiPt><iframe src=\"x\">no</iframe><p onclick=alert(2)>Report <a href=\"javascript:alert(3)\">Link</a></p>\r\n" +
      "--b1--\r\n",
    html: '<ScRiPt>alert(1)</ScRiPt><iframe src="x">no</iframe><p onclick=alert(2)>Report <a href="javascript:alert(3)">Link</a></p>',
    expectContains: "<p>Report <a>Link</a></p>",
    expectMime: { header_count: 4, folded_lines: 1, mime_parts: 2, has_crlf: 1 },
  },
];

export function assertZeroXssResidue(sanitizedStr, vectorId) {
  const badPatterns = [
    /<\/?(script|iframe|object|embed|svg|style|meta|form|input|applet|frameset)\b/i,
    /\bon[a-z]+\s*=/i,
    /javascript\s*:/i,
    /vbscript\s*:/i,
    /data\s*:\s*text\/html/i,
    /alert\s*\(/i,
  ];
  for (const pat of badPatterns) {
    if (pat.test(sanitizedStr)) {
      throw new Error(`XSS residue in ${vectorId}: matched ${pat} in ${JSON.stringify(sanitizedStr)}`);
    }
  }
}
