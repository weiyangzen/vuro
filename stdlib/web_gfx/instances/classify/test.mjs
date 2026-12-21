// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {columns, uniforms, parameters, Table, History} from './classify.mjs';
import {evaluateRow} from './reference.mjs';
import {fixture, randomRows, table, vectors} from './fixtures.mjs';

const dir = process.argv[2], p = parameters(vectors.uniforms);
const manifest = JSON.parse(readFileSync(join(dir,'manifest.json')));
assert.equal(manifest.wasm.length, 2);
assert.deepEqual(manifest.entries[0].buffers[0].columns, columns.map((name,i) =>
  ({name:'a.'+name, type:i<7?'f32':'u32'})));
for (const {abi} of manifest.wasm) {
  assert.deepEqual(abi.params.slice(1), uniforms.map((name,i) =>
    ({name,kind:'uniform',type:i<35?'f32':'u32'})));
}
function parity(a, p, expected) {
  const inputs = columns.slice(0,12).map(name => a[name].slice(0,a.n));
  const tail = columns.slice(12).map(name => a[name][a.n]);
  a.run(p);
  for (let i = 0; i < a.n; ++i) {
    const k = evaluateRow(a,p,i);
    if (expected) assert.equal(k,expected[i]);
    assert.equal(a.row[i], i);
    assert.equal(a.m0[i], +(k === 0));
    assert.equal(a.m1[i], +(k === 1));
    assert.equal(a.m2[i], +(k === 2));
    assert.equal(a.m3[i], +(k === 3));
  }
  inputs.forEach((v,j) => assert.deepEqual(a[columns[j]].subarray(0,a.n),v));
  assert.deepEqual(columns.slice(12).map(name => a[name][a.n]), tail);
}
for (const [j,v] of [[1,0.4],[7,Infinity],[24,NaN],[28,0],[29,-1],[30,0],
  [31,21],[32,45],[33,2],[34,5],[34,-1],[35,2],[36,-1],[36,2**32],[36,0.1]]) {
  assert.throws(() => parameters(p.with(j,v)), RangeError);
}
assert.equal(parameters(p.with(36,0xffffffff))[36],0xffffffff);

const scalar = await table(dir,100004,false), simd = await table(dir,100004,true);
assert.notEqual(scalar.buffer,simd.buffer);
for (const a of [scalar,simd]) {
  const w = a.wasm;
  assert.equal(a.base%16,0);
  for (let i = 0; i < 17; i++) {
    assert.equal(a.header[2+i]%16,0);
    if (i) assert.ok(a.header[i+2] >= a.header[i+1]+a.capacity*4);
  }
  fixture(a);
  a.validate();
  parity(a,p,vectors.rows.map(v => v.at(-1)));
  const first = new History(), second = new History();
  first.load(a,3);
  first.commit(a);
  second.load(a,3);
  assert.ok(a.prev.every(v => v === 255));
  a.id.reverse();
  a.id.copyWithin(0,a.capacity-a.n);
  first.load(a,3);
  assert.deepEqual(Array.from(a.prev.slice(0,a.n)),vectors.rows.map(v => v.at(-1)<0?255:v.at(-1)).reverse());
  first.load(a,3,true);
  assert.equal(a.prev[0],255);
  first.commit(a);
  first.load(a,4);
  assert.equal(a.prev[0],255);
  fixture(a);
  for (const [name,bad] of [['r',0],['x',NaN],['hy',-1],['hz',Infinity],['protected',2],['prev',4],['id',a.id[1]]]) {
    const old = a[name][0];
    a[name][0] = bad;
    assert.throws(() => a.classify(p), RangeError);
    a[name][0] = old;
  }
  for (const [j,bad] of [[0,a.capacity+1],[1,1],[2,a.header[3]],[4,a.header[4]+4]]) {
    const old = a.header[j];
    a.header[j] = bad;
    assert.throws(() => a.run(p), RangeError);
    a.header[j] = old;
  }
  // Exact ties and adjacent f32 values for all histories at each boundary.
  const q = p.with(30,1).with(35,1);
  a.n = 0;
  const expected = [];
  for (const prev of [0,1,2,3,255]) for (let k = 0; k < 3; ++k) {
    const t = q[31+k] + (prev === 255 ? 0 : prev <= k ? -2 : 2);
    const bits = new Float32Array([t]), u = new Uint32Array(bits.buffer);
    const middle = u[0];
    for (const delta of [-1,0,1]) {
      const i = a.n;
      a.n++;
      u[0] = middle + delta;
      a.x[i] = a.y[i] = a.rank[i] = 0;
      a.z[i] = 50;
      a.prev[i] = prev;
      a.r[i] = bits[0];
      expected.push(k + (delta < 0));
    }
  }
  parity(a,q,expected);
  for (const [name,sign,edge] of [['x',-1,-11],['x',1,11],['y',-1,-11],['y',1,11],['z',-1,0],['z',1,101]]) {
    a.n = 2;
    for (let i = 0; i < 2; ++i) {
      a.x[i] = a.y[i] = 0;
      a.z[i] = 10;
      a.r[i] = 1;
      a.prev[i] = 255;
      a[name][i] = edge + sign*i*0.0001;
    }
    parity(a,p,[edge === 0 ? 0 : edge === 101 ? 3 : 2,-1]);
  }
  randomRows(a,100003);
  a.validate();
  const tilted = p.slice();
  tilted.set([0.6,0.8,0,4],0);
  tilted.set([0.36,0.48,0.8,1],24);
  for (const n of [0,1,2,3,4,5,7,8,15,16,17,31,32,33,99999,100000,100001,100002,100003]) {
    a.n = n;
    parity(a,p);
    parity(a,parameters(tilted));
    parity(a,q);
  }
  const before = w.vuro_heap_top(), detached = a.x;
  const other = new Table(w,2000);
  assert.throws(() => a.dispose(),WebAssembly.RuntimeError);
  a.run(p);
  assert.equal(detached.byteLength,0);
  other.dispose();
  assert.equal(before,w.vuro_heap_top());
  const buffer = a.buffer, row = a.row;
  for (let j = 0; j < 100; ++j) a.run(p);
  assert.equal(buffer,w.memory.buffer);
  assert.equal(a.row,row);
  assert.equal(before,w.vuro_heap_top());
  a.dispose();
  assert.throws(() => a.run(p));
  assert.equal(w.vuro_heap_top(),a.base);
}
console.log('scalar + SIMD128 f32 parity through 100003, ABI, history, growth and LIFO PASS');
