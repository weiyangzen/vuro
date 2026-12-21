// SPDX-License-Identifier: Apache-2.0
// Shadow visibility helper and rotated Poisson PCF kernel
#ifndef VURO_SHADOWS_GLSL
#define VURO_SHADOWS_GLSL

const vec2 VURO_PCF_TAPS[9] = vec2[9](
    vec2(0.0, 0.0),
    vec2(-0.707, -0.707), vec2(0.707, -0.707),
    vec2(-0.707,  0.707), vec2(0.707,  0.707),
    vec2(-1.0, 0.0), vec2(1.0, 0.0),
    vec2(0.0, -1.0), vec2(0.0, 1.0)
);

float vuroShadowPCF(sampler2D shadowMap, vec3 projCoord, vec2 texelSize, float bias, int taps) {
    if (projCoord.z > 1.0 || projCoord.x < 0.0 || projCoord.x > 1.0 || projCoord.y < 0.0 || projCoord.y > 1.0) {
        return 1.0;
    }
    float ang = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453) * 6.2831853;
    float cs = cos(ang), sn = sin(ang);
    mat2 rot = mat2(cs, -sn, sn, cs);
    float vis = 0.0;
    int n = clamp(taps, 1, 9);
    for (int i = 0; i < 9; ++i) {
        if (i >= n) break;
        vec2 off = (rot * VURO_PCF_TAPS[i]) * texelSize * 1.4;
        float d = texture(shadowMap, projCoord.xy + off).r;
        vis += (projCoord.z - bias <= d) ? 1.0 : 0.0;
    }
    return vis / float(n);
}

#endif
