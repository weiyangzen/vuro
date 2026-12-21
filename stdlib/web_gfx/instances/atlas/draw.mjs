// SPDX-License-Identifier: Apache-2.0
// The executor and linked program are injected so ES modules work offline.
// Caller owns the texture, program and destination. Reserve 256 aligned bytes
// for the command stream and std140 parameters, separate from the row data.
export const commandBytes = 256;
const quad = new Float32Array([-1,-1, 1,-1, 1,1, -1,-1, 1,1, -1,1]);

function check(ok, label) {
  if (!ok) throw new RangeError(label);
}
export function link(gl, vertex, fragment) {
  const program = gl.createProgram();
  try {
    for (const [type,source] of [[gl.VERTEX_SHADER,vertex],[gl.FRAGMENT_SHADER,fragment]]) {
      const shader = gl.createShader(type);
      try {
        gl.shaderSource(shader,source);
        gl.compileShader(shader);
        if (!gl.getShaderParameter(shader,gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
        gl.attachShader(program,shader);
      } finally {
        gl.deleteShader(shader);
      }
    }
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program,gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(program));
    return program;
  } catch (e) {
    gl.deleteProgram(program);
    throw e;
  }
}

export class AtlasDraw {
  constructor(gl, Executor, program, memory, base, capacity, multiDraw = false) {
    check(!gl.isContextLost() && capacity > 0 && capacity === (capacity >>> 0) &&
      base === (base >>> 0) && base%16 === 0 && base+commandBytes <= memory.buffer.byteLength,'reservation');
    this.gl = gl;
    this.memory = memory;
    this.base = base;
    this.capacity = capacity;
    this.program = program;
    this.buffers = [];
    this.vao = gl.createVertexArray();
    this.previous = {viewport:null};
    const array = gl.getParameter(gl.ARRAY_BUFFER_BINDING);
    const uniform = gl.getParameter(gl.UNIFORM_BUFFER_BINDING);
    const vao = gl.getParameter(gl.VERTEX_ARRAY_BINDING);
    try {
      gl.bindVertexArray(this.vao);
      for (let i = 0; i < 5; ++i) {
        const target = i === 4 ? gl.UNIFORM_BUFFER : gl.ARRAY_BUFFER;
        const buffer = gl.createBuffer(), bytes = i === 4 ? 96 : i ? capacity*16 : quad.byteLength;
        this.buffers.push({buffer,bytes});
        gl.bindBuffer(target,buffer);
        gl.bufferData(target,i ? bytes : quad,i ? gl.DYNAMIC_DRAW : gl.STATIC_DRAW);
        if (i === 4) break;
        gl.enableVertexAttribArray(i);
        gl.vertexAttribDivisor(i,i ? 1 : 0);
        gl.vertexAttribPointer(i,i ? 4 : 2,gl.FLOAT,false,i ? 16 : 8,0);
      }
      gl.uniformBlockBinding(program,gl.getUniformBlockIndex(program,'VuroParams'),0);
      this.sampler = gl.getUniformLocation(program,'s0');
      this.executor = new Executor(gl,memory,{
        pipelines:[{program,vao:this.vao}], buffers:this.buffers, feedbacks:[]
      },{multiDraw});
      this.refresh();
    } catch (error) {
      this.dispose();
      throw error;
    } finally {
      gl.bindVertexArray(vao);
      gl.bindBuffer(gl.ARRAY_BUFFER,array);
      gl.bindBuffer(gl.UNIFORM_BUFFER,uniform);
    }
  }
  refresh() {
    if (this.memory.buffer === this.buffer) return;
    this.buffer = this.memory.buffer;
    this.commands = new Uint32Array(this.buffer,this.base,40);
    this.params = new Float32Array(this.buffer,this.base+160,24);
    this.commands.set([0x4f525556,0x00324c47,1]);
  }
  save() {
    const gl = this.gl, s = this.previous;
    this.executor.guard.save();
    this.executor.invalidate();
    s.active = gl.getParameter(gl.ACTIVE_TEXTURE);
    gl.activeTexture(gl.TEXTURE0);
    s.texture = gl.getParameter(gl.TEXTURE_BINDING_2D);
    s.sampler = gl.getParameter(gl.SAMPLER_BINDING);
    s.framebuffer = gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING);
    s.viewport = gl.getParameter(gl.VIEWPORT);
    s.mask = gl.getParameter(gl.COLOR_WRITEMASK);
    s.depthMask = gl.getParameter(gl.DEPTH_WRITEMASK);
    s.depthFunc = gl.getParameter(gl.DEPTH_FUNC);
    s.depth = gl.isEnabled(gl.DEPTH_TEST);
    s.blend = gl.isEnabled(gl.BLEND);
    s.cull = gl.isEnabled(gl.CULL_FACE);
    s.scissor = gl.isEnabled(gl.SCISSOR_TEST);
    s.stencil = gl.isEnabled(gl.STENCIL_TEST);
    s.offset = gl.isEnabled(gl.POLYGON_OFFSET_FILL);
  }
  restore() {
    const gl = this.gl, s = this.previous;
    gl.bindTexture(gl.TEXTURE_2D,s.texture);
    gl.bindSampler(0,s.sampler);
    gl.activeTexture(s.active);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,s.framebuffer);
    gl.viewport(...s.viewport);
    gl.colorMask(...s.mask);
    gl.depthMask(s.depthMask);
    gl.depthFunc(s.depthFunc);
    if (!s.depth) gl.disable(gl.DEPTH_TEST);
    if (s.blend) gl.enable(gl.BLEND);
    if (s.cull) gl.enable(gl.CULL_FACE);
    if (s.scissor) gl.enable(gl.SCISSOR_TEST);
    if (s.stencil) gl.enable(gl.STENCIL_TEST);
    if (s.offset) gl.enable(gl.POLYGON_OFFSET_FILL);
    this.executor.invalidate();
    this.executor.guard.restore();
  }
  // Execute six non-indexed vertices per instance. dirtyStart/dirtyCount
  // address the shared streams in instances, independently of draw offsets.
  draw(rows, offset, count, view, dirtyStart = offset, dirtyCount = count) {
    const gl = this.gl;
    check(this.vao && !gl.isContextLost(),'context lost or disposed');
    this.refresh();
    const {eye,clip,spec,texture,framebuffer,width,height,pass} = view;
    const mip = spec.mips[0], color = pass === 'color';
    check((color || pass === 'depth' || pass === 'shadow') && texture && width > 0 && height > 0,'pass');
    check(offset === (offset >>> 0) && count === (count >>> 0) && count > 0 && offset+count <= this.capacity &&
      dirtyStart === (dirtyStart >>> 0) && dirtyCount === (dirtyCount >>> 0) &&
      dirtyStart+dirtyCount <= this.capacity, 'draw range');
    check(clip.length === 16 && eye.length === 3 && rows.length === 3,'view');
    const p = this.params;
    p.set(clip);
    p.set(eye,16);
    p[19] = spec.n; p[20] = mip.width; p[21] = mip.height; p[22] = mip.gutter;
    for (let i = 0; i < 23; ++i) check(Number.isFinite(p[i]),'nonfinite uniform');
    const length = Math.fround(Math.abs(p[16])+Math.abs(p[17])+Math.abs(p[18]));
    check(length > 0 && Number.isFinite(length),'eye direction');
    const w = this.commands;
    let k = 5;
    for (let i = 0; i < 3; ++i) {
      const row = rows[i];
      check(row instanceof Float32Array && row.buffer === this.buffer && row.byteOffset%16 === 0 &&
        row.length >= 4*Math.max(offset+count,dirtyStart+dirtyCount),'stream');
      if (!dirtyCount) continue;
      w[k++] = 1; w[k++] = i+1; w[k++] = 16*dirtyStart;
      w[k++] = row.byteOffset+16*dirtyStart; w[k++] = 16*dirtyCount;
    }
    w[k++] = 2; w[k++] = 4; w[k++] = 0; w[k++] = 0; w[k++] = p.byteOffset; w[k++] = 96;
    w[k++] = 3; w[k++] = 0;
    w[k++] = 4; w[k++] = gl.TRIANGLES; w[k++] = 0; w[k++] = 6; w[k++] = count;
    w[3] = k*4;
    w[4] = dirtyCount ? 6 : 3;
    this.save();
    try {
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);
      gl.disable(gl.SCISSOR_TEST);
      gl.disable(gl.STENCIL_TEST);
      gl.disable(gl.POLYGON_OFFSET_FILL);
      gl.disable(gl.RASTERIZER_DISCARD);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LESS);
      gl.depthMask(true);
      gl.colorMask(color,color,color,color);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,framebuffer);
      gl.viewport(0,0,width,height);
      gl.bindSampler(0,null);
      gl.bindTexture(gl.TEXTURE_2D,texture);
      gl.useProgram(this.program);
      gl.uniform1i(this.sampler,0);
      gl.bindVertexArray(this.vao);
      for (let i = 1; i <= 3; ++i) {
        gl.bindBuffer(gl.ARRAY_BUFFER,this.buffers[i].buffer);
        gl.vertexAttribPointer(i,4,gl.FLOAT,false,16,offset*16);
      }
      this.executor.guard.saveUniform(0);
      this.executor.execute(this.base,w[3]);
      check(!gl.isContextLost(),'context lost');
    } finally {
      this.restore();
    }
  }
  dispose() {
    this.executor?.dispose();
    for (const b of this.buffers) this.gl.deleteBuffer(b.buffer);
    this.gl.deleteVertexArray(this.vao);
    this.vao = null;
  }
}
