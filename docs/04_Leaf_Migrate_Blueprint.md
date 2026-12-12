# VURO — Leaf Blueprint: Offline Migration & Cross-OS Distribution Arena (`mig`)

```yaml
blueprint_id: mig
role: leaf
same_name_gantt: docs/04_Leaf_Migrate_Gantt.md
stable_id_pattern: ^MIG-\d{3}$
revision: v3.2
budget_enforcement: empirical
```

> Target root: `targets/migrate/`. Owns offline absorption of strict TS/JS libraries via `b3ehive learn transform`, V8 differential fuzzing, and single-box cross-OS release packaging from `sansha-249` (Linux/Windows/macOS/iOS/Android/WASI) plus `W8` self-compilation speed verification. Zero sibling leaf imports.

## Checklist

- [x] [MIG-001] Build offline `b3ehive learn transform` TS/JS -> `Vuro` codemod with automatic `Pool<T>`/`Table<T>` refactoring suggestions
  - layer: L3
  - depends_on: [plt#PLT-001, plt#PLT-005, plt#PLT-007]
  - owned_paths: targets/migrate/ts_to_vuro/, verify/gates/MIG-001.sh
  - oracle: verify/gates/MIG-001.sh
  - tier: T2
  - budget: loc<3500
  - capability: mig_ts_transform
  - est_loc: 3105
  - estimate_basis: measured disk LOC across 8 files: targets/migrate/ts_to_vuro/ + verify/gates/MIG-001.sh
  - canon: [C-V8, C-MVS]

- [x] [MIG-002] Build automated V8 vs `Vuro` differential fuzzer verifying semantic parity and speedup multipliers
  - layer: L4
  - depends_on: [MIG-001]
  - owned_paths: targets/migrate/diff_fuzz/, verify/gates/MIG-002.sh
  - oracle: verify/gates/MIG-002.sh
  - tier: T2
  - budget: loc<2500
  - capability: mig_diff_fuzzer
  - est_loc: 1920
  - estimate_basis: measured disk LOC across 8 files: targets/migrate/diff_fuzz/ + verify/gates/MIG-002.sh
  - canon: [C-V8, C-TB]

- [x] [MIG-003] Build 9950X3D2 single-host cross-OS release matrix (Linux x86_64/ARM64/RISC-V, Windows, macOS/iOS, Android, WASI) and verify `W8` compile speed
  - layer: L4
  - depends_on: [plt#PLT-003, plt#PLT-007]
  - owned_paths: targets/migrate/cross_dist/, verify/gates/MIG-003.sh
  - oracle: verify/gates/MIG-003.sh
  - tier: T2
  - budget: loc<2500
  - capability: mig_cross_os_dist
  - est_loc: 1808
  - estimate_basis: measured disk LOC across 9 files: targets/migrate/cross_dist/ + verify/gates/MIG-003.sh
  - canon: [C-ZIG]

- [x] [MIG-004] Build browser & future-browser web layer (`vuro-web`: declarative `WebIDL/WIT -> VURO` instant API generator + reactive `Signal<T>`/`Handle<Node>` SoA scene tree + `.wasm`/`name` + `.wgsl` WebGPU + auto `.mjs`/`.d.ts`) verified live in V8 WebAssembly & native C-ABI parity
  - layer: L5
  - depends_on: [MIG-002, MIG-003, plt#PLT-009]
  - owned_paths: targets/migrate/web_plug/, verify/gates/MIG-004.sh
  - oracle: verify/gates/MIG-004.sh
  - tier: T2
  - budget: loc<4800
  - capability: mig_web_hotplug
  - est_loc: 3926
  - estimate_basis: measured disk LOC across 14 files: targets/migrate/web_plug/ + verify/gates/MIG-004.sh
  - canon: [C-V8, C-MLIR, C-ZIG]

- [x] [MIG-005] Dogfood Phase 2: upgrade pure-Rust Wasm32 emitter to a zero-LLVM `VuroHIR -> Wasm32` compiler (retiring hand-assembled bytecode prototype) + ship interactive 10,000-node `.vuro` Web Canvas/Grid Demo (`signal`/`derived` + `extern webidl/wit`, V8 Wasm == C11 native parity)
  - layer: L7
  - depends_on: [MIG-004, plt#PLT-011, plt#PLT-012, plt#PLT-013]
  - owned_paths: targets/migrate/wasm_backend/, targets/migrate/web_demo/, verify/gates/MIG-005.sh
  - oracle: verify/gates/MIG-005.sh
  - tier: T2
  - budget: loc<4800
  - capability: mig_pure_rust_wasm_dogfood
  - est_loc: 4562
  - estimate_basis: measured code LOC: wasm_backend 3011 + web_demo excl. 243 receipt JSON 1342 + verify/gates/MIG-005.sh 209
  - canon: [C-V8, C-ZIG, C-SOA]

- [x] [MIG-006] Upgrade JS/TS Frontend to Full ES2024 + TypeScript 5.x + JSX/TSX Parser & Control-Flow Type Narrower (Apache-2.0/MIT `oxc` AST or equivalent full grammar with generics, destructuring, spread, template literals, optional chaining, regex literals, classes/private fields, `enum`, `switch`, `.d.ts` resolution — retiring 686-LOC toy `ts_parser.rs` while keeping `platform/*` 0 external crates)
  - layer: L11
  - depends_on: [top#M-007, MIG-001, plt#PLT-021]
  - owned_paths: targets/migrate/ts_frontend_v2/, verify/gates/MIG-006.sh
  - oracle: verify/gates/MIG-006.sh
  - tier: T2
  - budget: loc<4800
  - capability: mig_industrial_ts_js_frontend
  - est_loc: 4200
  - estimate_basis: reuses Apache-2.0/MIT oxc parser crate in targets/migrate/ (no hand-rolled parser); adapter + CFA type narrower + .d.ts resolver scaled from targets/migrate/ts_to_vuro (3,105 LOC)
  - canon: [C-V8, C-MVS]

- [x] [MIG-007] Build Single-Source `vuro adapt` 3-Tier Hybrid JS/TS Partitioner & `vuro absorb` NPM Dependency Evaporator (splits any real repo into Tier A Pure `.vuro` + Tier B `VuroWebABI v1` `.vuro` + Tier C Dynamic JS Fallback over zero-copy `VuroHostABI v2`/N-API/ESM glue, AND AOT-absorbs pure TS/JS npm packages into zero-`node_modules` hermetic `.vuro`/`.vrb` bundles)
  - layer: L11
  - depends_on: [MIG-006, plt#PLT-015, plt#PLT-021, plt#PLT-022, plt#PLT-023, plt#PLT-025, plt#PLT-026]
  - owned_paths: targets/migrate/hybrid_partitioner/, verify/gates/MIG-007.sh
  - oracle: verify/gates/MIG-007.sh
  - tier: T3
  - budget: loc<4800
  - capability: mig_hybrid_tiered_js_partitioner
  - est_loc: 4100
  - estimate_basis: scaled from targets/migrate/ts_to_vuro (3,105 LOC) and platform/host_abi_v2 (3,507 LOC): 3-tier partitioner 2,000 + vuro absorb bundler 1,400 + external host Tier-C glue/gate 700 (M-013 monitors <=90% cap)
  - canon: [C-V8, C-MVS, C-KOKA]

- [x] [MIG-008] Build Orthogonal `6×6` (36-Case) Migration Speedup Showcase Matrix & Test262 Parity Oracle (anti-Cartesian: 1 unified `ABBA/BAAB` differential runner driving 36 real-world TS->VURO cases across API/Schema, AI/RAG, 120Hz UI/CRDT, FinTech/ETL, ECS/WebGPU, and Serverless Bill-Slashers + Test262 static-subset conformance with `0` semantic divergence vs V8)
  - layer: L11
  - depends_on: [MIG-002, MIG-005, MIG-007, plt#PLT-022, plt#PLT-023]
  - owned_paths: targets/migrate/showcase_36_oracle/, verify/gates/MIG-008.sh
  - oracle: verify/gates/MIG-008.sh
  - tier: T3
  - budget: loc<4800
  - capability: mig_orthogonal_36_showcase_and_test262_oracle
  - est_loc: 3900
  - estimate_basis: single anti-Cartesian ABBA/BAAB harness scaled from targets/migrate/diff_fuzz (1,920 LOC) + 36 compact benchmark fixtures (~1,400 LOC) + Test262 runner/gate (~580 LOC)
  - canon: [C-V8, C-TB, C-SOA]

- [x] [MIG-009] Build 2-Tier Vibe-Coder Online Adaptation Studio & Sandboxed Speedup Proof Service (Tier 1: `<2 MB` pure in-browser Wasm instant TS->VURO playground with `0` code upload; Tier 2: `PLT-017` OS-sandboxed `vuro adapt --serve` benchmark runner emitting signed `Speedup & Cloud-Bill Savings` cards + 1-click GitHub PR generator + product-agnostic configurable `host_launch_uri_template` (`web+vrb://`), 100% Apache-2.0 self-hostable)
  - layer: L11
  - depends_on: [MIG-007, MIG-008, plt#PLT-017, plt#PLT-020, plt#PLT-022]
  - owned_paths: targets/migrate/vibe_adapt_studio/, verify/gates/MIG-009.sh
  - oracle: verify/gates/MIG-009.sh
  - tier: T3
  - budget: loc<4800
  - capability: mig_vibe_online_adaptation_studio
  - est_loc: 3800
  - estimate_basis: scaled from targets/migrate/web_plug (3,926 LOC) reusing PLT-017/MIG-007: Wasm playground shell 1,500 + sandboxed --serve runner 1,600 + PR/web+vrb URI export/gate 700
  - canon: [C-V8, C-ZIG, C-TB]

- [x] [MIG-010] Build Full-Stack TS+NPM -> Pure Sovereign VURO Graduation Pipeline & 12 Zero-JS/Zero-NPM Reference Apps (automated Tier-C dynamic-JS burn-down codemods + 12 full-stack web/API/agent/GPU apps compiled under `PLT-024` `--pure-sovereign` with `0` `.js`, `0` `node_modules`, formal `pre/post` contracts & `ABBA/BAAB` speedup receipts)
  - layer: L13
  - depends_on: [top#M-008, MIG-008, MIG-009, plt#PLT-024]
  - owned_paths: targets/migrate/sovereign_graduation/, verify/gates/MIG-010.sh
  - oracle: verify/gates/MIG-010.sh
  - tier: T3
  - budget: loc<4800
  - capability: mig_post_npm_sovereign_graduation
  - est_loc: 4000
  - estimate_basis: reuses PLT-024/MIG-007/MIG-008: Tier-C burn-down codemods 1,500 + 12 concise sovereign reference apps (~160 LOC avg = 1,920 LOC) + ABBA/BAAB receipt gate 580
  - canon: [C-V8, C-MVS, C-ZIG]

- [ ] [MIG-011] L1/L2 Un-Gameable Coverage Engine (`Wave A`): `10,000+` 4-Way Cross-Backend Differential Fuzzer (`C11 == Wasm32 == WGSL == RefEval`, out-of-process execution, `0` mismatches, delta-shrunk counterexamples saved permanently), `>=85%` `llvm-cov` line/branch coverage on unified `v1.5` compiler crates, and `>=10M` `libFuzzer` executions across lexer/parser/`VRB2`/MIME/HTML sanitizer (explicitly dropping vestigial TC39 Test262 and MLIR from `v1.5` core)
  - layer: L17
  - depends_on: [plt#PLT-001, plt#PLT-007, plt#PLT-030]
  - owned_paths: targets/migrate/diff_fuzz_10k/, verify/gates/MIG-011.sh
  - oracle: verify/gates/MIG-011.sh
  - tier: T3
  - budget: loc<4400
  - capability: mig_wave_a_10k_diff_fuzz_coverage
  - est_loc: 3600
  - estimate_basis: anchored to targets/migrate/diff_fuzz (2,400 LOC): structured v1.5 program generator + 4-way out-of-process C11/Wasm32/WGSL/RefEval runner 1,850 + delta shrinker & libFuzzer/llvm-cov coverage gate 1,750
  - canon: [C-TB, C-ZIG, C-SOA]

- [ ] [MIG-012] Hero 1 (`Wave A`) — `vurolang.com` Live `<1.5 MiB` Browser Compiler, `7 KB` Bit-Exact Wasm + WebGPU Interactive Canvas, "Where Vuro Loses" & 1-Command `verify/repro_all_v33.sh`: real browser-side `.vuro -> ~7 KB .wasm + .wgsl` compilation with live `--verify-ir` check and interactive 120fps 10k-entity canvas showing bit-exact Native == Wasm == JS `CRC32`; fair peer benchmarks against stripped `no_std` Rust (`opt-level="z"` + `wasm-opt`), `wasm-bindgen`, Zig `wasm32-freestanding`, MoonBit, and idiomatic TypedArray JS (`ABBA/BAAB`, `N>=15`, 95% CI, automated anti-gaming receipt linter forbidding Rust-as-Vuro or missing E2E timings)
  - layer: L17
  - depends_on: [plt#PLT-001, plt#PLT-007, plt#PLT-030, plt#PLT-032]
  - owned_paths: targets/migrate/hero1_vurolang_playground/, verify/repro_all_v33.sh, verify/gates/MIG-012.sh
  - oracle: verify/gates/MIG-012.sh
  - tier: T3
  - budget: loc<4200
  - capability: mig_wave_a_hero1_playground_repro
  - est_loc: 3450
  - estimate_basis: anchored to targets/migrate/web_demo (1,450 LOC): interactive browser compiler+canvas UI + live CRC32/verify-ir stage 1,450 + stripped no_std Rust/Zig/MoonBit/TypedArray JS peer harness + anti-gaming receipt linter + repro_all.sh 1,400 + gate 600
  - canon: [C-V8, C-ZIG, C-SOA]

- [ ] [MIG-013] Hero 5 & L4 `VuroEval-50` Live Multi-LLM Benchmark & `<4 KB` `llms.txt` (`Wave B`): 50 realistic kernel/parser/sandbox tasks evaluated live across 4 frontier models (Claude, GPT, Gemini, DeepSeek) x 4 languages (Vuro, TypeScript, Rust, Zig) measuring `pass@1`, symmetric `pass@3` (`vuro check --json` vs `tsc --strict` vs `cargo check --message-format=json` vs `zig build`), runtime security defect rate, and token cost with raw prompts/model snapshots/unedited JSONL logs published openly; plus Hero 5 `<15 ms` compile-time rejection of 4 bug classes (`i+1<=len` linear bounds, use-after-detach under `lease`, non-atomic `SharedSlice` write, transitive `effect(pure)` I/O) that `tsc --strict`, ESLint, and Deno miss statically
  - layer: L17
  - depends_on: [plt#PLT-001, plt#PLT-007, plt#PLT-032]
  - owned_paths: targets/migrate/vuroeval_50/, docs/llms.txt, verify/gates/MIG-013.sh
  - oracle: verify/gates/MIG-013.sh
  - tier: T3
  - budget: loc<4400
  - capability: mig_wave_b_vuroeval50_hero5
  - est_loc: 3500
  - estimate_basis: 50-task benchmark suite + reference oracles across 4 languages 1,650 + symmetric pass@3 4-model harness + Hero 5 4-bug-class split-screen verification & <4KB llms.txt 1,250 + JSONL audit gate 600
  - canon: [C-KOKA, C-ZIG, C-TB]

- [ ] [MIG-014] Honest Profiling-Driven `vuro profile` + Ring-1 `oxc_parser` Hot-Kernel `vuro adapt` (`Wave C`): retire comment-stub transpiler (`hybrid_partitioner/src/partition.rs:961-969`) permanently; parse real V8 `--cpu-prof` JSON via `vuro profile -- node app.js` to locate actual runtime CPU hotspots, use audited Ring-1 `oxc_parser` (MIT) to extract typed TS function signatures into clean `.vuro` kernel stubs + auto-generated Node-vs-Vuro zero-copy `Buffer`/`Uint8Array` differential parity harnesses (explicitly publishing `<1 KB` vs `>=8 KB` FFI break-even guidance — zero fake dynamic-JS transpilation)
  - layer: L17
  - depends_on: [plt#PLT-001, plt#PLT-007, plt#PLT-029]
  - owned_paths: targets/migrate/profile_oxc_adapt/, verify/gates/MIG-014.sh
  - oracle: verify/gates/MIG-014.sh
  - tier: T3
  - budget: loc<3800
  - capability: mig_wave_c_profile_oxc_adapt
  - est_loc: 3050
  - estimate_basis: V8 --cpu-prof hotspot analyzer 900 + Ring-1 oxc_parser signature extractor & .vuro stub/diff-harness generator 1,550 + FFI break-even tests & gate 600
  - canon: [C-V8, C-ZIG]
