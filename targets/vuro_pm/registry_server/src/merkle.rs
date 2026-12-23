// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Append-only RFC 6962 / RFC 9162 Merkle Transparency Log with O(log N) inclusion proofs,
//! consistency proofs, Ed25519-signed checkpoints, and crash-safe disk persistence.

use crate::crypto::{
    canonical_checkpoint_message, decode_hex_exact, ed25519_pubkey_from_seed, ed25519_sign_bytes,
    ed25519_verify_bytes, sha256_bytes,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

pub const LEAF_DOMAIN: &[u8] = b"vuro.pm.log.leaf.v2\0";

/// RFC 6962 leaf hash: `SHA-256(0x00 || raw_leaf)`.
pub fn rfc6962_leaf_hash(raw_leaf: &[u8]) -> [u8; 32] {
    let mut buf = Vec::with_capacity(1 + raw_leaf.len());
    buf.push(0x00);
    buf.extend_from_slice(raw_leaf);
    sha256_bytes(&buf)
}

/// RFC 6962 interior node hash: `SHA-256(0x01 || left || right)`.
pub fn rfc6962_node_hash(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut buf = [0u8; 65];
    buf[0] = 0x01;
    buf[1..33].copy_from_slice(left);
    buf[33..65].copy_from_slice(right);
    sha256_bytes(&buf)
}

#[inline]
fn largest_pow2_lt(n: usize) -> usize {
    debug_assert!(n >= 2);
    1usize << (usize::BITS - 1 - (n - 1).leading_zeros())
}

/// RFC 6962 Merkle Tree Hash (MTH) over pre-hashed leaves.
pub fn rfc6962_tree_hash(leaf_hashes: &[[u8; 32]]) -> [u8; 32] {
    match leaf_hashes.len() {
        0 => sha256_bytes(&[]),
        1 => leaf_hashes[0],
        n => {
            let k = largest_pow2_lt(n);
            rfc6962_node_hash(
                &rfc6962_tree_hash(&leaf_hashes[..k]),
                &rfc6962_tree_hash(&leaf_hashes[k..]),
            )
        }
    }
}

fn build_audit_path(leaf_hashes: &[[u8; 32]], index: usize) -> Vec<[u8; 32]> {
    let n = leaf_hashes.len();
    if n <= 1 {
        return Vec::new();
    }
    let k = largest_pow2_lt(n);
    if index < k {
        let mut path = build_audit_path(&leaf_hashes[..k], index);
        path.push(rfc6962_tree_hash(&leaf_hashes[k..]));
        path
    } else {
        let mut path = build_audit_path(&leaf_hashes[k..], index - k);
        path.push(rfc6962_tree_hash(&leaf_hashes[..k]));
        path
    }
}

fn build_subproof(m: usize, leaf_hashes: &[[u8; 32]], start_from_old: bool) -> Vec<[u8; 32]> {
    let n = leaf_hashes.len();
    if m == n {
        return if start_from_old {
            Vec::new()
        } else {
            vec![rfc6962_tree_hash(leaf_hashes)]
        };
    }
    let k = largest_pow2_lt(n);
    if m <= k {
        let mut proof = build_subproof(m, &leaf_hashes[..k], start_from_old);
        proof.push(rfc6962_tree_hash(&leaf_hashes[k..]));
        proof
    } else {
        let mut proof = build_subproof(m - k, &leaf_hashes[k..], false);
        proof.push(rfc6962_tree_hash(&leaf_hashes[..k]));
        proof
    }
}

/// Wire-serializable RFC 6962 `O(log N)` inclusion proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InclusionProof {
    pub leaf_index: u64,
    pub tree_size: u64,
    pub audit_path: Vec<String>,
}

/// Wire-serializable RFC 6962 `O(log N)` append-only consistency proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsistencyProof {
    pub first_size: u64,
    pub second_size: u64,
    pub path: Vec<String>,
}

/// Ed25519-signed transparency log checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedCheckpoint {
    pub origin: String,
    pub seq: u64,
    pub tree_size: u64,
    pub root_hash: String,
    pub registry_pubkey: String,
    pub signature: String,
}

/// Verifies an RFC 6962 inclusion proof against `expected_root_hex`.
pub fn verify_inclusion_proof(
    raw_leaf: &[u8],
    proof: &InclusionProof,
    expected_root_hex: &str,
) -> bool {
    let Ok(expected_root) = decode_hex_exact::<32>(expected_root_hex) else {
        return false;
    };
    if proof.tree_size == 0 || proof.leaf_index >= proof.tree_size {
        return false;
    }
    let mut fn_idx = proof.leaf_index;
    let mut sn = proof.tree_size - 1;
    let mut acc = rfc6962_leaf_hash(raw_leaf);
    for sib_hex in &proof.audit_path {
        let Ok(sibling) = decode_hex_exact::<32>(sib_hex) else {
            return false;
        };
        if sn == 0 {
            return false;
        }
        if (fn_idx & 1) == 1 || fn_idx == sn {
            acc = rfc6962_node_hash(&sibling, &acc);
            while fn_idx != 0 && (fn_idx & 1) == 0 {
                fn_idx >>= 1;
                sn >>= 1;
            }
        } else {
            acc = rfc6962_node_hash(&acc, &sibling);
        }
        fn_idx >>= 1;
        sn >>= 1;
    }
    sn == 0 && acc == expected_root
}

/// Verifies an RFC 6962 consistency proof linking two tree roots.
pub fn verify_consistency_proof(
    first_root_hex: &str,
    second_root_hex: &str,
    proof: &ConsistencyProof,
) -> bool {
    let Ok(first_hash) = decode_hex_exact::<32>(first_root_hex) else {
        return false;
    };
    let Ok(second_hash) = decode_hex_exact::<32>(second_root_hex) else {
        return false;
    };
    let (first, second) = (proof.first_size, proof.second_size);
    if first == 0 {
        let empty = sha256_bytes(&[]);
        return proof.path.is_empty()
            && first_hash == empty
            && (second > 0 || second_hash == empty);
    }
    if first == second {
        return proof.path.is_empty() && first_hash == second_hash;
    }
    if first > second || proof.path.is_empty() {
        return false;
    }
    let mut decoded_path = Vec::with_capacity(proof.path.len());
    for h in &proof.path {
        let Ok(b) = decode_hex_exact::<32>(h) else {
            return false;
        };
        decoded_path.push(b);
    }
    let mut nodes = Vec::with_capacity(decoded_path.len() + 1);
    if first.is_power_of_two() {
        nodes.push(first_hash);
    }
    nodes.extend_from_slice(&decoded_path);
    let (mut fn_idx, mut sn) = (first - 1, second - 1);
    while (fn_idx & 1) == 1 {
        fn_idx >>= 1;
        sn >>= 1;
    }
    let (mut fr, mut sr) = (nodes[0], nodes[0]);
    for c in &nodes[1..] {
        if sn == 0 {
            return false;
        }
        if (fn_idx & 1) == 1 || fn_idx == sn {
            fr = rfc6962_node_hash(c, &fr);
            sr = rfc6962_node_hash(c, &sr);
            while fn_idx != 0 && (fn_idx & 1) == 0 {
                fn_idx >>= 1;
                sn >>= 1;
            }
        } else {
            sr = rfc6962_node_hash(&sr, c);
        }
        fn_idx >>= 1;
        sn >>= 1;
    }
    sn == 0 && fr == first_hash && sr == second_hash
}

/// Verifies a `SignedCheckpoint` Ed25519 signature via `ed25519-dalek`.
pub fn verify_checkpoint(
    cp: &SignedCheckpoint,
    expected_pubkey_hex: Option<&str>,
) -> Result<(), String> {
    if cp.origin.is_empty() {
        return Err("checkpoint origin cannot be empty".into());
    }
    let pk = decode_hex_exact::<32>(&cp.registry_pubkey)?;
    if let Some(exp) = expected_pubkey_hex {
        let exp_pk = decode_hex_exact::<32>(exp)?;
        if pk != exp_pk {
            return Err("checkpoint registry public key mismatch".into());
        }
    }
    let root = decode_hex_exact::<32>(&cp.root_hash)?;
    let sig = decode_hex_exact::<64>(&cp.signature)?;
    let msg = canonical_checkpoint_message(&cp.origin, cp.seq, cp.tree_size, &root, &pk);
    if !ed25519_verify_bytes(&pk, &msg, &sig) {
        return Err("checkpoint Ed25519 signature invalid".into());
    }
    Ok(())
}

/// Structured transparency log leaf payload serialized canonically before RFC 6962 hashing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLeafPayload {
    pub kind: String,
    pub seq: u64,
    pub package: String,
    pub version: String,
    pub blake3: String,
    pub sha256: String,
    pub publisher_pubkey: String,
    pub reason: String,
}

impl LogLeafPayload {
    pub fn encode_canonical(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(LEAF_DOMAIN);
        let json = serde_json::to_vec(self).unwrap_or_default();
        out.extend_from_slice(&json);
        out
    }
}

/// Append-only Merkle transparency log with JSONL disk durability.
#[derive(Debug, Clone)]
pub struct TransparencyLog {
    origin: String,
    signing_seed: [u8; 32],
    registry_pubkey: [u8; 32],
    raw_leaves: Vec<Vec<u8>>,
    leaf_hashes: Vec<[u8; 32]>,
    checkpoint: SignedCheckpoint,
}

impl TransparencyLog {
    pub fn new(origin: impl Into<String>, signing_seed: [u8; 32]) -> Self {
        let origin = origin.into();
        let registry_pubkey = ed25519_pubkey_from_seed(&signing_seed);
        let root = rfc6962_tree_hash(&[]);
        let checkpoint = sign_checkpoint(&origin, 0, 0, &root, &signing_seed, &registry_pubkey);
        Self {
            origin,
            signing_seed,
            registry_pubkey,
            raw_leaves: Vec::new(),
            leaf_hashes: Vec::new(),
            checkpoint,
        }
    }

    pub fn load_or_create(
        wal_path: &Path,
        origin: impl Into<String>,
        signing_seed: [u8; 32],
    ) -> Result<Self, String> {
        let mut log = Self::new(origin, signing_seed);
        if wal_path.exists() {
            let content = fs::read_to_string(wal_path)
                .map_err(|e| format!("failed reading merkle log WAL: {e}"))?;
            for (idx, line) in content.lines().enumerate() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let raw = hex::decode(t)
                    .map_err(|e| format!("corrupt merkle WAL hex at line {}: {e}", idx + 1))?;
                log.leaf_hashes.push(rfc6962_leaf_hash(&raw));
                log.raw_leaves.push(raw);
            }
            let size = log.raw_leaves.len() as u64;
            let root = rfc6962_tree_hash(&log.leaf_hashes);
            log.checkpoint = sign_checkpoint(
                &log.origin,
                size,
                size,
                &root,
                &log.signing_seed,
                &log.registry_pubkey,
            );
        }
        Ok(log)
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn registry_pubkey_hex(&self) -> String {
        hex::encode(self.registry_pubkey)
    }

    pub fn len(&self) -> u64 {
        self.raw_leaves.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.raw_leaves.is_empty()
    }

    pub fn checkpoint(&self) -> &SignedCheckpoint {
        &self.checkpoint
    }

    pub fn raw_leaf(&self, index: u64) -> Option<&[u8]> {
        usize::try_from(index).ok().and_then(|i| self.raw_leaves.get(i)).map(Vec::as_slice)
    }

    pub fn append(&mut self, raw_leaf: Vec<u8>, wal_path: Option<&Path>) -> Result<(u64, SignedCheckpoint), String> {
        if let Some(p) = wal_path {
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir wal parent: {e}"))?;
            }
            let mut f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .map_err(|e| format!("open merkle WAL: {e}"))?;
            writeln!(f, "{}", hex::encode(&raw_leaf)).map_err(|e| format!("write merkle WAL: {e}"))?;
            f.flush().map_err(|e| format!("flush merkle WAL: {e}"))?;
        }
        let leaf_index = self.raw_leaves.len() as u64;
        self.leaf_hashes.push(rfc6962_leaf_hash(&raw_leaf));
        self.raw_leaves.push(raw_leaf);
        let size = self.raw_leaves.len() as u64;
        let root = rfc6962_tree_hash(&self.leaf_hashes);
        self.checkpoint = sign_checkpoint(
            &self.origin,
            size,
            size,
            &root,
            &self.signing_seed,
            &self.registry_pubkey,
        );
        Ok((leaf_index, self.checkpoint.clone()))
    }

    pub fn inclusion_proof(&self, leaf_index: u64) -> Option<InclusionProof> {
        let idx = usize::try_from(leaf_index).ok()?;
        if idx >= self.leaf_hashes.len() {
            return None;
        }
        let path = build_audit_path(&self.leaf_hashes, idx)
            .into_iter()
            .map(hex::encode)
            .collect();
        Some(InclusionProof {
            leaf_index,
            tree_size: self.leaf_hashes.len() as u64,
            audit_path: path,
        })
    }

    pub fn consistency_proof(&self, first_size: u64) -> Option<ConsistencyProof> {
        let m = usize::try_from(first_size).ok()?;
        let n = self.leaf_hashes.len();
        if m > n {
            return None;
        }
        let path = if m == 0 || m == n {
            Vec::new()
        } else {
            build_subproof(m, &self.leaf_hashes, true)
                .into_iter()
                .map(hex::encode)
                .collect()
        };
        Some(ConsistencyProof {
            first_size,
            second_size: n as u64,
            path,
        })
    }
}

fn sign_checkpoint(
    origin: &str,
    seq: u64,
    tree_size: u64,
    root: &[u8; 32],
    seed: &[u8; 32],
    pubkey: &[u8; 32],
) -> SignedCheckpoint {
    let msg = canonical_checkpoint_message(origin, seq, tree_size, root, pubkey);
    let sig = ed25519_sign_bytes(seed, &msg);
    SignedCheckpoint {
        origin: origin.to_string(),
        seq,
        tree_size,
        root_hash: hex::encode(root),
        registry_pubkey: hex::encode(pubkey),
        signature: hex::encode(sig),
    }
}
