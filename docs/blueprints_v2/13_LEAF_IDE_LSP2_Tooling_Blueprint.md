# Leaf 3: Full Cross-File IDE `vuro-lsp` v2, DAP Debugger & `vuro fmt/doc` (`LEAF_IDE_LSP2_Tooling`)

```yaml
blueprint_id: LEAF_IDE_LSP2_Tooling
role: leaf
same_name_gantt: docs/blueprints_v2/13_LEAF_IDE_LSP2_Tooling_Gantt.md
stable_id_pattern: "^V2-LSP-[0-9]{2}$"
revision: b3ehive-v3.3-v2_0
budget_enforcement: empirical
```

## Purpose

Upgrades `platform/lsp_lite` into a complete, sub-25 ms cross-file semantic IDE language server (`vuro-lsp` v2), Debug Adapter Protocol (`vuro-dap`) debugger, canonical formatter (`vuro fmt`), doc generator (`vuro doc`), and official editor integrations (VS Code, Zed, Neovim).

## Checklist

### L3 — Cross-File Semantic `vuro-lsp` v2 Engine

- [x] [V2-LSP-01] Full Cross-File Semantic `vuro-lsp` v2 Server: integrates directly with `V2-PLT-04`'s incremental multi-file HIR & monomorphizer to serve real-time diagnostics (generics/trait bounds, linear handle move/borrow spans, `async` cancellation hazards, `effect(...)` mismatches), cross-module go-to-definition, find-all-references, workspace-wide symbol rename, hover with inferred types/effects, completion, inlay hints, semantic tokens, and quick-fix code actions in `< 25 ms` P99 over a 50-module project. Gate PASS drives live JSON-RPC LSP stdio sessions asserting `< 25 ms` P99 diagnostics/completion, accurate cross-file rename across 15 files (`0` broken compiles), and `0` crashes across 1,000 fuzzed partial-edit keystrokes.
  - layer: L3
  - depends_on: [Vuro_V2_Master#V2-M-01, PLT_Vuro2_Core#V2-PLT-01, PLT_Vuro2_Core#V2-PLT-04]
  - owned_paths: targets/ide_lsp2/vuro_lsp_v2/, verify/gates/V2-LSP-01.sh
  - oracle: verify/gates/V2-LSP-01.sh
  - tier: T3
  - budget: loc<4800
  - est_loc: 4450
  - estimate_basis: 2,050 retained (lsp_lite JSON-RPC transport & TextMate grammar) + 2,400 new (incremental workspace semantic DB, cross-file goto-def/refs/rename/inlay/code-actions)
  - capability: vuro2_crossfile_semantic_lsp_v2
  - canon: [C-VURO-V16, C-OPEN-LICENSE]

### L4 — `vuro-dap` Debugger, `vuro fmt`, `vuro doc` & Editor Extensions

- [x] [V2-LSP-02] `vuro-dap` Source-Level Debugger, Canonical `vuro fmt`, `vuro doc` & VS Code / Zed / Neovim Packages: implements Debug Adapter Protocol (`vuro-dap`) consuming standard DWARF v5 / CodeView PDB binary debug info and Wasmtime debug hooks (breakpoints, step-in/over, SoA `Table<T>` variable inspection, zero cross-leaf coupling to `LEAF_Native_AOT_Backend`; cross-leaf `V2-AOT-02 + V2-LSP-02` E2E is certified in `V2-M-03`), idempotent AST formatter `vuro fmt --check`, static HTML/Markdown doc generator `vuro doc`, and packaged VS Code `.vsix`, Zed extension, and Neovim `nvim-lspconfig` manifests. Gate PASS verifies DAP breakpoint hit & variable inspection on a generic+async `.vuro` program, `vuro fmt` idempotency (`fmt(fmt(x)) == fmt(x)`) across 100% of repo `.vuro` files, and valid `.vsix` / Zed extension packaging.
  - layer: L4
  - depends_on: [V2-LSP-01]
  - owned_paths: targets/ide_lsp2/dap_fmt_doc_editors/, verify/gates/V2-LSP-02.sh
  - oracle: verify/gates/V2-LSP-02.sh
  - tier: T3
  - budget: loc<4600
  - est_loc: 3850
  - estimate_basis: 1,000 retained (dev_compat_pack formatter/CLI scaffolding) + 2,850 new (DAP server 1,450 + canonical fmt/doc 900 + VS Code/Zed/Neovim extension bundles 500)
  - capability: vuro2_dap_fmt_doc_editor_extensions
  - canon: [C-VURO-V16, C-OPEN-LICENSE]
