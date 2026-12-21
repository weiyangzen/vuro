// SPDX-License-Identifier: Apache-2.0
// Matrices are column-major. Normal output is three row-major triples.
// A negative return value selects reversed winding. Normalize after applying.
function determinant(m,j) {
  const a=m[j], b=m[j+4], c=m[j+8], d=m[j+1], e=m[j+5], g=m[j+9];
  const x=m[j+2], y=m[j+6], z=m[j+10];
  return a*(e*z-g*y) + b*(g*x-d*z) + c*(d*y-e*x);
}

export function winding(m,j) {
  const det = determinant(m,j);
  if (!Number.isFinite(det) || det === 0 || !Number.isFinite(m[j+12]) ||
      !Number.isFinite(m[j+13]) || !Number.isFinite(m[j+14]) ||
      m[j+3] !== 0 || m[j+7] !== 0 || m[j+11] !== 0 || m[j+15] !== 1) {
    throw new RangeError('invalid or singular affine transform');
  }
  return det < 0 ? -1 : 1;
}

export function normalMatrix(m, j, out, start = 0) {
  const sign = winding(m,j);
  const a=m[j], b=m[j+4], c=m[j+8], d=m[j+1], e=m[j+5], g=m[j+9];
  const x=m[j+2], y=m[j+6], z=m[j+10];
  const sq = a*a+d*d+x*x;
  if (out.length < start+9 || !Number.isInteger(start) || start < 0) throw new RangeError('normal capacity');
  if (sign > 0 && sq === b*b+e*e+y*y && sq === c*c+g*g+z*z &&
      a*b+d*e+x*y === 0 && a*c+d*g+x*z === 0 && b*c+e*g+y*z === 0) {
    for (let i = 0; i < 3; ++i) {
      out[start++] = m[j+i]/sq;
      out[start++] = m[j+i+4]/sq;
      out[start++] = m[j+i+8]/sq;
    }
  } else {
    const det = determinant(m,j);
    out[start++] = (e*z-g*y)/det;
    out[start++] = (g*x-d*z)/det;
    out[start++] = (d*y-e*x)/det;
    out[start++] = (c*y-b*z)/det;
    out[start++] = (a*z-c*x)/det;
    out[start++] = (b*x-a*y)/det;
    out[start++] = (b*g-c*e)/det;
    out[start++] = (c*d-a*g)/det;
    out[start] = (a*e-b*d)/det;
  }
  return sign;
}

// Preserve the public (tier,key) ranges even when winding alternates.
// Consumers with face culling enabled draw these contiguous subranges.
export function forEachWinding(pack, range, draw) {
  if (!pack.ok || range < 0 || !Number.isInteger(range) || range >= pack.rangeCount) {
    throw new RangeError('invalid range');
  }
  const j = range*4, end = pack.ranges[j+2]+pack.ranges[j+3];
  let start = pack.ranges[j+2];
  while (start < end) {
    const sign = pack.signs[start];
    let next = start+1;
    while (next < end && pack.signs[next] === sign) ++next;
    draw(start,next-start,sign);
    start = next;
  }
}
