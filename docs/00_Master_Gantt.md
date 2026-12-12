# 00_Master — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/00_Master_Blueprint.md` (`blueprint_id: top`, `sha256: dd6256d7e8e2e236`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **17** | Accepted `[x]`: **13** | Submitted `[_]`: **0** | Open `[ ]`: **4** | Total Est LOC: **18,564**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L0` | `[x]` | `M-001` | Execute 7-repo surgical `b3ehive learn` (`depth=why`) and lock `canon/manifest.tsv` plus `instruments.tsv` | `1,147 / loc<3000` | `[]` | `verify/gates/M-001.sh` |
| `L10` | `[x]` | `M-007` | Wave 5 Open-Core Systems & Vibe-Coder AI Tooling Closure (`Vuro v1.3`): accept Apache-2.0 `VuroHostABI v2` (`PLT-015`), streaming SIMD byte cursors (`PLT-014`), persistent `SoaStore` (`PLT-016`), real OS sandboxing (`PLT-017`), open protocol WIT IDLs (`PLT-018`), async TLS/TCP reactor (`PLT-019`), Vibe-Coder & AI-Agent zero-friction pack (`PLT-020`), and 42/42 Wave-5 `StackCert.lean` | `386 / loc<1500` | `[M-006, plt#PLT-014, plt#PLT-015, plt#PLT-016, plt#PLT-017, plt#PLT-018, plt#PLT-019, plt#PLT-020]` | `verify/gates/M-007.sh` |
| `L11` | `[x]` | `M-010` | Open-Seam `v1.3` Release Freeze, Machine-Readable ABI Manifest & Cross-Language Wire Conformance Bundle (cut annotated SemVer tag `v1.3.x`, emit `docs/open_seams/abi_manifest_v1_3.json` with SHA-256 digests + `NOTICE` provenance, export `staticlib`+`cdylib` C11 archives for `PLT-015`/`PLT-017`/`PLT-018`/`PLT-019`, evolve canonical `vuro:*@0.2.0` WIT specs preserving RFC 8032 Ed25519 signatures, typed errors, `clock-skew-future`, `origin-hash`, `parent-id`, `hitl-receipt-nonce`, and `vuro.hitl.receipt.v2\0` domain tag without mutating `@0.1.0`, and verify C11/Rust golden vectors for 192B `"VURORING"` + 64B `"VLS2"` atomic lease) | `2,100 / loc<2800` | `[M-007, plt#PLT-015, plt#PLT-017, plt#PLT-018, plt#PLT-019]` | `verify/gates/M-010.sh` |
| `L11` | `[x]` | `M-011` | Embedder Runtime C11 ABI Completeness (`v1.3.1`): extend `PLT-017` C11 ABI with non-blocking persistent sandboxed worker spawn + inherited `VuroShmHandle` fd / Windows `HANDLE` passing + async `!Terminate` watchdog handle + `vuro_sandbox_require_kernel_isolation()` assertion + live Windows `CreateAppContainerProfile` execution check, and extend `PLT-019` C11 ABI with atomic DNS-pinned TCP connect (`vuro_net_tcp_connect_pinned`) + TLS 1.3 handshake/X.509 cert-chain/SNI/ALPN/custom-Root-CA verification exports | `2,900 / loc<3800` | `[M-010, plt#PLT-017, plt#PLT-019]` | `verify/gates/M-011.sh` |
| `L11` | `[x]` | `M-013` | `b3ehive v3.2` Empirical LOC Variance & Pre-Claim Decomposition Gate (verify active `budget_enforcement: "empirical"` across `59` items after Wave-6 splits `PLT-021`/`PLT-025` & `PLT-023`/`PLT-026`, record `docs/open_seams/empirical_loc_audit_w6_w7.json` grounded in Wave-5 actuals `24,114 LOC / 7 crates = 3,445 LOC/crate`, and split any `MIG-007..010` item whose live prototype exceeds `90%` of its `loc<4800` cap under `validate_blueprint_stack.py --strict-budget`) | `650 / loc<1200` | `[M-007]` | `verify/gates/M-013.sh` |
| `L12` | `[x]` | `M-012` | Open-Seam `v1.4` `.vrb` Module Envelope, `VuroWebABI v1`, `VuroUI` Columnar Layout & Content-Negotiation Spec Freeze: lock `VRB2` binary schema with explicit `target_isa` enum (`wasm32_mvp_simd`/`native_aot_arm64`/`native_aot_x86_64`/`vurohir_bc`), mandatory Ed25519 signature + static `effect(...)` attestation trailer whenever capability-signed, SRI SHA-384 vectors, pairwise-disjoint 64B-aligned `VUROSOA1` 9-column dirty-patch vectors (explicitly rejecting overlapping `col_offsets`), `application/vnd.vuro.vrb` / `application/vuro` MIME + `Vary: Accept` negotiation profile, and product-agnostic configurable `host_launch_uri_template` (`web+vrb://`) for `MIG-009` | `2,050 / loc<2800` | `[M-010, plt#PLT-022, plt#PLT-023, plt#PLT-026]` | `verify/gates/M-012.sh` |
| `L12` | `[x]` | `M-008` | Wave 6 General-Purpose Language, Orthogonal `6×6` Migration Matrix & Online Vibe-Coder Adaptation Closure (`Vuro v1.4`): accept open-seam `v1.3`/`v1.4`, embedder C11 ABI & empirical LOC variance bundles (`M-010`, `M-011`, `M-012`, `M-013`), zero-GC app core (`PLT-021`) + npm-evicting stdlib (`PLT-025`), hermetic zero-`postinstall` `.vrb` package system (`PLT-022`), batch `WebIDL -> VuroWebABI v1` (`PLT-023`) + columnar `VuroUI` protocol (`PLT-026`), industrial ES2024/TS 5.x frontend (`MIG-006`), 3-tier hybrid partitioner + `vuro absorb` npm evaporator (`MIG-007`), `6×6` (36-case) speedup showcase matrix + Test262 oracle (`MIG-008`), 2-tier stateless Wasm + OS-sandboxed Online Adaptation Studio (`MIG-009`), and Wave-6 `StackCert.lean` | `650 / loc<1500` | `[M-007, M-010, M-011, M-012, M-013, plt#PLT-021, plt#PLT-022, plt#PLT-023, plt#PLT-025, plt#PLT-026, mig#MIG-006, mig#MIG-007, mig#MIG-008, mig#MIG-009]` | `verify/gates/M-008.sh` |
| `L14` | `[x]` | `M-009` | Wave 7 Post-NPM / Post-JS Sovereign Language Closure (`Vuro v2.0`): accept capability-signed zero-`postinstall` `VuroRegistry` & `--pure-sovereign` zero-JS/zero-NPM build mode (`PLT-024`), full-stack TS+NPM -> pure `.vuro` graduation pipeline across 12 sovereign reference apps (`MIG-010`), and 59/59 `StackCert.lean` | `650 / loc<1500` | `[M-008, plt#PLT-024, mig#MIG-010]` | `verify/gates/M-009.sh` |
| `L15` | `[ ]` | `M-014` | `v3.3` Truth Reset, Transparent Release Erratum, Hollow-Prototype Quarantine & Ring-0/Ring-1 SPDX Policy Freeze (publish transparent erratum/deprecation notice on premature `v1.4.0`/`v2.0.0` tags without silent history rewriting; archive/quarantine disconnected `vuro_v14_core`, `VMOD` line-hash `debug_hmr.rs`, `{ return seed; }` `apps_12.rs`, Rust-as-Vuro `MIG-008`, 112B stub `wasm_bundle.rs`, hardcoded `FusedStencilVSearch` PTX template, and hardcoded 4-int `tv_witness.rs`; codify Ring-0 zero-dep vs Ring-1 Apache-2.0/MIT/BSD SPDX gate; freeze canonical Apache-2.0/CC0 `vuro:hitl-signed-receipt@0.3.0` (`es256-se | ed25519`) WIT alongside frozen `@0.2.0`; realign `README*.md` to verified disk reality with zero proprietary back-references) | `1,450 / loc<2200` | `[M-001]` | `verify/gates/M-014.sh` |
| `L17` | `[ ]` | `M-015` | Wave A Public Launch Closure (`vurolang.com` Show HN Release): certify Unified `Vuro v1.5` Compiler (`PLT-027..029`, `PLT-033`), Real Alive2-Style `--verify-ir` + `20/20` Mutation Gate (`PLT-030`), Ring-1 `rustls` + `wasmtime` + `@0.3.0` WIT (`PLT-031`), `10,000+` 4-Way Cross-Backend Differential Fuzzer (`MIG-011`: `C11 == Wasm32 == WGSL == RefEval`, `>=85%` `llvm-cov`, `>=10M` `libFuzzer`), Hero 1 Live `<1.5 MiB` Browser Compiler `7 KB` Wasm + WebGPU Canvas (`MIG-012` vs stripped `no_std` Rust/Zig/MoonBit/TypedArray JS), Hero 2 Equalized Class A/B 100-Sandbox PSS+RSS+VSZ Race + Red-Team (`CIO-007`), Headless WebGPU Parity (`GPU-005`), upfront "Where Vuro Loses" table, and 1-command `repro_all_v33.sh` | `1,200 / loc<2200` | `[cio#CIO-007, gpu#GPU-005, mig#MIG-011, mig#MIG-012]` | `verify/gates/M-015.sh` |
| `L18` | `[ ]` | `M-016` | Wave B Public Launch Closure (Vibe-Coder & Multi-LLM Proof): certify live 4-frontier-model `VuroEval-50` (`MIG-013`: Claude, GPT, Gemini, DeepSeek x Vuro/TS/Rust/Zig x symmetric `pass@3` compiler feedback with raw JSONL transcripts committed openly), Hero 5 `<15 ms` compile-time 4-bug-class catch showcase (`tsc --strict`/ESLint/Deno counterexamples), and `<4 KB` `vurolang.com/llms.txt` | `950 / loc<1800` | `[M-015, mig#MIG-013]` | `verify/gates/M-016.sh` |
| `L18` | `[ ]` | `M-017` | Wave C Production & Heterogeneous GPU Launch Closure + Final `78/78` `b3elean` StackCert: certify Hero 3 + Hero 4 (`CIO-008`: zero-`node-gyp` 1-file 4-target + 5 real-world 100%-`.vuro` OSS JS/TS hotspots including production RFC 5322/MIME & zero-XSS HTML email sanitizer `.node` kernel with full FFI & zero-copy curves), honest profiling-driven `vuro profile` + `oxc_parser` `vuro adapt` (`MIG-014`), 100% general Auto-SoA/Warp-Reduce `VuroHIR -> PTX` vs CUDA C++ on RTX 3090 (`GPU-006`, `0` hardcoded templates, full H2D+kernel+D2H break-even curves), updated `README*.md`, and `78/78` kernel-verified `b3elean` stack certification | `1,150 / loc<2000` | `[M-009, M-016, cio#CIO-008, gpu#GPU-006, mig#MIG-014]` | `verify/gates/M-017.sh` |
| `L4` | `[x]` | `M-002` | Wave 1 Closure: accept `W1/W2/W4/W8` full-spectrum baseline beats on `sansha-249` (cold start, density, SoA/SIMD, parallel self-compile) | `172 / loc<1000` | `[M-001, plt#PLT-007, cio#CIO-003]` | `verify/gates/M-002.sh` |
| `L4` | `[x]` | `M-003` | Wave 2 Full-Spectrum Closure: accept all 8 oracles (`W1-W8`), Lean 4 `StackCert`, and cross-OS release artifacts from `sansha-249` | `598 / loc<1500` | `[M-002, cio#CIO-004, gpu#GPU-003, mig#MIG-003]` | `verify/gates/M-003.sh` |
| `L4` | `[x]` | `M-004` | Execute 1:1 `b3ehive learn` (`depth=why`) across 16 core V8 source files (8 subsystems) and synthesize VURO-vs-V8 gap & Lean 4 obligation matrix | `1,324 / loc<4500` | `[M-001, M-003]` | `verify/gates/M-004.sh` |
| `L5` | `[x]` | `M-005` | Wave 3 Closure: accept 100% Lean 4 state-machine transition coverage (`PLT-010`), hardened platform (`PLT-009`), live Node N-API (`CIO-005`) & Web Wasm/WGSL (`MIG-004`) hot-plug bridges, and 27/27 `StackCert.lean` | `553 / loc<1500` | `[M-004, plt#PLT-010, cio#CIO-005, mig#MIG-004]` | `verify/gates/M-005.sh` |
| `L8` | `[x]` | `M-006` | Wave 4 Dogfood & Translation-Validation Closure: accept `.vuro` v1.1–v1.2 single-source-of-truth replacements across Edge/N-API (`CIO-006`), GPU `@shader` (`GPU-004`), and pure-Rust Wasm Web Demo (`MIG-005`), Lean 4 `VuroHirTV.hir_passes_sound` (`PLT-013`), and 34/34 `StackCert.lean` | `634 / loc<1500` | `[M-005, plt#PLT-013, cio#CIO-006, gpu#GPU-004, mig#MIG-005]` | `verify/gates/M-006.sh` |

```mermaid
flowchart LR
    M_001["M-001 [x]"]
    M_002["M-002 [x]"]
    M_003["M-003 [x]"]
    M_004["M-004 [x]"]
    M_005["M-005 [x]"]
    M_006["M-006 [x]"]
    M_007["M-007 [x]"]
    M_010["M-010 [x]"]
    M_011["M-011 [x]"]
    M_012["M-012 [x]"]
    M_013["M-013 [x]"]
    M_008["M-008 [x]"]
    M_009["M-009 [x]"]
    M_014["M-014 [ ]"]
    M_015["M-015 [ ]"]
    M_016["M-016 [ ]"]
    M_017["M-017 [ ]"]
    M_001 --> M_002
    M_002 --> M_003
    M_001 --> M_004
    M_003 --> M_004
    M_004 --> M_005
    M_005 --> M_006
    M_006 --> M_007
    M_007 --> M_010
    M_010 --> M_011
    M_010 --> M_012
    M_007 --> M_013
    M_007 --> M_008
    M_010 --> M_008
    M_011 --> M_008
    M_012 --> M_008
    M_013 --> M_008
    M_008 --> M_009
    M_001 --> M_014
    M_015 --> M_016
    M_009 --> M_017
    M_016 --> M_017
```
