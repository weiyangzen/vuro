# Leaf 1: Native Desktop & Server Machine-Code AOT Backend (`LEAF_Native_AOT_Backend`)

```yaml
blueprint_id: LEAF_Native_AOT_Backend
role: leaf
same_name_gantt: docs/blueprints_v2/11_LEAF_Native_AOT_Backend_Gantt.md
stable_id_pattern: "^V2-AOT-[0-9]{2}$"
revision: b3ehive-v3.3-v2_0
budget_enforcement: empirical
```

## Purpose

Upgrades `platform/mlir_backend` into a real, standalone, zero-system-`clang` native machine-code AOT compiler outputting Mach-O (macOS arm64), PE (Windows x64), and ELF (Linux x64/arm64) executables and libraries directly from Vuro `v2.0` monomorphized HIR.

## Checklist

### L3 — Cranelift Fast Native Codegen & Optional LLVM LTO Vectorizer

- [x] [V2-AOT-01] Direct Cranelift Native Machine-Code Codegen & Zero-`clang` Linker Driver: lowers monomorphized Vuro `v2.0` HIR + stackless `async` state machines directly into Cranelift CLIF IR (`cranelift-codegen` + `cranelift-object`, Apache-2.0 with LLVM-exception), emits real object files for `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu` with embedded `vuro_rt_v1` static runtime & pure-Rust `lld`/system linker invocation (`0` C compiler needed!), and compiles 50-module apps in `< 200 ms`. Gate PASS builds & runs native executables on CI asserting `0` `cc`/`clang` invocations, identical stdout/exit codes vs Wasm across 60 language benchmarks, and valid Mach-O/PE/ELF headers.
  - layer: L3
  - depends_on: [Vuro_V2_Master#V2-M-01, PLT_Vuro2_Core#V2-PLT-01, PLT_Vuro2_Core#V2-PLT-04]
  - owned_paths: targets/native_aot/cranelift_codegen/, verify/gates/V2-AOT-01.sh
  - oracle: verify/gates/V2-AOT-01.sh
  - tier: T3
  - budget: loc<4800
  - est_loc: 4350
  - estimate_basis: 1,450 retained (mlir_backend/vuro_v15_codegen HIR lowering patterns) + 2,900 new (Cranelift CLIF emitter, vuro_rt_v1 static runtime glue, 3-OS object/linker driver)
  - capability: vuro2_cranelift_native_aot
  - canon: [C-VURO-V16, C-OPEN-LICENSE]

- [x] [V2-AOT-02] Native SIMD Auto-Vectorization, C-ABI `.a`/`.dylib`/`.dll` Export & DWARF/PDB Debug Info: emits NEON/AVX2/SVE SIMD instructions for SoA `Table<T>` parallel loops (plus optional `--release-llvm` LLVM-IR/MLIR LTO backend for peak throughput), exports C-ABI headers + static/shared libraries (`vuro build --crate-type cdylib/staticlib` for direct Rust/C/Swift FFI), and generates full DWARF v5 / CodeView PDB line-table & variable debug symbols. Gate PASS achieves `>= 3.5x` SIMD speedup on 1M-row SoA kernels vs scalar, links a Vuro `.a` into a C host cleanly, and verifies `lldb`/`gdb` source-line breakpoint resolution on `.vuro` lines.
  - layer: L3
  - depends_on: [V2-AOT-01]
  - owned_paths: targets/native_aot/simd_ffi_debuginfo/, verify/gates/V2-AOT-02.sh
  - oracle: verify/gates/V2-AOT-02.sh
  - tier: T3
  - budget: loc<4600
  - est_loc: 3850
  - estimate_basis: 850 retained (mlir_backend SIMD lowering patterns) + 3,000 new (NEON/AVX2 vector pass, C-ABI header/lib exporter, DWARF/PDB debug emitter)
  - capability: vuro2_native_simd_ffi_debuginfo
  - canon: [C-VURO-V16, C-OPEN-LICENSE]

### L4 — 10,000-Trace Cross-Backend Differential Fuzz & `--verify-ir` Native Closure

- [x] [V2-AOT-03] 10,000-Trace Cross-Backend Differential Conformance (`Wasm` vs `C11` vs `Native AOT`) & Lean `--verify-ir` Gate: generates `10,000` randomized valid generic+async+SoA+saturating-cast programs, executes every program across `wasmtime`, `C11`, and `Native AOT` (`Cranelift` + `--release-llvm`), asserting `100%` bit-exact return/memory/trap parity (`0` UB, `0` divergences) AND `ASan/UBSan` zero-error cleanliness on generated native binaries.
  - layer: L4
  - depends_on: [V2-AOT-02]
  - owned_paths: targets/native_aot/diff_fuzz_conformance/, verify/gates/V2-AOT-03.sh
  - oracle: verify/gates/V2-AOT-03.sh
  - tier: T3
  - budget: loc<4000
  - est_loc: 3150
  - estimate_basis: 950 retained (v1.5 diff-fuzz generator core) + 2,200 new (generic/async program generator + 3-backend bit-exact comparator + ASan native harness)
  - capability: vuro2_native_aot_10k_diff_conformance
  - canon: [C-VURO2-FORMAL, C-VURO-V16]
