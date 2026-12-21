// SPDX-License-Identifier: Apache-2.0
// Vuro WebGL2 Ring-0 Geometric Specular-AA & NaN-Safe Utilities (vuro.web_aa.v1)
#ifndef VURO_SPECULAR_AA_GLSL
#define VURO_SPECULAR_AA_GLSL

// Safe normal normalization preventing 0-length degenerate mesh normals from emitting NaN into HalfFloat HDR Bloom.
vec3 vuroSafeNormalize(vec3 v) {
    float len2 = dot(v, v);
    return len2 > 1e-10 ? v * inversesqrt(len2) : vec3(0.0, 1.0, 0.0);
}

// Tokuyoshi & Kaplanyan (2021) isotropic geometric + normal-map specular AA.
// Filters screen-space normal variance into perceptual roughness to eliminate glossy/puddle sparkle aliasing.
float vuroTokuyoshiSpecularAA(vec3 normalW, float roughness, float variance, float threshold) {
    vec3 n = vuroSafeNormalize(normalW);
    vec3 du = dFdx(n);
    vec3 dv = dFdy(n);
    float normalVarSq = min(dot(du, du) + dot(dv, dv), 8.0);
    float r = clamp(roughness, 0.02, 1.0);
    float kr = min(2.0 * max(variance, 0.0) * normalVarSq, clamp(threshold, 0.0, 0.5));
    return sqrt(clamp(r * r + kr, 0.0004, 1.0));
}

#endif
