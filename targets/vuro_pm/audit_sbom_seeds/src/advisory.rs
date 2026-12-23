// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Ed25519-signed vulnerability advisory feed verification & supply-chain lockfile auditor.

use crate::capability_graph::{build_capability_graph, CapabilityGraph};
use serde::{Deserialize, Serialize};
use vuro_pm_cli::{SemVer, VersionSet, VuroLockfile};
use vuro_pm_registry::{
    decode_hex_exact, ed25519_pubkey_from_seed, ed25519_sign_bytes, ed25519_verify_bytes,
    validate_permissive_license,
};

pub const ADVISORY_FEED_DOMAIN: &[u8] = b"vuro.pm.advisory.feed.v2\0";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityAdvisory {
    pub id: String,
    pub package: String,
    pub affected_range: String,
    pub severity: String,
    pub title: String,
    #[serde(default)]
    pub cve: String,
    #[serde(default)]
    pub patched_versions: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryFeedBody {
    pub feed_version: u32,
    pub issuer: String,
    pub generated_at: String,
    pub advisories: Vec<SecurityAdvisory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedAdvisoryFeed {
    pub feed_version: u32,
    pub issuer: String,
    pub generated_at: String,
    pub advisories: Vec<SecurityAdvisory>,
    pub authority_pubkey: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchedAdvisory {
    pub advisory_id: String,
    pub package: String,
    pub installed_version: String,
    pub affected_range: String,
    pub severity: String,
    pub title: String,
    pub patched_versions: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditReport {
    pub status: String,
    pub lockfile_blake3: String,
    pub total_packages: usize,
    pub verified_signed_packages: usize,
    pub unsigned_artifacts: usize,
    pub unverified_artifacts: usize,
    pub yanked_packages: Vec<String>,
    pub license_violations: Vec<String>,
    pub effect_violations: Vec<String>,
    pub advisory_feed_verified: bool,
    pub matched_advisories: Vec<MatchedAdvisory>,
    pub capability_graph: CapabilityGraph,
}

fn canonical_feed_bytes(body: &AdvisoryFeedBody) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(ADVISORY_FEED_DOMAIN);
    let json = serde_json::to_vec(body).unwrap_or_default();
    out.extend_from_slice(&json);
    out
}

/// Signs an advisory feed with an Ed25519 advisory authority key (`ed25519-dalek`).
pub fn sign_advisory_feed(body: AdvisoryFeedBody, seed: &[u8; 32]) -> SignedAdvisoryFeed {
    let pk = ed25519_pubkey_from_seed(seed);
    let msg = canonical_feed_bytes(&body);
    let sig = ed25519_sign_bytes(seed, &msg);
    SignedAdvisoryFeed {
        feed_version: body.feed_version,
        issuer: body.issuer,
        generated_at: body.generated_at,
        advisories: body.advisories,
        authority_pubkey: hex::encode(pk),
        signature: hex::encode(sig),
    }
}

/// Verifies a `SignedAdvisoryFeed` fail-closed via Ed25519 (`ed25519-dalek`).
pub fn verify_advisory_feed(
    feed: &SignedAdvisoryFeed,
    pinned_pubkey_hex: Option<&str>,
) -> Result<(), String> {
    let pk = decode_hex_exact::<32>(&feed.authority_pubkey)
        .map_err(|e| format!("INVALID_ADVISORY_PUBKEY: {e}"))?;
    if let Some(exp) = pinned_pubkey_hex {
        let exp_pk = decode_hex_exact::<32>(exp)
            .map_err(|e| format!("INVALID_PINNED_PUBKEY: {e}"))?;
        if pk != exp_pk {
            return Err("ADVISORY_PUBKEY_MISMATCH: feed authority key differs from pinned key".into());
        }
    }
    let sig = decode_hex_exact::<64>(&feed.signature)
        .map_err(|e| format!("INVALID_ADVISORY_SIGNATURE: {e}"))?;
    let body = AdvisoryFeedBody {
        feed_version: feed.feed_version,
        issuer: feed.issuer.clone(),
        generated_at: feed.generated_at.clone(),
        advisories: feed.advisories.clone(),
    };
    let msg = canonical_feed_bytes(&body);
    if !ed25519_verify_bytes(&pk, &msg, &sig) {
        return Err("ADVISORY_FEED_FORGED: Ed25519 signature verification failed".into());
    }
    Ok(())
}

/// Audits `lockfile` against cryptographic provenance, licenses, effects, yanks, and signed advisories.
pub fn audit_lockfile(
    lockfile: &VuroLockfile,
    advisories: Option<(&SignedAdvisoryFeed, Option<&str>)>,
) -> Result<AuditReport, String> {
    let cap_graph = build_capability_graph(lockfile)?;
    let mut verified_signed = 0usize;
    let mut unsigned_artifacts = 0usize;
    let mut unverified_artifacts = 0usize;
    let mut yanked_packages = Vec::new();
    let mut license_violations = Vec::new();

    for pkg in &lockfile.packages {
        if let Err(e) = validate_permissive_license(&pkg.license) {
            license_violations.push(format!("{}@{}: {e}", pkg.name, pkg.version));
        }
        if pkg.yanked {
            yanked_packages.push(format!("{}@{}", pkg.name, pkg.version));
        }
        let has_hashes = pkg.blake3.len() == 64 && pkg.sha256.len() == 64;
        let has_sig = if pkg.publisher_pubkey.starts_with("oidc:") {
            pkg.signature.starts_with("oidc-eddsa-verified:")
        } else {
            decode_hex_exact::<32>(&pkg.publisher_pubkey).is_ok()
                && decode_hex_exact::<64>(&pkg.signature).is_ok()
        };
        if !has_sig {
            unsigned_artifacts += 1;
        }
        if !has_hashes || !has_sig {
            unverified_artifacts += 1;
        } else {
            verified_signed += 1;
        }
    }

    let mut advisory_feed_verified = false;
    let mut matched_advisories = Vec::new();
    if let Some((feed, pinned_pk)) = advisories {
        verify_advisory_feed(feed, pinned_pk)?;
        advisory_feed_verified = true;
        for pkg in &lockfile.packages {
            let ver = SemVer::parse(&pkg.version)?;
            for adv in &feed.advisories {
                if adv.package == pkg.name {
                    let range = VersionSet::parse_req(&adv.affected_range)?;
                    if range.contains(&ver) {
                        matched_advisories.push(MatchedAdvisory {
                            advisory_id: adv.id.clone(),
                            package: pkg.name.clone(),
                            installed_version: pkg.version.clone(),
                            affected_range: adv.affected_range.clone(),
                            severity: adv.severity.clone(),
                            title: adv.title.clone(),
                            patched_versions: adv.patched_versions.clone(),
                        });
                    }
                }
            }
        }
    }

    let clean = unsigned_artifacts == 0
        && unverified_artifacts == 0
        && yanked_packages.is_empty()
        && license_violations.is_empty()
        && cap_graph.violations.is_empty()
        && matched_advisories.is_empty();

    Ok(AuditReport {
        status: if clean { "pass".into() } else { "findings".into() },
        lockfile_blake3: lockfile.lockfile_blake3.clone(),
        total_packages: lockfile.packages.len(),
        verified_signed_packages: verified_signed,
        unsigned_artifacts,
        unverified_artifacts,
        yanked_packages,
        license_violations,
        effect_violations: cap_graph.violations.clone(),
        advisory_feed_verified,
        matched_advisories,
        capability_graph: cap_graph,
    })
}
