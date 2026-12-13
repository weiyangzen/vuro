// SPDX-License-Identifier: Apache-2.0
// Hero 5 Bug 2 (TypeScript Counterexample): Zero static error; ArrayBuffer.transfer() detaches active view.
function readAfterDetach(ab: ArrayBuffer): { detached: boolean; viewLen: number; readVal: string; sumCorrupt: boolean } {
  const leasedView: Uint8Array = new Uint8Array(ab);
  leasedView[0] = 10;
  // Simulates resize/transfer while another consumer holds `leasedView`.
  const _moved: ArrayBuffer = ab.transfer(16);
  const raw = leasedView[0];
  const sum = (raw as number) + 65;
  return {
    detached: ab.detached,
    viewLen: leasedView.length,
    readVal: String(raw),
    sumCorrupt: Number.isNaN(sum),
  };
}

const r = readAfterDetach(new ArrayBuffer(4));
console.log(JSON.stringify({
  bug: "hero5_bug2_lease_detach",
  ts_static_error: false,
  ...r,
}));
