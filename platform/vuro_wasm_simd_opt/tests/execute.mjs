// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import { readSync } from 'node:fs';

function read(bytes) {
  const b = Buffer.allocUnsafe(bytes);
  for (let n = 0; n < bytes;) {
    const count = readSync(0, b, n, bytes - n);
    if (!count) throw new Error('truncated test stream');
    n += count;
  }
  return b;
}
function blob() { return read(read(4).readUInt32LE()); }
function instance() {
  const m = new WebAssembly.Module(blob());
  assert.equal(WebAssembly.Module.imports(m).length, 0);
  return new WebAssembly.Instance(m).exports;
}
function pair() { return [instance(),instance()]; }
function trap(f) { assert.throws(f, WebAssembly.RuntimeError); }
function arena(w) {
  const top = w.vuro_heap_top, mark = w.vuro_heap_mark, rewind = w.vuro_heap_rewind;
  const base = top();
  trap(() => rewind(0));
  const a = mark(), b = mark();
  trap(() => rewind(a));
  trap(() => rewind(b+1));
  rewind(b);
  trap(() => rewind(b));
  const ptr = w.vuro_alloc(97);
  assert.equal(ptr, base);
  const nested = mark();
  assert.equal(w.vuro_alloc(1), base+112);
  rewind(nested);
  assert.equal(top(), base+112);
  trap(() => w.vuro_alloc(-1));
  trap(() => w.vuro_alloc(0x7fffffff));
  trap(() => w.vuro_memory_fill(0,0,16));
  w.vuro_memory_fill(ptr, 0x5a, 97);
  const mem = new Uint8Array(w.memory.buffer);
  mem[ptr] = 42;
  w.vuro_memory_copy(ptr+1,ptr,96);
  assert.deepEqual([...mem.slice(ptr,ptr+4)],[42,42,90,90]);
  rewind(a);
  const old = w.memory.buffer;
  const big = mark();
  assert.equal(w.vuro_alloc_zero(200000), base);
  assert.notEqual(w.memory.buffer,old);
  assert.equal(new Uint8Array(w.memory.buffer)[ptr],0);
  rewind(big);
  const marks = Array.from({length:2048},()=>mark());
  trap(mark);
  while (marks.length) rewind(marks.pop());
  const bytes = w.memory.buffer.byteLength;
  for (let i=0; i<100000; i++) {
    const id = mark();
    assert.equal(w.vuro_alloc((i%1024)+1),base);
    assert.equal(w.vuro_alloc_zero(25)%16,0);
    rewind(id);
    assert.equal(top(),base);
  }
  assert.equal(w.memory.buffer.byteLength,bytes);
}
function compact(w) {
  const a = new Uint32Array(w.memory.buffer);
  const p = w.vuro_alloc(3*512)>>>2;
  for (let n=0;n<=99;n++) {
    for (let mask=0;mask<16;mask++) {
      const want=[];
      for(let i=0;i<n;i++){
        const keep = mask & 1<<(i%4);
        a[p+i]=keep ? i%2 ? -1 : 0x01000000 : 0;
        a[p+i+128]=i*i+7;
        if(keep) want.push(i*i+7);
      }
      for (const dest of [p+256,p+128]) {
        const len = w.vuro_compact(4*p,4*(p+128),4*dest,n);
        assert.equal(len,want.length);
        assert.deepEqual([...a.slice(dest,dest+len)],want);
      }
    }
  }
  trap(()=>w.vuro_compact(p*4,p*4+512,p*4+516,4));
  trap(()=>w.vuro_compact(p*4,p*4+512,p*4+1024,-1));
}
for(const w of pair()) {
  arena(w);
  compact(w);
  const d = w.vuro_alloc(20), x = w.vuro_alloc(128), y = w.vuro_alloc(128), tag = w.vuro_alloc(128);
  const a = new Uint32Array(w.memory.buffer), b = new Float32Array(w.memory.buffer);
  for (let n=0;n<32;n++){
    a.set([n,32,x,y,tag],d/4);
    for(let i=0;i<n;i++) {
      b[x/4+i]=i-16; b[y/4+i]=2; a[tag/4+i]=73;
    }
    w.run(d,0.5);
    for(let i=0;i<n;i++) {
      assert.equal(b[x/4+i],i-15.5);
      assert.equal(b[y/4+i],i<16?-2:2);
      assert.equal(a[tag/4+i],(73^i)<<(i&7));
    }
  }
  for (const invalid of [-4,0,3,y+4,w.memory.buffer.byteLength-4]) {
    a[d/4+2]=invalid;
    trap(()=>w.run(d,0.5));
  }
}
console.log('arena SIMD + scalar: 100000 frames each, 0 bytes leaked, aligned LIFO and overflow traps; compaction: 16 masks x 100 lengths, in-place + separate');
for(const w of pair()) {
  const p=w.vuro_alloc(256), a=new Float32Array(w.memory.buffer), b=new Int32Array(w.memory.buffer);
  for(let i=0;i<13;i++){a[p/4+i]=i*0.5;b[p/4+16+i]=-i;}
  w.run(13,p,p+64,p+128,p+192);
  for(let i=0;i<13;i++){assert.equal(a[p/4+32+i],i===0?0:-i*0.5);assert.equal(b[p/4+48+i],i);}
}
for(const w of pair()){
  const p=w.vuro_alloc(128), a=new Uint32Array(w.memory.buffer);
  a.set([p+32,7,p+64,6],p/4);
  trap(()=>w.run(p,p+8));
  assert.equal(a[p/4+16],0);
  a[p/4+3]=7;
  w.run(p,p+8);
  assert.equal(a[p/4+16],0x3f800000);
}
const math=pair(), vectors=blob(), samples=vectors.length/24;
let maxUlp=0;
for(const w of math) {
  const stride=(samples+3)&~3, p=w.vuro_alloc(stride*24);
  const a=new Uint32Array(w.memory.buffer);
  for(let i=0;i<samples;i++) for(let j=0;j<2;j++) a[p/4+stride*j+i]=vectors.readUInt32LE(i*24+j*4);
  w.run(samples,...Array.from({length:6},(_,j)=>p+4*stride*j));
  for(let i=0;i<samples;i++) for(let j=2;j<6;j++){
    const want=vectors.readUInt32LE(i*24+4*j), got=a[p/4+stride*j+i];
    const nan = x => (x & 0x7fffffff)>0x7f800000;
    if(nan(want)&&nan(got)) continue;
    const diff=Math.abs(want-got);
    if(nan(want)||nan(got)||diff>2)
      throw new Error(`math row=${i} channel=${j} x=${vectors.readFloatLE(i*24)} y=${vectors.readFloatLE(i*24+4)} expected bits=${want} actual=${got}`);
    maxUlp=Math.max(maxUlp,diff);
  }
}
console.log(`sin/cos/atan2/exp: ${samples} f32 tuples, both engines, max ULP ${maxUlp}`);
let rows=0;
for (let test=0;test<10000;test++) {
  const engines=pair(), input=blob(), n=(input.length-4)/12;
  for(const w of engines) {
    const p=w.vuro_alloc(256), a=new Uint32Array(w.memory.buffer);
    a.set([p+32,n,p+144,n],p/4);
    for(let i=0;i<n;i++){
      a[(p+32)/4+i]=input.readUInt32LE(4+i*12);
      a[(p+144)/4+i]=input.readUInt32LE(8+i*12);
    }
    w.run(p,p+8,input.readFloatLE(0));
    for(let i=0;i<n;i++){
      const got=a[(p+144)/4+i], want=input.readUInt32LE(12+i*12);
      if(got!==want) throw new Error(`program ${test}, lane ${i}: ${got} vs RefEval ${want}`);
    }
  }
  rows+=n;
}
console.log(`10000 distinct programs x scalar + SIMD128 vs RefEval, ${rows} rows each, 0 bit mismatches`);
