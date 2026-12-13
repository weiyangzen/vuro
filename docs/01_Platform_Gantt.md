# 01_Platform — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/01_Platform_Blueprint.md` (`blueprint_id: plt`, `sha256: 5d34b7e11d8785dd`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **33** | Accepted `[x]`: **33** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **115,306**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L0` | `[x]` | `PLT-001` | Freeze 8-workload Oracle Harness (`W1-W8`), pinned Node/V8 & Bun baselines on `sansha-249`, and `B3_STATS=on` ABBA/BAAB runner | `3,304 / loc<3500` | `[top#M-001]` | `verify/gates/PLT-001.sh` |
| `L0` | `[x]` | `PLT-002` | Author canonical `Vuro` language spec + Lean 4 formal soundness contracts (`EffectSoundness`, `HandleSafety`) | `1,804 / loc<3000` | `[top#M-001]` | `lean:VuroFormal.core_soundness` |
| `L1` | `[x]` | `PLT-003` | Implement minimal cross-OS PAL (`< 3k LOC`: VM, futex/atomics, `io_uring`/IOCP/kqueue primitives, cross-target sysroot config) | `2,433 / loc<3000` | `[PLT-001]` | `verify/gates/PLT-003.sh` |
| `L1` | `[x]` | `PLT-004` | Build Zero-GC memory substrate (`Arena`, generational `Pool<T>/Handle<T>`, columnar `Table<T>` SoA slabs, Perceus FBIP, native UTF-8) | `3,018 / loc<4500` | `[PLT-002, PLT-003]` | `verify/gates/PLT-004.sh` |
| `L11` | `[x]` | `PLT-021` | Upgrade `Vuro v1.4` to General-Purpose Zero-GC App Language Core (monomorphized Generics & static Traits, Tagged Union ADTs + exhaustive `match`, zero-escape Closures, and stackless `async/await` lowering onto `PLT-019`; split from stdlib `PLT-025` under `b3ehive v3.2` empirical budgeting) | `3,900 / loc<4800` | `[top#M-007, PLT-011, PLT-013, PLT-019]` | `verify/gates/PLT-021.sh` |
| `L11` | `[x]` | `PLT-025` | Build `Vuro v1.4` NPM-Evicting Batteries-Included Zero-GC Stdlib (Perceus FBIP `Vec`/`HashMap`/`String`, linear-time RE2 Regex, `JsonValue`, `Date`/UTC, SHA/Ed25519/AEAD Crypto reuse, Schema validator, CLI parser & `vuro test` runner — split from `PLT-021` to replace 80% of micro-npm packages cleanly under `loc<4500`) | `3,600 / loc<4500` | `[top#M-007, PLT-004, PLT-014, PLT-021]` | `verify/gates/PLT-025.sh` |
| `L11` | `[x]` | `PLT-022` | Build Hermetic Zero-`postinstall` Package Manager & Content-Addressed `.vrb` (`VRB2`) Verified Module Format (`vuro.toml`, Merkle lockfile, compile-time `effect(...)` supply-chain firewall banning unauthorized FS/net access in dependencies, explicit 4-value `target_isa` enum, mandatory Ed25519 signature + static `effect(...)` trailer when capability-signed aligning with `top#M-012`, SRI SHA-384, DWARF/SourceMap symbols & `<50 ms` incremental HMR) | `3,750 / loc<4500` | `[top#M-007, PLT-015, PLT-020, PLT-021]` | `verify/gates/PLT-022.sh` |
| `L11` | `[x]` | `PLT-023` | Build Single-Source Batch W3C/WHATWG `WebIDL -> VuroWebABI v1` Spec Compiler (declarative codegen across DOM/Events, CSSOM, Canvas2D, WebGPU, Fetch/Streams/WebSocket/WebTransport, IndexedDB/OPFS, WebCrypto, WebAudio, Clipboard — eliminating `O(N)` hand-written bindings; split from `VuroUI` protocol `PLT-026` under `b3ehive v3.2` empirical budgeting) | `3,500 / loc<4500` | `[top#M-007, PLT-015, PLT-018, PLT-021]` | `verify/gates/PLT-023.sh` |
| `L11` | `[x]` | `PLT-026` | Build Columnar `VuroUI` Dirty-Patch Scene Protocol (`VUROSOA1` 64B-aligned 9-column binary codec with strict pairwise-disjoint `col_offsets` and finite-float validation, atomic `"VLS2"` zero-copy lease framing, and reactive `Signal<T>` diff packing aligning with `top#M-012` — split from `PLT-023`) | `2,850 / loc<4000` | `[top#M-007, PLT-015, PLT-021]` | `verify/gates/PLT-026.sh` |
| `L13` | `[x]` | `PLT-024` | Build Sovereign Capability-Signed `VuroRegistry` Protocol & `--pure-sovereign` Zero-JS/Zero-NPM Toolchain (`Vuro v2.0`: content-addressed Merkle package registry with mandatory static `effect` attestations + full-stack native/WebGPU/`.vrb` build mode emitting `0` bytes `.js`, `0` `package.json`, `0` `node_modules`) | `3,850 / loc<4800` | `[top#M-008, PLT-017, PLT-021, PLT-022, PLT-023, PLT-025, PLT-026]` | `verify/gates/PLT-024.sh` |
| `L15` | `[x]` | `PLT-027` | Unified `Vuro v1.5` Frontend & Typed `VuroHIR` Core (`Ring-0`, `0` External Crates): evolve ONE unified parser/typechecker/HIR (`18` exact keywords: `module/extern/struct/enum/fn/let/mut/inout/if/else/for/in/while/match/return/lease/effect/pre`), bidirectional local type inference & contextual numeric literals, built-in monomorphized `Table<T>::with_capacity` / `Pool<T>` / `Slice<T>` / `Buffer<u8>` / `SharedSlice<T>` (retiring per-struct `extern host fn vuro_table_new_*`), recursive flat-struct Auto-SoA flattening, simple flat ADTs + exhaustive `match` (rejecting recursive ADTs in `Table<T>` in favor of `Handle<T>`), monomorphized generics (`max_depth=16`), lambda-lifted non-escaping closures, built-in associative `reduce_sum`/`reduce_max` primitives, `effect(pure | io)`, lexical `lease(buf)`, plus 4 Lean 4 Anti-Cartesian Exclusion Laws pre-reserving unified `v2.0` (`async/await`, traits) slots cleanly | `4,745 / loc<4800` | `[top#M-014]` | `verify/gates/PLT-027.sh` |
| `L15` | `[x]` | `PLT-028` | Decidable `<15 ms` Linear-Interval Static Contract Checker & Structured JSON `fix_hint` Engine (`Ring-0`, `0` External Crates): `O(V*E)` interval/difference-logic abstract interpretation proving linear slice/loop bounds (`i + 1 <= len`), non-zero divisors, lexical `lease(buf)` non-aliasing (banning `detach`/`resize` inside `lease`), atomic-only `SharedSlice<T>` writes, and transitive `effect(pure)` at compile time in `<15 ms`; explicitly emits `checked_at_runtime` fallback guards + structured JSON diagnostics outside the decidable fragment unless `@verify(static_only)` is requested | `3,147 / loc<3800` | `[PLT-027]` | `verify/gates/PLT-028.sh` |
| `L16` | `[x]` | `PLT-029` | Unified Two-Tier Codegen Backends (`Tier C1` Zero-LLVM Pure-Rust `Wasm32` & `Tier C2` ISO C11 + Zero-`node-gyp` N-API Linker) & Real Executable `\0asm` `VRB2` Envelope (`Ring-0`, `0` External Crates): lower all `v1.5` unified HIR features cleanly to (a) genuinely Zero-LLVM `<50 ms` dead-stripped `\0asm\x01\x00\x00\x00` (`<= 10 KB` on core kernels) + `.d.ts`, (b) ISO C11 dev (`-O0/-O1`) & release (`cc -O3` honestly credited) native binaries + inline-300-line-header zero-`node-gyp` N-API v8 `.node` (`-undefined dynamic_lookup` / `--allow-shlib-undefined` / `node_api.def`), and (c) real executable `\0asm` `VRB2` envelopes verified by live Wasm instantiation (permanently retiring fake `b"VMOD"` SHA-256 line-hash packer) | `4,225 / loc<4800` | `[PLT-028]` | `verify/gates/PLT-029.sh` |
| `L16` | `[x]` | `PLT-033` | Ring-0 Pure-Rust General `VuroHIR -> WebGPU WGSL` Backend (`0` External Crates, `<50 ms` Zero-LLVM): lower general `@shader(workgroup = N)` `v1.5` pure-array `Table<T>`/`Slice<T>` element-wise transforms and built-in associative workgroup reductions directly from unified HIR expressions to standard `.wgsl` (`0` hardcoded benchmark templates, reusable by browser playground, 4-way differential fuzzer, and GPU leaf) | `3,079 / loc<3600` | `[PLT-028]` | `verify/gates/PLT-033.sh` |
| `L16` | `[x]` | `PLT-030` | Real Alive2-Style Opt-In Per-Program Translation Validation (`vuro build --verify-ir` / `@verify(tv)`) + Mandatory `20/20` Compiler Mutation-Kill Gate (`D5=B`): retire tautological hardcoded 4-int `tv_witness.rs` permanently; extract real lowered pre/post user HIR ASTs into a Lean 4 `bv_decide` / SMT equivalence checker proving optimization pass soundness over exact integer/SoA/bounded-loop fragments (emitting machine-verifiable certificate + honest `verified_fns/total_fns` and explicitly tagging non-verifiable `@fast_math` float fragments `SKIPPED`), gated by a mandatory 20-bug Compiler Mutation Suite (injecting 20 real miscompilation bugs across `hir`/`c11`/`wasm`/`wgsl` MUST fail `20/20`) | `4,203 / loc<4800` | `[PLT-029, PLT-033]` | `verify/gates/PLT-030.sh` |
| `L16` | `[x]` | `PLT-031` | Ring-1 Audited Production TLS/Crypto (`rustls`), Real `wasmtime` Tier-S2 `.vrb` Sandbox & `HitlSignedReceipt@0.3.0` (`es256-se | ed25519`) Conformance Library: retire hand-rolled non-RFC-8446 `tls13_stream.rs` (`0` X.509 validation) in favor of audited Apache-2.0/MIT `rustls + aws-lc-rs/ring + rustls-native-certs` verified against live HTTPS endpoints; bind real `wasmtime` AOT no-JIT for Tier-S2 untrusted remote `.vrb` (`\0asm`) execution; implement & golden-test `vuro:hitl-signed-receipt@0.3.0` verifying both low-S NIST P-256 (`es256-se`) and canonical RFC 8032 `ed25519` (`0` symmetric MAC, `0` GPL/AGPL SPDX gate) | `3,651 / loc<4200` | `[PLT-029]` | `verify/gates/PLT-031.sh` |
| `L16` | `[x]` | `PLT-032` | 1-Command CLI Distribution (`curl`/`brew`/`npx @vurolang/cli`, `<8 MiB`) & Real `<1.5 MiB` Compiler-in-Browser Wasm Build (`vuro-web-compiler`): compile unified `vuro_v15_unified` + `linear_contract_checker` + `vuro_v15_codegen` (`wasm32`) + `wgsl_backend` to `wasm32-unknown-unknown` (`<1.5 MiB` gzipped) for client-side zero-upload compilation on `vurolang.com`, retiring the 112-byte 3-export stub Wasm bundle permanently | `3,036 / loc<3600` | `[PLT-029, PLT-033]` | `verify/gates/PLT-032.sh` |
| `L2` | `[x]` | `PLT-005` | Build 32-thread parallel Rust frontend (acyclic module DAG, zero-sugar parser, MVS/type/effect/contract checker, JSON fix-hints) | `4,492 / loc<5000` | `[PLT-002]` | `verify/gates/PLT-005.sh` |
| `L2` | `[x]` | `PLT-006` | Build `VuroHIR` semantic optimizer (Deforestation loop fusion, auto-SoA layout transform, Perceus reuse insertion, `pure` dependency graph) | `3,810 / loc<5000` | `[PLT-004, PLT-005]` | `verify/gates/PLT-006.sh` |
| `L3` | `[x]` | `PLT-007` | Build decoupled typed textual MLIR emitter + 9950X3D2 parallel `mlir-opt`/LLVM driver (`-O0` Dev fast path & `-O3/ThinLTO/PGO` Release) | `3,652 / loc<4500` | `[PLT-006]` | `verify/gates/PLT-007.sh` |
| `L4` | `[x]` | `PLT-008` | Build Lean 4 finite-width executable state machines (`PoolU32`, `PerceusI32`, `IoReactor`, `SandboxLease`, `VuroCoreSem`) & export `coverage_obligations.json` | `4,007 / loc<4500` | `[top#M-004, PLT-002]` | `lean:VuroModel.model_soundness` |
| `L4` | `[x]` | `PLT-009` | Close V8 1:1 non-API runtime gaps: per-sandbox OOM quota, cooperative StackGuard loop watchdog, zero-copy `ExternalBufferLease`, IEEE/int edge semantics & hardened JSON/UTF-8 security validator | `3,347 / loc<4500` | `[top#M-004, PLT-004, PLT-008]` | `verify/gates/PLT-009.sh` |
| `L5` | `[x]` | `PLT-010` | Build Lean 4-guided lock-step state-machine fuzzer enforcing 100% reachable transition-cell coverage + 3-way semantic diff + ASan/UBSan/TSan/Miri hardening suite | `3,333 / loc<4800` | `[PLT-007, PLT-008, PLT-009, cio#CIO-001]` | `verify/gates/PLT-010.sh` |
| `L6` | `[x]` | `PLT-011` | Upgrade `Vuro` spec, frontend & `VuroHIR` to `v1.1–v1.2`: 12-width scalars (`u8..f16`), zero-alloc `Result<T, E>`+`?`, `SharedSlice<T>`, lexical `lease(buf)`, `extern host/webidl/wit`, `@export(napi|web|faas)`, `@shader`, static CSR `signal/derived`, 30-bit Perceus sticky & overflow-free bounds | `3,789 / loc<4500` | `[top#M-005, PLT-002, PLT-005, PLT-006]` | `verify/gates/PLT-011.sh` |
| `L6` | `[x]` | `PLT-012` | Build zero-dependency `VuroHIR -> C11` fallback backend (`< 2.5k LOC`), unified `vuro run`/`vuro build --backend auto|c11|mlir` CLI (sub-0.3s Mac/Linux zero-LLVM execution), and lightweight syntax/diagnostics LSP (`lsp_lite`) | `2,726 / loc<3500` | `[PLT-007, PLT-009, PLT-011]` | `verify/gates/PLT-012.sh` |
| `L6` | `[x]` | `PLT-013` | Prove Lean 4 Translation Validation for `VuroHIR` passes (Deforestation fusion, Auto-SoA columnar transform, Perceus 30-bit FBIP reuse) (`VuroHirTV.hir_passes_sound`, 0 `sorry`) + executable `vuro_hir_tv` pass validator | `2,574 / loc<4500` | `[PLT-008, PLT-011]` | `lean:VuroHirTV.hir_passes_sound` |
| `L9` | `[x]` | `PLT-014` | Build `Vuro v1.3` streaming `ByteCursor` & zero-copy SIMD header/boundary scanner kernels compiled via `VuroHIR` + Lean 4 TV (Apache-2.0 open core) | `3,234 / loc<4200` | `[top#M-006, PLT-011, PLT-012, PLT-013]` | `verify/gates/PLT-014.sh` |
| `L9` | `[x]` | `PLT-015` | Build `VuroHostABI v2` shared-memory ring IPC & cross-process `ExternalBufferLease` (`WebIDL/WIT -> VURO/Rust/C11` zero-copy host boundary) | `3,507 / loc<4000` | `[top#M-006, PLT-009, PLT-011, PLT-012]` | `verify/gates/PLT-015.sh` |
| `L9` | `[x]` | `PLT-016` | Build persistent mmap-backed `SoaStore<T>` columnar bridge (zero-copy `Table<T>` views over WAL/FTS/vector blocks with 30-bit Perceus sticky read pinning) | `4,218 / loc<4500` | `[PLT-015]` | `verify/gates/PLT-016.sh` |
| `L9` | `[x]` | `PLT-017` | Build real OS-level sandbox substrate (`macOS Seatbelt`, `Linux seccomp-bpf + Landlock + userns`, `Windows AppContainer` + Wasm/process memory guard) replacing in-process-only isolation | `4,349 / loc<4800` | `[PLT-003, PLT-009, PLT-015]` | `verify/gates/PLT-017.sh` |
| `L9` | `[x]` | `PLT-018` | Publish Apache-2.0/CC0 open protocol WIT IDLs (`SemanticMembrane.wit`, `HitlSignedReceipt.wit`, `AgentCapabilityManifest.wit`) — schemas & generated bindings only | `2,416 / loc<2500` | `[PLT-015]` | `verify/gates/PLT-018.sh` |
| `L9` | `[x]` | `PLT-019` | Build production multi-op async network & TLS 1.3 reactor (`io_uring`/`kqueue`/`IOCP` + TLS + SSRF-pinned DNS + DST deterministic replay, retiring 4-op `pal_uring.c` limit) | `3,890 / loc<4800` | `[PLT-003, PLT-015, PLT-017]` | `verify/gates/PLT-019.sh` |
| `L9` | `[x]` | `PLT-020` | Build Vibe-Coder & AI-Agent Zero-Friction Pack (`vuro check --json-fix` deterministic AST repair oracle for `>=98%` LLM 1-shot compile rate, `vuro-lsp` v1.3, local `vuro-mcp` boost server, `vuro-napi` v2 async bridge & `vuro vibe init` 1-command skill injector for Cursor/Claude/Antigravity/Windsurf) | `3,867 / loc<4500` | `[PLT-014, PLT-015, PLT-018]` | `verify/gates/PLT-020.sh` |

```mermaid
flowchart LR
    PLT_001["PLT-001 [x]"]
    PLT_002["PLT-002 [x]"]
    PLT_003["PLT-003 [x]"]
    PLT_004["PLT-004 [x]"]
    PLT_005["PLT-005 [x]"]
    PLT_006["PLT-006 [x]"]
    PLT_007["PLT-007 [x]"]
    PLT_008["PLT-008 [x]"]
    PLT_009["PLT-009 [x]"]
    PLT_010["PLT-010 [x]"]
    PLT_011["PLT-011 [x]"]
    PLT_012["PLT-012 [x]"]
    PLT_013["PLT-013 [x]"]
    PLT_014["PLT-014 [x]"]
    PLT_015["PLT-015 [x]"]
    PLT_016["PLT-016 [x]"]
    PLT_017["PLT-017 [x]"]
    PLT_018["PLT-018 [x]"]
    PLT_019["PLT-019 [x]"]
    PLT_020["PLT-020 [x]"]
    PLT_021["PLT-021 [x]"]
    PLT_025["PLT-025 [x]"]
    PLT_022["PLT-022 [x]"]
    PLT_023["PLT-023 [x]"]
    PLT_026["PLT-026 [x]"]
    PLT_024["PLT-024 [x]"]
    PLT_027["PLT-027 [x]"]
    PLT_028["PLT-028 [x]"]
    PLT_029["PLT-029 [x]"]
    PLT_033["PLT-033 [x]"]
    PLT_030["PLT-030 [x]"]
    PLT_031["PLT-031 [x]"]
    PLT_032["PLT-032 [x]"]
    PLT_001 --> PLT_003
    PLT_002 --> PLT_004
    PLT_003 --> PLT_004
    PLT_002 --> PLT_005
    PLT_004 --> PLT_006
    PLT_005 --> PLT_006
    PLT_006 --> PLT_007
    PLT_002 --> PLT_008
    PLT_004 --> PLT_009
    PLT_008 --> PLT_009
    PLT_007 --> PLT_010
    PLT_008 --> PLT_010
    PLT_009 --> PLT_010
    PLT_002 --> PLT_011
    PLT_005 --> PLT_011
    PLT_006 --> PLT_011
    PLT_007 --> PLT_012
    PLT_009 --> PLT_012
    PLT_011 --> PLT_012
    PLT_008 --> PLT_013
    PLT_011 --> PLT_013
    PLT_011 --> PLT_014
    PLT_012 --> PLT_014
    PLT_013 --> PLT_014
    PLT_009 --> PLT_015
    PLT_011 --> PLT_015
    PLT_012 --> PLT_015
    PLT_015 --> PLT_016
    PLT_003 --> PLT_017
    PLT_009 --> PLT_017
    PLT_015 --> PLT_017
    PLT_015 --> PLT_018
    PLT_003 --> PLT_019
    PLT_015 --> PLT_019
    PLT_017 --> PLT_019
    PLT_014 --> PLT_020
    PLT_015 --> PLT_020
    PLT_018 --> PLT_020
    PLT_011 --> PLT_021
    PLT_013 --> PLT_021
    PLT_019 --> PLT_021
    PLT_004 --> PLT_025
    PLT_014 --> PLT_025
    PLT_021 --> PLT_025
    PLT_015 --> PLT_022
    PLT_020 --> PLT_022
    PLT_021 --> PLT_022
    PLT_015 --> PLT_023
    PLT_018 --> PLT_023
    PLT_021 --> PLT_023
    PLT_015 --> PLT_026
    PLT_021 --> PLT_026
    PLT_017 --> PLT_024
    PLT_021 --> PLT_024
    PLT_022 --> PLT_024
    PLT_023 --> PLT_024
    PLT_025 --> PLT_024
    PLT_026 --> PLT_024
    PLT_027 --> PLT_028
    PLT_028 --> PLT_029
    PLT_028 --> PLT_033
    PLT_029 --> PLT_030
    PLT_033 --> PLT_030
    PLT_029 --> PLT_031
    PLT_029 --> PLT_032
    PLT_033 --> PLT_032
```
