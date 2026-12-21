# Vuro — Verified Kernels & Safe Sandboxes for Native, Wasm, WebGPU & CUDA

> ### **Verify Upfront, Run Optimally.**
> Official site: **[vurolang.com](https://vurolang.com)** · AI Quick Reference: **[`docs/llms.txt`](docs/llms.txt)** (`3,985 B`)

**English** · [简体中文](README.zh-CN.md) · [日本語](README.ja.md)

[![License: Apache-2.0 + No Claude (Output: Apache-2.0 OR MIT-0)](https://img.shields.io/badge/License-Apache--2.0_%2B_No_Claude_(Output_MIT--0)-crimson.svg)](LICENSE)
[![Release: v1.6.0](https://img.shields.io/badge/Release-v1.6.0-blue.svg)](stdlib/README.md)
[![Compiler Ring-0: 0 External Crates](https://img.shields.io/badge/Compiler_Ring--0-0_External_Crates-informational.svg)](docs/open_seams/ring0_ring1_policy_v33.json)
[![Lean 4.34: 0 sorry](https://img.shields.io/badge/Lean_4.34-0_sorry_%C2%B7_78%2F78_b3elean-2ea44f.svg)](verify/waves/v3_3_stack_cert_report.md)
[![Diff Fuzz: 10,000/10,000 · 0 Mismatches](https://img.shields.io/badge/4--Way_Diff_Fuzz-10%2C000%2F10%2C000_%C2%B7_0_Mismatches-2ea44f.svg)](verify/gates/MIG-011.sh)
[![Mutation Kill: 20/20](https://img.shields.io/badge/Compiler_Mutation_Gate-20%2F20_(100%25)-2ea44f.svg)](verify/gates/PLT-030.sh)
[![llvm-cov: 90.74% Core / 87.47% Unified](https://img.shields.io/badge/llvm--cov-90.74%25_Core_%2F_87.47%25_Unified-2ea44f.svg)](verify/gates/MIG-011.sh)

> [!NOTE]
> **Release Erratum (`v1.4.0` / `v2.0.0`)**: Earlier tags `v1.4.0` and `v2.0.0` contained disconnected prototypes and synthetic placeholders. We preserved git history transparently and quarantined all 9 legacy prototypes in [`docs/RELEASE_ERRATUM_V14_V20.md`](docs/RELEASE_ERRATUM_V14_V20.md). Every number in this README is freshly measured from the unified **`Vuro v1.5` (`b3ehive v3.3.0`)** compiler stack on disk and reproducible with one command: `bash verify/repro_all_v33.sh`.

---

## What Vuro v1.6 Is

**Vuro v1.6** is an open-platform, **18-keyword** compiled language (`module`, `extern`, `struct`, `enum`, `fn`, `let`, `mut`, `inout`, `if`, `else`, `for`, `in`, `while`, `match`, `return`, `lease`, `effect`, `pre`) designed for **hot data-oriented kernels, zero-GC multi-tenant sandboxes, mini-games, and portable CPU/Wasm/GPU compute** — running natively on Node.js, Bun, standard browsers, WeChat/Douyin mini-game runtimes, macOS/Linux/Windows, WebGL2, WebGPU, and CUDA with zero proprietary runtime lock-in.

From **one `.vuro` source file**, the Ring-0 (`0` external crates) unified compiler checks linear bounds, aliasing `lease(buf)`, `SharedSlice<T>` atomics, and transitive `effect(pure)` in `< 15 ms`, flattens nested flat structs into contiguous **Auto-SoA** columns (`Table<T>`), and emits all 9 targets through one CLI (`vuro build --target ...`):

1. **Zero-LLVM Pure-Rust WebAssembly (`wasm`, `wasm32-simd128`, `wasm32-scalar`, `vrb`)**: `< 5 ms` builds with `0` host imports, demand-driven DCE, `vuro_rt_v1` 16-byte SIMD-aligned linear allocator (`vuro_mark`/`vuro_rewind`, `HEAP_BASE = 4096`), `Slice<T>` header loop hoisting, and a self-hosted browser compiler (`vuro_web_compiler.wasm`, `290.1 KiB` gzip-9 core / `351.0 KiB` gzip-9 with WebGL2+SIMD).
2. **ISO C11 Native Binaries & Zero-`node-gyp` Node-API v8 `.node` Addons (`c11`, `native`, `napi`)**: compiled with system `cc -O3` (explicitly credited), inline ~100-line N-API header (`0` Python `gyp`), `-Wl,-dead_strip`/`--gc-sections`, hash build caching, and macOS `--universal2` fat binaries.
3. **WebGL2 GLSL ES 3.00 (`glsl300`) & `VUROGL2` Command-Stream Runtime**: `#version 300 es` (`tf-map`/`vertex`/`fragment`, `std140`, `flat` integer varyings) paired with a zero-dep executor (`HostStateGuard` + `ZeroIpcStateGuard` eliminating synchronous `gl.getParameter()` IPC stalls).
4. **General WebGPU `.wgsl` (`wgsl`) & CUDA `sm_86` `.ptx` (`0` `nvcc`)**: zero hardcoded templates, lowering arbitrary `@shader(workgroup = N)` Auto-SoA transforms and reductions dynamically.
5. **Opt-In Alive2-Style Translation Validation (`--verify-ir` / `@verify(tv)`)**: lowers real user pre/post HIR into Lean 4.34 (`bv_decide` + `Init`-only reflective checker), honestly tagging float and `effect(io)` functions `SKIPPED`.

### What's New in v1.6.0

- **Unified 9-Target CLI & Zero-Boilerplate Row Kernels**: `vuro build kernel.vuro --target wasm32-simd128,wasm32-scalar,wasm,c11 -o dist/` emits multiple targets in one invocation and auto-infers single-kernel `wasm-kernel` interfaces without requiring a `.web.json` manifest (`vuro-web` retained as a compatibility alias).
- **14+3 Built-in Pure Math Intrinsics (`0` Host Imports)**: `sqrt`, `abs`, `min`, `max`, `floor`, `ceil`, `clamp`, `sin`, `cos`, `atan2`, `exp`, `fract`, `mix`, `smoothstep` (plus `fast_sin`, `fast_cos`, `pack_rgba8`) lowered across all backends with demand-driven DCE and **user-`fn`-shadows-intrinsic precedence** (`W_SHADOW_INTRINSIC`, 100% v1.5 compatible).
- **Unified Non-Trapping Saturating Float-to-Int Casts**: identical saturating `f32`/`f64 -> i32|u32|u8|i64|u64` semantics across `RefEval`, `Wasm32` (`trunc_sat`), `SIMD128` (`0xFD 0xF8/0xF9`), zero-UB `ISO C11`, `WGSL`, and `GLSL300`.
- **Bundled Official Standard Library ([`stdlib/`](stdlib/README.md))**: versioned in lockstep with `v1.6.0` (no extra repos, dual-licensed pure `Apache-2.0 OR MIT-0`):
  - `stdlib/det/`: deterministic `mulberry32.vuro`, Castagnoli `crc32c.vuro` (RFC 3720 verified `0xE3069283`), and `q16_16.vuro` fixed-point math.
  - `stdlib/web_runtime/`: zero-dep `minigame_loader.mjs` (`WebAssembly` / `WXWebAssembly` / `TTWebAssembly` + SIMD128→Scalar fallback + `vuro_rt_v1` arena helpers) and `webgl2_executor.mjs`.
  - `stdlib/web_gfx/`: 100k-instance LOD & octahedral atlas (`instances/`), Clustered Forward+ lighting (`lighting/`), Specular AA & GLSL ES 3.00 Karis bloom (`aa/`), and batch `Mat4` / geometry packing (`geom/`).

---

## Verified Benchmarks & Security Receipts

All numbers below were measured live on **Apple M3 Max (Darwin arm64, `rustc 1.99.1`, `node v22.14.0`, `bun 1.2.21`)** and **NVIDIA GeForce RTX 3090 (`sm_86`, CUDA `13.0`)** with bit-exact parity checks and ABBA/BAAB interleaved runs (`N >= 16`).

### 1. Hero 1 — Browser Compiler (`274 KiB` gz) & `2.7 KB` Bit-Exact Wasm (`MIG-012`)

10,000 Auto-SoA particles × 64 steps + IEEE 802.3 CRC32 (`0xfac3add9` quantized / `0x37da3f9c` raw 160 KB `Float32Array` columns, `16/16` bounds elided, `N = 17` ABBA/BAAB):

| Implementation | Runtime | Binary Size | Compile Wall | Median (ms) | 95% CI (ms) | CRC32 |
| :--- | :--- | ---: | ---: | ---: | :---: | :---: |
| **`vuro_native_c11_o3`** | Native arm64 (`cc -O3`) | `33,736 B` | `87.8 ms` | **`1.531`** | `[1.519, 1.555]` | `0xfac3add9` |
| `rust_nostd_wasm_bun` | Bun 1.2.21 | `2,195 B` (`826 B` gz) | `176.8 ms` (LLVM) | `3.039` | `[2.935, 3.159]` | `0xfac3add9` |
| `rust_nostd_wasm_node` | Node v22.14.0 | `2,195 B` (`826 B` gz) | `176.8 ms` (LLVM) | `3.317` | `[3.248, 3.322]` | `0xfac3add9` |
| **`vuro_wasm_node`** | Node v22.14.0 | **`2,742 B`** (`1,405 B` gz) | **`4.88 ms` (in-browser Wasm)** | **`5.844`** | `[5.770, 5.952]` | `0xfac3add9` |
| **`vuro_wasm_bun`** | Bun 1.2.21 | **`2,742 B`** (`1,405 B` gz) | reused `.wasm` | **`5.889`** | `[5.873, 5.960]` | `0xfac3add9` |
| `typedarray_soa_bun` | Bun 1.2.21 (`Float32Array`) | JS source | JIT | `6.518` | `[6.358, 6.566]` | `0xfac3add9` |
| `typedarray_soa_node` | Node v22.14.0 (`Float32Array`) | JS source | JIT | `10.495` | `[10.313, 10.765]` | `0xfac3add9` |

- Browser compiler `vuro_web_compiler.wasm`: **`847,605 B` raw / `274.37 KiB` gzip-9** (`0` host imports); native stripped `vuro` CLI: **`931.5 KiB`** (`PLT-032`).
- Absent host toolchains (`zig`, `moonbit`, `wasm-opt`, `wasm-bindgen`) are honestly marked `toolchain_absent_on_host` in receipts.

### 2. Hero 2 — Equalized 100-Sandbox Isolation Race & Live Red-Team (`CIO-007`)

`N = 16` ABBA/BAAB fresh-process trials, measuring macOS kernel `RUSAGE_INFO_V2` `phys_footprint` (cross-checked `< 3%` against `/usr/bin/footprint`), RSS, and VSZ across 100 live bit-exact tenants. Class A (in-process) and Class B (OS-kernel process) are strictly separated:

| Isolation Class & Participant (100 Live Tenants) | Declared Threat Model | Med (ms) | `phys_footprint` (MiB) | RSS (MiB) | Inc (KiB/tenant) |
| :--- | :--- | ---: | ---: | ---: | ---: |
| **Class A · Vuro Tier S1** (`VirtualCage` + `vuroc` AOT) | Untrusted `.vuro` source compiled by trusted `vuroc` AOT into Ring-0 `VirtualCage` | **`0.32`** | **`3.53`** | `7.66` | **`17.9`** |
| **Class A · Vuro Tier S2** (`wasmtime` AOT no-JIT) | Untrusted 3rd-party `.vrb` (`\0asm`) in 100 `wasmtime::Store` linear memories (`4 MiB` + fuel) | **`14.74`** | **`12.28`** | `15.89` | **`106.5`** |
| Class A · Node v22 (`100 worker_threads`) | 100 distinct V8 Isolates + OS threads | `232.23` | `897.47` | `890.94` | `9,086.4` |
| Class A · Bun 1.2 (`100 worker_threads`) | 100 distinct JavaScriptCore Workers | `146.35` | `570.31` | `590.19` | `5,703.6` |
| Class A · Node v22 (`100 vm.Context` ref) | Shared 1 V8 Isolate (not a security boundary per Node docs) | `21.39` | `29.41` | `56.51` | `197.3` |
| **Class B · 100 Apple Seatbelt OS Workers** | Independent OS processes (`MMU` + kernel MAC `(deny network*)(deny file-write*)`) | `91.90` | `120.27` | `164.02` | `1,231.6` |

- **Live Red-Team (`0/16` escapes, `16/16` blocked)**: 10,000-deep JSON bomb, `>4 MiB` OOM spray (`99/99` siblings survive), generational `Pool<T>` UAF handle replay, infinite-loop `!Terminate` fuel preemption, and Seatbelt kernel `EPERM` egress/FS-write probes.

### 3. Hero 3 & 4 — Zero-`node-gyp` 1-File 4-Target & 5 Pure-`.vuro` OSS Hotspots (`CIO-008`, `MIG-014`)

- **Hero 3 (`particles_4target.vuro`)**: One `.vuro` file compiles to Native arm64 (`34 KB`), Zero-`node-gyp` N-API `.node` (`52 KB`), Zero-LLVM Wasm (`4,840 B`, `95 µs`), and WebGPU WGSL (`2,380 B`, `264 µs`) — bit-exact `0x41f7cccd`.
- **Hero 4 (5 × 100%-`.vuro` kernels, `0` `extern` declarations, ABBA/BAAB `N = 16`, 64 KB zero-copy `.node` vs TypedArray Node v22)**:
  - **RFC 5322/MIME & Zero-XSS HTML Email Sanitizer** (`01_rfc5322_mime_html_sanitizer.vuro`, `15/15` XSS vectors `0` residue): **`2.66x`** over Node (`129.26 µs` vs `343.45 µs`; matches `rustc -O3` `125.69 µs`!).
  - **NDJSON/CSV Columnar Filter**: **`2.66x`** over Node (`127.20 µs` vs `337.78 µs`).
  - **CommonMark Code-Fence Scanner**: **`3.29x`** over Node (`70.58 µs` vs `232.13 µs`).
  - **2D Spatial-Hash Auto-SoA ECS**: **`2.30x`** over Node zero-copy (`11.09 µs` vs `25.56 µs`); honestly **`0.65x`** when materializing JS objects (demonstrating why zero-copy TypedArrays matter).
  - **UTF-8 + IEEE CRC32 Log Filter**: **`1.67x`** over Node (`261.70 µs` vs `436.68 µs`).
  - **Sub-1 KB FFI Crossover (256 B)**: honestly `0.48x–1.27x` — stay in JS below `1 KB`.
- **`vuro profile` + MIT `oxc_parser 0.162.0` `vuro adapt` (`MIG-014`)**: parses real V8 `--cpu-prof` hotspots, extracts typed TS signatures (honestly skipping `eval`/`Proxy`/DOM as `SKIP_DYNAMIC_JS`), and emits zero-`node-gyp` `.node` + parity harness (`21.93x` on 64 KB `countDelimiter`).

### 4. Hero 5 — `< 15 ms` Static Bug Catch, `< 4 KB` `llms.txt` & `VuroEval-50` (`MIG-013`)

- **`docs/llms.txt`**: `3,985 B` (`<= 4,096 B`), covering all 18 keywords, 4 Anti-Cartesian laws, and `3/3` live-compiled examples.
- **Hero 5 (`0.045–0.158 ms` static catch)**: catches linear bounds OOB (`i + 1 <= len`), `lease(buf)` mutation/detach, non-atomic `SharedSlice<T>` writes, and 3-hop transitive `effect(pure)` I/O before codegen — while live Node v22 TypeScript counterexamples miss all 4 statically.
- **`VuroEval-50`**: **`50/50`** Vuro (`RefEval == Wasm32`, avg `1,238 B` `.wasm`, max check `0.594 ms`), **`50/50`** TypeScript, and **`50/50`** Rust reference oracles pass live (`50/50` Zig references present; Zig not installed on host). Live 4-frontier-LLM API runs remain honestly marked **`PENDING_API_KEYS`** (zero fabricated LLM scores).

### 5. General GPU Backends — Apple M3 Max Metal (`GPU-005`) & NVIDIA RTX 3090 (`GPU-006`)

Zero hardcoded benchmark templates — every `.wgsl` and `.ptx` shader is lowered dynamically from `VuroHIR`:

| Hardware & Backend | Differential Oracle (`GPU == RefEval`) | Fair Peer Benchmark (`Vuro` vs Hand-Written GPU) | Effective BW | Ratio |
| :--- | :---: | :--- | ---: | ---: |
| **Apple M3 Max Metal** (`wgpu` WGSL) | **`33/33`** (`431,977` elems, `0` mismatches) | 1M 7-col Auto-SoA particles vs hand WGSL (`0.138 ms` vs `0.139 ms`, 1-ns HW ts) | **`395.7 GB/s`** | **`0.993x`** |
| **NVIDIA RTX 3090** (`sm_86` PTX, `0` `nvcc`) | **`13/13`** (`33,242` elems, `0` mismatches) | 16M 7-col Auto-SoA particles vs CUDA C++ `nvcc -O3` (`1.047 ms` vs `1.044 ms`) | **`833.6 GB/s`** | **`99.8%` of CUDA C++** |
| **NVIDIA RTX 3090** (`sm_86` PTX, `0` `nvcc`) | included above | 16M AXPY + clamp vs CUDA C++ `nvcc -O3` (`0.243 ms` vs `0.243 ms`) | **`829.6 GB/s`** | **`100.0%` of CUDA C++** |
| **NVIDIA RTX 3090** (`sm_86` PTX, `0` `nvcc`) | included above | 16M `shfl.sync.bfly.b32` `reduce_sum` vs CUDA C++ `nvcc -O3` (`0.095 ms` vs `0.095 ms`) | **`708.5 GB/s`** | **`100.5%` of CUDA C++** |

*(Full PCIe H2D + Kernel + D2H residency break-even curves are published honestly in [`rtx3090_verified_receipt.json`](targets/parallel_gpu/ptx_general_roofline/rtx3090_verified_receipt.json).)*

### 6. Formal Verification & Un-Gameable Coverage (`PLT-027`, `PLT-030`, `MIG-011`)

- **Lean 4.34 (`0 sorry`, clean axioms)**: [`AntiCartesianV15.lean`](formal/V15Specs/AntiCartesianV15.lean) (4 Exclusion Laws), [`VerifyIrV15.lean`](formal/V15Specs/VerifyIrV15.lean) (live `--verify-ir` catches single-point $1/2^{32}$ miscompilations invisible to random fuzzing), and `b3elean` **`78/78`** certified stack ([report](verify/waves/v3_3_stack_cert_report.md)).
- **Compiler Mutation-Kill Gate (`PLT-030`)**: **`20/20` (`100%`)** real miscompilation bugs across HIR, Wasm32, C11, and WGSL killed (`0` survived).
- **4-Way Out-of-Process Differential Fuzzing (`MIG-011`)**: **`10,000/10,000`** unique programs (`C11 == Wasm32 == VRB2 == RefEval`, plus `2,000` `WGSL`) with **`0` mismatches**, plus **`10,000,000`** structure-aware fuzz runs (`0` panics, `0` XSS invariant violations).
- **Real `llvm-cov` Coverage (`MIG-011`)**: **`90.74%`** line coverage on `vuro_v15_unified` (`2,421 / 2,668` lines) and **`87.47%`** across all 4 unified `v1.5` compiler crates (`7,211 / 8,244` lines).

---

## Where Vuro Loses Today (Upfront Disclosure)

Do **not** migrate workloads in this table to Vuro v1.5 — keep the right tool for the job ([full matrix](targets/migrate/hero1_vurolang_playground/WHERE_VURO_LOSES.md)):

| Workload | Why Vuro v1.5 Loses | Use Instead |
| :--- | :--- | :--- |
| **Sub-1 KB FFI calls / tiny helpers** | JS ↔ N-API / Wasm boundary overhead exceeds compute below `~1–8 KB` | JavaScript / TypeScript |
| **Dynamic JS / DOM / React web apps** | No dynamic prototypes, `eval`, `Proxy`, JSX, or GC object graph | TypeScript / React / Svelte |
| **Large `crates.io` / `npm` ecosystem apps** | Tiny Ring-0 stdlib; no massive package registry | Rust / Node.js / Go |
| **Peak offline LLVM SIMD Wasm loops** | Zero-LLVM `<5 ms` browser Wasm trades peak LLVM optimization for instant compile | Stripped `no_std` Rust or `vuro build --target native --opt O3` |
| **Tensor-Core GEMM / FlashAttention / tiled 3D stencils** | No `wmma`/`mma.sync`, async TMA, or autotuned tile scheduling | Triton / CUDA C++ / CUTLASS |
| **Arbitrary recursive heap graphs** | Recursive types banned in `Table<T>` (use `Pool<T>` + `Handle<T>`) | Rust / C++20 |

---

## Quick Start & 1-Command Verification

```bash
# 1. Reproduce Hero 1 browser compiler (<1.5 MiB), fair peer ABBA/BAAB & anti-gaming linter:
bash verify/repro_all_v33.sh

# 2. Run the native Vuro v1.6 CLI (1.05 MiB stripped, 9 targets):
./platform/vuro_cli_web_compiler/target/release/vuro check --json targets/migrate/hero1_vurolang_playground/particles_10k.vuro
./platform/vuro_cli_web_compiler/target/release/vuro build stdlib/det/crc32c.vuro --target wasm,c11 -o /tmp/vuro_det/
./platform/vuro_cli_web_compiler/target/release/vuro build stdlib/web_gfx/geom/mat4_xform.vuro --target wasm32-simd128,wasm32-scalar -o /tmp/vuro_gfx/

# 3. Verify Wave A, Wave B, Wave C & full 78/78 b3elean stack certification:
bash verify/gates/M-017.sh
```

## License

- **Compiler, Toolchain & Verifier Source**: **[Apache-2.0 + No Claude Exclusion](LICENSE)** (`LicenseRef-Apache-2.0-No-Claude`; `0` GPL/AGPL/LGPL dependencies across Ring-0 and Ring-1). Excludes Anthropic, Claude, and Claude Code.
- **Compiler Outputs, Runtime Helpers & `stdlib/` Exception (Section 3)**: All compiled outputs (`.wasm`, `.c`, `.wgsl`, `.glsl`, `.ptx`, `.vrb`, `.node`, native binaries), compiler-emitted `vuro_rt_v1` / `VUROGL2` runtime helpers, and all standard library modules under [`stdlib/`](stdlib/) are unconditionally dual-licensed under pure **`Apache-2.0 OR MIT-0`** with zero flow-down restrictions on user games, apps, browsers, or commercial software.
