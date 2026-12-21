# vuro-web

Build from this directory using the native stable Rust toolchain.

```sh
RUSTFLAGS="-D warnings" cargo build --release --locked --offline
target/release/vuro-web build examples/wave.vuro \
  --interface examples/wave.web.json \
  --target wasm32-simd128,wasm32-scalar,glsl300 --out-dir target/wave1
```

Select any nonempty subset of the three targets. Output paths are relative
to the chosen directory. The compiler publishes `manifest.json` last. It
lists SHA-256 digests, byte lengths, ordered Wasm parameters and program
stems. Only consume artifacts listed in this manifest. Each program has
a `.bindings.json` file describing its VAO, VBOs, UBO, samplers and
transform-feedback buffers. The generated executor is a standalone ESM.

## Stage selection

Use a single `{"entry":"step","stage":"tf-map"}` object or a nonempty
`stages` array as shown in [the example](examples/wave.web.json).
Each entry names a pure Vuro function. The companion file supplies all
stage information. The v1.5 shader annotation is optional.

* `wasm-kernel` and `tf-map` select a row map. Both backends can consume
  the same map. A single explicit loop of the form
  `for i in 0..p.len() { p.x[i] += p.y[i] * dt; }` takes Slice or Table
  parameters and scalar uniforms. All buffers must have the same row
  count. Only inout columns can be written. The GLSL outputs contain
  the final values of written columns in declaration order within each
  type. A function returning a scalar or a flat struct is lifted over
  arrays. List its constant arguments in `uniforms`. For `tf-map`,
  `tfMode` may be `auto`, `separate`, or `interleaved`.
* `vertex` returns a Vec4 position or a struct with a four-float
  `position` field plus named varyings. List per-instance attributes
  in `instances`. Optional u32 `vertex_id` and `instance_id` parameters
  map to the builtins and can index vertex and instance tables.
* `fragment` takes the named varyings as parameters and returns four
  floats in RGBA order. List u32 texture handles in `samplers` and
  use `sample_r`, `sample_g`, `sample_b`, or `sample_a` with a handle
  and two f32 coordinates. Both graphics stages can declare `uniforms`.
  The CLI links one vertex/fragment pair per interface, or emits a
  standalone graphics stage if only one is present.

All binding lists are arrays of parameter names. Declare Vec2, Vec3,
Vec4 and column-major Mat4 as ordinary flat Vuro structs of f32 fields.
The scalar subset supports f32 arithmetic, wrapping i32/u32 arithmetic
and bit operations, comparisons, selects, row-local assignments, and
nonrecursive scalar helpers. Math calls are `sqrt`, `abs`, `min`, `max`,
`floor`, `ceil`, `clamp`, `sin`, `cos`, `atan2` and `exp`. The compiler
registers their f32 signatures. Unsupported control flow, cross-row
indexing, allocations, external calls and unsafe contracts are rejected.
Use finite, defined GLSL inputs when comparing GPU and CPU results.

See [Wasm ABI](../vuro_wasm_simd_opt/README.md) and
[command ABI](../vuro_webgl2_rt/README.md). The live verification uses
Node 22 and headless Chrome for Testing over its DevTools pipe.
Set `CHROMIUM_BIN` to choose another Chromium executable with ANGLE Metal.
