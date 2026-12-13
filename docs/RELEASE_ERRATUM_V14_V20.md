<!-- SPDX-License-Identifier: Apache-2.0 -->
# VURO Engineering Erratum & Deprecation Notice (`v1.4.0` / `v2.0.0` -> `v1.5` Verified-Core Reset)

- **Document ID**: `VURO-ERRATUM-2026-V14-V20`
- **Gating Blueprint Item**: `top#M-014` (`b3ehive v3.3.0`, Layer `L15`)
- **Repository**: `https://github.com/weiyangzen/vuro` (100% standalone `Apache-2.0`; open protocol WIT IDLs `Apache-2.0 OR CC0-1.0`)
- **Policy Anchor**: `docs/open_seams/ring0_ring1_policy_v33.json` · `docs/open_seams/wit_v0_3_parity.json` · `verify/gates/M-014.sh`

## 1. Purpose & Non-Rewriting Git Transparency Statement

An adversarial engineering audit performed during the `b3ehive v3.3.0` reset identified nine quarantined hollow, stubbed, template-hardcoded, or non-interoperable subsystems shipped under premature annotated git tags **`v1.4.0`** and **`v2.0.0`**.

To preserve full public auditability and provenance:

1. **No silent history rewriting**: Annotated tags `v1.4.0` and `v2.0.0` remain intact in git history (`0` force pushes, `0` deleted tags, `0` retroactive mutation of the 59 prior `[x]` blueprint checkpoints).
2. **Explicit deprecation**: Both `v1.4.0` and `v2.0.0` are formally **DEPRECATED — DO NOT USE FOR PRODUCTION OR BENCHMARKING**. All headline claims tied to those tags (general-purpose `v1.4` compilation, executable `.vrb` packaging, 36-case TS->Vuro speedups, 12 sovereign zero-JS apps, browser compiler Wasm bundle, live per-program translation validation, RFC 8446 TLS 1.3 interoperability, and general GPU shader lowering) are retracted until replaced by verified `Vuro v1.5` (`Wave A`, `Wave B`, `Wave C`) artifacts.
3. **Quarantine-and-rebuild discipline**: Every hollow prototype remains explicitly cataloged on disk below with exact file paths, line ranges, and root-cause evidence so external reviewers can inspect both the failure modes and their `v3.3` replacements (`PLT-027..033`, `CIO-007..008`, `GPU-005..006`, `MIG-011..014`).

## 2. Git Tag Status Ledger (Immutable History Preserved)

| Git Tag | Annotated Tag Object OID | Tagged Commit SHA | Status | Disposition & Notes |
|---|---|---|---|---|
| `v1.3.0` | `34148b1e03c3e78c787ddc3a43d7fd78d10b77da` | `65d088b6a419415e9b488b10bcf14960c1d0f5c7` | **Retained Open-Seam Baseline** | Frozen `vuro:*@0.2.0` WIT IDLs, `VURORING`/`VLS2` C11/Rust ABI manifest (`M-010`, `M-013`). Note: `platform/vuro_v12/src/tv_witness.rs` (`Q-07`) and `platform/async_net_tls/src/tls13_stream.rs` (`Q-08`) are separately quarantined and superseded in `v1.5`. |
| `v1.3.1` | `6adc87ba2f11602f9b096009db4c74ad3208a03e` | `23a9e666fe1a2e68a9364d5f94dc2eab568a0157` | **Retained with TLS Erratum (`Q-08`)** | Persistent sandboxed worker fd-passing & Seatbelt C11 ABI (`PLT-017` / `M-011`) retained; hand-rolled `tls13_stream.rs` replaced by audited Ring-1 `rustls` (`PLT-031`). |
| `v1.4.0` | `473ac985ecc13c005d3a01147f86c91ef308f722` | `a78f17f0f667de39f23669fdfd2d67e3a3e1da46` | **DEPRECATED (Premature)** | Contains quarantined prototypes `Q-01`, `Q-02`, `Q-04`, `Q-05`, `Q-09` (plus inherited `Q-06`, `Q-07`, `Q-08`). Superseded by `Vuro v1.5` (`Waves A–C`). |
| `v2.0.0` | `287f437c02e226fcca28f92e61f4348c71217b79` | `60d8e1cc395b8b00f8d460c70cbde4f490504b24` | **DEPRECATED (Premature)** | Contains quarantined `Q-03` (`12/12` `{ return seed; }` placeholder sovereign apps) atop deprecated `v1.4.0`. True `v2.0` (`async/await`, traits, dynamic stdlib) is deferred until after `v1.5` Verified-Core closure (`M-015`..`M-017`). |

## 3. Quarantined Hollow & Incomplete Prototypes on Disk (`Q-01` .. `Q-09`)

Every file path and line range below was directly inspected on disk and is re-verified automatically by `verify/gates/M-014.sh`.

### `Q-01` — Disconnected `vuro_v14_core` Parser/Checker (`PLT-021`, `v1.4.0`)

- **Quarantined paths**:
  - `platform/vuro_v14_core/Cargo.toml` (lines `1-24`)
  - `platform/vuro_v14_core/src/parser.rs` (lines `281-294`, `391`, `484`, `504`, `516`, `568`)
  - `platform/vuro_v14_core/src/lib.rs` (lines `72-174`)
- **Inspected defect**:
  - `platform/vuro_v14_core/Cargo.toml` only imports `vuro-v12` (used for `ScalarType` in `platform/vuro_v14_core/src/types.rs`) and `vuro-async-net-tls`; it has **zero dependency or lowering path** to `platform/frontend`, `platform/hir`, `platform/c11_backend`, or `targets/migrate/wasm_backend`. It cannot compile `.vuro` into C11, Wasm32, WGSL, or PTX.
  - `platform/vuro_v14_core/src/parser.rs:281-294` defines `skip_until(&mut self, stop_comma: bool)` and invokes it at lines `391`, `484`, `504`, `516`, and `568` to skip arbitrary expressions in `let` initializers, `match` arms, `return` statements, and expressions rather than constructing an executable typed AST/HIR.
  - `platform/vuro_v14_core/src/lib.rs:72-174` runs a synthetic in-crate `SELFTEST_MODULE` over `ReactorBridge` (`nop`/`timer`), never executing compiled user `.vuro` logic.
- **Mandatory `v3.3` replacement**: `PLT-027` (`platform/vuro_v15_unified/`) + `PLT-028` (`platform/linear_contract_checker/`) + `PLT-029` (`platform/vuro_v15_codegen/`): ONE unified 18-keyword `frontend -> VuroHIR -> {Wasm32, WGSL, C11, PTX}` compiler with zero dialect forks.

### `Q-02` — Non-Executable `VMOD` Line-Hash `.vrb` Packer (`PLT-022`, `v1.4.0`)

- **Quarantined paths**:
  - `platform/vuro_pkg_vrb/src/debug_hmr.rs` (lines `310-321`, `343-368`)
  - `platform/vuro_pkg_vrb/src/vrb2.rs` (lines `1-272`)
- **Inspected defect**:
  - `platform/vuro_pkg_vrb/src/debug_hmr.rs:310-321` initializes the `.vrb` payload buffer with synthetic magic `b"VMOD"` rather than a real WebAssembly (`\0asm\x01\x00\x00\x00`) or native object payload.
  - `platform/vuro_pkg_vrb/src/debug_hmr.rs:343-368` (`compile_chunk`) writes `b"VBC1"` followed, for each non-comment source line (`lines 353-361`), by synthetic opcode `0x10` and the first 7 bytes of `sha256(line.trim_start())`. Those line hashes are completely non-executable, yet `vrb2.rs` seals them inside signed `VRB2` containers tagged `wasm32_mvp_simd`.
- **Mandatory `v3.3` replacement**: `PLT-029` (`platform/vuro_v15_codegen/`) emits genuine dead-stripped executable `\0asm\x01\x00\x00\x00` `VRB2` envelopes, instantiated and executed live out-of-process in Ring-1 `wasmtime` (`PLT-031`) and standard Node/Browser Wasm runtimes.

### `Q-03` — Twelve `{ return seed; }` Placeholder Sovereign Apps (`MIG-010`, `v2.0.0`)

- **Quarantined paths**:
  - `targets/migrate/sovereign_graduation/src/apps_12.rs` (lines `458`, `493`, `524`, `564`, `607`, `640`, `673`, `707`, `753`, `782`, `824`, `859`)
  - `targets/migrate/sovereign_graduation/src/graduate.rs` (lines `312`, `460-478`, `519`)
- **Inspected defect**:
  - All 12 of 12 "sovereign reference apps" in `apps_12.rs` embed single-line dummy `.vuro` functions whose entire body is `{ return seed; }` (`render_entry` L458, `step_board` L493, `rollup_cents` L524, `validate_batch` L564, `verify_hmac_batch` L607, `route_burst` L640, `eval_chain` L673, `verify_rfc6962` L707, `scan_tokens` L753, `step_particles` L782, `sweep_pairs` L824, `sort_morton_tiles` L859).
  - `graduate.rs:460-478` runs the disconnected `vuro_v14_core` parser on those stub strings and writes them to `src/main.vuro`, while `graduate.rs:312` and `graduate.rs:519` compute benchmark/parity outputs by calling hand-written Rust `app.native_fn` functions (`k01_markdown_blog` .. `k12_morton_sorter`).
- **Mandatory `v3.3` replacement**: `CIO-008` (`targets/cpu_io/hero34_real_oss_hotspots/`): 5 real-world 100%-`.vuro` OSS JS/TS hotspots (including production RFC 5322/MIME parser & zero-XSS HTML email sanitizer `.node` kernel) compiled end-to-end from `.vuro` with zero `native_fn` Rust stand-ins.

### `Q-04` — Rust-as-Vuro `MIG-008` `6x6` Showcase Oracle (`MIG-008`, `v1.4.0`)

- **Quarantined paths**:
  - `targets/migrate/showcase_36_oracle/src/cases.rs` (lines `24-27`, `79-530`)
  - `targets/migrate/showcase_36_oracle/src/kernels.rs` (lines `27-659`)
  - `targets/migrate/showcase_36_oracle/src/runner.rs` (lines `137-159`, `171-235`, `248-278`)
- **Inspected defect**:
  - All 36 `SHOWCASE_CASES` in `cases.rs:90-529` bind `kernel: fn(u32) -> String` directly to hand-written Rust functions in `kernels.rs`.
  - `runner.rs:227-235` (`run_vuro_slot`) benchmarks those host-compiled Rust function pointers in-process against a spawned Node.js `worker.cjs` subprocess (`runner.rs:171-220`), while `adapt_all_showcase_cases` (`runner.rs:137-159`) packs un-executed `VMOD` bytes and discards them before timing.
- **Mandatory `v3.3` replacement**: `MIG-011` (`10,000+` 4-way out-of-process differential fuzzer `C11 == Wasm32 == WGSL == RefEval`), `MIG-012` (automated anti-gaming receipt linter forbidding Rust-as-Vuro), and `CIO-008` (100% `.vuro`-compiled out-of-process benchmarks with full FFI curves).

### `Q-05` — 120-Byte (112B Section Body) 3-Export Stub Wasm Bundle (`MIG-009`, `v1.4.0`)

- **Quarantined paths**:
  - `targets/migrate/vibe_adapt_studio/src/wasm_bundle.rs` (lines `16`, `70-100`, `185-187`)
  - `targets/migrate/vibe_adapt_studio/studio/playground.mjs` (lines `1-157`)
- **Inspected defect**:
  - `wasm_bundle.rs:16` explicitly sets `WASM_TOOLCHAIN_TARGET = "emitted_mvp_wasm_bytes_offline_no_rust_wasm32_target"`, and `build_playground_wasm()` (`lines 70-100`) hand-assembles a 120-byte WebAssembly binary (8-byte `\0asm\x01\x00\x00\x00` preamble + 112-byte section payload, SHA-256 `bac94b86b129b7433dd5991c17e4be2aafacc903e367b4fd752d9dbcec61bbeb`) exporting only three trivial integer stubs: `abi_version`, `classify_tier_flags`, and `checksum_mix`.
  - `studio/playground.mjs` embeds that same 120-byte stub in `EMBEDDED_WASM_BASE64`; no real Vuro compiler was compiled to `wasm32-unknown-unknown`.
- **Mandatory `v3.3` replacement**: `PLT-032` (`platform/vuro_cli_web_compiler/`) + `MIG-012` (`targets/migrate/hero1_vurolang_playground/`): real `wasm32-unknown-unknown` `<1.5 MiB` gzipped browser compiler compiling user `.vuro` source into real `~7 KB` `.wasm` + `.wgsl` client-side.

### `Q-06` — Hardcoded Benchmark GPU Templates `FusedStencilVSearch` / `BlockPartialReduce` (`GPU-004`, `v1.2`–`v2.0`)

- **Quarantined paths**:
  - `targets/parallel_gpu/shader_dogfood/src/shader_ir.rs` (lines `33-34`, `62-135`, `227-405`)
  - `targets/parallel_gpu/shader_dogfood/src/emit_ptx.rs` (lines `33-34`, `367-598`)
  - `targets/parallel_gpu/shader_dogfood/src/emit_wgsl.rs` (lines `45-58`, `239-367`)
  - `targets/parallel_gpu/shader_dogfood/src/emit_spirv.rs` (lines `553-664`)
- **Inspected defect**:
  - `shader_ir.rs:227-405` pattern-matches two specific benchmark shapes into `KernelKind::FusedStencilVSearch` and `KernelKind::BlockPartialReduce`.
  - `emit_ptx.rs:367-547` (`emit_fused_stencil_vsearch_ptx`) and `emit_ptx.rs:549-598` (`emit_block_partial_reduce_ptx`)—plus parallel handlers in `emit_wgsl.rs` and `emit_spirv.rs`—emit pre-authored assembly/shader templates parameterized only by constants rather than generally lowering arbitrary HIR expressions and reductions.
- **Mandatory `v3.3` replacement**: `PLT-033` (`platform/wgsl_backend/`) + `GPU-005` (`targets/parallel_gpu/wgsl_general_oracle/`) + `GPU-006` (`targets/parallel_gpu/ptx_general_roofline/`): 100% general pure-array Auto-SoA & associative `reduce_sum`/`reduce_max` lowering to WGSL and `sm_86` PTX (`0` benchmark templates), benchmarked fairly against hand-written WGSL and CUDA C++ (`nvcc -O3`) with full H2D+kernel+D2H curves.

### `Q-07` — Hardcoded 4-Integer Tautological `tv_witness.rs` (`PLT-013` / `vuro_v12`, `v1.2`–`v2.0`)

- **Quarantined paths**:
  - `platform/vuro_v12/src/tv_witness.rs` (lines `83-168`)
- **Inspected defect**:
  - `extract_witnesses()` (`lines 83-124`) ignores the actual lowered user function bodies and emits four hardcoded integer `DeforestationRow` fixtures (`{ x: 10, vx: 2, mass: 5 }`, `{ x: -4, vx: 3, mass: 0 }`, `{ x: 25, vx: -1, mass: 8 }`, `{ x: 0, vx: 4, mass: 2 }` at `lines 90-93`, plus a 3-row fallback at `line 154`).
  - `build_soa_witness()` (`lines 137-142`) synthesizes dummy `(r + 1) * 10 + c` rows, and `build_perceus_witness()` (`lines 144-149`) fabricates a fixed 6-op Perceus list whenever `perceus_plan.ops` is empty—yielding tautological `19/19 TV_PASS` verification theater that fails to catch real compiler miscompilations.
- **Mandatory `v3.3` replacement**: `PLT-030` (`platform/verify_ir_tv/`, `formal/V15Specs/VerifyIrV15.lean`): real Alive2-style opt-in `vuro build --verify-ir` (`@verify(tv)`) checking actual pre/post user HIR ASTs, reporting honest `verified_fns/total_fns` (tagging `@fast_math` float fragments `SKIPPED`), and gated by a mandatory `20/20` Compiler Mutation-Kill Suite.

### `Q-08` — Hand-Rolled Non-RFC-8446 `tls13_stream.rs` (`PLT-019`, `v1.3.0`–`v2.0.0`)

- **Quarantined paths**:
  - `platform/async_net_tls/src/tls13_stream.rs` (lines `24-27`, `73-114`, `397-562`)
- **Inspected defect**:
  - `tls13_stream.rs:24-27` defines only four handshake message types (`HS_CLIENT_HELLO=1`, `HS_SERVER_HELLO=2`, `HS_ENCRYPTED_EXTENSIONS=8`, `HS_FINISHED=20`) and emits a bespoke non-RFC-8446 fixed-offset wire format (`emit_client_hello` L397–409, `emit_server_hello_and_finished` L411–447) with **zero** RFC 8446 extensions, `Certificate` (`11`), `CertificateVerify` (`15`), or X.509/ASN.1 DER parsing (`0` occurrences).
  - `OsSystemTlsBridge::verify_peer` (`lines 99-114`) only counts PEM headers in host CA bundles, optionally checks SNI equality and a raw X25519 key hash, and returns `SystemTlsDecision::Accept`—rendering it non-interoperable with real HTTPS servers and lacking PKI certificate-chain validation.
- **Mandatory `v3.3` replacement**: `PLT-031` (`platform/ring1_net_wasm_hitl/`): audited Ring-1 `rustls + aws-lc-rs/ring + rustls-native-certs` verified against live HTTPS endpoints alongside Ring-1 `wasmtime` and `vuro:hitl-signed-receipt@0.3.0`.

### `Q-09` — Comment-Stub Transpiler (`MIG-007`, `v1.4.0`)

- **Quarantined paths**:
  - `targets/migrate/hybrid_partitioner/src/partition.rs` (lines `417`, `961-969`)
- **Inspected defect**:
  - `summarize_stmt_vuro()` (`lines 961-969`) translates TypeScript AST statements into inert `//` comment placeholders (`"// let ..."`, `"// return <expr>"`, `"// if <cond> { ... }"`, `"// match <disc> { ... }"`, `"// loop { ... }"`, `"// stmt"`), truncated to `.take(4)` statements at `line 417`—emitting un-compilable comments rather than executable `.vuro` code.
- **Mandatory `v3.3` replacement**: `MIG-014` (`targets/migrate/profile_oxc_adapt/`): honest V8 `--cpu-prof` hotspot discovery (`vuro profile`) paired with audited Ring-1 `oxc_parser` (MIT) typed-signature stub extraction and Node-vs-Vuro zero-copy differential parity harnesses.

## 4. Retained Real Substrates & Dropped Overreach

| Category | Subsystems | `v3.3` Status |
|---|---|---|
| **Retained & Evolved (`KEEP & EVOLVE`)** | `platform/frontend/`, `platform/hir/`, `platform/c11_backend/`, `targets/migrate/wasm_backend/` | Evolved in-place into unified `Vuro v1.5` 18-keyword compiler (`PLT-027..029`, Ring-0 `0` external crates). |
| **Retained Verified TCB & Systems (`KEEP`)** | Lean 4 `VuroFormal` + `VuroModel` + `89/89` `verify/formal_mbt/`, `platform/pal/`, `platform/runtime_mem/`, `platform/hardening/`, `platform/host_abi_v2/`, `platform/os_sandbox/`, `platform/open_idls/` | Strictly Ring-0 (`0` external crates); non-regression preserved plus 4 new Anti-Cartesian Exclusion theorems (`PLT-027`). |
| **Dropped from `v1.5` Core (`DROP`)** | Toy 36-case TC39 Test262 (`targets/migrate/showcase_36_oracle/src/test262_oracle.rs`); mandatory LLVM/MLIR-20 build dependency (`platform/mlir_backend/` demoted to optional Linux plugin) | Replaced by `10,000+` 4-way differential fuzzing (`MIG-011`) and genuinely Zero-LLVM Tier C1 (`Wasm32`/`WGSL`) + honestly credited Tier C2 (`cc -O3`). |

## 5. Honest Commitments (`Vuro v1.5` Launch Bar)

1. **Two-Tier Build Honesty**: Tier C1 (`<50 ms` pure-Rust `Wasm32`/`WGSL` + dev C11 `-O0/-O1`) is genuinely Zero-LLVM; Tier C2 (`~200–600 ms` release native/`.node`) explicitly credits host `cc`/`clang`/`gcc -O3`.
2. **Ring-0 / Ring-1 Dependency Split**: Enforced mechanically by `docs/open_seams/ring0_ring1_policy_v33.json` and `verify/gates/M-014.sh` (`0` external crates in Ring-0; `0` GPL/AGPL/LGPL/proprietary licenses repository-wide).
3. **100% Standalone Apache-2.0 Open Platforms**: Zero features gated behind closed-source runtimes; zero proprietary back-references anywhere in `docs/`, `platform/`, `targets/`, or `blueprint_stack.json`.
4. **Documentation Realignment**: This erratum is the authoritative truth baseline from Layer `L15` forward; `README.md`, `README.zh-CN.md`, and `README.ja.md` are realigned to verified Wave A–C receipts at final Wave C closure (`top#M-017`) under strict path ownership.
