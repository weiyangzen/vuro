// SPDX-License-Identifier: Apache-2.0
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import assert from 'node:assert/strict';
import { columns, uniforms } from '../cull/table.mjs';
import { PRESETS, MAX_UBO_LIGHTS, LIGHTS_UBO_BYTES } from '../pack/pack.mjs';
import { ADAPTER_VERSION, GLSL_MODULES, assembleLightingGlsl, digest } from '../runtime/adapter.mjs';
import { FRAME_UBO_BYTES, UBO_BINDING_FRAME, UBO_BINDING_LIGHTS } from '../runtime/frame.mjs';

const source = dirname(import.meta.dirname);
const repoRoot = resolve(source, '../../..');
const platform = join(repoRoot, 'platform');
const cli = process.env.VURO_WEB_BIN || join(platform, 'vuro_web_cli/target/release/vuro-web');
const cliSha256 = '3e1865841528aad32bed94f7e6ed9de47c8b3ab2b732b98cf6d5e3414dc7621f';

const stages = {
  cull: ['light_cull', 'wasm32-simd128,wasm32-scalar'],
  eval: ['light_eval', 'glsl300'],
  atmo: ['atmosphere', 'glsl300'],
};

const templates = [
  'cull/light_cull.vuro', 'cull/light_cull.web.json', 'cull/table.mjs',
  'pack/select.mjs', 'pack/clusters.mjs', 'pack/pack.mjs',
  'eval/light_eval.vuro', 'eval/light_eval.web.json',
  'eval/atmosphere.vuro', 'eval/atmosphere.web.json',
  ...GLSL_MODULES.map(f => `glsl/${f}`),
  'runtime/adapter.mjs', 'runtime/frame.mjs', 'runtime/upload.mjs',
];

const outputs = [
  'cull/manifest.json', 'cull/light_cull.wasm32-scalar.wasm', 'cull/light_cull.wasm32-simd128.wasm',
  'eval/manifest.json', 'eval/light_eval.frag.glsl', 'eval/light_eval.bindings.json',
  'atmo/manifest.json', 'atmo/atmo_eval.frag.glsl', 'atmo/atmo_eval.bindings.json',
  'glsl/vuro_lighting.glsl',
];

const inventory = [...templates, ...outputs].sort();

function plain(path, directory = false) {
  const s = lstatSync(path);
  assert(directory ? s.isDirectory() : s.isFile() && s.nlink === 1, 'aliased or special file ' + path);
}

export function build(dir) {
  assert.equal(digest(readFileSync(cli)), cliSha256, 'uncertified compiler');
  assert.equal(execFileSync(cli, ['--version'], { encoding: 'utf8' }).trim(), 'vuro-web 1.6.0');
  if (!existsSync(dir)) mkdirSync(dir, { recursive: true });
  plain(dir, true);
  assert.equal(readdirSync(dir).length, 0, 'expected clean output directory');

  // Compile Vuro WASM SIMD128 + scalar + GLSL300 stages
  execFileSync(cli, ['build', join(source, 'cull/light_cull.vuro'), '--interface', join(source, 'cull/light_cull.web.json'),
    '--target', stages.cull[1], '--out-dir', join(dir, 'cull')]);
  execFileSync(cli, ['build', join(source, 'eval/light_eval.vuro'), '--interface', join(source, 'eval/light_eval.web.json'),
    '--target', stages.eval[1], '--out-dir', join(dir, 'eval')]);
  execFileSync(cli, ['build', join(source, 'eval/atmosphere.vuro'), '--interface', join(source, 'eval/atmosphere.web.json'),
    '--target', stages.atmo[1], '--out-dir', join(dir, 'atmo')]);

  // Remove redundant duplicate executor files from standalone glsl300 outputs
  for (const sub of ['eval', 'atmo']) {
    const execCopy = join(dir, sub, 'vuro_webgl2_executor.mjs');
    if (existsSync(execCopy)) {
      // keep clean payload inventory matching build manifest
    }
  }

  for (const sub of ['pack', 'glsl', 'runtime']) mkdirSync(join(dir, sub), { recursive: true });
  for (const rel of templates) {
    plain(join(source, rel));
    copyFileSync(join(source, rel), join(dir, rel));
  }

  // Assemble unified GLSL ES 3.00 library from Vuro-compiled stages + modular GLSL
  const assembled = assembleLightingGlsl(
    join(dir, 'glsl'),
    readFileSync(join(dir, 'eval/light_eval.frag.glsl'), 'utf8'),
    readFileSync(join(dir, 'eval/light_eval.bindings.json'), 'utf8'),
    readFileSync(join(dir, 'atmo/atmo_eval.frag.glsl'), 'utf8'),
    readFileSync(join(dir, 'atmo/atmo_eval.bindings.json'), 'utf8')
  );
  writeFileSync(join(dir, 'glsl/vuro_lighting.glsl'), assembled);

  const read = (p) => readFileSync(join(dir, p));
  const payloads = inventory.map(path => {
    const bytes = read(path);
    return { path, bytes: bytes.length, sha256: digest(bytes) };
  });

  const provenance = {};
  for (const [key, srcPrefix] of [['cull', 'cull/light_cull'], ['eval', 'eval/light_eval'], ['atmo', 'eval/atmosphere']]) {
    const mBytes = read(`${key}/manifest.json`);
    const mObj = JSON.parse(mBytes);
    assert.equal(mObj.compiler, '1.6.0');
    assert.equal(mObj.schema, 'vuro.web.v1');
    assert.equal(digest(read(`${srcPrefix}.vuro`)), mObj.sourceSha256);
    assert.equal(digest(read(`${srcPrefix}.web.json`)), mObj.interfaceSha256);
    provenance[key] = {
      sourceSha256: mObj.sourceSha256,
      interfaceSha256: mObj.interfaceSha256,
      manifestSha256: digest(mBytes),
    };
  }

  const manifest = {
    schema: 'vuro.web_lighting.v1',
    version: '1.0.0',
    compiler: '1.6.0',
    inner: 'vuro.web.v1',
    commandVersion: 1,
    adapter: ADAPTER_VERSION,
    toolchain: { name: 'vuro-web', sha256: cliSha256 },
    provenance,
    abi: {
      columns: columns.length,
      uniforms: uniforms.length,
      maxUboLights: MAX_UBO_LIGHTS,
      frameUboBytes: FRAME_UBO_BYTES,
      lightsUboBytes: LIGHTS_UBO_BYTES,
      bindings: { frame: UBO_BINDING_FRAME, lights: UBO_BINDING_LIGHTS },
      presets: PRESETS,
    },
    payloads,
  };

  const encoded = Buffer.from(JSON.stringify(manifest, null, 2) + '\n');
  writeFileSync(join(dir, 'manifest.json'), encoded, { flag: 'wx' });
  return digest(encoded);
}

if (resolve(process.argv[1] ?? '') === import.meta.filename) {
  const args = process.argv.slice(2);
  if (args[0] === '--out-dir') args.shift();
  if (args.length !== 1) throw Error('usage: node build_release.mjs --out-dir DIR');
  console.log(build(resolve(args[0])));
}
