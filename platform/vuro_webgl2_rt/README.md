# VUROGL2 v1

Encode directly into caller-owned memory with `Encoder::new`, `push`, and
`finish`. Pass the finished byte length to the executor. The encoder checks
resources and capacities as commands are appended. Use `validate_memory`
for the signed contents of indirect draw arrays. The ESM executor preflights
the complete stream and all ranges before GL submission.

The 20-byte header contains ASCII `VUROGL2\0`, version 1, total bytes
including header, and command count. Every numeric field is a little-endian
u32. Opcodes are followed by these fixed-width payloads.

| Opcode | Payload |
| --- | --- |
| 1 UPLOAD_SOA_RANGE | buffer, destination byte offset, memory byte offset, bytes |
| 2 UPDATE_UBO | buffer, indexed binding, destination byte offset, memory byte offset, bytes |
| 3 BIND_PIPELINE | pipeline |
| 4 DRAW_INSTANCED | mode, first, count, instances |
| 5 MULTI_DRAW_ELEMENTS | mode, index type, counts pointer, offsets pointer, draw count |
| 6 RUN_TRANSFORM_FEEDBACK | feedback object, first point, count |
| 7 FENCE_PACE | empty, final command only |

Use WebGL enum numbers for modes and index types. Pointers are byte offsets.
Counts and offsets point to aligned i32 arrays. Upload sizes and draw batch
sizes must be positive. UBO transfers are word aligned.

```js
import { VuroWebGL2Executor } from './vuro_webgl2_executor.mjs';
const executor = new VuroWebGL2Executor(gl, wasm.memory, {
  buffers: [{ buffer: vbo, bytes: capacity }, { buffer: ubo, bytes: 64 }],
  pipelines: [{ program, vao, indexBytes: indexCapacity }],
  feedbacks: [feedback],
});
const submitted = executor.executeThree(streamOffset, streamBytes);
```

The host supplies dedicated preconfigured VAOs, feedback objects with
output buffers, and programs. Set indexBytes for indexed range validation.
Pipeline IDs and buffer IDs index the corresponding arrays from zero.
The host manages textures, framebuffers and blend/depth state. Transform
feedback uses POINTS and rasterizer discard. Keep source and destination
buffers distinct. Do not enter the guard with active transform feedback.

Use `executeThree` on a renderer-owned WebGL2 context. It restores program,
VAO, array and uniform bindings (including indexed ranges), transform
feedback object, and discard state in a finally block. For exclusively
owned contexts use `execute` and call `invalidate()` after external GL
changes. Commands must remain immutable during synchronous execution.
Append FENCE_PACE to every paced frame. A false return skips the entire
frame when two fences are pending. Dispose the executor before replacing
the context. GL resource destruction belongs to the host.
