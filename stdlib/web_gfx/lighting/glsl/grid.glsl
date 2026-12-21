// SPDX-License-Identifier: Apache-2.0
// Screen-space XY x logarithmic-Z RGBA8UI cluster grid lookup
#ifndef VURO_GRID_GLSL
#define VURO_GRID_GLSL

uniform highp usampler2D uVuroLightGrid;

ivec2 vuroClusterAddress(float viewZ) {
    vec2 uv = (gl_FragCoord.xy - vfViewport.xy) / max(vfViewport.zw, vec2(1.0));
    ivec2 tiles = ivec2(vfGrid.xy);
    int slices = int(vfGrid.z);
    ivec2 tile = clamp(ivec2(floor(uv * vfGrid.xy)), ivec2(0), max(tiles - ivec2(1), ivec2(0)));
    int slice = clamp(int(floor(log2(max(viewZ, 1.0)) * vfDepth.x + vfDepth.y)), 0, max(slices - 1, 0));
    return ivec2(tile.x * 2, tile.y + slice * tiles.y);
}

#endif
