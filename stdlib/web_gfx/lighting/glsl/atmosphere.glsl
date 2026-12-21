// SPDX-License-Identifier: Apache-2.0
// Unified night sky radiance, Rayleigh/Mie aerial perspective and analytic valley height-fog
#ifndef VURO_ATMOSPHERE_GLSL
#define VURO_ATMOSPHERE_GLSL

vec3 vuroSkyRadiance(vec3 D) {
    float elev = smoothstep(-0.035, 0.68, D.y);
    vec3 sky = mix(vfHorizon.rgb, vfZenith.rgb, elev);
    float glow = pow(max(dot(D, vfGlowDirection.xyz), 0.0), max(vfGlowDirection.w, 1.0)) * exp(-7.0 * abs(D.y));
    sky += vfGlowRadiance.rgb * vfGlowRadiance.w * glow;
    float moonCos = max(dot(D, vfMoonDirection.xyz), 0.0);
    sky += vfMoonRadiance.rgb * vfMoonRadiance.w * vfMoonDirection.w * (pow(moonCos, 96.0) * 0.45 + pow(moonCos, 10.0) * 0.045);
    return sky;
}

vec3 vuroHemisphereAmbient(vec3 N) {
    float up = N.y * 0.5 + 0.5;
    return mix(vfAmbientDown.rgb * vfAmbientDown.w, vfAmbientUp.rgb * vfAmbientUp.w, up);
}

// Apply unified night aerial perspective & valley height-fog in scene-linear HDR.
// worldPos is absolute world position (metres); nearFogDensity matches road visibility curve.
vec3 vuroApplyAtmosphere(vec3 surfaceRadiance, vec3 worldPos, float nearFogDensity) {
    vec3 camPos = vfCameraTime.xyz;
    vec3 delta = worldPos - camPos;
    float dist = length(delta);
    if (dist < 0.01) return surfaceRadiance;
    vec3 rayDir = delta / dist;
    float mu = dot(rayDir, vfMoonDirection.xyz);

    // Invoke Vuro-compiled numerical atmosphere primitive:
    //   x = Rayleigh phase, y = HG Mie phase, z = analytic valley path integral, w = monotonic effective near distance
    vec4 at = vuroAtmoEval(
        mu, vfMie.w,
        camPos.y, worldPos.y, dist,
        vfFog.x, vfFog.y,
        120.0, 65.0
    );

    float tauNear = (nearFogDensity * at.w) * (nearFogDensity * at.w);
    vec3 tauAerial = (vfRayleigh.rgb + vfMie.rgb) * dist;
    float tauValley = vfFog.z * at.z;
    vec3 opticalDepth = vec3(tauNear + tauValley) + tauAerial;
    vec3 transmittance = exp(-clamp(opticalDepth, vec3(0.0), vec3(12.0)));

    vec3 moonScatter = vfMoonRadiance.rgb * vfMoonRadiance.w * vfMoonDirection.w *
        (vfRayleigh.rgb * at.x * 16.0 + vfMie.rgb * at.y * 28.0) * min(dist, 4000.0) * 0.00045;
    vec3 airLight = vuroSkyRadiance(rayDir) + moonScatter;
    // Slight warm/cool horizon haze modulation in valley mist
    airLight = mix(airLight, vfHorizon.rgb * (0.85 + 0.35 * vfHorizon.w), clamp(vfFog.w * (1.0 - exp(-tauValley)), 0.0, 0.55));
    return surfaceRadiance * transmittance + airLight * (vec3(1.0) - transmittance);
}

#endif
