// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Content-addressed `vuro.pm` registry core state, immutable release storage, sparse SemVer index,
//! Ed25519 + GitHub OIDC publisher auth, anti-typosquatting guard, and Merkle transparency log.

use crate::crypto::{
    blake3_hex, canonical_publish_message, canonical_yank_message, decode_hex_exact,
    ed25519_verify_bytes, sha256_hex, verify_github_oidc_jwt, OidcTrustPolicy,
};
use crate::merkle::{
    ConsistencyProof, InclusionProof, LogLeafPayload, SignedCheckpoint, TransparencyLog,
};
use crate::tarball::{inspect_and_verify_vpkg, is_valid_semver};
use crate::typosquat::{check_typosquat, sparse_index_path, validate_package_name};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// One line in the Cargo-style sparse SemVer NDJSON index (`/index/<prefix>/<name>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparseIndexEntry {
    pub name: String,
    pub vers: String,
    pub license: String,
    pub deps: BTreeMap<String, String>,
    pub blake3: String,
    pub sha256: String,
    pub publisher_pubkey: String,
    pub signature: String,
    pub effects: Vec<String>,
    pub yanked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yank_reason: Option<String>,
    pub leaf_index: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc_repository: Option<String>,
}

/// Request payload passed to `RegistryCore::publish`.
#[derive(Debug, Clone)]
pub struct PublishRequest {
    pub name: String,
    pub version: String,
    pub vpkg_bytes: Vec<u8>,
    pub publisher_pubkey_hex: Option<String>,
    pub signature_hex: Option<String>,
    pub expected_blake3: Option<String>,
    pub expected_sha256: Option<String>,
    pub oidc_bearer_token: Option<String>,
}

/// Response payload returned on HTTP `201 Created` publish.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishResponse {
    pub name: String,
    pub version: String,
    pub blake3: String,
    pub sha256: String,
    pub publisher_pubkey: String,
    pub signature: String,
    pub effects: Vec<String>,
    pub leaf_index: u64,
    pub tree_size: u64,
    pub root_hash: String,
    pub inclusion_proof: InclusionProof,
    pub checkpoint: SignedCheckpoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc_repository: Option<String>,
}

/// Response payload returned on HTTP `200 OK` yank.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YankResponse {
    pub name: String,
    pub version: String,
    pub yanked: bool,
    pub reason: String,
    pub leaf_index: u64,
    pub inclusion_proof: InclusionProof,
    pub checkpoint: SignedCheckpoint,
}

/// Response payload returned by `GET /api/v1/log/proof/<leaf_index>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofResponse {
    pub leaf_index: u64,
    pub raw_leaf_hex: String,
    pub inclusion_proof: InclusionProof,
    pub checkpoint: SignedCheckpoint,
}

/// Response payload returned by `GET /api/v1/log/consistency?first=<m>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsistencyResponse {
    pub consistency_proof: ConsistencyProof,
    pub checkpoint: SignedCheckpoint,
}

/// Structured registry HTTP error mapping to exact status codes (400/401/403/404/409/422/500).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedIndex {
    package_owners: BTreeMap<String, String>,
    packages: BTreeMap<String, BTreeMap<String, SparseIndexEntry>>,
}

/// Content-addressed disk-backed `vuro.pm` registry core.
pub struct RegistryCore {
    data_dir: PathBuf,
    origin: String,
    log: TransparencyLog,
    oidc_policy: Option<OidcTrustPolicy>,
    state: PersistedIndex,
}

impl RegistryCore {
    pub fn open(
        data_dir: impl AsRef<Path>,
        origin: impl Into<String>,
        registry_seed: [u8; 32],
        oidc_policy: Option<OidcTrustPolicy>,
    ) -> Result<Self, String> {
        let data_dir = data_dir.as_ref().to_path_buf();
        let origin = origin.into();
        fs::create_dir_all(data_dir.join("blobs/blake3"))
            .map_err(|e| format!("create blobs/blake3: {e}"))?;
        fs::create_dir_all(data_dir.join("index"))
            .map_err(|e| format!("create index dir: {e}"))?;
        fs::create_dir_all(data_dir.join("state"))
            .map_err(|e| format!("create state dir: {e}"))?;

        let wal_path = data_dir.join("state/merkle_log.jsonl");
        let log = TransparencyLog::load_or_create(&wal_path, origin.clone(), registry_seed)?;

        let state_path = data_dir.join("state/packages.json");
        let state = if state_path.exists() {
            let raw = fs::read_to_string(&state_path)
                .map_err(|e| format!("read packages.json: {e}"))?;
            serde_json::from_str(&raw).map_err(|e| format!("parse packages.json: {e}"))?
        } else {
            PersistedIndex::default()
        };

        Ok(Self {
            data_dir,
            origin,
            log,
            oidc_policy,
            state,
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn registry_pubkey_hex(&self) -> String {
        self.log.registry_pubkey_hex()
    }

    pub fn checkpoint(&self) -> SignedCheckpoint {
        self.log.checkpoint().clone()
    }

    pub fn package_count(&self) -> usize {
        self.state.packages.len()
    }

    pub fn release_count(&self) -> usize {
        self.state.packages.values().map(BTreeMap::len).sum()
    }

    pub fn tree_size(&self) -> u64 {
        self.log.len()
    }

    pub fn list_packages(&self) -> BTreeMap<String, Vec<SparseIndexEntry>> {
        self.state
            .packages
            .iter()
            .map(|(k, vs)| (k.clone(), vs.values().cloned().collect()))
            .collect()
    }

    /// Returns Cargo-style NDJSON sparse index lines for `name`.
    pub fn get_sparse_index(&self, name: &str) -> Option<String> {
        let versions = self.state.packages.get(name)?;
        let mut out = String::new();
        for entry in versions.values() {
            if let Ok(line) = serde_json::to_string(entry) {
                out.push_str(&line);
                out.push('\n');
            }
        }
        Some(out)
    }

    /// Returns stored immutable `.vpkg` bytes addressed by BLAKE3 hex digest.
    pub fn get_blob_by_blake3(&self, hash: &str) -> Option<Vec<u8>> {
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let path = self.blob_path(hash);
        let bytes = fs::read(path).ok()?;
        // Self-verify content integrity before serving
        if blake3_hex(&bytes) != hash {
            return None;
        }
        Some(bytes)
    }

    /// Returns `(vpkg_bytes, SparseIndexEntry)` for a specific `(name, version)`.
    pub fn get_release_blob(&self, name: &str, version: &str) -> Option<(Vec<u8>, SparseIndexEntry)> {
        let entry = self.state.packages.get(name)?.get(version)?.clone();
        let bytes = self.get_blob_by_blake3(&entry.blake3)?;
        Some((bytes, entry))
    }

    /// Returns an RFC 6962 inclusion proof + canonical raw leaf + current signed checkpoint.
    pub fn get_inclusion_proof(&self, leaf_index: u64) -> Option<ProofResponse> {
        let raw_leaf = self.log.raw_leaf(leaf_index)?;
        let inclusion_proof = self.log.inclusion_proof(leaf_index)?;
        Some(ProofResponse {
            leaf_index,
            raw_leaf_hex: hex::encode(raw_leaf),
            inclusion_proof,
            checkpoint: self.log.checkpoint().clone(),
        })
    }

    /// Returns an RFC 6962 consistency proof from `first_size` to current tree size.
    pub fn get_consistency_proof(&self, first_size: u64) -> Option<ConsistencyResponse> {
        let consistency_proof = self.log.consistency_proof(first_size)?;
        Some(ConsistencyResponse {
            consistency_proof,
            checkpoint: self.log.checkpoint().clone(),
        })
    }

    /// Publishes an immutable, cryptographically signed `.vpkg` package release.
    pub fn publish(&mut self, req: PublishRequest) -> Result<PublishResponse, ApiError> {
        validate_package_name(&req.name)
            .map_err(|e| ApiError::new(422, "INVALID_PACKAGE_NAME", e))?;
        if !is_valid_semver(&req.version) {
            return Err(ApiError::new(
                422,
                "INVALID_SEMVER",
                format!("invalid SemVer `{}`", req.version),
            ));
        }

        // 1. Inspect & validate .vpkg tarball (rejects postinstall, symlinks, traversal, GPL)
        let inspected = inspect_and_verify_vpkg(&req.vpkg_bytes).map_err(|e| {
            let code = if e.contains("POSTINSTALL_FORBIDDEN") {
                "POSTINSTALL_FORBIDDEN"
            } else {
                "INVALID_VPKG"
            };
            ApiError::new(422, code, e)
        })?;
        if inspected.manifest.name != req.name || inspected.manifest.version != req.version {
            return Err(ApiError::new(
                422,
                "MANIFEST_MISMATCH",
                format!(
                    "tarball manifest {}@{} does not match URL {}@{}",
                    inspected.manifest.name, inspected.manifest.version, req.name, req.version
                ),
            ));
        }
        if let Some(exp) = &req.expected_blake3 {
            if exp != &inspected.blake3 {
                return Err(ApiError::new(
                    422,
                    "HASH_MISMATCH",
                    format!("BLAKE3 mismatch: header {exp} != actual {}", inspected.blake3),
                ));
            }
        }
        if let Some(exp) = &req.expected_sha256 {
            if exp != &inspected.sha256 {
                return Err(ApiError::new(
                    422,
                    "HASH_MISMATCH",
                    format!("SHA-256 mismatch: header {exp} != actual {}", inspected.sha256),
                ));
            }
        }

        let deps_map: BTreeMap<String, String> = inspected
            .manifest
            .dependencies
            .iter()
            .map(|(k, v)| (k.clone(), v.version.clone()))
            .collect();

        // 2. Authenticate publisher via real Ed25519 signature and/or GitHub OIDC JWT
        let mut oidc_repo: Option<String> = None;
        if let Some(token) = &req.oidc_bearer_token {
            let Some(policy) = &self.oidc_policy else {
                return Err(ApiError::new(
                    401,
                    "OIDC_UNCONFIGURED",
                    "OIDC token supplied but registry has no OIDC trust policy configured",
                ));
            };
            let now = unix_now();
            let claims = verify_github_oidc_jwt(token, policy, &req.name, now)
                .map_err(|e| ApiError::new(401, "INVALID_OIDC_TOKEN", e))?;
            oidc_repo = Some(claims.repository);
        }

        let (publisher_pubkey_hex, signature_hex) = match (&req.publisher_pubkey_hex, &req.signature_hex) {
            (Some(pk_hex), Some(sig_hex)) => {
                let pk = decode_hex_exact::<32>(pk_hex)
                    .map_err(|e| ApiError::new(401, "INVALID_PUBKEY", e))?;
                let sig = decode_hex_exact::<64>(sig_hex)
                    .map_err(|e| ApiError::new(401, "INVALID_SIGNATURE", e))?;
                let msg = canonical_publish_message(
                    &req.name,
                    &req.version,
                    &inspected.blake3,
                    &inspected.sha256,
                    &inspected.manifest.effects,
                    &deps_map,
                );
                if !ed25519_verify_bytes(&pk, &msg, &sig) {
                    return Err(ApiError::new(
                        401,
                        "INVALID_SIGNATURE",
                        "Ed25519 publisher signature verification failed",
                    ));
                }
                (pk_hex.to_ascii_lowercase(), sig_hex.to_ascii_lowercase())
            }
            (None, None) if oidc_repo.is_some() => {
                // Pure keyless GitHub Actions OIDC trusted publish
                let repo = oidc_repo.as_ref().unwrap();
                let derived = format!("oidc:github:{repo}");
                let oidc_sig = format!("oidc-eddsa-verified:{}", sha256_hex(req.oidc_bearer_token.as_deref().unwrap_or("").as_bytes()));
                (derived, oidc_sig)
            }
            _ => {
                return Err(ApiError::new(
                    401,
                    "MISSING_AUTH",
                    "publish requires valid Ed25519 publisher pubkey+signature or GitHub OIDC token",
                ));
            }
        };

        // 3. Enforce immutable published versions (NEVER overwrite, HTTP 409 Conflict!)
        if let Some(versions) = self.state.packages.get(&req.name) {
            if versions.contains_key(&req.version) {
                return Err(ApiError::new(
                    409,
                    "IMMUTABLE_VERSION_OVERWRITE",
                    format!(
                        "version `{}@{}` is already published and immutable (yank-only; never overwrite)",
                        req.name, req.version
                    ),
                ));
            }
        }

        // 4. Enforce package ownership for subsequent versions
        if let Some(owner_pk) = self.state.package_owners.get(&req.name) {
            if owner_pk != &publisher_pubkey_hex {
                return Err(ApiError::new(
                    403,
                    "UNAUTHORIZED_PUBLISHER",
                    format!(
                        "package `{}` is owned by publisher `{owner_pk}`, not `{publisher_pubkey_hex}`",
                        req.name
                    ),
                ));
            }
        } else {
            // 5. New package: enforce anti-typosquatting Levenshtein <= 2 & confusable guard
            if let Err(v) = check_typosquat(&req.name, &publisher_pubkey_hex, &self.state.package_owners) {
                return Err(ApiError::new(422, "TYPOSQUAT_REJECTED", v.reason));
            }
        }

        // 6. Persist immutable content-addressed .vpkg blob on disk
        let blob_path = self.blob_path(&inspected.blake3);
        if let Some(parent) = blob_path.parent() {
            fs::create_dir_all(parent).map_err(|e| ApiError::new(500, "IO_ERROR", e.to_string()))?;
        }
        if !blob_path.exists() {
            let tmp = blob_path.with_extension("vpkg.tmp");
            fs::write(&tmp, &req.vpkg_bytes)
                .map_err(|e| ApiError::new(500, "IO_ERROR", e.to_string()))?;
            fs::rename(&tmp, &blob_path)
                .map_err(|e| ApiError::new(500, "IO_ERROR", e.to_string()))?;
        }

        // 7. Append canonical leaf to RFC 6962 Merkle transparency log & sign checkpoint
        let next_seq = self.log.len() + 1;
        let leaf = LogLeafPayload {
            kind: "publish".to_string(),
            seq: next_seq,
            package: req.name.clone(),
            version: req.version.clone(),
            blake3: inspected.blake3.clone(),
            sha256: inspected.sha256.clone(),
            publisher_pubkey: publisher_pubkey_hex.clone(),
            reason: String::new(),
        };
        let wal_path = self.data_dir.join("state/merkle_log.jsonl");
        let (leaf_index, checkpoint) = self
            .log
            .append(leaf.encode_canonical(), Some(&wal_path))
            .map_err(|e| ApiError::new(500, "LOG_ERROR", e))?;
        let inclusion_proof = self
            .log
            .inclusion_proof(leaf_index)
            .ok_or_else(|| ApiError::new(500, "LOG_ERROR", "failed to generate inclusion proof"))?;

        // 8. Commit metadata & sparse SemVer index file
        let entry = SparseIndexEntry {
            name: req.name.clone(),
            vers: req.version.clone(),
            license: inspected.manifest.license.clone(),
            deps: deps_map,
            blake3: inspected.blake3.clone(),
            sha256: inspected.sha256.clone(),
            publisher_pubkey: publisher_pubkey_hex.clone(),
            signature: signature_hex.clone(),
            effects: inspected.manifest.effects.clone(),
            yanked: false,
            yank_reason: None,
            leaf_index,
            oidc_repository: oidc_repo.clone(),
        };
        self.state
            .package_owners
            .entry(req.name.clone())
            .or_insert_with(|| publisher_pubkey_hex.clone());
        self.state
            .packages
            .entry(req.name.clone())
            .or_default()
            .insert(req.version.clone(), entry);
        self.persist_state_and_index(&req.name)
            .map_err(|e| ApiError::new(500, "IO_ERROR", e))?;

        Ok(PublishResponse {
            name: req.name,
            version: req.version,
            blake3: inspected.blake3,
            sha256: inspected.sha256,
            publisher_pubkey: publisher_pubkey_hex,
            signature: signature_hex,
            effects: inspected.manifest.effects,
            leaf_index,
            tree_size: checkpoint.tree_size,
            root_hash: checkpoint.root_hash.clone(),
            inclusion_proof,
            checkpoint,
            oidc_repository: oidc_repo,
        })
    }

    /// Yanks an existing release without deleting its immutable content-addressed blob.
    pub fn yank(
        &mut self,
        name: &str,
        version: &str,
        reason: &str,
        publisher_pubkey_hex: Option<&str>,
        signature_hex: Option<&str>,
    ) -> Result<YankResponse, ApiError> {
        let owner = self
            .state
            .package_owners
            .get(name)
            .cloned()
            .ok_or_else(|| ApiError::new(404, "NOT_FOUND", format!("package `{name}` not found")))?;
        let existing = self
            .state
            .packages
            .get(name)
            .and_then(|m| m.get(version))
            .cloned()
            .ok_or_else(|| {
                ApiError::new(404, "NOT_FOUND", format!("release `{name}@{version}` not found"))
            })?;

        let (Some(pk_hex), Some(sig_hex)) = (publisher_pubkey_hex, signature_hex) else {
            return Err(ApiError::new(
                401,
                "MISSING_AUTH",
                "yank requires publisher Ed25519 pubkey and signature",
            ));
        };
        let pk_lower = pk_hex.to_ascii_lowercase();
        if pk_lower != owner {
            return Err(ApiError::new(
                403,
                "UNAUTHORIZED_PUBLISHER",
                "only the package owner key may yank releases",
            ));
        }
        let pk = decode_hex_exact::<32>(&pk_lower)
            .map_err(|e| ApiError::new(401, "INVALID_PUBKEY", e))?;
        let sig = decode_hex_exact::<64>(sig_hex)
            .map_err(|e| ApiError::new(401, "INVALID_SIGNATURE", e))?;
        let msg = canonical_yank_message(&self.origin, name, version, reason);
        if !ed25519_verify_bytes(&pk, &msg, &sig) {
            return Err(ApiError::new(
                401,
                "INVALID_SIGNATURE",
                "yank Ed25519 signature verification failed",
            ));
        }

        let next_seq = self.log.len() + 1;
        let leaf = LogLeafPayload {
            kind: "yank".to_string(),
            seq: next_seq,
            package: name.to_string(),
            version: version.to_string(),
            blake3: existing.blake3.clone(),
            sha256: existing.sha256.clone(),
            publisher_pubkey: pk_lower,
            reason: reason.to_string(),
        };
        let wal_path = self.data_dir.join("state/merkle_log.jsonl");
        let (leaf_index, checkpoint) = self
            .log
            .append(leaf.encode_canonical(), Some(&wal_path))
            .map_err(|e| ApiError::new(500, "LOG_ERROR", e))?;
        let inclusion_proof = self
            .log
            .inclusion_proof(leaf_index)
            .ok_or_else(|| ApiError::new(500, "LOG_ERROR", "inclusion proof failed"))?;

        if let Some(entry) = self
            .state
            .packages
            .get_mut(name)
            .and_then(|m| m.get_mut(version))
        {
            entry.yanked = true;
            entry.yank_reason = Some(reason.to_string());
        }
        self.persist_state_and_index(name)
            .map_err(|e| ApiError::new(500, "IO_ERROR", e))?;

        Ok(YankResponse {
            name: name.to_string(),
            version: version.to_string(),
            yanked: true,
            reason: reason.to_string(),
            leaf_index,
            inclusion_proof,
            checkpoint,
        })
    }

    fn blob_path(&self, blake3: &str) -> PathBuf {
        self.data_dir
            .join("blobs/blake3")
            .join(&blake3[..2])
            .join(format!("{blake3}.vpkg"))
    }

    fn persist_state_and_index(&self, pkg_name: &str) -> Result<(), String> {
        let state_path = self.data_dir.join("state/packages.json");
        let tmp = state_path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(&self.state).map_err(|e| e.to_string())?;
        fs::write(&tmp, json).map_err(|e| format!("write packages.json.tmp: {e}"))?;
        fs::rename(&tmp, &state_path).map_err(|e| format!("rename packages.json: {e}"))?;

        if let Some(ndjson) = self.get_sparse_index(pkg_name) {
            let rel = sparse_index_path(pkg_name);
            let idx_path = self.data_dir.join("index").join(rel);
            if let Some(parent) = idx_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir index parent: {e}"))?;
            }
            fs::write(&idx_path, ndjson).map_err(|e| format!("write sparse index: {e}"))?;
        }
        Ok(())
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
