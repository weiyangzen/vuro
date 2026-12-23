// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-`postinstall` package manager CLI engine (`publish`, `add`, `install --locked`, `vendor`, `bench-120`).
//! Architecturally executes zero child processes (`0` subprocess spawns).

use crate::http_client::RegistryHttpClient;
use crate::lockfile::{
    verify_locked_tarball, verify_transitive_effects, LockedPackage, VuroLockfile,
};
use crate::pubgrub::{resolve, DependencyProvider, InMemoryProvider};
use crate::semver::{SemVer, VersionSet};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Instant;
use vuro_pm_registry::{
    blake3_hex, canonical_publish_message, decode_hex_exact, ed25519_pubkey_from_seed,
    ed25519_sign_bytes, extract_vpkg_safe, normalize_effects, pack_vpkg_dir, parse_vpkg_manifest,
    sha256_hex, verify_checkpoint, verify_inclusion_proof, ManifestDep, PublishResponse,
    SparseIndexEntry, VpkgManifest,
};

/// Live sparse-index PubGrub `DependencyProvider` backed by `RegistryHttpClient`.
pub struct LiveRegistryProvider {
    client: RegistryHttpClient,
    root_name: String,
    root_ver: SemVer,
    root_deps: BTreeMap<String, VersionSet>,
    cache: RefCell<BTreeMap<String, Vec<SparseIndexEntry>>>,
}

impl LiveRegistryProvider {
    pub fn new(client: RegistryHttpClient, root: &VpkgManifest) -> Result<Self, String> {
        let root_ver = SemVer::parse(&root.version)?;
        let mut root_deps = BTreeMap::new();
        for (dep_name, spec) in &root.dependencies {
            root_deps.insert(dep_name.clone(), VersionSet::parse_req(&spec.version)?);
        }
        Ok(Self {
            client,
            root_name: root.name.clone(),
            root_ver,
            root_deps,
            cache: RefCell::new(BTreeMap::new()),
        })
    }

    fn fetch_cached(&self, pkg: &str) -> Result<Vec<SparseIndexEntry>, String> {
        if let Some(v) = self.cache.borrow().get(pkg) {
            return Ok(v.clone());
        }
        let entries = self.client.fetch_sparse_index(pkg)?;
        self.cache.borrow_mut().insert(pkg.to_string(), entries.clone());
        Ok(entries)
    }

    pub fn lookup_entry(&self, pkg: &str, ver: &SemVer) -> Option<SparseIndexEntry> {
        let ver_str = ver.to_string();
        self.cache
            .borrow()
            .get(pkg)?
            .iter()
            .find(|e| e.vers == ver_str)
            .cloned()
    }
}

impl DependencyProvider for LiveRegistryProvider {
    fn available_versions(&self, package: &str) -> Result<Vec<SemVer>, String> {
        if package == self.root_name {
            return Ok(vec![self.root_ver.clone()]);
        }
        let entries = self.fetch_cached(package)?;
        let mut vers: Vec<SemVer> = entries
            .into_iter()
            .filter(|e| !e.yanked)
            .filter_map(|e| SemVer::parse(&e.vers).ok())
            .collect();
        vers.sort();
        vers.dedup();
        Ok(vers)
    }

    fn dependencies(
        &self,
        package: &str,
        version: &SemVer,
    ) -> Result<BTreeMap<String, VersionSet>, String> {
        if package == self.root_name {
            return Ok(self.root_deps.clone());
        }
        let entries = self.fetch_cached(package)?;
        let target = version.to_string();
        let entry = entries
            .into_iter()
            .find(|e| e.vers == target)
            .ok_or_else(|| format!("missing index entry `{package}@{target}`"))?;
        let mut deps = BTreeMap::new();
        for (dn, req) in entry.deps {
            deps.insert(dn, VersionSet::parse_req(&req)?);
        }
        Ok(deps)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallReport {
    pub status: String,
    pub packages_installed: usize,
    pub subprocess_spawns: u64,
    pub merkle_proofs_verified: usize,
    pub lockfile_blake3: String,
    pub offline_vendor: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VendorReport {
    pub status: String,
    pub vendored_packages: usize,
    pub lockfile_blake3: String,
    pub vendor_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bench120Report {
    pub status: String,
    pub packages: usize,
    pub edges: usize,
    pub solve_ms: f64,
    pub deterministic: bool,
    pub all_constraints_satisfied: bool,
    pub conflict_explanation_verified: bool,
    pub conflict_steps: usize,
}

/// Packs, signs with Ed25519 (`ed25519-dalek`), and publishes a package directory to `registry_url`.
pub fn cmd_publish(
    pkg_dir: &Path,
    registry_url: &str,
    key_seed_hex: Option<&str>,
    oidc_token: Option<&str>,
) -> Result<PublishResponse, String> {
    let (vpkg_bytes, manifest) = pack_vpkg_dir(pkg_dir)?;
    let b3 = blake3_hex(&vpkg_bytes);
    let s2 = sha256_hex(&vpkg_bytes);
    let deps_map: BTreeMap<String, String> = manifest
        .dependencies
        .iter()
        .map(|(k, v)| (k.clone(), v.version.clone()))
        .collect();

    let (pubkey_hex, sig_hex) = if let Some(seed_hex) = key_seed_hex {
        let seed = decode_hex_exact::<32>(seed_hex)?;
        let pk = hex::encode(ed25519_pubkey_from_seed(&seed));
        let msg = canonical_publish_message(
            &manifest.name,
            &manifest.version,
            &b3,
            &s2,
            &manifest.effects,
            &deps_map,
        );
        let sig = hex::encode(ed25519_sign_bytes(&seed, &msg));
        (Some(pk), Some(sig))
    } else {
        (None, None)
    };

    let client = RegistryHttpClient::new(registry_url)?;
    client.publish_vpkg(
        &manifest.name,
        &manifest.version,
        &vpkg_bytes,
        pubkey_hex.as_deref(),
        sig_hex.as_deref(),
        &b3,
        &s2,
        oidc_token,
    )
}

/// Adds a dependency to `vuro.toml`, runs deterministic PubGrub resolution against `registry_url`,
/// enforces transitive effect policies, and writes deterministic `vuro.lock`.
pub fn cmd_add(
    project_dir: &Path,
    pkg_spec: &str,
    registry_url: &str,
    allowed_effects: Option<Vec<String>>,
) -> Result<VuroLockfile, String> {
    let (dep_name, dep_req) = match pkg_spec.split_once('@') {
        Some((n, r)) => (n.trim().to_string(), r.trim().to_string()),
        None => (pkg_spec.trim().to_string(), "*".to_string()),
    };
    let manifest_path = project_dir.join("vuro.toml");
    let raw = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("read `{}`: {e}", manifest_path.display()))?;
    let mut manifest = parse_vpkg_manifest(&raw)?;

    let norm_allowed = match allowed_effects {
        Some(a) => Some(normalize_effects(&a)?),
        None => None,
    };
    manifest.dependencies.insert(
        dep_name.clone(),
        ManifestDep {
            version: dep_req.clone(),
            allowed_effects: norm_allowed.clone(),
        },
    );

    // Resolve with PubGrub BEFORE mutating vuro.toml/vuro.lock (atomic fail-closed!)
    let lockfile = resolve_and_build_lockfile(&manifest, registry_url)?;
    verify_transitive_effects(&manifest, &lockfile)?;

    // Rewrite clean vuro.toml with updated [dependencies] and write deterministic vuro.lock
    let updated_toml = render_vuro_toml(&manifest);
    fs::write(&manifest_path, updated_toml).map_err(|e| format!("write vuro.toml: {e}"))?;
    fs::write(project_dir.join("vuro.lock"), lockfile.to_canonical_string())
        .map_err(|e| format!("write vuro.lock: {e}"))?;
    Ok(lockfile)
}

/// Resolves all dependencies of `manifest` via PubGrub and builds a sealed `VuroLockfile`.
pub fn resolve_and_build_lockfile(
    manifest: &VpkgManifest,
    registry_url: &str,
) -> Result<VuroLockfile, String> {
    let client = RegistryHttpClient::new(registry_url)?;
    let provider = LiveRegistryProvider::new(client, manifest)?;
    let root_ver = SemVer::parse(&manifest.version)?;
    let resolved = resolve(&provider, &manifest.name, root_ver).map_err(|e| e.explanation)?;

    let mut locked_pkgs = Vec::new();
    for (pkg_name, ver) in &resolved {
        if pkg_name == &manifest.name {
            continue;
        }
        let entry = provider
            .lookup_entry(pkg_name, ver)
            .ok_or_else(|| format!("missing index metadata for `{pkg_name}@{ver}`"))?;
        let mut resolved_deps = BTreeMap::new();
        for dep_name in entry.deps.keys() {
            if let Some(dv) = resolved.get(dep_name) {
                resolved_deps.insert(dep_name.clone(), dv.to_string());
            }
        }
        locked_pkgs.push(LockedPackage {
            name: entry.name,
            version: entry.vers,
            license: entry.license,
            source: registry_url.to_string(),
            blake3: entry.blake3,
            sha256: entry.sha256,
            publisher_pubkey: entry.publisher_pubkey,
            signature: entry.signature,
            effects: entry.effects,
            yanked: entry.yanked,
            merkle_leaf_index: entry.leaf_index,
            dependencies: resolved_deps,
        });
    }

    Ok(VuroLockfile::build_deterministic(
        &manifest.name,
        &manifest.version,
        manifest.effects.clone(),
        registry_url,
        locked_pkgs,
    ))
}

/// Performs deterministic `vuro install --locked` with ZERO subprocess spawns and full verification.
pub fn cmd_install_locked(
    project_dir: &Path,
    registry_url: Option<&str>,
    vendor_dir: Option<&Path>,
    expected_registry_pubkey: Option<&str>,
) -> Result<InstallReport, String> {
    let raw_toml = fs::read_to_string(project_dir.join("vuro.toml"))
        .map_err(|e| format!("read vuro.toml: {e}"))?;
    let manifest = parse_vpkg_manifest(&raw_toml)?;
    let raw_lock = fs::read_to_string(project_dir.join("vuro.lock"))
        .map_err(|e| format!("read vuro.lock: {e}"))?;
    let lockfile = VuroLockfile::parse_and_verify(&raw_lock)?;

    if lockfile.root_name != manifest.name || lockfile.root_version != manifest.version {
        return Err(format!(
            "LOCKFILE_OUT_OF_DATE: vuro.lock is for {}@{}, manifest is {}@{}",
            lockfile.root_name, lockfile.root_version, manifest.name, manifest.version
        ));
    }

    // 1. Enforce transitive effect(...) capability firewall BEFORE unpacking anything
    verify_transitive_effects(&manifest, &lockfile)?;

    // 2. Ensure every direct dependency in vuro.toml is pinned in vuro.lock
    let locked_names: BTreeMap<&str, &LockedPackage> = lockfile
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();
    for (dep_name, dep_spec) in &manifest.dependencies {
        let Some(pin) = locked_names.get(dep_name.as_str()) else {
            return Err(format!(
                "LOCKFILE_OUT_OF_DATE: direct dependency `{dep_name}` missing from vuro.lock"
            ));
        };
        let req = VersionSet::parse_req(&dep_spec.version)?;
        let pin_ver = SemVer::parse(&pin.version)?;
        if !req.contains(&pin_ver) {
            return Err(format!(
                "LOCKFILE_OUT_OF_DATE: pinned `{dep_name}@{pin_ver}` does not satisfy `{}`",
                dep_spec.version
            ));
        }
    }

    let client = if vendor_dir.is_none() {
        let url = registry_url.unwrap_or(&lockfile.registry_url);
        Some(RegistryHttpClient::new(url)?)
    } else {
        None
    };

    let install_root = project_dir.join(".vuro/packages");
    fs::create_dir_all(&install_root).map_err(|e| format!("mkdir .vuro/packages: {e}"))?;

    let mut merkle_verified = 0usize;
    for pin in &lockfile.packages {
        let vpkg_bytes = if let Some(vdir) = vendor_dir {
            let p = vdir.join("blobs").join(format!("{}.vpkg", pin.blake3));
            fs::read(&p).map_err(|e| format!("missing vendored blob `{}`: {e}", p.display()))?
        } else {
            client.as_ref().unwrap().download_blob_blake3(&pin.blake3)?
        };

        // Verify BLAKE3, SHA-256, Ed25519 signature, effects, and ZERO postinstall!
        verify_locked_tarball(pin, &vpkg_bytes)?;

        // If online and registry pubkey pinned, also verify RFC 6962 Merkle inclusion proof!
        if let (Some(cl), Some(reg_pk)) = (&client, expected_registry_pubkey) {
            let pr = cl.fetch_inclusion_proof(pin.merkle_leaf_index)?;
            verify_checkpoint(&pr.checkpoint, Some(reg_pk))?;
            let raw_leaf = hex::decode(&pr.raw_leaf_hex).map_err(|e| format!("bad leaf hex: {e}"))?;
            if !verify_inclusion_proof(&raw_leaf, &pr.inclusion_proof, &pr.checkpoint.root_hash) {
                return Err(format!(
                    "MERKLE_PROOF_INVALID: inclusion proof failed for {}@{}",
                    pin.name, pin.version
                ));
            }
            merkle_verified += 1;
        }

        let pkg_dest = install_root.join(format!("{}-{}", pin.name, pin.version));
        if pkg_dest.exists() {
            fs::remove_dir_all(&pkg_dest).map_err(|e| format!("clean pkg dest: {e}"))?;
        }
        extract_vpkg_safe(&vpkg_bytes, &pkg_dest)?;
    }

    Ok(InstallReport {
        status: "ok".to_string(),
        packages_installed: lockfile.packages.len(),
        subprocess_spawns: 0,
        merkle_proofs_verified: merkle_verified,
        lockfile_blake3: lockfile.lockfile_blake3,
        offline_vendor: vendor_dir.is_some(),
    })
}

/// Downloads and cryptographically verifies all locked `.vpkg` blobs into an offline vendor mirror.
pub fn cmd_vendor(
    project_dir: &Path,
    out_dir: &Path,
    registry_url: Option<&str>,
) -> Result<VendorReport, String> {
    let raw_toml = fs::read_to_string(project_dir.join("vuro.toml"))
        .map_err(|e| format!("read vuro.toml: {e}"))?;
    let manifest = parse_vpkg_manifest(&raw_toml)?;
    let raw_lock = fs::read_to_string(project_dir.join("vuro.lock"))
        .map_err(|e| format!("read vuro.lock: {e}"))?;
    let lockfile = VuroLockfile::parse_and_verify(&raw_lock)?;
    verify_transitive_effects(&manifest, &lockfile)?;

    let url = registry_url.unwrap_or(&lockfile.registry_url);
    let client = RegistryHttpClient::new(url)?;
    let blobs_dir = out_dir.join("blobs");
    fs::create_dir_all(&blobs_dir).map_err(|e| format!("mkdir vendor blobs: {e}"))?;

    for pin in &lockfile.packages {
        let bytes = client.download_blob_blake3(&pin.blake3)?;
        verify_locked_tarball(pin, &bytes)?;
        fs::write(blobs_dir.join(format!("{}.vpkg", pin.blake3)), &bytes)
            .map_err(|e| format!("write vendor blob: {e}"))?;
    }
    let cp = client.fetch_checkpoint()?;
    let vendor_manifest = serde_json::json!({
        "schema": "vuro.vendor.mirror.v2",
        "lockfile_blake3": lockfile.lockfile_blake3,
        "packages": lockfile.packages.len(),
        "checkpoint": cp,
    });
    fs::write(
        out_dir.join("vendor_manifest.json"),
        serde_json::to_string_pretty(&vendor_manifest).unwrap(),
    )
    .map_err(|e| format!("write vendor_manifest.json: {e}"))?;

    Ok(VendorReport {
        status: "ok".to_string(),
        vendored_packages: lockfile.packages.len(),
        lockfile_blake3: lockfile.lockfile_blake3,
        vendor_dir: out_dir.display().to_string(),
    })
}

/// Runs the 120-package diamond dependency PubGrub benchmark + conflict explanation check.
pub fn cmd_bench_120() -> Result<Bench120Report, String> {
    let (provider, edge_count) = build_120_diamond_provider();
    let root_ver = SemVer::new(1, 0, 0);

    let t0 = Instant::now();
    let sol1 = resolve(&provider, "root-app", root_ver.clone()).map_err(|e| e.explanation)?;
    let elapsed_us = t0.elapsed().as_micros() as u64;
    let sol2 = resolve(&provider, "root-app", root_ver).map_err(|e| e.explanation)?;

    let deterministic = sol1 == sol2;
    let pkg_count = sol1.len().saturating_sub(1); // exclude root-app

    // Mechanically verify every single dependency edge constraint in the 120-package diamond!
    let mut all_ok = pkg_count == 120;
    for (pkg, ver) in &sol1 {
        let deps = provider.dependencies(pkg, ver)?;
        for (dn, req) in deps {
            match sol1.get(&dn) {
                Some(dv) if req.contains(dv) => {}
                _ => all_ok = false,
            }
        }
    }

    // Verify human-readable PubGrub conflict derivation chain on an unsolvable diamond
    let mut bad = InMemoryProvider::default();
    bad.add_version(
        "app",
        SemVer::new(1, 0, 0),
        BTreeMap::from([
            ("left".into(), VersionSet::parse_req("^1.0.0").unwrap()),
            ("right".into(), VersionSet::parse_req("^1.0.0").unwrap()),
        ]),
    );
    bad.add_version(
        "left",
        SemVer::new(1, 0, 0),
        BTreeMap::from([("shared".into(), VersionSet::parse_req("^1.0.0").unwrap())]),
    );
    bad.add_version(
        "right",
        SemVer::new(1, 0, 0),
        BTreeMap::from([("shared".into(), VersionSet::parse_req("^2.0.0").unwrap())]),
    );
    bad.add_version("shared", SemVer::new(1, 2, 0), BTreeMap::new());
    bad.add_version("shared", SemVer::new(2, 0, 0), BTreeMap::new());

    let conflict_err = resolve(&bad, "app", SemVer::new(1, 0, 0))
        .err()
        .ok_or("expected unsolvable diamond conflict")?;
    let conflict_ok = conflict_err.explanation.contains("left")
        && conflict_err.explanation.contains("right")
        && conflict_err.explanation.contains("shared")
        && conflict_err.derivation_steps.len() >= 3;

    Ok(Bench120Report {
        status: "ok".to_string(),
        packages: pkg_count,
        edges: edge_count,
        solve_ms: elapsed_us as f64 / 1000.0,
        deterministic,
        all_constraints_satisfied: all_ok,
        conflict_explanation_verified: conflict_ok,
        conflict_steps: conflict_err.derivation_steps.len(),
    })
}

/// Constructs a 120-package layered diamond dependency graph with multi-version backtracking traps.
pub fn build_120_diamond_provider() -> (InMemoryProvider, usize) {
    let mut p = InMemoryProvider::default();
    let mut edges = 0usize;
    let v10 = SemVer::new(1, 0, 0);
    let v11 = SemVer::new(1, 1, 0);
    let v20 = SemVer::new(2, 0, 0);
    let req_v1 = VersionSet::parse_req("^1.0.0").unwrap();
    let req_v11 = VersionSet::parse_req(">=1.1.0, <2.0.0").unwrap();
    let req_any_1_2 = VersionSet::parse_req(">=1.0.0, <3.0.0").unwrap();
    let req_v2 = VersionSet::parse_req("^2.0.0").unwrap();

    // 12 layers x 10 packages = 120 packages (`pkg-000` .. `pkg-119`)
    // Root depends on all 10 top-layer packages `pkg-000` .. `pkg-009`
    let mut root_deps = BTreeMap::new();
    for j in 0..10 {
        root_deps.insert(format!("pkg-{j:03}"), req_any_1_2.clone());
        edges += 1;
    }
    p.add_version("root-app", SemVer::new(1, 0, 0), root_deps);

    for layer in 0..12usize {
        for col in 0..10usize {
            let idx = layer * 10 + col;
            let name = format!("pkg-{idx:03}");
            if layer == 11 {
                // Bottom shared leaf layer: 1.0.0 and 1.1.0 (no 2.0.0 — forces backtracking when upper v2.0.0 wants ^2.0.0!)
                p.add_version(&name, v10.clone(), BTreeMap::new());
                p.add_version(&name, v11.clone(), BTreeMap::new());
            } else {
                let next_base = (layer + 1) * 10;
                let left = format!("pkg-{:03}", next_base + col);
                let right = format!("pkg-{:03}", next_base + ((col + 1) % 10));
                let cross = format!("pkg-{:03}", next_base + ((col + 3) % 10));

                // v1.0.0 & v1.1.0: compatible diamond dependencies (^1.0.0 / >=1.1.0 <2.0.0)
                let deps_v10 = BTreeMap::from([
                    (left.clone(), req_v1.clone()),
                    (right.clone(), req_v1.clone()),
                ]);
                let deps_v11 = BTreeMap::from([
                    (left.clone(), req_v11.clone()),
                    (right.clone(), req_v1.clone()),
                    (cross.clone(), req_v1.clone()),
                ]);
                edges += 3;

                // v2.0.0 trap on even layers: demands ^2.0.0 on bottom/next layer, forcing PubGrub CDCL conflict & backjump!
                let deps_v20 = BTreeMap::from([
                    (left, req_v2.clone()),
                    (right, req_v2.clone()),
                ]);
                p.add_version(&name, v10.clone(), deps_v10);
                p.add_version(&name, v11.clone(), deps_v11);
                if layer % 2 == 0 {
                    p.add_version(&name, v20.clone(), deps_v20);
                }
            }
        }
    }
    (p, edges)
}

fn render_vuro_toml(m: &VpkgManifest) -> String {
    let mut s = String::new();
    s.push_str("[package]\n");
    s.push_str(&format!("name = \"{}\"\n", m.name));
    s.push_str(&format!("version = \"{}\"\n", m.version));
    s.push_str(&format!("edition = \"{}\"\n", m.edition));
    s.push_str(&format!("license = \"{}\"\n", m.license));
    s.push_str(&format!("entry = \"{}\"\n", m.entry));
    let effs: Vec<String> = m.effects.iter().map(|e| format!("\"{e}\"")).collect();
    s.push_str(&format!("effects = [{}]\n", effs.join(", ")));
    if !m.dependencies.is_empty() {
        s.push_str("\n[dependencies]\n");
        for (name, dep) in &m.dependencies {
            if let Some(allowed) = &dep.allowed_effects {
                let a: Vec<String> = allowed.iter().map(|e| format!("\"{e}\"")).collect();
                s.push_str(&format!(
                    "{name} = {{ version = \"{}\", allowed_effects = [{}] }}\n",
                    dep.version,
                    a.join(", ")
                ));
            } else {
                s.push_str(&format!("{name} = \"{}\"\n", dep.version));
            }
        }
    }
    s
}
