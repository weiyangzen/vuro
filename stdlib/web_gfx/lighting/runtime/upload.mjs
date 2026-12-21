// SPDX-License-Identifier: Apache-2.0
import { FRAME_UBO_BYTES, UBO_BINDING_FRAME, UBO_BINDING_LIGHTS } from './frame.mjs';
import { LIGHTS_UBO_BYTES } from '../pack/pack.mjs';

// Zero-allocation WebGL2 UBO + RGBA8UI cluster grid uploader with strict state restoration.
export class VuroLightingGPU {
  constructor(gl, texWidth = 64, texHeight = 128) {
    this.gl = gl;
    this.texWidth = texWidth;
    this.texHeight = texHeight;
    this.boundPrograms = new WeakSet();

    const prevUbo = gl.getParameter(gl.UNIFORM_BUFFER_BINDING);
    const prevTex = gl.getParameter(gl.TEXTURE_BINDING_2D);

    this.frameUbo = gl.createBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.frameUbo);
    gl.bufferData(gl.UNIFORM_BUFFER, FRAME_UBO_BYTES, gl.DYNAMIC_DRAW);

    this.lightsUbo = gl.createBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, this.lightsUbo);
    gl.bufferData(gl.UNIFORM_BUFFER, LIGHTS_UBO_BYTES, gl.DYNAMIC_DRAW);

    this.gridTex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, this.gridTex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8UI, texWidth, texHeight);

    gl.bindBuffer(gl.UNIFORM_BUFFER, prevUbo);
    gl.bindTexture(gl.TEXTURE_2D, prevTex);
    this.disposed = false;
  }

  resizeGrid(texWidth, texHeight) {
    if (this.disposed || (this.texWidth === texWidth && this.texHeight === texHeight)) return;
    const gl = this.gl;
    const prevTex = gl.getParameter(gl.TEXTURE_BINDING_2D);
    gl.deleteTexture(this.gridTex);
    this.gridTex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, this.gridTex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8UI, texWidth, texHeight);
    gl.bindTexture(gl.TEXTURE_2D, prevTex);
    this.texWidth = texWidth;
    this.texHeight = texHeight;
  }

  upload(frameData, lightsUboData, gridData, texWidth, texHeight) {
    if (this.disposed) return;
    if (texWidth !== this.texWidth || texHeight !== this.texHeight) {
      this.resizeGrid(texWidth, texHeight);
    }
    const gl = this.gl;
    const prevUbo = gl.getParameter(gl.UNIFORM_BUFFER_BINDING);
    const prevTex = gl.getParameter(gl.TEXTURE_BINDING_2D);
    const prevUnpack = gl.getParameter(gl.UNPACK_ALIGNMENT);

    gl.bindBuffer(gl.UNIFORM_BUFFER, this.frameUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, frameData);

    gl.bindBuffer(gl.UNIFORM_BUFFER, this.lightsUbo);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, lightsUboData);

    gl.bindTexture(gl.TEXTURE_2D, this.gridTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, this.texWidth, this.texHeight, gl.RGBA_INTEGER, gl.UNSIGNED_BYTE, gridData);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, prevUnpack);

    gl.bindBufferBase(gl.UNIFORM_BUFFER, UBO_BINDING_FRAME, this.frameUbo);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, UBO_BINDING_LIGHTS, this.lightsUbo);

    gl.bindBuffer(gl.UNIFORM_BUFFER, prevUbo);
    gl.bindTexture(gl.TEXTURE_2D, prevTex);
  }

  bindBlocks(program) {
    if (this.disposed || !program || this.boundPrograms.has(program)) return;
    const gl = this.gl;
    const fIdx = gl.getUniformBlockIndex(program, 'VuroFrame');
    if (fIdx !== gl.INVALID_INDEX) gl.uniformBlockBinding(program, fIdx, UBO_BINDING_FRAME);
    const lIdx = gl.getUniformBlockIndex(program, 'VuroLights');
    if (lIdx !== gl.INVALID_INDEX) gl.uniformBlockBinding(program, lIdx, UBO_BINDING_LIGHTS);
    this.boundPrograms.add(program);
  }

  bindView(gridTextureUnit = 7) {
    if (this.disposed) return;
    const gl = this.gl;
    gl.bindBufferBase(gl.UNIFORM_BUFFER, UBO_BINDING_FRAME, this.frameUbo);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, UBO_BINDING_LIGHTS, this.lightsUbo);
    const prevActive = gl.getParameter(gl.ACTIVE_TEXTURE);
    gl.activeTexture(gl.TEXTURE0 + gridTextureUnit);
    gl.bindTexture(gl.TEXTURE_2D, this.gridTex);
    gl.activeTexture(prevActive);
  }

  dispose() {
    if (this.disposed) return;
    const gl = this.gl;
    gl.deleteBuffer(this.frameUbo);
    gl.deleteBuffer(this.lightsUbo);
    gl.deleteTexture(this.gridTex);
    this.disposed = true;
  }
}
