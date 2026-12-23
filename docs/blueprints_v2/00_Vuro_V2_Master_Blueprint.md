# Vuro v2.0 Open-Source Language & Toolchain Completion — Master Blueprint (`b3ehive v3.3 — empirical`)

```yaml
blueprint_id: Vuro_V2_Master
role: master
stack_manifest: docs/blueprints_v2/blueprint_stack.json
same_name_gantt: docs/blueprints_v2/00_Vuro_V2_Master_Gantt.md
stable_id_pattern: "^V2-M-[0-9]{2}$"
revision: b3ehive-v3.3-v2_0
budget_enforcement: empirical
```

## 1. Context & Non-Regression Constitution (`weiyangzen/vuro`, Apache-2.0 with LLVM-exception)

`weiyangzen/vuro` `v1.6.0` (`7536cf6`, `194,484` measured LOC across `platform/` `94,812`, `targets/` `67,354`, `verify/` `23,508`, `formal/` `8,178`, `stdlib/` `632`, `78/78 [x]` historical items) already delivers the unified 9-target CLI (`wasm`, `vrb`, `js`, `c`, `wgsl`, `glsl`, `ptx`, `node`, `check`), 16B SIMD `vuro_rt_v1`, `VRB2`, `HitlSignedReceipt@0.3.0`, and Lean 4 `--verify-ir` translation validation.

**`Vuro v2.0` closes the 4 remaining open-source compiler & ecosystem pillars WITHOUT breaking `VuroMat v4.0` or `vurolang.com`**:
1. **Generics Monomorphization & Trait Constraints (`V2-PLT-02`)**: Zero-GC monomorphized generics + trait bounds + SoA `Table<T>` polymorphism, formally proven sound in Lean 4.34 (`V2-PLT-01`).
2. **Native Stackless `async`/`await` + Structured Concurrency (`V2-PLT-03`)**: Zero-heap state-machine lowering wired into `platform/async_net_tls` (`io_uring`/`kqueue`/`IOCP`) with linear handle cancellation safety.
3. **Standalone Native Desktop/Server Machine-Code AOT Backend (`V2-AOT-01..03`)**: Direct Cranelift/LLVM native Mach-O (macOS arm64), PE (Windows x64), and ELF (Linux x64/arm64) binaries & `.a`/`.dylib` libraries with `0` external C compiler dependency and `10,000`-trace Wasm/C11/Native differential parity.
4. **Production `vuro.pm` Sovereign Package Registry (`V2-PM-01..03`) & Full Cross-File IDE `vuro-lsp` v2 + DAP Debugger (`V2-LSP-01..02`)**: Upgrades `platform/sovereign_registry` and `platform/lsp_lite` into production cloud registry + VS Code/Zed/Neovim IDE toolchain.

## 2. Exact `v1.6.0 -> v2.0.0` `keep` / `integrate` / `retire` Matrix (`194,484 LOC` Baseline)

| Existing `v1.6.0` Area | Measured LOC | `v2.0` Disposition | Target `v2.0` Owners | Non-Regression Rule |
|---|---:|---|---|---|
| `formal/{Specs,Proofs,V15Specs}/*`, `stdlib/*`, `targets/{cpu_io,parallel_gpu,migrate}/*`, `verify/*` | `99,672` | **`KEEP (Frozen)`** | Preserved (`V2-M-01`) | `100%` of `v1.6.0` `vuro_rt_v1`, `VRB2`, `HitlSignedReceipt@0.3.0`, & 9 targets stay byte-compatible |
| `platform/{vuro_v15_unified,linear_contract_checker,vuro_v15_codegen,async_net_tls,mlir_backend,sovereign_registry,lsp_lite}` | `38,420` | **`INTEGRATE & EXTEND`** | `V2-PLT-01..04`, `V2-AOT-01..03`, `V2-PM-01..03`, `V2-LSP-01..02` | Retain core engines; upgrade to monomorphized generics, native AOT, live `vuro.pm`, & multi-file LSP v2 |
| Remaining `platform/*` (`vuro_web_*`, `wgsl_backend`, `glsl300_backend`, `c11_backend`, `vuro_pkg_vrb`, `ring1_net_wasm_hitl`, etc.) | `56,392` | **`KEEP (Active)`** | Unchanged (`V2-M-01`) | Zero regression verified by `V2-M-04` |
| **Net-New `v2.0` Engineering (`16` Items)** | **`0`** | **`NEW + EXTEND`** | **`V2-M-01..04`, `V2-PLT-01..04`, `V2-AOT-01..03`, `V2-PM-01..03`, `V2-LSP-01..02`** | **`54,400` item `est_loc` (`14,950` retained/upgraded + `39,450` net-new, max item `4,450`)** |

## 3. Architecture `DECIDE` Ledger

- `DECIDE v16-abi-backward-compat-hard-freeze` because `zenkit-labs/vuromat` v4.0 and `zenkit-labs/vurolang.com` v2.0 run in parallel against frozen `vuro_rt_v1` + `VRB2` + `HitlSignedReceipt@0.3.0`; every `v1.6.0` `.vuro` module MUST compile unchanged under `v2.0` with `0` ABI drift.
- `DECIDE zero-gc-monomorphization-and-stackless-async` because boxed trait objects and heap-allocated Future closures violate Vuro's zero-GC deterministic latency contract; `V2-PLT-02/03` lower generics via compile-time monomorphization and `async fn` via stackless enum state machines verified linear by `linear_contract_checker`.
- `DECIDE cranelift-default-plus-llvm-opt-aot` because Cranelift provides `< 100 ms` incremental native compiles with pure-Rust Apache-2.0/LLVM-exception linkage (zero system `clang` required), while an optional `--release-llvm` LTO pass delivers peak SIMD throughput for compute kernels.
- `DECIDE zero-postinstall-sovereign-vuropm` because npm's `postinstall` arbitrary code execution is the #1 JS supply-chain exploit vector; `vuro.pm` bans install-time scripts completely, requires Ed25519 + transparency log signatures, and displays compile-time `effect(...)` capability manifests on every package.

## 4. Canon

| ID | Reference | Governs |
|---|---|---|
| `C-VURO-V16` | `weiyangzen/vuro` `v1.6.0` (`7536cf6`, `194,484 LOC`, `vuro_rt_v1`, `VRB2`, `HitlSignedReceipt@0.3.0`) | Frozen backward-compatible ABI & 9-target non-regression baseline |
| `C-VURO2-FORMAL` | `formal/V20Specs/Vuro2SoundSpec.lean` + Lean 4.34 `leanchecker` | Formal soundness of monomorphization, linear ownership across `await`, and capability preservation |
| `C-OPEN-LICENSE` | Apache-2.0 with LLVM-exception (`LICENSE`, `0` GPL/AGPL/proprietary leak) | Open-source license cleanliness across all `v2.0` crates and `vuro.pm` artifacts |

## 5. Checklist

### L0 — Constitutional ABI Freeze & `v2.0` Specification

- [x] [V2-M-01] Freeze `Vuro v2.0` Language Grammar, ABI Backward-Compatibility Contract (`vuro_rt_v1`/`VRB2`/`HitlSignedReceipt@0.3.0`) & Unified Cargo Workspace: defines `docs/v2_language_spec.md` (generics/traits, stackless `async`/`await`, multi-file `vuro.toml` module graph, native AOT CLI flags `--target native-{macos-arm64,win-x64,linux-x64,linux-arm64}`), consolidates root `Cargo.toml` workspace covering all active `v2.0` crates, and enforces `cargo-deny` SPDX Apache-2.0/MIT/BSD/LLVM-exception cleanliness (`0` GPL/AGPL, `0` proprietary credentials). Gate PASS verifies `cargo metadata --no-deps`, `0` SPDX violations, and 100% pass on existing `v1.6.0` regression suite.
  - layer: L0
  - depends_on: []
  - owned_paths: docs/v2_language_spec.md, docs/v2_abi_compat_matrix.json, verify/gates/V2-M-01.sh
  - oracle: verify/gates/V2-M-01.sh
  - tier: T1
  - budget: loc<2800
  - est_loc: 2150
  - estimate_basis: 0 retained + 2,150 new (v2 grammar & trait/async spec 1,150 + ABI compat JSON 450 + workspace/SPDX gate script 550)
  - canon: [C-VURO-V16, C-OPEN-LICENSE]

### L3 — Wave 1 Closure: Verified `v2.0` Language Core & Incremental Multi-File Compiler

- [x] [V2-M-02] Wave 1 Closure — `Vuro v2.0` Formal Generics, Stackless `async`/`await` & Multi-File Incremental Compiler: certifies Lean 4.34 `Vuro2Sound.vuro2_monomorph_async_sound` (`0 sorry`, `leanchecker` clean), monomorphized generic `Table<T>` + trait bounds executing across Wasm & C11 targets with `0` heap boxing, stackless `async`/`await` passing 500 concurrent structured-cancellation I/O tasks with `0` handle leaks, and `< 20 ms` incremental multi-file rebuilds across a 50-module project.
  - layer: L3
  - depends_on: [V2-M-01, PLT_Vuro2_Core#V2-PLT-04]
  - owned_paths: verify/waves_v2/wave1_core_receipt.json, verify/gates/V2-M-02.sh
  - oracle: verify/gates/V2-M-02.sh
  - tier: T3
  - budget: loc<2600
  - est_loc: 1950
  - estimate_basis: 0 retained + 1,950 new (Lean oracle runner + 50-module incremental benchmark + 500-task async cancellation & linear leak gate)
  - canon: [C-VURO2-FORMAL, C-VURO-V16]

### L4 — Wave 2 Closure: Native 3-OS AOT Binaries, Live `vuro.pm` Registry & IDE `vuro-lsp` v2

- [x] [V2-M-03] Wave 2 Closure — 3-OS Native Machine-Code AOT, Production `vuro.pm` & Full `vuro-lsp` v2 + DAP: certifies native Mach-O/PE/ELF binaries matching Wasm/C11 across `10,000` differential fuzz traces (`0` divergences, `0` system `clang` calls), live `vuro.pm` publish/resolve/verify round-trip with Ed25519 + transparency log + `0` `postinstall` execution, and multi-file `vuro-lsp` v2 (goto-def, rename, hover, diagnostics `< 25 ms` P99, DAP breakpoint stepping) across VS Code/Zed/Neovim adapters.
  - layer: L4
  - depends_on: [V2-M-02, LEAF_Native_AOT_Backend#V2-AOT-03, LEAF_VuroPM_Registry#V2-PM-03, LEAF_IDE_LSP2_Tooling#V2-LSP-02]
  - owned_paths: verify/waves_v2/wave2_ecosystem_receipt.json, verify/gates/V2-M-03.sh
  - oracle: verify/gates/V2-M-03.sh
  - tier: T3
  - budget: loc<2600
  - est_loc: 2050
  - estimate_basis: 0 retained + 2,050 new (3-OS AOT diff-fuzz aggregator + live vuro.pm supply-chain E2E + LSP v2/DAP acceptance suite)
  - canon: [C-VURO-V16, C-OPEN-LICENSE]

### L5 — Final `Vuro v2.0.0` Open-Source GA & Cross-Repo Parity Certification

- [x] [V2-M-04] Final `Vuro v2.0.0` GA Release, `b3elean` StackCert & Cross-Repo Compatibility Signoff: verifies `16/16` `[x]` items, kernel-verified `formal/V20StackCert.lean` (`b3elean`, `0 sorry`) + `Vuro2Sound.vuro2_monomorph_async_sound`, zero regression on all `78` `v1.6.0` items + `VuroMat v4.0` `.vrb` / `vurolang.com` Wasm / `v1.6.0` `.node` contract fixtures, trilingual EN/ZH/JA release notes (JA polished via `localize`), and signed GitHub Release binaries for macOS/Windows/Linux.
  - layer: L5
  - depends_on: [V2-M-03]
  - owned_paths: formal/V20StackCert.lean, verify/waves_v2/v2_final_ga_receipt.json, verify/gates/V2-M-04.sh
  - oracle: verify/gates/V2-M-04.sh
  - tier: T3
  - budget: loc<2400
  - est_loc: 1850
  - estimate_basis: 0 retained + 1,850 new (final GA receipt + V20StackCert.lean + cross-repo vuro_rt_v1/VRB2/.node smoke & SPDX zero-leak audit)
  - canon: [C-VURO-V16, C-VURO2-FORMAL, C-OPEN-LICENSE]
