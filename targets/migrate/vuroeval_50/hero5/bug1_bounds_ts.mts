// SPDX-License-Identifier: Apache-2.0
// Hero 5 Bug 1 (TypeScript Counterexample): Zero static error; silently returns NaN at runtime.
function pairwiseDeltaSum(s: number[]): number {
  let acc: number = 0;
  for (let i = 0; i < s.length; i++) {
    acc += s[i + 1] - s[i];
  }
  return acc;
}

const data: number[] = [10, 15, 22, 40];
const result: number = pairwiseDeltaSum(data);
console.log(JSON.stringify({
  bug: "hero5_bug1_bounds_oob",
  ts_static_error: false,
  runtime_result: Number.isNaN(result) ? "NaN" : result,
  silent_corruption: Number.isNaN(result),
}));
