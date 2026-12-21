// SPDX-License-Identifier: Apache-2.0
import { LIGHT_FLAG, LIGHT_KIND } from '../cull/table.mjs';

export const EMPTY_LIGHT_INDEX = 255;
export const MAX_LIGHTS_PER_CLUSTER = 8;

// Screen-space XY tiles x logarithmic Z slices packed into RGBA8UI texture:
//   width  = 2 * tilesX
//   height = tilesY * slices
//   each cluster occupies 2 adjacent RGBA8UI texels = 8 u8 light indices (255 = end)
export class ClusterGrid {
  constructor(tilesX = 32, tilesY = 16, slices = 8, clusterLimit = 8) {
    this.tilesX = tilesX;
    this.tilesY = tilesY;
    this.slices = slices;
    this.clusterLimit = Math.min(MAX_LIGHTS_PER_CLUSTER, clusterLimit);
    this.texWidth = tilesX * 2;
    this.texHeight = tilesY * slices;
    const clusterCount = tilesX * tilesY * slices;
    this.clusterCount = clusterCount;
    // RGBA8UI upload buffer: 8 bytes per cluster
    this.data = new Uint8Array(clusterCount * MAX_LIGHTS_PER_CLUSTER);
    this.counts = new Uint8Array(clusterCount);
    this.scores = new Float32Array(clusterCount * MAX_LIGHTS_PER_CLUSTER);
    this.sliceNear = new Float32Array(slices + 1);
    this.z0 = 1.0;
    this.z1 = 220.0;
    this.depthScale = 1.0;
    this.depthBias = 0.0;
    this._updateSlices(1.0, 220.0);
  }

  _updateSlices(z0, z1) {
    if (this.z0 === z0 && this.z1 === z1 && this.sliceNear[this.slices] === z1) return;
    this.z0 = z0;
    this.z1 = z1;
    const logZ0 = Math.log2(z0);
    const logSpan = Math.log2(z1 / z0);
    this.depthScale = this.slices / logSpan;
    this.depthBias = -logZ0 * this.depthScale;
    const ratio = z1 / z0;
    for (let s = 0; s <= this.slices; ++s) {
      this.sliceNear[s] = z0 * Math.pow(ratio, s / this.slices);
    }
  }

  _sliceForDepth(z) {
    if (z <= this.z0) return 0;
    if (z >= this.z1) return this.slices - 1;
    const s = Math.floor(Math.log2(z) * this.depthScale + this.depthBias);
    return s < 0 ? 0 : s >= this.slices ? this.slices - 1 : s;
  }

  // Scatter packed active lights (0..activeCount-1) into intersecting clusters with
  // deterministic priority + cluster-local importance ranking (zero heap allocations).
  scatter(table, activeRows, activeCount, projX, projY, z0 = 1.0, z1 = 220.0, viewNear = 0.2) {
    this._updateSlices(z0, z1);
    const { tilesX, tilesY, slices, clusterLimit, data, counts, scores, sliceNear } = this;
    data.fill(EMPTY_LIGHT_INDEX);
    counts.fill(0);

    const viewX = table.viewX;
    const viewY = table.viewY;
    const viewZ = table.viewZ;
    const boundR = table.boundRadius;
    const intensityCol = table.intensity;
    const rangeCol = table.range;
    const radiusCol = table.radius;
    const flagsCol = table.flags;
    const kindCol = table.kind;
    const cosOuterCol = table.cosOuter;

    const invTilesX = 1 / tilesX;
    const invTilesY = 1 / tilesY;
    const invProjX = 1 / Math.max(projX, 1e-4);
    const invProjY = 1 / Math.max(projY, 1e-4);

    for (let slot = 0; slot < activeCount; ++slot) {
      const row = activeRows[slot];
      const vx = viewX[row];
      const vy = viewY[row];
      const vz = viewZ[row]; // positive forward depth
      const r = boundR[row];
      const zMin = vz - r;
      const zMax = vz + r;
      if (zMax <= viewNear || zMin >= z1) continue;

      const s0 = this._sliceForDepth(Math.max(zMin, z0));
      const s1 = this._sliceForDepth(Math.min(zMax, z1));

      // Project conservative view-space sphere AABB onto NDC [-1, 1] -> tile range
      let x0 = 0, x1 = tilesX - 1, y0 = 0, y1 = tilesY - 1;
      if (zMin > viewNear) {
        const zClamped = Math.max(zMin, viewNear);
        const minX = vx - r, maxX = vx + r;
        const minY = vy - r, maxY = vy + r;
        // Conservative extreme NDC coordinates across front/back AABB faces
        const ndcMinX = Math.min(minX / zClamped, minX / zMax) * projX;
        const ndcMaxX = Math.max(maxX / zClamped, maxX / zMax) * projX;
        const ndcMinY = Math.min(minY / zClamped, minY / zMax) * projY;
        const ndcMaxY = Math.max(maxY / zClamped, maxY / zMax) * projY;
        if (ndcMaxX < -1 || ndcMinX > 1 || ndcMaxY < -1 || ndcMinY > 1) continue;
        x0 = Math.max(0, Math.min(tilesX - 1, Math.floor((ndcMinX * 0.5 + 0.5) * tilesX)));
        x1 = Math.max(0, Math.min(tilesX - 1, Math.floor((ndcMaxX * 0.5 + 0.5) * tilesX)));
        y0 = Math.max(0, Math.min(tilesY - 1, Math.floor((ndcMinY * 0.5 + 0.5) * tilesY)));
        y1 = Math.max(0, Math.min(tilesY - 1, Math.floor((ndcMaxY * 0.5 + 0.5) * tilesY)));
      }

      const flags = flagsCol[row];
      const isPriority = (flags & LIGHT_FLAG.PRIORITY) !== 0;
      const isSpot = kindCol[row] === LIGHT_KIND.SPOT;
      const spotFactor = isSpot ? Math.max(0.25, 1.0 - Math.max(0, cosOuterCol[row]) * 0.5) : 1.0;
      const prioBoost = isPriority ? 1e6 : 1.0;
      const baseEnergy = intensityCol[row] * spotFactor * prioBoost;
      const R = Math.max(rangeCol[row], 0.5);
      const r2Min = radiusCol[row] * radiusCol[row] + 0.04;
      const invR = 1 / R;

      for (let s = s0; s <= s1; ++s) {
        const sn = sliceNear[s];
        const sf = sliceNear[s + 1];
        const cz = vz < sn ? sn : vz > sf ? sf : vz;
        const dz = cz - vz;
        const dz2 = dz * dz;
        if (dz2 > r * r) continue;
        const zMid = 0.5 * (sn + sf);
        const sliceRowOffset = s * tilesY;

        for (let ty = y0; ty <= y1; ++ty) {
          const ndcY0 = (ty * invTilesY) * 2 - 1;
          const ndcY1 = ((ty + 1) * invTilesY) * 2 - 1;
          const wy0 = ndcY0 * zMid * invProjY;
          const wy1 = ndcY1 * zMid * invProjY;
          const cy = vy < wy0 ? wy0 : vy > wy1 ? wy1 : vy;
          const dy = cy - vy;
          const dy2 = dy * dy;
          if (dz2 + dy2 > r * r) continue;
          const tileRowOffset = (sliceRowOffset + ty) * tilesX;

          for (let tx = x0; tx <= x1; ++tx) {
            const ndcX0 = (tx * invTilesX) * 2 - 1;
            const ndcX1 = ((tx + 1) * invTilesX) * 2 - 1;
            const wx0 = ndcX0 * zMid * invProjX;
            const wx1 = ndcX1 * zMid * invProjX;
            const cx = vx < wx0 ? wx0 : vx > wx1 ? wx1 : vx;
            const dx = cx - vx;
            const d2 = dx * dx + dy2 + dz2;
            if (d2 > r * r) continue;

            const q = Math.min(1.0, Math.sqrt(d2) * invR);
            const q2 = q * q;
            const w = Math.max(0.0, 1.0 - q2 * q2);
            const localScore = baseEnergy * (w * w) / Math.max(d2, r2Min);

            const cIdx = tileRowOffset + tx;
            const base = cIdx * MAX_LIGHTS_PER_CLUSTER;
            const cnt = counts[cIdx];

            // Insert sorted descending into fixed-length per-cluster list (deterministic tie by lower slot)
            if (cnt < clusterLimit) {
              let pos = cnt;
              while (pos > 0 && scores[base + pos - 1] < localScore) {
                scores[base + pos] = scores[base + pos - 1];
                data[base + pos] = data[base + pos - 1];
                pos--;
              }
              scores[base + pos] = localScore;
              data[base + pos] = slot;
              counts[cIdx] = cnt + 1;
            } else if (localScore > scores[base + clusterLimit - 1]) {
              let pos = clusterLimit - 1;
              while (pos > 0 && scores[base + pos - 1] < localScore) {
                scores[base + pos] = scores[base + pos - 1];
                data[base + pos] = data[base + pos - 1];
                pos--;
              }
              scores[base + pos] = localScore;
              data[base + pos] = slot;
            }
          }
        }
      }
    }
  }
}
