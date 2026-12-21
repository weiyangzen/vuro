// SPDX-License-Identifier: Apache-2.0
// Physically based isotropic GGX and wet-surface anisotropic GGX BRDFs
#ifndef VURO_BRDF_GLSL
#define VURO_BRDF_GLSL

float vuroGGX(float NoH, float alpha) {
    float a2 = alpha * alpha;
    float q = NoH * NoH * (a2 - 1.0) + 1.0;
    return a2 / max(VURO_PI * q * q, 1e-8);
}

float vuroSmithVis(float NoV, float NoL, float alpha) {
    float a2 = alpha * alpha;
    float gv = NoL * sqrt(NoV * NoV * (1.0 - a2) + a2);
    float gl = NoV * sqrt(NoL * NoL * (1.0 - a2) + a2);
    return 0.5 / max(gv + gl, 1e-5);
}

vec3 vuroFresnel(vec3 F0, float fTerm) {
    return F0 + (vec3(1.0) - F0) * fTerm;
}

vec3 vuroDirectBRDF(
    vec3 albedo, float metallic, float roughness,
    vec3 N, vec3 V, vec3 L, vec3 incoming, float fresnel5
) {
    float NoL = max(dot(N, L), 0.0);
    if (NoL <= 0.0) return vec3(0.0);
    float NoV = max(dot(N, V), 0.001);
    vec3 H = normalize(V + L);
    float NoH = max(dot(N, H), 0.0);
    float alpha = max(roughness * roughness, 0.0025);
    vec3 F0 = mix(vec3(0.04), albedo, metallic);
    vec3 F = vuroFresnel(F0, fresnel5);
    vec3 spec = vuroGGX(NoH, alpha) * vuroSmithVis(NoV, NoL, alpha) * F;
    vec3 diff = (vec3(1.0) - F) * (1.0 - metallic) * albedo / VURO_PI;
    return (diff + spec) * incoming * NoL;
}

float vuroAnisoGGX(vec3 H, vec3 N, vec3 T, vec3 B, float at, float ab) {
    float x = dot(H, T) / max(at, 0.005);
    float y = dot(H, B) / max(ab, 0.005);
    float z = dot(H, N);
    float q = x * x + y * y + z * z;
    return 1.0 / max(VURO_PI * at * ab * q * q, 1e-7);
}

float vuroAnisoLambda(vec3 W, vec3 N, vec3 T, vec3 B, float at, float ab) {
    float NoW = max(dot(W, N), 0.001);
    float tx = at * dot(W, T);
    float by = ab * dot(W, B);
    return 0.5 * (sqrt(1.0 + (tx * tx + by * by) / (NoW * NoW)) - 1.0);
}

// Elongated specular highlight for wet anisotropic surfaces (dielectric film F0 = 0.0204)
vec3 vuroAnisoDirectBRDF(
    vec3 albedo, float roughness, float wetness,
    vec3 N, vec3 T, vec3 B, vec3 V, vec3 L, vec3 incoming, float fresnel5
) {
    float NoL = max(dot(N, L), 0.0);
    if (NoL <= 0.0) return vec3(0.0);
    float NoV = max(dot(N, V), 0.001);
    vec3 H = normalize(V + L);
    float at = mix(max(roughness * roughness, 0.06), 0.15, wetness);
    float ab = mix(max(roughness * roughness, 0.06), 0.042, wetness);
    float D = vuroAnisoGGX(H, N, T, B, at, ab);
    float G = 1.0 / (1.0 + vuroAnisoLambda(V, N, T, B, at, ab) + vuroAnisoLambda(L, N, T, B, at, ab));
    vec3 F = vuroFresnel(vec3(mix(0.04, 0.0204, wetness)), fresnel5);
    vec3 spec = (D * G / max(4.0 * NoV * NoL, 1e-4)) * F;
    vec3 diff = (vec3(1.0) - F) * albedo / VURO_PI;
    return (diff + spec * mix(1.0, 1.45, wetness)) * incoming * NoL;
}

#endif
