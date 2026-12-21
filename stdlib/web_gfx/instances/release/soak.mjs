// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const root = pathToFileURL(resolve(process.argv[2])+'/');
const {Table,instantiate,parameters} = await import(new URL('classify/classify.mjs',root));
const {Packer} = await import(new URL('pack/pack.mjs',root));
const simd128 = readFileSync(new URL('classify/classify.wasm32-simd128.wasm',root));
const {wasm} = await instantiate({simd128});
const capacity = 100000, frames = 100000;
const initial = wasm.vuro_heap_top();
const table = new Table(wasm,capacity), pack = new Packer(table,8);
const matrix = new Float32Array(capacity*16);
const p = parameters([1,0,0,1,-1,0,0,1,0,1,0,1,0,-1,0,1,0,0,1,-1,0,0,-1,20,
  0,0,1,0,1,1,256,24,12,6,1,0,0xffffffff]);
table.n = capacity;
for (let i = 0; i < capacity; ++i) {
  table.id[i] = i;
  table.z[i] = 8;
  table.x[i] = i%16 === 0 ? 0 : 4;
  table.key[i] = (i>>>4)%8;
  table.r[i] = 1/(1+((i>>>7)%8));
  const s = i*16;
  matrix[s] = matrix[s+5] = matrix[s+10] = matrix[s+15] = 1;
  matrix[s+12] = table.x[i];
}
table.validate();
const top = wasm.vuro_heap_top(), buffer = wasm.memory.buffer, rows = pack.rows, mask = table.m0;
const peakBytes = buffer.byteLength + matrix.byteLength + pack.hist.byteLength + pack.ends.byteLength +
  p.byteLength + table.params.byteLength;
for (let i = 0; i < frames; ++i) {
  // Interleave sparse and full payloads without changing table length.
  const full = i%100 === 0;
  p[7] = full ? 8 : 1;
  table.run(p);
  pack.pack(matrix);
  if (!pack.ok || pack.count !== (full ? capacity : capacity/16) ||
      wasm.vuro_heap_top() !== top || wasm.memory.buffer !== buffer ||
      pack.rows !== rows || table.m0 !== mask) throw Error('frame '+i);
}
pack.dispose();
table.dispose();
assert.equal(wasm.vuro_heap_top(),initial);
console.log('Node capacity soak PASS',{frames,capacity,peakBytes,wasmBytes:buffer.byteLength,
  heapTop:top,leakedBytes:wasm.vuro_heap_top()-initial});
