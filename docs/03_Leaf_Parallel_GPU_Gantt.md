# 03_Leaf_Parallel_GPU — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/03_Leaf_Parallel_GPU_Blueprint.md` (`blueprint_id: gpu`, `sha256: ca0659642af8ddf4`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **6** | Accepted `[x]`: **6** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **19,009**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L17` | `[x]` | `GPU-005` | Headless WebGPU Differential Oracle & Fair WGSL Benchmark (`Wave A`): execute general `PLT-033` `.vuro -> .wgsl` kernels live via headless WebGPU (`wgpu`/Dawn/lavapipe) and browser WebGPU, certifying `WGSL == RefEval` bit/ULP parity across randomized pure-array Auto-SoA & workgroup-reduction workloads (`0` hardcoded templates) and benchmarking fairly against hand-written WGSL (never comparing GPU kernel-only time to 1-thread CPU JS!) | `2,272 / loc<3800` | `[plt#PLT-001, plt#PLT-007, plt#PLT-033]` | `verify/gates/GPU-005.sh` |
| `L17` | `[x]` | `GPU-006` | 100% General Auto-SoA & Warp-Reduce `VuroHIR -> CUDA PTX` Backend & Fair RTX 3090 vs CUDA C++ Roofline Benchmark (`Wave C`): permanently retire hardcoded `KernelKind::FusedStencilVSearch` / `BlockPartialReduce` templates; lower general `v1.5` pure-array Auto-SoA element-wise transforms and built-in `reduce_sum`/`reduce_max` (`shfl.sync.bfly`) primitives directly to `sm_86` PTX (`0` `nvcc`, Ring-0), verify `PTX == RefEval` differential parity, and benchmark fairly against **CUDA C++ (`nvcc -O3`)** on `sansha-249` RTX 3090 reporting BOTH kernel bandwidth (`>=80%` memory bandwidth Roofline) AND full end-to-end H2D+kernel+D2H wall-time break-even curves (explicitly documenting complex Stencil/GEMM handoff to Triton/CUDA C++ in "Where Vuro Loses") | `3,578 / loc<4600` | `[GPU-005, plt#PLT-001, plt#PLT-007, plt#PLT-030]` | `verify/gates/GPU-006.sh` |
| `L3` | `[x]` | `GPU-001` | Build M:N Work-Stealing multi-core scheduler and `effect(pure)` auto-parallel lowering saturating 9950X3D2 32 threads (beats V8 on `W6`) | `2,750 / loc<3500` | `[plt#PLT-001, plt#PLT-007]` | `verify/gates/GPU-001.sh` |
| `L3` | `[x]` | `GPU-002` | Build MLIR `linalg`/`vector` auto-tiling and AVX-512/NEON/SVE SIMD micro-kernel lowering passes | `2,244 / loc<3000` | `[plt#PLT-007]` | `verify/gates/GPU-002.sh` |
| `L4` | `[x]` | `GPU-003` | Build unified GPU offload backend (MLIR `gpu` -> CUDA NVVM/PTX for RTX 3090 + SPIR-V -> Naga Metal MSL/DX12/Vulkan, beats V8 on `W7`) | `4,215 / loc<4500` | `[GPU-001, GPU-002]` | `verify/gates/GPU-003.sh` |
| `L7` | `[x]` | `GPU-004` | Dogfood Phase 1b: compile real `.vuro` `@shader(workgroup = N)` kernels directly to CUDA PTX (retiring hand-written `w7_cuda.cu` prototype), `.wgsl`, and SPIR-V with live RTX 3090 parity & `ABBA/BAAB` verification | `3,950 / loc<4000` | `[GPU-003, plt#PLT-011, plt#PLT-013]` | `verify/gates/GPU-004.sh` |

```mermaid
flowchart LR
    GPU_001["GPU-001 [x]"]
    GPU_002["GPU-002 [x]"]
    GPU_003["GPU-003 [x]"]
    GPU_004["GPU-004 [x]"]
    GPU_005["GPU-005 [x]"]
    GPU_006["GPU-006 [x]"]
    GPU_001 --> GPU_003
    GPU_002 --> GPU_003
    GPU_003 --> GPU_004
    GPU_005 --> GPU_006
```
