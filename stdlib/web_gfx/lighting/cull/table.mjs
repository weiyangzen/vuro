// SPDX-License-Identifier: Apache-2.0
export const columns = Object.freeze([
  'x', 'y', 'z', 'dx', 'dy', 'dz', 'red', 'green', 'blue',
  'intensity', 'range', 'cosOuter', 'cosInner',
  'blinkPeriod', 'blinkPhase', 'blinkDuty',
  'radius', 'halfU', 'halfV', 'ux', 'uy', 'uz',
  'kind', 'flags', 'id', 'receiverMask',
  'boundRadius',
  'viewX', 'viewY', 'viewZ', 'level', 'score', 'row', 'keep',
]);

export const U32_COLUMNS = new Set(['kind', 'flags', 'id', 'receiverMask', 'row', 'keep']);

export const uniforms = Object.freeze([
  ...['left', 'right', 'bottom', 'top', 'front', 'farPlane', 'viewRight', 'viewUp', 'viewDepth', 'camera', 'focus']
    .flatMap(name => ['x', 'y', 'z', 'w'].map(axis => `${name}.${axis}`)),
  'timeSeconds', 'maxDistance', 'blinkEnabled', 'viewMask',
]);

export const LIGHT_KIND = Object.freeze({ POINT: 0, SPOT: 1, TUBE: 2, RECTANGLE: 3 });
export const LIGHT_FLAG = Object.freeze({
  ENABLED: 1, DYNAMIC: 2, PRIORITY: 4, SHADOW: 8,
  VOLUMETRIC: 16, PROJECTED: 32, TWO_SIDED: 64,
});

const HEADER_BYTES = 144; // 2 + 34 = 36 u32s = 144 bytes (16-byte aligned!)
const f = Math.fround;

function requireRange(ok, label) {
  if (!ok) throw new RangeError(label);
}

export async function instantiate({ scalar, simd128 }, allowSIMD = true) {
  const variant = allowSIMD && simd128 && WebAssembly.validate(simd128) ? 'simd128' : 'scalar';
  const { instance } = await WebAssembly.instantiate(variant === 'scalar' ? scalar : simd128);
  return { variant, wasm: instance.exports };
}

export function parameters(values, out = new Float64Array(48)) {
  requireRange(values.length === 48 && out instanceof Float64Array && out.length === 48, 'uniform count');
  for (let j = 0; j < 46; ++j) {
    requireRange(Number.isFinite(values[j]) && Number.isFinite(f(values[j])), uniforms[j]);
    out[j] = f(values[j]);
  }
  requireRange(out[45] > 0, 'maxDistance');
  requireRange(values[46] === 0 || values[46] === 1, 'blinkEnabled');
  requireRange(values[47] === (values[47] >>> 0), 'viewMask');
  out[46] = values[46];
  out[47] = values[47];
  return out;
}

export class LightTable {
  constructor(wasm, capacity) {
    requireRange(capacity === (capacity >>> 0) && capacity > 0, 'capacity');
    this.wasm = wasm;
    this.capacity = capacity;
    this.stride = Math.max(1, Math.ceil(capacity / 4)) * 16;
    const size = HEADER_BYTES + this.stride * columns.length;
    requireRange(size <= 2 ** 30, 'table bytes');
    this.params = new Float64Array(48);
    this.mark = wasm.vuro_heap_mark();
    try {
      this.base = wasm.vuro_alloc_zero(size);
      // Allocate compacted row index scratch right after table inside WASM heap
      this.compactedPtr = wasm.vuro_alloc_zero(this.stride);
      this.refresh();
      this.header[1] = capacity;
      for (let j = 0; j < columns.length; ++j) {
        this.header[j + 2] = this[columns[j]].byteOffset;
      }
    } catch (e) {
      this.dispose();
      throw e;
    }
  }

  refresh() {
    requireRange(this.mark !== null, 'released LightTable');
    const buf = this.wasm.memory.buffer;
    if (this.buffer === buf) return;
    this.header = new Uint32Array(buf, this.base, 2 + columns.length);
    for (let j = 0; j < columns.length; ++j) {
      const col = columns[j];
      const Type = U32_COLUMNS.has(col) ? Uint32Array : Float32Array;
      this[col] = new Type(buf, this.base + HEADER_BYTES + j * this.stride, this.capacity);
    }
    this.compacted = new Uint32Array(buf, this.compactedPtr, this.capacity);
    this.buffer = buf;
  }

  get n() { return this.header[0]; }
  set n(v) {
    this.refresh();
    requireRange(v === (v >>> 0) && v <= this.capacity, 'row count');
    this.header[0] = v;
  }

  run(p) {
    this.refresh();
    this.wasm.light_cull(
      this.base,
      p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7],
      p[8], p[9], p[10], p[11], p[12], p[13], p[14], p[15],
      p[16], p[17], p[18], p[19], p[20], p[21], p[22], p[23],
      p[24], p[25], p[26], p[27], p[28], p[29], p[30], p[31],
      p[32], p[33], p[34], p[35], p[36], p[37], p[38], p[39],
      p[40], p[41], p[42], p[43], p[44], p[45], p[46], p[47]
    );
    const count = this.wasm.vuro_compact(
      this.keep.byteOffset,
      this.row.byteOffset,
      this.compactedPtr,
      this.header[0]
    );
    return count >>> 0;
  }

  cull(values) {
    return this.run(parameters(values, this.params));
  }

  dispose() {
    if (this.mark === null) return;
    this.wasm.vuro_heap_rewind(this.mark);
    this.mark = null;
  }
}

export function referenceCull(table, p) {
  const n = table.n;
  const out = {
    viewX: new Float32Array(n),
    viewY: new Float32Array(n),
    viewZ: new Float32Array(n),
    level: new Float32Array(n),
    score: new Float32Array(n),
    keep: new Uint32Array(n),
    rows: [],
  };
  const plane = (off, x, y, z) => f(f(f(f(p[off] * x) + f(p[off + 1] * y)) + f(p[off + 2] * z)) + p[off + 3]);
  const timeSeconds = f(p[44]), maxDistance = f(p[45]);
  const blinkEnabled = p[46] >>> 0, viewMask = p[47] >>> 0;
  for (let i = 0; i < n; ++i) {
    const x = table.x[i], y = table.y[i], z = table.z[i], r = table.boundRadius[i];
    const cx = f(x - p[36]), cy = f(y - p[37]), cz = f(z - p[38]);
    const dist2 = f(f(f(cx * cx) + f(cy * cy)) + f(cz * cz));
    const fx = f(x - p[40]), fy = f(y - p[41]), fz = f(z - p[42]);
    const focus2 = f(f(f(fx * fx) + f(fy * fy)) + f(fz * fz));

    const period = table.blinkPeriod[i], phase = table.blinkPhase[i], duty = table.blinkDuty[i];
    let blink = f(1);
    if (!(period <= 0 || duty >= 1 || blinkEnabled === 0)) {
      const u = f(f(timeSeconds / Math.max(period, f(0.0001))) + phase);
      const frac = f(u - Math.floor(u));
      const d = frac < duty ? Math.min(frac, f(duty - frac)) : f(-Math.min(f(frac - duty), f(1 - frac)));
      const k = Math.max(0, Math.min(1, f(f(d / f(0.03)) + f(0.5))));
      blink = f(f(k * k) * f(3 - f(2 * k)));
    }
    const vis =
      plane(0, x, y, z) >= -r && plane(4, x, y, z) >= -r &&
      plane(8, x, y, z) >= -r && plane(12, x, y, z) >= -r &&
      plane(16, x, y, z) >= -r && plane(20, x, y, z) >= -r;
    const reach = table.range[i];
    const rangeW = f(reach / f(reach + 6));
    const nearW = f(1 / f(1 + f(dist2 / 144)));
    const focusW = f(f(0.5) / f(1 + f(focus2 / 64)));
    const importance = f(f(table.intensity[i] * rangeW) * f(nearW + focusW));
    const limit = f(maxDistance + r);
    const active = ((table.flags[i] & 1) !== 0) && ((table.receiverMask[i] & viewMask) !== 0) &&
      vis && dist2 <= f(limit * limit) && table.intensity[i] > 0;
    out.viewX[i] = plane(24, x, y, z);
    out.viewY[i] = plane(28, x, y, z);
    out.viewZ[i] = plane(32, x, y, z);
    out.level[i] = blink;
    out.score[i] = importance;
    out.keep[i] = active ? 1 : 0;
    if (active) out.rows.push(i);
  }
  return out;
}
