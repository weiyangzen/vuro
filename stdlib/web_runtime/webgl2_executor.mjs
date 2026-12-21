// SPDX-License-Identifier: Apache-2.0
// VUROGL2 v1. All offsets are bytes unless WebGL specifically takes an
// element index. The stream and pointed-to memory must remain immutable
// throughout a synchronous execute() call.
export const UPLOAD_SOA_RANGE = 1;
export const UPDATE_UBO = 2;
export const BIND_PIPELINE = 3;
export const DRAW_INSTANCED = 4;
export const MULTI_DRAW_ELEMENTS = 5;
export const RUN_TRANSFORM_FEEDBACK = 6;
export const FENCE_PACE = 7;
const WORDS = [0, 5, 6, 2, 5, 6, 4, 1];
const GL_MAX = 0x7fffffff;

function check(ok, reason) {
  if (!ok) throw new RangeError('VUROGL2 ' + reason);
}
function within(start, length, capacity) {
  return length > 0 && start + length <= capacity;
}
function indexWidth(t) {
  return t === 0x1401 ? 1 : t === 0x1403 ? 2 : t === 0x1405 ? 4 : 0;
}

export class FencePacer {
  constructor(gl) {
    this.gl = gl;
    this.slots = [null, null];
    this.head = 0;
    this.count = 0;
  }
  ready() {
    const gl = this.gl;
    while (this.count) {
      const sync = this.slots[this.head];
      const state = gl.clientWaitSync(sync, 0, 0);
      if (state === gl.TIMEOUT_EXPIRED) return this.count < 2;
      gl.deleteSync(sync);
      this.slots[this.head] = null;
      this.head ^= 1;
      this.count--;
      check(state === gl.ALREADY_SIGNALED || state === gl.CONDITION_SATISFIED, 'fence wait failed');
    }
    return true;
  }
  submit() {
    check(this.count < 2, 'fence overflow');
    const gl = this.gl;
    const sync = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
    check(sync, 'fence creation failed');
    this.slots[(this.head + this.count) & 1] = sync;
    this.count++;
    gl.flush();
  }
  dispose() {
    for (let i = 0; i < 2; i++) {
      if (this.slots[i]) this.gl.deleteSync(this.slots[i]);
      this.slots[i] = null;
    }
    this.head = this.count = 0;
  }
}

// Save only state touched by this executor. VAOs and transform feedback
// objects are application-owned, preconfigured objects. Restoring the VAO
// also restores ELEMENT_ARRAY_BUFFER and all vertex formats and divisors.
export class HostStateGuard {
  constructor(gl, slots) {
    this.gl = gl;
    this.active = false;
    this.touched = new Uint8Array(slots);
    this.buffers = new Array(slots);
    this.starts = new Float64Array(slots);
    this.sizes = new Float64Array(slots);
  }
  save() {
    const gl = this.gl;
    check(!this.active && !gl.getParameter(gl.TRANSFORM_FEEDBACK_ACTIVE), 'active feedback or nested state guard');
    this.program = gl.getParameter(gl.CURRENT_PROGRAM);
    this.vao = gl.getParameter(gl.VERTEX_ARRAY_BINDING);
    this.array = gl.getParameter(gl.ARRAY_BUFFER_BINDING);
    this.uniform = gl.getParameter(gl.UNIFORM_BUFFER_BINDING);
    this.feedback = gl.getParameter(gl.TRANSFORM_FEEDBACK_BINDING);
    this.discard = gl.isEnabled(gl.RASTERIZER_DISCARD);
    this.touched.fill(0);
    this.active = true;
  }
  saveUniform(index) {
    if (!this.active || this.touched[index]) return;
    const gl = this.gl;
    this.buffers[index] = gl.getIndexedParameter(gl.UNIFORM_BUFFER_BINDING, index);
    this.starts[index] = gl.getIndexedParameter(gl.UNIFORM_BUFFER_START, index);
    this.sizes[index] = gl.getIndexedParameter(gl.UNIFORM_BUFFER_SIZE, index);
    this.touched[index] = 1;
  }
  restore() {
    check(this.active, 'state guard not saved');
    const gl = this.gl;
    try {
      for (let i = 0; i < this.touched.length; i++) {
        if (!this.touched[i]) continue;
        if (this.buffers[i] && this.sizes[i] > 0) {
          gl.bindBufferRange(gl.UNIFORM_BUFFER, i, this.buffers[i], this.starts[i], this.sizes[i]);
        } else {
          gl.bindBufferBase(gl.UNIFORM_BUFFER, i, this.buffers[i]);
        }
        this.buffers[i] = null;
      }
      gl.bindBuffer(gl.UNIFORM_BUFFER, this.uniform);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.array);
      gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK, this.feedback);
      if (this.discard) gl.enable(gl.RASTERIZER_DISCARD);
      else gl.disable(gl.RASTERIZER_DISCARD);
      gl.bindVertexArray(this.vao);
      gl.useProgram(this.program);
    } finally {
      this.active = false;
    }
  }
}

/** Backwards-compatible alias for HostStateGuard. */
export const ThreeStateGuard = HostStateGuard;

/**
 * Zero-IPC WebGL2 State Guard: avoids synchronous `gl.getParameter()` round-trips
 * to the GPU process during hot-path rendering by unbinding modified VAO/buffer
 * slots and invoking an optional host-renderer state reset hook.
 */
export class ZeroIpcStateGuard {
  constructor(gl, onRestore = null) {
    this.gl = gl;
    this.onRestore = onRestore;
    this.active = false;
    this.discard = false;
    this.getParameterCalls = 0;
  }
  save() {
    check(!this.active, 'nested state guard');
    this.active = true;
  }
  saveUniform() {}
  restore() {
    check(this.active, 'state guard not saved');
    const gl = this.gl;
    try {
      gl.bindVertexArray(null);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);
      if (this.onRestore) this.onRestore();
    } finally {
      this.active = false;
    }
  }
}

export class VuroWebGL2Executor {
  constructor(gl, memory, resources, options = {}) {
    this.gl = gl;
    this.memory = memory;
    this.resources = resources;
    this.multi = options.multiDraw === false ? null : gl.getExtension('WEBGL_multi_draw');
    this.pacer = new FencePacer(gl);
    this.slots = gl.getParameter(gl.MAX_UNIFORM_BUFFER_BINDINGS);
    this.guard = options.zeroIpcGuard
      ? new ZeroIpcStateGuard(gl, options.onRestore || null)
      : new HostStateGuard(gl, this.slots);
    this.uniforms = new Array(this.slots);
    this.stats = { frames: 0, skipped: 0, drawCalls: 0, subdraws: 0, uploads: 0,
      uploadBytes: 0, feedbackRuns: 0, viewRefreshes: 0 };
    this.running = false;
    this.invalidate();
    this.refresh();
  }
  invalidate() {
    this.program = this.vao = this.array = this.uniform = undefined;
    this.uniforms.fill(undefined);
  }
  refresh() {
    const buffer = this.memory.buffer;
    if (buffer === this.buffer) return;
    check(buffer instanceof ArrayBuffer, 'expected non-shared Wasm memory');
    this.buffer = buffer;
    this.bytes = new Uint8Array(buffer);
    this.words = new Uint32Array(buffer);
    this.ints = new Int32Array(buffer);
    this.floats = new Float32Array(buffer);
    this.stats.viewRefreshes++;
  }
  // First pass has no GL side effects. Even the fallback path validates
  // every subdraw, so enabling an extension cannot change acceptance.
  validate(offset, bytes) {
    this.refresh();
    const w = this.words, length = this.bytes.byteLength, r = this.resources;
    check(Number.isSafeInteger(offset) && offset >= 0 && Number.isSafeInteger(bytes) &&
      bytes >= 20 && (offset | bytes) % 4 === 0 && within(offset, bytes, length), 'stream bounds');
    let i = offset / 4;
    const end = i + bytes / 4;
    check(w[i] === 0x4f525556 && w[i + 1] === 0x00324c47 && w[i + 2] === 1, 'header');
    check(w[i + 3] === bytes && w[i + 4] > 0, 'length or empty stream');
    let left = w[i + 4], pipeline = null, paced = false, draws = 0;
    i += 5;
    while (i < end) {
      const op = w[i], size = WORDS[op];
      check(!paced && left-- > 0 && size && i + size <= end, 'opcode, count or trailing data');
      const a = w[i + 1], b = w[i + 2], c = w[i + 3], d = w[i + 4], e = w[i + 5];
      if (op === UPLOAD_SOA_RANGE || op === UPDATE_UBO) {
        const ubo = op === UPDATE_UBO, dst = ubo ? c : b, src = ubo ? d : c, n = ubo ? e : d;
        const buf = r.buffers[a];
        check(buf && buf.buffer && within(dst, n, buf.bytes) && within(src, n, length), 'upload bounds');
        if (ubo) check(b < this.slots && ((dst | src | n) & 3) === 0, 'UBO binding or alignment');
      } else if (op === BIND_PIPELINE) {
        pipeline = r.pipelines[a];
        check(pipeline && pipeline.program && pipeline.vao, 'pipeline');
      } else if (op === FENCE_PACE) {
        paced = true;
      } else {
        check(pipeline, 'draw without pipeline');
        if (op === DRAW_INSTANCED) {
          check(a <= 6 && within(b, c, GL_MAX) && d > 0 && d <= GL_MAX, 'instanced draw');
          draws++;
        } else if (op === MULTI_DRAW_ELEMENTS) {
          const width = indexWidth(b);
          check(a <= 6 && width && ((c | d) & 3) === 0 && within(c, e * 4, length) &&
            within(d, e * 4, length), 'multi-draw bounds');
          for (let j = 0; j < e; j++) {
            const count = w[c / 4 + j], start = w[d / 4 + j];
            check(count <= GL_MAX && start <= GL_MAX && start % width === 0 &&
              (pipeline.indexBytes === undefined || start + count * width <= pipeline.indexBytes), 'element range');
          }
          draws += e;
        } else {
          check(r.feedbacks[a] && within(b, c, GL_MAX), 'feedback');
          draws++;
        }
        check(draws <= 0xffffffff, 'draw count overflow');
      }
      i += size;
    }
    check(left === 0, 'count mismatch');
    return paced;
  }
  upload(buffer, slot, dst, src, n) {
    const gl = this.gl, ubo = slot !== -1;
    if (ubo) {
      if (this.uniforms[slot] !== buffer) {
        this.guard.saveUniform(slot);
        gl.bindBufferBase(gl.UNIFORM_BUFFER, slot, buffer);
        this.uniforms[slot] = this.uniform = buffer;
      } else if (this.uniform !== buffer) {
        gl.bindBuffer(gl.UNIFORM_BUFFER, buffer);
        this.uniform = buffer;
      }
    } else if (this.array !== buffer) {
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      this.array = buffer;
    }
    gl.bufferSubData(ubo ? gl.UNIFORM_BUFFER : gl.ARRAY_BUFFER, dst, this.bytes, src, n);
    this.stats.uploads++;
    this.stats.uploadBytes += n;
  }
  feedback(object, first, count) {
    const gl = this.gl;
    gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK, object);
    gl.enable(gl.RASTERIZER_DISCARD);
    try {
      gl.beginTransformFeedback(gl.POINTS);
      try {
        gl.drawArrays(gl.POINTS, first, count);
      } finally {
        gl.endTransformFeedback();
      }
    } finally {
      gl.disable(gl.RASTERIZER_DISCARD);
      gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK, null);
    }
    this.stats.feedbackRuns++;
    this.stats.drawCalls++;
    this.stats.subdraws++;
  }
  // Returns false BEFORE submitting anything if the two slots are occupied.
  execute(offset, bytes, three = false) {
    check(!this.running, 'reentrant execution');
    const paced = this.validate(offset, bytes);
    if (paced && !this.pacer.ready()) {
      this.stats.skipped++;
      return false;
    }
    const gl = this.gl, r = this.resources, w = this.words;
    if (three) {
      this.guard.save();
      this.invalidate();
    }
    this.running = true;
    try {
      if (three && this.guard.discard) gl.disable(gl.RASTERIZER_DISCARD);
      const end = (offset + bytes) / 4;
      for (let i = offset / 4 + 5; i < end; i += WORDS[w[i]]) {
        const op = w[i], a = w[i + 1], b = w[i + 2], c = w[i + 3], d = w[i + 4], e = w[i + 5];
        switch (op) {
          case UPLOAD_SOA_RANGE:
            this.upload(r.buffers[a].buffer, -1, b, c, d);
            break;
          case UPDATE_UBO:
            this.upload(r.buffers[a].buffer, b, c, d, e);
            break;
          case BIND_PIPELINE: {
            const p = r.pipelines[a];
            if (this.program !== p.program) {
              gl.useProgram(p.program);
              this.program = p.program;
            }
            if (this.vao !== p.vao) {
              gl.bindVertexArray(p.vao);
              this.vao = p.vao;
            }
            break;
          }
          case DRAW_INSTANCED:
            gl.drawArraysInstanced(a, b, c, d);
            this.stats.drawCalls++;
            this.stats.subdraws++;
            break;
          case MULTI_DRAW_ELEMENTS:
            if (this.multi) {
              this.multi.multiDrawElementsWEBGL(a, this.ints, c / 4, b, this.ints, d / 4, e);
              this.stats.drawCalls++;
            } else {
              for (let j = 0; j < e; j++) gl.drawElements(a, w[c / 4 + j], b, w[d / 4 + j]);
              this.stats.drawCalls += e;
            }
            this.stats.subdraws += e;
            break;
          case RUN_TRANSFORM_FEEDBACK:
            this.feedback(r.feedbacks[a], b, c);
            break;
          case FENCE_PACE:
            this.pacer.submit();
            break;
        }
      }
      this.stats.frames++;
      return true;
    } catch (error) {
      this.invalidate();
      throw error;
    } finally {
      this.running = false;
      if (three) {
        this.invalidate();
        this.guard.restore();
      }
    }
  }
  executeIsolated(offset, bytes) { return this.execute(offset, bytes, true); }
  /** Deprecated alias for executeIsolated(). */
  executeThree(offset, bytes) { return this.executeIsolated(offset, bytes); }
  dispose() { this.pacer.dispose(); this.invalidate(); }
}
