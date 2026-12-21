// SPDX-License-Identifier: Apache-2.0
export const columns = Object.freeze('x y z r hx hy hz id prev rank key protected row m0 m1 m2 m3'.split(' '));
export const uniforms = Object.freeze([
  ...['left','right','bottom','top','front','farPlane','depth'].flatMap(name =>
    ['x','y','z','w'].map(axis => name + '.' + axis)),
  'near','absPyy','internalHeight','t0','t1','t2','h','orthographic','rankLimit'
]);

export async function instantiate({scalar, simd128}, allowSIMD = true) {
  const variant = allowSIMD && simd128 && WebAssembly.validate(simd128) ? 'simd128' : 'scalar';
  const {instance} = await WebAssembly.instantiate(variant === 'scalar' ? scalar : simd128);
  return {variant, wasm: instance.exports};
}

const f = Math.fround;
function requireRange(condition, name) {
  if (!condition) throw new RangeError(name);
}

// Keep the final u32s lossless even for rank limits above 2^24.
export function parameters(values, out = new Float64Array(37)) {
  requireRange(values.length === 37 && out instanceof Float64Array && out.length === 37, 'uniform count');
  for (let j = 0; j < 35; ++j) {
    requireRange(Number.isFinite(values[j]) && Number.isFinite(f(values[j])), uniforms[j]);
    out[j] = f(values[j]);
  }
  for (let j = 0; j < 24; j += 4) {
    const norm = out[j]**2 + out[j+1]**2 + out[j+2]**2;
    requireRange(Math.abs(norm - 1) <= 1e-5, 'unit plane');
  }
  requireRange(out[24] !== 0 || out[25] !== 0 || out[26] !== 0, 'depth direction');
  requireRange(out[28] > 0 && out[29] > 0 && out[30] > 0, 'projection');
  const h = out[34];
  requireRange(h >= 0 && h < out[33] && h*2 < Math.min(out[31]-out[32],out[32]-out[33]), 'thresholds');
  requireRange(values[35] === 0 || values[35] === 1, 'orthographic');
  requireRange(values[36] === (values[36] >>> 0), 'rank limit');
  out[35] = values[35];
  out[36] = values[36];
  return out;
}

// One reservation per table. Subsequent reservations in the same module can
// detach every view, so always refresh before using cached columns.
export class Table {
  constructor(wasm, capacity) {
    requireRange(capacity === (capacity >>> 0) && new Uint8Array(new Uint32Array([1]).buffer)[0] === 1,
      'LE capacity');
    this.wasm = wasm;
    this.capacity = capacity;
    this.stride = Math.max(1, Math.ceil(capacity/4))*16;
    const size = 80 + this.stride*columns.length;
    requireRange(size <= 2**30, 'table bytes');
    this.params = new Float64Array(37);
    this.mark = wasm.vuro_heap_mark();
    try {
      this.base = wasm.vuro_alloc_zero(size);
      this.refresh();
      this.header[1] = capacity;
      for (let j = 0; j < columns.length; ++j) this.header[j+2] = this[columns[j]].byteOffset;
      this.prev.fill(255);
    } catch (e) {
      this.dispose();
      throw e;
    }
  }
  refresh() {
    requireRange(this.mark !== null, 'released table');
    const buf = this.wasm.memory.buffer;
    if (this.buffer === buf) return;
    this.header = new Uint32Array(buf, this.base, 19);
    for (let j = 0; j < columns.length; ++j) {
      const Type = j < 7 ? Float32Array : Uint32Array;
      this[columns[j]] = new Type(buf, this.base + 80 + j*this.stride, this.capacity);
    }
    this.buffer = buf;
  }
  get n() { return this.header[0]; }
  set n(n) {
    this.refresh();
    requireRange(n === (n >>> 0) && n <= this.capacity, 'row count');
    this.header[0] = n;
  }
  checkLayout() {
    this.refresh();
    requireRange(this.n <= this.capacity && this.header[1] === this.capacity, 'table size');
    for (let j = 0; j < columns.length; ++j) {
      const ptr = this.base + 80 + j*this.stride;
      requireRange(this.header[j+2] === ptr && this[columns[j]].byteOffset === ptr &&
        this[columns[j]].buffer === this.buffer, 'column layout');
    }
  }
  // Validate at ingestion and after changing input rows. ID uniqueness is
  // independent of any view's current visibility.
  validate() {
    this.checkLayout();
    const ids = new Set();
    for (let i = 0; i < this.n; ++i) {
      for (let j = 0; j < 7; ++j) requireRange(Number.isFinite(this[columns[j]][i]), 'nonfinite bound');
      requireRange(this.r[i] > 0 && this.hx[i] >= 0 && this.hy[i] >= 0 && this.hz[i] >= 0, 'extent');
      requireRange(this.protected[i] <= 1 && (this.prev[i] <= 3 || this.prev[i] === 255), 'flags');
      requireRange(!ids.has(this.id[i]), 'duplicate id');
      ids.add(this.id[i]);
    }
    return this;
  }
  classify(values) {
    this.validate();
    this.run(parameters(values, this.params));
  }
  // Hot path for validated rows and parameters. No spread or transient arrays.
  run(p) {
    this.checkLayout();
    this.wasm.classify(this.base, p[0],p[1],p[2],p[3],p[4],p[5],p[6],p[7],
      p[8],p[9],p[10],p[11],p[12],p[13],p[14],p[15],p[16],p[17],p[18],p[19],
      p[20],p[21],p[22],p[23],p[24],p[25],p[26],p[27],p[28],p[29],p[30],
      p[31],p[32],p[33],p[34],p[35],p[36]);
  }
  dispose() {
    requireRange(this.mark !== null, 'released table');
    this.wasm.vuro_heap_rewind(this.mark);
    this.mark = null;
  }
}

// One history per view. Commit only visible tiers, so rejection does not
// silently bias the next observation. A cut invalidates the complete view.
export class History {
  constructor() { this.tiers = new Map(); }
  load(a, epoch, cut = false) {
    a.checkLayout();
    if (cut || this.epoch !== epoch) this.tiers.clear();
    this.epoch = epoch;
    for (let i = 0; i < a.n; ++i) a.prev[i] = this.tiers.get(a.id[i]) ?? 255;
  }
  commit(a) {
    a.checkLayout();
    for (let i = 0; i < a.n; ++i) {
      if (a.m0[i] | a.m1[i] | a.m2[i] | a.m3[i]) {
        this.tiers.set(a.id[i], a.m1[i] + 2*a.m2[i] + 3*a.m3[i]);
      }
    }
  }
}
