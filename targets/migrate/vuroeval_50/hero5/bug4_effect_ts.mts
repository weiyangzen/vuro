// SPDX-License-Identifier: Apache-2.0
// Hero 5 Bug 4 (TypeScript Counterexample): Zero static effect system; 3-hop hidden I/O leaks silently.
const hiddenIoLog: number[] = [];

function hostAuditLog(code: number): void {
  hiddenIoLog.push(code); // Hidden side-effect / I/O sink
}

function emitMetric(x: number): number {
  hostAuditLog(x);
  return x * 2 + 4;
}

function formatScore(x: number): number {
  return emitMetric(x) + 10;
}

function pureScorer(x: number): number {
  return formatScore(x);
}

const score: number = pureScorer(35);
console.log(JSON.stringify({
  bug: "hero5_bug4_transitive_io",
  ts_static_error: false,
  returned_score: score,
  hidden_io_writes: hiddenIoLog.length,
  silent_impurity_leak: hiddenIoLog.length > 0,
}));
