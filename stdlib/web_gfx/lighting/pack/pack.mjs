// SPDX-License-Identifier: Apache-2.0
import { LightSelector } from './select.mjs';
import { ClusterGrid } from './clusters.mjs';

export const MAX_UBO_LIGHTS = 128;
export const FLOATS_PER_LIGHT = 20; // 5 x vec4 = 80 bytes (std140)
export const LIGHTS_UBO_BYTES = MAX_UBO_LIGHTS * FLOATS_PER_LIGHT * 4; // 10,240 bytes

export const PRESETS = Object.freeze({
  ultra:       Object.freeze({ tilesX: 32, tilesY: 16, slices: 8, maxLights: 128, clusterLimit: 8, z1: 240 }),
  high:        Object.freeze({ tilesX: 32, tilesY: 16, slices: 6, maxLights: 96,  clusterLimit: 8, z1: 220 }),
  medium_high: Object.freeze({ tilesX: 24, tilesY: 12, slices: 6, maxLights: 80,  clusterLimit: 6, z1: 200 }),
  medium:      Object.freeze({ tilesX: 24, tilesY: 12, slices: 6, maxLights: 64,  clusterLimit: 6, z1: 180 }),
  low:         Object.freeze({ tilesX: 20, tilesY: 10, slices: 4, maxLights: 40,  clusterLimit: 4, z1: 140 }),
  mobile:      Object.freeze({ tilesX: 16, tilesY: 8,  slices: 4, maxLights: 32,  clusterLimit: 4, z1: 120 }),
  potato:      Object.freeze({ tilesX: 12, tilesY: 6,  slices: 4, maxLights: 20,  clusterLimit: 4, z1: 100 }),
});

export class LightPacker {
  constructor(preset = PRESETS.ultra) {
    this.preset = preset;
    this.selector = new LightSelector(Math.min(MAX_UBO_LIGHTS, preset.maxLights));
    this.grid = new ClusterGrid(preset.tilesX, preset.tilesY, preset.slices, preset.clusterLimit);
    // Fixed 10,240-byte std140 UBO staging array (camera-relative Float32)
    this.uboData = new Float32Array(MAX_UBO_LIGHTS * FLOATS_PER_LIGHT);
    this.activeIds = new Uint32Array(MAX_UBO_LIGHTS);
    this.activeCount = 0;
  }

  /**
   * Pack culled lights into camera-relative VuroLights UBO + RGBA8UI cluster grid.
   * shadowSlotForId(id): optional callback returning 0 (none) or 1..15 (shadow slot + 1).
   */
  pack(table, visibleCount, view, shadowSlotForId = null) {
    const active = this.selector.select(table, visibleCount, this.preset.maxLights);
    const rows = this.selector.outRows;
    const ubo = this.uboData;
    const camX = view.cameraX, camY = view.cameraY, camZ = view.cameraZ;

    for (let i = 0; i < active; ++i) {
      const row = rows[i];
      const base = i * FLOATS_PER_LIGHT;
      const blink = table.level[row];
      const effI = table.intensity[row] * blink;
      const id = table.id[row];
      this.activeIds[i] = id;

      // vec4 positionRange: camera-relative xyz, range
      ubo[base + 0] = table.x[row] - camX;
      ubo[base + 1] = table.y[row] - camY;
      ubo[base + 2] = table.z[row] - camZ;
      ubo[base + 3] = table.range[row];

      // vec4 directionOuter: unit emission dir xyz, cosOuter
      ubo[base + 4] = table.dx[row];
      ubo[base + 5] = table.dy[row];
      ubo[base + 6] = table.dz[row];
      ubo[base + 7] = table.cosOuter[row];

      // vec4 radianceInner: linear RGB * intensity * blink, cosInner
      ubo[base + 8]  = table.red[row] * effI;
      ubo[base + 9]  = table.green[row] * effI;
      ubo[base + 10] = table.blue[row] * effI;
      ubo[base + 11] = table.cosInner[row];

      // vec4 axisHalfU: unit axis U xyz, halfU
      ubo[base + 12] = table.ux[row];
      ubo[base + 13] = table.uy[row];
      ubo[base + 14] = table.uz[row];
      ubo[base + 15] = table.halfU[row];

      // vec4 shapeMeta: halfV, radius, kind, packed integer metadata (< 2^24 exact in f32)
      const shadowSlot = shadowSlotForId ? (shadowSlotForId(id) & 15) : 0;
      const meta = (table.flags[row] & 255) | ((table.receiverMask[row] & 255) << 8) | (shadowSlot << 16);
      ubo[base + 16] = table.halfV[row];
      ubo[base + 17] = table.radius[row];
      ubo[base + 18] = table.kind[row];
      ubo[base + 19] = meta;
    }

    // Zero tail slot header if fewer active lights than previous frame
    if (active < this.activeCount) {
      ubo.fill(0, active * FLOATS_PER_LIGHT, this.activeCount * FLOATS_PER_LIGHT);
    }
    this.activeCount = active;

    this.grid.scatter(
      table, rows, active,
      view.projX, view.projY,
      view.z0 ?? 1.0,
      view.z1 ?? this.preset.z1,
      view.near ?? 0.2
    );
    return active;
  }
}
