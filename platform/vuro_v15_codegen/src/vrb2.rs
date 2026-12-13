// SPDX-License-Identifier: Apache-2.0
//! Real Executable `\0asm` `VRB2` Capability Envelope Packer & Verifier (Ring-0, 0 external deps).
//!
//! Permanently retires legacy `b"VMOD"` SHA-256 line-hash placeholders: every `VRB2` envelope
//! carries a canonical JSON capability manifest, a FIPS 180-4 SHA-256 integrity digest over
//! header + manifest + payload, and a real executable `\0asm\x01\x00\x00\x00` Wasm32 payload.

use std::fmt;
use vuro_v15_unified::diag::json_escape;
use vuro_v15_unified::{EffectKind, HirModule};
use crate::wasm32_emit::WasmArtifact;

pub const VRB2_MAGIC: [u8; 4] = *b"VRB2";
pub const LEGACY_VMOD_MAGIC: [u8; 4] = *b"VMOD";
pub const WASM_MAGIC_VERSION: [u8; 8] = *b"\0asm\x01\x00\x00\x00";
pub const VRB2_VERSION: u16 = 2;
pub const TARGET_ISA_WASM32_MVP: u8 = 1;
pub const VRB2_HEADER_LEN: usize = 56;

pub const CAP_PURE: u64 = 0;
pub const CAP_IO: u64 = 1 << 0;
pub const CAP_NAPI_EXPORT: u64 = 1 << 1;
pub const CAP_SHADER: u64 = 1 << 2;
pub const CAP_EXTERN_IMPORT: u64 = 1 << 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vrb2Error {
    LegacyVmodRetired,
    InvalidMagic([u8; 4]),
    UnsupportedVersion(u16),
    InvalidTargetIsa(u8),
    MalformedEnvelope(String),
    IntegrityMismatch,
    InvalidWasmPayload,
    InvalidManifest(String),
}

impl fmt::Display for Vrb2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LegacyVmodRetired => write!(f, "legacy `VMOD` format is permanently retired; use executable `VRB2`"),
            Self::InvalidMagic(m) => write!(f, "invalid VRB2 magic {:?}", m),
            Self::UnsupportedVersion(v) => write!(f, "unsupported VRB2 version {} (expected 2)", v),
            Self::InvalidTargetIsa(t) => write!(f, "invalid VRB2 target_isa {} (expected 1=wasm32_mvp)", t),
            Self::MalformedEnvelope(s) => write!(f, "malformed VRB2 envelope: {}", s),
            Self::IntegrityMismatch => write!(f, "VRB2 SHA-256 integrity verification failed"),
            Self::InvalidWasmPayload => write!(f, "VRB2 payload does not begin with executable \\0asm\\x01\\x00\\x00\\x00"),
            Self::InvalidManifest(s) => write!(f, "invalid VRB2 capability manifest: {}", s),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vrb2Verified {
    pub version: u16,
    pub target_isa: u8,
    pub capability_mask: u64,
    pub manifest_json: String,
    pub sha256_digest: [u8; 32],
    pub sha256_hex: String,
    pub wasm_bytes: Vec<u8>,
}

/// Derive exact static capability bitmask and label list from `HirModule`.
pub fn derive_capabilities(module: &HirModule) -> (u64, Vec<&'static str>) {
    let mut mask = CAP_PURE;
    let mut labels = Vec::new();
    let has_io = module.functions.iter().any(|f| f.effect == EffectKind::Io)
        || module.externs.iter().any(|e| e.effect == EffectKind::Io);
    if has_io { mask |= CAP_IO; labels.push("effect:io"); } else { labels.push("effect:pure"); }
    if module.functions.iter().any(|f| f.attrs.export.as_deref() == Some("napi")) {
        mask |= CAP_NAPI_EXPORT; labels.push("export:napi");
    }
    if module.functions.iter().any(|f| f.attrs.shader_workgroup.is_some()) {
        mask |= CAP_SHADER; labels.push("shader:wgsl");
    }
    if !module.externs.is_empty() {
        mask |= CAP_EXTERN_IMPORT; labels.push("extern:env");
    }
    (mask, labels)
}

/// Pack a real executable `\0asm` Wasm32 artifact + capability manifest into a `VRB2` binary envelope.
pub fn pack_vrb2(module: &HirModule, wasm: &WasmArtifact) -> Result<Vec<u8>, Vrb2Error> {
    if wasm.bytes.starts_with(&LEGACY_VMOD_MAGIC) {
        return Err(Vrb2Error::LegacyVmodRetired);
    }
    if wasm.bytes.len() < 8 || wasm.bytes[0..8] != WASM_MAGIC_VERSION {
        return Err(Vrb2Error::InvalidWasmPayload);
    }
    let (cap_mask, cap_labels) = derive_capabilities(module);
    let caps_json = cap_labels.iter().map(|c| format!("\"{}\"", c)).collect::<Vec<_>>().join(",");
    let exps_json = wasm.exported_fns.iter().map(|e| format!("\"{}\"", json_escape(e))).collect::<Vec<_>>().join(",");
    let manifest = format!(
        "{{\"schema\":\"vrb2.v15\",\"module\":\"{}\",\"target_isa\":\"wasm32_mvp\",\"capability_mask\":{},\"capabilities\":[{}],\"exports\":[{}],\"wasm_bytes\":{},\"elided_bounds_checks\":{},\"runtime_bounds_checks\":{},\"elided_div_checks\":{},\"runtime_div_checks\":{}}}",
        json_escape(&module.name), cap_mask, caps_json, exps_json, wasm.bytes.len(),
        wasm.stats.elided_bounds_checks, wasm.stats.runtime_bounds_checks,
        wasm.stats.elided_div_checks, wasm.stats.runtime_div_checks,
    );
    let mb = manifest.as_bytes();
    let m_len = u32::try_from(mb.len()).map_err(|_| Vrb2Error::MalformedEnvelope("manifest > u32".into()))?;
    let w_len = u32::try_from(wasm.bytes.len()).map_err(|_| Vrb2Error::MalformedEnvelope("wasm > u32".into()))?;

    let mut prefix = [0u8; 24];
    prefix[0..4].copy_from_slice(&VRB2_MAGIC);
    prefix[4..6].copy_from_slice(&VRB2_VERSION.to_le_bytes());
    prefix[6] = TARGET_ISA_WASM32_MVP;
    prefix[7] = 0;
    prefix[8..16].copy_from_slice(&cap_mask.to_le_bytes());
    prefix[16..20].copy_from_slice(&m_len.to_le_bytes());
    prefix[20..24].copy_from_slice(&w_len.to_le_bytes());

    let digest = sha256_slices(&[&prefix, mb, &wasm.bytes]);
    let mut out = Vec::with_capacity(VRB2_HEADER_LEN + mb.len() + wasm.bytes.len());
    out.extend_from_slice(&prefix);
    out.extend_from_slice(&digest);
    out.extend_from_slice(mb);
    out.extend_from_slice(&wasm.bytes);
    Ok(out)
}

/// Strictly unpack and cryptographically verify a `VRB2` envelope, returning the executable `\0asm` bytes.
pub fn unpack_and_verify_vrb2(bytes: &[u8]) -> Result<Vrb2Verified, Vrb2Error> {
    if bytes.len() >= 4 && bytes[0..4] == LEGACY_VMOD_MAGIC {
        return Err(Vrb2Error::LegacyVmodRetired);
    }
    if bytes.len() < VRB2_HEADER_LEN {
        return Err(Vrb2Error::MalformedEnvelope(format!("truncated header ({} < {})", bytes.len(), VRB2_HEADER_LEN)));
    }
    let magic: [u8; 4] = bytes[0..4].try_into().unwrap();
    if magic != VRB2_MAGIC { return Err(Vrb2Error::InvalidMagic(magic)); }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != VRB2_VERSION { return Err(Vrb2Error::UnsupportedVersion(version)); }
    let target_isa = bytes[6];
    if target_isa != TARGET_ISA_WASM32_MVP { return Err(Vrb2Error::InvalidTargetIsa(target_isa)); }
    if bytes[7] != 0 { return Err(Vrb2Error::MalformedEnvelope("non-zero reserved header byte".into())); }

    let capability_mask = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    let m_len = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
    let w_len = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
    let expected_digest: [u8; 32] = bytes[24..56].try_into().unwrap();

    let m_end = VRB2_HEADER_LEN.checked_add(m_len)
        .ok_or_else(|| Vrb2Error::MalformedEnvelope("manifest length overflow".into()))?;
    let total = m_end.checked_add(w_len)
        .ok_or_else(|| Vrb2Error::MalformedEnvelope("wasm length overflow".into()))?;
    if bytes.len() != total {
        return Err(Vrb2Error::MalformedEnvelope(format!("envelope length mismatch: expected {}, got {}", total, bytes.len())));
    }
    let manifest_bytes = &bytes[VRB2_HEADER_LEN..m_end];
    let wasm_bytes = &bytes[m_end..total];

    let computed = sha256_slices(&[&bytes[0..24], manifest_bytes, wasm_bytes]);
    if !ct_eq_32(&computed, &expected_digest) {
        return Err(Vrb2Error::IntegrityMismatch);
    }
    let manifest_json = std::str::from_utf8(manifest_bytes)
        .map_err(|_| Vrb2Error::InvalidManifest("non-UTF-8 manifest".into()))?
        .to_string();
    for req in ["\"schema\":\"vrb2.v15\"", "\"module\":", "\"capabilities\":[", "\"exports\":["] {
        if !manifest_json.contains(req) {
            return Err(Vrb2Error::InvalidManifest(format!("missing required field {}", req)));
        }
    }
    if wasm_bytes.len() < 8 || wasm_bytes[0..8] != WASM_MAGIC_VERSION {
        return Err(Vrb2Error::InvalidWasmPayload);
    }

    Ok(Vrb2Verified {
        version, target_isa, capability_mask, manifest_json,
        sha256_digest: expected_digest, sha256_hex: to_hex(&expected_digest),
        wasm_bytes: wasm_bytes.to_vec(),
    })
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 { diff |= a[i] ^ b[i]; }
    diff == 0
}

pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes { s.push(HEX[(b >> 4) as usize] as char); s.push(HEX[(b & 0xF) as usize] as char); }
    s
}

// ---------------------------------------------------------------------------
// Pure-Rust FIPS 180-4 SHA-256 (0 external crates)
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] { sha256_slices(&[data]) }

pub fn sha256_slices(slices: &[&[u8]]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut buf = [0u8; 64];
    let mut blen = 0usize;
    let mut total_bits = 0u64;

    let compress = |h: &mut [u32; 8], block: &[u8; 64]| {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) { *slot = slot.wrapping_add(delta); }
    };

    for &sl in slices {
        total_bits = total_bits.wrapping_add((sl.len() as u64).wrapping_mul(8));
        let mut off = 0;
        while off < sl.len() {
            let take = (64 - blen).min(sl.len() - off);
            buf[blen..blen + take].copy_from_slice(&sl[off..off + take]);
            blen += take; off += take;
            if blen == 64 { compress(&mut h, &buf); blen = 0; }
        }
    }
    buf[blen] = 0x80; blen += 1;
    if blen > 56 {
        buf[blen..64].fill(0); compress(&mut h, &buf); blen = 0;
    }
    buf[blen..56].fill(0);
    buf[56..64].copy_from_slice(&total_bits.to_be_bytes());
    compress(&mut h, &buf);

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() { out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes()); }
    out
}
