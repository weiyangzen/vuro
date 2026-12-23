// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `vuro.toml` Package Manifest Parser & Policy Validator.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use vuro_v15_unified::{Diagnostic, Span};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepSpec {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VuroManifest {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub license: String,
    pub entry: String,
    pub target: String,
    pub cache_dir: Option<String>,
    pub dependencies: BTreeMap<String, DepSpec>,
}

pub fn parse_vuro_toml_file(path: &Path) -> Result<VuroManifest, Vec<Diagnostic>> {
    let text = fs::read_to_string(path).map_err(|e| {
        vec![Diagnostic::new(
            "E_MANIFEST_IO",
            format!("failed to read `{}`: {}", path.display(), e),
            Span { start: 0, end: 0, line: 1, col: 1 },
            None,
        )]
    })?;
    parse_vuro_toml(&text)
}

pub fn parse_vuro_toml(src: &str) -> Result<VuroManifest, Vec<Diagnostic>> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut edition = "2026".to_string();
    let mut license = "Apache-2.0".to_string();
    let mut entry = "src/main.vuro".to_string();
    let mut target = "wasm".to_string();
    let mut cache_dir: Option<String> = None;
    let mut dependencies = BTreeMap::new();
    let mut diags = Vec::new();

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let span = Span { start: 0, end: raw_line.len(), line: line_no, col: 1 };
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            diags.push(Diagnostic::new(
                "E_MANIFEST_PARSE",
                format!("expected `key = value` in vuro.toml line {}", line_no),
                span,
                None,
            ));
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match section.as_str() {
            "package" => match key {
                "name" => name = Some(unquote(val, span, &mut diags)),
                "version" => version = Some(unquote(val, span, &mut diags)),
                "edition" => edition = unquote(val, span, &mut diags),
                "license" => license = unquote(val, span, &mut diags),
                "entry" => entry = unquote(val, span, &mut diags),
                _ => {}
            },
            "build" => match key {
                "target" => target = unquote(val, span, &mut diags),
                "cache_dir" => cache_dir = Some(unquote(val, span, &mut diags)),
                _ => {}
            },
            "dependencies" => {
                if val.starts_with('"') {
                    let ver = unquote(val, span, &mut diags);
                    dependencies.insert(key.into(), DepSpec { name: key.into(), path: None, version: Some(ver) });
                } else if val.starts_with('{') && val.ends_with('}') {
                    let inner = &val[1..val.len() - 1];
                    let mut dep_path = None;
                    let mut dep_ver = None;
                    for pair in inner.split(',') {
                        let pair = pair.trim();
                        if pair.is_empty() { continue; }
                        if let Some((dk, dv)) = pair.split_once('=') {
                            match dk.trim() {
                                "path" => dep_path = Some(unquote(dv.trim(), span, &mut diags)),
                                "version" => dep_ver = Some(unquote(dv.trim(), span, &mut diags)),
                                "git" => diags.push(Diagnostic::new(
                                    "E_MANIFEST_POLICY",
                                    format!("unpinned git dependency `{}` is forbidden in vuro.toml", key),
                                    span,
                                    None,
                                )),
                                _ => {}
                            }
                        }
                    }
                    dependencies.insert(key.into(), DepSpec { name: key.into(), path: dep_path, version: dep_ver });
                } else {
                    diags.push(Diagnostic::new(
                        "E_MANIFEST_PARSE",
                        format!("invalid dependency value for `{}`", key),
                        span,
                        None,
                    ));
                }
            }
            _ => {}
        }
    }

    let zspan = Span { start: 0, end: 0, line: 1, col: 1 };
    let pkg_name = match name {
        Some(n) if !n.is_empty() => n,
        _ => {
            diags.push(Diagnostic::new("E_MANIFEST_MISSING", "missing required `[package].name` in vuro.toml", zspan, None));
            String::new()
        }
    };
    let pkg_ver = match version {
        Some(v) if is_valid_semver(&v) => v,
        Some(bad) => {
            diags.push(Diagnostic::new("E_MANIFEST_SEMVER", format!("invalid semver version `{}`", bad), zspan, None));
            bad
        }
        None => {
            diags.push(Diagnostic::new("E_MANIFEST_MISSING", "missing required `[package].version` in vuro.toml", zspan, None));
            String::new()
        }
    };
    let upper_lic = license.to_ascii_uppercase();
    if upper_lic.contains("GPL") || upper_lic.contains("AGPL") || upper_lic.contains("LGPL") {
        diags.push(Diagnostic::new(
            "E_LICENSE_FORBIDDEN",
            format!("copyleft license `{}` violates Vuro v2.0 SPDX policy", license),
            zspan,
            Some("Use Apache-2.0, Apache-2.0 WITH LLVM-exception, MIT, or BSD.".into()),
        ));
    }

    if diags.is_empty() {
        Ok(VuroManifest {
            name: pkg_name,
            version: pkg_ver,
            edition,
            license,
            entry,
            target,
            cache_dir,
            dependencies,
        })
    } else {
        Err(diags)
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    for (i, ch) in line.char_indices() {
        if ch == '"' { in_str = !in_str; }
        if ch == '#' && !in_str { return &line[..i]; }
    }
    line
}

fn unquote(val: &str, span: Span, diags: &mut Vec<Diagnostic>) -> String {
    if val.len() >= 2 && val.starts_with('"') && val.ends_with('"') {
        val[1..val.len() - 1].to_string()
    } else {
        diags.push(Diagnostic::new("E_MANIFEST_PARSE", format!("expected quoted string, found `{}`", val), span, None));
        val.to_string()
    }
}

fn is_valid_semver(s: &str) -> bool {
    let core = s.split('-').next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}
