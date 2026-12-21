# Vuro v1.6 Standard Library (`stdlib/`)

Official, zero-dependency standard library modules bundled in lockstep with **Vuro v1.6.0**.

> **License Exception (`Apache-2.0 OR MIT-0`)**: Per Section 3 of the root [LICENSE](../LICENSE), all modules under `stdlib/` (and all compiled outputs produced from them) are unconditionally dual-licensed under pure **`Apache-2.0 OR MIT-0`**, with zero flow-down restrictions on user applications, games, browsers, or commercial products.

## Layout

| Module | Contents | Targets |
|---|---|---|
| `stdlib/det/` | Deterministic PRNG (`mulberry32.vuro`), Castagnoli `CRC32C` (`crc32c.vuro`), `Q16.16` fixed-point math (`q16_16.vuro`) | `wasm`, `c11`, `native`, `napi`, `vrb` |
| `stdlib/web_runtime/` | Universal zero-dep mini-game & browser loader (`minigame_loader.mjs` — `WebAssembly` / `WXWebAssembly` / `TTWebAssembly` + SIMD128→Scalar fallback + `vuro_rt_v1` arena helpers) and WebGL2 command-stream executor (`webgl2_executor.mjs` — `VuroWebGL2Executor`, `HostStateGuard`, `ZeroIpcStateGuard`) | Browser, Node.js, Bun, WeChat, Douyin |
| `stdlib/web_gfx/instances/` | 100k-instance 4-tier hysteresis LOD classifier, stable affine packer, octahedral atlas | `wasm32-simd128`, `wasm32-scalar`, `glsl300` |
| `stdlib/web_gfx/lighting/` | Generic Clustered Forward+ lighting (`light_cull`, `light_eval`, `atmosphere`, GLSL ES 3.00 library) | `wasm32-simd128`, `wasm32-scalar`, `glsl300` |
| `stdlib/web_gfx/aa/` | Specular AA (`spec_aa.vuro`, `specular_aa.glsl`) and GLSL ES 3.00 Karis 13-tap firefly-free bloom (`karis_bloom.glsl`) | `wasm32-simd128`, `wasm32-scalar`, `glsl300` |
| `stdlib/web_gfx/geom/` | Batch `Mat4` vertex/normal transform (`mat4_xform.vuro`), normal/tangent geometry packer (`geom_pack.vuro`), Bayer LOD dither (`bayer_lod.glsl`) | `wasm32-simd128`, `wasm32-scalar`, `glsl300` |

## Quick Usage

```bash
# Compile deterministic fixed-point or PRNG kernel to Wasm32 + C11
vuro build stdlib/det/mulberry32.vuro --target wasm,c11 -o dist/

# Compile SIMD128 + Scalar batch Mat4 vertex transform with zero boilerplate
vuro build stdlib/web_gfx/geom/mat4_xform.vuro --target wasm32-simd128,wasm32-scalar -o dist/
```
