// SPDX-License-Identifier: Apache-2.0
const f = Math.fround;
function dot(p, j, x, y, z) {
  return f(f(f(f(p[j]*x) + f(p[j+1]*y)) + f(p[j+2]*z)) + p[j+3]);
}

// Independent early-exit oracle, also usable on plain typed columns.
export function evaluateRow(a, p, i) {
  if (a.rank[i] > p[36] && !a.protected[i]) return -1;
  const x = a.x[i], y = a.y[i], z = a.z[i], r = a.r[i];
  for (let j = 0; j < 24; j += 4) if (dot(p,j,x,y,z) < -r) return -1;
  const d = dot(p,24,x,y,z);
  if (f(d-r) <= p[28] && f(d+r) >= p[28]) return 0;
  let size = f(f(p[29]*p[30])*r);
  if (!p[35]) size = f(size/Math.max(p[28],d));
  const prev = a.prev[i];
  for (let k = 0; k < 3; ++k) {
    const bias = prev === 255 ? 0 : prev <= k ? -p[34] : p[34];
    if (size >= f(p[31+k] + bias)) return k;
  }
  return 3;
}

export function reference(a, p) {
  for (let i = 0; i < a.n; ++i) {
    const k = evaluateRow(a, p, i);
    a.row[i] = i;
    a.m0[i] = +(k === 0);
    a.m1[i] = +(k === 1);
    a.m2[i] = +(k === 2);
    a.m3[i] = +(k === 3);
  }
}
