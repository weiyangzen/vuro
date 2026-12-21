// SPDX-License-Identifier: Apache-2.0
// Vuro real-time frame and clustered-light std140 UBO declarations (slots 4 and 5)
#ifndef VURO_FRAME_GLSL
#define VURO_FRAME_GLSL

const float VURO_PI = 3.14159265359;

layout(std140) uniform VuroFrame {
    vec4 vfCameraTime;     // xyz = camera world pos, w = timeSeconds
    vec4 vfMoonDirection;  // xyz = unit surface-to-moon dir, w = visibility
    vec4 vfMoonRadiance;   // rgb = linear moon color, w = intensity
    vec4 vfZenith;         // rgb = sky zenith RGB, w = exposureScale
    vec4 vfHorizon;        // rgb = sky horizon RGB, w = hazeStrength
    vec4 vfGlowDirection;  // xyz = directional sky glow dir, w = spread exponent
    vec4 vfGlowRadiance;   // rgb = directional glow RGB, w = intensity
    vec4 vfRayleigh;       // rgb = Rayleigh extinction (1/m), w = scaleHeight
    vec4 vfMie;            // rgb = Mie extinction (1/m), w = asymmetry g
    vec4 vfFog;            // x = baseHeight, y = scaleHeight, z = density, w = mistStrength
    vec4 vfWeather;        // x = wetness, y = rain, z = cloudCover, w = wind
    vec4 vfViewport;       // xy = viewport origin, zw = viewport dimensions
    vec4 vfGrid;           // x = tilesX, y = tilesY, z = slices, w = clusterLimit
    vec4 vfDepth;          // x = logScale, y = logBias, z = localReach, w = activeLights
    vec4 vfAmbientUp;      // rgb = upper hemisphere RGB, w = intensity
    vec4 vfAmbientDown;    // rgb = lower hemisphere RGB, w = intensity
};

struct VuroLight {
    vec4 positionRange;    // xyz = camera-relative position, w = range
    vec4 directionOuter;   // xyz = unit emission dir, w = cosOuter
    vec4 radianceInner;    // rgb = linear RGB * intensity * blink, w = cosInner
    vec4 axisHalfU;        // xyz = unit axis U, w = halfU
    vec4 shapeMeta;        // x = halfV, y = radius, z = kind, w = packed meta
};

layout(std140) uniform VuroLights {
    VuroLight vuroLights[128];
};

#endif
