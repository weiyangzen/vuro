// SPDX-License-Identifier: Apache-2.0
//! Reconciled Multi-ISA `112B` `VRB2` Binary Header + `148B` 32-Cap `VEAT` Capability Trailer
//! Packer & Fail-Closed Verifier (`VUR-Z-007`).

use std::fmt;

use super::crypto::{ct_eq, ed25519_public_key, ed25519_sign, ed25519_verify, format_sri_sha384, sha256, sha384_slices};

pub const VRB2_MAGIC: [u8; 4] = *b"VRB2";
pub const LEGACY_VMOD_MAGIC: [u8; 4] = *b"VMOD";
pub const VRB2_VERSION: u16 = 2;
pub const VRB2_HEADER_LEN_112: usize = 112;

pub const VEAT_MAGIC: [u8; 4] = *b"VEAT";
pub const VEAT_SCHEMA_VERSION: u16 = 1;
pub const VEAT_FIXED_LEN: usize = 52;
pub const ED25519_PUBKEY_LEN: usize = 32;
pub const ED25519_SIG_LEN: usize = 64;
pub const VEAT_MIN_TRAILER_LEN_148: usize = VEAT_FIXED_LEN + ED25519_PUBKEY_LEN + ED25519_SIG_LEN; // 148 B
pub const VRB2_SIGNING_DOMAIN: &[u8] = b"vuro.vrb2.module.v1\0";

pub const VRB_FLAG_CAPABILITY_SIGNED: u32 = 0x0001;
pub const VRB_FLAG_HAS_SOURCEMAP: u32 = 0x0002;
pub const VRB_FLAG_HAS_DWARF: u32 = 0x0004;
pub const VRB_FLAG_ZCAP32_EXT: u32 = 0x0008;
pub const VRB_FLAGS_KNOWN_MASK: u32 = 0x000F;

/// Full 32-cap `ZCap` bitmask (bits 0..=31; bits 0..=8 preserve Vuro v1.4 open-seam parity).
pub const ZCAP32_VALID_MASK: u64 = 0x0000_0000_FFFF_FFFF;
pub const ZCAP_ALLOC: u64 = 1 << 0;
pub const ZCAP_IO: u64 = 1 << 1;
pub const ZCAP_NET: u64 = 1 << 2;
pub const ZCAP_FS_READ: u64 = 1 << 3;
pub const ZCAP_ASYNC_IO: u64 = 1 << 4;
pub const ZCAP_FFI: u64 = 1 << 5;
pub const ZCAP_FS_WRITE: u64 = 1 << 6;
pub const ZCAP_CLOCK: u64 = 1 << 7;
pub const ZCAP_ENV: u64 = 1 << 8;
pub const ZCAP_ZBUS_SEND: u64 = 1 << 9;
pub const ZCAP_ZBUS_RECV: u64 = 1 << 10;
pub const ZCAP_ZBUS_MEMFD: u64 = 1 << 11;
pub const ZCAP_UI_VUROSOA2: u64 = 1 << 12;
pub const ZCAP_GPU_SPIRV: u64 = 1 << 13;
pub const ZCAP_AUDIO: u64 = 1 << 14;
pub const ZCAP_CAMERA: u64 = 1 << 15;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetIsa {
    Wasm32MvpSimd = 1,
    NativeAotArm64 = 2,
    NativeAotX86_64 = 3,
    VuroHirBc = 4,
    NativeAotRiscv64 = 5,
}

impl TargetIsa {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Wasm32MvpSimd),
            2 => Some(Self::NativeAotArm64),
            3 => Some(Self::NativeAotX86_64),
            4 => Some(Self::VuroHirBc),
            5 => Some(Self::NativeAotRiscv64),
            _ => None,
        }
    }

    pub fn validate_payload_header(self, payload: &[u8]) -> bool {
        match self {
            Self::Wasm32MvpSimd => payload.len() >= 8 && &payload[0..8] == b"\0asm\x01\x00\x00\x00",
            Self::NativeAotArm64 => {
                payload.len() >= 20 && &payload[0..4] == b"\x7fELF" && u16::from_le_bytes([payload[18], payload[19]]) == 183
            }
            Self::NativeAotX86_64 => {
                payload.len() >= 20 && &payload[0..4] == b"\x7fELF" && u16::from_le_bytes([payload[18], payload[19]]) == 62
            }
            Self::NativeAotRiscv64 => {
                payload.len() >= 20 && &payload[0..4] == b"\x7fELF" && u16::from_le_bytes([payload[18], payload[19]]) == 243
            }
            Self::VuroHirBc => payload.len() >= 4 && &payload[0..4] == b"VHIR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vrb2VeatError {
    LegacyVmodRetired,
    TruncatedHeader,
    BadMagic([u8; 4]),
    BadVersion(u16),
    UnknownTargetIsa(u8),
    NonZeroReserved,
    UnknownFlags(u32),
    InvalidCapMask(u64),
    SourcemapFlagMismatch,
    TruncatedSection,
    TrailingBytes(usize),
    PayloadHeaderMismatch(TargetIsa),
    SriSha384Mismatch,
    MissingVeatTrailer,
    UnexpectedTrailerOnUnsigned,
    MalformedVeat(String),
    VeatHeaderMismatch,
    InvalidEd25519Signature,
}

impl fmt::Display for Vrb2VeatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

/// Exact 112-byte little-endian `VRB2` binary header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vrb2Header112 {
    pub version: u16,
    pub target_isa: TargetIsa,
    pub flags: u32,
    pub effect_mask: u64,
    pub payload_len: u32,
    pub metadata_len: u32,
    pub sourcemap_len: u32,
    pub merkle_root: [u8; 32],
    pub sri_sha384: [u8; 48],
}

impl Vrb2Header112 {
    pub fn prefix_64(&self) -> [u8; 64] {
        let mut p = [0u8; 64];
        p[0..4].copy_from_slice(&VRB2_MAGIC);
        p[4..6].copy_from_slice(&self.version.to_le_bytes());
        p[6] = self.target_isa as u8;
        p[7] = 0;
        p[8..12].copy_from_slice(&self.flags.to_le_bytes());
        p[12..20].copy_from_slice(&self.effect_mask.to_le_bytes());
        p[20..24].copy_from_slice(&self.payload_len.to_le_bytes());
        p[24..28].copy_from_slice(&self.metadata_len.to_le_bytes());
        p[28..32].copy_from_slice(&self.sourcemap_len.to_le_bytes());
        p[32..64].copy_from_slice(&self.merkle_root);
        p
    }

    pub fn to_bytes(&self) -> [u8; VRB2_HEADER_LEN_112] {
        let mut out = [0u8; VRB2_HEADER_LEN_112];
        out[0..64].copy_from_slice(&self.prefix_64());
        out[64..112].copy_from_slice(&self.sri_sha384);
        out
    }

    pub fn from_bytes(buf: &[u8]) -> Result<Self, Vrb2VeatError> {
        if buf.len() < 4 {
            return Err(Vrb2VeatError::TruncatedHeader);
        }
        let magic: [u8; 4] = buf[0..4].try_into().unwrap();
        if magic == LEGACY_VMOD_MAGIC {
            return Err(Vrb2VeatError::LegacyVmodRetired);
        }
        if magic != VRB2_MAGIC {
            return Err(Vrb2VeatError::BadMagic(magic));
        }
        if buf.len() < VRB2_HEADER_LEN_112 {
            return Err(Vrb2VeatError::TruncatedHeader);
        }
        let version = u16::from_le_bytes([buf[4], buf[5]]);
        if version != VRB2_VERSION {
            return Err(Vrb2VeatError::BadVersion(version));
        }
        let target_isa = TargetIsa::from_u8(buf[6]).ok_or(Vrb2VeatError::UnknownTargetIsa(buf[6]))?;
        if buf[7] != 0 {
            return Err(Vrb2VeatError::NonZeroReserved);
        }
        let flags = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        if (flags & !VRB_FLAGS_KNOWN_MASK) != 0 {
            return Err(Vrb2VeatError::UnknownFlags(flags));
        }
        let effect_mask = u64::from_le_bytes(buf[12..20].try_into().unwrap());
        if (effect_mask & !ZCAP32_VALID_MASK) != 0 {
            return Err(Vrb2VeatError::InvalidCapMask(effect_mask));
        }
        let payload_len = u32::from_le_bytes(buf[20..24].try_into().unwrap());
        let metadata_len = u32::from_le_bytes(buf[24..28].try_into().unwrap());
        let sourcemap_len = u32::from_le_bytes(buf[28..32].try_into().unwrap());
        let expects_sm = (flags & (VRB_FLAG_HAS_SOURCEMAP | VRB_FLAG_HAS_DWARF)) != 0;
        if expects_sm != (sourcemap_len > 0) {
            return Err(Vrb2VeatError::SourcemapFlagMismatch);
        }
        Ok(Self {
            version,
            target_isa,
            flags,
            effect_mask,
            payload_len,
            metadata_len,
            sourcemap_len,
            merkle_root: buf[32..64].try_into().unwrap(),
            sri_sha384: buf[64..112].try_into().unwrap(),
        })
    }
}

/// 52B-fixed + variable text `VEAT` capability attestation record (`+ 32B pk + 64B sig = 148B` min).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VeatRecord {
    pub target_isa: TargetIsa,
    pub effect_mask: u64,
    pub v14_effect_row_bits: u16,
    pub merkle_root: [u8; 32],
    pub canonical_text: String,
}

impl VeatRecord {
    pub fn for_header(hdr: &Vrb2Header112, canonical_text: impl Into<String>) -> Self {
        Self {
            target_isa: hdr.target_isa,
            effect_mask: hdr.effect_mask,
            v14_effect_row_bits: (hdr.effect_mask & 0xFFFF) as u16,
            merkle_root: hdr.merkle_root,
            canonical_text: canonical_text.into(),
        }
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, Vrb2VeatError> {
        let tb = self.canonical_text.as_bytes();
        let tlen = u16::try_from(tb.len()).map_err(|_| Vrb2VeatError::MalformedVeat("text too long".into()))?;
        let mut out = Vec::with_capacity(VEAT_FIXED_LEN + tb.len());
        out.extend_from_slice(&VEAT_MAGIC);
        out.extend_from_slice(&VEAT_SCHEMA_VERSION.to_le_bytes());
        out.push(self.target_isa as u8);
        out.push(0);
        out.extend_from_slice(&self.effect_mask.to_le_bytes());
        out.extend_from_slice(&self.v14_effect_row_bits.to_le_bytes());
        out.extend_from_slice(&self.merkle_root);
        out.extend_from_slice(&tlen.to_le_bytes());
        out.extend_from_slice(tb);
        Ok(out)
    }

    pub fn parse(buf: &[u8]) -> Result<(Self, usize), Vrb2VeatError> {
        if buf.len() < VEAT_FIXED_LEN {
            return Err(Vrb2VeatError::MalformedVeat("truncated VEAT fixed header".into()));
        }
        if buf[0..4] != VEAT_MAGIC {
            return Err(Vrb2VeatError::MalformedVeat("bad VEAT magic".into()));
        }
        let sv = u16::from_le_bytes([buf[4], buf[5]]);
        if sv != VEAT_SCHEMA_VERSION || buf[7] != 0 {
            return Err(Vrb2VeatError::MalformedVeat("bad VEAT schema version or reserved".into()));
        }
        let target_isa = TargetIsa::from_u8(buf[6]).ok_or(Vrb2VeatError::UnknownTargetIsa(buf[6]))?;
        let effect_mask = u64::from_le_bytes(buf[8..16].try_into().unwrap());
        let v14_effect_row_bits = u16::from_le_bytes([buf[16], buf[17]]);
        let merkle_root: [u8; 32] = buf[18..50].try_into().unwrap();
        let tlen = u16::from_le_bytes([buf[50], buf[51]]) as usize;
        let consumed = VEAT_FIXED_LEN + tlen;
        if buf.len() < consumed {
            return Err(Vrb2VeatError::MalformedVeat("truncated VEAT text".into()));
        }
        let text = String::from_utf8(buf[VEAT_FIXED_LEN..consumed].to_vec())
            .map_err(|_| Vrb2VeatError::MalformedVeat("non-UTF8 VEAT text".into()))?;
        Ok((
            Self {
                target_isa,
                effect_mask,
                v14_effect_row_bits,
                merkle_root,
                canonical_text: text,
            },
            consumed,
        ))
    }
}

pub struct PackSpec<'a> {
    pub target_isa: TargetIsa,
    pub zcap_mask: u32,
    pub payload: &'a [u8],
    pub metadata: &'a [u8],
    pub sourcemap: &'a [u8],
    pub has_dwarf: bool,
    pub canonical_veat_text: &'a str,
    pub ed25519_seed: Option<&'a [u8; 32]>,
}

#[derive(Debug, Clone)]
pub struct VerifiedVrb2Veat {
    pub header: Vrb2Header112,
    pub sri_string: String,
    pub payload: Vec<u8>,
    pub metadata: Vec<u8>,
    pub sourcemap: Vec<u8>,
    pub veat: Option<VeatRecord>,
    pub signer_pubkey: Option<[u8; 32]>,
    pub trailer_len: usize,
}

fn signing_preimage(hdr_bytes: &[u8; 112], payload: &[u8], metadata: &[u8], sourcemap: &[u8], veat_bytes: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(VRB2_SIGNING_DOMAIN.len() + VRB2_HEADER_LEN_112 + 96 + veat_bytes.len());
    msg.extend_from_slice(VRB2_SIGNING_DOMAIN);
    msg.extend_from_slice(hdr_bytes);
    msg.extend_from_slice(&sha256(payload));
    msg.extend_from_slice(&sha256(metadata));
    msg.extend_from_slice(&sha256(sourcemap));
    msg.extend_from_slice(veat_bytes);
    msg
}

pub fn pack_reconciled_vrb2(spec: &PackSpec<'_>) -> Result<Vec<u8>, Vrb2VeatError> {
    if !spec.target_isa.validate_payload_header(spec.payload) {
        return Err(Vrb2VeatError::PayloadHeaderMismatch(spec.target_isa));
    }
    let mut flags = 0u32;
    if spec.ed25519_seed.is_some() {
        flags |= VRB_FLAG_CAPABILITY_SIGNED;
    }
    if !spec.sourcemap.is_empty() {
        flags |= if spec.has_dwarf { VRB_FLAG_HAS_DWARF } else { VRB_FLAG_HAS_SOURCEMAP };
    }
    if (spec.zcap_mask as u64) > 0x01FF {
        flags |= VRB_FLAG_ZCAP32_EXT;
    }

    // Canonical Merkle root over payload + metadata + sourcemap digests
    let mut merkle_in = [0u8; 96];
    merkle_in[0..32].copy_from_slice(&sha256(spec.payload));
    merkle_in[32..64].copy_from_slice(&sha256(spec.metadata));
    merkle_in[64..96].copy_from_slice(&sha256(spec.sourcemap));
    let merkle_root = sha256(&merkle_in);

    let mut hdr = Vrb2Header112 {
        version: VRB2_VERSION,
        target_isa: spec.target_isa,
        flags,
        effect_mask: spec.zcap_mask as u64,
        payload_len: u32::try_from(spec.payload.len()).map_err(|_| Vrb2VeatError::TruncatedSection)?,
        metadata_len: u32::try_from(spec.metadata.len()).map_err(|_| Vrb2VeatError::TruncatedSection)?,
        sourcemap_len: u32::try_from(spec.sourcemap.len()).map_err(|_| Vrb2VeatError::TruncatedSection)?,
        merkle_root,
        sri_sha384: [0u8; 48],
    };
    let pfx = hdr.prefix_64();
    hdr.sri_sha384 = sha384_slices(&[&pfx, spec.payload, spec.metadata, spec.sourcemap]);
    let hdr_bytes = hdr.to_bytes();

    let mut out = Vec::with_capacity(
        VRB2_HEADER_LEN_112 + spec.payload.len() + spec.metadata.len() + spec.sourcemap.len() + 200,
    );
    out.extend_from_slice(&hdr_bytes);
    out.extend_from_slice(spec.payload);
    out.extend_from_slice(spec.metadata);
    out.extend_from_slice(spec.sourcemap);

    if let Some(seed) = spec.ed25519_seed {
        let veat = VeatRecord::for_header(&hdr, spec.canonical_veat_text);
        let veat_bytes = veat.to_bytes()?;
        let preimage = signing_preimage(&hdr_bytes, spec.payload, spec.metadata, spec.sourcemap, &veat_bytes);
        let pk = ed25519_public_key(seed);
        let sig = ed25519_sign(seed, &preimage);
        out.extend_from_slice(&veat_bytes);
        out.extend_from_slice(&pk);
        out.extend_from_slice(&sig);
    }
    Ok(out)
}

pub fn unpack_and_verify_reconciled_vrb2(
    bytes: &[u8],
    expected_pubkey: Option<&[u8; 32]>,
) -> Result<VerifiedVrb2Veat, Vrb2VeatError> {
    let hdr = Vrb2Header112::from_bytes(bytes)?;
    let p_end = VRB2_HEADER_LEN_112
        .checked_add(hdr.payload_len as usize)
        .ok_or(Vrb2VeatError::TruncatedSection)?;
    let m_end = p_end
        .checked_add(hdr.metadata_len as usize)
        .ok_or(Vrb2VeatError::TruncatedSection)?;
    let s_end = m_end
        .checked_add(hdr.sourcemap_len as usize)
        .ok_or(Vrb2VeatError::TruncatedSection)?;
    if bytes.len() < s_end {
        return Err(Vrb2VeatError::TruncatedSection);
    }
    let payload = &bytes[VRB2_HEADER_LEN_112..p_end];
    let metadata = &bytes[p_end..m_end];
    let sourcemap = &bytes[m_end..s_end];
    let rest = &bytes[s_end..];

    if !hdr.target_isa.validate_payload_header(payload) {
        return Err(Vrb2VeatError::PayloadHeaderMismatch(hdr.target_isa));
    }
    let expected_sri = sha384_slices(&[&bytes[0..64], payload, metadata, sourcemap]);
    if !ct_eq(&expected_sri, &hdr.sri_sha384) {
        return Err(Vrb2VeatError::SriSha384Mismatch);
    }

    let is_signed = (hdr.flags & VRB_FLAG_CAPABILITY_SIGNED) != 0;
    let (veat, signer_pubkey, trailer_len) = if is_signed {
        if rest.len() < VEAT_MIN_TRAILER_LEN_148 {
            return Err(Vrb2VeatError::MissingVeatTrailer);
        }
        let (rec, vlen) = VeatRecord::parse(rest)?;
        let expected_rest = vlen + ED25519_PUBKEY_LEN + ED25519_SIG_LEN;
        if rest.len() != expected_rest {
            return Err(Vrb2VeatError::TrailingBytes(rest.len().saturating_sub(expected_rest)));
        }
        if rec.target_isa != hdr.target_isa
            || rec.effect_mask != hdr.effect_mask
            || rec.v14_effect_row_bits != (hdr.effect_mask & 0xFFFF) as u16
            || !ct_eq(&rec.merkle_root, &hdr.merkle_root)
        {
            return Err(Vrb2VeatError::VeatHeaderMismatch);
        }
        let pk: [u8; 32] = rest[vlen..vlen + 32].try_into().unwrap();
        let sig: [u8; 64] = rest[vlen + 32..vlen + 96].try_into().unwrap();
        if let Some(exp_pk) = expected_pubkey {
            if !ct_eq(&pk, exp_pk) {
                return Err(Vrb2VeatError::InvalidEd25519Signature);
            }
        }
        let hdr_arr: [u8; 112] = bytes[0..112].try_into().unwrap();
        let preimage = signing_preimage(&hdr_arr, payload, metadata, sourcemap, &rest[..vlen]);
        if !ed25519_verify(&pk, &preimage, &sig) {
            return Err(Vrb2VeatError::InvalidEd25519Signature);
        }
        (Some(rec), Some(pk), rest.len())
    } else {
        if !rest.is_empty() {
            return Err(Vrb2VeatError::UnexpectedTrailerOnUnsigned);
        }
        (None, None, 0)
    };

    Ok(VerifiedVrb2Veat {
        sri_string: format_sri_sha384(&hdr.sri_sha384),
        header: hdr,
        payload: payload.to_vec(),
        metadata: metadata.to_vec(),
        sourcemap: sourcemap.to_vec(),
        veat,
        signer_pubkey,
        trailer_len,
    })
}
