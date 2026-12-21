// SPDX-License-Identifier: Apache-2.0
const f = Math.fround;
const sign = v => v < 0 ? -1 : 1;
function grid(n) {
  if (!Number.isSafeInteger(n) || n < 1 || n > 16384) throw new RangeError('grid');
}

export function directionTile(n, x, y, z) {
  grid(n);
  x = f(x); y = f(y); z = f(z);
  const length = f(f(Math.abs(x)+Math.abs(y))+Math.abs(z));
  if (!(length > 0 && Number.isFinite(length))) throw new RangeError('eye direction');
  const u = f(x/length), v = f(y/length);
  const index = a => Math.min(n-1, Math.floor(f(f(a*0.5+0.5)*n)));
  return [index(z < 0 ? f(1-Math.abs(v))*sign(u) : u),
          index(z < 0 ? f(1-Math.abs(u))*sign(v) : v)];
}

// Inverse octahedral projection at a tile center, in object coordinates.
export function tileDirection(n, i, j) {
  grid(n);
  if (![i,j].every(k => Number.isInteger(k) && k >= 0 && k < n)) throw new RangeError('tile');
  let x = (2*i+1)/n-1, y = (2*j+1)/n-1;
  const z = 1-Math.abs(x)-Math.abs(y);
  if (z < 0) [x,y] = [(1-Math.abs(y))*sign(x),(1-Math.abs(x))*sign(y)];
  const len = Math.hypot(x,y,z);
  return [x/len,y/len,z/len];
}

export function layout(n, width, height, gutter, levels) {
  grid(n);
  if (![width,height,gutter,levels].every(Number.isSafeInteger) || levels < 1 || levels > 15 ||
      width*n > 16384 || height*n > 16384 || gutter < 0) throw new RangeError('atlas dimensions');
  const mips = [];
  for (let level = 0; level < levels; ++level) {
    const scale = 2**level, w = width/scale, h = height/scale, g = gutter/scale;
    if (![w,h,g].every(Number.isInteger) || Math.min(w,h) <= 2*g || (levels > 1 && !g)) {
      throw new RangeError('mip gutter');
    }
    mips.push({width:w, height:h, gutter:g, inset:g+0.5});
  }
  return {schema:'vuro.oct_atlas.v1', n, origin:'lower-left', front:'+Z', up:'+Y', mips};
}

export function tileBounds(spec,i,j,level=0) {
  tileDirection(spec.n,i,j);
  const {width:w,height:h,inset:t} = spec.mips[level];
  return [(i+t/w)/spec.n, (j+t/h)/spec.n, (i+1-t/w)/spec.n, (j+1-t/h)/spec.n];
}

// Ask the offline renderer for tight RGBA8 interiors at each mip. Extend
// each tile independently to avoid averaging unrelated directions.
export function bake(spec, render) {
  return spec.mips.map(({width:w,height:h,gutter:g},level) => {
    const n = spec.n, iw = w-2*g, ih = h-2*g;
    const pixels = new Uint8Array(n*n*w*h*4);
    for (let j = 0; j < n; ++j) for (let i = 0; i < n; ++i) {
      const src = render(tileDirection(n,i,j),iw,ih,level,i,j);
      if (!(src instanceof Uint8Array) || src.length !== iw*ih*4) throw new RangeError('RGBA8');
      for (let y = 0; y < h; ++y) for (let x = 0; x < w; ++x) {
        const sx = Math.max(0,Math.min(iw-1,x-g)), sy = Math.max(0,Math.min(ih-1,y-g));
        const dst = ((j*h+y)*w*n+i*w+x)*4;
        for (let c = 0; c < 4; ++c) pixels[dst+c] = src[(sy*iw+sx)*4+c];
      }
    }
    return pixels;
  });
}

export async function bakeDigest(spec, levels) {
  const hash = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)),
    x => x.toString(16).padStart(2,'0')).join('');
  if (levels.length !== spec.mips.length) throw new RangeError('level count');
  const hashes = [];
  for (const [index,pixels] of levels.entries()) {
    const {width,height} = spec.mips[index];
    if (pixels.length !== 4*width*height*spec.n**2) throw new RangeError('mip size');
    hashes.push(await hash(pixels));
  }
  return hash(new TextEncoder().encode(JSON.stringify({spec,hashes})));
}
