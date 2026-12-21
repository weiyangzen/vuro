// SPDX-License-Identifier: Apache-2.0
// Ring-0 ordered 4x4 Bayer screen-space dithered LOD crossfade (zero texture fetch, WebGL2 GLSL ES 3.00).

float vuroBayerDither4x4(ivec2 px) {
  int x = px.x & 3;
  int y = px.y & 3;
  int idx = (y << 2) | x;
  // Classic 4x4 ordered Bayer matrix in [0.5/16 .. 15.5/16]
  int m = 0;
  if (idx == 0) m = 0;   else if (idx == 1) m = 8;  else if (idx == 2) m = 2;  else if (idx == 3) m = 10;
  else if (idx == 4) m = 12; else if (idx == 5) m = 4; else if (idx == 6) m = 14; else if (idx == 7) m = 6;
  else if (idx == 8) m = 3;  else if (idx == 9) m = 11; else if (idx == 10) m = 1; else if (idx == 11) m = 9;
  else if (idx == 12) m = 15; else if (idx == 13) m = 7; else if (idx == 14) m = 13; else m = 5;
  return (float(m) + 0.5) * 0.0625;
}

bool vuroBayerKeep(float coverage, ivec2 px) {
  if (coverage >= 0.995) return true;
  if (coverage <= 0.005) return false;
  return coverage >= vuroBayerDither4x4(px);
}
