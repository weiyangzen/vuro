# Vuro Language — Zroid Co-Evolution Patch Blueprint (`vuro_zroid_patch`, Branch `zroid`)

> **TEMPLATE (Drop into `~/Github/vuro/docs/blueprints/Zroid_Lang_Patch_Blueprint.md` immediately upon opening branch `zroid` from `main@7536cf6ea8ebd8f6bbde7980c6433a1cf4c9628e`)**
> Governed by Zroid Law Z8 (`docs/lang_patches/LANGUAGE_COEVOLUTION_PROTOCOL.md`). Every newly discovered Vuro incompleteness during Zroid Waves 1–4 MUST append a new `VUR-Z-NNN` item here, pass both existing Vuro tests AND its extracted minimal Zroid reproducer gate, mark `[x]`, and pin the resulting commit SHA back into Zroid's `docs/lang_patches/upstream_lang_lock.json` and `lang_patch_ledger.tsv`.

```yaml
blueprint_id: vuro_zroid_patch
role: master
same_name_gantt: docs/blueprints/Zroid_Lang_Patch_Gantt.md
stable_id_pattern: ^VUR-Z-\d{3}$
revision: v3.3-zroid-patch
budget_enforcement: empirical
```

## Mandatory Patch Item Contract

1. **Zero Regression**: Every `verify/gates/VUR-Z-NNN.sh` MUST run both the minimal Zroid reproducer AND Vuro's full upstream regression suite.
2. **Zero GC / Zero Browser / Zero External Copyleft**: Preserve Vuro's zero-GC Perceus/Region model and permissive licensing.
3. **Sync Gantt & Pin SHA**: After updating this file on branch `zroid`, run `b3ehive gantt` in `~/Github/vuro`, commit on branch `zroid`, and pin the 40-hex commit SHA into Zroid's `docs/lang_patches/upstream_lang_lock.json` + `lang_patch_ledger.tsv`.

## Initial Seeded Blockers (`VUR-Z-001..VUR-Z-010`, Mirroring Zroid `V1..V10`)

- [x] [VUR-Z-001] Runtime UTF-8 `Str`/`String` Literals, Slices & Safe Formatting Intrinsics (Closes Zroid Blocker `V1`, triggered by `plt#PLT-008`)
  - layer: L1
  - depends_on: []
  - owned_paths: platform/vuro_v15_unified/src/utf8_str/, verify/gates/VUR-Z-001.sh
  - oracle: verify/gates/VUR-Z-001.sh
  - tier: T3
  - budget: loc<2800
  - est_loc: 2100
  - estimate_basis: adds validated UTF-8 Str/String literal & slice lowering anchored to platform/vuro_v15_unified/src/ast.rs:128 + zero-GC ownership rules

- [x] [VUR-Z-002] DAG Multi-Module `import`/`.vpkg` Package Loader, `trait`/`const` Generics & 32-Bit Mobile `effect(...)` Row Checker (Closes Zroid Blocker `V2`, triggered by `plt#PLT-008`)
  - layer: L1
  - depends_on: [VUR-Z-001]
  - owned_paths: platform/vuro_v15_unified/src/mod_effect/, verify/gates/VUR-Z-002.sh
  - oracle: verify/gates/VUR-Z-002.sh
  - tier: T3
  - budget: loc<3200
  - est_loc: 2400
  - estimate_basis: acyclic module graph + trait monomorphization + 32-bit ZCap effect row verification extending platform/vuro_v15_unified/src/ast.rs:7,21,36

- [x] [VUR-Z-003] Zero-Heap Stackless `async`/`await` Coroutine State-Machine Lowering & `E_LEASE_ACROSS_AWAIT` Static Check (Closes Zroid Blocker `V3`, triggered by `plt#PLT-009`)
  - layer: L2
  - depends_on: [VUR-Z-002]
  - owned_paths: platform/vuro_v15_unified/src/stackless_async/, verify/gates/VUR-Z-003.sh
  - oracle: verify/gates/VUR-Z-003.sh
  - tier: T3
  - budget: loc<4200
  - est_loc: 3400
  - estimate_basis: replaces trapping AwaitSlot in platform/vuro_v15_unified/src/hir.rs:139 with flat resumable frame state machines + lease-across-await verifier

- [x] [VUR-Z-004] Deterministic Perceus Reuse/Region Drop Lowering (`0` Leaked Buffers, `0` UAF/Double-Free) (Closes Zroid Blocker `V4`, triggered by `plt#PLT-010`)
  - layer: L2
  - depends_on: [VUR-Z-002]
  - owned_paths: platform/vuro_v15_codegen/src/perceus_drop/, verify/gates/VUR-Z-004.sh
  - oracle: verify/gates/VUR-Z-004.sh
  - tier: T3
  - budget: loc<3400
  - est_loc: 2600
  - estimate_basis: closes platform/vuro_v15_codegen/src/c11_emit.rs:111-157 missing free()/drop emission with deterministic Perceus reference-reuse lowering

- [x] [VUR-Z-005] Zero-LLVM `VuroHIR -> RaisinMIR` Direct Multi-Arch Tier-S1 Native Lowering Bridge (Closes Zroid Blocker `V5`, triggered by `plt#PLT-011`)
  - layer: L2
  - depends_on: [VUR-Z-003, VUR-Z-004]
  - owned_paths: platform/vuro_raisin_bridge/, verify/gates/VUR-Z-005.sh
  - oracle: verify/gates/VUR-Z-005.sh
  - tier: T3
  - budget: loc<4400
  - est_loc: 3600
  - estimate_basis: direct VuroHIR->RaisinMIR emitter preserving exact effect rows, bounds traps & non-alias invariants across 3 ISAs

- [x] [VUR-Z-006] Sub-Page Coalescing `VirtualCage` (`<= 12 KiB`/App Marginal Footprint) with Generation-Tag Spatial/Temporal Isolation (Closes Zroid Blocker `V6`, triggered by `plt#PLT-012`)
  - layer: L2
  - depends_on: [VUR-Z-004]
  - owned_paths: platform/hardening/src/subpage_cage/, verify/gates/VUR-Z-006.sh
  - oracle: verify/gates/VUR-Z-006.sh
  - tier: T3
  - budget: loc<3000
  - est_loc: 2200
  - estimate_basis: replaces 16KiB page-rounded allocation in platform/hardening/src/cage.rs:113 with coalesced sub-page <=12KiB slab + gen-tag checks

- [x] [VUR-Z-007] Reconciled Multi-ISA `VRB2` (`112B` Header + `148B` 32-Cap `VEAT`) Binary Packer & Pooled `zbus` Hostcall ABI (Closes Zroid Blocker `V7`, triggered by `plt#PLT-012`)
  - layer: L2
  - depends_on: [VUR-Z-006]
  - owned_paths: platform/vuro_v15_codegen/src/vrb2_veat/, verify/gates/VUR-Z-007.sh
  - oracle: verify/gates/VUR-Z-007.sh
  - tier: T3
  - budget: loc<3000
  - est_loc: 2200
  - estimate_basis: reconciles platform/vuro_v15_codegen/src/vrb2.rs header/VEAT binary layout across S1 native and S2 Wasmtime AOT packages

- [x] [VUR-Z-008] Direct Vulkan **SPIR-V 1.6** Binary Shader Emitter (`Vertex`, `Fragment`, `GLCompute` + Subgroups) (Closes Zroid Blocker `V8`, triggered by `plt#PLT-013`)
  - layer: L2
  - depends_on: [VUR-Z-002]
  - owned_paths: platform/vuro_spirv16/, verify/gates/VUR-Z-008.sh
  - oracle: verify/gates/VUR-Z-008.sh
  - tier: T3
  - budget: loc<4500
  - est_loc: 3700
  - estimate_basis: direct binary SPIR-V 1.6 emitter alongside platform/wgsl_backend validated by unmodified spirv-val + Vulkan Validation Layers

- [x] [VUR-Z-009] Wasm32 `SIMD128` Backend & Freelist Linear-Memory Engine for Tier-S2 `wasmtime` AOT Sandboxes (Closes Zroid Blocker `V9`, triggered by `plt#PLT-010`)
  - layer: L2
  - depends_on: [VUR-Z-004]
  - owned_paths: platform/vuro_v15_codegen/src/wasm32_simd128/, verify/gates/VUR-Z-009.sh
  - oracle: verify/gates/VUR-Z-009.sh
  - tier: T3
  - budget: loc<3200
  - est_loc: 2400
  - estimate_basis: upgrades platform/vuro_v15_codegen/src/wasm32_emit.rs:20-88 with SIMD128 instruction lowering and bounded freelist allocator for 4..256 MiB Tier-S2 cages

- [x] [VUR-Z-010] 16-Column 64B-Aligned `VUROSOA2` & `VUROPAT2` `Signal<T>` Delta Codec Primitives (Closes Zroid Blocker `V10`, triggered by `plt#PLT-020`)
  - layer: L2
  - depends_on: [VUR-Z-002, VUR-Z-008]
  - owned_paths: platform/vuroui_protocol/src/vurosoa2/, verify/gates/VUR-Z-010.sh
  - oracle: verify/gates/VUR-Z-010.sh
  - tier: T3
  - budget: loc<3000
  - est_loc: 2200
  - estimate_basis: upgrades 9-column platform/vuroui_protocol/src/soa_codec.rs:64-81 to 16-column 64B-aligned zero-copy scene buffers + bitmask Signal<T> delta wire codec

## Dynamic Escalation Section (`VUR-Z-011+`)

<!-- Append newly discovered Wave 1-4 Vuro language/compiler/stdlib/runtime/harvest patches here before writing fix code. -->

- [x] [VUR-Z-011] Wave-3 Harvest #2 Optimization Passes: Perceus Dead-Column/Escape Elision & Async Frame Packer, `VirtualCage` CoW Sub-Page Bucket Density (`<= 12 KiB`/App), and `VUROSOA2 -> SPIR-V 1.6` Subgroup Draw-Batch Coalescer (Triggered by Zroid `plt#PLT-024`)
  - layer: L3
  - depends_on: [VUR-Z-004, VUR-Z-006, VUR-Z-008, VUR-Z-010]
  - owned_paths: platform/vuro_v15_codegen/src/perceus_drop/escape_elision.rs, platform/hardening/src/subpage_cage/density_opt.rs, platform/vuro_spirv16/src/subgroup_coalesce.rs, platform/vuroui_protocol/src/vurosoa2/batch_coalesce.rs, verify/gates/VUR-Z-011.sh
  - oracle: verify/gates/VUR-Z-011.sh
  - tier: T3
  - budget: loc<3400
  - est_loc: 2100
  - estimate_basis: Perceus escape/dead-column elision + async frame packer (~600 LOC) + VirtualCage CoW sub-page bucket density optimizer (~450 LOC) + SPIR-V 1.6 GroupNonUniform ExclusiveScan/Reduce batch coalescer + VUROSOA2 painter-order coalescer (~700 LOC) + VUR-Z-011 gate (~350 LOC)

- [ ] [VUR-Z-012] Eliminate Silent `_ => "0i64"` Catch-All & Stubbed `__poll_*` in `vuro_raisin_bridge`: Real UTF-8 `StrLit` (`__VURO_STR_N` `Slice<u8>`), `Buffer`/`MutSlice` Writes, Multi-File `import` DAG Linking & Real Stackless `async` State-Machine Lowering (Triggered by Zroid `plt#PLT-011`)
  - layer: L4
  - depends_on: [VUR-Z-001, VUR-Z-002, VUR-Z-003, VUR-Z-005, VUR-Z-011]
  - owned_paths: platform/vuro_raisin_bridge/src/rsn_emit.rs, platform/vuro_raisin_bridge/src/mod_linker.rs, verify/gates/VUR-Z-012.sh
  - oracle: verify/gates/VUR-Z-012.sh
  - tier: T3
  - budget: loc<3800
  - est_loc: 2650
  - estimate_basis: closes Zroid Rev3.3 grill smoking gun #2 (rsn_emit.rs:535 _ => "0i64" & :625 __poll_ stub): exhaustive HirExprKind matching, real UTF-8 string pool/concat/cmp/itoa lowering, MutSlice/Buffer mutation, multi-file import DAG linker, and real resumable async state-machine codegen

- [ ] [VUR-Z-013] Wire `extern "zbus" fn` Hostcall ABI, Persistent App Arena, Mobile App Event Lifecycle (`app_init`/`app_on_touch`/`app_on_key`/`app_on_ime_commit`/`app_render`), and Direct `--emit-elf --lang-note VURO_V16_BRIDGE` Driver Calling Wired `raisin` (Triggered by Zroid `plt#PLT-011`)
  - layer: L5
  - depends_on: [VUR-Z-012]
  - owned_paths: platform/vuro_raisin_bridge/src/hostcall_emit.rs, platform/vuro_raisin_bridge/src/elf_driver.rs, platform/vuro_raisin_bridge/src/main.rs, verify/gates/VUR-Z-013.sh
  - oracle: verify/gates/VUR-Z-013.sh
  - tier: T3
  - budget: loc<3600
  - est_loc: 2500
  - estimate_basis: eliminates 128KiB per-call arena leak (rsn_emit.rs:672), lowers extern "zbus" fn hostcalls to real Linux socket/shm/syscall IPC, emits real VURO_V16_BRIDGE ELF binaries via wired raisin CLI, and proves live roundtrip execution on Linux x86-64

- [ ] [VUR-Z-014] Author Pure-`.vuro` `vuro_zui_std` Columnar UI Library (`16`-Column `VUROSOA2` Scene Buffer Builder, Flex/Grid Layout Solver, Touch Hit-Tester, Stateful Widgets & Glyph Metrics Compiled End-to-End Through `vuro-raisin-bridge -> raisin`) (Triggered by Zroid `plt#PLT-020`)
  - layer: L5
  - depends_on: [VUR-Z-010, VUR-Z-013]
  - owned_paths: platform/vuro_zui_std/, verify/gates/VUR-Z-014.sh
  - oracle: verify/gates/VUR-Z-014.sh
  - tier: T3
  - budget: loc<3800
  - est_loc: 2700
  - estimate_basis: genuine reusable .vuro standard UI library shared by Zroid zshell, zime, and all 8 built-in .vuro mobile apps: 16-col VUROSOA2 binary emitter, layout solver, touch hit-testing, toggle/button/keypad/list/textfield state widgets, and end-to-end ELF execution gate

- [ ] [VUR-Z-015] Wire `vrb2_veat` (`112B` Header + `148B` Signed Ed25519 `VEAT` + `32`-Bit `ZCap`), `subpage_cage`, and `wasm32_simd128` Into Live `vuro-build-zpk` CLI & Zero-Orphan Vuro Compiler Audit Gate (Triggered by Zroid `plt#PLT-012`)
  - layer: L5
  - depends_on: [VUR-Z-006, VUR-Z-007, VUR-Z-009, VUR-Z-013]
  - owned_paths: platform/vuro_v15_codegen/src/zpk_cli.rs, platform/vuro_v15_codegen/src/lib.rs, platform/hardening/src/lib.rs, verify/gates/VUR-Z-015.sh
  - oracle: verify/gates/VUR-Z-015.sh
  - tier: T3
  - budget: loc<3400
  - est_loc: 2350
  - estimate_basis: wires previously orphaned VUR-Z-006/007/009 modules into live vuro-build-zpk packager producing signed .zpk binaries verifiable by Zroid zruntime_s1 with 1-bit VEAT/ZCap tamper rejection and 0 orphaned VUR-Z-* modules
