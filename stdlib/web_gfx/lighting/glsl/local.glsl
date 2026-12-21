// SPDX-License-Identifier: Apache-2.0
// Clustered local light evaluation (Point, Spot, Tube, Rectangle, projected beam)
#ifndef VURO_LOCAL_GLSL
#define VURO_LOCAL_GLSL

float vuroProjectedBeam(vec3 P, vec3 C, vec3 D, vec3 U) {
    vec3 delta = P - C;
    float z = dot(delta, D);
    if (z <= 0.05) return 0.0;
    vec3 R = normalize(cross(D, U));
    vec3 up = cross(R, D);
    float x = dot(delta, R);
    float y = dot(delta, up);
    // Horizontal half-angle ~22 deg (tan ~0.404), vertical half-angle ~7 deg (tan ~0.123)
    vec2 q = vec2(x / max(z * 0.404, 0.001), y / max(z * 0.123, 0.001));
    float spread = 1.0 - smoothstep(0.65, 1.0, abs(q.x));
    float cutoff = 1.0 - smoothstep(-0.08, 0.06, q.y);
    float core = exp(-2.2 * dot(q * vec2(0.8, 1.35), q * vec2(0.8, 1.35)));
    return spread * cutoff * (0.35 + 0.65 * core);
}

// Compute incoming radiance and unit L from one VuroLight at camera-relative point P
bool vuroSampleLight(VuroLight lt, vec3 P, vec3 V, out vec3 L, out vec3 incoming, out float fresnel5, out float roughBoost) {
    float range = lt.positionRange.w;
    if (range <= 0.0) return false;
    int kind = int(lt.shapeMeta.z + 0.5);
    vec3 C = lt.positionRange.xyz;
    vec3 D = lt.directionOuter.xyz;
    vec3 U = lt.axisHalfU.xyz;
    float halfU = lt.axisHalfU.w;
    float halfV = lt.shapeMeta.x;
    float radius = lt.shapeMeta.y;
    int meta = int(lt.shapeMeta.w + 0.5);

    vec3 Q = C;
    if (kind == 2) {
        // Tube closest representative point
        Q = C + U * clamp(dot(P - C, U), -halfU, halfU);
    } else if (kind == 3) {
        // Rectangle closest representative point
        vec3 B = normalize(cross(D, U));
        vec3 d = P - C;
        Q = C + U * clamp(dot(d, U), -halfU, halfU) + B * clamp(dot(d, B), -halfV, halfV);
    }

    vec3 toLight = Q - P;
    float d2 = dot(toLight, toLight);
    float invRange2 = 1.0 / max(range * range, 0.01);
    if (d2 * invRange2 >= 1.0) return false;

    float invDist = inversesqrt(max(d2, 1e-6));
    L = toLight * invDist;
    vec3 H = normalize(V + L);
    float voh = max(dot(V, H), 0.0);
    float cosTheta = dot(-L, D);

    // Invoke Vuro-compiled numerical primitive (atten, spot, fresnel5, combined)
    vec4 ev = vuroLightEval(d2, invRange2, cosTheta, lt.directionOuter.w, lt.radianceInner.w, radius * radius, voh);
    fresnel5 = ev.z;
    float atten = (kind == 1) ? ev.w : ev.x;

    if (kind == 3 && (meta & 64) == 0) {
        atten *= max(cosTheta, 0.0);
    }
    if ((meta & 32) != 0) {
        atten *= vuroProjectedBeam(P, C, D, U);
    }
    if (atten <= 1e-5) return false;

    incoming = lt.radianceInner.rgb * atten;
    float dist = d2 * invDist;
    roughBoost = radius / (dist + radius + 0.05);
    return true;
}

vec3 vuroEvaluateCluster(
    vec3 albedo, float metallic, float roughness,
    vec3 P, vec3 N, vec3 V, float viewZ, int receiverBit
) {
    if (vfDepth.w < 0.5 || viewZ > vfDepth.z) return vec3(0.0);
    ivec2 addr = vuroClusterAddress(viewZ);
    uvec4 a = texelFetch(uVuroLightGrid, addr, 0);
    uvec4 b = texelFetch(uVuroLightGrid, addr + ivec2(1, 0), 0);
    int limit = int(vfGrid.w + 0.5);
    vec3 sum = vec3(0.0);
    for (int i = 0; i < 8; ++i) {
        if (i >= limit) break;
        uint id = (i < 4) ? a[i] : b[i - 4];
        if (id == 255u) break;
        VuroLight lt = vuroLights[int(id)];
        int meta = int(lt.shapeMeta.w + 0.5);
        if (((meta >> 8) & receiverBit) == 0) continue;
        vec3 L, inc;
        float f5, rb;
        if (vuroSampleLight(lt, P, V, L, inc, f5, rb)) {
            float rEff = clamp(sqrt(roughness * roughness + rb * rb), 0.04, 1.0);
            sum += vuroDirectBRDF(albedo, metallic, rEff, N, V, L, inc, f5);
        }
    }
    return sum;
}

vec3 vuroEvaluateClusterAniso(
    vec3 albedo, float roughness, float wetness,
    vec3 P, vec3 N, vec3 T, vec3 B, vec3 V, float viewZ, int receiverBit
) {
    if (vfDepth.w < 0.5 || viewZ > vfDepth.z) return vec3(0.0);
    ivec2 addr = vuroClusterAddress(viewZ);
    uvec4 a = texelFetch(uVuroLightGrid, addr, 0);
    uvec4 b = texelFetch(uVuroLightGrid, addr + ivec2(1, 0), 0);
    int limit = int(vfGrid.w + 0.5);
    vec3 sum = vec3(0.0);
    for (int i = 0; i < 8; ++i) {
        if (i >= limit) break;
        uint id = (i < 4) ? a[i] : b[i - 4];
        if (id == 255u) break;
        VuroLight lt = vuroLights[int(id)];
        int meta = int(lt.shapeMeta.w + 0.5);
        if (((meta >> 8) & receiverBit) == 0) continue;
        vec3 L, inc;
        float f5, rb;
        if (vuroSampleLight(lt, P, V, L, inc, f5, rb)) {
            float rEff = clamp(sqrt(roughness * roughness + rb * rb), 0.04, 1.0);
            sum += vuroAnisoDirectBRDF(albedo, rEff, wetness, N, T, B, V, L, inc, f5);
        }
    }
    return sum;
}

#endif
