// SPDX-License-Identifier: Apache-2.0 OR MIT-0
/**
 * Vuro v1.6 Universal Mini-Game & Browser Wasm Loader (`stdlib/web_runtime`).
 * Zero dependencies. Supports standard `WebAssembly`, WeChat `WXWebAssembly`,
 * and Douyin `TTWebAssembly` with automatic SIMD128 -> Scalar detection and
 * safe typed-array view refresh across linear memory growth (`vuro_rt_v1`).
 */

// Minimal 46-byte valid Wasm module exercising v128.const (SIMD128 feature probe)
const SIMD128_PROBE = new Uint8Array([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
  0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7b,
  0x03, 0x02, 0x01, 0x00,
  0x0a, 0x16, 0x01, 0x14, 0x00,
  0xfd, 0x0c, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x0b,
]);

let cachedSimd = null;

/** Detect whether the host engine supports WebAssembly SIMD128 (cached). */
export function detectSimd128() {
  if (cachedSimd !== null) return cachedSimd;
  try {
    cachedSimd = typeof WebAssembly !== 'undefined' && typeof WebAssembly.validate === 'function'
      ? WebAssembly.validate(SIMD128_PROBE)
      : false;
  } catch {
    cachedSimd = false;
  }
  return cachedSimd;
}

/** Detect active Wasm runtime provider: 'standard' | 'wechat' | 'douyin'. */
export function detectWasmHost() {
  const g = typeof globalThis !== 'undefined' ? globalThis : {};
  if (typeof g.WXWebAssembly !== 'undefined') return 'wechat';
  if (typeof g.TTWebAssembly !== 'undefined') return 'douyin';
  if (typeof WebAssembly !== 'undefined') return 'standard';
  throw new Error('vuro/minigame_loader: no WebAssembly runtime available');
}

/**
 * Instantiate a Vuro `.wasm` module with automatic SIMD128 -> Scalar fallback.
 *
 * @param {{ simd?: BufferSource | string, scalar?: BufferSource | string, wasm?: BufferSource | string, imports?: WebAssembly.Imports, preferSimd?: boolean }} spec
 */
export async function loadVuroKernel(spec) {
  const host = detectWasmHost();
  const useSimd = (spec.preferSimd !== false) && detectSimd128() && spec.simd != null;
  const source = useSimd ? spec.simd : (spec.scalar ?? spec.wasm ?? spec.simd);
  if (source == null) {
    throw new Error('vuro/minigame_loader: provide `wasm`, `simd`, or `scalar` source');
  }
  const imports = spec.imports || {};
  const g = globalThis;
  let result;

  if (host === 'wechat' && typeof source === 'string') {
    result = await g.WXWebAssembly.instantiate(source, imports);
  } else if (host === 'douyin' && typeof source === 'string') {
    result = await g.TTWebAssembly.instantiate(source, imports);
  } else if (typeof source === 'string') {
    const resp = await fetch(source);
    if (!resp.ok) throw new Error(`vuro/minigame_loader: fetch ${source} failed (${resp.status})`);
    const bytes = await resp.arrayBuffer();
    result = await WebAssembly.instantiate(bytes, imports);
  } else {
    result = await WebAssembly.instantiate(source, imports);
  }

  const instance = result.instance || result;
  return new VuroWasmInstance(instance, { host, simd: useSimd });
}

/** Safe wrapper around a `vuro_rt_v1` Wasm instance with auto-refreshed typed views. */
export class VuroWasmInstance {
  constructor(instance, meta = {}) {
    this.instance = instance;
    this.exports = instance.exports;
    this.memory = instance.exports.memory;
    this.host = meta.host || 'standard';
    this.simd = Boolean(meta.simd);
    this._buffer = null;
    this._u8 = null;
    this._i32 = null;
    this._u32 = null;
    this._f32 = null;
    this._f64 = null;
    this.refreshViews();
  }

  /** Refresh cached typed-array views whenever `memory.grow()` detaches the buffer. */
  refreshViews() {
    if (!this.memory || this.memory.buffer === this._buffer) return false;
    const b = this.memory.buffer;
    this._buffer = b;
    this._u8 = new Uint8Array(b);
    this._i32 = new Int32Array(b);
    this._u32 = new Uint32Array(b);
    this._f32 = new Float32Array(b);
    this._f64 = new Float64Array(b);
    return true;
  }

  get u8() { this.refreshViews(); return this._u8; }
  get i32() { this.refreshViews(); return this._i32; }
  get u32() { this.refreshViews(); return this._u32; }
  get f32() { this.refreshViews(); return this._f32; }
  get f64() { this.refreshViews(); return this._f64; }

  /** Allocate 16-byte aligned linear memory via `vuro_alloc`. */
  alloc(bytes) {
    const ptr = this.exports.vuro_alloc(bytes | 0);
    this.refreshViews();
    return ptr;
  }

  /** Push LIFO temporary arena frame (`vuro_mark`). */
  mark() { return this.exports.vuro_mark ? this.exports.vuro_mark() : 0; }

  /** Pop LIFO temporary arena frame (`vuro_rewind`). */
  rewind() { if (this.exports.vuro_rewind) this.exports.vuro_rewind(); }

  /** Reset linear arena back to `HEAP_BASE` (`vuro_reset`). */
  reset() { if (this.exports.vuro_reset) this.exports.vuro_reset(); }

  /** Execute `fn` inside a `mark()` / `rewind()` scratch scope. */
  withScratch(fn) {
    this.mark();
    try { return fn(this); } finally { this.rewind(); }
  }

  /** Copy a JS TypedArray into linear memory and wrap it as a Vuro `Slice<T>` header. */
  uploadSlice(typedArray) {
    const ptr = this.alloc(typedArray.byteLength);
    this.u8.set(new Uint8Array(typedArray.buffer, typedArray.byteOffset, typedArray.byteLength), ptr);
    const hdr = this.exports.vuro_slice_wrap(ptr, typedArray.length);
    this.refreshViews();
    return { ptr, hdr, len: typedArray.length };
  }

  /** Copy a `Uint8Array` into linear memory and wrap it as a Vuro `Buffer<u8>` header. */
  uploadBuffer(bytes) {
    const ptr = this.alloc(bytes.byteLength);
    this.u8.set(bytes, ptr);
    const hdr = this.exports.vuro_buf_wrap(ptr, bytes.byteLength);
    this.refreshViews();
    return { ptr, hdr, len: bytes.byteLength };
  }
}

export * from './webgl2_executor.mjs';
