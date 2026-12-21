# Zroid_Lang_Patch — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/blueprints/Zroid_Lang_Patch_Blueprint.md` (`blueprint_id: vuro_zroid_patch`, `sha256: 32a7297cde3073ec`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **15** | Accepted `[x]`: **11** | Submitted `[_]`: **0** | Open `[ ]`: **4** | Total Est LOC: **39,100**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L1` | `[x]` | `VUR-Z-001` | Runtime UTF-8 `Str`/`String` Literals, Slices & Safe Formatting Intrinsics (Closes Zroid Blocker `V1`, triggered by `plt#PLT-008`) | `2,100 / loc<2800` | `[]` | `verify/gates/VUR-Z-001.sh` |
| `L1` | `[x]` | `VUR-Z-002` | DAG Multi-Module `import`/`.vpkg` Package Loader, `trait`/`const` Generics & 32-Bit Mobile `effect(...)` Row Checker (Closes Zroid Blocker `V2`, triggered by `plt#PLT-008`) | `2,400 / loc<3200` | `[VUR-Z-001]` | `verify/gates/VUR-Z-002.sh` |
| `L2` | `[x]` | `VUR-Z-003` | Zero-Heap Stackless `async`/`await` Coroutine State-Machine Lowering & `E_LEASE_ACROSS_AWAIT` Static Check (Closes Zroid Blocker `V3`, triggered by `plt#PLT-009`) | `3,400 / loc<4200` | `[VUR-Z-002]` | `verify/gates/VUR-Z-003.sh` |
| `L2` | `[x]` | `VUR-Z-004` | Deterministic Perceus Reuse/Region Drop Lowering (`0` Leaked Buffers, `0` UAF/Double-Free) (Closes Zroid Blocker `V4`, triggered by `plt#PLT-010`) | `2,600 / loc<3400` | `[VUR-Z-002]` | `verify/gates/VUR-Z-004.sh` |
| `L2` | `[x]` | `VUR-Z-005` | Zero-LLVM `VuroHIR -> RaisinMIR` Direct Multi-Arch Tier-S1 Native Lowering Bridge (Closes Zroid Blocker `V5`, triggered by `plt#PLT-011`) | `3,600 / loc<4400` | `[VUR-Z-003, VUR-Z-004]` | `verify/gates/VUR-Z-005.sh` |
| `L2` | `[x]` | `VUR-Z-006` | Sub-Page Coalescing `VirtualCage` (`<= 12 KiB`/App Marginal Footprint) with Generation-Tag Spatial/Temporal Isolation (Closes Zroid Blocker `V6`, triggered by `plt#PLT-012`) | `2,200 / loc<3000` | `[VUR-Z-004]` | `verify/gates/VUR-Z-006.sh` |
| `L2` | `[x]` | `VUR-Z-007` | Reconciled Multi-ISA `VRB2` (`112B` Header + `148B` 32-Cap `VEAT`) Binary Packer & Pooled `zbus` Hostcall ABI (Closes Zroid Blocker `V7`, triggered by `plt#PLT-012`) | `2,200 / loc<3000` | `[VUR-Z-006]` | `verify/gates/VUR-Z-007.sh` |
| `L2` | `[x]` | `VUR-Z-008` | Direct Vulkan **SPIR-V 1.6** Binary Shader Emitter (`Vertex`, `Fragment`, `GLCompute` + Subgroups) (Closes Zroid Blocker `V8`, triggered by `plt#PLT-013`) | `3,700 / loc<4500` | `[VUR-Z-002]` | `verify/gates/VUR-Z-008.sh` |
| `L2` | `[x]` | `VUR-Z-009` | Wasm32 `SIMD128` Backend & Freelist Linear-Memory Engine for Tier-S2 `wasmtime` AOT Sandboxes (Closes Zroid Blocker `V9`, triggered by `plt#PLT-010`) | `2,400 / loc<3200` | `[VUR-Z-004]` | `verify/gates/VUR-Z-009.sh` |
| `L2` | `[x]` | `VUR-Z-010` | 16-Column 64B-Aligned `VUROSOA2` & `VUROPAT2` `Signal<T>` Delta Codec Primitives (Closes Zroid Blocker `V10`, triggered by `plt#PLT-020`) | `2,200 / loc<3000` | `[VUR-Z-002, VUR-Z-008]` | `verify/gates/VUR-Z-010.sh` |
| `L3` | `[x]` | `VUR-Z-011` | Wave-3 Harvest #2 Optimization Passes: Perceus Dead-Column/Escape Elision & Async Frame Packer, `VirtualCage` CoW Sub-Page Bucket Density (`<= 12 KiB`/App), and `VUROSOA2 -> SPIR-V 1.6` Subgroup Draw-Batch Coalescer (Triggered by Zroid `plt#PLT-024`) | `2,100 / loc<3400` | `[VUR-Z-004, VUR-Z-006, VUR-Z-008, VUR-Z-010]` | `verify/gates/VUR-Z-011.sh` |
| `L4` | `[ ]` | `VUR-Z-012` | Eliminate Silent `_ => "0i64"` Catch-All & Stubbed `__poll_*` in `vuro_raisin_bridge`: Real UTF-8 `StrLit` (`__VURO_STR_N` `Slice<u8>`), `Buffer`/`MutSlice` Writes, Multi-File `import` DAG Linking & Real Stackless `async` State-Machine Lowering (Triggered by Zroid `plt#PLT-011`) | `2,650 / loc<3800` | `[VUR-Z-001, VUR-Z-002, VUR-Z-003, VUR-Z-005, VUR-Z-011]` | `verify/gates/VUR-Z-012.sh` |
| `L5` | `[ ]` | `VUR-Z-013` | Wire `extern "zbus" fn` Hostcall ABI, Persistent App Arena, Mobile App Event Lifecycle (`app_init`/`app_on_touch`/`app_on_key`/`app_on_ime_commit`/`app_render`), and Direct `--emit-elf --lang-note VURO_V16_BRIDGE` Driver Calling Wired `raisin` (Triggered by Zroid `plt#PLT-011`) | `2,500 / loc<3600` | `[VUR-Z-012]` | `verify/gates/VUR-Z-013.sh` |
| `L5` | `[ ]` | `VUR-Z-014` | Author Pure-`.vuro` `vuro_zui_std` Columnar UI Library (`16`-Column `VUROSOA2` Scene Buffer Builder, Flex/Grid Layout Solver, Touch Hit-Tester, Stateful Widgets & Glyph Metrics Compiled End-to-End Through `vuro-raisin-bridge -> raisin`) (Triggered by Zroid `plt#PLT-020`) | `2,700 / loc<3800` | `[VUR-Z-010, VUR-Z-013]` | `verify/gates/VUR-Z-014.sh` |
| `L5` | `[ ]` | `VUR-Z-015` | Wire `vrb2_veat` (`112B` Header + `148B` Signed Ed25519 `VEAT` + `32`-Bit `ZCap`), `subpage_cage`, and `wasm32_simd128` Into Live `vuro-build-zpk` CLI & Zero-Orphan Vuro Compiler Audit Gate (Triggered by Zroid `plt#PLT-012`) | `2,350 / loc<3400` | `[VUR-Z-006, VUR-Z-007, VUR-Z-009, VUR-Z-013]` | `verify/gates/VUR-Z-015.sh` |

```mermaid
flowchart LR
    VUR_Z_001["VUR-Z-001 [x]"]
    VUR_Z_002["VUR-Z-002 [x]"]
    VUR_Z_003["VUR-Z-003 [x]"]
    VUR_Z_004["VUR-Z-004 [x]"]
    VUR_Z_005["VUR-Z-005 [x]"]
    VUR_Z_006["VUR-Z-006 [x]"]
    VUR_Z_007["VUR-Z-007 [x]"]
    VUR_Z_008["VUR-Z-008 [x]"]
    VUR_Z_009["VUR-Z-009 [x]"]
    VUR_Z_010["VUR-Z-010 [x]"]
    VUR_Z_011["VUR-Z-011 [x]"]
    VUR_Z_012["VUR-Z-012 [ ]"]
    VUR_Z_013["VUR-Z-013 [ ]"]
    VUR_Z_014["VUR-Z-014 [ ]"]
    VUR_Z_015["VUR-Z-015 [ ]"]
    VUR_Z_001 --> VUR_Z_002
    VUR_Z_002 --> VUR_Z_003
    VUR_Z_002 --> VUR_Z_004
    VUR_Z_003 --> VUR_Z_005
    VUR_Z_004 --> VUR_Z_005
    VUR_Z_004 --> VUR_Z_006
    VUR_Z_006 --> VUR_Z_007
    VUR_Z_002 --> VUR_Z_008
    VUR_Z_004 --> VUR_Z_009
    VUR_Z_002 --> VUR_Z_010
    VUR_Z_008 --> VUR_Z_010
    VUR_Z_004 --> VUR_Z_011
    VUR_Z_006 --> VUR_Z_011
    VUR_Z_008 --> VUR_Z_011
    VUR_Z_010 --> VUR_Z_011
    VUR_Z_001 --> VUR_Z_012
    VUR_Z_002 --> VUR_Z_012
    VUR_Z_003 --> VUR_Z_012
    VUR_Z_005 --> VUR_Z_012
    VUR_Z_011 --> VUR_Z_012
    VUR_Z_012 --> VUR_Z_013
    VUR_Z_010 --> VUR_Z_014
    VUR_Z_013 --> VUR_Z_014
    VUR_Z_006 --> VUR_Z_015
    VUR_Z_007 --> VUR_Z_015
    VUR_Z_009 --> VUR_Z_015
    VUR_Z_013 --> VUR_Z_015
```
