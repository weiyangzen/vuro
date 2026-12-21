// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {readFileSync,writeFileSync,linkSync,symlinkSync,unlinkSync,renameSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {build,verify} from './build_release.mjs';

const a = join(process.argv[2],'one'), b = join(process.argv[2],'two');
const sha = build(a);
assert.equal(build(b),sha);
const doc = verify(a,sha);
for (const path of ['manifest.json',...doc.payloads.map(p=>p.path)]) {
  assert(readFileSync(join(a,path)).equals(readFileSync(join(b,path))),path);
}
console.log('Double clean build PASS',doc.payloads.length,'payloads, manifest SHA-256',sha);
assert.throws(()=>build(a));
assert.throws(()=>verify(a,'f'.repeat(64)));
const path = join(b,'manifest.json');
const original = readFileSync(path);
function reject(bytes) {
  writeFileSync(path,bytes);
  const hash = createHash('sha256').update(bytes).digest('hex');
  assert.throws(()=>verify(b,hash));
  writeFileSync(path,original);
}
for (const mutate of [
  m => m.payloads.push(m.payloads[0]), m => m.payloads.pop(), m => m.payloads.reverse(),
  m => m.payloads[0].path = '../escape', m => m.payloads[0].bytes++,
  m => m.payloads[0].sha256 = '0'.repeat(64), m => m.featureMask = 7,
  m => m.version = '1.6.0', m => m.commandVersion = 2, m => m.inner = 'other',
  m => m.compiler = '1.7.0', m => m.layout.columns.reverse()
]) {
  const copy = structuredClone(doc);
  mutate(copy);
  reject(JSON.stringify(copy,null,2)+'\n');
}
reject(original.toString().replace('{','{\n  "featureMask": 15,'));
const name = join(b,'pack/pack.mjs'), extra = join(b,'pack/unlisted.mjs');
const source = readFileSync(name);
writeFileSync(extra,'');
assert.throws(()=>verify(b,sha));
unlinkSync(extra);
writeFileSync(name,source.toString().replace('class Packer','class Picker'));
assert.throws(()=>verify(b,sha));
renameSync(name,join(process.argv[2],'removed'));
assert.throws(()=>verify(b,sha));
for (const link of [linkSync,symlinkSync]) {
  link(join(a,'pack/pack.mjs'),name);
  assert.throws(()=>verify(b,sha));
  unlinkSync(name);
}
writeFileSync(name,source);
verify(b,sha);
console.log('inventory, aliases, canonical JSON, detached digest and version negatives PASS');
