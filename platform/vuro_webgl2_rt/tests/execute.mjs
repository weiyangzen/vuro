// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { VuroWebGL2Executor } from '../vuro_webgl2_executor.mjs';

const sample = readFileSync(0);
const registry = {
  pipelines: [{ program:'a', vao:'x', indexBytes:64 }, { program:'b', vao:'y' }],
  buffers: [{ buffer:'data', bytes:256 },{ buffer:'params', bytes:64 }],
  feedbacks: ['tf']
};

class FakeGL {
  constructor(fast) {
    for (const key of ['ARRAY_BUFFER','UNIFORM_BUFFER','UNIFORM_BUFFER_BINDING','UNIFORM_BUFFER_START',
      'UNIFORM_BUFFER_SIZE','TRANSFORM_FEEDBACK','TRANSFORM_FEEDBACK_BINDING','TRANSFORM_FEEDBACK_ACTIVE',
      'RASTERIZER_DISCARD','VERTEX_ARRAY_BINDING','CURRENT_PROGRAM','ARRAY_BUFFER_BINDING',
      'MAX_UNIFORM_BUFFER_BINDINGS','ALREADY_SIGNALED','TIMEOUT_EXPIRED','CONDITION_SATISFIED',
      'WAIT_FAILED','SYNC_GPU_COMMANDS_COMPLETE']) this[key] = key;
    this.POINTS = 0;
    this.state = { ARRAY_BUFFER_BINDING:'old array',UNIFORM_BUFFER_BINDING:'old uniform',
      MAX_UNIFORM_BUFFER_BINDINGS:8,CURRENT_PROGRAM:'old program',VERTEX_ARRAY_BINDING:'old vao',
      TRANSFORM_FEEDBACK_BINDING:'old tf',TRANSFORM_FEEDBACK_ACTIVE:false,RASTERIZER_DISCARD:false };
    this.slot = ['old range',256,64];
    this.fast = fast;
    this.ready = this.TIMEOUT_EXPIRED;
    this.binds = this.bases = this.draws = this.programs = this.vaos = 0;
    this.uploads = this.fences = this.deleted = this.multis = this.elements = 0;
  }
  getExtension(name) { assert.equal(name,'WEBGL_multi_draw'); return this.fast ? this : null; }
  getParameter(k) { return this.state[k]; }
  getIndexedParameter(k,i) {
    assert.equal(i,2);
    return this.slot[[this.UNIFORM_BUFFER_BINDING,this.UNIFORM_BUFFER_START,this.UNIFORM_BUFFER_SIZE].indexOf(k)];
  }
  isEnabled(k) { return this.state[k]; }
  enable(k) { this.state[k]=true; }
  disable(k) { this.state[k]=false; }
  bindTransformFeedback(_,obj) { this.state.TRANSFORM_FEEDBACK_BINDING=obj; }
  beginTransformFeedback(mode) {
    assert.equal(mode,this.POINTS);
    assert.equal(this.state.TRANSFORM_FEEDBACK_BINDING,'tf');
    assert.equal(this.state.RASTERIZER_DISCARD,true);
    this.state.TRANSFORM_FEEDBACK_ACTIVE=true;
  }
  endTransformFeedback() { this.state.TRANSFORM_FEEDBACK_ACTIVE=false; }
  useProgram(p) { this.programs++; this.state.CURRENT_PROGRAM=p; }
  bindVertexArray(v) { this.vaos++; this.state.VERTEX_ARRAY_BINDING=v; }
  bindBuffer(t,b) { this.state[t+'_BINDING']=b; this.binds++; }
  bindBufferBase(t,i,b) {
    assert.equal(t,this.UNIFORM_BUFFER); assert.equal(i,2);
    this.state.UNIFORM_BUFFER_BINDING=b; this.slot=[b,0,0]; this.bases++;
  }
  bindBufferRange(t,i,b,start,size) {
    this.bindBufferBase(t,i,b);
    this.slot=[b,start,size];
  }
  bufferSubData(t,dst,view,src,n) {
    assert.equal(arguments.length,5);
    assert.strictEqual(view,this.executor.bytes);
    if (t === this.ARRAY_BUFFER) {
      assert.equal(this.state.ARRAY_BUFFER_BINDING,'data');
      assert.equal(dst,4); assert.equal(src,1024); assert.equal(n,17);
    } else {
      assert.equal(this.slot[0],'params');
      assert.equal(dst,0); assert.equal(src,2048); assert.equal(n,16);
    }
    this.uploads++;
  }
  drawArraysInstanced(m,f,n,k) {
    assert.equal(this.state.RASTERIZER_DISCARD,false);
    assert.equal(this.state.CURRENT_PROGRAM,'a');
    assert.equal(m,4); assert.equal(f,0); assert.equal(n,3); assert.equal(k,7); this.draws++;
  }
  drawElements(m,n,t,start) {
    const i=this.elements%3;
    assert.equal(m,4); assert.equal(n,i+1); assert.equal(t,0x1403); assert.equal(start,i*8);
    this.elements++;
  }
  multiDrawElementsWEBGL(m,counts,first,t,offsets,off,n) {
    assert.equal(m,4); assert.equal(t,0x1403);
    assert.strictEqual(counts,this.executor.ints);
    assert.strictEqual(offsets,this.executor.ints);
    assert.equal(first,64); assert.equal(off,68); assert.equal(n,3);
    this.multis++;
  }
  drawArrays(m,f,n) {
    if (this.fail) throw new Error('intentional draw failure');
    assert.equal(this.state.CURRENT_PROGRAM,'b');
    assert.equal(this.state.TRANSFORM_FEEDBACK_ACTIVE,true);
    assert.equal(m,0); assert.equal(f,1); assert.equal(n,8);
    this.draws++;
  }
  fenceSync(kind,flags) {
    assert.equal(kind,this.SYNC_GPU_COMMANDS_COMPLETE); assert.equal(flags,0); return ++this.fences;
  }
  clientWaitSync(_,flags,time) { assert.equal(flags,0); assert.equal(time,0); return this.ready; }
  deleteSync() { this.deleted++; }
  flush() {}
}
for (const fast of [false,true]) {
  const gl=new FakeGL(fast);
  const memory=new WebAssembly.Memory({initial:1,maximum:2});
  const exec=new VuroWebGL2Executor(gl,memory,registry);
  gl.executor=exec;
  const p=4096,n=sample.length;
  exec.bytes.set(sample,p);
  exec.words.set([1,2,3,0,0,8,16],64);
  // Invalid streams must have no GL side effects, including a bad final command.
  for (let i=0;i<n;i++) assert.throws(()=>exec.execute(p,i),RangeError);
  for(const [i,x] of [[0,0],[2,2],[4,2],[5,8],[6,9],[7,256],[8,65536],[n/4-1,99]]) {
    const old=exec.words[p/4+i];
    exec.words[p/4+i]=x;
    assert.throws(()=>exec.execute(p,n),RangeError);
    exec.words[p/4+i]=old;
  }
  for (const [i,x] of [[65,-1],[68,1],[70,64]]) {
    const old=exec.words[i]; exec.words[i]=x;
    assert.throws(()=>exec.execute(p,n),RangeError); exec.words[i]=old;
  }
  assert.equal(gl.uploads,0);
  const saved=Uint8Array.prototype.subarray, savedInt=Int32Array.prototype.subarray;
  const forbid=()=>{throw new Error('per-frame view allocation');};
  try {
    Uint8Array.prototype.subarray=Int32Array.prototype.subarray=forbid;
    assert.equal(exec.execute(p,n),true);
    assert.equal(exec.execute(p,n),true);
    assert.equal(exec.execute(p,n),false);
  } finally {
    Uint8Array.prototype.subarray=saved; Int32Array.prototype.subarray=savedInt;
  }
  assert.equal(gl.fences,2); assert.equal(gl.deleted,0);
  assert.equal(gl.uploads,8); assert.equal(gl.binds,1); assert.equal(gl.bases,1);
  assert.equal(gl.programs,4); assert.equal(gl.vaos,4);
  assert.equal(gl.elements,fast ? 0 : 6);
  assert.equal(gl.multis,fast ? 2 : 0);
  assert.equal(exec.stats.subdraws,10); assert.equal(exec.stats.skipped,1);
  assert.equal(exec.stats.viewRefreshes,1);
  const old=exec.bytes;
  memory.grow(1);
  gl.ready=gl.CONDITION_SATISFIED;
  gl.state.RASTERIZER_DISCARD=true;
  gl.slot=['external buffer',256,128];
  const before={...gl.state}, slot=[...gl.slot];
  assert.equal(exec.executeThree(p,n),true);
  assert.equal(exec.stats.viewRefreshes,2);
  assert.notEqual(old,exec.bytes);
  assert.equal(gl.deleted,2);
  assert.deepEqual(gl.state,before);assert.deepEqual(gl.slot,slot);
  gl.fail=true;
  assert.throws(()=>exec.executeThree(p,n),/intentional/);
  assert.deepEqual(gl.state,before);assert.deepEqual(gl.slot,slot);
  gl.fail=false;
  exec.executeThree(p,n);
  gl.ready=gl.WAIT_FAILED;
  assert.throws(()=>exec.executeThree(p,n),/fence wait/);
  exec.dispose();
  assert.equal(gl.deleted,gl.fences);
}
console.log('Rust -> VUROGL2 -> ESM PASS, all 7 opcodes, multi-draw + fallback, no subarray, view refresh, cache, 2-slot backpressure, Three state and exception restoration');
