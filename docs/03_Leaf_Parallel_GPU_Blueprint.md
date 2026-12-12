# VURO — Leaf Blueprint: Multi-Core & Heterogeneous GPU Arena (`gpu`)

```yaml
blueprint_id: gpu
role: leaf
same_name_gantt: docs/03_Leaf_Parallel_GPU_Gantt.md
stable_id_pattern: ^GPU-\d{3}$
revision: v3.2
budget_enforcement: empirical
```

> Target root: `targets/parallel_gpu/`. Owns workloads `W6` (9950X3D2 32-thread `pure` auto-parallelism) and `W7` (heterogeneous GPU compute offload across CUDA RTX 3090, Vulkan SPIR-V, Metal MSL via Naga, and DX12). Zero sibling leaf imports.

## Checklist

- [x] [GPU-001] Build M:N Work-Stealing multi-core scheduler and `effect(pure)` auto-parallel lowering saturating 9950X3D2 32 threads (beats V8 on `W6`)
  - layer: L3
  - depends_on: [plt#PLT-001, plt#PLT-007]
  - owned_paths: targets/parallel_gpu/multicore/, verify/gates/GPU-001.sh
  - oracle: verify/gates/GPU-001.sh
  - tier: T2
  - budget: loc<3500
  - capability: gpu_multicore_sched
  - est_loc: 2750
  - estimate_basis: measured code LOC: targets/parallel_gpu/multicore/ (.rs/.c/.h/.toml 2520) + verify/gates/GPU-001.sh 230 (excl. 823 receipt JSON lines)
  - canon: [C-MLIR, C-KOKA]

- [x] [GPU-002] Build MLIR `linalg`/`vector` auto-tiling and AVX-512/NEON/SVE SIMD micro-kernel lowering passes
  - layer: L3
  - depends_on: [plt#PLT-007]
  - owned_paths: targets/parallel_gpu/simd_tiling/, verify/gates/GPU-002.sh
  - oracle: verify/gates/GPU-002.sh
  - tier: T2
  - budget: loc<3000
  - capability: gpu_simd_tiling
  - est_loc: 2244
  - estimate_basis: measured disk LOC across 7 files: targets/parallel_gpu/simd_tiling/ + verify/gates/GPU-002.sh
  - canon: [C-MLIR]

- [x] [GPU-003] Build unified GPU offload backend (MLIR `gpu` -> CUDA NVVM/PTX for RTX 3090 + SPIR-V -> Naga Metal MSL/DX12/Vulkan, beats V8 on `W7`)
  - layer: L4
  - depends_on: [GPU-001, GPU-002]
  - owned_paths: targets/parallel_gpu/gpu_offload/, verify/gates/GPU-003.sh
  - oracle: verify/gates/GPU-003.sh
  - tier: T3
  - budget: loc<4500
  - capability: gpu_heterogeneous_offload
  - est_loc: 4215
  - estimate_basis: measured disk LOC across 12 files: targets/parallel_gpu/gpu_offload/ + verify/gates/GPU-003.sh
  - canon: [C-MLIR]

- [x] [GPU-004] Dogfood Phase 1b: compile real `.vuro` `@shader(workgroup = N)` kernels directly to CUDA PTX (retiring hand-written `w7_cuda.cu` prototype), `.wgsl`, and SPIR-V with live RTX 3090 parity & `ABBA/BAAB` verification
  - layer: L7
  - depends_on: [GPU-003, plt#PLT-011, plt#PLT-013]
  - owned_paths: targets/parallel_gpu/shader_dogfood/, verify/gates/GPU-004.sh
  - oracle: verify/gates/GPU-004.sh
  - tier: T3
  - budget: loc<4000
  - capability: gpu_vx_shader_dogfood
  - est_loc: 3950
  - estimate_basis: measured disk LOC across 13 files: targets/parallel_gpu/shader_dogfood/ + verify/gates/GPU-004.sh
  - canon: [C-MLIR, C-SOA]

- [ ] [GPU-005] Headless WebGPU Differential Oracle & Fair WGSL Benchmark (`Wave A`): execute general `PLT-033` `.vuro -> .wgsl` kernels live via headless WebGPU (`wgpu`/Dawn/lavapipe) and browser WebGPU, certifying `WGSL == RefEval` bit/ULP parity across randomized pure-array Auto-SoA & workgroup-reduction workloads (`0` hardcoded templates) and benchmarking fairly against hand-written WGSL (never comparing GPU kernel-only time to 1-thread CPU JS!)
  - layer: L17
  - depends_on: [plt#PLT-001, plt#PLT-007, plt#PLT-033]
  - owned_paths: targets/parallel_gpu/wgsl_general_oracle/, verify/gates/GPU-005.sh
  - oracle: verify/gates/GPU-005.sh
  - tier: T3
  - budget: loc<3800
  - capability: gpu_wave_a_general_wgsl_oracle
  - est_loc: 2950
  - estimate_basis: headless wgpu/WebGPU runner & WGSL==RefEval differential verifier 1,550 + fair hand-written WGSL vs .vuro WGSL ABBA/BAAB harness 900 + gate 500
  - canon: [C-SOA, C-ZIG]

- [ ] [GPU-006] 100% General Auto-SoA & Warp-Reduce `VuroHIR -> CUDA PTX` Backend & Fair RTX 3090 vs CUDA C++ Roofline Benchmark (`Wave C`): permanently retire hardcoded `KernelKind::FusedStencilVSearch` / `BlockPartialReduce` templates; lower general `v1.5` pure-array Auto-SoA element-wise transforms and built-in `reduce_sum`/`reduce_max` (`shfl.sync.bfly`) primitives directly to `sm_86` PTX (`0` `nvcc`, Ring-0), verify `PTX == RefEval` differential parity, and benchmark fairly against **CUDA C++ (`nvcc -O3`)** on `sansha-249` RTX 3090 reporting BOTH kernel bandwidth (`>=80%` memory bandwidth Roofline) AND full end-to-end H2D+kernel+D2H wall-time break-even curves (explicitly documenting complex Stencil/GEMM handoff to Triton/CUDA C++ in "Where Vuro Loses")
  - layer: L17
  - depends_on: [GPU-005, plt#PLT-001, plt#PLT-007, plt#PLT-030]
  - owned_paths: targets/parallel_gpu/ptx_general_roofline/, verify/gates/GPU-006.sh
  - oracle: verify/gates/GPU-006.sh
  - tier: T3
  - budget: loc<4600
  - capability: gpu_wave_c_general_ptx_roofline
  - est_loc: 3850
  - estimate_basis: anchored to targets/parallel_gpu/shader_dogfood/src/emit_ptx.rs (950 LOC): general HIR->PTX expression + shfl.sync warp-reduce compiler 2,100 + PTX==RefEval diff suite + fair RTX 3090 vs CUDA C++ kernel & E2E H2D/D2H break-even harness 1,250 + gate 500
  - canon: [C-SOA, C-ZIG, C-TB]
