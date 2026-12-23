import B3ELean.Core
import B3ELean.Soundness

open B3ELean

def certIR : StackIR :=
{
  budgetCap := 5000,
  requireEmpiricalBudget := true,
  pathPolicy := .dagOrdered,
  nodes := [
    { id := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-01"⟩, role := .leaf, mark := .accepted, layerRank := 3, budgetLoc := 4800, estLoc := 4450, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "ide_lsp2", "vuro_lsp_v2"], ["verify", "gates", "V2-LSP-01.sh"]], capabilities := ["vuro2_crossfile_semantic_lsp_v2"] },
    { id := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-02"⟩, role := .leaf, mark := .accepted, layerRank := 4, budgetLoc := 4600, estLoc := 3850, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "ide_lsp2", "dap_fmt_doc_editors"], ["verify", "gates", "V2-LSP-02.sh"]], capabilities := ["vuro2_dap_fmt_doc_editor_extensions"] },
    { id := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-01"⟩, role := .leaf, mark := .accepted, layerRank := 3, budgetLoc := 4800, estLoc := 4350, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "native_aot", "cranelift_codegen"], ["verify", "gates", "V2-AOT-01.sh"]], capabilities := ["vuro2_cranelift_native_aot"] },
    { id := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-02"⟩, role := .leaf, mark := .accepted, layerRank := 3, budgetLoc := 4600, estLoc := 3850, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "native_aot", "simd_ffi_debuginfo"], ["verify", "gates", "V2-AOT-02.sh"]], capabilities := ["vuro2_native_simd_ffi_debuginfo"] },
    { id := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-03"⟩, role := .leaf, mark := .accepted, layerRank := 4, budgetLoc := 4000, estLoc := 3150, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "native_aot", "diff_fuzz_conformance"], ["verify", "gates", "V2-AOT-03.sh"]], capabilities := ["vuro2_native_aot_10k_diff_conformance"] },
    { id := ⟨"LEAF_VuroPM_Registry", "V2-PM-01"⟩, role := .leaf, mark := .accepted, layerRank := 3, budgetLoc := 4600, estLoc := 3950, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "vuro_pm", "registry_server"], ["verify", "gates", "V2-PM-01.sh"]], capabilities := ["vuropm_live_content_addressed_registry"] },
    { id := ⟨"LEAF_VuroPM_Registry", "V2-PM-02"⟩, role := .leaf, mark := .accepted, layerRank := 3, budgetLoc := 4500, estLoc := 3650, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "vuro_pm", "cli_resolver_lockfile"], ["verify", "gates", "V2-PM-02.sh"]], capabilities := ["vuropm_pubgrub_cli_zero_postinstall"] },
    { id := ⟨"LEAF_VuroPM_Registry", "V2-PM-03"⟩, role := .leaf, mark := .accepted, layerRank := 4, budgetLoc := 4600, estLoc := 3850, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["targets", "vuro_pm", "audit_sbom_seeds"], ["verify", "gates", "V2-PM-03.sh"]], capabilities := ["vuropm_supply_chain_audit_and_seeds"] },
    { id := ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩, role := .platform, mark := .accepted, layerRank := 1, budgetLoc := 3800, estLoc := 2850, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["formal", "V20Specs", "Vuro2SoundSpec.lean"], ["formal", "Proofs", "Vuro2Sound.lean"], ["verify", "gates", "V2-PLT-01.sh"]], capabilities := ["vuro2_lean4_generics_async_formal_soundness"] },
    { id := ⟨"PLT_Vuro2_Core", "V2-PLT-02"⟩, role := .platform, mark := .accepted, layerRank := 1, budgetLoc := 4800, estLoc := 4250, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["platform", "vuro_v20_generics"], ["verify", "gates", "V2-PLT-02.sh"]], capabilities := ["vuro2_generics_traits_monomorphization_hir"] },
    { id := ⟨"PLT_Vuro2_Core", "V2-PLT-03"⟩, role := .platform, mark := .accepted, layerRank := 2, budgetLoc := 4800, estLoc := 4350, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["platform", "vuro_v20_async"], ["verify", "gates", "V2-PLT-03.sh"]], capabilities := ["vuro2_structured_async_await_statemachine"] },
    { id := ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, role := .platform, mark := .accepted, layerRank := 2, budgetLoc := 4600, estLoc := 3850, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["platform", "vuro_v20_modules_incr"], ["verify", "gates", "V2-PLT-04.sh"]], capabilities := ["vuro2_multifile_incremental_package_compiler"] },
    { id := ⟨"Vuro_V2_Master", "V2-M-01"⟩, role := .master, mark := .accepted, layerRank := 0, budgetLoc := 2800, estLoc := 2150, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["docs", "v2_language_spec.md"], ["docs", "v2_abi_compat_matrix.json"], ["verify", "gates", "V2-M-01.sh"]], capabilities := [] },
    { id := ⟨"Vuro_V2_Master", "V2-M-02"⟩, role := .master, mark := .accepted, layerRank := 3, budgetLoc := 2600, estLoc := 1950, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["verify", "waves_v2", "wave1_core_receipt.json"], ["verify", "gates", "V2-M-02.sh"]], capabilities := [] },
    { id := ⟨"Vuro_V2_Master", "V2-M-03"⟩, role := .master, mark := .accepted, layerRank := 4, budgetLoc := 2600, estLoc := 2050, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["verify", "waves_v2", "wave2_ecosystem_receipt.json"], ["verify", "gates", "V2-M-03.sh"]], capabilities := [] },
    { id := ⟨"Vuro_V2_Master", "V2-M-04"⟩, role := .master, mark := .accepted, layerRank := 5, budgetLoc := 2400, estLoc := 1850, hasEstimateBasis := true, hasOracle := true, isHarvest := false, ownedPaths := [["formal", "V20StackCert.lean"], ["verify", "waves_v2", "v2_final_ga_receipt.json"], ["verify", "gates", "V2-M-04.sh"]], capabilities := [] }
  ],
  edges := [
    { src := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-01"⟩, dst := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-02"⟩, kind := .local_ },
    { src := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-02"⟩, dst := ⟨"Vuro_V2_Master", "V2-M-03"⟩, kind := .cross },
    { src := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-01"⟩, dst := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-02"⟩, kind := .local_ },
    { src := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-02"⟩, dst := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-03"⟩, kind := .local_ },
    { src := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-03"⟩, dst := ⟨"Vuro_V2_Master", "V2-M-03"⟩, kind := .cross },
    { src := ⟨"LEAF_VuroPM_Registry", "V2-PM-01"⟩, dst := ⟨"LEAF_VuroPM_Registry", "V2-PM-02"⟩, kind := .local_ },
    { src := ⟨"LEAF_VuroPM_Registry", "V2-PM-02"⟩, dst := ⟨"LEAF_VuroPM_Registry", "V2-PM-03"⟩, kind := .local_ },
    { src := ⟨"LEAF_VuroPM_Registry", "V2-PM-03"⟩, dst := ⟨"Vuro_V2_Master", "V2-M-03"⟩, kind := .cross },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩, dst := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-01"⟩, kind := .cross },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩, dst := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-01"⟩, kind := .cross },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩, dst := ⟨"LEAF_VuroPM_Registry", "V2-PM-01"⟩, kind := .cross },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩, dst := ⟨"PLT_Vuro2_Core", "V2-PLT-02"⟩, kind := .local_ },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-02"⟩, dst := ⟨"PLT_Vuro2_Core", "V2-PLT-03"⟩, kind := .local_ },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-02"⟩, dst := ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, kind := .local_ },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-03"⟩, dst := ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, kind := .local_ },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, dst := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-01"⟩, kind := .cross },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, dst := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-01"⟩, kind := .cross },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, dst := ⟨"LEAF_VuroPM_Registry", "V2-PM-01"⟩, kind := .cross },
    { src := ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, dst := ⟨"Vuro_V2_Master", "V2-M-02"⟩, kind := .cross },
    { src := ⟨"Vuro_V2_Master", "V2-M-01"⟩, dst := ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-01"⟩, kind := .cross },
    { src := ⟨"Vuro_V2_Master", "V2-M-01"⟩, dst := ⟨"LEAF_Native_AOT_Backend", "V2-AOT-01"⟩, kind := .cross },
    { src := ⟨"Vuro_V2_Master", "V2-M-01"⟩, dst := ⟨"LEAF_VuroPM_Registry", "V2-PM-01"⟩, kind := .cross },
    { src := ⟨"Vuro_V2_Master", "V2-M-01"⟩, dst := ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩, kind := .cross },
    { src := ⟨"Vuro_V2_Master", "V2-M-01"⟩, dst := ⟨"Vuro_V2_Master", "V2-M-02"⟩, kind := .local_ },
    { src := ⟨"Vuro_V2_Master", "V2-M-02"⟩, dst := ⟨"Vuro_V2_Master", "V2-M-03"⟩, kind := .local_ },
    { src := ⟨"Vuro_V2_Master", "V2-M-03"⟩, dst := ⟨"Vuro_V2_Master", "V2-M-04"⟩, kind := .local_ }
  ],
  topoWitness := [⟨"Vuro_V2_Master", "V2-M-01"⟩, ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩, ⟨"PLT_Vuro2_Core", "V2-PLT-02"⟩, ⟨"PLT_Vuro2_Core", "V2-PLT-03"⟩, ⟨"PLT_Vuro2_Core", "V2-PLT-04"⟩, ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-01"⟩, ⟨"LEAF_Native_AOT_Backend", "V2-AOT-01"⟩, ⟨"LEAF_VuroPM_Registry", "V2-PM-01"⟩, ⟨"Vuro_V2_Master", "V2-M-02"⟩, ⟨"LEAF_IDE_LSP2_Tooling", "V2-LSP-02"⟩, ⟨"LEAF_Native_AOT_Backend", "V2-AOT-02"⟩, ⟨"LEAF_VuroPM_Registry", "V2-PM-02"⟩, ⟨"LEAF_Native_AOT_Backend", "V2-AOT-03"⟩, ⟨"LEAF_VuroPM_Registry", "V2-PM-03"⟩, ⟨"Vuro_V2_Master", "V2-M-03"⟩, ⟨"Vuro_V2_Master", "V2-M-04"⟩],
  mandatoryDeps := [⟨"Vuro_V2_Master", "V2-M-01"⟩, ⟨"PLT_Vuro2_Core", "V2-PLT-01"⟩],
  promotedCaps := ["vuro2_generics_traits_monomorphization_hir", "vuro2_lean4_generics_async_formal_soundness", "vuro2_multifile_incremental_package_compiler", "vuro2_structured_async_await_statemachine"]
}

theorem cert_stack_certified : StackCertified certIR :=
  checkStack_sound certIR rfl

#print axioms cert_stack_certified
