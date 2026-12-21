// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { evaluate } from './chromium.mjs';

const [dir, vectors] = process.argv.slice(2);
const manifest = JSON.parse(readFileSync(join(dir,'manifest.json')));
const files = {};
const sha = data => createHash('sha256').update(data).digest('hex');
assert.equal(manifest.sourceSha256,sha(readFileSync('examples/wave.vuro')));
assert.equal(manifest.interfaceSha256,sha(readFileSync('examples/wave.web.json')));
for (const a of manifest.artifacts) {
  const data = readFileSync(join(dir,a.path));
  assert.equal(sha(data),a.sha256);
  assert.equal(data.length,a.bytes);
  files[a.path]=a.path.endsWith('.wasm') ? [...data] : data.toString('utf8');
}
assert.equal(manifest.wasm.length,4);
assert.equal(manifest.glsl300.length,3);
const ref = JSON.parse(readFileSync(vectors));
const receipt = await evaluate(async ({files,manifest,ref})=>{
  const check=(ok,text)=>{ if(!ok) throw new Error(text); };
  const bytes = new TextEncoder().encode(files['vuro_webgl2_executor.mjs']);
  const url=URL.createObjectURL(new Blob([bytes],{type:'text/javascript'}));
  const {VuroWebGL2Executor}=await import(url);
  URL.revokeObjectURL(url);
  const canvas=document.createElement('canvas');
  canvas.width=ref.width;
  canvas.height=ref.height;
  const gl=canvas.getContext('webgl2',{antialias:false,alpha:true,premultipliedAlpha:false,preserveDrawingBuffer:true});
  check(gl,'WebGL2 unavailable');
  const debug=gl.getExtension('WEBGL_debug_renderer_info');
  check(debug,'required renderer information unavailable');
  const renderer=gl.getParameter(debug.UNMASKED_RENDERER_WEBGL);
  check(/ANGLE.*Metal/i.test(renderer) && !/swiftshader|llvmpipe/i.test(renderer),renderer);
  const multi=!!gl.getExtension('WEBGL_multi_draw');
  const clean=label=>{
    const err=gl.getError();
    check(err===gl.NO_ERROR && !gl.isContextLost(),label+' WebGL error '+err);
  };
  const result={renderer,multi,programs:0,wasmChecks:0,tfChecks:0,tfSeparateRows:0,
    tfInterleavedRows:0,renderPasses:0,pixels:0,maxPixelError:0,maxTfError:0,
    wasmKills:0,tfKills:0,renderKills:0,stateRestores:0};
  const desc=key=>manifest.entries.find(x=>x.entry===key && x.stage==='tf-map');
  const arrays={f32:Float32Array,i32:Int32Array,u32:Uint32Array};
  const reference={};
  function wasm(key,data,mutant=false) {
    check(WebAssembly.validate(data),'invalid Wasm mutation or module');
    const w=new WebAssembly.Instance(new WebAssembly.Module(data)).exports;
    const fixture=ref[key], n=fixture.length, entry=desc(key);
    const columns=entry.outputs.map(()=>w.vuro_alloc(n*4));
    const views=entry.outputs.map((o,i)=>new arrays[o.type](w.memory.buffer,columns[i],n));
    if (key==='advance') {
      const h=w.vuro_alloc(8+columns.length*4);
      new Uint32Array(w.memory.buffer,h,columns.length+2).set([n,n,...columns]);
      for(let i=0;i<n;i++) for(let c=0;c<columns.length;c++) views[c][i]=fixture[i][0][c];
      w.advance(h,...fixture[0][0].slice(7));
    } else {
      const x=w.vuro_alloc(n*4);
      new Float32Array(w.memory.buffer,x,n).set(fixture.map(row=>row[0][0]));
      w.expand(n,x,...columns);
    }
    let mismatches=0;
    for(let i=0;i<n;i++) for(let c=0;c<columns.length;c++) {
      const want=fixture[i][1][c], got=views[c][i];
      const epsilon=key==='advance' && (c===3 || c===4) ? 1e-6 : 0;
      const expected=entry.outputs[c].type==='f32'?Math.fround(want):want;
      if (!(Math.abs(got-expected)<=epsilon)) {
        if (!mutant) throw new Error('Wasm '+key+' row '+i+' channel '+c+' got '+got+' expected '+expected);
        mismatches++;
      }
      if (!mutant && reference[key]) check(Object.is(got,reference[key][c][i]),'SIMD and scalar divergence');
    }
    if (!mutant) {
      reference[key]=views;
      result.wasmChecks+=n*columns.length;
    }
    return mismatches;
  }
  for (const item of manifest.wasm) wasm(item.entry,new Uint8Array(files[item.file]));
  for (const m of ref.mutations) {
    const data=new Uint8Array(files[m.file]);
    check(data[m.offset]===m.from && m.from!==m.to,'stale mutation location');
    data[m.offset]=m.to;
    check(wasm('advance',data,true)>0,'surviving Wasm mutant '+JSON.stringify(m));
    result.wasmKills++;
  }

  function shader(type,source) {
    const s=gl.createShader(type);
    gl.shaderSource(s,source);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s,gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s)+'\n'+source);
    return s;
  }
  function replace(source,mutation) {
    if (!mutation) return source;
    const [from,to]=mutation;
    const changed=source.replace(from,to);
    check(changed!==source,'missing mutation site '+from);
    return changed;
  }
  function link(key,mutV,mutF) {
    const bindings=JSON.parse(files[key+'.bindings.json']);
    const program=gl.createProgram();
    for (const [type,s] of [[gl.VERTEX_SHADER,replace(files[key+'.vert.glsl'],mutV)],
      [gl.FRAGMENT_SHADER,replace(files[key+'.frag.glsl'],mutF)]]) {
      const compiled=shader(type,s);
      gl.attachShader(program,compiled);
      gl.deleteShader(compiled);
    }
    const tf=bindings.tf;
    if (tf.varyings.length) gl.transformFeedbackVaryings(program,tf.varyings.map(v=>v.symbol),gl[tf.mode]);
    gl.linkProgram(program);
    check(gl.getProgramParameter(program,gl.LINK_STATUS),key+' '+gl.getProgramInfoLog(program));
    check(gl.getProgramParameter(program,gl.TRANSFORM_FEEDBACK_VARYINGS)===tf.varyings.length,'TF count');
    for (const [i,v] of tf.varyings.entries()) {
      const f=gl.getTransformFeedbackVarying(program,i);
      const type={vec4:gl.FLOAT_VEC4,ivec4:gl.INT_VEC4,uvec4:gl.UNSIGNED_INT_VEC4}[v.type];
      check(f.name===v.symbol && f.type===type && f.size===1,'TF type or name');
    }
    if (!mutV && !mutF) result.programs++;
    return {program,bindings};
  }
  function createBuffer(target,n) {
    const buf=gl.createBuffer();
    gl.bindBuffer(target,buf);
    gl.bufferData(target,n,gl.DYNAMIC_DRAW);
    return buf;
  }
  const texture=gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D,texture);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.NEAREST);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MAG_FILTER,gl.NEAREST);
  gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,1,1,0,gl.RGBA,gl.UNSIGNED_BYTE,new Uint8Array([204,0,0,255]));
  const foreignVao=gl.createVertexArray();
  const foreignUbo=createBuffer(gl.UNIFORM_BUFFER,512);
  const foreignArray=createBuffer(gl.ARRAY_BUFFER,64);
  const foreignTf=gl.createTransformFeedback();
  gl.disable(gl.DITHER);
  function submit(key,stream,mutV,mutF,useMulti=true) {
    const {program,bindings:b}=link(key,mutV,mutF);
    const isTF=b.tf.varyings.length>0;
    const rows=isTF?ref[key].length:3;
    const vao=gl.createVertexArray();
    gl.bindVertexArray(vao);
    const memory=new WebAssembly.Memory({initial:2});
    const w=new Uint32Array(memory.buffer);
    w.set(ref.streams[stream],ref.base/4);
    w.set([3,3],(ref.base+512)/4);
    w.set([0,6],(ref.base+544)/4);
    const resources={pipelines:[{program,vao,indexBytes:12}],buffers:[],feedbacks:[]};
    const buffers=resources.buffers;
    for(const a of b.vao.attributes) {
      const Type={FLOAT:Float32Array,UNSIGNED_INT:Uint32Array,INT:Int32Array}[a.type];
      const count=a.divisor ? 1 : rows;
      const view=new Type(memory.buffer,ref.base+2048+a.vbo*4096,count*a.size);
      if(isTF) {
        for (const [j,field] of a.fields.entries()) {
          const col=key==='advance'?desc(key).buffers[0].columns.findIndex(c=>c.name===field):0;
          check(col>=0,'missing input field');
          for (let i=0;i<count;i++) view[i*a.size+j]=ref[key][i][0][col];
        }
      } else if (a.divisor) view.set([3]);
      else view.set([-1,-1,3,-1,-1,3]);
      const buffer=createBuffer(gl.ARRAY_BUFFER,view.byteLength);
      buffers.push({buffer,bytes:view.byteLength});
      const i=a.location;
      if (!mutV && !mutF) check(gl.getAttribLocation(program,a.symbol)===i,'attribute '+a.symbol);
      gl.enableVertexAttribArray(i);
      if(a.pointer==='vertexAttribIPointer') gl.vertexAttribIPointer(i,a.size,gl[a.type],a.stride,a.offset);
      else gl.vertexAttribPointer(i,a.size,gl[a.type],a.normalized,a.stride,a.offset);
      gl.vertexAttribDivisor(i,a.divisor);
    }
    if(b.ubo.size) {
      const buf=createBuffer(gl.UNIFORM_BUFFER,b.ubo.size);
      buffers.push({buffer:buf,bytes:b.ubo.size});
      const block=gl.getUniformBlockIndex(program,b.ubo.block);
      check(block!==gl.INVALID_INDEX,'uniform block');
      gl.uniformBlockBinding(program,block,b.ubo.binding);
      const blockSize=gl.getActiveUniformBlockParameter(program,block,gl.UNIFORM_BLOCK_DATA_SIZE);
      const usedBytes=Math.max(...b.ubo.fields.map(u=>u.offset+u.fields.length*4));
      check(blockSize>=usedBytes && Math.ceil(blockSize/16)*16===b.ubo.size,
        'std140 '+key+' active '+blockSize+' reflected allocation '+b.ubo.size);
      const values={dt:0.125,gain:1.25,scale:1,opacity:0.75};
      for(const u of b.ubo.fields) {
        const index=gl.getUniformIndices(program,[u.symbol])[0];
        check(index!==gl.INVALID_INDEX && gl.getActiveUniforms(program,[index],gl.UNIFORM_OFFSET)[0]===u.offset,'std140 offset');
        new Float32Array(memory.buffer,ref.base+1024+u.offset,1)[0]=values[u.name];
      }
    }
    const out=[];
    let indices;
    if (isTF) {
      const obj=gl.createTransformFeedback();
      resources.feedbacks.push(obj);
      gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK,obj);
      for(const varying of b.tf.varyings) {
        if (out[varying.buffer]) continue;
        const buffer=createBuffer(gl.TRANSFORM_FEEDBACK_BUFFER,rows*varying.stride);
        gl.bindBufferBase(gl.TRANSFORM_FEEDBACK_BUFFER,varying.buffer,buffer);
        out.push(buffer);
      }
      gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK,null);
      gl.bindBuffer(gl.TRANSFORM_FEEDBACK_BUFFER,null);
    } else {
      gl.useProgram(program);
      for (const s of b.samplers) gl.uniform1i(gl.getUniformLocation(program,s.symbol),s.unit);
      gl.viewport(0,0,ref.width,ref.height);
      gl.clearColor(0,0,0,0);
      gl.clear(gl.COLOR_BUFFER_BIT);
      indices=gl.createBuffer();
      gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,indices);
      gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,new Uint16Array([0,1,2,0,1,2]),gl.STATIC_DRAW);
    }
    gl.useProgram(null);
    gl.bindVertexArray(foreignVao);
    gl.bindBuffer(gl.ARRAY_BUFFER,foreignArray);
    gl.bindBufferRange(gl.UNIFORM_BUFFER,0,foreignUbo,0,64);
    gl.bindTransformFeedback(gl.TRANSFORM_FEEDBACK,foreignTf);
    gl.enable(gl.RASTERIZER_DISCARD);
    clean('prepare '+key);
    const exec=new VuroWebGL2Executor(gl,memory,resources,{multiDraw:useMulti});
    check(exec.executeThree(ref.base,ref.streams[stream].length*4),'unexpected backpressure');
    check(gl.getParameter(gl.CURRENT_PROGRAM)===null &&
      gl.getParameter(gl.ARRAY_BUFFER_BINDING)===foreignArray &&
      gl.getParameter(gl.UNIFORM_BUFFER_BINDING)===foreignUbo &&
      gl.getIndexedParameter(gl.UNIFORM_BUFFER_BINDING,0)===foreignUbo &&
      gl.getIndexedParameter(gl.UNIFORM_BUFFER_SIZE,0)===64 &&
      gl.getParameter(gl.TRANSFORM_FEEDBACK_BINDING)===foreignTf &&
      gl.getParameter(gl.VERTEX_ARRAY_BINDING)===foreignVao && gl.isEnabled(gl.RASTERIZER_DISCARD),'state leak');
    result.stateRestores++;
    gl.disable(gl.RASTERIZER_DISCARD);
    clean('execute '+key);
    if (stream==='multi') {
      check(exec.stats.subdraws===2 && exec.stats.drawCalls===(multi && useMulti ? 1 : 2),'multi path');
    }
    exec.dispose();
    let mismatches=0;
    const baseline=!mutV&&!mutF;
    if (isTF) {
      const captured=[];
      for(const [i,buffer] of out.entries()) {
        gl.bindBuffer(gl.TRANSFORM_FEEDBACK_BUFFER,buffer);
        const data=new Uint8Array(gl.getBufferParameter(gl.TRANSFORM_FEEDBACK_BUFFER,gl.BUFFER_SIZE));
        gl.getBufferSubData(gl.TRANSFORM_FEEDBACK_BUFFER,0,data);
        captured[i]=new DataView(data.buffer);
      }
      gl.bindBuffer(gl.TRANSFORM_FEEDBACK_BUFFER,null);
      for (const pack of b.tf.varyings) for (const [c,name] of pack.fields.entries()) {
        const col=desc(key).outputs.findIndex(x=>x.name===name);
        check(col>=0,'unknown TF output');
        const read={vec4:'getFloat32',ivec4:'getInt32',uvec4:'getUint32'}[pack.type];
        for (let i=0;i<rows;i++) {
          const actual=captured[pack.buffer][read](i*pack.stride+pack.offset+c*4,true);
          const want=ref[key][i][1][col];
          const isFloat=pack.type==='vec4';
          const bound=isFloat && key==='advance' ? (col===4 ? 0.00003 : 0.000002) : 0;
          const expected=isFloat?Math.fround(want):want;
          const err=Math.max(Math.abs(actual-expected),Math.abs(actual-reference[key][col][i]));
          if (!(err<=bound)) {
            if (baseline) throw new Error('TF '+name+' row '+i+': '+actual+' vs '+expected+', error '+err);
            mismatches++;
          }
          if (baseline) {
            result.maxTfError=Math.max(result.maxTfError,err);
            result.tfChecks++;
          }
        }
      }
      if (baseline) {
        if (b.tf.mode==='SEPARATE_ATTRIBS') result.tfSeparateRows+=rows;
        else result.tfInterleavedRows+=rows;
      }
    } else {
      const pixels=new Uint8Array(ref.pixels.length);
      gl.readPixels(0,0,ref.width,ref.height,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
      for(let i=0;i<pixels.length;i++) {
        const error=Math.abs(pixels[i]-ref.pixels[i]);
        if (error>1) {
          if (baseline) throw new Error('render '+stream+' byte '+i+': '+pixels[i]+' vs '+ref.pixels[i]);
          mismatches++;
        }
        if(baseline) result.maxPixelError=Math.max(result.maxPixelError,error);
      }
      if(baseline){result.renderPasses++;result.pixels+=pixels.length/4;}
    }
    clean('readback '+key);
    gl.deleteVertexArray(vao);
    gl.deleteProgram(program);
    if (indices) gl.deleteBuffer(indices);
    for (const o of resources.feedbacks) gl.deleteTransformFeedback(o);
    for (const r of buffers) gl.deleteBuffer(r.buffer);
    for (const o of out) gl.deleteBuffer(o);
    clean('cleanup '+key);
    return mismatches;
  }
  submit('advance','advance');
  submit('expand','expand');
  submit('screen.paint','draw');
  submit('screen.paint','multi');
  submit('screen.paint','multi',null,null,false);
  for (const m of [
    ['n1 * n7','n1 + n7'], ['n0 + n10','n0 - n10'], ['n1 - n12','n1 + n12'],
    ['sqrt(n16)','abs(n16)'],['n17 / n8','n17 * n8'], ['sin(n0)','cos(n0)'],
    ['cos(n1)','sin(n1)'], ['floor(n0)','ceil(n0)'],['max(n27, n28)','min(n27, n28)'],
    ['atan(n1, n0)','atan(n0, n1)'],['n5 ^ n9','n5 | n9'],['n0 > n1','n0 < n1'],
  ]) {
    check(submit('advance','advance',m)>0,'surviving TF mutant '+m);
    result.tfKills++;
  }
  for(const m of [['0.75;','0.25;'],['0.125;','0.0;'],['float(n2)','float(n2 + 1u)'],['n13, n3','n13, n3 * 0.5']]) {
    check(submit('screen.paint','draw',null,m)>0,'surviving render mutant '+m);
    result.renderKills++;
  }
  for (const m of [['v75 = n11','v75 = n15'],['v76 = n15','v76 = n11']]) {
    check(submit('screen.paint','draw',m)>0,'surviving vertex mutant '+m);
    result.renderKills++;
  }
  gl.deleteBuffer(foreignArray);
  gl.deleteBuffer(foreignUbo);
  gl.deleteTexture(texture);
  gl.deleteVertexArray(foreignVao);
  gl.deleteTransformFeedback(foreignTf);
  clean('oracle');
  return result;
},{files,manifest,ref});
assert.equal(receipt.tfChecks,257*7+73*17);
assert.equal(receipt.wasmChecks,receipt.tfChecks*2);
assert.equal(receipt.tfSeparateRows,257);
assert.equal(receipt.tfInterleavedRows,73);
assert.equal(receipt.pixels,ref.width*ref.height*3);
assert.equal(receipt.programs,5);
const kills=receipt.wasmKills+receipt.tfKills+receipt.renderKills;
assert.ok(kills>=20 && receipt.wasmKills===ref.mutations.length && receipt.tfKills===12 && receipt.renderKills===6);
console.log('LIVE WebGL2 differential PASS '+JSON.stringify(receipt));
console.log('Backend semantic mutations killed '+kills+'/'+(ref.mutations.length+18)+' (all compiled and executed)');
