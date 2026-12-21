// SPDX-License-Identifier: Apache-2.0
import {readFileSync,writeFileSync} from 'node:fs';
import {join,resolve} from 'node:path';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {verify} from './build_release.mjs';
import {summarize} from './statistics.mjs';
const {evaluate} = await import(resolve('platform/vuro_web_cli/tests/chromium.mjs'));

// Each arm has independent storage. JS uses the same typed column layout,
// transforms, histogram, gather and WebGL submission as both Wasm variants.
async function measure(files) {
  const check = (ok,label) => { if (!ok) throw Error(label); };
  const urls = [];
  function url(source) {
    const path = URL.createObjectURL(new Blob([source],{type:'text/javascript'}));
    urls.push(path);
    return path;
  }
  const {instantiate,parameters,Table} = await import(url(files.table));
  const {reference} = await import(url(files.reference));
  const {Packer} = await import(url(files.pack.replace('./affine.mjs',url(files.affine))));
  const {AtlasDraw,link} = await import(url(files.draw));
  const {VuroWebGL2Executor} = await import(url(files.executor));
  for (const path of urls) URL.revokeObjectURL(path);
  const canvas = document.createElement('canvas');
  canvas.width = 256;
  canvas.height = 160;
  const gl = canvas.getContext('webgl2',{alpha:true,antialias:false,premultipliedAlpha:false,
    preserveDrawingBuffer:true,depth:true});
  check(gl,'WebGL2');
  const debug = gl.getExtension('WEBGL_debug_renderer_info');
  const renderer = gl.getParameter(debug.UNMASKED_RENDERER_WEBGL);
  check(/ANGLE.*Metal/i.test(renderer) && !/swiftshader|llvmpipe/i.test(renderer),renderer);
  const program = link(gl,files.vertex,files.fragment);
  const bytes = {simd128:new Uint8Array(files.simd128),scalar:new Uint8Array(files.scalar)};
  const capacity = 100000, bins = 4;
  const matrices = new Float32Array(16*capacity);
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D,texture);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MAG_FILTER,gl.NEAREST);
  gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,2,2,0,gl.RGBA,gl.UNSIGNED_BYTE,
    new Uint8Array([0,0,0,0, 243,83,53,255, 11,216,247,255, 225,239,88,255]));
  const view = {clip:[1,0,0,0,0,1,0,0,0,0,1.02,-2.02,0,0,1,0],eye:[0,0,1],
    spec:{n:1,mips:[{width:2,height:2,gutter:0}]},texture,framebuffer:null,
    width:canvas.width,height:canvas.height,pass:'color'};
  const make = async (name, multi = false) => {
    const {variant,wasm} = await instantiate(bytes,name === 'simd128');
    check(variant === (name === 'simd128' ? name : 'scalar'),'fallback');
    const initial = wasm.vuro_heap_top(), mark = wasm.vuro_heap_mark();
    const command = wasm.vuro_alloc(256);
    const table = new Table(wasm,capacity), pack = new Packer(table,bins);
    const draw = new AtlasDraw(gl,VuroWebGL2Executor,program,wasm.memory,command,capacity,multi);
    if (!multi) check(draw.executor.multi === null,'extension must be disabled');
    const pixels = new Uint8Array(view.width*view.height*4);
    const upload = new Uint32Array(wasm.memory.buffer,command,26);
    const gpu = new Float32Array(capacity*4);
    const vao = gl.createVertexArray();
    gl.bindVertexArray(vao);
    const indices = gl.createBuffer();
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,indices);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,new Uint16Array([0,1,2,0,2,5]),gl.STATIC_DRAW);
    gl.bindBuffer(gl.ARRAY_BUFFER,draw.buffers[0].buffer);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0,2,gl.FLOAT,false,8,0);
    for (let j = 1; j <= 3; ++j) {
      gl.enableVertexAttribArray(j);
      gl.vertexAttribDivisor(j,1);
    }
    gl.bindVertexArray(null);
    return {name,wasm,table,pack,draw,pixels,upload,vao,indices,gpu,initial,mark,
      top:wasm.vuro_heap_top(),buffer:wasm.memory.buffer};
  };
  const simd = await make('simd128'), js = await make('typedJS'), scalar = await make('scalar');
  const optional = await make('simd128',true);
  const all = [simd,js,scalar,optional];
  const t = Math.SQRT1_2;
  const p = parameters([t,0,t,0, -t,0,t,0, 0,t,t,0, 0,-t,t,0, 0,0,1,-1, 0,0,-1,100,
    0,0,1,0,1,1,view.height,6,3,1.5,0.25,0,7]);
  const planes = p.slice();
  function setup(name) {
    let seed = 93751;
    const rand = () => (seed = (Math.imul(1664525,seed)+1013904223) >>> 0)/2**32;
    const n = name === 'mobile' ? 12000 : capacity;
    const spread = name === 'dense' ? 0.93 : name === 'sparse' ? 5 : 1.5;
    p.set(planes);
    p[36] = name === 'dense' ? 0xffffffff : 7;
    for (const a of all) a.table.n = n;
    for (let i = 0; i < n; ++i) {
      const z = 2+rand()*90, x = (2*rand()-1)*spread*z, y = (2*rand()-1)*spread*z;
      const r = 0.02+rand()*1.5, scale = r*0.7;
      const rank = Math.floor(rand()*10), key = Math.floor(rand()*bins);
      const prev = i%5 === 4 ? 255 : i%5;
      const j = 16*i;
      matrices[j] = matrices[j+5] = matrices[j+10] = scale;
      matrices[j+12] = x; matrices[j+13] = y; matrices[j+14] = z; matrices[j+15] = 1;
      for (const {table:a} of all) {
        a.x[i] = x; a.y[i] = y; a.z[i] = z; a.r[i] = r;
        a.rank[i] = rank; a.id[i] = Math.imul(i,37)>>>0; a.prev[i] = prev;
        a.protected[i] = +(i%17 === 0); a.key[i] = key;
      }
    }
    for (const a of all) a.table.validate();
    return n;
  }
  // Early-out typed baseline with hoisted column views and f32 rounding at
  // each arithmetic operation. Check it against the separate loop oracle.
  const f = Math.fround;
  function distance(j,x,y,z) {
    return f(f(f(f(p[j]*x)+f(p[j+1]*y))+f(p[j+2]*z))+p[j+3]);
  }
  function typed(a) {
    const {n,x,y,z,r,rank,prev,row,m0,m1,m2,m3,protected:keep} = a;
    const span = f(p[29]*p[30]), near = p[28], h = p[34], limit = p[36];
    for (let i = 0; i < n; ++i) {
      row[i] = i;
      const u = x[i], v = y[i], w = z[i], radius = r[i];
      let k = -1;
      if ((rank[i] <= limit || keep[i]) &&
          distance(0,u,v,w) >= -radius && distance(4,u,v,w) >= -radius &&
          distance(8,u,v,w) >= -radius && distance(12,u,v,w) >= -radius &&
          distance(16,u,v,w) >= -radius && distance(20,u,v,w) >= -radius) {
        const d = distance(24,u,v,w);
        const size = p[35] ? f(span*radius) : f(f(span*radius)/Math.max(near,d));
        const last = prev[i], bias = last === 255 ? 0 : h;
        if ((f(d-radius) <= near && near <= f(d+radius)) || size >= f(p[31]+(last <= 0 ? -bias : bias))) k = 0;
        else if (size >= f(p[32]+(last <= 1 ? -bias : bias))) k = 1;
        else if (size >= f(p[33]+(last <= 2 ? -bias : bias))) k = 2;
        else k = 3;
      }
      m0[i] = +(k === 0); m1[i] = +(k === 1);
      m2[i] = +(k === 2); m3[i] = +(k === 3);
    }
  }
  // Equivalent stable typed-array compaction, with no Wasm compute in JS.
  function jsCompact(pack) {
    const a = pack.table, out = pack.selected, n = a.n, ends = pack.ends;
    let k = 0;
    for (let i=0; i<n; ++i) if (a.m0[i]) out[k++] = a.row[i];
    ends[0] = k;
    for (let i=0; i<n; ++i) if (a.m1[i]) out[k++] = a.row[i];
    ends[1] = k;
    for (let i=0; i<n; ++i) if (a.m2[i]) out[k++] = a.row[i];
    ends[2] = k;
    for (let i=0; i<n; ++i) if (a.m3[i]) out[k++] = a.row[i];
    ends[3] = k;
  }
  function uploadRows(arm) {
    const {upload:w,pack,draw} = arm;
    const size = pack.count*16;
    w[0] = 0x4f525556; w[1] = 0x00324c47; w[2] = 1; w[3] = 80; w[4] = 3;
    let k = 5;
    for (let i = 0; i < 3; ++i) {
      w[k++] = 1; w[k++] = i+1; w[k++] = 0; w[k++] = pack.rows[i].byteOffset; w[k++] = size;
    }
    draw.executor.invalidate();
    draw.executor.execute(w.byteOffset,80);
  }
  function submit(arm) {
    const {draw,pack,vao} = arm, ranges = pack.ranges;
    gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT);
    // Far ranges use the shared non-indexed command ABI. They also upload
    // the view used by the indexed draws. All row bytes were sent once.
    let j = pack.rangeCount*4;
    while (j && ranges[j-3] === 3) {
      j -= 4;
      draw.draw(pack.rows,ranges[j+2],ranges[j+3],view,0,0);
    }
    check(j < pack.rangeCount*4 && j > 0,'expected both draw paths');
    gl.useProgram(program);
    gl.bindVertexArray(vao);
    gl.bindBufferBase(gl.UNIFORM_BUFFER,0,draw.buffers[4].buffer);
    gl.enable(gl.DEPTH_TEST);
    for (let r = 0; r < j; r += 4) {
      for (let i = 1; i <= 3; ++i) {
        gl.bindBuffer(gl.ARRAY_BUFFER,draw.buffers[i].buffer);
        gl.vertexAttribPointer(i,4,gl.FLOAT,false,16,16*ranges[r+2]);
      }
      gl.drawElementsInstanced(gl.TRIANGLES,6,gl.UNSIGNED_SHORT,0,ranges[r+3]);
    }
    gl.bindVertexArray(null);
    gl.bindBufferBase(gl.UNIFORM_BUFFER,0,null);
    gl.bindBuffer(gl.ARRAY_BUFFER,null);
    gl.disable(gl.DEPTH_TEST);
    gl.useProgram(null);
  }
  function frame(arm) {
    const {table,pack,draw} = arm;
    const before = draw.executor.stats.uploadBytes;
    const start = performance.now();
    if (arm === js) typed(table);
    else table.run(p);
    const classified = performance.now();
    pack.ok = false;
    pack.refresh();
    pack.checkInputs();
    if (arm === js) jsCompact(pack);
    else pack.compact();
    const compacted = performance.now();
    check(pack.preflight(matrices),'overflow');
    const counted = performance.now();
    pack.scatter(matrices);
    const gathered = performance.now();
    uploadRows(arm);
    const uploaded = performance.now();
    submit(arm);
    const submitted = performance.now();
    // Synchronous full-frame readback includes GPU completion in every arm.
    gl.readPixels(0,0,view.width,view.height,gl.RGBA,gl.UNSIGNED_BYTE,arm.pixels);
    const end = performance.now();
    arm.uploaded = draw.executor.stats.uploadBytes-before;
    check(gl.getError() === 0 && !gl.isContextLost(),'GPU completion');
    check(arm.wasm.memory.buffer === arm.buffer && arm.wasm.vuro_heap_top() === arm.top,'growth');
    return [classified-start,compacted-classified,counted-compacted,gathered-counted,
      uploaded-gathered,submitted-uploaded,end-submitted,end-start];
  }
  function same(a,b,n,label) {
    for (let i = 0; i < n; ++i) if (!Object.is(a[i],b[i])) throw Error(label+' mismatch '+i);
  }
  function parity(a,b,gpu = false) {
    const n = a.table.n, count = a.pack.count, ranges = a.pack.rangeCount;
    check(count === b.pack.count && ranges === b.pack.rangeCount && a.uploaded === b.uploaded &&
      a.uploaded === count*48 + bins*96,'count or upload');
    for (const name of ['row','m0','m1','m2','m3']) same(a.table[name],b.table[name],n,name);
    same(a.pack.selected,b.pack.selected,count,'compact');
    same(a.pack.ids,b.pack.ids,count,'ids');
    same(a.pack.signs,b.pack.signs,count,'signs');
    same(a.pack.ranges,b.pack.ranges,ranges*4,'ranges');
    for (let j = 0; j < 3; ++j) {
      same(a.pack.rows[j],b.pack.rows[j],count*4,'row');
      if (gpu) for (const arm of [a,b]) {
        gl.bindBuffer(gl.ARRAY_BUFFER,arm.draw.buffers[j+1].buffer);
        gl.getBufferSubData(gl.ARRAY_BUFFER,0,arm.gpu,0,count*4);
        same(arm.gpu,arm.pack.rows[j],count*4,'GPU buffer');
      }
    }
    gl.bindBuffer(gl.ARRAY_BUFFER,null);
    same(a.pixels,b.pixels,a.pixels.length,'RGBA');
    check(a.pixels.some(x => x !== 0),'empty frame');
    check(gl.getError() === 0,'readback');
  }

  const controls = {};
  for (const scene of ['sparse','dense','mobile','primary']) {
    const n = setup(scene);
    const samples = {};
    for (const arm of [simd,js,scalar]) {
      const rows = samples[arm.name] = [];
      for (let i = 0; i < 4; ++i) frame(arm);
      for (let i = 0; i < 12; ++i) rows.push(frame(arm));
    }
    parity(simd,js,true);
    parity(simd,scalar,true);
    reference(js.table,p);
    parity(simd,js);
    controls[scene] = {n,visible:simd.pack.count,ranges:simd.pack.rangeCount,uploadBytes:simd.uploaded,samples};
  }
  const extensionAvailable = !!optional.draw.executor.multi;
  const extensionSamples = [];
  for (let i = 0; i < 12; ++i) extensionSamples.push(frame(optional));
  parity(simd,optional,true);
  controls.optionalExtension = {n:capacity,visible:optional.pack.count,
    extensionAvailable,samples:{simd128:extensionSamples}};

  const comparisons = {};
  for (const baseline of [js,scalar]) {
    const windows = comparisons[baseline.name] = [];
    for (let i = 0; i < 30; ++i) {
      const order = i%2 ? 'BAAB' : 'ABBA';
      const samples = [];
      for (const label of order) {
        const arm = label === 'A' ? simd : baseline;
        for (let j = 0; j < 8; ++j) samples.push(frame(arm));
      }
      parity(simd,baseline);
      windows.push({order,samples});
    }
    parity(simd,baseline,true);
  }
  for (const arm of all) {
    arm.draw.dispose();
    gl.deleteBuffer(arm.indices);
    gl.deleteVertexArray(arm.vao);
    arm.pack.dispose();
    arm.table.dispose();
    arm.wasm.vuro_heap_rewind(arm.mark);
    check(arm.wasm.vuro_heap_top() === arm.initial,'unreleased command memory');
  }
  gl.deleteTexture(texture);
  gl.deleteProgram(program);
  return {renderer,extensionEnabled:!!simd.draw.executor.multi,scalarFallback:scalar.name === 'scalar',
    width:view.width,height:view.height,
    completion:'synchronous RGBA8 readback',controls,comparisons};
}

const dir = resolve(process.argv[2]);
const read = name => readFileSync(join(dir,name));
const manifestSha256 = createHash('sha256').update(read('manifest.json')).digest('hex');
verify(dir,manifestSha256);
const sources = {
  table:'classify/classify.mjs',reference:'classify/reference.mjs',pack:'pack/pack.mjs',
  affine:'pack/affine.mjs',draw:'atlas/draw.mjs',executor:'atlas/vuro_webgl2_executor.mjs',
  vertex:'atlas/project.shade.vert.glsl',fragment:'atlas/cutout.frag.glsl'
};
const files = {};
for (const [key,path] of Object.entries(sources)) files[key] = read(path).toString();
for (const key of ['scalar','simd128']) files[key] = [...read('classify/classify.wasm32-'+key+'.wasm')];
const raw = await evaluate(measure,files);
const report = summarize(raw);
console.log(JSON.stringify(report,null,2));
if (process.argv[3]) writeFileSync(process.argv[3],JSON.stringify({manifestSha256,report,raw},null,2)+'\n',{flag:'wx'});
for (const baseline of ['typedJS','scalar']) {
  assert(report.comparisons[baseline].ci95[0] > 0,'nonpositive speedup lower bound vs '+baseline);
}
console.log('ANGLE Metal end-to-end comparisons PASS');
