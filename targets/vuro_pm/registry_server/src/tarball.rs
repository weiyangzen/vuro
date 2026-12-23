// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic `.vpkg` (`.tar.gz`) packaging, manifest validation, BLAKE3/SHA-256 content
//! addressing, and architectural prohibition of `postinstall` / install-time scripts.

use crate::crypto::{blake3_hex, sha256_hex};
use crate::typosquat::validate_package_name;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

const ALLOWED_EFFECTS: &[&str] = &[
    "pure", "alloc", "io", "net", "fs", "fs_read", "fs_write", "async_io", "clock", "env", "ffi",
];

const FORBIDDEN_MANIFEST_SECTIONS: &[&str] = &["scripts", "hooks", "postinstall", "preinstall", "install"];
const FORBIDDEN_MANIFEST_KEYS: &[&str] = &[
    "postinstall",
    "preinstall",
    "install",
    "install_script",
    "post_install",
    "pre_install",
    "build_script",
    "build",
    "hooks",
];
const FORBIDDEN_FILENAMES: &[&str] = &[
    "package.json",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "postinstall.sh",
    "preinstall.sh",
    "install.sh",
    "postinstall.js",
    "postinstall.py",
    "build.rs",
];
const FORBIDDEN_EXTS: &[&str] = &["js", "mjs", "cjs", "jsx", "node", "exe", "dll", "dylib", "so"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestDep {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_effects: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VpkgManifest {
    pub name: String,
    pub version: String,
    pub edition: String,
    pub license: String,
    pub entry: String,
    pub effects: Vec<String>,
    pub dependencies: BTreeMap<String, ManifestDep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedVpkg {
    pub blake3: String,
    pub sha256: String,
    pub byte_len: usize,
    pub manifest: VpkgManifest,
    pub file_list: Vec<String>,
    pub vuro_source_count: usize,
}

/// Validates a SemVer string `MAJOR.MINOR.PATCH[-PRERELEASE]`.
pub fn is_valid_semver(s: &str) -> bool {
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    for p in parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if p.len() > 1 && p.starts_with('0') {
            return false;
        }
    }
    if let Some(pr) = pre {
        if pr.is_empty()
            || !pr
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return false;
        }
    }
    true
}

/// Validates SPDX license string against open-source permissive policy (0 GPL/AGPL/LGPL).
pub fn validate_permissive_license(license: &str) -> Result<(), String> {
    let up = license.trim().to_ascii_uppercase();
    if up.is_empty() {
        return Err("missing required `[package].license`".into());
    }
    if up.contains("GPL") || up.contains("AGPL") || up.contains("LGPL") || up.contains("PROPRIETARY") {
        return Err(format!(
            "license `{license}` rejected: vuro.pm enforces permissive Apache-2.0/MIT/BSD policy (0 GPL/AGPL)"
        ));
    }
    Ok(())
}

/// Normalizes and validates declared `effect(...)` capabilities.
pub fn normalize_effects(raw: &[String]) -> Result<Vec<String>, String> {
    if raw.is_empty() {
        return Ok(vec!["pure".to_string()]);
    }
    let mut set = BTreeSet::new();
    let mut has_pure = false;
    for item in raw {
        let norm = item.trim().to_ascii_lowercase();
        if !ALLOWED_EFFECTS.contains(&norm.as_str()) {
            return Err(format!("unknown capability effect `{item}`"));
        }
        if norm == "pure" {
            has_pure = true;
        } else if norm == "fs" {
            set.insert("fs_read".to_string());
            set.insert("fs_write".to_string());
        } else {
            set.insert(norm);
        }
    }
    if has_pure && !set.is_empty() {
        return Err("`pure` cannot be combined with impure capability effects".into());
    }
    if set.is_empty() {
        Ok(vec!["pure".to_string()])
    } else {
        Ok(set.into_iter().collect())
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_str {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_str = !in_str;
        } else if ch == '#' && !in_str {
            return &line[..idx];
        }
    }
    line
}

fn unquote_str(s: &str) -> Result<String, String> {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        Ok(t[1..t.len() - 1].to_string())
    } else {
        Err(format!("expected quoted string, found `{t}`"))
    }
}

fn parse_str_array(s: &str) -> Result<Vec<String>, String> {
    let t = s.trim();
    if !(t.starts_with('[') && t.ends_with(']')) {
        return Err(format!("expected string array `[...]`, found `{t}`"));
    }
    let inner = t[1..t.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for item in inner.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        out.push(unquote_str(item)?);
    }
    Ok(out)
}

fn split_inline_table_pairs(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut start = 0usize;
    for (i, ch) in inner.char_indices() {
        match ch {
            '"' => in_str = !in_str,
            '[' | '{' if !in_str => depth += 1,
            ']' | '}' if !in_str => depth = depth.saturating_sub(1),
            ',' if !in_str && depth == 0 => {
                parts.push(inner[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

/// Parses `vuro.toml` while enforcing zero `postinstall`/lifecycle scripts, valid SemVer, and valid effects.
pub fn parse_vpkg_manifest(src: &str) -> Result<VpkgManifest, String> {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut edition = "2026".to_string();
    let mut license = "Apache-2.0".to_string();
    let mut entry = "src/lib.vuro".to_string();
    let mut effects_raw: Vec<String> = Vec::new();
    let mut dependencies: BTreeMap<String, ManifestDep> = BTreeMap::new();

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            if FORBIDDEN_MANIFEST_SECTIONS.contains(&section.as_str())
                || section.contains("postinstall")
                || section.contains("preinstall")
                || section.contains("script")
                || section.contains("hook")
            {
                return Err(format!(
                    "POSTINSTALL_FORBIDDEN: section `[{section}]` at line {line_no} is architecturally prohibited"
                ));
            }
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            return Err(format!("invalid vuro.toml syntax at line {line_no}: `{line}`"));
        };
        let key = k_raw.trim();
        let key_lower = key.to_ascii_lowercase();
        let val = v_raw.trim();

        if section != "dependencies"
            && (FORBIDDEN_MANIFEST_KEYS.contains(&key_lower.as_str())
                || key_lower.contains("postinstall")
                || key_lower.contains("preinstall"))
        {
            return Err(format!(
                "POSTINSTALL_FORBIDDEN: lifecycle script key `{key}` at line {line_no} is architecturally prohibited"
            ));
        }

        match section.as_str() {
            "package" => match key {
                "name" => name = Some(unquote_str(val)?),
                "version" => version = Some(unquote_str(val)?),
                "edition" => edition = unquote_str(val)?,
                "license" => license = unquote_str(val)?,
                "entry" => entry = unquote_str(val)?,
                "effects" => effects_raw = parse_str_array(val)?,
                "description" | "repository" | "authors" | "keywords" => {}
                other => {
                    if other.to_ascii_lowercase().contains("script")
                        || other.to_ascii_lowercase().contains("install")
                    {
                        return Err(format!("POSTINSTALL_FORBIDDEN: forbidden key `{other}`"));
                    }
                }
            },
            "dependencies" => {
                if val.starts_with('"') {
                    let req = unquote_str(val)?;
                    dependencies.insert(
                        key.to_string(),
                        ManifestDep {
                            version: req,
                            allowed_effects: None,
                        },
                    );
                } else if val.starts_with('{') && val.ends_with('}') {
                    let inner = &val[1..val.len() - 1];
                    let mut req = None;
                    let mut allowed = None;
                    for pair in split_inline_table_pairs(inner) {
                        let Some((dk, dv)) = pair.split_once('=') else {
                            return Err(format!("malformed dep spec for `{key}` at line {line_no}"));
                        };
                        match dk.trim() {
                            "version" => req = Some(unquote_str(dv.trim())?),
                            "allowed_effects" => {
                                let arr = parse_str_array(dv.trim())?;
                                allowed = Some(normalize_effects(&arr)?);
                            }
                            "postinstall" | "preinstall" | "script" => {
                                return Err(format!(
                                    "POSTINSTALL_FORBIDDEN: forbidden dep attribute `{}` on `{key}`",
                                    dk.trim()
                                ));
                            }
                            _ => {}
                        }
                    }
                    let version_req = req.unwrap_or_else(|| "*".to_string());
                    dependencies.insert(
                        key.to_string(),
                        ManifestDep {
                            version: version_req,
                            allowed_effects: allowed,
                        },
                    );
                } else {
                    return Err(format!("invalid dependency value for `{key}` at line {line_no}"));
                }
            }
            "build" | "metadata" | "package.metadata" => {}
            other => {
                return Err(format!("unsupported section `[{other}]` at line {line_no}"));
            }
        }
    }

    let pkg_name = name.ok_or_else(|| "missing `[package].name` in vuro.toml".to_string())?;
    validate_package_name(&pkg_name)?;
    let pkg_ver = version.ok_or_else(|| "missing `[package].version` in vuro.toml".to_string())?;
    if !is_valid_semver(&pkg_ver) {
        return Err(format!("invalid SemVer version `{pkg_ver}`"));
    }
    validate_permissive_license(&license)?;
    let effects = normalize_effects(&effects_raw)?;

    Ok(VpkgManifest {
        name: pkg_name,
        version: pkg_ver,
        edition,
        license,
        entry,
        effects,
        dependencies,
    })
}

fn check_rel_path_safe(rel: &str) -> Result<(), String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') {
        return Err(format!("unsafe archive path `{rel}`"));
    }
    let p = Path::new(rel);
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy().to_ascii_lowercase();
                if s == "node_modules" || s == ".git" {
                    return Err(format!("forbidden directory `{s}` in .vpkg archive"));
                }
            }
            _ => return Err(format!("path traversal component in `{rel}`")),
        }
    }
    if let Some(fname) = p.file_name().and_then(|s| s.to_str()) {
        let fl = fname.to_ascii_lowercase();
        if FORBIDDEN_FILENAMES.contains(&fl.as_str())
            || fl.contains("postinstall")
            || fl.contains("preinstall")
        {
            return Err(format!(
                "POSTINSTALL_FORBIDDEN: prohibited file `{rel}` inside .vpkg archive"
            ));
        }
    }
    if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
        let el = ext.to_ascii_lowercase();
        if FORBIDDEN_EXTS.contains(&el.as_str()) {
            return Err(format!("forbidden executable/JS file extension `.{el}` in `{rel}`"));
        }
    }
    Ok(())
}

/// Packs an in-memory map of `(relative_path -> bytes)` into a deterministic gzip `.vpkg` tarball.
pub fn pack_vpkg_map(files: &BTreeMap<String, Vec<u8>>) -> Result<(Vec<u8>, VpkgManifest), String> {
    let manifest_bytes = files
        .get("vuro.toml")
        .ok_or_else(|| "package missing required `vuro.toml`".to_string())?;
    let manifest_str =
        std::str::from_utf8(manifest_bytes).map_err(|_| "vuro.toml must be valid UTF-8".to_string())?;
    let manifest = parse_vpkg_manifest(manifest_str)?;

    for rel in files.keys() {
        check_rel_path_safe(rel)?;
    }

    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut builder = tar::Builder::new(&mut gz);
        for (rel, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_cksum();
            builder
                .append_data(&mut header, rel, Cursor::new(data))
                .map_err(|e| format!("tar append `{rel}` failed: {e}"))?;
        }
        builder.finish().map_err(|e| format!("tar finish failed: {e}"))?;
    }
    let vpkg_bytes = gz.finish().map_err(|e| format!("gzip finish failed: {e}"))?;
    Ok((vpkg_bytes, manifest))
}

fn walk_pkg_dir(root: &Path, cur: &Path, out: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(cur)
        .map_err(|e| format!("read_dir `{}`: {e}", cur.display()))?
        .map(|r| r.map(|e| e.path()).map_err(|e| format!("dir entry: {e}")))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        let md = fs::symlink_metadata(&path).map_err(|e| format!("stat `{}`: {e}", path.display()))?;
        if md.file_type().is_symlink() {
            return Err(format!("symlinks are forbidden in .vpkg packages: `{}`", path.display()));
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|e| format!("strip_prefix: {e}"))?
            .to_string_lossy()
            .replace('\\', "/");
        if md.is_dir() {
            let dir_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if matches!(dir_name, "target" | ".vuro" | ".vuro_cache") {
                continue;
            }
            if dir_name.eq_ignore_ascii_case("node_modules") {
                return Err("forbidden `node_modules` directory inside package".into());
            }
            walk_pkg_dir(root, &path, out)?;
        } else if md.is_file() {
            if rel == "vuro.lock" {
                continue;
            }
            check_rel_path_safe(&rel)?;
            let data = fs::read(&path).map_err(|e| format!("read `{rel}`: {e}"))?;
            out.insert(rel, data);
        }
    }
    Ok(())
}

/// Packs a package directory on disk into a deterministic `.vpkg` tarball and returns its manifest.
pub fn pack_vpkg_dir(pkg_dir: &Path) -> Result<(Vec<u8>, VpkgManifest), String> {
    let mut files = BTreeMap::new();
    walk_pkg_dir(pkg_dir, pkg_dir, &mut files)?;
    pack_vpkg_map(&files)
}

/// Validates a `.vpkg` tarball byte-for-byte without touching disk (rejects postinstall, traversal, symlinks).
pub fn inspect_and_verify_vpkg(vpkg_bytes: &[u8]) -> Result<InspectedVpkg, String> {
    if vpkg_bytes.is_empty() {
        return Err("empty .vpkg tarball".into());
    }
    let blake3 = blake3_hex(vpkg_bytes);
    let sha256 = sha256_hex(vpkg_bytes);
    let gz = GzDecoder::new(Cursor::new(vpkg_bytes));
    let mut archive = tar::Archive::new(gz);
    let mut manifest_raw: Option<String> = None;
    let mut file_list = Vec::new();
    let mut vuro_source_count = 0usize;

    let entries = archive
        .entries()
        .map_err(|e| format!("corrupt .vpkg gzip/tar stream: {e}"))?;
    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("corrupt tar entry: {e}"))?;
        let etype = entry.header().entry_type();
        if etype.is_symlink() || etype.is_hard_link() {
            return Err("symlinks/hardlinks are forbidden in .vpkg tarballs".into());
        }
        let path_cow = entry.path().map_err(|e| format!("invalid tar path: {e}"))?;
        let rel = path_cow.to_string_lossy().replace('\\', "/");
        if etype.is_dir() {
            continue;
        }
        if !etype.is_file() {
            return Err(format!("non-regular tar entry forbidden: `{rel}`"));
        }
        check_rel_path_safe(&rel)?;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| format!("failed reading `{rel}` from .vpkg: {e}"))?;
        if rel == "vuro.toml" {
            manifest_raw = Some(
                String::from_utf8(bytes)
                    .map_err(|_| "vuro.toml inside .vpkg is not UTF-8".to_string())?,
            );
        } else if rel.ends_with(".vuro") {
            vuro_source_count += 1;
        }
        file_list.push(rel);
    }
    file_list.sort();
    let raw = manifest_raw.ok_or_else(|| "missing `vuro.toml` inside .vpkg tarball".to_string())?;
    let manifest = parse_vpkg_manifest(&raw)?;
    Ok(InspectedVpkg {
        blake3,
        sha256,
        byte_len: vpkg_bytes.len(),
        manifest,
        file_list,
        vuro_source_count,
    })
}

/// Safely unpacks a verified `.vpkg` tarball into `dest_dir` with zero script execution and zero symlinks.
pub fn extract_vpkg_safe(vpkg_bytes: &[u8], dest_dir: &Path) -> Result<InspectedVpkg, String> {
    let inspected = inspect_and_verify_vpkg(vpkg_bytes)?;
    fs::create_dir_all(dest_dir).map_err(|e| format!("mkdir `{}`: {e}", dest_dir.display()))?;
    let gz = GzDecoder::new(Cursor::new(vpkg_bytes));
    let mut archive = tar::Archive::new(gz);
    for entry_res in archive.entries().map_err(|e| format!("tar entries: {e}"))? {
        let mut entry = entry_res.map_err(|e| format!("tar entry: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let rel = entry
            .path()
            .map_err(|e| format!("tar path: {e}"))?
            .to_string_lossy()
            .replace('\\', "/");
        check_rel_path_safe(&rel)?;
        let out_path = dest_dir.join(&rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir parent: {e}"))?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| format!("read tar file: {e}"))?;
        fs::write(&out_path, bytes).map_err(|e| format!("write `{rel}`: {e}"))?;
    }
    Ok(inspected)
}
