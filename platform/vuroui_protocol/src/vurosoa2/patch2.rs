// SPDX-License-Identifier: Apache-2.0
//! `VUROPAT2` `Signal<T>` 16-Bit Column-Bitmask Delta Wire Codec (`VUR-Z-010`).

use std::collections::BTreeMap;
use std::fmt;

use vuro_host_abi_v2::crc32::crc32_update;

use super::codec::{
    pack_a11y_hit, pack_opacity_zindex, unpack_a11y_hit, unpack_opacity_zindex, verify_parent_dag,
    Col2Id, VuroSoa2Row, COL2_ELEM_SIZES, VUROSOA2_COLUMN_COUNT,
};

pub const VUROPAT2_MAGIC: [u8; 8] = *b"VUROPAT2";
pub const VUROPAT2_VERSION: u16 = 2;
pub const VUROPAT2_HEADER_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VuroPat2Error {
    Truncated,
    BadMagic,
    BadVersion(u16),
    Crc32Mismatch,
    RowOutOfBounds { row: u32, len: usize },
    EmptyMask { row: u32 },
    CycleIntroduced,
    TrailingBytes,
}

impl fmt::Display for VuroPat2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VuroPat2Record {
    pub row_index: u32,
    pub col_mask: u16,
    pub row_data: VuroSoa2Row,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VuroPat2Delta {
    pub base_generation: u64,
    pub target_generation: u64,
    pub records: Vec<VuroPat2Record>,
}

/// Reactive `Signal<T>` dirty-column tracker emitting minimal 16-bit bitmask `VUROPAT2` deltas.
#[derive(Debug, Clone, Default)]
pub struct SignalDirtyTracker2 {
    dirty: BTreeMap<u32, u16>,
}

impl SignalDirtyTracker2 {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_signal(&mut self, row_index: u32, col: Col2Id) {
        *self.dirty.entry(row_index).or_insert(0) |= col.bit();
    }

    pub fn mark_mask(&mut self, row_index: u32, col_mask: u16) {
        if col_mask != 0 {
            *self.dirty.entry(row_index).or_insert(0) |= col_mask;
        }
    }

    pub fn dirty_row_count(&self) -> usize {
        self.dirty.len()
    }

    pub fn flush_delta(
        &mut self,
        rows: &[VuroSoa2Row],
        base_generation: u64,
        target_generation: u64,
    ) -> Result<VuroPat2Delta, VuroPat2Error> {
        let mut records = Vec::with_capacity(self.dirty.len());
        for (&row_index, &col_mask) in &self.dirty {
            let r = rows
                .get(row_index as usize)
                .ok_or(VuroPat2Error::RowOutOfBounds { row: row_index, len: rows.len() })?;
            records.push(VuroPat2Record {
                row_index,
                col_mask,
                row_data: *r,
            });
        }
        self.dirty.clear();
        Ok(VuroPat2Delta {
            base_generation,
            target_generation,
            records,
        })
    }
}

fn push_col_bytes(out: &mut Vec<u8>, col: usize, r: &VuroSoa2Row) {
    match col {
        0 => out.extend_from_slice(&r.node_id.to_le_bytes()),
        1 => out.extend_from_slice(&r.parent_idx.to_le_bytes()),
        2 => out.extend_from_slice(&r.kind_flags.to_le_bytes()),
        3 => out.extend_from_slice(&r.pos_x.to_bits().to_le_bytes()),
        4 => out.extend_from_slice(&r.pos_y.to_bits().to_le_bytes()),
        5 => out.extend_from_slice(&r.width.to_bits().to_le_bytes()),
        6 => out.extend_from_slice(&r.height.to_bits().to_le_bytes()),
        7 => out.extend_from_slice(&r.rgba_color.to_le_bytes()),
        8 => out.extend_from_slice(&r.style_text_ref.to_le_bytes()),
        9 => {
            for v in r.transform_2d {
                out.extend_from_slice(&v.to_bits().to_le_bytes());
            }
        }
        10 => {
            for v in r.corner_radius {
                out.extend_from_slice(&v.to_bits().to_le_bytes());
            }
        }
        11 => {
            for v in r.border_shadow {
                out.extend_from_slice(&v.to_bits().to_le_bytes());
            }
        }
        12 => {
            for v in r.clip_scroll {
                out.extend_from_slice(&v.to_bits().to_le_bytes());
            }
        }
        13 => out.extend_from_slice(&r.texture_dmabuf.to_le_bytes()),
        14 => out.extend_from_slice(&pack_opacity_zindex(r.opacity, r.z_index).to_le_bytes()),
        15 => out.extend_from_slice(&pack_a11y_hit(r.a11y_role, r.a11y_state, r.hit_test_mask).to_le_bytes()),
        _ => unreachable!(),
    }
}

fn apply_col_bytes(col: usize, src: &[u8], r: &mut VuroSoa2Row) {
    let rd32 = |o: usize| u32::from_le_bytes([src[o], src[o + 1], src[o + 2], src[o + 3]]);
    let rdf = |o: usize| f32::from_bits(rd32(o));
    match col {
        0 => r.node_id = rd32(0),
        1 => r.parent_idx = rd32(0),
        2 => r.kind_flags = rd32(0),
        3 => r.pos_x = rdf(0),
        4 => r.pos_y = rdf(0),
        5 => r.width = rdf(0),
        6 => r.height = rdf(0),
        7 => r.rgba_color = rd32(0),
        8 => r.style_text_ref = u64::from_le_bytes(src[0..8].try_into().unwrap()),
        9 => {
            for k in 0..6 {
                r.transform_2d[k] = rdf(k * 4);
            }
        }
        10 => {
            for k in 0..4 {
                r.corner_radius[k] = rdf(k * 4);
            }
        }
        11 => {
            for k in 0..4 {
                r.border_shadow[k] = rdf(k * 4);
            }
        }
        12 => {
            for k in 0..4 {
                r.clip_scroll[k] = rdf(k * 4);
            }
        }
        13 => r.texture_dmabuf = u64::from_le_bytes(src[0..8].try_into().unwrap()),
        14 => {
            let (op, zi) = unpack_opacity_zindex(u64::from_le_bytes(src[0..8].try_into().unwrap()));
            r.opacity = op;
            r.z_index = zi;
        }
        15 => {
            let (role, st, hm) = unpack_a11y_hit(u64::from_le_bytes(src[0..8].try_into().unwrap()));
            r.a11y_role = role;
            r.a11y_state = st;
            r.hit_test_mask = hm;
        }
        _ => unreachable!(),
    }
}

pub fn encode_vuropat2(delta: &VuroPat2Delta) -> Result<Vec<u8>, VuroPat2Error> {
    let mut out = Vec::with_capacity(VUROPAT2_HEADER_BYTES + delta.records.len() * 24);
    out.extend_from_slice(&VUROPAT2_MAGIC);
    out.extend_from_slice(&VUROPAT2_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(delta.records.len() as u32).to_le_bytes());
    out.extend_from_slice(&delta.base_generation.to_le_bytes());
    out.extend_from_slice(&delta.target_generation.to_le_bytes());
    // CRC placeholder appended at end (4 bytes)
    for rec in &delta.records {
        if rec.col_mask == 0 {
            return Err(VuroPat2Error::EmptyMask { row: rec.row_index });
        }
        out.extend_from_slice(&rec.row_index.to_le_bytes());
        out.extend_from_slice(&rec.col_mask.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        for c in 0..VUROSOA2_COLUMN_COUNT {
            if (rec.col_mask & (1u16 << c)) != 0 {
                push_col_bytes(&mut out, c, &rec.row_data);
            }
        }
    }
    let crc = crc32_update(0, &out);
    out.extend_from_slice(&crc.to_le_bytes());
    Ok(out)
}

/// Atomically decode & apply a `VUROPAT2` bitmask delta directly onto a mutable scene row table.
pub fn decode_and_apply_vuropat2(
    wire: &[u8],
    rows: &mut [VuroSoa2Row],
) -> Result<(u64, u64, usize), VuroPat2Error> {
    if wire.len() < VUROPAT2_HEADER_BYTES + 4 {
        return Err(VuroPat2Error::Truncated);
    }
    let body = &wire[..wire.len() - 4];
    let expected_crc = u32::from_le_bytes(wire[wire.len() - 4..].try_into().unwrap());
    if crc32_update(0, body) != expected_crc {
        return Err(VuroPat2Error::Crc32Mismatch);
    }
    if body[0..8] != VUROPAT2_MAGIC {
        return Err(VuroPat2Error::BadMagic);
    }
    let ver = u16::from_le_bytes([body[8], body[9]]);
    if ver != VUROPAT2_VERSION {
        return Err(VuroPat2Error::BadVersion(ver));
    }
    let count = u32::from_le_bytes(body[12..16].try_into().unwrap()) as usize;
    let base_gen = u64::from_le_bytes(body[16..24].try_into().unwrap());
    let target_gen = u64::from_le_bytes(body[24..32].try_into().unwrap());

    // Stage atomically before mutating `rows` (guarantees rollback on cycle or truncation).
    let mut staged: Vec<(usize, VuroSoa2Row)> = Vec::with_capacity(count);
    let mut pc = VUROPAT2_HEADER_BYTES;
    for _ in 0..count {
        if pc + 8 > body.len() {
            return Err(VuroPat2Error::Truncated);
        }
        let row_idx = u32::from_le_bytes(body[pc..pc + 4].try_into().unwrap());
        let mask = u16::from_le_bytes([body[pc + 4], body[pc + 5]]);
        pc += 8;
        if mask == 0 {
            return Err(VuroPat2Error::EmptyMask { row: row_idx });
        }
        let mut r = *rows
            .get(row_idx as usize)
            .ok_or(VuroPat2Error::RowOutOfBounds { row: row_idx, len: rows.len() })?;
        for c in 0..VUROSOA2_COLUMN_COUNT {
            if (mask & (1u16 << c)) != 0 {
                let sz = COL2_ELEM_SIZES[c];
                if pc + sz > body.len() {
                    return Err(VuroPat2Error::Truncated);
                }
                apply_col_bytes(c, &body[pc..pc + sz], &mut r);
                pc += sz;
            }
        }
        staged.push((row_idx as usize, r));
    }
    if pc != body.len() {
        return Err(VuroPat2Error::TrailingBytes);
    }

    // Verify parent DAG remains acyclic post-patch before committing.
    verify_parent_dag(rows.len(), |i| {
        staged
            .iter()
            .rev()
            .find(|&&(idx, _)| idx == i)
            .map(|&(_, r)| r.parent_idx)
            .unwrap_or(rows[i].parent_idx)
    })
    .map_err(|_| VuroPat2Error::CycleIntroduced)?;

    for (idx, r) in staged {
        rows[idx] = r;
    }
    Ok((base_gen, target_gen, count))
}
