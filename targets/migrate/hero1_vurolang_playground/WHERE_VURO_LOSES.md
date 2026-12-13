<!-- SPDX-License-Identifier: Apache-2.0 -->
# Where Vuro v1.5 Loses Today (Upfront Engineering Disclosure)

Vuro v1.5 is a focused data-oriented kernel, WebAssembly, and WebGPU shader language with `<15 ms` linear-interval static bounds/lease/purity proofs and a `<1.5 MiB` gzipped self-hosted browser compiler. It is **not** a universal replacement for TypeScript, Rust, or CUDA/Triton.

If your workload falls into any row below, **do not migrate it to Vuro v1.5** — keep the right tool for the job:

| Workload / Scenario | Where Vuro v1.5 Loses | Recommended Tool Today | Measured / Architectural Reason |
| :--- | :--- | :--- | :--- |
| **Sub-1 KB FFI / tiny hot helpers** | FFI / JS-to-Wasm / N-API call boundary overhead exceeds compute time for payloads `< 1 KB` or single-call arithmetic | **Stay in JavaScript / TypeScript** | Crossing JS -> Wasm or JS -> N-API costs tens to hundreds of nanoseconds; V8 TurboFan and JSC FTL inline small JS functions directly. Break-even starts around `>= 8 KB` contiguous buffers or multi-step inner loops. |
| **Full dynamic JS / DOM / React web apps** | Vuro has no dynamic prototypes, `eval`, `Proxy`, JSX, DOM bindings, or GC object graph | **Stay in TypeScript / React / Svelte** | Use Vuro strictly for hot numeric/byte/SoA kernels (`vuro profile` + `vuro adapt`) embedded via zero-copy `TypedArray`/`Buffer`, never for UI state machines or DOM glue. |
| **Massive `crates.io` / `npm` ecosystem apps** | Vuro v1.5 has a tiny Ring-0 standard library and no Cargo/npm package ecosystem | **Stay in Rust / Node.js / Go** | Databases, gRPC, OpenTelemetry, ORMs, PDF/image codecs, and cloud SDKs are battle-tested in Rust and Node.js. Rewriting them in Vuro would lose years of library maturity. |
| **Peak LLVM SIMD / register-allocated CPU loops** | Vuro's zero-LLVM direct Wasm32 emitter compiles in `< 1 ms` inside the browser, so it does not run LLVM's full polyhedral/SIMD optimization passes (`opt-level=3` + `wasm-opt`) | **Use stripped `no_std` Rust (Wasm32) or Vuro `--target native --opt O3` (C11)** | Hand-tuned `no_std` Rust (`opt-level="z"`, LTO) can produce equally small or smaller Wasm32 binaries and tighter LLVM-scheduled scalar/SIMD Wasm loops when offline compile time (`200–800 ms`) and server-only compilation are acceptable. |
| **Complex GEMM / FlashAttention / Tensor Core ML** | Vuro `@shader(workgroup = N)` lowers to portable WebGPU WGSL without warp-level matrix-multiply (`wmma`/`mma.sync`), shared-memory bank-conflict scheduling, or autotuned tile graphs | **Use Triton / CUDA C++ / CuTe** | WGSL cannot express hardware Tensor Core instructions, async TMA copies, or vendor-specific warp shuffles required to approach peak H100/B200 FLOPs. |
| **Arbitrary recursive heap graphs & lock-free concurrency** | Vuro forbids recursive structs inside `Table<T>` (must use `Pool<T>` + `Handle<T>`) and restricts `SharedSlice<T>` to atomic ops | **Use Rust / C++20** | General pointer-chasing graphs, custom lock-free hazard pointers, and arbitrary aliasing patterns belong in Rust or C++. |

## Where Vuro v1.5 Actually Wins (And How to Verify It Yourself)

1. **Client-side `<1.5 MiB` gzipped browser compiler (`~273 KiB` gzip-9)**: Compiles editable `.vuro` Auto-SoA code directly into `~2.7 KB` executable `.wasm` + validated WebGPU `@compute` `.wgsl` + `.d.ts` + linear bounds proofs in **`< 5 ms` inside the browser** with zero server round-trip and zero LLVM download.
2. **One Auto-SoA source -> bit-exact Native C11 + Wasm32 + WebGPU WGSL**: `Table<Particle>` automatically splits nested structs into contiguous columnar arrays (`pos.x`, `pos.y`, ..., `mass`), elides statically proven `0 <= i < len` bounds checks (`0` runtime bounds checks in `integrate_particles`), and emits matching CPU & GPU code.
3. **`< 1 ms` static contract diagnostics with machine-applicable `fix_hint`**: Catches off-by-one `s[i + 1]` OOB, use-after-detach under `lease(buf)`, non-atomic `SharedSlice` writes, and transitive `effect(pure)` I/O leaks before codegen — classes that `tsc --strict` and ESLint miss statically.

Run `bash verify/repro_all_v33.sh` from the repository root to reproduce every byte size, compile latency, ABBA/BAAB timing, and bit-exact `CRC32` checksum live on your own machine.
