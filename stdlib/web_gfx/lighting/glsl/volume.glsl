// SPDX-License-Identifier: Apache-2.0
// Analytic light-cone scattering helper using Vuro-compiled Henyey-Greenstein phase
#ifndef VURO_VOLUME_GLSL
#define VURO_VOLUME_GLSL

vec3 vuroVolumeScatter(VuroLight lt, vec3 rayOrigin, vec3 rayDir, float tNear, float tFar, float g, int steps) {
    if (tFar <= tNear) return vec3(0.0);
    int n = clamp(steps, 1, 12);
    float dt = (tFar - tNear) / float(n);
    vec3 acc = vec3(0.0);
    float range = lt.positionRange.w;
    float invRange2 = 1.0 / max(range * range, 0.01);
    vec3 C = lt.positionRange.xyz;
    vec3 D = lt.directionOuter.xyz;
    float radius2 = lt.shapeMeta.y * lt.shapeMeta.y;
    for (int i = 0; i < 12; ++i) {
        if (i >= n) break;
        float t = tNear + (float(i) + 0.5) * dt;
        vec3 P = rayOrigin + rayDir * t;
        vec3 toL = C - P;
        float d2 = dot(toL, toL);
        if (d2 * invRange2 >= 1.0) continue;
        vec3 L = toL * inversesqrt(max(d2, 1e-6));
        float cosTheta = dot(-L, D);
        vec4 ev = vuroLightEval(d2, invRange2, cosTheta, lt.directionOuter.w, lt.radianceInner.w, radius2, 0.5);
        float mu = dot(rayDir, -L);
        vec4 at = vuroAtmoEval(mu, g, 0.0, 0.0, t, 0.0, 100.0, 120.0, 65.0);
        acc += lt.radianceInner.rgb * ev.w * at.y * dt;
    }
    return acc;
}

#endif
