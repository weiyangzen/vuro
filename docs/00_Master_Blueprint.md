# VURO — Master Blueprint (`top`)

```yaml
blueprint_id: top
role: master
same_name_gantt: docs/00_Master_Gantt.md
stable_id_pattern: ^M-\d{3}$
revision: v3.3
budget_enforcement: empirical
```

> **Philosophy (`v3.3` Verified-Core Reset — *Verify Upfront, Run Optimally.*)**: Abandon 1995 dynamic scripting baggage AND abandon verification theater; build ONE unified, zero-GC, pure-static `Vuro v1.5` Verified Kernel & Safe-Sandbox Language (`18` keywords, local type inference, built-in `Table<T>` Auto-SoA, simple flat ADTs, monomorphized generics, non-escaping closures, decidable `<15 ms` linear-interval `pre` checker, lexical `lease(buf)`, `effect(pure|io)`, and real opt-in Alive2-style `--verify-ir` translation validation gated by a `20/20` compiler mutation suite) lowering cleanly into genuinely Zero-LLVM `<50 ms` `Wasm32`/`WGSL`, release ISO C11/zero-`node-gyp` N-API, and general Auto-SoA/Warp-Reduce PTX — 100% standalone Apache-2.0 across open platforms, with unified `VuroHIR` + 4 Lean 4 Anti-Cartesian Exclusion Laws pre-reserved for future `v2.0` (`async/await`, traits, dynamic stdlib).

## Frozen `DECIDE` Ledger

```text
DECIDE project_name=VURO because concise, AI-native, signals Vector-Effect-Execution surpassing V8; else rename before Wave 1
DECIDE dyn_lane=none because removing legacy dynamic JS eliminates tracing GC, JIT/W^X, UTF-16, and cross-heap bridges; else offline b3ehive learn transform + C-ABI/Wasm FFI
DECIDE compiler_spine=rust_hir_plus_decoupled_textual_mlir because unlocks full LLVM -O3/AVX-512 + MLIR fusion + GPU (CUDA/SPIR-V/Naga) with 2s Rust builds and FileCheck auditability; else melior C-API
DECIDE build_host=sansha-249_9950x3d2 because 16C/32T 192MiB L3 V-Cache + AVX-512 + 2xRTX3090 runs parallel builds, cross-OS LLVM linking, and GPU oracles natively; else any >=8C Linux host
DECIDE memory_paradigm=route_x_mvs_pool_arena because Value Types + Pool<T>/Handle<T> + Lexical Arena + Perceus FBIP eliminates GC pauses, cycle leaks, and Rust 'a lifetime complexity; else explicit weak RC
DECIDE surface_paradigm=ai_native_canonical_zero_sugar because agents generate and verify code under mechanical oracles; one canonical form + local effect/contract headers minimizes token entropy; else none viable
DECIDE target_arena=full_spectrum_8_workloads because cold start, memory density, I/O/JSON, ECS/SoA, SIMD, multi-core, GPU, and self-compile speed reinforce one unified IR; else narrow to backend-only
DECIDE co_design=monorepo_3tier_stack because language invariants and MLIR lowering passes must co-evolve under b3ehive Law 1; else split repos
DECIDE w6_1t_target_calibration=18.0x_roofline_grounded because measured 9950X3D2 96MiB L3 V-Cache read-only gather roofline on 8-core CCD0 is 6.884ms (22.0x vs V8 1T 151.63ms) and dual-CCD Infinity Fabric barrier roofline is 5.56ms (27.3x) — canon L-001; VURO 19.16x [18.63x, 19.70x] hits 87% of hardware ceiling while W6_pool clears >=6.0x at 8.17x [7.32x, 9.13x]; else scale W6 graph > 256MiB DRAM-bound
DECIDE wave3_roi_scope=v8_1to1_gap_plus_lean4_mbt_plus_hotplug because in non-trivial web/Node/edge/AI workloads V8 consumes 75-99% while browser HTML/CSS/DOM is negative ROI; 1:1 V8 learn exposes non-API invariants (OOM quotas, StackGuard interrupts, ArrayBuffer detach leases, NaN/overflow, JSON DoS) that Lean 4 executable state machines turn into 100% transition coverage obligations; else build browser from scratch (rejected)
DECIDE pluggability_strategy=napi_and_web_bridges because zero-copy N-API (.node) and Wasm+WGSL (.mjs/.d.ts) drop directly into existing Node/Bun/Electron/Chrome hosts with <5k LOC per bridge and zero v8.h C++ ABI coupling; else implement 250k LOC dynamic ECMA-262 VM
DECIDE web_browser_readiness=webidl_wit_bindgen_plus_reactive_soa because future browser & web-API velocity requires declarative WebIDL/WIT->VURO instant API codegen (emitting typed Vuro effect headers, Chrome .mjs/.d.ts glue, native browser C-ABI host stubs, and Lean 4 contract stubs) paired with web-dev-friendly zero-GC fine-grained Signal<T>/Handle<Node> SoA scene trees targeting both --target web today and --target native future VURO browsers; else manual per-API bindings
DECIDE wave4_dogfood_single_source_of_truth=replace_handwritten_prototypes_with_vx because keeping 64k LOC of hand-written C11/CUDA/Wasm prototypes disconnected from .vuro creates a prototype museum; every backend opened in v1.1-v1.2 MUST compile real .vuro kernels and retire hand-written prototype kernels while keeping every single subsystem strictly <100k LOC and every item <5k LOC; else permanent language-engine split
DECIDE wave4_tri_backend_zero_friction=c11_fallback_plus_pure_rust_wasm_plus_mlir20_turbo because local Mac/Linux developers without 2GB LLVM-20 must run vuro run/build in <0.3s via zero-dep VuroHIR->C11 and emit ultra-tiny .wasm via pure-Rust VuroHIR->Wasm32, while LLVM/MLIR-20/CUDA hosts auto-engage full AVX-512/PTX turbo; else high local onboarding cliff
DECIDE wave4_formal_boundary=tcb_plus_vurohir_translation_validation because extending Lean 4 one layer up to verify VuroHIR Deforestation, Auto-SoA, and Perceus 30-bit reuse passes delivers unique end-to-end soundness in <10k LOC without CompCert-scale >100k LOC machine-backend bloat; else runtime-only TCB
DECIDE anti_cartesian_migration_matrix=one_adapt_pipeline_times_6x6_orthogonal_showcases because building N separate demo harnesses × M targets explodes O(N*M) glue; one single-source `vuro adapt` pipeline emitting (.node, .wasm+.mjs, .vrb) + ABBA/BAAB SpeedupReceipt drives 36 (6 domains × 6 archetypes) real-world showcases and both in-browser Wasm + OS-sandboxed online adaptation services in O(N+M); else unmaintainable demo zoo
DECIDE post_npm_eviction_strategy=embrace_3tier_then_absorb_hermetic_then_pure_sovereign because banning npm on Day 1 starves adoption while wrapping node_modules forever preserves postinstall malware and V8 GC tax; Stage 1 bridges dynamic npm via Tier-C glue, Stage 2 evaporates 80% micro-deps via batteries-included stdlib + `vuro absorb` AOT vendor-compile, and Stage 3–4 enforces zero-postinstall capability-signed `VuroRegistry` + `--pure-sovereign` (0 bytes .js, 0 package.json); else permanent JS/npm parasitism
DECIDE open_seam_semver_and_golden_vectors=immutable_wit_packages_plus_c11_abi_manifest because external embedders suffered wire/schema drift when consuming un-tagged HEAD without golden vectors; published `vuro:*@0.1.0` WIT packages are never mutated in place (breaking additions advance to `@0.2.0`), every release cuts an annotated SemVer git tag (`v1.3.x`, `v1.4.x`, `v2.0.x`), ships `docs/open_seams/abi_manifest_*.json` + `staticlib`/`cdylib` archives + C11/Rust cross-language wire vectors (`vuro_shm_ring_hdr_t` 192B `"VURORING"`, `vuro_buffer_lease_v2_t` 64B `"VLS2"`, RFC 8032 Ed25519 HITL/manifest domain tags with zero symmetric MAC fallback); else manual prose tracking (rejected)
DECIDE dyn_lane_vs_external_tier_c_clarification=zero_gc_inside_vurocore_external_host_for_tier_c because `DECIDE dyn_lane=none` forbids embedding a dynamic JS VM or tracing GC inside `VuroCore`, whereas Wave 6 `MIG-007` Tier-C fallback strictly delegates residual dynamic JS externally to the caller's existing JS host over `VuroHostABI v2`/N-API/ESM bridges; else ambiguous runtime boundary
DECIDE embedder_async_sandbox_and_pinned_tls_abi=persistent_worker_fd_pass_plus_atomic_pinned_tls_c11 because `platform/os_sandbox/include/vuro_os_sandbox.h:113-119` exposes only synchronous blocking `vuro_sandbox_exec` (no persistent worker lifecycle, inherited shared-memory fd passing, async hard-terminate handle, or live Windows `CreateAppContainerProfile` execution probe) and `platform/async_net_tls/include/vuro_async_net_tls.h:66-95` exposes only string IP checking plus raw record seal/open (leaving DNS-rebinding TOCTOU and no TLS 1.3 handshake/X.509/SNI/ALPN/custom-CA C11 API); `v1.3.1` extends both C11 headers cleanly while preserving fail-closed kernel isolation assertions; else embedders duplicate sandbox and TLS substrates
DECIDE vrb_isa_discriminator_and_signature_trailer=explicit_isa_enum_ed25519_trailer_disjoint_soa_neutral_uri because downstream module hosts cannot safely execute opaque bytecode payloads or honor a capability-signed flag lacking signer metadata, and columnar UI decoders must reject overlapping `col_offsets`; `v1.4` freezes `VRB2` with an explicit `target_isa` enum (`wasm32_mvp_simd`, `native_aot_arm64`, `native_aot_x86_64`, `vurohir_bc`), mandatory Ed25519 signature + static `effect(...)` attestation trailer when capability-signed, pairwise-disjoint 64B-aligned `VUROSOA1` 9-column dirty-patch verification, `application/vnd.vuro.vrb` / `application/vuro` MIME + `Vary: Accept` profile, and a product-agnostic configurable `host_launch_uri_template` (e.g. `web+vrb://`) for online adaptation tooling; else unilateral downstream wire forks
DECIDE empirical_loc_wave6_wave7_audit=calibrate_and_split_before_wave6_claim because `blueprint_stack.json` currently defaults to legacy `cap_only` budgeting while Wave-5 actuals in `verify/waves/wave5_receipt.json` average 3,445 LOC per single-responsibility crate (24,114 LOC / 7 crates) and open Wave 6-7 items (`PLT-021`, `PLT-023`, `MIG-006..010`) bundle broad multi-subsystem scopes under `loc<4800`; `M-013` calibrates `est_loc` + `estimate_basis` and splits any `>4,800`-LOC monolith prior to enabling `budget_enforcement: "empirical"`; else paper-budget overrun during execution
DECIDE v33_d1_unified_v15_kernel_first=one_pipeline_18kw_v15_pre_reserving_v20_slots because live `b3ehive v3.3` well-v1 hostile review caught disconnected `vuro_v14_core` (`parser.rs` `skip_until`), line-hash `VMOD` `.vrb`, `{ return seed; }` `MIG-010` stubs, and Rust-as-Vuro `MIG-008` kernels; `vuro` locks ONE unified `frontend -> VuroHIR -> {Wasm32, WGSL, C11, PTX}` compiler delivering a cohesive `18`-keyword `v1.5` Verified Kernel & Safe-Sandbox Core (bidirectional local type inference, contextual literals, built-in `Table<T>::with_capacity`, flat structs Auto-SoA, flat ADTs, monomorphized generics `max_depth=16`, lambda-lifted non-escaping closures, decidable `O(V*E)` `<15 ms` linear-interval `pre` checker with `checked_at_runtime` fallback, and pure-array `@shader` WGSL + Auto-SoA/Warp-Reduce PTX), while pre-reserving unified `VuroHIR` slots + 4 Lean 4 Anti-Cartesian Exclusion Laws (`Table<T> x recursive ADT`, `lease x await`, `@shader x {io,async,heap}`, `SharedSlice x non-atomic`) so future `v2.0` (`async/await`, traits, dynamic stdlib) layers cleanly without dialect forks; else hollow prototype museum or 0.1x bloodbath against Rust/Go/TS
DECIDE v33_d2_ring0_ring1_dependency_split=zero_dep_core_tcb_plus_audited_ring1_iron because dogmatic repo-wide `0 external crates` forced hand-rolled non-RFC-8446 `tls13_stream.rs` (`0` X.509 validation), incomplete hand-rolled TS parsing, and 112B stub Wasm; Ring-0 (`frontend`, `hir`, `c11_backend`, `wasm_backend`, `wgsl_backend`, `ptx_backend`, `runtime_mem`, `hardening`, `host_abi_v2`, `os_sandbox`) stays strictly `0` external crates, while Ring-1 permits SPDX-gated Apache-2.0/MIT/BSD production iron (`0` GPL/AGPL: `rustls + aws-lc-rs/ring + rustls-native-certs`, `oxc_parser`, `wasmtime/wasmi`) and demotes MLIR out of core requirements; else un-auditable security surface
DECIDE v33_d3_open_platform_independence=100pct_standalone_apache2_open_vrb because gating any `.vuro`/`.vrb` feature behind a closed proprietary runtime recreates the Dartium/Flash death spiral; Apache-2.0 `weiyangzen/vuro` delivers 100% of its value on standard Node/Bun (`.node`), Chrome/Safari/Firefox (`.wasm` + `.wgsl` + `.d.ts`), Linux/macOS/Windows CLI & Edge FaaS, and CUDA/WebGPU, with `.vrb` repositioned as an open OCI-style signed `\0asm\x01\x00\x00\x00` / native capability envelope executable in standard `wasmtime` / Node / Browser runtimes; else ecosystem boycott
DECIDE v33_d5_real_verify_ir_and_mutation_gate=alive2_style_opt_in_tv_plus_20of20_mutation_kill because `tv_witness.rs:83-168` hardcoded 4 integer `BodyRow` rows and fabricated Perceus ops (`19/19 TV_PASS` verification theater); `v3.3` separates Lean 4 TCB + algebraic pass proofs from real opt-in per-program `vuro build --verify-ir` (`@verify(tv)` using Lean 4 `bv_decide`/SMT over real lowered user HIR, reporting `verified_fns/total_fns` and tagging non-verifiable `@fast_math` float fragments `SKIPPED`), paired with `10,000+` 4-way cross-backend differential fuzzing (`C11 == Wasm32 == WGSL == RefEval`, plus `PTX == RefEval`) and a mandatory `20/20` Compiler Mutation-Kill Gate; else fatal HN/PL-community backlash
DECIDE v33_honest_twotier_build_and_phased_waves=zero_llvm_c1_vs_cc_o3_c2_and_waves_abc because claiming `Zero-LLVM <100ms` alongside `clang -O3` Rust parity is contradictory, and dumping all 5 Hero proofs into one headline triggers skepticism; Tier C1 is genuinely Zero-LLVM (`<50 ms` pure-Rust `Wasm32`/`WGSL` + dev C11 `-O0/-O1`), Tier C2 explicitly credits host `cc`/`clang`/`gcc -O3` (`~200-600 ms`), Hero 2 equalizes Class A in-process (`PSS+RSS+VSZ`, Tier S1 untrusted `.vuro` compiled by trusted `vuroc` vs Tier S2 untrusted `.vrb` in `wasmtime`) against Class B OS/container, Hero 1 includes stripped `no_std` Rust + Zig, Hero 4 reports full E2E FFI curves alongside real production RFC 5322/MIME + zero-XSS HTML sanitizer dogfooding, and launches sequence strictly as Wave A (Hero 1+2 + Where Vuro Loses) -> Wave B (Hero 5 + `VuroEval-50` 4-LLM symmetric `pass@3`) -> Wave C (Hero 3+4 + general Auto-SoA/Warp-Reduce PTX vs CUDA C++); else self-inflicted credibility collapse
```

## Major `v3.3` Constitutional Revision Matrix (`keep` vs `quarantine/rebuild` — Preserving `59 [x]` Immutability)

| Subsystem | Prior Status (`59 [x]`) | `v3.3` Disposition | Mandatory Non-Regression / Replacement Oracle |
|---|---|---|---|
| **Wave 1–4 `v1.2` Compiler Core (`frontend`, `hir`, `c11_backend`, `wasm_backend`)** | `[x]` Real | **`KEEP & EVOLVE`** (`PLT-027..029`) | Unified in-place into `v1.5` 18-keyword compiler; zero dialect forks |
| **Lean 4 TCB (`VuroFormal`, `VuroModel`) + `89/89` MBT + `os_sandbox` + `host_abi_v2`** | `[x]` Real | **`KEEP`** (Ring-0 `0` deps) | Non-regression TCB + 4 new Anti-Cartesian Exclusion theorems |
| **Disconnected `vuro_v14_core`, `VMOD` line-hash `debug_hmr.rs`, `{ return seed; }` `apps_12.rs`, Rust-as-Vuro `MIG-008`, 112B stub `wasm_bundle.rs`, comment-only `partition.rs`** | `[x]` Hollow / Mock | **`QUARANTINE & REBUILD`** (`M-014`, `PLT-027..032`, `CIO-008`, `MIG-011..014`) | Transparent Release Erratum on `v1.4.0`/`v2.0.0`; replaced by out-of-process `.vuro`-compiled execution oracles (`0` Rust-as-Vuro) |
| **Tautological 4-int `tv_witness.rs` (`19/19 TV_PASS`)** | `[x]` Tautological | **`QUARANTINE & REBUILD`** (`PLT-030`) | Real Alive2-style `--verify-ir` (`@verify(tv)`) + mandatory `20/20` Compiler Mutation-Kill Gate |
| **Hand-rolled `tls13_stream.rs` (`0` X.509 validation)** | `[x]` Incomplete | **`REPLACE WITH RING-1`** (`PLT-031`) | Audited `rustls + aws-lc-rs/ring + rustls-native-certs` verified against live HTTPS + canonical `HitlSignedReceipt@0.3.0` (`es256_se | ed25519`) |
| **Hardcoded PTX templates `KernelKind::FusedStencilVSearch` / `BlockPartialReduce`** | `[x]` Template Hack | **`QUARANTINE & REBUILD`** (`PLT-033`, `GPU-005..006`) | 100% general pure-array WGSL (`Wave A`) + Auto-SoA/Warp-Reduce PTX (`Wave C`, `0` benchmark templates) |
| **TC39 36-case toy Test262 & required MLIR-20 dependency** | `[x]` Overreach | **`DROP FROM v1.5 CORE`** (`MIG-011`, `PLT-029`) | Replaced by `10,000+` 4-way differential fuzzing (`C11 == Wasm32 == WGSL == RefEval`); MLIR demoted to optional Linux plugin |

## Open-Seam `v1.3–v2.0` Release & Conformance Summary (`b3ehive v3.2` `empirical`)

| Tag | Gating Item(s) | Frozen Apache-2.0 Seam Artifact | Key Wire / ABI Invariant |
|---|---|---|---|
| `v1.3.x` | `M-010` (`L11`) | `docs/open_seams/abi_manifest_v1_3.json`, `staticlib`+`cdylib`, `vuro:*@0.2.0` WIT + golden vectors | 192B 3-cache-line `"VURORING"`, 64B atomic `"VLS2"` lease (`aba_gen`), immutable `@0.1.0`, RFC 8032 Ed25519 HITL (`vuro.hitl.receipt.v2\0`, `0` symmetric MAC) |
| `v1.3.1` | `M-011` (`L11`) | `docs/open_seams/embedder_runtime_abi_v1_3_1.md` | `PLT-017` persistent worker spawn + inherited shm fd + `!Terminate` + `require_kernel_isolation()` + live Windows AppContainer probe; `PLT-019` atomic `vuro_net_tcp_connect_pinned` + TLS 1.3 handshake/X.509/SNI/ALPN/custom-CA C11 ABI |
| `v1.4.x` | `M-012`, `M-013`, `M-008` (`L12`) | `docs/open_seams/vrb_webabi_vuroui_v1_4.json`, `PLT-021..023`, `PLT-025..026`, `MIG-006..009` | `VRB2` explicit 4-value `target_isa` enum (`wasm32_mvp_simd`/`native_aot_arm64`/`native_aot_x86_64`/`vurohir_bc`) + mandatory Ed25519 signature & static `effect(...)` trailer when capability-signed; pairwise-disjoint 64B `VUROSOA1` 9-column patch; `application/vnd.vuro.vrb` MIME + `Vary: Accept`; configurable neutral `host_launch_uri_template` (`web+vrb://`) |
| `v2.0.x` | `M-009` (`L14`) | `PLT-024`, `MIG-010`, `59/59` `StackCert.lean` | Capability-signed zero-`postinstall` `VuroRegistry` & `--pure-sovereign` zero-JS/zero-NPM build mode (`0` bytes `.js`, `0` `node_modules`) |

> **Additive `owned_paths` Policy**: Appended open-seam items `M-010`, `M-011`, `M-012`, and `M-013` own fresh companion directories so accepted `[x]` baselines stay immutable; any promotion into existing `platform/open_idls/`, `platform/os_sandbox/`, or `platform/async_net_tls/` directories lands through explicit `dag_ordered` child platform items.

## Checklist

- [x] [M-001] Execute 7-repo surgical `b3ehive learn` (`depth=why`) and lock `canon/manifest.tsv` plus `instruments.tsv`
  - layer: L0
  - depends_on: []
  - owned_paths: docs/learn/, canon/manifest.tsv, canon/excerpts/, instruments.tsv, verify/gates/M-001.sh
  - oracle: verify/gates/M-001.sh
  - tier: T1
  - budget: loc<3000
  - est_loc: 1147
  - estimate_basis: measured exclusive disk LOC: docs/learn non-v8_deep 631 + canon/excerpts 460 + manifest/instruments 21 + verify/gates/M-001.sh 35 (7 learned repos)
  - source_files: 7
  - canon: [C-V8, C-ZIG, C-MVS, C-KOKA, C-MLIR, C-SOA, C-TB]

- [x] [M-002] Wave 1 Closure: accept `W1/W2/W4/W8` full-spectrum baseline beats on `sansha-249` (cold start, density, SoA/SIMD, parallel self-compile)
  - layer: L4
  - depends_on: [M-001, plt#PLT-007, cio#CIO-003]
  - owned_paths: verify/waves/wave1_receipt.json, verify/gates/M-002.sh
  - oracle: verify/gates/M-002.sh
  - tier: T2
  - budget: loc<1000
  - est_loc: 172
  - estimate_basis: measured disk LOC across 2 files: verify/waves/wave1_receipt.json + verify/gates/M-002.sh
  - canon: [C-V8, C-MLIR, C-SOA]

- [x] [M-003] Wave 2 Full-Spectrum Closure: accept all 8 oracles (`W1-W8`), Lean 4 `StackCert`, and cross-OS release artifacts from `sansha-249`
  - layer: L4
  - depends_on: [M-002, cio#CIO-004, gpu#GPU-003, mig#MIG-003]
  - owned_paths: verify/waves/wave2_receipt.json, formal/StackCert.lean, verify/gates/M-003.sh
  - oracle: verify/gates/M-003.sh
  - tier: T3
  - budget: loc<1500
  - est_loc: 598
  - estimate_basis: measured disk LOC across 3 files: verify/waves/wave2_receipt.json + formal/StackCert.lean + verify/gates/M-003.sh
  - canon: [C-V8, C-ZIG, C-MLIR, C-TB]

- [x] [M-004] Execute 1:1 `b3ehive learn` (`depth=why`) across 16 core V8 source files (8 subsystems) and synthesize VURO-vs-V8 gap & Lean 4 obligation matrix
  - layer: L4
  - depends_on: [M-001, M-003]
  - owned_paths: docs/learn/files/v8_deep/, docs/learn/v8_gap_matrix.md, verify/gates/M-004.sh
  - oracle: verify/gates/M-004.sh
  - tier: T2
  - budget: loc<4500
  - est_loc: 1324
  - estimate_basis: measured disk LOC across 22 files: docs/learn/files/v8_deep 1254 + v8_gap_matrix.md 41 + verify/gates/M-004.sh 29 (16 core V8 source files)
  - source_files: 16
  - canon: [C-V8]

- [x] [M-005] Wave 3 Closure: accept 100% Lean 4 state-machine transition coverage (`PLT-010`), hardened platform (`PLT-009`), live Node N-API (`CIO-005`) & Web Wasm/WGSL (`MIG-004`) hot-plug bridges, and 27/27 `StackCert.lean`
  - layer: L5
  - depends_on: [M-004, plt#PLT-010, cio#CIO-005, mig#MIG-004]
  - owned_paths: verify/waves/wave3_receipt.json, formal/StackCert.lean, verify/gates/M-005.sh
  - oracle: verify/gates/M-005.sh
  - tier: T3
  - budget: loc<1500
  - est_loc: 553
  - estimate_basis: measured disk LOC across 3 files: verify/waves/wave3_receipt.json + formal/StackCert.lean + verify/gates/M-005.sh
  - canon: [C-V8, C-MVS, C-KOKA, C-TB]

- [x] [M-006] Wave 4 Dogfood & Translation-Validation Closure: accept `.vuro` v1.1–v1.2 single-source-of-truth replacements across Edge/N-API (`CIO-006`), GPU `@shader` (`GPU-004`), and pure-Rust Wasm Web Demo (`MIG-005`), Lean 4 `VuroHirTV.hir_passes_sound` (`PLT-013`), and 34/34 `StackCert.lean`
  - layer: L8
  - depends_on: [M-005, plt#PLT-013, cio#CIO-006, gpu#GPU-004, mig#MIG-005]
  - owned_paths: verify/waves/wave4_receipt.json, formal/StackCert.lean, verify/gates/M-006.sh
  - oracle: verify/gates/M-006.sh
  - tier: T3
  - budget: loc<1500
  - est_loc: 634
  - estimate_basis: measured disk LOC across 3 files: verify/waves/wave4_receipt.json + formal/StackCert.lean + verify/gates/M-006.sh
  - canon: [C-V8, C-MVS, C-KOKA, C-MLIR, C-SOA]

- [x] [M-007] Wave 5 Open-Core Systems & Vibe-Coder AI Tooling Closure (`Vuro v1.3`): accept Apache-2.0 `VuroHostABI v2` (`PLT-015`), streaming SIMD byte cursors (`PLT-014`), persistent `SoaStore` (`PLT-016`), real OS sandboxing (`PLT-017`), open protocol WIT IDLs (`PLT-018`), async TLS/TCP reactor (`PLT-019`), Vibe-Coder & AI-Agent zero-friction pack (`PLT-020`), and 42/42 Wave-5 `StackCert.lean`
  - layer: L10
  - depends_on: [M-006, plt#PLT-014, plt#PLT-015, plt#PLT-016, plt#PLT-017, plt#PLT-018, plt#PLT-019, plt#PLT-020]
  - owned_paths: verify/waves/wave5_receipt.json, formal/StackCert.lean, verify/gates/M-007.sh
  - oracle: verify/gates/M-007.sh
  - tier: T3
  - budget: loc<1500
  - est_loc: 386
  - estimate_basis: measured disk LOC across 3 files: verify/waves/wave5_receipt.json + formal/StackCert.lean + verify/gates/M-007.sh
  - canon: [C-V8, C-MVS, C-KOKA, C-ZIG, C-SOA]

- [x] [M-010] Open-Seam `v1.3` Release Freeze, Machine-Readable ABI Manifest & Cross-Language Wire Conformance Bundle (cut annotated SemVer tag `v1.3.x`, emit `docs/open_seams/abi_manifest_v1_3.json` with SHA-256 digests + `NOTICE` provenance, export `staticlib`+`cdylib` C11 archives for `PLT-015`/`PLT-017`/`PLT-018`/`PLT-019`, evolve canonical `vuro:*@0.2.0` WIT specs preserving RFC 8032 Ed25519 signatures, typed errors, `clock-skew-future`, `origin-hash`, `parent-id`, `hitl-receipt-nonce`, and `vuro.hitl.receipt.v2\0` domain tag without mutating `@0.1.0`, and verify C11/Rust golden vectors for 192B `"VURORING"` + 64B `"VLS2"` atomic lease)
  - layer: L11
  - depends_on: [M-007, plt#PLT-015, plt#PLT-017, plt#PLT-018, plt#PLT-019]
  - owned_paths: docs/open_seams/abi_manifest_v1_3.json, verify/open_seam_conformance/, verify/gates/M-010.sh
  - oracle: verify/gates/M-010.sh
  - tier: T2
  - budget: loc<2800
  - est_loc: 2100
  - estimate_basis: 600 LOC manifest+tag script + 1,000 LOC C11/Rust golden-vector conformance harness + 500 LOC WIT @0.2.0 bundle vs platform/open_idls 2,276 LOC in verify/waves/wave5_receipt.json
  - canon: [C-V8, C-MVS, C-ZIG]

- [x] [M-011] Embedder Runtime C11 ABI Completeness (`v1.3.1`): extend `PLT-017` C11 ABI with non-blocking persistent sandboxed worker spawn + inherited `VuroShmHandle` fd / Windows `HANDLE` passing + async `!Terminate` watchdog handle + `vuro_sandbox_require_kernel_isolation()` assertion + live Windows `CreateAppContainerProfile` execution check, and extend `PLT-019` C11 ABI with atomic DNS-pinned TCP connect (`vuro_net_tcp_connect_pinned`) + TLS 1.3 handshake/X.509 cert-chain/SNI/ALPN/custom-Root-CA verification exports
  - layer: L11
  - depends_on: [M-010, plt#PLT-017, plt#PLT-019]
  - owned_paths: docs/open_seams/embedder_runtime_abi_v1_3_1.md, verify/embedder_abi_conformance/, verify/gates/M-011.sh
  - oracle: verify/gates/M-011.sh
  - tier: T3
  - budget: loc<3800
  - est_loc: 2900
  - estimate_basis: 1,100 LOC persistent worker fd-pass C11 layer (vs 4,110-LOC platform/os_sandbox) + 1,200 LOC pinned-DNS/TLS PKI C11 exports (vs 3,689-LOC platform/async_net_tls in wave5_receipt.json) + 600 LOC spec & conformance tests
  - canon: [C-V8, C-TB, C-ZIG]

- [x] [M-012] Open-Seam `v1.4` `.vrb` Module Envelope, `VuroWebABI v1`, `VuroUI` Columnar Layout & Content-Negotiation Spec Freeze: lock `VRB2` binary schema with explicit `target_isa` enum (`wasm32_mvp_simd`/`native_aot_arm64`/`native_aot_x86_64`/`vurohir_bc`), mandatory Ed25519 signature + static `effect(...)` attestation trailer whenever capability-signed, SRI SHA-384 vectors, pairwise-disjoint 64B-aligned `VUROSOA1` 9-column dirty-patch vectors (explicitly rejecting overlapping `col_offsets`), `application/vnd.vuro.vrb` / `application/vuro` MIME + `Vary: Accept` negotiation profile, and product-agnostic configurable `host_launch_uri_template` (`web+vrb://`) for `MIG-009`
  - layer: L12
  - depends_on: [M-010, plt#PLT-022, plt#PLT-023, plt#PLT-026]
  - owned_paths: docs/open_seams/vrb_webabi_vuroui_v1_4.json, verify/open_seam_v14_vectors/, verify/gates/M-012.sh
  - oracle: verify/gates/M-012.sh
  - tier: T2
  - budget: loc<2800
  - est_loc: 2050
  - estimate_basis: 700 LOC JSON/binary wire spec + 950 LOC VRB2/VUROSOA1 negative overlap & signature conformance vectors + 400 LOC MIME/URI-template gate script (anchored to 2,276-LOC platform/open_idls)
  - canon: [C-V8, C-MVS, C-SOA]

- [x] [M-013] `b3ehive v3.2` Empirical LOC Variance & Pre-Claim Decomposition Gate (verify active `budget_enforcement: "empirical"` across `59` items after Wave-6 splits `PLT-021`/`PLT-025` & `PLT-023`/`PLT-026`, record `docs/open_seams/empirical_loc_audit_w6_w7.json` grounded in Wave-5 actuals `24,114 LOC / 7 crates = 3,445 LOC/crate`, and split any `MIG-007..010` item whose live prototype exceeds `90%` of its `loc<4800` cap under `validate_blueprint_stack.py --strict-budget`)
  - layer: L11
  - depends_on: [M-007]
  - owned_paths: docs/open_seams/empirical_loc_audit_w6_w7.json, verify/gates/M-013.sh
  - oracle: verify/gates/M-013.sh
  - tier: T1
  - budget: loc<1200
  - est_loc: 650
  - estimate_basis: 9 open Wave 6-7 items + 4 open-seam items audited in JSON (~400 LOC) plus strict-budget verification script (~250 LOC) anchored to verify/waves/wave5_receipt.json
  - canon: [C-ZIG, C-TB]

- [x] [M-008] Wave 6 General-Purpose Language, Orthogonal `6×6` Migration Matrix & Online Vibe-Coder Adaptation Closure (`Vuro v1.4`): accept open-seam `v1.3`/`v1.4`, embedder C11 ABI & empirical LOC variance bundles (`M-010`, `M-011`, `M-012`, `M-013`), zero-GC app core (`PLT-021`) + npm-evicting stdlib (`PLT-025`), hermetic zero-`postinstall` `.vrb` package system (`PLT-022`), batch `WebIDL -> VuroWebABI v1` (`PLT-023`) + columnar `VuroUI` protocol (`PLT-026`), industrial ES2024/TS 5.x frontend (`MIG-006`), 3-tier hybrid partitioner + `vuro absorb` npm evaporator (`MIG-007`), `6×6` (36-case) speedup showcase matrix + Test262 oracle (`MIG-008`), 2-tier stateless Wasm + OS-sandboxed Online Adaptation Studio (`MIG-009`), and Wave-6 `StackCert.lean`
  - layer: L12
  - depends_on: [M-007, M-010, M-011, M-012, M-013, plt#PLT-021, plt#PLT-022, plt#PLT-023, plt#PLT-025, plt#PLT-026, mig#MIG-006, mig#MIG-007, mig#MIG-008, mig#MIG-009]
  - owned_paths: verify/waves/wave6_receipt.json, formal/StackCert.lean, verify/gates/M-008.sh
  - oracle: verify/gates/M-008.sh
  - tier: T3
  - budget: loc<1500
  - est_loc: 650
  - estimate_basis: scaled from measured wave closure M-003..M-007 actuals (386-634 LOC across receipt JSON + StackCert.lean + gate script)
  - canon: [C-V8, C-MVS, C-KOKA, C-ZIG, C-SOA]

- [x] [M-009] Wave 7 Post-NPM / Post-JS Sovereign Language Closure (`Vuro v2.0`): accept capability-signed zero-`postinstall` `VuroRegistry` & `--pure-sovereign` zero-JS/zero-NPM build mode (`PLT-024`), full-stack TS+NPM -> pure `.vuro` graduation pipeline across 12 sovereign reference apps (`MIG-010`), and 59/59 `StackCert.lean`
  - layer: L14
  - depends_on: [M-008, plt#PLT-024, mig#MIG-010]
  - owned_paths: verify/waves/wave7_sovereign_receipt.json, formal/StackCert.lean, verify/gates/M-009.sh
  - oracle: verify/gates/M-009.sh
  - tier: T3
  - budget: loc<1500
  - est_loc: 650
  - estimate_basis: scaled from measured wave closure M-003..M-007 actuals (386-634 LOC across sovereign receipt JSON + StackCert.lean + gate script)
  - canon: [C-V8, C-MVS, C-KOKA, C-ZIG, C-SOA]

- [x] [M-014] `v3.3` Truth Reset, Transparent Release Erratum, Hollow-Prototype Quarantine & Ring-0/Ring-1 SPDX Policy Freeze (publish transparent erratum/deprecation notice on premature `v1.4.0`/`v2.0.0` tags without silent history rewriting; archive/quarantine disconnected `vuro_v14_core`, `VMOD` line-hash `debug_hmr.rs`, `{ return seed; }` `apps_12.rs`, Rust-as-Vuro `MIG-008`, 112B stub `wasm_bundle.rs`, hardcoded `FusedStencilVSearch` PTX template, and hardcoded 4-int `tv_witness.rs`; codify Ring-0 zero-dep vs Ring-1 Apache-2.0/MIT/BSD SPDX gate; freeze canonical Apache-2.0/CC0 `vuro:hitl-signed-receipt@0.3.0` (`es256-se | ed25519`) WIT alongside frozen `@0.2.0`; realign `README*.md` to verified disk reality with zero proprietary back-references)
  - layer: L15
  - depends_on: [M-001]
  - owned_paths: docs/RELEASE_ERRATUM_V14_V20.md, docs/open_seams/ring0_ring1_policy_v33.json, docs/open_seams/wit_v0_3_parity.json, verify/gates/M-014.sh
  - oracle: verify/gates/M-014.sh
  - tier: T2
  - budget: loc<2200
  - est_loc: 1278
  - estimate_basis: measured disk LOC across 4 files: docs/RELEASE_ERRATUM_V14_V20.md (136) + docs/open_seams/ring0_ring1_policy_v33.json (274) + docs/open_seams/wit_v0_3_parity.json (326) + verify/gates/M-014.sh (542)
  - canon: [C-ZIG, C-TB, C-MVS]

- [x] [M-015] Wave A Public Launch Closure (`vurolang.com` Show HN Release): certify Unified `Vuro v1.5` Compiler (`PLT-027..029`, `PLT-033`), Real Alive2-Style `--verify-ir` + `20/20` Mutation Gate (`PLT-030`), Ring-1 `rustls` + `wasmtime` + `@0.3.0` WIT (`PLT-031`), `10,000+` 4-Way Cross-Backend Differential Fuzzer (`MIG-011`: `C11 == Wasm32 == WGSL == RefEval`, `>=85%` `llvm-cov`, `>=10M` `libFuzzer`), Hero 1 Live `<1.5 MiB` Browser Compiler `7 KB` Wasm + WebGPU Canvas (`MIG-012` vs stripped `no_std` Rust/Zig/MoonBit/TypedArray JS), Hero 2 Equalized Class A/B 100-Sandbox PSS+RSS+VSZ Race + Red-Team (`CIO-007`), Headless WebGPU Parity (`GPU-005`), upfront "Where Vuro Loses" table, and 1-command `repro_all_v33.sh`
  - layer: L17
  - depends_on: [cio#CIO-007, gpu#GPU-005, mig#MIG-011, mig#MIG-012]
  - owned_paths: verify/waves/wave_a_v15_receipt.json, verify/gates/M-015.sh
  - oracle: verify/gates/M-015.sh
  - tier: T3
  - budget: loc<2200
  - est_loc: 212
  - estimate_basis: measured disk LOC across 2 files (204 non-empty / 212 total): verify/waves/wave_a_v15_receipt.json + verify/gates/M-015.sh
  - canon: [C-V8, C-ZIG, C-TB, C-SOA, C-KOKA]

- [x] [M-016] Wave B Public Launch Closure (Vibe-Coder & Multi-LLM Proof): certify live 4-frontier-model `VuroEval-50` (`MIG-013`: Claude, GPT, Gemini, DeepSeek x Vuro/TS/Rust/Zig x symmetric `pass@3` compiler feedback with raw JSONL transcripts committed openly), Hero 5 `<15 ms` compile-time 4-bug-class catch showcase (`tsc --strict`/ESLint/Deno counterexamples), and `<4 KB` `vurolang.com/llms.txt`
  - layer: L18
  - depends_on: [M-015, mig#MIG-013]
  - owned_paths: verify/waves/wave_b_vuroeval50_receipt.json, verify/gates/M-016.sh
  - oracle: verify/gates/M-016.sh
  - tier: T3
  - budget: loc<1800
  - est_loc: 80
  - estimate_basis: measured disk LOC across 2 files (73 non-empty / 80 total): verify/waves/wave_b_vuroeval50_receipt.json + verify/gates/M-016.sh
  - canon: [C-ZIG, C-KOKA, C-TB]

- [x] [M-017] Wave C Production & Heterogeneous GPU Launch Closure + Final `78/78` `b3elean` StackCert: certify Hero 3 + Hero 4 (`CIO-008`: zero-`node-gyp` 1-file 4-target + 5 real-world 100%-`.vuro` OSS JS/TS hotspots including production RFC 5322/MIME & zero-XSS HTML email sanitizer `.node` kernel with full FFI & zero-copy curves), honest profiling-driven `vuro profile` + `oxc_parser` `vuro adapt` (`MIG-014`), 100% general Auto-SoA/Warp-Reduce `VuroHIR -> PTX` vs CUDA C++ on RTX 3090 (`GPU-006`, `0` hardcoded templates, full H2D+kernel+D2H break-even curves), updated `README*.md`, and `78/78` kernel-verified `b3elean` stack certification
  - layer: L18
  - depends_on: [M-009, M-016, cio#CIO-008, gpu#GPU-006, mig#MIG-014]
  - owned_paths: verify/waves/wave_c_prod_gpu_receipt.json, verify/waves/v3_3_stack_cert_report.md, verify/gates/M-017.sh
  - oracle: verify/gates/M-017.sh
  - tier: T3
  - budget: loc<2000
  - est_loc: 205
  - estimate_basis: measured disk LOC across 3 files (188 non-empty / 205 total): verify/waves/wave_c_prod_gpu_receipt.json + verify/waves/v3_3_stack_cert_report.md + verify/gates/M-017.sh
  - canon: [C-V8, C-ZIG, C-MVS, C-KOKA, C-SOA, C-TB]
