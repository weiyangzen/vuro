// SPDX-License-Identifier: Apache-2.0
import {winding} from './affine.mjs';

function check(ok, message) {
  if (!ok) throw new RangeError(message);
}
function aligned(n) { return Math.ceil(n/16)*16; }

// The last compact call needs room for n potential writes even when the
// preceding tiers used n slots. Keep 2n scratch words, not four copies.
export class Packer {
  constructor(table, bins, capacity = table.capacity, rangeCapacity = 4*bins) {
    table.checkLayout();
    check(bins > 0 && bins === (bins >>> 0) && capacity === (capacity >>> 0) &&
      rangeCapacity === (rangeCapacity >>> 0), 'pack capacity');
    this.table = table;
    this.bins = bins;
    this.capacity = capacity;
    this.rangeCapacity = rangeCapacity;
    this.count = this.rangeCount = 0;
    this.requiredRows = this.requiredRanges = 0;
    this.ok = false;
    const n = table.capacity;
    this.scratchBytes = aligned(8*n);
    this.idBytes = aligned(4*capacity);
    this.signBytes = aligned(capacity);
    const size = this.scratchBytes + this.idBytes + this.signBytes + 48*capacity + 16*rangeCapacity;
    check(size + bins*16 <= 2**30, 'pack bytes');
    this.hist = new Uint32Array(4*bins);
    this.ends = new Uint32Array(4);
    const w = table.wasm;
    this.mark = w.vuro_heap_mark();
    try {
      this.base = w.vuro_alloc(size);
      this.refresh();
    } catch (e) {
      this.dispose();
      throw e;
    }
  }
  refresh() {
    check(this.mark !== null,'released packer');
    const a = this.table;
    a.checkLayout();
    if (this.buffer === a.buffer) return;
    const buf = a.buffer, cap = this.capacity;
    let ptr = this.base;
    this.selected = new Uint32Array(buf,ptr,2*a.capacity);
    // Once all four calls have completed, the selected prefix occupies at
    // most n words. Reuse the remainder for the transactional winding check.
    this.pendingSigns = new Int8Array(buf,ptr+4*a.capacity,a.capacity);
    ptr += this.scratchBytes;
    this.ids = new Uint32Array(buf,ptr,cap);
    ptr += this.idBytes;
    this.signs = new Int8Array(buf,ptr,cap);
    ptr += this.signBytes;
    this.ranges = new Uint32Array(buf,ptr,4*this.rangeCapacity);
    ptr += 16*this.rangeCapacity;
    this.rows = [0,1,2].map(i => new Float32Array(buf,ptr+i*cap*16,cap*4));
    this.buffer = buf;
  }
  // The classifier owns row and masks. Also validate them when ingesting
  // external results to prevent cross-tier overlap or an invalid gather.
  checkInputs() {
    const a = this.table, n = a.n;
    for (let i = 0; i < n; ++i) {
      if (a.key[i] >= this.bins || a.row[i] !== i ||
          a.m0[i]+a.m1[i]+a.m2[i]+a.m3[i] > 1) throw new RangeError('key, row or masks');
    }
  }
  compact() {
    const a = this.table, compact = a.wasm.vuro_compact;
    const src = a.row.byteOffset, n = a.n, dst = this.base;
    let k = this.ends[0] = compact(a.m0.byteOffset,src,dst,n);
    k = this.ends[1] = k + compact(a.m1.byteOffset,src,dst+4*k,n);
    k = this.ends[2] = k + compact(a.m2.byteOffset,src,dst+4*k,n);
    this.ends[3] = k + compact(a.m3.byteOffset,src,dst+4*k,n);
  }
  preflight(matrices) {
    const a = this.table, hist = this.hist, bins = this.bins;
    check(matrices instanceof Float32Array && matrices.buffer !== this.buffer, 'independent f32 matrices');
    hist.fill(0);
    let ranges = 0, i = 0, sourceRows = 0;
    for (let tier = 0; tier < 4; ++tier) {
      const end = this.ends[tier];
      for (; i < end; ++i) {
        const row = this.selected[i];
        if (hist[tier*bins + a.key[row]]++ === 0) ++ranges;
        sourceRows = Math.max(sourceRows,row+1);
      }
    }
    this.requiredRows = i;
    this.requiredRanges = ranges;
    this.requiredSourceRows = sourceRows;
    if (i > this.capacity || ranges > this.rangeCapacity || sourceRows*16 > matrices.length) return false;
    for (let j = 0; j < i; ++j) this.pendingSigns[j] = winding(matrices,16*this.selected[j]);
    return true;
  }
  scatter(m) {
    const hist = this.hist, bins = this.bins, ranges = this.ranges, a = this.table;
    let offset = 0, j = 0;
    for (let b = 0; b < hist.length; ++b) {
      const count = hist[b];
      if (!count) continue;
      hist[b] = offset;
      ranges[j++] = b%bins;
      ranges[j++] = Math.floor(b/bins);
      ranges[j++] = offset;
      ranges[j++] = count;
      offset += count;
    }
    const x = this.rows[0], y = this.rows[1], z = this.rows[2];
    let i = 0;
    for (let tier = 0; tier < 4; ++tier) {
      const end = this.ends[tier];
      for (; i < end; ++i) {
        const row = this.selected[i], k = hist[tier*bins + a.key[row]]++;
        this.ids[k] = a.id[row];
        const s = row*16, d = 4*k;
        this.signs[k] = this.pendingSigns[i];
        x[d] = m[s]; x[d+1] = m[s+4]; x[d+2] = m[s+8]; x[d+3] = m[s+12];
        y[d] = m[s+1]; y[d+1] = m[s+5]; y[d+2] = m[s+9]; y[d+3] = m[s+13];
        z[d] = m[s+2]; z[d+1] = m[s+6]; z[d+2] = m[s+10]; z[d+3] = m[s+14];
      }
    }
    this.count = offset;
    this.rangeCount = j/4;
    this.ok = true;
  }
  // Returns this reusable result. On overflow only the required counts and
  // status change. No draw payload is published until preflight succeeds.
  pack(matrices) {
    this.ok = false;
    this.refresh();
    this.checkInputs();
    this.compact();
    if (this.preflight(matrices)) this.scatter(matrices);
    return this;
  }
  dispose() {
    check(this.mark !== null, 'released packer');
    this.table.wasm.vuro_heap_rewind(this.mark);
    this.mark = null;
  }
}
