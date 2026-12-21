// SPDX-License-Identifier: Apache-2.0
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

export const ADAPTER_VERSION = 'vuro.web_lighting.adapter.v1';

export const digest = (data) => createHash('sha256').update(data).digest('hex');

/**
 * Translate a standalone Vuro-compiled GLSL ES 3.00 fragment stage into a
 * reusable GLSL ES 3.00 function, preserving the exact compiler-emitted SSA body.
 */
export function adaptCompiledStage(glslSource, bindingsJson, fnName) {
  const bindings = typeof bindingsJson === 'string' ? JSON.parse(bindingsJson) : bindingsJson;
  const rawFields = bindings.ubo?.fields ?? bindings.uniforms ?? [];
  const uniforms = rawFields.slice().sort((a, b) => a.offset - b.offset);
  if (uniforms.length === 0) {
    throw new Error(`No uniform fields found in bindings for compiled stage ${fnName}`);
  }
  const m = glslSource.match(/void\s+main\s*\(\s*\)\s*\{([\s\S]*?)\n\}/);
  if (!m) throw new Error(`Missing main() body in compiled stage ${fnName}`);

  let body = m[1].trim();
  const params = [];
  for (const u of uniforms) {
    const sym = u.symbol ?? u.glsl;
    if (!sym) throw new Error(`Missing GLSL symbol for field ${u.name} in ${fnName}`);
    const pName = `vp_${u.name.replace(/[^a-zA-Z0-9_]/g, '_')}`;
    params.push(`${u.type} ${pName}`);
    // Replace exact GLSL uniform identifier (e.g. u0 -> vp_d2)
    body = body.replace(new RegExp(`\\b${sym}\\b`, 'g'), pName);
  }
  if (!/\bcolor\s*=/.test(body)) {
    throw new Error(`Missing output assignment in compiled stage ${fnName}`);
  }
  body = body.replace(/\bcolor\s*=/, 'return ');

  const indented = body.split('\n').map(l => `    ${l.trim()}`).join('\n');
  return [
    `// Compiled by vuro-web 1.6.0 (${ADAPTER_VERSION})`,
    `vec4 ${fnName}(${params.join(', ')}) {`,
    indented,
    `}`,
  ].join('\n');
}

export const GLSL_MODULES = Object.freeze([
  'frame.glsl', 'grid.glsl', 'brdf.glsl', 'local.glsl', 'shadows.glsl', 'atmosphere.glsl', 'volume.glsl',
]);

/**
 * Assemble the unified GLSL ES 3.00 lighting & night atmosphere include library.
 */
export function assembleLightingGlsl(glslDir, evalGlsl, evalBindings, atmoGlsl, atmoBindings) {
  const read = (f) => readFileSync(join(glslDir, f), 'utf8').trim();
  const lightEvalFn = adaptCompiledStage(evalGlsl, evalBindings, 'vuroLightEval');
  const atmoEvalFn = adaptCompiledStage(atmoGlsl, atmoBindings, 'vuroAtmoEval');
  return [
    '// SPDX-License-Identifier: Apache-2.0',
    `// Generated unified Vuro lighting & atmosphere GLSL ES 3.00 library (${ADAPTER_VERSION})`,
    read('frame.glsl'),
    lightEvalFn,
    atmoEvalFn,
    read('grid.glsl'),
    read('brdf.glsl'),
    read('local.glsl'),
    read('shadows.glsl'),
    read('atmosphere.glsl'),
    read('volume.glsl'),
    '',
  ].join('\n\n');
}
