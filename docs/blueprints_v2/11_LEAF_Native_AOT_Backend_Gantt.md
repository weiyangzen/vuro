# 11_LEAF_Native_AOT_Backend — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/blueprints_v2/11_LEAF_Native_AOT_Backend_Blueprint.md` (`blueprint_id: LEAF_Native_AOT_Backend`, `sha256: 2b94a32fa82b6885`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **3** | Accepted `[x]`: **3** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **11,350**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L3` | `[x]` | `V2-AOT-01` | Direct Cranelift Native Machine-Code Codegen & Zero-`clang` Linker Driver: lowers monomorphized Vuro `v2.0` HIR + stackless `async` state machines directly into Cranelift CLIF IR (`cranelift-codegen` + `cranelift-object`, Apache-2.0 with LLVM-exception), emits real object files for `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu` with embedded `vuro_rt_v1` static runtime & pure-Rust `lld`/system linker invocation (`0` C compiler needed!), and compiles 50-module apps in `< 200 ms`. Gate PASS builds & runs native executables on CI asserting `0` `cc`/`clang` invocations, identical stdout/exit codes vs Wasm across 60 language benchmarks, and valid Mach-O/PE/ELF headers. | `4,350 / loc<4800` | `[Vuro_V2_Master#V2-M-01, PLT_Vuro2_Core#V2-PLT-01, PLT_Vuro2_Core#V2-PLT-04]` | `verify/gates/V2-AOT-01.sh` |
| `L3` | `[x]` | `V2-AOT-02` | Native SIMD Auto-Vectorization, C-ABI `.a`/`.dylib`/`.dll` Export & DWARF/PDB Debug Info: emits NEON/AVX2/SVE SIMD instructions for SoA `Table<T>` parallel loops (plus optional `--release-llvm` LLVM-IR/MLIR LTO backend for peak throughput), exports C-ABI headers + static/shared libraries (`vuro build --crate-type cdylib/staticlib` for direct Rust/C/Swift FFI), and generates full DWARF v5 / CodeView PDB line-table & variable debug symbols. Gate PASS achieves `>= 3.5x` SIMD speedup on 1M-row SoA kernels vs scalar, links a Vuro `.a` into a C host cleanly, and verifies `lldb`/`gdb` source-line breakpoint resolution on `.vuro` lines. | `3,850 / loc<4600` | `[V2-AOT-01]` | `verify/gates/V2-AOT-02.sh` |
| `L4` | `[x]` | `V2-AOT-03` | 10,000-Trace Cross-Backend Differential Conformance (`Wasm` vs `C11` vs `Native AOT`) & Lean `--verify-ir` Gate: generates `10,000` randomized valid generic+async+SoA+saturating-cast programs, executes every program across `wasmtime`, `C11`, and `Native AOT` (`Cranelift` + `--release-llvm`), asserting `100%` bit-exact return/memory/trap parity (`0` UB, `0` divergences) AND `ASan/UBSan` zero-error cleanliness on generated native binaries. | `3,150 / loc<4000` | `[V2-AOT-02]` | `verify/gates/V2-AOT-03.sh` |

```mermaid
flowchart LR
    V2_AOT_01["V2-AOT-01 [x]"]
    V2_AOT_02["V2-AOT-02 [x]"]
    V2_AOT_03["V2-AOT-03 [x]"]
    V2_AOT_01 --> V2_AOT_02
    V2_AOT_02 --> V2_AOT_03
```
