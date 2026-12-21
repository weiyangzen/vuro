// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
const components = ['classify','compact','preflight','scatterGather','upload','submit','completion','total'];
const sorted = xs => xs.sort((x,y)=>x-y);
const percentile = (xs,p) => xs[Math.ceil(xs.length*p)-1];
function distribution(rows) {
  const result = {};
  for (const [index,name] of components.entries()) {
    const values = sorted(rows.map(row => row[index]));
    assert(values.every(x => Number.isFinite(x) && x >= 0));
    result[name] = [0.5,0.95,0.99].map(p=>+percentile(values,p).toFixed(4));
  }
  return result;
}

// Resample paired windows intact. Each contributes the sums of sixteen
// completed frames per side. A positive relative rate means higher throughput.
function compare(windows) {
  assert.equal(windows.length,30);
  const rows = {A:[],B:[]};
  const pairs = windows.map(({order,samples},i) => {
    assert.equal(order,i%2?'BAAB':'ABBA');
    assert.equal(samples.length,32);
    const pair = {A:0,B:0};
    samples.forEach((row,j) => {
      const side = order[Math.floor(j/8)];
      assert(row.length === 8 && row[7] > 0);
      rows[side].push(row);
      pair[side] += row[7];
    });
    return pair;
  });
  let state = 137881;
  function rate(bootstrap) {
    let a = 0, b = 0;
    for (let j = 0; j < pairs.length; ++j) {
      state = (Math.imul(1664525,state)+1013904223) >>> 0;
      const pair = pairs[bootstrap ? Math.floor(state/2**32*pairs.length) : j];
      a += pair.A;
      b += pair.B;
    }
    return 100*(b/a-1);
  }
  const speedup = rate(false);
  const samples = sorted(Array.from({length:20000},()=>rate(true)));
  return {windows:windows.length,ABBA:15,BAAB:15,framesPerArm:rows.A.length,speedup,
    ci95:[percentile(samples,0.025),percentile(samples,0.975)],
    simd128:distribution(rows.A),baseline:distribution(rows.B)};
}

export function summarize({browser,renderer,controls,comparisons,extensionEnabled,scalarFallback,completion}) {
  assert.equal(controls.primary.n,100000);
  assert(controls.sparse.visible < controls.primary.visible && controls.primary.visible < controls.dense.visible);
  assert.equal(extensionEnabled,false);
  assert.equal(scalarFallback,true);
  const result = {browser,renderer,extensionEnabled,scalarFallback,completion,
    units:'p50/p95/p99 ms, speedup and paired 95% CI in percent',controls:{},comparisons:{}};
  for (const [name,{samples,...data}] of Object.entries(controls)) {
    for (const [key,rows] of Object.entries(samples)) data[key] = distribution(rows);
    result.controls[name] = data;
  }
  for (const name of ['typedJS','scalar']) result.comparisons[name] = compare(comparisons[name]);
  return result;
}
