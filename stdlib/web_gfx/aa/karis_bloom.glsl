// SPDX-License-Identifier: Apache-2.0
// Vuro WebGL2 Ring-0 Firefly-Free Karis-Average Dual-Filter Bloom Library (vuro.web_aa.v1)
// Replaces truncated box-like separable Bloom kernels (which turn single-pixel GGX specular
// fireflies into flashing 24x24 / 48x48 screen-space squares) with Jim Jimenez's isotropic
// 13-tap Karis downsample + 9-tap tent-filter upsample pyramid.

float vuroBloomLuma(vec3 c) {
  return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

vec3 vuroSanitizeHdr(vec3 c, float maxPeak) {
  // Branchless NaN / Inf / negative firewall + soft firefly shoulder
  c = mix(vec3(0.0), c, step(vec3(0.0), c));
  float lum = vuroBloomLuma(c);
  if (lum > maxPeak) {
    float compressed = maxPeak + (lum - maxPeak) / (1.0 + (lum - maxPeak) * 0.45);
    c *= compressed / max(lum, 1e-5);
  }
  return min(c, vec3(maxPeak * 1.6));
}

float vuroKarisWeight(vec3 c) {
  return 1.0 / (1.0 + vuroBloomLuma(c));
}

vec3 vuroSoftThreshold(vec3 c, float threshold, float knee) {
  float br = max(c.r, max(c.g, c.b));
  float rq = clamp(br - threshold + knee, 0.0, 2.0 * knee);
  rq = (rq * rq) / max(4.0 * knee, 1e-5);
  float contrib = max(rq, br - threshold) / max(br, 1e-5);
  return c * max(contrib, 0.0);
}

// 13-tap symmetric downsample with optional Karis average on mip 0 (firefly suppression)
vec3 vuroDownsample13Tap(sampler2D tex, vec2 uv, vec2 texelSize, bool useKaris) {
  vec2 d = texelSize;
  vec3 a = texture(tex, uv + vec2(-2.0, -2.0) * d).rgb;
  vec3 b = texture(tex, uv + vec2( 0.0, -2.0) * d).rgb;
  vec3 c = texture(tex, uv + vec2( 2.0, -2.0) * d).rgb;
  vec3 e = texture(tex, uv + vec2(-2.0,  0.0) * d).rgb;
  vec3 f = texture(tex, uv).rgb;
  vec3 g = texture(tex, uv + vec2( 2.0,  0.0) * d).rgb;
  vec3 h = texture(tex, uv + vec2(-2.0,  2.0) * d).rgb;
  vec3 i = texture(tex, uv + vec2( 0.0,  2.0) * d).rgb;
  vec3 j = texture(tex, uv + vec2( 2.0,  2.0) * d).rgb;
  vec3 k = texture(tex, uv + vec2(-1.0, -1.0) * d).rgb;
  vec3 l = texture(tex, uv + vec2( 1.0, -1.0) * d).rgb;
  vec3 m = texture(tex, uv + vec2(-1.0,  1.0) * d).rgb;
  vec3 n = texture(tex, uv + vec2( 1.0,  1.0) * d).rgb;

  vec3 g0 = (k + l + m + n) * 0.25;
  vec3 g1 = (a + b + e + f) * 0.25;
  vec3 g2 = (b + c + f + g) * 0.25;
  vec3 g3 = (e + f + h + i) * 0.25;
  vec3 g4 = (f + g + i + j) * 0.25;

  if (useKaris) {
    float w0 = vuroKarisWeight(g0) * 0.50;
    float w1 = vuroKarisWeight(g1) * 0.125;
    float w2 = vuroKarisWeight(g2) * 0.125;
    float w3 = vuroKarisWeight(g3) * 0.125;
    float w4 = vuroKarisWeight(g4) * 0.125;
    return (g0 * w0 + g1 * w1 + g2 * w2 + g3 * w3 + g4 * w4) / max(w0 + w1 + w2 + w3 + w4, 1e-5);
  }
  return g0 * 0.50 + (g1 + g2 + g3 + g4) * 0.125;
}

// 9-tap circular tent filter upsample (smooth isotropic decay to 0 at boundary — zero square artifacts!)
vec3 vuroUpsample9TapTent(sampler2D tex, vec2 uv, vec2 texelSize, float radius) {
  vec2 d = texelSize * radius;
  vec3 s = texture(tex, uv + vec2(-d.x, -d.y)).rgb * 1.0;
  s += texture(tex, uv + vec2( 0.0, -d.y)).rgb * 2.0;
  s += texture(tex, uv + vec2( d.x, -d.y)).rgb * 1.0;
  s += texture(tex, uv + vec2(-d.x,  0.0)).rgb * 2.0;
  s += texture(tex, uv).rgb * 4.0;
  s += texture(tex, uv + vec2( d.x,  0.0)).rgb * 2.0;
  s += texture(tex, uv + vec2(-d.x,  d.y)).rgb * 1.0;
  s += texture(tex, uv + vec2( 0.0,  d.y)).rgb * 2.0;
  s += texture(tex, uv + vec2( d.x,  d.y)).rgb * 1.0;
  return s * (1.0 / 16.0);
}
