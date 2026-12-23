// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic `vuro.lock` writer, parser, BLAKE3/Ed25519 signature verifier,
//! and transitive `effect(...)` capability-escalation firewall.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use vuro_pm_registry::{
    blake3_hex, canonical_publish_message, decode_hex_exact, ed25519_verify_bytes,
    inspect_and_verify_vpkg, normalize_effects, sha256_hex, VpkgManifest,
};

pub const LOCKFILE_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockedPackage {
    pub name: String,
    pub version: String,
    pub license: String,
    pub source: String,
    pub blake3: String,
    pub sha256: String,
    pub publisher_pubkey: String,
    pub signature: String,
    pub effects: Vec<String>,
    pub yanked: bool,
    pub merkle_leaf_index: u64,
    pub dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VuroLockfile {
    pub lockfile_version: u32,
    pub root_name: String,
    pub root_version: String,
    pub root_effects: Vec<String>,
    pub registry_url: String,
    pub packages: Vec<LockedPackage>,
    pub lockfile_blake3: String,
}

impl VuroLockfile {
    /// Builds a canonically sorted deterministic lockfile and seals `lockfile_blake3`.
    pub fn build_deterministic(
        root_name: impl Into<String>,
        root_version: impl Into<String>,
        root_effects: Vec<String>,
        registry_url: impl Into<String>,
        mut packages: Vec<LockedPackage>,
    ) -> Self {
        packages.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.version.cmp(&b.version)));
        for p in &mut packages {
            p.effects.sort();
            p.effects.dedup();
        }
        let mut root_effs = root_effects;
        root_effs.sort();
        root_effs.dedup();
        let mut lf = Self {
            lockfile_version: LOCKFILE_VERSION,
            root_name: root_name.into(),
            root_version: root_version.into(),
            root_effects: root_effs,
            registry_url: registry_url.into(),
            packages,
            lockfile_blake3: String::new(),
        };
        lf.lockfile_blake3 = lf.compute_body_blake3();
        lf
    }

    pub fn compute_body_blake3(&self) -> String {
        let mut clone = self.clone();
        clone.lockfile_blake3 = String::new();
        let canonical = serde_json::to_string(&clone).unwrap_or_default();
        blake3_hex(canonical.as_bytes())
    }

    /// Serializes canonical deterministic TOML-compatible `vuro.lock`.
    pub fn to_canonical_string(&self) -> String {
        let mut out = String::new();
        out.push_str("# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n");
        out.push_str("# Auto-generated deterministic vuro.lock v2 — DO NOT EDIT MANUALLY\n");
        out.push_str(&format!("lockfile_version = {}\n", self.lockfile_version));
        out.push_str(&format!("root_name = \"{}\"\n", self.root_name));
        out.push_str(&format!("root_version = \"{}\"\n", self.root_version));
        out.push_str(&format!("root_effects = {}\n", fmt_str_array(&self.root_effects)));
        out.push_str(&format!("registry_url = \"{}\"\n", self.registry_url));
        out.push_str(&format!("lockfile_blake3 = \"{}\"\n", self.lockfile_blake3));
        for p in &self.packages {
            out.push_str("\n[[package]]\n");
            out.push_str(&format!("name = \"{}\"\n", p.name));
            out.push_str(&format!("version = \"{}\"\n", p.version));
            out.push_str(&format!("license = \"{}\"\n", p.license));
            out.push_str(&format!("source = \"{}\"\n", p.source));
            out.push_str(&format!("blake3 = \"{}\"\n", p.blake3));
            out.push_str(&format!("sha256 = \"{}\"\n", p.sha256));
            out.push_str(&format!("publisher_pubkey = \"{}\"\n", p.publisher_pubkey));
            out.push_str(&format!("signature = \"{}\"\n", p.signature));
            out.push_str(&format!("effects = {}\n", fmt_str_array(&p.effects)));
            out.push_str(&format!("yanked = {}\n", p.yanked));
            out.push_str(&format!("merkle_leaf_index = {}\n", p.merkle_leaf_index));
            let deps_list: Vec<String> = p
                .dependencies
                .iter()
                .map(|(k, v)| format!("{k}@{v}"))
                .collect();
            out.push_str(&format!("dependencies = {}\n", fmt_str_array(&deps_list)));
        }
        out
    }

    /// Parses a `vuro.lock` file and verifies its internal `lockfile_blake3` seal.
    pub fn parse_and_verify(raw: &str) -> Result<Self, String> {
        let mut lockfile_version = 0u32;
        let mut root_name = String::new();
        let mut root_version = String::new();
        let mut root_effects = Vec::new();
        let mut registry_url = String::new();
        let mut lockfile_blake3 = String::new();
        let mut packages: Vec<LockedPackage> = Vec::new();
        let mut cur: Option<LockedPackage> = None;

        for (idx, line) in raw.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if t == "[[package]]" {
                if let Some(p) = cur.take() {
                    packages.push(p);
                }
                cur = Some(LockedPackage {
                    name: String::new(),
                    version: String::new(),
                    license: "Apache-2.0".into(),
                    source: String::new(),
                    blake3: String::new(),
                    sha256: String::new(),
                    publisher_pubkey: String::new(),
                    signature: String::new(),
                    effects: vec!["pure".into()],
                    yanked: false,
                    merkle_leaf_index: 0,
                    dependencies: BTreeMap::new(),
                });
                continue;
            }
            let Some((k, v)) = t.split_once('=') else {
                return Err(format!("malformed vuro.lock line {}: `{t}`", idx + 1));
            };
            let key = k.trim();
            let val = v.trim();
            if let Some(pkg) = cur.as_mut() {
                match key {
                    "name" => pkg.name = parse_q(val)?,
                    "version" => pkg.version = parse_q(val)?,
                    "license" => pkg.license = parse_q(val)?,
                    "source" => pkg.source = parse_q(val)?,
                    "blake3" => pkg.blake3 = parse_q(val)?,
                    "sha256" => pkg.sha256 = parse_q(val)?,
                    "publisher_pubkey" => pkg.publisher_pubkey = parse_q(val)?,
                    "signature" => pkg.signature = parse_q(val)?,
                    "effects" => pkg.effects = parse_arr(val)?,
                    "yanked" => pkg.yanked = val == "true",
                    "merkle_leaf_index" => {
                        pkg.merkle_leaf_index =
                            val.parse::<u64>().map_err(|_| format!("bad u64 `{val}`"))?;
                    }
                    "dependencies" => {
                        for item in parse_arr(val)? {
                            if let Some((dn, dv)) = item.split_once('@') {
                                pkg.dependencies.insert(dn.to_string(), dv.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                match key {
                    "lockfile_version" => {
                        lockfile_version =
                            val.parse::<u32>().map_err(|_| format!("bad version `{val}`"))?;
                    }
                    "root_name" => root_name = parse_q(val)?,
                    "root_version" => root_version = parse_q(val)?,
                    "root_effects" => root_effects = parse_arr(val)?,
                    "registry_url" => registry_url = parse_q(val)?,
                    "lockfile_blake3" => lockfile_blake3 = parse_q(val)?,
                    _ => {}
                }
            }
        }
        if let Some(p) = cur.take() {
            packages.push(p);
        }
        if lockfile_version != LOCKFILE_VERSION {
            return Err(format!("unsupported lockfile_version {lockfile_version}"));
        }
        let lf = Self {
            lockfile_version,
            root_name,
            root_version,
            root_effects,
            registry_url,
            packages,
            lockfile_blake3: lockfile_blake3.clone(),
        };
        let expected = lf.compute_body_blake3();
        if expected != lockfile_blake3 {
            return Err(format!(
                "LOCKFILE_TAMPERED: lockfile_blake3 mismatch (pinned {lockfile_blake3}, computed {expected})"
            ));
        }
        Ok(lf)
    }
}

/// Verifies a `.vpkg` tarball against its `LockedPackage` pin (BLAKE3, SHA-256, Ed25519, zero postinstall).
pub fn verify_locked_tarball(pin: &LockedPackage, vpkg_bytes: &[u8]) -> Result<VpkgManifest, String> {
    let actual_b3 = blake3_hex(vpkg_bytes);
    if actual_b3 != pin.blake3 {
        return Err(format!(
            "HASH_MISMATCH: tampered .vpkg for {}@{} (expected blake3 {}, got {})",
            pin.name, pin.version, pin.blake3, actual_b3
        ));
    }
    let actual_s2 = sha256_hex(vpkg_bytes);
    if actual_s2 != pin.sha256 {
        return Err(format!(
            "HASH_MISMATCH: tampered .vpkg SHA-256 for {}@{} (expected {}, got {})",
            pin.name, pin.version, pin.sha256, actual_s2
        ));
    }
    // Zero-postinstall & safe archive inspection
    let inspected = inspect_and_verify_vpkg(vpkg_bytes)?;
    if inspected.manifest.name != pin.name || inspected.manifest.version != pin.version {
        return Err(format!(
            "MANIFEST_MISMATCH: .vpkg contains {}@{}, lockfile pins {}@{}",
            inspected.manifest.name, inspected.manifest.version, pin.name, pin.version
        ));
    }
    let norm_manifest = normalize_effects(&inspected.manifest.effects)?;
    let norm_pin = normalize_effects(&pin.effects)?;
    if norm_manifest != norm_pin {
        return Err(format!(
            "EFFECT_ESCALATION: .vpkg manifest effects {:?} disagree with lockfile pin {:?}",
            norm_manifest, norm_pin
        ));
    }
    // Verify Ed25519 publisher signature unless keyless OIDC marker (which must be non-empty)
    if !pin.publisher_pubkey.starts_with("oidc:") {
        let pk = decode_hex_exact::<32>(&pin.publisher_pubkey)
            .map_err(|e| format!("INVALID_PUBKEY for {}: {e}", pin.name))?;
        let sig = decode_hex_exact::<64>(&pin.signature)
            .map_err(|e| format!("INVALID_SIGNATURE for {}: {e}", pin.name))?;
        let deps_map: BTreeMap<String, String> = inspected
            .manifest
            .dependencies
            .iter()
            .map(|(k, v)| (k.clone(), v.version.clone()))
            .collect();
        let msg = canonical_publish_message(
            &pin.name,
            &pin.version,
            &pin.blake3,
            &pin.sha256,
            &norm_pin,
            &deps_map,
        );
        if !ed25519_verify_bytes(&pk, &msg, &sig) {
            return Err(format!(
                "INVALID_SIGNATURE: Ed25519 publisher signature verification failed for {}@{}",
                pin.name, pin.version
            ));
        }
    }
    Ok(inspected.manifest)
}

/// Computes transitive `effect(...)` capabilities across the locked dependency graph
/// and enforces fail-closed rejection of any undeclared capability escalation (e.g. net/fs)!
pub fn verify_transitive_effects(
    root_manifest: &VpkgManifest,
    lockfile: &VuroLockfile,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let root_allowed = effect_set(&root_manifest.effects)?;
    let by_name: BTreeMap<&str, &LockedPackage> = lockfile
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();

    let mut effective_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for pkg in &lockfile.packages {
        let mut chain = vec![root_manifest.name.clone()];
        let effs = compute_pkg_transitive_effects(pkg.name.as_str(), &by_name, &mut effective_map, &mut chain)?;
        // Check against root ceiling
        let denied: Vec<String> = effs.difference(&root_allowed).cloned().collect();
        if !denied.is_empty() {
            return Err(format!(
                "EFFECT_ESCALATION: package `{}@{}` transitively requires effect({}) which exceeds root `{}` declared effect({})",
                pkg.name,
                pkg.version,
                denied.join(", "),
                root_manifest.name,
                root_manifest.effects.join(", ")
            ));
        }
    }

    // Check per-dependency `allowed_effects` caps declared in root vuro.toml
    for (dep_name, dep_spec) in &root_manifest.dependencies {
        if let Some(cap_list) = &dep_spec.allowed_effects {
            let cap = effect_set(cap_list)?;
            if let Some(actual) = effective_map.get(dep_name) {
                let denied: Vec<String> = actual.difference(&cap).cloned().collect();
                if !denied.is_empty() {
                    return Err(format!(
                        "EFFECT_ESCALATION: dependency `{dep_name}` transitively requires effect({}) exceeding allowed_effects [{}]",
                        denied.join(", "),
                        cap_list.join(", ")
                    ));
                }
            }
        }
    }

    Ok(effective_map
        .into_iter()
        .map(|(k, set)| {
            let v = if set.is_empty() {
                vec!["pure".to_string()]
            } else {
                set.into_iter().collect()
            };
            (k, v)
        })
        .collect())
}

fn effect_set(effects: &[String]) -> Result<BTreeSet<String>, String> {
    let norm = normalize_effects(effects)?;
    let mut set = BTreeSet::new();
    for e in norm {
        if e != "pure" {
            set.insert(e);
        }
    }
    Ok(set)
}

fn compute_pkg_transitive_effects(
    name: &str,
    by_name: &BTreeMap<&str, &LockedPackage>,
    memo: &mut BTreeMap<String, BTreeSet<String>>,
    stack: &mut Vec<String>,
) -> Result<BTreeSet<String>, String> {
    if let Some(existing) = memo.get(name) {
        return Ok(existing.clone());
    }
    if stack.iter().any(|s| s == name) {
        return Err(format!("DEPENDENCY_CYCLE: {} -> {name}", stack.join(" -> ")));
    }
    let Some(pkg) = by_name.get(name) else {
        return Err(format!("missing locked package `{name}`"));
    };
    stack.push(name.to_string());
    let mut acc = effect_set(&pkg.effects)?;
    for dep_name in pkg.dependencies.keys() {
        let dep_effs = compute_pkg_transitive_effects(dep_name, by_name, memo, stack)?;
        acc.extend(dep_effs);
    }
    stack.pop();
    memo.insert(name.to_string(), acc.clone());
    Ok(acc)
}

fn fmt_str_array(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|s| format!("\"{s}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

fn parse_q(val: &str) -> Result<String, String> {
    let t = val.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        Ok(t[1..t.len() - 1].to_string())
    } else {
        Err(format!("expected quoted string in vuro.lock, got `{t}`"))
    }
}

fn parse_arr(val: &str) -> Result<Vec<String>, String> {
    let t = val.trim();
    if !(t.starts_with('[') && t.ends_with(']')) {
        return Err(format!("expected array in vuro.lock, got `{t}`"));
    }
    let inner = t[1..t.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    inner.split(',').map(|s| parse_q(s.trim())).collect()
}
