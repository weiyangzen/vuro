# Wasm map ABI v1

`emit(&kernel, Target::Simd128)` and `Target::Scalar` return standalone,
zero-import modules. Instantiate with `new WebAssembly.Instance(module)`.
Both variants expose the same functions and argument order in `abi_json()`.
All pointers are byte offsets into exported `memory`. All words are little
endian. Counts are numbers of rows. Invalid ranges trap before row writes.

* For a source loop, pass each source parameter in order. Use an i32 pointer
  to a Slice header `[dataPtr, len]` or a Table header
  `[len, capacity, colPtr0, colPtr1, ...]`. Columns follow the frontend's
  flattened field order. All participating buffers share the domain length.
  Written columns are updated in place. Keep storage disjoint from headers,
  and use distinct column allocations whenever either column is written.
* A pure row-returning function becomes `entry(count, ...inputs, ...outputs)`.
  Each input or output component is one contiguous i32, u32 or f32 array
  addressed by an i32 pointer. Boolean results use u32 zero or one.
  Uniforms are direct scalar parameters in both conventions. Struct
  components follow declaration order. The entry returns void.
* Allocate with `vuro_alloc(bytes)` or `vuro_alloc_zero(bytes)`. Addresses
  are aligned to 16 bytes. Pages grow to a 1 GiB limit. Refresh typed
  views whenever memory grows. The low 16 KiB are reserved for metadata.
  The host owns and must preserve this prefix.
* Save an opaque token from `vuro_heap_mark()` and pass it once to
  `vuro_heap_rewind(token)` in reverse order. Tokens expire on rewind.
  Nesting depth is limited to 2048. Reinstantiate after 2^32−1 marks.
  Rewinding returns the bump pointer (`vuro_heap_top()`) to its saved
  position. Pages are reused. Bulk operations are
  `vuro_memory_copy(dst,src,bytes)` and `vuro_memory_fill(dst,byte,bytes)`.
* `vuro_compact(flags,src,dst,count) -> countWritten` selects the 32-bit
  records with nonzero u32 flags in stable order. Destination capacity is
  count words. In-place compaction is supported. For multiple columns call
  once per column with the same, unmodified flag buffer.

The compiler uses explicit four-lane SIMD, followed by a scalar tail.
Native math is lane-wise. Non-native transcendental functions call internal
scalar helpers per lane with f64 range reduction. The release test checks
exact binary32 results for native operations and allows at most 2 ULP for
transcendentals, treating two NaNs as equivalent.
