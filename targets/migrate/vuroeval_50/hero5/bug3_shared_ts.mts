// SPDX-License-Identifier: Apache-2.0
// Hero 5 Bug 3 (TypeScript Counterexample): Zero static error on non-atomic SharedArrayBuffer write.
import { Worker, isMainThread, workerData } from "node:worker_threads";

if (!isMainThread) {
  const { sab, iters }: { sab: SharedArrayBuffer; iters: number } = workerData;
  const view = new Int32Array(sab);
  for (let i = 0; i < iters; i++) {
    // Non-atomic read-modify-write compiles & runs in TS/JS with zero warning!
    view[0] = view[0] + 1;
  }
} else {
  const sab = new SharedArrayBuffer(4);
  const iters = 150000;
  const runWorker = (): Promise<void> =>
    new Promise((resolve, reject) => {
      const w = new Worker(new URL(import.meta.url), {
        workerData: { sab, iters },
        execArgv: ["--no-warnings", "--experimental-strip-types"],
      });
      w.on("exit", (code) => (code === 0 ? resolve() : reject(new Error(`exit ${code}`))));
      w.on("error", reject);
    });
  await Promise.all([runWorker(), runWorker()]);
  const observed = new Int32Array(sab)[0];
  const expected = iters * 2;
  console.log(JSON.stringify({
    bug: "hero5_bug3_shared_non_atomic",
    ts_static_error: false,
    expected_total: expected,
    observed_non_atomic: observed,
    lost_updates: expected - observed,
    data_race_permitted_by_lang: true,
  }));
}
