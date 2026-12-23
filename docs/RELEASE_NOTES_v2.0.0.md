<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->
# Vuro v2.0.0 GA Release Notes

**English** · [简体中文](RELEASE_NOTES_v2.0.0.zh-CN.md) · [日本語](RELEASE_NOTES_v2.0.0.ja.md)

- **Release**: `Vuro v2.0.0` (Open-Source Language & Toolchain GA)
- **License**: `Apache-2.0 WITH LLVM-exception` (`0` GPL/AGPL/LGPL dependencies across the `11`-crate unified Cargo workspace)
- **Baseline Compatibility**: `100%` backward-compatible with `Vuro v1.6.0` (`vuro_rt_v1`, `VRB2`, `HitlSignedReceipt@0.3.0`, `VuroHostABI v2`, and all `9` frozen CLI targets)
- **Formal Certification**: Lean `4.34.0` `Vuro2Sound.vuro2_monomorph_async_sound` (`0` `sorry`, `leanchecker` clean) and `b3elean` `formal/V20StackCert.lean` (`16` nodes, `26` edges, `0` `sorry`)
- **Measurement Environment**: Apple Silicon (`Darwin arm64`), `rustc 1.99.1`, `Lean 4.34.0`, `Node.js v22.14.0`

> [!NOTE]
> **Historical Provenance**: An earlier premature prototype tag documented in [`RELEASE_ERRATUM_V14_V20.md`](RELEASE_ERRATUM_V14_V20.md) was explicitly deprecated without rewriting git history. This `v2.0.0` GA release is built directly on the verified `v1.6.0` (`78/78` `b3elean` baseline) core and completes all `16` items across `5` blueprints, with every figure below measured live from `verify/waves_v2/wave1_core_receipt.json` and `verify/waves_v2/wave2_ecosystem_receipt.json`.

---

## 1. Formally Verified Generics, Traits & Polymorphic SoA `Table<T>`

Vuro `v2.0.0` extends the `18` frozen `v1.6.0` keywords with `10` additive keywords (`trait`, `impl`, `where`, `type`, `async`, `await`, `scope`, `use`, `pub`, `mod`) for `28` keywords in total, preserving zero-GC predictable latency:

- **Compile-Time Monomorphization (`platform/vuro_v20_generics`)**: Supports `<T: Trait>` bounds, associated types, deterministic orphan-rule trait coherence, and polymorphic Auto-SoA `Table<T>` column layouts (`16`-byte SIMD alignment, `MAX_MONO_DEPTH = 16`, `0` vtable calls, `0` heap boxing).
- **Lean `4.34.0` Soundness Proof (`formal/Proofs/Vuro2Sound.lean`)**: `Vuro2Sound.vuro2_monomorph_async_sound` (`0` `sorry`, `0` warnings, axioms `[propext, Classical.choice, Quot.sound]` only) machine-proves type and effect preservation under monomorphization, linear handle safety across `await` and cancellation, and conservative `v1.6.0` subset embedding.
- **Empirical Verification**: `41` positive generic, trait, and polymorphic SoA programs verified bit-exact across `RefEval == Wasm32 == C11`, alongside `20` negative static rejections for unsatisfied bounds and incoherent implementations.

---

## 2. Native Stackless `async`/`await` & Incremental Multi-File Compiler

- **Zero-Heap Stackless State Machines (`platform/vuro_v20_async`)**: Lowers `async fn` and `await` into fixed-size enum state machines (`3` states, `32`-byte frame in the benchmark suite) verified statically by `linear_contract_checker` across every suspension boundary (`E_LEASE_ACROSS_AWAIT`, `9` negative static rejections).
- **Structured Concurrency Runtime**: Wired into `platform/async_net_tls` (`kqueue`, `io_uring`/`epoll`, `IOCP`). In the `500`-task concurrent cancellation benchmark (`200` completed, `300` cancelled mid-flight, `650` handles acquired, `400` handles dropped on cancel), Vuro records `0` leaked handles, `0` double-frees, `0` lingering live sockets, and `0` heap allocations per poll step.
- **Multi-File Module Graph & BLAKE3 Incremental Cache (`platform/vuro_v20_modules_incr`)**: Adds `vuro.toml` package manifests, DAG module loading (`use pkg::mod::sym;`), `pub`/`pub(pkg)` visibility, `E_IMPORT_CYCLE` rejection, and content-addressed caching. Across a `50`-module generic and async workspace, cold builds finish in `10.914 ms` (`< 150 ms` SLO) and single-leaf incremental rebuilds finish in `2.214 ms` P50 / `2.745 ms` P95 (`< 20 ms` SLO, `1` module recompiled, `49` cache hits, byte-identical to clean builds).

---

## 3. Standalone 3-OS Native Machine-Code AOT Backend

Vuro `v2.0.0` adds `4` standalone native machine-code targets powered directly by Cranelift (`0.116.1`) with `0` external `cc`/`clang` invocations:

- **Cross-OS Codegen & Zero-`clang` Linking (`targets/native_aot/cranelift_codegen`)**: Emits real Mach-O (`native-macos-arm64`, `aarch64-apple-darwin`, `0xfeedfacf`), PE/COFF (`native-win-x64`, `x86_64-pc-windows-msvc`, `0x8664`), and ELF64 (`native-linux-x64`, `native-linux-arm64`, `0x7f454c46`) object files and executables. Verified under a poisoned `cc`/`clang`/`gcc`/`c99` `PATH`: `64/64` benchmarks match `Native AOT == Wasm32 == RefEval`, and `50`-module native compilation completes in `32.28 ms` (`< 200 ms` SLO, `100` functions, `152,400` bytes).
- **NEON/AVX2 SIMD, C-ABI FFI & DWARF v5 Debug Info (`targets/native_aot/simd_ffi_debuginfo`)**: Auto-vectorizes SoA `Table<T>` loops (plus optional `--release-llvm` vector IR emission), achieving a `9.39x` speedup on the `1,000,000`-row SoA benchmark (`15.351 ms` scalar vs `1.634 ms` NEON SIMD, `max_abs_diff = 0.0`, `>= 3.5x` SLO). Exports C-ABI `.a` (`staticlib`), `.dylib` (`cdylib`), and `.h` headers verified against a live C11 host, plus DWARF v5 and CodeView PDB symbols passing `dwarfdump --verify` (`No errors.`) and `lldb` `.vuro` source-line breakpoints.
- **4-Way Differential Conformance (`targets/native_aot/diff_fuzz_conformance`)**: Executes `10,000` randomized generic, async FSM, SoA, and trap programs (`8,500` value, `1,000` async FSM, `500` trap; `1,500` ASan/UBSan traces; `12,406` `--verify-ir` functions) in `7.98 s` across `RefEval`, `Wasm32`, `C11`, and `Native AOT` with `0` divergences, `0` UB errors, and `0` native AOT `cc` calls (plus a `500`-trace independent-seed CLI check with `0` divergences and `0` UB errors).

---

## 4. Production `vuro.pm` Sovereign Package Registry & Supply-Chain Security

- **Content-Addressed Registry Server & Edge Adapter (`targets/vuro_pm/registry_server`)**: Self-hostable `vuro-pm-server` plus Cloudflare Workers/R2/D1 edge adapter serving immutable BLAKE3/SHA-256 `.vpkg` tarballs and sparse SemVer indices. Enforces yank-only immutability (HTTP `409` on overwrite), Levenshtein anti-typosquatting (`3` attack names blocked), OIDC + Ed25519 publisher authentication, and RFC 6962 Merkle transparency proofs (`0` bypasses).
- **Deterministic PubGrub Solver & Zero-`postinstall` CLI (`targets/vuro_pm/cli_resolver_lockfile`)**: Resolves a `120`-package (`340`-edge) diamond graph in `11.985 ms` (`< 80 ms` SLO) with `11`-step conflict explanations, supports offline `vuro vendor`, rejects tampered `.vpkg` blobs and undeclared `effect(net/fs)` escalations, and architecturally bans install-time scripts (`0` subprocess spawns; binary symbol audit confirms `0` imported process-spawn symbols).
- **Supply-Chain Audit & Official Seed Packages (`targets/vuro_pm/audit_sbom_seeds`)**: `vuro audit` exports byte-reproducible `CycloneDX 1.5` and `SPDX 2.3` SBOMs, transitive `effect(...)` capability graphs, and Ed25519-verified advisory checks. All `25/25` official seed packages (`vuro-json`, `vuro-http`, `vuro-sql`, `vuro-crypto`, `vuro-regex`, `vuro-csv`, `vuro-toml`, `vuro-simd-math`, and `17` companion packages) pass live publish, locked install, audit, and 3-way parity (`25` signed, `0` unsigned, `0` unverified).

---

## 5. Cross-File IDE `vuro-lsp` v2, `vuro-dap`, `vuro fmt` & `vuro doc`

- **Cross-File Semantic Language Server (`targets/ide_lsp2/vuro_lsp_v2`)**: Zero-external-crate LSP `3.17` server providing cross-file go-to-definition, find-all-references, workspace rename (`17` files renamed with `0` broken builds), hover with inferred types and effects, completion, inlay hints, semantic tokens, and quick-fix code actions (`E_LEASE_ACROSS_AWAIT`, `E_TRAIT_UNSATISFIED`, `E_IMPORT_CYCLE`, missing imports). Over live stdio JSON-RPC on a `50`-file workspace, P99 latencies measure `0.078 ms` (diagnostics), `0.039 ms` (hover), and `0.129 ms` (completion), well below the `25 ms` SLO, with `0` crashes across `1,000` fuzzed partial edits.
- **Debugger, Formatter, Doc Generator & Editors (`targets/ide_lsp2/dap_fmt_doc_editors`)**: Live `vuro-dap` supports breakpoints, stepping, and SoA `Table<T>` variable inspection (cross-leaf certified against `vuro-aot-ext` DWARF v5 objects with `5` line entries and `0` `cc` calls). Canonical `vuro fmt` passes `100%` byte-for-byte idempotency across `69` `.vuro` files; `vuro doc` generates HTML, Markdown, and `search-index.json` (`12` links checked, `0` broken); VS Code (`.vsix`), Zed, and Neovim editor manifests are validated cleanly.

---

## 6. Verified `v2.0.0` GA Summary Table

| Pillar | Live Measured Result | SLO Target | Gate |
| :--- | :--- | :--- | :--- |
| Formal Soundness & StackCert | `0` `sorry`, `leanchecker` clean, `16` nodes / `26` edges certified | `0` `sorry`, clean axioms | `V2-PLT-01`, `V2-M-04` |
| Generics & Polymorphic SoA | `41` positive (`RefEval == Wasm32 == C11`), `20` negative rejected, `0` boxing | `0` vtable/heap boxing | `V2-PLT-02` |
| Stackless `async`/`await` | `500` concurrent tasks (`300` cancelled), `0` leaks, `0` allocs/poll | `0` leaked handles | `V2-PLT-03` |
| Multi-File Incremental Build | `50` modules: `10.914 ms` cold, `2.745 ms` P95 incremental (`49` cache hits) | `< 150 ms` cold, `< 20 ms` P95 | `V2-PLT-04` |
| Direct Native AOT (4 Targets) | `64/64` parity, `32.28 ms` (`50` modules), `0` `cc`/`clang` calls | `< 200 ms`, `0` `cc` calls | `V2-AOT-01` |
| Native SIMD, C-ABI & DWARF v5 | `9.39x` NEON speedup (`1,000,000` rows), `.a`/`.dylib` + `dwarfdump` clean | `>= 3.5x` speedup | `V2-AOT-02` |
| 4-Way Differential Conformance | `10,000` traces (`7.98 s`), `0` divergences, `0` UB, `12,406` IR fns | `0` divergences, `0` UB | `V2-AOT-03` |
| Live `vuro.pm` & PubGrub CLI | `120`-pkg solve in `11.985 ms`, `0` subprocess spawns, `0` bypasses | `< 80 ms`, `0` `postinstall` | `V2-PM-01`, `V2-PM-02` |
| SBOM Audit & Seed Packages | `25/25` signed seeds, `0` unsigned, reproducible `CycloneDX 1.5` & `SPDX 2.3` | `25/25` signed, `0` unsigned | `V2-PM-03` |
| IDE `vuro-lsp` v2, DAP, `fmt`/`doc` | P99 `0.078 ms` diag / `0.129 ms` comp, `1,000` fuzz edits `0` crashes, `69` `fmt` files | `< 25 ms` P99, `0` crashes | `V2-LSP-01`, `V2-LSP-02` |

---

## 7. `v1.6.0` Backward Compatibility & Reproducible Verification

Every frozen `v1.6.0` contract remains byte-compatible: `vuro_rt_v1` (`16`-byte aligned Auto-SoA, `8`-byte generational `Handle<T>`), `VRB2` (`112`-byte header + `52`-byte `VEAT` trailer), `HitlSignedReceipt@0.3.0` (immutable SHA-256 with `@0.2.0` and `@0.1.0` coexistence, `symmetric_mac_allowed = false`), `VuroHostABI v2` (`24`-byte `ReactorCompletion`), all `9` frozen CLI targets (`wasm`, `vrb`, `js`, `c`, `wgsl`, `glsl`, `ptx`, `node`, `check`), live `.node` N-API v8 addons, and the self-hosted `vuro_web_compiler.wasm` browser compiler.

All `11` active `v2.0.0` crates build and test cleanly in the unified root Cargo workspace (`0` warnings, `0` SPDX violations, `0` hardcoded host paths). Reproduce the full certification end-to-end with:

```bash
cargo test --workspace --release
bash verify/gates/V2-M-01.sh
bash verify/gates/V2-M-02.sh
bash verify/gates/V2-M-03.sh
bash verify/gates/V2-M-04.sh
```
