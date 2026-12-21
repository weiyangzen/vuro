// SPDX-License-Identifier: Apache-2.0
//! Zero-crate `.vpkg` package manifest parser and capability envelope verifier (`VUR-Z-002`).

use std::collections::BTreeMap;

use crate::diag::{Diagnostic, Span};
use crate::hir::HirModule;
use crate::mod_effect::effect_row::{parse_effect_row, ZCapRow};

/// Parsed `.vpkg` package manifest describing module root, dependencies, and 32-bit ZCap envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpkgManifest {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub allowed_caps: ZCapRow,
    pub modules: Vec<String>,
    pub deps: BTreeMap<String, String>,
}

impl VpkgManifest {
    /// Parse a `.vpkg` manifest text with zero external crates.
    /// Format:
    /// ```text
    /// # comment
    /// name = "sensor_kit"
    /// version = "1.0.0"
    /// entry = "sensor_kit::main"
    /// capabilities = ["io", "sensors", "ipc"]
    /// modules = ["sensor_kit::imu", "sensor_kit::main"]
    /// dep core_math = "../core_math"
    /// ```
    pub fn parse(src: &str) -> Result<Self, Vec<Diagnostic>> {
        let mut name: Option<String> = None;
        let mut version = String::from("0.1.0");
        let mut entry: Option<String> = None;
        let mut allowed_caps = ZCapRow::PURE;
        let mut modules = Vec::new();
        let mut deps = BTreeMap::new();
        let mut diags = Vec::new();

        for (idx, raw_line) in src.lines().enumerate() {
            let lineno = (idx + 1) as u32;
            let span = Span::new(0, raw_line.len(), lineno, 1);
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() || (line.starts_with('[') && line.ends_with(']')) {
                continue;
            }
            if let Some(rest) = line.strip_prefix("dep ") {
                if let Some((k, v)) = rest.split_once('=') {
                    let dep_name = k.trim().to_string();
                    let dep_path = parse_quoted(v.trim(), span, &mut diags).unwrap_or_default();
                    if !dep_name.is_empty() && !dep_path.is_empty() {
                        deps.insert(dep_name, dep_path);
                    }
                } else {
                    diags.push(Diagnostic::new(
                        "E_VPKG_SYNTAX",
                        format!("malformed `dep` directive at line {}", lineno),
                        span,
                        Some("Use `dep <pkg_name> = \"<relative_path>\"`.".into()),
                    ));
                }
                continue;
            }
            let Some((key_raw, val_raw)) = line.split_once('=') else {
                diags.push(Diagnostic::new(
                    "E_VPKG_SYNTAX",
                    format!("expected `key = value` in .vpkg manifest at line {}", lineno),
                    span,
                    Some("Use `name = \"...\"`, `entry = \"...\"`, `capabilities = [...]`.".into()),
                ));
                continue;
            };
            let key = key_raw.trim();
            let val = val_raw.trim();
            match key {
                "name" => name = parse_quoted(val, span, &mut diags),
                "version" => {
                    if let Some(v) = parse_quoted(val, span, &mut diags) {
                        version = v;
                    }
                }
                "entry" => entry = parse_quoted(val, span, &mut diags),
                "capabilities" => {
                    let list = parse_str_list(val, span, &mut diags);
                    if list.is_empty() {
                        allowed_caps = ZCapRow::PURE;
                    } else {
                        match parse_effect_row(&list, span) {
                            Ok(row) => allowed_caps = row,
                            Err(d) => diags.push(d),
                        }
                    }
                }
                "modules" => {
                    modules = parse_str_list(val, span, &mut diags);
                }
                other => {
                    diags.push(Diagnostic::new(
                        "E_VPKG_UNKNOWN_KEY",
                        format!("unknown `.vpkg` manifest key `{}`", other),
                        span,
                        Some("Supported keys: name, version, entry, capabilities, modules, dep.".into()),
                    ));
                }
            }
        }

        let pkg_name = match name {
            Some(n) if !n.is_empty() => n,
            _ => {
                diags.push(Diagnostic::new(
                    "E_VPKG_MISSING_FIELD",
                    "`.vpkg` manifest missing required `name = \"...\"` field",
                    Span::new(0, 0, 1, 1),
                    Some("Add `name = \"my_pkg\"` to the `.vpkg` manifest.".into()),
                ));
                String::new()
            }
        };
        let pkg_entry = entry.unwrap_or_else(|| format!("{}::main", pkg_name));

        if diags.is_empty() {
            Ok(Self {
                name: pkg_name,
                version,
                entry: pkg_entry,
                allowed_caps,
                modules,
                deps,
            })
        } else {
            Err(diags)
        }
    }
}

fn parse_quoted(val: &str, span: Span, diags: &mut Vec<Diagnostic>) -> Option<String> {
    if val.len() >= 2 && val.starts_with('"') && val.ends_with('"') {
        Some(val[1..val.len() - 1].to_string())
    } else {
        diags.push(Diagnostic::new(
            "E_VPKG_SYNTAX",
            format!("expected quoted string, found `{}`", val),
            span,
            Some("Wrap string values in double quotes `\"...\"`.".into()),
        ));
        None
    }
}

fn parse_str_list(val: &str, span: Span, diags: &mut Vec<Diagnostic>) -> Vec<String> {
    if !(val.starts_with('[') && val.ends_with(']')) {
        diags.push(Diagnostic::new(
            "E_VPKG_SYNTAX",
            format!("expected `[...]` array in `.vpkg`, found `{}`", val),
            span,
            Some("Format arrays as `[\"io\", \"net\"]`.".into()),
        ));
        return Vec::new();
    }
    let inner = val[1..val.len() - 1].trim();
    if inner.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for part in inner.split(',') {
        let t = part.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(s) = parse_quoted(t, span, diags) {
            out.push(s);
        }
    }
    out
}

/// Verify that all functions & externs in `hir` respect the `.vpkg` manifest capability ceiling.
pub fn verify_vpkg_capabilities(manifest: &VpkgManifest, hir: &HirModule) -> Result<(), Vec<Diagnostic>> {
    let mut diags = Vec::new();
    for f in &hir.functions {
        let row = ZCapRow(
            hir.fn_effect_masks
                .get(&f.name)
                .copied()
                .unwrap_or_else(|| ZCapRow::from_effect_kind(f.effect).bits()),
        );
        let missing = row.missing_from(manifest.allowed_caps);
        if !missing.is_pure() {
            let expanded = manifest.allowed_caps.union(row);
            diags.push(Diagnostic::new(
                "E_VPKG_CAP_EXCEEDED",
                format!(
                    "function `{}` in package `{}` requests capabilities [{}] outside `.vpkg` envelope [{}]",
                    f.name,
                    manifest.name,
                    row.format_clause(),
                    manifest.allowed_caps.format_clause()
                ),
                f.span,
                Some(format!(
                    "Declare capabilities [{}] in `{}.vpkg` (or remove the capability from `{}`).",
                    expanded.format_clause(),
                    manifest.name,
                    f.name
                )),
            ));
        }
    }
    for ex in &hir.externs {
        let row = ZCapRow(
            hir.extern_effect_masks
                .get(&ex.name)
                .copied()
                .unwrap_or_else(|| ZCapRow::from_effect_kind(ex.effect).bits()),
        );
        let missing = row.missing_from(manifest.allowed_caps);
        if !missing.is_pure() {
            diags.push(Diagnostic::new(
                "E_VPKG_CAP_EXCEEDED",
                format!(
                    "extern `{}` in package `{}` exceeds `.vpkg` capability ceiling (missing [{}])",
                    ex.name,
                    manifest.name,
                    missing.format_clause()
                ),
                ex.span,
                Some(format!(
                    "Add [{}] to `{}.vpkg` `capabilities = [...]`.",
                    missing.format_clause(),
                    manifest.name
                )),
            ));
        }
    }
    if diags.is_empty() {
        Ok(())
    } else {
        Err(diags)
    }
}
