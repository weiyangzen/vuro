// SPDX-License-Identifier: Apache-2.0
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {instantiate, Table} from './classify.mjs';

export const vectors = JSON.parse(readFileSync(new URL('vectors.json', import.meta.url)));
export async function table(dir, capacity, simd) {
  const read = name => readFileSync(join(dir, 'classify.wasm32-' + name + '.wasm'));
  const instance = await instantiate({simd128:read('simd128'), scalar:read('scalar')}, simd);
  if (instance.variant !== (simd ? 'simd128' : 'scalar')) throw Error('wrong variant');
  return new Table(instance.wasm, capacity);
}

export function fixture(a) {
  a.n = vectors.rows.length;
  vectors.rows.forEach((row, i) => {
    for (let j = 0; j < row.length-1; ++j) a[vectors.fields[j]][i] = row[j];
  });
}

export function randomRows(a, n, bins = 23) {
  let seed = 5831;
  const rand = () => (seed = (Math.imul(seed,1664525)+1013904223) >>> 0)/2**32;
  a.n = n;
  for (let i = 0; i < n; ++i) {
    a.x[i] = rand()*28-14;
    a.y[i] = rand()*26-13;
    a.z[i] = rand()*109-3;
    a.r[i] = 0.001 + rand()*9;
    a.id[i] = (Math.imul(i,13331) - 4000) >>> 0;
    a.rank[i] = rand()*11;
    a.key[i] = rand()*bins;
    a.prev[i] = i%5 === 4 ? 255 : i%5;
    a.protected[i] = +(rand() < 0.2);
  }
}
