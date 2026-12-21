// SPDX-License-Identifier: Apache-2.0
import { LIGHT_FLAG } from '../cull/table.mjs';

// Preallocated fixed-size min-heap top-K selector with deterministic tie-breaking:
//   1. Priority flag (flags & LIGHT_FLAG.PRIORITY)
//   2. Quantized importance score (u32 from f32 * 1024, clamped)
//   3. Stable unsigned light ID (smaller ID wins deterministic ties)
export class LightSelector {
  constructor(maxActive = 128) {
    this.maxActive = maxActive;
    this.rows = new Uint32Array(maxActive);
    this.prio = new Uint8Array(maxActive);
    this.qscore = new Uint32Array(maxActive);
    this.ids = new Uint32Array(maxActive);
    this.outRows = new Uint32Array(maxActive);
    this.count = 0;
  }

  // Returns true if entry a has strictly LOWER rank than entry b (min-heap root = worst kept)
  _worse(aPrio, aScore, aId, bPrio, bScore, bId) {
    if (aPrio !== bPrio) return aPrio < bPrio;
    if (aScore !== bScore) return aScore < bScore;
    return aId > bId;
  }

  _swap(i, j) {
    let t = this.rows[i]; this.rows[i] = this.rows[j]; this.rows[j] = t;
    t = this.prio[i]; this.prio[i] = this.prio[j]; this.prio[j] = t;
    t = this.qscore[i]; this.qscore[i] = this.qscore[j]; this.qscore[j] = t;
    t = this.ids[i]; this.ids[i] = this.ids[j]; this.ids[j] = t;
  }

  _siftUp(i) {
    while (i > 0) {
      const p = (i - 1) >> 1;
      if (this._worse(this.prio[i], this.qscore[i], this.ids[i], this.prio[p], this.qscore[p], this.ids[p])) {
        this._swap(i, p);
        i = p;
      } else break;
    }
  }

  _siftDown(i, size) {
    while (true) {
      const l = (i << 1) + 1;
      if (l >= size) break;
      const r = l + 1;
      let m = l;
      if (r < size && this._worse(this.prio[r], this.qscore[r], this.ids[r], this.prio[l], this.qscore[l], this.ids[l])) {
        m = r;
      }
      if (this._worse(this.prio[m], this.qscore[m], this.ids[m], this.prio[i], this.qscore[i], this.ids[i])) {
        this._swap(i, m);
        i = m;
      } else break;
    }
  }

  select(table, visibleCount, limit = this.maxActive) {
    const cap = Math.min(limit, this.maxActive);
    const compacted = table.compacted;
    const flags = table.flags;
    const score = table.score;
    const idCol = table.id;
    let size = 0;

    for (let k = 0; k < visibleCount; ++k) {
      const row = compacted[k];
      const pr = (flags[row] & LIGHT_FLAG.PRIORITY) !== 0 ? 1 : 0;
      const sc = score[row];
      const qs = sc > 0 ? Math.min(0xffffffff, Math.floor(sc * 1024)) >>> 0 : 0;
      const lid = idCol[row];
      if (size < cap) {
        this.rows[size] = row;
        this.prio[size] = pr;
        this.qscore[size] = qs;
        this.ids[size] = lid;
        this._siftUp(size);
        size++;
      } else if (this._worse(this.prio[0], this.qscore[0], this.ids[0], pr, qs, lid)) {
        this.rows[0] = row;
        this.prio[0] = pr;
        this.qscore[0] = qs;
        this.ids[0] = lid;
        this._siftDown(0, size);
      }
    }

    // Extract in descending rank order (best lights first -> stable deterministic GPU buffer order!)
    for (let i = size - 1; i >= 0; --i) {
      this.outRows[i] = this.rows[0];
      if (i > 0) {
        this.rows[0] = this.rows[i];
        this.prio[0] = this.prio[i];
        this.qscore[0] = this.qscore[i];
        this.ids[0] = this.ids[i];
        this._siftDown(0, i);
      }
    }
    this.count = size;
    return size;
  }
}
