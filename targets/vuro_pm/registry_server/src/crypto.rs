// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cryptographic primitives for `vuro.pm`: Ed25519 publisher & checkpoint signatures
//! (`ed25519-dalek`), BLAKE3 & SHA-256 content addressing, and GitHub Actions OIDC JWT hook.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const PUBLISH_SIGNING_DOMAIN: &[u8] = b"vuro.pm.publish.v2\0";
pub const YANK_SIGNING_DOMAIN: &[u8] = b"vuro.pm.yank.v2\0";
pub const CHECKPOINT_SIGNING_DOMAIN: &[u8] = b"vuro.pm.checkpoint.v2\0";
pub const GITHUB_OIDC_ISSUER: &str = "https://token.actions.githubusercontent.com";
pub const DEFAULT_OIDC_AUDIENCE: &str = "vuro.pm";

/// Computes canonical 32-byte BLAKE3 digest.
pub fn blake3_bytes(data: &[u8]) -> [u8; 32] {
    *blake3::hash(data).as_bytes()
}

/// Computes lowercase hex BLAKE3 digest.
pub fn blake3_hex(data: &[u8]) -> String {
    hex::encode(blake3_bytes(data))
}

/// Computes canonical 32-byte SHA-256 digest.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    let out = h.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

/// Computes lowercase hex SHA-256 digest.
pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(sha256_bytes(data))
}

/// Derives a 32-byte Ed25519 public key from a 32-byte secret seed via `ed25519-dalek`.
pub fn ed25519_pubkey_from_seed(seed: &[u8; 32]) -> [u8; 32] {
    let sk = SigningKey::from_bytes(seed);
    sk.verifying_key().to_bytes()
}

/// Produces a deterministic RFC 8032 Ed25519 signature over `msg` using `ed25519-dalek`.
pub fn ed25519_sign_bytes(seed: &[u8; 32], msg: &[u8]) -> [u8; 64] {
    let sk = SigningKey::from_bytes(seed);
    sk.sign(msg).to_bytes()
}

/// Verifies an Ed25519 signature via `ed25519-dalek::VerifyingKey::verify_strict`.
pub fn ed25519_verify_bytes(pubkey: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(pubkey) else {
        return false;
    };
    let signature = Signature::from_bytes(sig);
    vk.verify_strict(msg, &signature).is_ok()
}

/// Decodes an exact fixed-size hex byte array.
pub fn decode_hex_exact<const N: usize>(s: &str) -> Result<[u8; N], String> {
    let raw = hex::decode(s.trim()).map_err(|e| format!("invalid hex: {e}"))?;
    if raw.len() != N {
        return Err(format!("expected {N} bytes ({} hex chars), got {}", N * 2, raw.len()));
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn push_len_prefixed(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
}

/// Builds the domain-separated canonical byte payload signed by a publisher on `publish`.
pub fn canonical_publish_message(
    name: &str,
    version: &str,
    blake3_digest: &str,
    sha256_digest: &str,
    effects: &[String],
    deps: &BTreeMap<String, String>,
) -> Vec<u8> {
    let mut sorted_effects = effects.to_vec();
    sorted_effects.sort();
    sorted_effects.dedup();
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(PUBLISH_SIGNING_DOMAIN);
    push_len_prefixed(&mut out, name.as_bytes());
    push_len_prefixed(&mut out, version.as_bytes());
    push_len_prefixed(&mut out, blake3_digest.as_bytes());
    push_len_prefixed(&mut out, sha256_digest.as_bytes());
    out.extend_from_slice(&(sorted_effects.len() as u32).to_le_bytes());
    for eff in &sorted_effects {
        push_len_prefixed(&mut out, eff.as_bytes());
    }
    out.extend_from_slice(&(deps.len() as u32).to_le_bytes());
    for (dep_name, req) in deps {
        push_len_prefixed(&mut out, dep_name.as_bytes());
        push_len_prefixed(&mut out, req.as_bytes());
    }
    out
}

/// Builds the domain-separated canonical byte payload signed by a publisher on `yank`.
pub fn canonical_yank_message(origin: &str, name: &str, version: &str, reason: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(YANK_SIGNING_DOMAIN);
    push_len_prefixed(&mut out, origin.as_bytes());
    push_len_prefixed(&mut out, name.as_bytes());
    push_len_prefixed(&mut out, version.as_bytes());
    push_len_prefixed(&mut out, reason.as_bytes());
    out
}

/// Builds the domain-separated canonical byte payload signed by the registry authority on checkpoints.
pub fn canonical_checkpoint_message(
    origin: &str,
    seq: u64,
    tree_size: u64,
    root_hash: &[u8; 32],
    registry_pubkey: &[u8; 32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(160);
    out.extend_from_slice(CHECKPOINT_SIGNING_DOMAIN);
    push_len_prefixed(&mut out, origin.as_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&tree_size.to_le_bytes());
    out.extend_from_slice(root_hash);
    out.extend_from_slice(registry_pubkey);
    out
}

/// GitHub Actions OIDC trusted publishing claims verified by `verify_github_oidc_jwt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcClaims {
    pub iss: String,
    pub aud: String,
    pub sub: String,
    pub repository: String,
    pub workflow_ref: String,
    #[serde(default)]
    pub git_ref: String,
    pub iat: u64,
    pub exp: u64,
    #[serde(default)]
    pub jti: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JwtHeader {
    alg: String,
    typ: String,
    #[serde(default)]
    kid: String,
}

/// Trusted publisher OIDC verification policy configured on a `vuro.pm` registry instance.
#[derive(Debug, Clone)]
pub struct OidcTrustPolicy {
    pub issuer_pubkey: [u8; 32],
    pub expected_issuer: String,
    pub expected_audience: String,
    /// Optional explicit mapping from package name -> authorized GitHub `owner/repo`.
    pub trusted_repos: BTreeMap<String, String>,
}

impl OidcTrustPolicy {
    pub fn new(issuer_pubkey: [u8; 32]) -> Self {
        Self {
            issuer_pubkey,
            expected_issuer: GITHUB_OIDC_ISSUER.to_string(),
            expected_audience: DEFAULT_OIDC_AUDIENCE.to_string(),
            trusted_repos: BTreeMap::new(),
        }
    }
}

/// Mints a real RFC 8037 `EdDSA` signed GitHub OIDC-format JWT (used by tests & trusted publisher CLI).
pub fn mint_oidc_jwt(issuer_seed: &[u8; 32], claims: &OidcClaims) -> Result<String, String> {
    let hdr = JwtHeader {
        alg: "EdDSA".to_string(),
        typ: "JWT".to_string(),
        kid: hex::encode(&ed25519_pubkey_from_seed(issuer_seed)[..8]),
    };
    let hdr_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&hdr).map_err(|e| e.to_string())?);
    let pay_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).map_err(|e| e.to_string())?);
    let signing_input = format!("{hdr_b64}.{pay_b64}");
    let sig = ed25519_sign_bytes(issuer_seed, signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig);
    Ok(format!("{signing_input}.{sig_b64}"))
}

/// Verifies a GitHub Actions OIDC JWT token fail-closed (signature, alg, issuer, audience, exp, repo binding).
pub fn verify_github_oidc_jwt(
    token: &str,
    policy: &OidcTrustPolicy,
    package_name: &str,
    now_unix: u64,
) -> Result<OidcClaims, String> {
    let parts: Vec<&str> = token.trim().split('.').collect();
    if parts.len() != 3 {
        return Err("malformed OIDC JWT: expected 3 dot-separated segments".into());
    }
    let hdr_bytes = URL_SAFE_NO_PAD
        .decode(parts[0])
        .map_err(|e| format!("invalid OIDC header base64url: {e}"))?;
    let hdr: JwtHeader = serde_json::from_slice(&hdr_bytes)
        .map_err(|e| format!("invalid OIDC header JSON: {e}"))?;
    if hdr.alg != "EdDSA" {
        return Err(format!("unsupported OIDC JWT alg `{}` (only EdDSA accepted)", hdr.alg));
    }
    let sig_bytes = URL_SAFE_NO_PAD
        .decode(parts[2])
        .map_err(|e| format!("invalid OIDC signature base64url: {e}"))?;
    if sig_bytes.len() != 64 {
        return Err(format!("invalid OIDC signature length: {}", sig_bytes.len()));
    }
    let mut sig = [0u8; 64];
    sig.copy_from_slice(&sig_bytes);
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    if !ed25519_verify_bytes(&policy.issuer_pubkey, signing_input.as_bytes(), &sig) {
        return Err("OIDC JWT Ed25519 signature verification failed".into());
    }
    let pay_bytes = URL_SAFE_NO_PAD
        .decode(parts[1])
        .map_err(|e| format!("invalid OIDC payload base64url: {e}"))?;
    let claims: OidcClaims = serde_json::from_slice(&pay_bytes)
        .map_err(|e| format!("invalid OIDC claims JSON: {e}"))?;
    if claims.iss != policy.expected_issuer {
        return Err(format!("OIDC issuer mismatch: got `{}`, expected `{}`", claims.iss, policy.expected_issuer));
    }
    if claims.aud != policy.expected_audience {
        return Err(format!("OIDC audience mismatch: got `{}`, expected `{}`", claims.aud, policy.expected_audience));
    }
    if claims.exp <= now_unix {
        return Err(format!("OIDC token expired (exp={} <= now={})", claims.exp, now_unix));
    }
    if claims.iat > now_unix.saturating_add(60) {
        return Err(format!("OIDC token issued in the future (iat={} > now={})", claims.iat, now_unix));
    }
    if claims.repository.is_empty() || !claims.repository.contains('/') || claims.workflow_ref.is_empty() {
        return Err("OIDC token missing valid `repository` or `workflow_ref`".into());
    }
    if let Some(expected_repo) = policy.trusted_repos.get(package_name) {
        if &claims.repository != expected_repo {
            return Err(format!(
                "OIDC repository `{}` is not authorized to publish `{}` (expected `{}`)",
                claims.repository, package_name, expected_repo
            ));
        }
    }
    Ok(claims)
}
