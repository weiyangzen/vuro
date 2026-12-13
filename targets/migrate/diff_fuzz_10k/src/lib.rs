// SPDX-License-Identifier: Apache-2.0
//! L1/L2 Un-Gameable Coverage Engine (`MIG-011`, Ring-0, `0` external crates.io deps):
//! - Structured seeded `Vuro v1.5` 4-family program generator (`gen`)
//! - Batched 4-way out-of-process cross-backend differential runner
//!   `RefEval == ISO C11 (cc) == Wasm32 (Node.js) == WGSL` + `VRB2` + `IR-TV` (`runner`)
//! - Automated Zeller `ddmin` delta shrinker & out-of-process self-test (`shrink`)
//! - `10,000,000+` (`10M`) multi-target structure-aware fuzzer (`fuzz_corpus`)

pub mod fuzz_corpus;
pub mod gen;
pub mod runner;
pub mod shrink;

pub use fuzz_corpus::{
    html_output_is_safe, run_fuzz_campaign, sanitize_html_bytes, scan_rfc5322_mime,
    FuzzCampaignReport, FuzzTargetStats, HtmlSanitizeStats, MimeScanResult,
};
pub use gen::{
    fnv1a_64, generate_program, generate_program_in_family, GeneratedProgram, ProgramFamily, Rng,
    ShaderCheckMode, ShaderEvalSpec,
};
pub use runner::{
    run_differential_suite, DiffRunConfig, DiffRunReport, FamilyCounts, MismatchRecord,
};
pub use shrink::{
    count_non_empty_lines, count_stmts, run_shrinker_self_test, shrink_program, ShrinkResult,
    ShrinkSelfTestReport,
};

use vuro_v15_unified::diag::json_escape;

/// Serialize combined `MIG-011` run receipt (differential 4-way + delta shrinker + 10M fuzzer)
/// as canonical machine-parseable JSON.
pub fn format_receipt_json(
    seed: u64,
    diff: &DiffRunReport,
    shrink: &ShrinkSelfTestReport,
    fuzz: &FuzzCampaignReport,
    total_wall_secs: f64,
) -> String {
    let mm_json: Vec<String> = diff
        .mismatches
        .iter()
        .take(20)
        .map(|m| {
            format!(
                "{{\"program_id\":{},\"family\":\"{}\",\"backend\":\"{}\",\"ref_val\":{},\"detail\":\"{}\",\"shrunk_path\":{}}}",
                m.program_id,
                m.family.label(),
                json_escape(&m.backend),
                m.ref_val,
                json_escape(&m.actual_detail),
                m.shrunk_path
                    .as_ref()
                    .map(|p| format!("\"{}\"", json_escape(p)))
                    .unwrap_or_else(|| "null".into()),
            )
        })
        .collect();

    let fmt_target = |t: &FuzzTargetStats| -> String {
        format!(
            "{{\"executions\":{},\"ok\":{},\"err\":{},\"panics\":{},\"unique_signatures\":{}}}",
            t.executions, t.ok_outcomes, t.err_outcomes, t.panics, t.unique_signatures
        )
    };

    let saved_json = shrink
        .saved_path
        .as_ref()
        .map(|p| format!("\"{}\"", json_escape(p)))
        .unwrap_or_else(|| "null".into());

    format!(
        concat!(
            "{{\n",
            "  \"schema\": \"vuro.mig011.diff_fuzz_10k.v1\",\n",
            "  \"seed\": \"0x{:016x}\",\n",
            "  \"programs_tested\": {},\n",
            "  \"unique_programs\": {},\n",
            "  \"mismatches\": {},\n",
            "  \"ref_eval_verified\": {},\n",
            "  \"ir_opt_verified\": {},\n",
            "  \"vrb2_verified\": {},\n",
            "  \"out_of_process_c11_verified\": {},\n",
            "  \"out_of_process_node_wasm_verified\": {},\n",
            "  \"wgsl_shaders_verified\": {},\n",
            "  \"c11_batches_compiled\": {},\n",
            "  \"node_workers_used\": {},\n",
            "  \"total_elided_bounds_checks\": {},\n",
            "  \"total_elided_div_checks\": {},\n",
            "  \"family_counts\": {{\"scalar_control\":{},\"soa_slice_buffer\":{},\"adt_generics_closure\":{},\"wgsl_shader\":{}}},\n",
            "  \"diff_wall_secs\": {:.3},\n",
            "  \"stage1_secs\": {:.3},\n",
            "  \"c11_secs\": {:.3},\n",
            "  \"node_wasm_secs\": {:.3},\n",
            "  \"delta_shrinker_self_test\": {},\n",
            "  \"delta_shrinker\": {{\"initial_stmts\":{},\"initial_lines\":{},\"shrunk_lines\":{},\"shrunk_stmts\":{},\"oracle_calls\":{},\"ref_val\":{},\"buggy_c11_val\":{},\"saved_path\":{},\"shrunk_source\":\"{}\"}},\n",
            "  \"fuzz_executions\": {},\n",
            "  \"fuzz_panics\": {},\n",
            "  \"fuzz_html_invariant_violations\": {},\n",
            "  \"fuzz_wall_secs\": {:.3},\n",
            "  \"fuzz_execs_per_sec\": {:.0},\n",
            "  \"fuzz_targets\": {{\"lexer\":{},\"parser\":{},\"vrb2\":{},\"mime\":{},\"html\":{}}},\n",
            "  \"mismatch_details\": [{}],\n",
            "  \"total_wall_secs\": {:.3}\n",
            "}}\n"
        ),
        seed,
        diff.programs_tested,
        diff.unique_programs,
        diff.mismatches.len(),
        diff.ref_eval_verified,
        diff.ir_opt_verified,
        diff.vrb2_verified,
        diff.out_of_process_c11_verified,
        diff.out_of_process_node_wasm_verified,
        diff.wgsl_shaders_verified,
        diff.c11_batches_compiled,
        diff.node_workers_used,
        diff.total_elided_bounds_checks,
        diff.total_elided_div_checks,
        diff.family_counts.scalar_control,
        diff.family_counts.soa_slice_buffer,
        diff.family_counts.adt_generics_closure,
        diff.family_counts.wgsl_shader,
        diff.total_secs,
        diff.stage1_secs,
        diff.c11_secs,
        diff.node_wasm_secs,
        shrink.passed,
        shrink.initial_stmts,
        shrink.initial_lines,
        shrink.shrunk_lines,
        shrink.shrunk_stmts,
        shrink.oracle_calls,
        shrink.ref_val,
        shrink.buggy_c11_val,
        saved_json,
        json_escape(&shrink.shrunk_source),
        fuzz.total_executions,
        fuzz.total_panics,
        fuzz.html_invariant_violations,
        fuzz.elapsed_secs,
        fuzz.execs_per_sec,
        fmt_target(&fuzz.lexer),
        fmt_target(&fuzz.parser),
        fmt_target(&fuzz.vrb2),
        fmt_target(&fuzz.mime),
        fmt_target(&fuzz.html),
        mm_json.join(","),
        total_wall_secs,
    )
}
