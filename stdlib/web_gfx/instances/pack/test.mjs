// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import {table, fixture, randomRows, vectors} from '../classify/fixtures.mjs';
import {Table,parameters} from '../classify/classify.mjs';
import {evaluateRow} from '../classify/reference.mjs';
import {Packer} from './pack.mjs';
import {normalMatrix,forEachWinding} from './affine.mjs';

const p = parameters(vectors.uniforms);
function matrices(n) {
  const m = new Float32Array(n*16);
  for (let i = 0; i < n; ++i) {
    m.set([0,2,0,0, i%2 ? 3 : -3,0,0,0, 0.5,0.25,4,0, i,2*i,-i,1],16*i);
  }
  return m;
}

function oracle(pack,m) {
  const a = pack.table, n = a.n, bins = pack.bins;
  const lists = Array.from({length:bins*4},() => []);
  for (let i = 0; i < n; ++i) {
    const tier = evaluateRow(a,p,i);
    if (tier >= 0) lists[tier*bins+a.key[i]].push(i);
  }
  const immutable = new Uint8Array(a.buffer,a.base,80+17*a.stride);
  const original = immutable.slice();
  assert.ok(pack.pack(m).ok);
  assert.deepEqual(immutable,original);
  let r = 0, k = 0;
  lists.forEach((list,b) => {
    if (!list.length) return;
    const expected = [b%bins,Math.floor(b/bins),k,list.length];
    assert.deepEqual(Array.from(pack.ranges.slice(r*4,r*4+4)),expected);
    let start = k;
    forEachWinding(pack,r,(offset,count,sign) => {
      assert.equal(start,offset);
      for (let i = 0; i < count; ++i) {
        assert.equal(sign,list[start++-k]%2 ? -1 : 1);
      }
    });
    assert.equal(start,k+list.length);
    ++r;
    for (const row of list) {
      assert.equal(pack.ids[k],a.id[row]);
      for (let j = 0; j < 3; ++j) {
        const v = pack.rows[j], s = row*16+j;
        for (let c = 0; c < 4; ++c) assert.equal(v[4*k+c],m[s+4*c]);
        assert.equal(v[4*k]*5+v[4*k+1]*3-v[4*k+2]*2+v[4*k+3],
          m[s]*5+m[s+4]*3-m[s+8]*2+m[s+12]);
      }
      ++k;
    }
  });
  assert.deepEqual([k,r],[pack.count,pack.rangeCount]);
}

const m = matrices(100003);
for (const simd of [true,false]) {
  const a = await table(process.argv[2],100003,simd), w = a.wasm;
  const pack = new Packer(a,23);
  fixture(a);
  a.classify(p);
  oracle(pack,m);
  const n = pack.count, b = pack.rangeCount;
  for (const [cap,rc,src] of [[n-1,b,m],[n,b-1,m],[n,b,m.subarray(0,16)]]) {
    const small = new Packer(a,23,cap,rc);
    const payload = new Uint8Array(w.memory.buffer,small.ids.byteOffset,w.vuro_heap_top()-small.ids.byteOffset);
    payload.fill(0xab);
    const before = payload.slice();
    assert.equal(small.pack(src).ok,false);
    assert.deepEqual([small.requiredRows,small.requiredRanges,small.requiredSourceRows],[n,b,a.n]);
    assert.deepEqual(payload,before);
    small.dispose();
  }
  const exact = new Packer(a,23,n,b);
  oracle(exact,m);
  const prior = exact.ids.slice();
  for (const [col,v] of [['key',23],['row',2],['m1',1],['m0',2]]) {
    const old = a[col][0];
    a[col][0] = v;
    assert.throws(() => exact.pack(m),RangeError);
    a[col][0] = old;
  }
  m[1] = 0;
  assert.throws(() => exact.pack(m),RangeError);
  assert.deepEqual(exact.ids,prior);
  m[1] = 2;
  m[4*16] = NaN;
  oracle(exact,m); // rejected source row is never read
  m[4*16] = 0;
  exact.dispose();
  const more = new Table(w,2000);
  more.dispose();
  for (const n of [0,1,2,3,4,5,15,16,17,257,100003]) {
    randomRows(a,n);
    a.run(p);
    oracle(pack,m);
  }
  a.rank.fill(9);
  a.protected.fill(0);
  a.run(p);
  oracle(pack,m);
  assert.equal(pack.count,0);
  a.protected.fill(1);
  a.x.fill(0);
  a.y.fill(0);
  a.z.fill(10);
  a.key.fill(0);
  a.run(p);
  oracle(pack,m);
  assert.equal(pack.count,a.n);
  assert.equal(pack.rangeCount,4);
  const buffer = a.buffer, rows = pack.rows, top = w.vuro_heap_top();
  for (let i = 0; i < 20; ++i) assert.equal(pack.pack(m),pack);
  assert.equal(buffer,w.memory.buffer);
  assert.equal(pack.rows,rows);
  assert.equal(top,w.vuro_heap_top());
  for (let j = 1; j < 3; ++j) assert.equal(rows[j].byteOffset-rows[j-1].byteOffset,16*a.n);
  pack.dispose();
  a.dispose();
}
const normal = new Float64Array(9);
for (const j of [0,16]) {
  assert.equal(normalMatrix(m,j,normal),j ? -1 : 1);
  for (let i = 0; i < 3; ++i) for (let k = 0; k < 3; ++k) {
    let dot = 0;
    for (let t = 0; t < 3; ++t) dot += normal[3*t+i]*m[j+4*k+t];
    assert.ok(Math.abs(dot-+(i===k)) < 1e-12);
  }
}
normalMatrix([2,0,0,0,0,2,0,0,0,0,2,0,1,2,3,1],0,normal);
assert.deepEqual(Array.from(normal),[0.5,0,0,0,0.5,0,0,0,0.5]);
console.log('stable tier/key order, survivor-only affine gather, normals, winding and atomic overflow PASS');
