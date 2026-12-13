// SPDX-License-Identifier: Apache-2.0
//! Canonical `vuro:hitl-signed-receipt@0.3.0` Asymmetric Conformance Library.
//!
//! Implements the exact WIT contract in `platform/open_idls/specs/v0_3/HitlSignedReceipt.wit`
//! and verifies all 8 deterministic cryptographic test vectors in
//! `docs/open_seams/wit_v0_3_parity.json`:
//! - `ed25519`  (ordinal 0, RFC 8032 via `ed25519-dalek` `verify_strict`, canonical `S < L`)
//! - `es256-se` (ordinal 1, NIST P-256 ECDSA-SHA256 IEEE P1363 via `p256`, enforcing low-S `s <= n/2`
//!   and rejecting mathematically valid high-S twins as `VerifyError::MalleableHighSSignature`)
//! - Domain separation tag `"vuro.hitl.receipt.v3\0"` (21 bytes)
//! - Strictly asymmetric only (`SYMMETRIC_MAC_ALLOWED = false`)
//! - Atomic single-use nonce + proposal-id replay protection (`Mutex`)

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use ed25519_dalek::{Signature as EdSignature, Signer as EdSigner, SigningKey as EdSigningKey, VerifyingKey as EdVerifyingKey};
use hmac::{Hmac, Mac};
use p256::ecdsa::signature::Verifier as P256Verifier;
use p256::ecdsa::{Signature as P256Signature, SigningKey as P256SigningKey, VerifyingKey as P256VerifyingKey};
use p256::EncodedPoint;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub const HITL_V3_DOMAIN_TAG: &[u8; 21] = b"vuro.hitl.receipt.v3\0";
pub const HITL_V3_WIT_EXPECTED_SHA256: &str =
    "61b4f4d5e209b29bf249125c1d102a93c7142761a78016845a3b3a5ed4d748e9";
pub const SYMMETRIC_MAC_ALLOWED: bool = false;
pub const NONCE_MIN_BYTES: usize = 16;
pub const NONCE_MAX_BYTES: usize = 64;
pub const DEFAULT_MAX_CLOCK_SKEW_MS: u64 = 30_000;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SignatureAlg {
    Ed25519 = 0,
    Es256Se = 1,
}

impl SignatureAlg {
    pub fn ordinal(self) -> u8 {
        self as u8
    }

    pub fn from_ordinal(ord: u8) -> Result<Self, VerifyError> {
        match ord {
            0 => Ok(Self::Ed25519),
            1 => Ok(Self::Es256Se),
            _ => Err(VerifyError::UnsupportedAlgorithm),
        }
    }

    pub fn wit_name(self) -> &'static str {
        match self {
            Self::Ed25519 => "ed25519",
            Self::Es256Se => "es256-se",
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AuthenticatorKind {
    HardwareSecurityKey = 0,
    PlatformBiometric = 1,
    SecureEnclavePin = 2,
    ThresholdCosigner = 3,
}

impl AuthenticatorKind {
    pub fn ordinal(self) -> u8 {
        self as u8
    }

    pub fn from_wit_name(s: &str) -> Result<Self, VerifyError> {
        match s {
            "hardware-security-key" => Ok(Self::HardwareSecurityKey),
            "platform-biometric" => Ok(Self::PlatformBiometric),
            "secure-enclave-pin" => Ok(Self::SecureEnclavePin),
            "threshold-cosigner" => Ok(Self::ThresholdCosigner),
            _ => Err(VerifyError::InvalidFrame),
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RiskTier {
    Low = 0,
    Elevated = 1,
    Critical = 2,
    Irreversible = 3,
}

impl RiskTier {
    pub fn ordinal(self) -> u8 {
        self as u8
    }

    pub fn from_wit_name(s: &str) -> Result<Self, VerifyError> {
        match s {
            "low" => Ok(Self::Low),
            "elevated" => Ok(Self::Elevated),
            "critical" => Ok(Self::Critical),
            "irreversible" => Ok(Self::Irreversible),
            _ => Err(VerifyError::InvalidFrame),
        }
    }
}

/// Exact 10-variant `verify-error` enum from `vuro:hitl-signed-receipt@0.3.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VerifyError {
    InvalidFrame,
    UnsupportedAlgorithm,
    UntrustedSigner,
    AuthenticatorInsufficient,
    ExpiredReceipt,
    ClockSkewFuture,
    NonceReplayed,
    PayloadSha256Mismatch,
    InvalidSignature,
    MalleableHighSSignature,
}

impl VerifyError {
    pub fn wit_code(self) -> &'static str {
        match self {
            Self::InvalidFrame => "invalid-frame",
            Self::UnsupportedAlgorithm => "unsupported-algorithm",
            Self::UntrustedSigner => "untrusted-signer",
            Self::AuthenticatorInsufficient => "authenticator-insufficient",
            Self::ExpiredReceipt => "expired-receipt",
            Self::ClockSkewFuture => "clock-skew-future",
            Self::NonceReplayed => "nonce-replayed",
            Self::PayloadSha256Mismatch => "payload-sha256-mismatch",
            Self::InvalidSignature => "invalid-signature",
            Self::MalleableHighSSignature => "malleable-high-s-signature",
        }
    }
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.wit_code())
    }
}

impl std::error::Error for VerifyError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitlProposal {
    pub proposal_id: String,
    pub capability_scope: String,
    pub action_summary: String,
    pub risk: RiskTier,
    pub payload_sha256: Vec<u8>,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Algorithm-tagged asymmetric HITL approval receipt (`vuro:hitl-signed-receipt@0.3.0`).
/// Stores raw `alg_ordinal: u8` on the wire frame so unknown/symmetric ordinals (e.g. `2`)
/// are cleanly decoded and deterministically rejected with `VerifyError::UnsupportedAlgorithm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitlSignedReceipt {
    pub alg_ordinal: u8,
    pub proposal: HitlProposal,
    pub authenticator: AuthenticatorKind,
    pub signer_pubkey: Vec<u8>,
    pub nonce: Vec<u8>,
    pub signed_at_ms: u64,
    pub signature: Vec<u8>,
}

/// Build the canonical `vuro.hitl.receipt.v3\0` binary signing preimage (little-endian fixed widths,
/// u32-LE length prefixes) per `HitlSignedReceipt.wit` and `wit_v0_3_parity.json`.
pub fn build_v3_preimage(receipt: &HitlSignedReceipt) -> Vec<u8> {
    fn push_bytes(out: &mut Vec<u8>, b: &[u8]) {
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(b);
    }
    let p = &receipt.proposal;
    let mut out = Vec::with_capacity(
        HITL_V3_DOMAIN_TAG.len()
            + 64
            + p.proposal_id.len()
            + p.capability_scope.len()
            + p.action_summary.len()
            + p.payload_sha256.len()
            + receipt.signer_pubkey.len()
            + receipt.nonce.len(),
    );
    out.extend_from_slice(HITL_V3_DOMAIN_TAG);
    out.push(receipt.alg_ordinal);
    push_bytes(&mut out, p.proposal_id.as_bytes());
    push_bytes(&mut out, p.capability_scope.as_bytes());
    push_bytes(&mut out, p.action_summary.as_bytes());
    out.push(p.risk.ordinal());
    push_bytes(&mut out, &p.payload_sha256);
    out.extend_from_slice(&p.issued_at_ms.to_le_bytes());
    out.extend_from_slice(&p.expires_at_ms.to_le_bytes());
    out.push(receipt.authenticator.ordinal());
    push_bytes(&mut out, &receipt.signer_pubkey);
    push_bytes(&mut out, &receipt.nonce);
    out.extend_from_slice(&receipt.signed_at_ms.to_le_bytes());
    out
}

/// Verify an RFC 8032 Ed25519 signature strictly (`S < L`, non-malleable point decoding).
pub fn verify_ed25519_strict(pubkey: &[u8], preimage: &[u8], sig: &[u8]) -> Result<(), VerifyError> {
    let pk_arr: [u8; 32] = pubkey.try_into().map_err(|_| VerifyError::InvalidSignature)?;
    let sig_arr: [u8; 64] = sig.try_into().map_err(|_| VerifyError::InvalidSignature)?;
    let vk = EdVerifyingKey::from_bytes(&pk_arr).map_err(|_| VerifyError::InvalidSignature)?;
    let ed_sig = EdSignature::from_bytes(&sig_arr);
    vk.verify_strict(preimage, &ed_sig)
        .map_err(|_| VerifyError::InvalidSignature)
}

/// Verify an `es256-se` NIST P-256 ECDSA-SHA256 IEEE P1363 `(r || s)` signature with strict
/// low-S enforcement (`s <= n/2`), rejecting mathematically valid high-S twins specifically with
/// `VerifyError::MalleableHighSSignature`.
pub fn verify_es256_se_low_s(pubkey: &[u8], preimage: &[u8], sig: &[u8]) -> Result<(), VerifyError> {
    if pubkey.len() != 65 || pubkey[0] != 0x04 || sig.len() != 64 {
        return Err(VerifyError::InvalidSignature);
    }
    let pt = EncodedPoint::from_bytes(pubkey).map_err(|_| VerifyError::InvalidSignature)?;
    if pt.is_compressed() || pt.len() != 65 {
        return Err(VerifyError::InvalidSignature);
    }
    let vk = P256VerifyingKey::from_encoded_point(&pt).map_err(|_| VerifyError::InvalidSignature)?;
    let raw_sig = P256Signature::from_slice(sig).map_err(|_| VerifyError::InvalidSignature)?;

    // `normalize_s()` returns `Some(low_sig)` iff `s > n/2` (high-S).
    if let Some(low_sig) = raw_sig.normalize_s() {
        if vk.verify(preimage, &low_sig).is_ok() {
            return Err(VerifyError::MalleableHighSSignature);
        }
        return Err(VerifyError::InvalidSignature);
    }
    vk.verify(preimage, &raw_sig)
        .map_err(|_| VerifyError::InvalidSignature)
}

/// Sign a proposal using an RFC 8032 Ed25519 32-byte seed and emit a canonical `HitlSignedReceipt`.
pub fn sign_ed25519_receipt(
    secret_seed: &[u8; 32],
    proposal: HitlProposal,
    authenticator: AuthenticatorKind,
    nonce: Vec<u8>,
    signed_at_ms: u64,
) -> HitlSignedReceipt {
    let sk = EdSigningKey::from_bytes(secret_seed);
    let pk = sk.verifying_key().to_bytes().to_vec();
    let mut receipt = HitlSignedReceipt {
        alg_ordinal: SignatureAlg::Ed25519.ordinal(),
        proposal,
        authenticator,
        signer_pubkey: pk,
        nonce,
        signed_at_ms,
        signature: Vec::new(),
    };
    let pre = build_v3_preimage(&receipt);
    let sig: EdSignature = sk.sign(&pre);
    receipt.signature = sig.to_bytes().to_vec();
    receipt
}

/// Sign a proposal using a NIST P-256 32-byte secret scalar (RFC 6979 deterministic ECDSA-SHA256)
/// normalized to canonical low-S IEEE P1363 `(r || s)`.
pub fn sign_es256_se_receipt(
    secret_scalar: &[u8; 32],
    proposal: HitlProposal,
    authenticator: AuthenticatorKind,
    nonce: Vec<u8>,
    signed_at_ms: u64,
) -> Result<HitlSignedReceipt, VerifyError> {
    let sk = P256SigningKey::from_slice(secret_scalar).map_err(|_| VerifyError::InvalidFrame)?;
    let pk = sk.verifying_key().to_encoded_point(false).as_bytes().to_vec();
    let mut receipt = HitlSignedReceipt {
        alg_ordinal: SignatureAlg::Es256Se.ordinal(),
        proposal,
        authenticator,
        signer_pubkey: pk,
        nonce,
        signed_at_ms,
        signature: Vec::new(),
    };
    let pre = build_v3_preimage(&receipt);
    let raw_sig: P256Signature = sk.sign(&pre);
    let low_sig = raw_sig.normalize_s().unwrap_or(raw_sig);
    receipt.signature = low_sig.to_bytes().to_vec();
    Ok(receipt)
}

#[derive(Debug, Clone)]
pub struct HitlVerifierPolicy {
    pub max_clock_skew_ms: u64,
    /// Optional trusted signer allowlist `(SignatureAlg, signer_pubkey)`. Empty = allow any valid key.
    pub trusted_signers: HashSet<(SignatureAlg, Vec<u8>)>,
    /// Enforce monotonic authenticator assurance for `RiskTier::Irreversible`.
    pub enforce_risk_assurance: bool,
}

impl Default for HitlVerifierPolicy {
    fn default() -> Self {
        Self {
            max_clock_skew_ms: DEFAULT_MAX_CLOCK_SKEW_MS,
            trusted_signers: HashSet::new(),
            enforce_risk_assurance: true,
        }
    }
}

impl HitlVerifierPolicy {
    pub fn with_trusted_signer(mut self, alg: SignatureAlg, pubkey: Vec<u8>) -> Self {
        self.trusted_signers.insert((alg, pubkey));
        self
    }

    fn authenticator_sufficient(&self, risk: RiskTier, auth: AuthenticatorKind) -> bool {
        if !self.enforce_risk_assurance {
            return true;
        }
        match risk {
            RiskTier::Low | RiskTier::Elevated | RiskTier::Critical => true,
            RiskTier::Irreversible => matches!(
                auth,
                AuthenticatorKind::HardwareSecurityKey | AuthenticatorKind::ThresholdCosigner
            ),
        }
    }
}

#[derive(Default)]
struct ReplayStore {
    consumed_nonces: HashSet<(u8, Vec<u8>, Vec<u8>)>,
    consumed_proposals: HashSet<String>,
}

/// Stateful, thread-safe `vuro:hitl-signed-receipt@0.3.0` verifier with atomic replay protection.
pub struct HitlV03Verifier {
    policy: HitlVerifierPolicy,
    replay: Mutex<ReplayStore>,
}

impl HitlV03Verifier {
    pub fn new(policy: HitlVerifierPolicy) -> Self {
        Self { policy, replay: Mutex::new(ReplayStore::default()) }
    }

    pub fn consumed_count(&self) -> usize {
        self.replay.lock().expect("replay mutex").consumed_nonces.len()
    }

    /// Verify asymmetric authenticity, low-S canonicality, payload binding, trust & authenticator
    /// assurance, expiry, bounded clock skew, and atomically record single-use replay keys.
    pub fn verify_and_consume(
        &self,
        receipt: &HitlSignedReceipt,
        expected_payload_sha256: &[u8],
        now_unix_ms: u64,
    ) -> Result<HitlProposal, VerifyError> {
        let p = &receipt.proposal;

        // 1. Frame syntax validation.
        if p.proposal_id.is_empty()
            || p.capability_scope.is_empty()
            || p.action_summary.is_empty()
            || p.payload_sha256.len() != 32
            || expected_payload_sha256.len() != 32
            || receipt.nonce.len() < NONCE_MIN_BYTES
            || receipt.nonce.len() > NONCE_MAX_BYTES
            || p.issued_at_ms > p.expires_at_ms
        {
            return Err(VerifyError::InvalidFrame);
        }

        // 2. Algorithm discrimination (strictly asymmetric: ed25519=0, es256-se=1; 0 symmetric MAC).
        let alg = SignatureAlg::from_ordinal(receipt.alg_ordinal)?;

        // 3. Trusted signer allowlist & authenticator assurance tier.
        if !self.policy.trusted_signers.is_empty()
            && !self.policy.trusted_signers.contains(&(alg, receipt.signer_pubkey.clone()))
        {
            return Err(VerifyError::UntrustedSigner);
        }
        if !self.policy.authenticator_sufficient(p.risk, receipt.authenticator) {
            return Err(VerifyError::AuthenticatorInsufficient);
        }

        // 4. Payload SHA-256 binding (constant-time comparison).
        if !ct_eq_slice(&p.payload_sha256, expected_payload_sha256) {
            return Err(VerifyError::PayloadSha256Mismatch);
        }

        // 5. Canonical v3 preimage & audited asymmetric cryptographic verification.
        let preimage = build_v3_preimage(receipt);
        match alg {
            SignatureAlg::Ed25519 => verify_ed25519_strict(&receipt.signer_pubkey, &preimage, &receipt.signature)?,
            SignatureAlg::Es256Se => verify_es256_se_low_s(&receipt.signer_pubkey, &preimage, &receipt.signature)?,
        }

        // 6. Expiry & bounded future clock skew enforcement.
        if now_unix_ms > p.expires_at_ms {
            return Err(VerifyError::ExpiredReceipt);
        }
        if receipt.signed_at_ms > now_unix_ms.saturating_add(self.policy.max_clock_skew_ms) {
            return Err(VerifyError::ClockSkewFuture);
        }

        // 7. Atomic single-use replay check & commit on `(alg, signer_pubkey, nonce)` + `proposal_id`.
        let nonce_key = (receipt.alg_ordinal, receipt.signer_pubkey.clone(), receipt.nonce.clone());
        let mut store = self.replay.lock().expect("replay mutex poisoned");
        if store.consumed_nonces.contains(&nonce_key) || store.consumed_proposals.contains(&p.proposal_id) {
            return Err(VerifyError::NonceReplayed);
        }
        store.consumed_nonces.insert(nonce_key);
        store.consumed_proposals.insert(p.proposal_id.clone());

        Ok(p.clone())
    }
}

// ---------------------------------------------------------------------------
// `docs/open_seams/wit_v0_3_parity.json` Golden Vector Loader & Verifier
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct WitParityDocument {
    pub schema: String,
    pub canonical_spec: CanonicalSpecMeta,
    pub wire_contract: WireContractMeta,
    pub test_vectors: Vec<ParityTestVector>,
}

#[derive(Debug, Deserialize)]
pub struct CanonicalSpecMeta {
    pub package: String,
    pub path: String,
    pub sha256: String,
    pub byte_len: usize,
}

#[derive(Debug, Deserialize)]
pub struct WireContractMeta {
    pub symmetric_mac_allowed: bool,
    pub domain_tag_hex: String,
    pub domain_tag_bytes: usize,
}

#[derive(Debug, Deserialize)]
pub struct ParityProposalJson {
    pub proposal_id: String,
    pub capability_scope: String,
    pub action_summary: String,
    pub risk: String,
    pub payload_ascii: String,
    pub payload_sha256_hex: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Deserialize)]
pub struct ParityTestVector {
    pub id: String,
    pub category: String,
    pub alg: String,
    pub alg_ordinal: u8,
    #[serde(default)]
    pub symmetric_mac_rejected: bool,
    #[serde(default)]
    pub test_private_key_hex: Option<String>,
    pub signer_pubkey_hex: String,
    pub proposal: ParityProposalJson,
    pub authenticator: String,
    pub nonce_hex: String,
    pub signed_at_ms: u64,
    pub verify_now_ms: u64,
    pub preimage_hex: String,
    pub signature_hex: String,
    pub expected_result: String,
    pub expected_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParitySuiteReport {
    pub wit_sha256: String,
    pub vectors_total: usize,
    pub vectors_passed: usize,
    pub valid_vectors: usize,
    pub negative_vectors: usize,
    pub deterministic_resign_matches: usize,
    pub replay_checks_passed: usize,
}

/// Load `docs/open_seams/wit_v0_3_parity.json` from `repo_root` and strictly verify the canonical
/// WIT SHA-256, all 8+ deterministic vectors, deterministic re-signing, and atomic replay defense.
pub fn verify_wit_v03_parity_suite(repo_root: &Path) -> Result<ParitySuiteReport, String> {
    let parity_path = repo_root.join("docs/open_seams/wit_v0_3_parity.json");
    let raw = fs::read_to_string(&parity_path)
        .map_err(|e| format!("failed reading {}: {}", parity_path.display(), e))?;
    let doc: WitParityDocument =
        serde_json::from_str(&raw).map_err(|e| format!("invalid parity JSON: {}", e))?;

    if doc.schema != "vuro.hitl_wit_v0_3_parity.v1" {
        return Err(format!("unexpected parity schema: {}", doc.schema));
    }
    if doc.wire_contract.symmetric_mac_allowed {
        return Err("wire_contract.symmetric_mac_allowed must be false".into());
    }
    if from_hex(&doc.wire_contract.domain_tag_hex)? != HITL_V3_DOMAIN_TAG {
        return Err("wire_contract domain_tag_hex mismatch".into());
    }

    let wit_path = repo_root.join(&doc.canonical_spec.path);
    let wit_bytes = fs::read(&wit_path).map_err(|e| format!("missing canonical WIT {}: {}", wit_path.display(), e))?;
    let wit_sha = to_hex(&Sha256::digest(&wit_bytes));
    if wit_sha != HITL_V3_WIT_EXPECTED_SHA256 || wit_sha != doc.canonical_spec.sha256 || wit_bytes.len() != doc.canonical_spec.byte_len {
        return Err(format!("canonical WIT@0.3.0 integrity mismatch: sha={}", wit_sha));
    }

    if doc.test_vectors.len() < 8 {
        return Err(format!("expected >= 8 parity vectors, found {}", doc.test_vectors.len()));
    }

    let mut valid_vectors = 0usize;
    let mut negative_vectors = 0usize;
    let mut deterministic_resign_matches = 0usize;
    let mut replay_checks_passed = 0usize;

    for v in &doc.test_vectors {
        let payload_sha = from_hex(&v.proposal.payload_sha256_hex)?;
        let computed_payload_sha = Sha256::digest(v.proposal.payload_ascii.as_bytes());
        if payload_sha.as_slice() != &computed_payload_sha[..] {
            return Err(format!("vector {}: payload SHA-256 mismatch", v.id));
        }

        let receipt = HitlSignedReceipt {
            alg_ordinal: v.alg_ordinal,
            proposal: HitlProposal {
                proposal_id: v.proposal.proposal_id.clone(),
                capability_scope: v.proposal.capability_scope.clone(),
                action_summary: v.proposal.action_summary.clone(),
                risk: RiskTier::from_wit_name(&v.proposal.risk)
                    .map_err(|e| format!("vector {}: bad risk {}", v.id, e))?,
                payload_sha256: payload_sha.clone(),
                issued_at_ms: v.proposal.issued_at_ms,
                expires_at_ms: v.proposal.expires_at_ms,
            },
            authenticator: AuthenticatorKind::from_wit_name(&v.authenticator)
                .map_err(|e| format!("vector {}: bad authenticator {}", v.id, e))?,
            signer_pubkey: from_hex(&v.signer_pubkey_hex)?,
            nonce: from_hex(&v.nonce_hex)?,
            signed_at_ms: v.signed_at_ms,
            signature: from_hex(&v.signature_hex)?,
        };

        let pre = build_v3_preimage(&receipt);
        if to_hex(&pre) != v.preimage_hex {
            return Err(format!("vector {}: canonical preimage hex mismatch", v.id));
        }

        // For the forged symmetric MAC vector, confirm the HMAC-SHA256 tag is genuinely valid
        // BEFORE verifying that our verifier unconditionally rejects it as UnsupportedAlgorithm.
        if v.symmetric_mac_rejected {
            let mut mac = <HmacSha256 as Mac>::new_from_slice(&receipt.signer_pubkey)
                .map_err(|e| format!("vector {}: hmac init {}", v.id, e))?;
            mac.update(&pre);
            let tag = mac.finalize().into_bytes();
            if &tag[..] != receipt.signature.as_slice() {
                return Err(format!("vector {}: forged HMAC tag did not verify before rejection", v.id));
            }
        }

        let verifier = HitlV03Verifier::new(HitlVerifierPolicy::default());
        let outcome = verifier.verify_and_consume(&receipt, &payload_sha, v.verify_now_ms);

        match (v.expected_result.as_str(), v.expected_error.as_deref(), outcome) {
            ("ok", None, Ok(accepted)) => {
                if accepted.proposal_id != v.proposal.proposal_id {
                    return Err(format!("vector {}: accepted proposal_id mismatch", v.id));
                }
                valid_vectors += 1;

                // Prove atomic replay defense rejects immediate reuse of the exact same receipt!
                match verifier.verify_and_consume(&receipt, &payload_sha, v.verify_now_ms) {
                    Err(VerifyError::NonceReplayed) => replay_checks_passed += 1,
                    other => {
                        return Err(format!(
                            "vector {}: expected NonceReplayed on second consume, got {:?}",
                            v.id, other
                        ));
                    }
                }

                // If the vector supplies a deterministic test private key, verify byte-exact re-signing!
                if let Some(ref sk_hex) = v.test_private_key_hex {
                    let sk_bytes = from_hex(sk_hex)?;
                    let sk32: [u8; 32] = sk_bytes
                        .try_into()
                        .map_err(|_| format!("vector {}: private key not 32 bytes", v.id))?;
                    let resigned = match SignatureAlg::from_ordinal(v.alg_ordinal).unwrap() {
                        SignatureAlg::Ed25519 => sign_ed25519_receipt(
                            &sk32,
                            receipt.proposal.clone(),
                            receipt.authenticator,
                            receipt.nonce.clone(),
                            receipt.signed_at_ms,
                        ),
                        SignatureAlg::Es256Se => sign_es256_se_receipt(
                            &sk32,
                            receipt.proposal.clone(),
                            receipt.authenticator,
                            receipt.nonce.clone(),
                            receipt.signed_at_ms,
                        )
                        .map_err(|e| format!("vector {}: es256 resign failed: {}", v.id, e))?,
                    };
                    if resigned.signer_pubkey != receipt.signer_pubkey || resigned.signature != receipt.signature {
                        return Err(format!(
                            "vector {}: deterministic re-sign mismatch (got sig {})",
                            v.id,
                            to_hex(&resigned.signature)
                        ));
                    }
                    deterministic_resign_matches += 1;
                }
            }
            ("err", Some(exp_code), Err(actual_err)) => {
                if actual_err.wit_code() != exp_code {
                    return Err(format!(
                        "vector {}: expected error `{}`, got `{}`",
                        v.id,
                        exp_code,
                        actual_err.wit_code()
                    ));
                }
                negative_vectors += 1;
            }
            (exp_r, exp_e, actual) => {
                return Err(format!(
                    "vector {}: expected ({}, {:?}), got {:?}",
                    v.id, exp_r, exp_e, actual
                ));
            }
        }
    }

    Ok(ParitySuiteReport {
        wit_sha256: wit_sha,
        vectors_total: doc.test_vectors.len(),
        vectors_passed: valid_vectors + negative_vectors,
        valid_vectors,
        negative_vectors,
        deterministic_resign_matches,
        replay_checks_passed,
    })
}

pub fn from_hex(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 2 != 0 {
        return Err(format!("odd-length hex string ({})", hex.len()));
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for i in (0..bytes.len()).step_by(2) {
        let hi = hex_nibble(bytes[i])?;
        let lo = hex_nibble(bytes[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("invalid hex byte 0x{:02x}", b)),
    }
}

pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xF) as usize] as char);
    }
    s
}

fn ct_eq_slice(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
