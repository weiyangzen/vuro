# 00_Vuro_V2_Master — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/blueprints_v2/00_Vuro_V2_Master_Blueprint.md` (`blueprint_id: Vuro_V2_Master`, `sha256: a57772042bfcc44f`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **4** | Accepted `[x]`: **4** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **8,000**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L0` | `[x]` | `V2-M-01` | Freeze `Vuro v2.0` Language Grammar, ABI Backward-Compatibility Contract (`vuro_rt_v1`/`VRB2`/`HitlSignedReceipt@0.3.0`) & Unified Cargo Workspace: defines `docs/v2_language_spec.md` (generics/traits, stackless `async`/`await`, multi-file `vuro.toml` module graph, native AOT CLI flags `--target native-{macos-arm64,win-x64,linux-x64,linux-arm64}`), consolidates root `Cargo.toml` workspace covering all active `v2.0` crates, and enforces `cargo-deny` SPDX Apache-2.0/MIT/BSD/LLVM-exception cleanliness (`0` GPL/AGPL, `0` proprietary credentials). Gate PASS verifies `cargo metadata --no-deps`, `0` SPDX violations, and 100% pass on existing `v1.6.0` regression suite. | `2,150 / loc<2800` | `[]` | `verify/gates/V2-M-01.sh` |
| `L3` | `[x]` | `V2-M-02` | Wave 1 Closure — `Vuro v2.0` Formal Generics, Stackless `async`/`await` & Multi-File Incremental Compiler: certifies Lean 4.34 `Vuro2Sound.vuro2_monomorph_async_sound` (`0 sorry`, `leanchecker` clean), monomorphized generic `Table<T>` + trait bounds executing across Wasm & C11 targets with `0` heap boxing, stackless `async`/`await` passing 500 concurrent structured-cancellation I/O tasks with `0` handle leaks, and `< 20 ms` incremental multi-file rebuilds across a 50-module project. | `1,950 / loc<2600` | `[V2-M-01, PLT_Vuro2_Core#V2-PLT-04]` | `verify/gates/V2-M-02.sh` |
| `L4` | `[x]` | `V2-M-03` | Wave 2 Closure — 3-OS Native Machine-Code AOT, Production `vuro.pm` & Full `vuro-lsp` v2 + DAP: certifies native Mach-O/PE/ELF binaries matching Wasm/C11 across `10,000` differential fuzz traces (`0` divergences, `0` system `clang` calls), live `vuro.pm` publish/resolve/verify round-trip with Ed25519 + transparency log + `0` `postinstall` execution, and multi-file `vuro-lsp` v2 (goto-def, rename, hover, diagnostics `< 25 ms` P99, DAP breakpoint stepping) across VS Code/Zed/Neovim adapters. | `2,050 / loc<2600` | `[V2-M-02, LEAF_Native_AOT_Backend#V2-AOT-03, LEAF_VuroPM_Registry#V2-PM-03, LEAF_IDE_LSP2_Tooling#V2-LSP-02]` | `verify/gates/V2-M-03.sh` |
| `L5` | `[x]` | `V2-M-04` | Final `Vuro v2.0.0` GA Release, `b3elean` StackCert & Cross-Repo Compatibility Signoff: verifies `16/16` `[x]` items, kernel-verified `formal/V20StackCert.lean` (`b3elean`, `0 sorry`) + `Vuro2Sound.vuro2_monomorph_async_sound`, zero regression on all `78` `v1.6.0` items + `VuroMat v4.0` `.vrb` / `vurolang.com` Wasm / `v1.6.0` `.node` contract fixtures, trilingual EN/ZH/JA release notes (JA polished via `localize`), and signed GitHub Release binaries for macOS/Windows/Linux. | `1,850 / loc<2400` | `[V2-M-03]` | `verify/gates/V2-M-04.sh` |

```mermaid
flowchart LR
    V2_M_01["V2-M-01 [x]"]
    V2_M_02["V2-M-02 [x]"]
    V2_M_03["V2-M-03 [x]"]
    V2_M_04["V2-M-04 [x]"]
    V2_M_01 --> V2_M_02
    V2_M_02 --> V2_M_03
    V2_M_03 --> V2_M_04
```
