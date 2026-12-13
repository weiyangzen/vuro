# 04_Leaf_Migrate — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/04_Leaf_Migrate_Blueprint.md` (`blueprint_id: mig`, `sha256: 87c983af6a91e6d4`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **14** | Accepted `[x]`: **14** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **47,726**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L11` | `[x]` | `MIG-006` | Upgrade JS/TS Frontend to Full ES2024 + TypeScript 5.x + JSX/TSX Parser & Control-Flow Type Narrower (Apache-2.0/MIT `oxc` AST or equivalent full grammar with generics, destructuring, spread, template literals, optional chaining, regex literals, classes/private fields, `enum`, `switch`, `.d.ts` resolution — retiring 686-LOC toy `ts_parser.rs` while keeping `platform/*` 0 external crates) | `4,200 / loc<4800` | `[top#M-007, MIG-001, plt#PLT-021]` | `verify/gates/MIG-006.sh` |
| `L11` | `[x]` | `MIG-007` | Build Single-Source `vuro adapt` 3-Tier Hybrid JS/TS Partitioner & `vuro absorb` NPM Dependency Evaporator (splits any real repo into Tier A Pure `.vuro` + Tier B `VuroWebABI v1` `.vuro` + Tier C Dynamic JS Fallback over zero-copy `VuroHostABI v2`/N-API/ESM glue, AND AOT-absorbs pure TS/JS npm packages into zero-`node_modules` hermetic `.vuro`/`.vrb` bundles) | `4,100 / loc<4800` | `[MIG-006, plt#PLT-015, plt#PLT-021, plt#PLT-022, plt#PLT-023, plt#PLT-025, plt#PLT-026]` | `verify/gates/MIG-007.sh` |
| `L11` | `[x]` | `MIG-008` | Build Orthogonal `6×6` (36-Case) Migration Speedup Showcase Matrix & Test262 Parity Oracle (anti-Cartesian: 1 unified `ABBA/BAAB` differential runner driving 36 real-world TS->VURO cases across API/Schema, AI/RAG, 120Hz UI/CRDT, FinTech/ETL, ECS/WebGPU, and Serverless Bill-Slashers + Test262 static-subset conformance with `0` semantic divergence vs V8) | `3,900 / loc<4800` | `[MIG-002, MIG-005, MIG-007, plt#PLT-022, plt#PLT-023]` | `verify/gates/MIG-008.sh` |
| `L11` | `[x]` | `MIG-009` | Build 2-Tier Vibe-Coder Online Adaptation Studio & Sandboxed Speedup Proof Service (Tier 1: `<2 MB` pure in-browser Wasm instant TS->VURO playground with `0` code upload; Tier 2: `PLT-017` OS-sandboxed `vuro adapt --serve` benchmark runner emitting signed `Speedup & Cloud-Bill Savings` cards + 1-click GitHub PR generator + product-agnostic configurable `host_launch_uri_template` (`web+vrb://`), 100% Apache-2.0 self-hostable) | `3,800 / loc<4800` | `[MIG-007, MIG-008, plt#PLT-017, plt#PLT-020, plt#PLT-022]` | `verify/gates/MIG-009.sh` |
| `L13` | `[x]` | `MIG-010` | Build Full-Stack TS+NPM -> Pure Sovereign VURO Graduation Pipeline & 12 Zero-JS/Zero-NPM Reference Apps (automated Tier-C dynamic-JS burn-down codemods + 12 full-stack web/API/agent/GPU apps compiled under `PLT-024` `--pure-sovereign` with `0` `.js`, `0` `node_modules`, formal `pre/post` contracts & `ABBA/BAAB` speedup receipts) | `4,000 / loc<4800` | `[top#M-008, MIG-008, MIG-009, plt#PLT-024]` | `verify/gates/MIG-010.sh` |
| `L17` | `[x]` | `MIG-011` | L1/L2 Un-Gameable Coverage Engine (`Wave A`): `10,000+` 4-Way Cross-Backend Differential Fuzzer (`C11 == Wasm32 == WGSL == RefEval`, out-of-process execution, `0` mismatches, delta-shrunk counterexamples saved permanently), `>=85%` `llvm-cov` line/branch coverage on unified `v1.5` compiler crates, and `>=10M` `libFuzzer` executions across lexer/parser/`VRB2`/MIME/HTML sanitizer (explicitly dropping vestigial TC39 Test262 and MLIR from `v1.5` core) | `3,858 / loc<4400` | `[plt#PLT-001, plt#PLT-007, plt#PLT-030]` | `verify/gates/MIG-011.sh` |
| `L17` | `[x]` | `MIG-012` | Hero 1 (`Wave A`) — `vurolang.com` Live `<1.5 MiB` Browser Compiler, `7 KB` Bit-Exact Wasm + WebGPU Interactive Canvas, "Where Vuro Loses" & 1-Command `verify/repro_all_v33.sh`: real browser-side `.vuro -> ~7 KB .wasm + .wgsl` compilation with live `--verify-ir` check and interactive 120fps 10k-entity canvas showing bit-exact Native == Wasm == JS `CRC32`; fair peer benchmarks against stripped `no_std` Rust (`opt-level="z"` + `wasm-opt`), `wasm-bindgen`, Zig `wasm32-freestanding`, MoonBit, and idiomatic TypedArray JS (`ABBA/BAAB`, `N>=15`, 95% CI, automated anti-gaming receipt linter forbidding Rust-as-Vuro or missing E2E timings) | `2,795 / loc<4200` | `[plt#PLT-001, plt#PLT-007, plt#PLT-030, plt#PLT-032]` | `verify/gates/MIG-012.sh` |
| `L17` | `[x]` | `MIG-013` | Hero 5 & L4 `VuroEval-50` Live Multi-LLM Benchmark & `<4 KB` `llms.txt` (`Wave B`): 50 realistic kernel/parser/sandbox tasks evaluated live across 4 frontier models (Claude, GPT, Gemini, DeepSeek) x 4 languages (Vuro, TypeScript, Rust, Zig) measuring `pass@1`, symmetric `pass@3` (`vuro check --json` vs `tsc --strict` vs `cargo check --message-format=json` vs `zig build`), runtime security defect rate, and token cost with raw prompts/model snapshots/unedited JSONL logs published openly; plus Hero 5 `<15 ms` compile-time rejection of 4 bug classes (`i+1<=len` linear bounds, use-after-detach under `lease`, non-atomic `SharedSlice` write, transitive `effect(pure)` I/O) that `tsc --strict`, ESLint, and Deno miss statically | `2,714 / loc<4400` | `[plt#PLT-001, plt#PLT-007, plt#PLT-032]` | `verify/gates/MIG-013.sh` |
| `L17` | `[x]` | `MIG-014` | Honest Profiling-Driven `vuro profile` + Ring-1 `oxc_parser` Hot-Kernel `vuro adapt` (`Wave C`): retire comment-stub transpiler (`hybrid_partitioner/src/partition.rs:961-969`) permanently; parse real V8 `--cpu-prof` JSON via `vuro profile -- node app.js` to locate actual runtime CPU hotspots, use audited Ring-1 `oxc_parser` (MIT) to extract typed TS function signatures into clean `.vuro` kernel stubs + auto-generated Node-vs-Vuro zero-copy `Buffer`/`Uint8Array` differential parity harnesses (explicitly publishing `<1 KB` vs `>=8 KB` FFI break-even guidance — zero fake dynamic-JS transpilation) | `3,038 / loc<3800` | `[plt#PLT-001, plt#PLT-007, plt#PLT-029]` | `verify/gates/MIG-014.sh` |
| `L3` | `[x]` | `MIG-001` | Build offline `b3ehive learn transform` TS/JS -> `Vuro` codemod with automatic `Pool<T>`/`Table<T>` refactoring suggestions | `3,105 / loc<3500` | `[plt#PLT-001, plt#PLT-005, plt#PLT-007]` | `verify/gates/MIG-001.sh` |
| `L4` | `[x]` | `MIG-002` | Build automated V8 vs `Vuro` differential fuzzer verifying semantic parity and speedup multipliers | `1,920 / loc<2500` | `[MIG-001]` | `verify/gates/MIG-002.sh` |
| `L4` | `[x]` | `MIG-003` | Build 9950X3D2 single-host cross-OS release matrix (Linux x86_64/ARM64/RISC-V, Windows, macOS/iOS, Android, WASI) and verify `W8` compile speed | `1,808 / loc<2500` | `[plt#PLT-003, plt#PLT-007]` | `verify/gates/MIG-003.sh` |
| `L5` | `[x]` | `MIG-004` | Build browser & future-browser web layer (`vuro-web`: declarative `WebIDL/WIT -> VURO` instant API generator + reactive `Signal<T>`/`Handle<Node>` SoA scene tree + `.wasm`/`name` + `.wgsl` WebGPU + auto `.mjs`/`.d.ts`) verified live in V8 WebAssembly & native C-ABI parity | `3,926 / loc<4800` | `[MIG-002, MIG-003, plt#PLT-009]` | `verify/gates/MIG-004.sh` |
| `L7` | `[x]` | `MIG-005` | Dogfood Phase 2: upgrade pure-Rust Wasm32 emitter to a zero-LLVM `VuroHIR -> Wasm32` compiler (retiring hand-assembled bytecode prototype) + ship interactive 10,000-node `.vuro` Web Canvas/Grid Demo (`signal`/`derived` + `extern webidl/wit`, V8 Wasm == C11 native parity) | `4,562 / loc<4800` | `[MIG-004, plt#PLT-011, plt#PLT-012, plt#PLT-013]` | `verify/gates/MIG-005.sh` |

```mermaid
flowchart LR
    MIG_001["MIG-001 [x]"]
    MIG_002["MIG-002 [x]"]
    MIG_003["MIG-003 [x]"]
    MIG_004["MIG-004 [x]"]
    MIG_005["MIG-005 [x]"]
    MIG_006["MIG-006 [x]"]
    MIG_007["MIG-007 [x]"]
    MIG_008["MIG-008 [x]"]
    MIG_009["MIG-009 [x]"]
    MIG_010["MIG-010 [x]"]
    MIG_011["MIG-011 [x]"]
    MIG_012["MIG-012 [x]"]
    MIG_013["MIG-013 [x]"]
    MIG_014["MIG-014 [x]"]
    MIG_001 --> MIG_002
    MIG_002 --> MIG_004
    MIG_003 --> MIG_004
    MIG_004 --> MIG_005
    MIG_001 --> MIG_006
    MIG_006 --> MIG_007
    MIG_002 --> MIG_008
    MIG_005 --> MIG_008
    MIG_007 --> MIG_008
    MIG_007 --> MIG_009
    MIG_008 --> MIG_009
    MIG_008 --> MIG_010
    MIG_009 --> MIG_010
```
