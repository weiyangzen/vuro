// SPDX-License-Identifier: Apache-2.0
import {execFileSync} from 'node:child_process';
import {copyFileSync,existsSync,lstatSync,mkdirSync,readdirSync,readFileSync,writeFileSync} from 'node:fs';
import {dirname,join,resolve} from 'node:path';
import assert from 'node:assert/strict';
import {columns, uniforms} from '../classify/classify.mjs';
import {adaptFiles,digest,version} from '../atlas/adapter.mjs';

const source = dirname(import.meta.dirname);
const repoRoot = resolve(source, '../../..');
const platform = join(repoRoot, 'platform');
const cli = process.env.VURO_WEB_BIN || join(platform, 'vuro_web_cli/target/release/vuro-web');
const cliSha256 = '3e1865841528aad32bed94f7e6ed9de47c8b3ab2b732b98cf6d5e3414dc7621f';
const inner = {
  classify: ['classify','wasm32-simd128,wasm32-scalar','fb0901c01f476427d2d2d0ce0a11bd8533bebe4ba6104081877e156485a98575'],
  atlas: ['oct_atlas','glsl300','6b334f097a304cf3f349bc3a6df4b74b25c31f20a26e0332b0bbde077d362eb8']
};
const templates = [
  'classify/classify.vuro','classify/classify.web.json','classify/classify.mjs',
  'classify/reference.mjs','classify/vectors.json','pack/pack.mjs','pack/affine.mjs',
  'atlas/oct_atlas.vuro','atlas/oct_atlas.web.json','atlas/adapter.mjs','atlas/pins.json',
  'atlas/vectors.json','atlas/draw.mjs','atlas/bake.mjs'
];
const outputs = [
  'classify/manifest.json','classify/classify.wasm32-scalar.wasm','classify/classify.wasm32-simd128.wasm',
  'atlas/manifest.json','atlas/project.shade.vert.glsl','atlas/project.shade.frag.glsl',
  'atlas/project.shade.bindings.json','atlas/cutout.frag.glsl','atlas/vuro_webgl2_executor.mjs'
];
const inventory = [...templates,...outputs].sort(); // ASCII paths, bytewise order
const folders = ['atlas','classify','pack'];

function plain(path, directory = false) {
  const s = lstatSync(path);
  assert(directory ? s.isDirectory() : s.isFile() && s.nlink === 1, 'aliased or special file '+path);
}
function checkTree(dir) {
  plain(dir,true);
  assert.deepEqual(readdirSync(dir).sort(),[...folders,'manifest.json'].sort());
  for (const name of folders) {
    const sub = join(dir,name);
    plain(sub,true);
    const names = readdirSync(sub).sort().map(file => name+'/'+file);
    assert.deepEqual(names,inventory.filter(path => path.startsWith(name+'/')));
    for (const path of names) plain(join(dir,path));
  }
  plain(join(dir,'manifest.json'));
}

function describe(dir) {
  const read = path => readFileSync(join(dir,path));
  const payloads = inventory.map(path => {
    const bytes = read(path);
    return {path,bytes:bytes.length,sha256:digest(bytes)};
  });
  const provenance = {};
  for (const [name,[stem,,sha]] of Object.entries(inner)) {
    const bytes = read(name+'/manifest.json');
    assert.equal(digest(bytes),sha,'inner manifest drift');
    const manifest = JSON.parse(bytes);
    assert.equal(manifest.compiler,'1.6.0');
    assert.equal(manifest.schema,'vuro.web.v1');
    assert.equal(manifest.commandVersion,1);
    const prefix = name+'/'+stem;
    const {sourceSha256,interfaceSha256} = manifest;
    assert.equal(digest(read(prefix+'.vuro')),sourceSha256);
    assert.equal(digest(read(prefix+'.web.json')),interfaceSha256);
    provenance[name] = {sourceSha256,interfaceSha256,manifestSha256:sha};
    for (const artifact of manifest.artifacts) {
      const path = name+'/'+artifact.path;
      assert.deepEqual(payloads.find(p => p.path === path),{...artifact,path});
    }
  }
  const pins = JSON.parse(read('atlas/pins.json'));
  assert.equal(pins.version,version);
  assert.equal(digest(read('atlas/cutout.frag.glsl')),pins['cutout.frag.glsl']);
  return {
    schema:'vuro.web_instances.v1',version:'1.7.0',compiler:'1.6.0',inner:'vuro.web.v1',commandVersion:1,
    featureMask:15, features:{scalar:1,simd128:2,atlas:4,alphaCutout:8},
    toolchain:{name:'vuro-web',sha256:cliSha256},provenance,
    layout:{
      header:['n','capacity','...colPtr'],endian:'LE',type:'u32',pointerUnit:'bytes',
      lengthUnit:'rows',alignment:16,columns:columns.map((name,i) =>
        ({name,type:i < 7 ? 'f32' : 'u32',write:i >= 12})),
      uniforms:uniforms.map((name,i) => ({name,type:i < 35 ? 'f32' : 'u32'})),
      planeOrder:['L','R','B','T','N','F'],planes:'inward unit xyz dot world center + w',
      depth:'positive xyz dot world center + w',bounds:'conservative world spheres, optional half-extents default zero',
      visibility:'all plane distances >= -r and (rank <= rankLimit or protected)',
      near:'depth-r <= near <= depth+r retains tier 0 for survivors',
      pixels:'abs(Pyy)*internalHeight*r, divide by max(near,depth) only in perspective',
      thresholds:'T0 > T1 > T2 > h >= 0, 2h below either gap, first D >= adjusted Tk else tier 3',
      adjustment:'prev=255 uses Tk, prev<=k uses Tk-h, prev>k uses Tk+h',
      history:'per view, epoch and unique ID, reset on cut',
      ranges:['key','tier','offset','count'],order:'tier,key,input',rangeUnit:'instances',
      affine:[[0,4,8,12],[1,5,9,13],[2,6,10,14]],affineStride:16,
      winding:'negative determinant reverses winding, inverse transpose for nonuniform scale and mirrors'
    },
    atlas:{
      schema:'vuro.oct_atlas.v1',origin:'lower-left',eye:'object-local +Z front +Y up, nonzero',
      direction:'L1, z<0 folds xy=(1-abs(yx))*signNZ(xy), zero positive',
      tile:'min(N-1,floor((xy*0.5+0.5)*N)), gutter+0.5 texel inset',
      binding:'atlas/project.shade.bindings.json',adapter:version,fragment:'atlas/cutout.frag.glsl',
      passes:['color','depth','shadow'],discardBelow:0.5,vertices:6
    },
    vectors:['classify/vectors.json','atlas/vectors.json'],payloads
  };
}
const encode = doc => Buffer.from(JSON.stringify(doc,null,2)+'\n');

// Compare to an independently supplied digest. Only fixed inventory paths
// are opened. Exact canonical bytes also reject duplicate JSON members.
export function verify(dir, expectedSha256) {
  checkTree(dir);
  const bytes = readFileSync(join(dir,'manifest.json'));
  assert.match(expectedSha256,/^[a-f0-9]{64}$/);
  assert.equal(digest(bytes),expectedSha256,'detached digest');
  const manifest = describe(dir);
  assert(bytes.equals(encode(manifest)),'noncanonical or inconsistent manifest');
  return manifest;
}

export function build(dir) {
  assert.equal(digest(readFileSync(cli)),cliSha256,'uncertified compiler');
  assert.equal(execFileSync(cli,['--version'],{encoding:'utf8'}).trim(),'vuro-web 1.6.0');
  if (!existsSync(dir)) mkdirSync(dir,{recursive:true});
  plain(dir,true);
  assert.equal(readdirSync(dir).length,0,'expected a clean directory');
  for (const [name,[stem,target]] of Object.entries(inner)) {
    const base = join(source,name,stem);
    execFileSync(cli,['build',base+'.vuro','--interface',base+'.web.json','--target',target,
      '--out-dir',join(dir,name)]);
  }
  mkdirSync(join(dir,'pack'));
  for (const path of templates) {
    plain(join(source,path));
    copyFileSync(join(source,path),join(dir,path));
  }
  adaptFiles(join(dir,'atlas'));
  assert(readFileSync(join(platform,'vuro_webgl2_rt/vuro_webgl2_executor.mjs'))
    .equals(readFileSync(join(dir,'atlas/vuro_webgl2_executor.mjs'))));
  const bytes = encode(describe(dir));
  writeFileSync(join(dir,'manifest.json'),bytes,{flag:'wx'});
  const sha = digest(bytes);
  verify(dir,sha);
  return sha;
}

if (resolve(process.argv[1] ?? '') === import.meta.filename) {
  const args = process.argv.slice(2);
  if (args[0] === '--out-dir') args.shift();
  if (args.length !== 1) throw Error('usage: node build_release.mjs --out-dir DIR');
  // Report the candidate digest to the caller. Publication is external.
  console.log(build(resolve(args[0])));
}
