//! `vuro vibe init <dir>` 1-Command AI-Agent & Vibe-Coder Workspace Bootstrapper.
//!
//! Injects ready-to-use `SKILL.md`, `AGENTS.md`, `.cursorrules`, `.windsurfrules`, and `.mcp.json`
//! (plus an optional verified starter `.vuro` kernel) for Cursor, Codex, Antigravity, and Windsurf.

use std::fs;
use std::path::{Path, PathBuf};

use vuro_lsp_lite::json::JsonValue;
use vuro_v12::compile_source;

#[derive(Debug, Clone)]
pub struct VibeInitOptions {
    pub vuro_vibe_bin: String,
    pub with_starter: bool,
}

impl Default for VibeInitOptions {
    fn default() -> Self {
        let bin = std::env::current_exe()
            .ok()
            .and_then(|p| p.to_str().map(String::from))
            .unwrap_or_else(|| "vuro-vibe".into());
        Self { vuro_vibe_bin: bin, with_starter: false }
    }
}

#[derive(Debug, Clone)]
pub struct VibeInitReport {
    pub target_dir: PathBuf,
    pub written_files: Vec<PathBuf>,
}

pub const STARTER_VIBE_VX: &str = r#"module vibe::starter;

extern host fn vuro_print_f64(val: f64) -> void effect(io);

struct Sample {
    x: f64,
    weight: f64,
}

@export(napi)
fn weighted_step(x: f64, weight: f64) -> f64 effect(pure) {
    return x * weight + 0.5f64;
}

fn main() -> i32 effect(io) {
    let s: Sample = Sample { x: 8.0f64, weight: 2.5f64 };
    vuro_print_f64(weighted_step(s.x, s.weight));
    return 0i32;
}
"#;

pub fn init_vibe_workspace(dir: &Path, opts: &VibeInitOptions) -> Result<VibeInitReport, String> {
    fs::create_dir_all(dir).map_err(|e| format!("failed to create '{}': {e}", dir.display()))?;
    let mut written_files = Vec::new();

    let files: Vec<(&str, String)> = vec![
        ("SKILL.md", render_skill_md(&opts.vuro_vibe_bin)),
        ("AGENTS.md", render_agents_md(&opts.vuro_vibe_bin)),
        (".cursorrules", render_editor_rules("Cursor", &opts.vuro_vibe_bin)),
        (".windsurfrules", render_editor_rules("Windsurf", &opts.vuro_vibe_bin)),
        (".mcp.json", render_mcp_json(&opts.vuro_vibe_bin)),
    ];

    for (rel, content) in files {
        let p = dir.join(rel);
        fs::write(&p, content).map_err(|e| format!("failed to write '{}': {e}", p.display()))?;
        written_files.push(p);
    }

    if opts.with_starter {
        let out = compile_source("starter.vuro", STARTER_VIBE_VX);
        if !out.is_ok() {
            return Err(format!("internal starter.vuro failed validation: {}", out.diagnostics_json()));
        }
        let sp = dir.join("starter.vuro");
        fs::write(&sp, STARTER_VIBE_VX).map_err(|e| format!("failed to write '{}': {e}", sp.display()))?;
        written_files.push(sp);
    }

    Ok(VibeInitReport { target_dir: dir.to_path_buf(), written_files })
}

pub fn render_mcp_json(vuro_vibe_bin: &str) -> String {
    JsonValue::obj(vec![
        (
            "mcpServers",
            JsonValue::obj(vec![(
                "vuro-mcp",
                JsonValue::obj(vec![
                    ("command", JsonValue::Str(vuro_vibe_bin.into())),
                    ("args", JsonValue::Array(vec![JsonValue::Str("mcp".into())])),
                ]),
            )]),
        ),
        (
            "lspServers",
            JsonValue::obj(vec![(
                "vuro-lsp",
                JsonValue::obj(vec![
                    ("version", JsonValue::Str("1.3.0".into())),
                    ("command", JsonValue::Str(vuro_vibe_bin.into())),
                    ("args", JsonValue::Array(vec![JsonValue::Str("lsp".into())])),
                    ("fileExtensions", JsonValue::Array(vec![JsonValue::Str(".vuro".into())])),
                ]),
            )]),
        ),
    ])
    .to_json()
}

pub fn render_skill_md(vuro_vibe_bin: &str) -> String {
    format!(
        "---\n\
         name: vuro-vibe\n\
         description: Author, auto-heal, typecheck, and execute zero-GC VURO (.vuro) modules with >=98% 1-shot compile reliability via vuro-mcp and AST Repair Oracle.\n\
         ---\n\n\
         # VURO Vibe-Coder & AI-Agent Skill (Apache-2.0)\n\n\
         ## 1. Zero-Friction Verification Loop\n\
         - Always validate generated `.vuro` code via MCP tool `vuro_check_and_fix` or shell:\n\
           `{vuro_vibe_bin} check <file.vuro> --json-fix --apply-fixes --in-place`\n\
         - Execute via MCP tool `vuro_compile_and_run` or generate WIT / N-API v2 async bridges via `vuro_generate_wit_bindings` and `vuro_napi_v2_header`.\n\n\
         ## 2. Canonical VURO v1.2-v1.3 Language Rules\n\
         1. **Module Header**: Every file begins with `module namespace::name;`.\n\
         2. **Explicit Types & Literals**: Every `let` declares `: Type` (`let mut acc: f64 = 0.0f64;`, `let n: i64 = 0i64;`).\n\
         3. **Zero Implicit Scalar Coercion (`VURO3101`)**: Use explicit conversions across the 12 scalar types (`u8`, `i8`, `u16`, `i16`, `u32`, `i32`, `u64`, `i64`, `f16`, `f32`, `f64`, `u8_clamped`) via `to_i64(x)`, `to_f64(x)`, `to_u64(x)`, `to_u8_clamp(x)`.\n\
         4. **Mutable Value Semantics (`VURO4001`-`VURO4003`)**: Reassigned locals require `let mut`; mutable parameters require `inout` in both signature (`v: inout f64`) and call site (`step(inout v)`).\n\
         5. **Static Effect Lattice (`VURO5101`)**: Every `fn` declares `-> RetType effect(pure | io | async)`. `pure <= io <= async`; `@shader(workgroup = 64)` must be `effect(pure)`.\n\
         6. **Memory & Safety**: `SharedSlice<T>` uses `.atomic_load` / `.atomic_store` / `.cas` only (`VURO4101`); `lease(buf) |view| {{ ... }}` forbids `detach`/`resize`/`grow` until lease exit (`VURO4102`).\n"
    )
}

pub fn render_agents_md(vuro_vibe_bin: &str) -> String {
    format!(
        "# AGENTS.md — VURO Autonomous Coding Contract\n\n\
         - **AST Repair Oracle**: Run `{vuro_vibe_bin} check <file.vuro> --json-fix --apply-fixes --in-place` before finalizing any `.vuro` edit.\n\
         - **MCP Tools (`vuro-mcp`)**: Prefer `vuro_check_and_fix`, `vuro_compile_and_run`, `vuro_generate_wit_bindings`, and `vuro_napi_v2_header` configured in `.mcp.json`.\n\
         - **LSP v1.3 (`vuro-lsp`)**: Start `{vuro_vibe_bin} lsp` for `source.fixAll.vuro` code actions, Auto-SoA / Perceus `RC_STICKY` inlay hints, and completions.\n\
         - **N-API v2 Async Bridge**: Emit ISO C11 zero-copy `ExternalBufferLeaseV2` TypedArray async workers via `{vuro_vibe_bin} napi-header`.\n"
    )
}

pub fn render_editor_rules(editor_name: &str, vuro_vibe_bin: &str) -> String {
    format!(
        "# {editor_name} Rules for VURO (.vuro)\n\
         Always begin `.vuro` files with `module pkg::mod;`.\n\
         Always annotate `let` bindings (`let mut x: i64 = 0i64;`) and function effects (`fn f() -> void effect(pure)`).\n\
         Never rely on implicit numeric casts; use `to_i64(...)`, `to_f64(...)`, `to_u64(...)`, `to_u8_clamp(...)`.\n\
         Pass `inout` explicitly at call sites (`update(inout state)`) and heal drafts with `vuro_check_and_fix` (`{vuro_vibe_bin} check --json-fix --apply-fixes`).\n"
    )
}
