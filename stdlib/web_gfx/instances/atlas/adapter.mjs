// SPDX-License-Identifier: Apache-2.0
import {createHash} from 'node:crypto';
import {readFileSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';

export const digest = bytes => createHash('sha256').update(bytes).digest('hex');
export const version = 'vuro.alpha_cutout.v1';
export function adapt(source) {
  const tail = '    color = vec4(n3, n4, n5, n6);\n}\n';
  if (!source.endsWith(tail) || source.includes('discard')) throw Error('unexpected GLSL shape');
  return source.slice(0,-2) + '    if (color.a < 0.5) discard;\n}\n';
}

// All three passes share exactly the same fragment source.
export function adaptFiles(dir) {
  const pins = JSON.parse(readFileSync(new URL('pins.json',import.meta.url)));
  const files = ['project.shade.vert.glsl','project.shade.frag.glsl','project.shade.bindings.json'];
  if (pins.version !== version) throw Error('adapter version');
  for (const file of files) {
    if (digest(readFileSync(join(dir,file))) !== pins[file]) throw Error('stale pin '+file);
  }
  const fragment = adapt(readFileSync(join(dir,files[1]),'utf8'));
  if (digest(fragment) !== pins['cutout.frag.glsl']) throw Error('adapted GLSL drift');
  writeFileSync(join(dir,'cutout.frag.glsl'),fragment,{flag:'wx'});
}
