// SPDX-License-Identifier: Apache-2.0
// Immutable 256-byte VuroFrame UBO (16 x vec4, std140) and LightFrame snapshot
export const FRAME_UBO_FLOATS = 64;
export const FRAME_UBO_BYTES = 256;

export const UBO_BINDING_FRAME = 4;
export const UBO_BINDING_LIGHTS = 5;

export class LightFrame {
  constructor() {
    this.frameData = new Float32Array(FRAME_UBO_FLOATS);
    this.activeCount = 0;
    this.visibleCount = 0;
    this.epoch = 0;
    this.tilesX = 32;
    this.tilesY = 16;
    this.slices = 8;
    this.clusterLimit = 8;
  }

  writeFrame(cfg) {
    const f = this.frameData;
    // 0: vfCameraTime (xyz = camera world pos, w = timeSeconds)
    f[0] = cfg.cameraX ?? 0; f[1] = cfg.cameraY ?? 0; f[2] = cfg.cameraZ ?? 0; f[3] = cfg.timeSeconds ?? 0;
    // 1: vfMoonDirection (xyz unit, w visibility)
    f[4] = cfg.moonDirX ?? -0.4; f[5] = cfg.moonDirY ?? 0.85; f[6] = cfg.moonDirZ ?? -0.3; f[7] = cfg.moonVis ?? 1.0;
    // 2: vfMoonRadiance (rgb, w intensity)
    f[8] = cfg.moonR ?? 0.65; f[9] = cfg.moonG ?? 0.78; f[10] = cfg.moonB ?? 1.0; f[11] = cfg.moonIntensity ?? 0.45;
    // 3: vfZenith (rgb, w exposureScale)
    f[12] = cfg.zenithR ?? 0.008; f[13] = cfg.zenithG ?? 0.014; f[14] = cfg.zenithB ?? 0.032; f[15] = cfg.exposureScale ?? 1.0;
    // 4: vfHorizon (rgb, w hazeStrength)
    f[16] = cfg.horizonR ?? 0.045; f[17] = cfg.horizonG ?? 0.058; f[18] = cfg.horizonB ?? 0.095; f[19] = cfg.hazeStrength ?? 0.45;
    // 5: vfGlowDirection (xyz, w spread)
    f[20] = cfg.glowDirX ?? 0; f[21] = cfg.glowDirY ?? 0.05; f[22] = cfg.glowDirZ ?? 1; f[23] = cfg.glowSpread ?? 3.5;
    // 6: vfGlowRadiance (rgb, w intensity)
    f[24] = cfg.glowR ?? 0.25; f[25] = cfg.glowG ?? 0.14; f[26] = cfg.glowB ?? 0.08; f[27] = cfg.glowIntensity ?? 0.35;
    // 7: vfRayleigh (rgb 1/m, w scaleHeight)
    f[28] = cfg.rayleighR ?? 5.8e-6; f[29] = cfg.rayleighG ?? 13.5e-6; f[30] = cfg.rayleighB ?? 33.1e-6; f[31] = cfg.rayleighH ?? 8000;
    // 8: vfMie (rgb 1/m, w asymmetry g)
    f[32] = cfg.mieR ?? 3.2e-5; f[33] = cfg.mieG ?? 3.8e-5; f[34] = cfg.mieB ?? 5.2e-5; f[35] = cfg.mieG ?? 0.6;
    // 9: vfFog (baseHeight, scaleHeight, density, mistStrength)
    f[36] = cfg.fogBaseY ?? 0; f[37] = cfg.fogScaleH ?? 55; f[38] = cfg.fogDensity ?? 0.00045; f[39] = cfg.mistStrength ?? 0.45;
    // 10: vfWeather (wetness, rain, cloudCover, wind)
    f[40] = cfg.wetness ?? 0.35; f[41] = cfg.rain ?? 0.0; f[42] = cfg.cloudCover ?? 0.25; f[43] = cfg.wind ?? 0.2;
    // 11: vfViewport (originXY, sizeXY)
    f[44] = cfg.viewportX ?? 0; f[45] = cfg.viewportY ?? 0; f[46] = cfg.viewportW ?? 1920; f[47] = cfg.viewportH ?? 1080;
    // 12: vfGrid (tilesX, tilesY, slices, clusterLimit)
    f[48] = cfg.tilesX ?? this.tilesX; f[49] = cfg.tilesY ?? this.tilesY;
    f[50] = cfg.slices ?? this.slices; f[51] = cfg.clusterLimit ?? this.clusterLimit;
    // 13: vfDepth (logScale, logBias, localReach, activeLights)
    f[52] = cfg.depthScale ?? 1.0; f[53] = cfg.depthBias ?? 0.0;
    f[54] = cfg.localReach ?? 220; f[55] = cfg.activeLights ?? this.activeCount;
    // 14: vfAmbientUp (rgb, w intensity)
    f[56] = cfg.ambUpR ?? 0.09; f[57] = cfg.ambUpG ?? 0.13; f[58] = cfg.ambUpB ?? 0.22; f[59] = cfg.ambUpIntensity ?? 0.75;
    // 15: vfAmbientDown (rgb, w intensity)
    f[60] = cfg.ambDnR ?? 0.05; f[61] = cfg.ambDnG ?? 0.05; f[62] = cfg.ambDnB ?? 0.06; f[63] = cfg.ambDnIntensity ?? 0.55;
    this.tilesX = f[48];
    this.tilesY = f[49];
    this.slices = f[50];
    this.clusterLimit = f[51];
    this.activeCount = f[55];
    return f;
  }
}
