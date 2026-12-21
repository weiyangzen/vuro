// SPDX-License-Identifier: Apache-2.0
// Independent orthographic survey of labeled measurement sites. This file
// runs with only a bundle directory and Node's standard library.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
const root = pathToFileURL(resolve(process.argv[2])+'/');
const {instantiate,Table,History} = await import(new URL('classify/classify.mjs',root));
const {Packer} = await import(new URL('pack/pack.mjs',root));
const {directionTile} = await import(new URL('atlas/bake.mjs',root));
const bytes = name => readFileSync(new URL('classify/classify.wasm32-'+name+'.wasm',root));
const modules = {scalar:bytes('scalar'),simd128:bytes('simd128')};
assert.equal((await instantiate({scalar:modules.scalar})).variant,'scalar');
assert.equal((await instantiate({scalar:modules.scalar,simd128:new Uint8Array()})).variant,'scalar');
for (const allowed of [false,true]) {
  const {variant,wasm} = await instantiate(modules,allowed);
  assert.equal(variant,allowed ? 'simd128' : 'scalar');
  const sites = new Table(wasm,12), stream = new Packer(sites,3);
  const history = new History();
  const survey = [1,0,0,2,-1,0,0,2,0,0,1,2,0,0,-1,2,0,-1,0,10,0,1,0,10,
                  0,-1,0,11,1,0.5,512,64,32,16,1,1,0xffffffff];
  const positions = new Float32Array(16*12);
  sites.n = 12;
  for (let i = 0; i < sites.n; ++i) {
    sites.x[i] = (i%4)-1;
    sites.y[i] = 2;
    sites.z[i] = Math.floor(i/4);
    sites.r[i] = 2**(-2-i%4);
    sites.id[i] = 1000-i;
    sites.key[i] = i%3;
    sites.rank[i] = 0xffffffff;
    positions.set([1,0,0,0,0,1,0,0,0,0,1,0,sites.x[i],sites.y[i],sites.z[i],1],16*i);
  }
  history.load(sites,1);
  sites.classify(survey);
  history.commit(sites);
  assert.ok(stream.pack(positions).ok);
  assert.equal(stream.rangeCount,12);
  assert.equal(stream.count,12);
  for (let k = 0; k < 12; ++k) {
    const i = 1000-stream.ids[k];
    assert.equal(i%4,Math.floor(k/3));
    assert.equal(i%3,k%3);
    assert.equal(stream.rows[2][4*k+3],sites.z[i]);
  }
  assert.deepEqual(directionTile(8,0,1,0),[4,7]);
  stream.dispose();
  sites.dispose();
}
console.log('standalone orthographic consumer + forced scalar fallback PASS');
