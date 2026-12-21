# Zroid_Lang_Patch — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/blueprints/Zroid_Lang_Patch_Blueprint.md` (`blueprint_id: vuro_zroid_patch`, `sha256: b12c39bb116fecf7`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **11** | Accepted `[x]`: **11** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **28,900**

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
```
