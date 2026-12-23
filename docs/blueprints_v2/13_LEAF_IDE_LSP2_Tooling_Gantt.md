# 13_LEAF_IDE_LSP2_Tooling — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/blueprints_v2/13_LEAF_IDE_LSP2_Tooling_Blueprint.md` (`blueprint_id: LEAF_IDE_LSP2_Tooling`, `sha256: 5c106c7845406ca5`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **2** | Accepted `[x]`: **2** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **8,300**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L3` | `[x]` | `V2-LSP-01` | Full Cross-File Semantic `vuro-lsp` v2 Server: integrates directly with `V2-PLT-04`'s incremental multi-file HIR & monomorphizer to serve real-time diagnostics (generics/trait bounds, linear handle move/borrow spans, `async` cancellation hazards, `effect(...)` mismatches), cross-module go-to-definition, find-all-references, workspace-wide symbol rename, hover with inferred types/effects, completion, inlay hints, semantic tokens, and quick-fix code actions in `< 25 ms` P99 over a 50-module project. Gate PASS drives live JSON-RPC LSP stdio sessions asserting `< 25 ms` P99 diagnostics/completion, accurate cross-file rename across 15 files (`0` broken compiles), and `0` crashes across 1,000 fuzzed partial-edit keystrokes. | `4,450 / loc<4800` | `[Vuro_V2_Master#V2-M-01, PLT_Vuro2_Core#V2-PLT-01, PLT_Vuro2_Core#V2-PLT-04]` | `verify/gates/V2-LSP-01.sh` |
| `L4` | `[x]` | `V2-LSP-02` | `vuro-dap` Source-Level Debugger, Canonical `vuro fmt`, `vuro doc` & VS Code / Zed / Neovim Packages: implements Debug Adapter Protocol (`vuro-dap`) consuming standard DWARF v5 / CodeView PDB binary debug info and Wasmtime debug hooks (breakpoints, step-in/over, SoA `Table<T>` variable inspection, zero cross-leaf coupling to `LEAF_Native_AOT_Backend`; cross-leaf `V2-AOT-02 + V2-LSP-02` E2E is certified in `V2-M-03`), idempotent AST formatter `vuro fmt --check`, static HTML/Markdown doc generator `vuro doc`, and packaged VS Code `.vsix`, Zed extension, and Neovim `nvim-lspconfig` manifests. Gate PASS verifies DAP breakpoint hit & variable inspection on a generic+async `.vuro` program, `vuro fmt` idempotency (`fmt(fmt(x)) == fmt(x)`) across 100% of repo `.vuro` files, and valid `.vsix` / Zed extension packaging. | `3,850 / loc<4600` | `[V2-LSP-01]` | `verify/gates/V2-LSP-02.sh` |

```mermaid
flowchart LR
    V2_LSP_01["V2-LSP-01 [x]"]
    V2_LSP_02["V2-LSP-02 [x]"]
    V2_LSP_01 --> V2_LSP_02
```
