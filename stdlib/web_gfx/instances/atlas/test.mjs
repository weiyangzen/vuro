// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {adaptFiles,adapt} from './adapter.mjs';
import {layout,bake,bakeDigest,directionTile,tileDirection,tileBounds} from './bake.mjs';
const {evaluate} = await import(resolve('platform/vuro_web_cli/tests/chromium.mjs'));

const dir = process.argv[2];
const read = path => readFileSync(join(dir,path),'utf8');
adaptFiles(dir);
const vectors = JSON.parse(readFileSync(new URL('vectors.json',import.meta.url)));
const spec = layout(4,12,8,2,2);
assert.deepEqual(spec,vectors.spec);
for (const [x,y,z,i,j] of vectors.directions) assert.deepEqual(directionTile(4,x,y,z),[i,j]);
for (const [i,box] of vectors.bounds.entries()) assert.deepEqual(tileBounds(spec,1,2,i),box);
for (const n of [1,2,3,4,7,8,16,33]) {
  for (let i=0; i<n; ++i) for (let j=0; j<n; ++j) {
    assert.deepEqual(directionTile(n,...tileDirection(n,i,j)),[i,j]);
  }
}
assert.throws(() => directionTile(4,0,0,0));
assert.throws(() => directionTile(4,NaN,1,0));
assert.throws(() => layout(4,12,8,1,2));
assert.throws(() => adapt(read('cutout.frag.glsl')));
const bindings = JSON.parse(read('project.shade.bindings.json'));
assert.deepEqual(bindings.vao.attributes.map(a => [a.location,a.size,a.stride,a.divisor]),
  [[0,2,8,0],[1,4,16,1],[2,4,16,1],[3,4,16,1]]);
assert.equal(bindings.ubo.size,96);
assert.deepEqual(bindings.ubo.fields.map(a=>a.offset),[0,16,32,48,64,76,80,84,88]);
assert.deepEqual(bindings.samplers,[{name:'image',symbol:'s0',type:'sampler2D',unit:0}]);
const pixels = bake(spec,(_,w,h,level,i,j) => {
  const data = new Uint8Array(w*h*4);
  for (let y=0; y<h; ++y) for (let x=0; x<w; ++x) {
    data.set([32+i*48,32+j*48,64+level,x < w/2 ? 127 : 128],4*(w*y+x));
  }
  return data;
});
for (const [index,{width:w,height:h}] of spec.mips.entries()) {
  const bytes = pixels[index];
  const baked = Buffer.concat(vectors.rgba8RowsBase64[index].map(row => Buffer.from(row,'base64')));
  assert.equal(baked.compare(bytes),0);
  for (let y=0; y<h*4; ++y) for (let x=0; x<w*4; ++x) {
    const start = 4*(w*4*y+x);
    assert.deepEqual(Array.from(bytes.slice(start,start+4)),
      [32+Math.floor(x/w)*48,32+Math.floor(y/h)*48,64+index,x%w<w/2?127:128]);
  }
}
const sha = await bakeDigest(spec,pixels);
assert.equal(sha,vectors.bakeSha256);
pixels[1][0] ^= 1;
assert.notEqual(await bakeDigest(spec,pixels),sha);

async function browser({vectors,raw,cutout,vertex,executor,draw,bytes}) {
  const check = (ok,msg) => { if (!ok) throw Error(msg); };
  async function module(source) {
    const url = URL.createObjectURL(new Blob([source],{type:'text/javascript'}));
    try { return await import(url); } finally { URL.revokeObjectURL(url); }
  }
  const {VuroWebGL2Executor} = await module(executor);
  const {AtlasDraw,link} = await module(draw);
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 32;
  const gl = canvas.getContext('webgl2',{antialias:false,premultipliedAlpha:false,preserveDrawingBuffer:true});
  check(gl,'webgl2');
  const debug = gl.getExtension('WEBGL_debug_renderer_info');
  const renderer = gl.getParameter(debug.UNMASKED_RENDERER_WEBGL);
  check(/ANGLE.*Metal/i.test(renderer) && !/SwiftShader|llvmpipe/i.test(renderer),renderer);
  const clean = () => check(gl.getError() === 0 && !gl.isContextLost(),'GL error');
  const memory = new WebAssembly.Memory({initial:1});
  const rows = [0,1,2].map(i => new Float32Array(memory.buffer,256+32*i,8));
  rows[0].set([1,0,0,0,1,0,0,0]);
  rows[1].set([0,1,0,0,0,1,0,0]);
  rows[2].set([0,0,1,-0.5,0,0,1,0.5]);
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D,texture);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MAG_FILTER,gl.NEAREST);
  gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,48,32,0,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array(bytes));
  const solid = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D,solid);
  gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,1,1,0,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array([0,0,255,255]));
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.NEAREST);
  const view = {clip:[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1],eye:[0,0,1],
    spec:vectors.spec,texture,framebuffer:null,width:32,height:32,pass:'color'};
  const original = link(gl,vertex,raw), program = link(gl,vertex,cutout);
  const atlas = new AtlasDraw(gl,VuroWebGL2Executor,program,memory,0,2);
  const pixel = new Uint8Array(4);
  function expect(x,rgba) {
    gl.readPixels(x,16,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
    check(pixel.every((v,i) => v === rgba[i]),'pixel '+x+' got '+pixel+' expected '+rgba+' eye '+view.eye);
  }
  const clear = () => gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT);
  for (const [x,y,z,i,j] of vectors.directions) {
    clear();
    view.eye = [x,y,z];
    atlas.draw(rows,0,1,view);
    expect(24,[32+i*48,32+j*48,64,128]);
    expect(8,[0,0,0,0]);
  }
  view.eye = [0,0,1];
  for (const pass of ['color','depth','shadow']) {
    clear();
    view.pass = pass;
    view.texture = texture;
    atlas.draw(rows,0,1,view);
    view.texture = solid;
    view.pass = 'color';
    atlas.draw(rows,1,1,view);
    expect(8,[0,0,255,255]);
    expect(24,pass === 'color' ? [128,128,64,128] : [0,0,0,0]);
    const upload = atlas.executor.stats.uploadBytes;
    clear();
    atlas.draw(rows,1,1,view,0,0);
    check(atlas.executor.stats.uploadBytes === upload+96,'clean rows uploaded');
    expect(24,[0,0,255,255]);
  }
  // Upload each half separately, then draw the retained left half again
  // without upload. This catches ignoring a nonzero instance byte offset.
  clear();
  rows[0].set([0.5,0,0,-0.5,0.5,0,0,0.5]);
  atlas.draw(rows,0,1,view);
  expect(8,[0,0,255,255]);
  expect(24,[0,0,0,0]);
  clear();
  atlas.draw(rows,1,1,view);
  expect(8,[0,0,0,0]);
  expect(24,[0,0,255,255]);
  rows[0].set([1,0,0,0,1,0,0,0]);
  atlas.draw(rows,0,1,view,0,0);
  expect(8,[0,0,255,255]);
  expect(24,[0,0,255,255]);
  const stream = atlas.commands;
  check(stream[0] === 0x4f525556 && stream[1] === 0x00324c47 && stream[2] === 1 &&
    stream[13] === 4 && stream[14] === gl.TRIANGLES && stream[15] === 0 &&
    stream[16] === 6 && stream[17] === 1,'quad ABI');
  // Exactly one half is representable in floating point texture storage.
  const floating = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D,floating);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MAG_FILTER,gl.NEAREST);
  view.texture = floating;
  for (const [alpha,visible] of vectors.alpha) {
    gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA32F,1,1,0,gl.RGBA,gl.FLOAT,new Float32Array([1,0,0,alpha]));
    clear();
    atlas.draw(rows,0,1,view);
    gl.readPixels(16,16,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
    check(pixel[0] === (visible ? 255 : 0),'alpha tie '+alpha);
  }
  view.texture = texture;
  gl.bindVertexArray(gl.createVertexArray());
  gl.useProgram(original);
  gl.bindBuffer(gl.ARRAY_BUFFER,gl.createBuffer());
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,gl.createBuffer());
  const ubo = gl.createBuffer();
  gl.bindBuffer(gl.UNIFORM_BUFFER,ubo);
  gl.bufferData(gl.UNIFORM_BUFFER,1024,gl.DYNAMIC_DRAW);
  gl.bindBufferRange(gl.UNIFORM_BUFFER,0,ubo,256,256);
  gl.bindBuffer(gl.UNIFORM_BUFFER,gl.createBuffer());
  gl.bindSampler(0,gl.createSampler());
  gl.activeTexture(gl.TEXTURE3);
  gl.bindTexture(gl.TEXTURE_2D,gl.createTexture());
  gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,gl.createFramebuffer());
  gl.bindFramebuffer(gl.READ_FRAMEBUFFER,gl.createFramebuffer());
  gl.enable(gl.BLEND);
  gl.enable(gl.RASTERIZER_DISCARD);
  gl.enable(gl.CULL_FACE);
  gl.enable(gl.SCISSOR_TEST);
  gl.enable(gl.STENCIL_TEST);
  gl.enable(gl.POLYGON_OFFSET_FILL);
  gl.viewport(1,2,5,6);
  gl.depthMask(false);
  gl.depthFunc(gl.ALWAYS);
  gl.colorMask(false,true,false,true);
  const state = () => {
    const list = ['VERTEX_ARRAY_BINDING','CURRENT_PROGRAM','ARRAY_BUFFER_BINDING','UNIFORM_BUFFER_BINDING',
      'ELEMENT_ARRAY_BUFFER_BINDING','DRAW_FRAMEBUFFER_BINDING','READ_FRAMEBUFFER_BINDING','ACTIVE_TEXTURE',
      'TEXTURE_BINDING_2D','BLEND','DEPTH_TEST','DEPTH_WRITEMASK','DEPTH_FUNC','RASTERIZER_DISCARD',
      'CULL_FACE','SCISSOR_TEST','POLYGON_OFFSET_FILL','STENCIL_TEST','TRANSFORM_FEEDBACK_BINDING'];
    const result = list.map(k => gl.getParameter(gl[k]));
    result.push(...gl.getParameter(gl.VIEWPORT),...gl.getParameter(gl.COLOR_WRITEMASK));
    for (const key of [gl.UNIFORM_BUFFER_BINDING,gl.UNIFORM_BUFFER_START,gl.UNIFORM_BUFFER_SIZE]) {
      result.push(gl.getIndexedParameter(key,0));
    }
    gl.activeTexture(gl.TEXTURE0);
    result.push(gl.getParameter(gl.TEXTURE_BINDING_2D),gl.getParameter(gl.SAMPLER_BINDING));
    gl.activeTexture(gl.TEXTURE3);
    return result;
  };
  const before = state(), execute = atlas.executor.execute;
  for (const fault of [false,true]) {
    let failed = false;
    atlas.executor.execute = function(...args) {
      execute.apply(this,args);
      if (fault) throw Error('forced');
    };
    try { atlas.draw(rows,1,1,view); } catch (e) { failed = e.message === 'forced'; }
    check(failed === fault,'error propagation');
    state().forEach((v,i) => check(v === before[i],'restore '+i));
    clean();
  }
  const reject = () => {
    try { atlas.draw(rows,0,1,view); } catch (e) { return e instanceof RangeError; }
    return false;
  };
  view.eye = [0,0,0];
  check(reject(),'zero direction');
  view.eye = [0,0,1];
  atlas.executor.execute = execute;
  const ext = gl.getExtension('WEBGL_lose_context');
  check(ext,'context loss extension');
  await new Promise(resolve => {
    canvas.addEventListener('webglcontextlost',e => {e.preventDefault();resolve();},{once:true});
    ext.loseContext();
  });
  check(gl.isContextLost() && reject(),'lost context');
  await new Promise(resolve => {
    canvas.addEventListener('webglcontextrestored',resolve,{once:true});
    setTimeout(()=>ext.restoreContext(),100);
  });
  const rebuilt = link(gl,vertex,cutout);
  const fresh = new AtlasDraw(gl,VuroWebGL2Executor,rebuilt,memory,0,2);
  view.texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D,view.texture);
  gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,1,1,0,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array([0,255,0,255]));
  clear();
  fresh.draw(rows,0,1,view);
  expect(16,[0,255,0,255]);
  fresh.dispose();
  clean();
  return {renderer,directions:vectors.directions.length,draws:atlas.executor.stats.drawCalls,restored:true};
}
console.log(await evaluate(browser,{vectors,raw:read('project.shade.frag.glsl'),cutout:read('cutout.frag.glsl'),
  vertex:read('project.shade.vert.glsl'),executor:read('vuro_webgl2_executor.mjs'),
  draw:readFileSync(new URL('draw.mjs',import.meta.url),'utf8'),bytes:Array.from(pixels[0])}));
