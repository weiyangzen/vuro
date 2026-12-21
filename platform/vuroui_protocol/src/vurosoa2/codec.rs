// SPDX-License-Identifier: Apache-2.0
//! 16-Column 64B-Aligned Zero-Copy `VUROSOA2` Scene Protocol (`256B` Header + OLED Cutout/Corner/AOD) (`VUR-Z-010`).
//!
//! Aligns bit-for-bit with `formal/Specs/ZBusProtocol.lean` (`vurosoa2HeaderBytes = 256`,
//! `vurosoa2ColumnCount = 16`, 64-byte alignment, pairwise disjoint column spans, and DAG acyclicity).

use std::fmt;

use vuro_host_abi_v2::crc32::crc32_update;

pub const VUROSOA2_MAGIC: [u8; 8] = *b"VUROSOA2";
pub const VUROSOA2_VERSION: u16 = 2;
pub const VUROSOA2_HEADER_BYTES: usize = 256; // 4 * 64B cache lines
pub const VUROSOA2_COLUMN_COUNT: usize = 16;
pub const VUROSOA2_CACHE_LINE: usize = 64;
pub const VUROSOA2_MAX_NODES: u32 = 262_144;
pub const VUROSOA2_MAX_AUX_BYTES: u32 = 16 * 1024 * 1024;
pub const VUROSOA2_ROOT_PARENT: u32 = u32::MAX;

pub const FLAG2_HAS_AUX: u16 = 1 << 0;
pub const FLAG2_DELTA_PATCH: u16 = 1 << 1;
pub const FLAG2_DAG_VERIFIED: u16 = 1 << 2;
pub const FLAG2_OLED_CUTOUT: u16 = 1 << 3;
pub const FLAG2_AOD_ACTIVE: u16 = 1 << 4;
pub const FLAG2_KNOWN_MASK: u16 = 0x001F;

pub const OLED_FLAG_DC_DIMMING: u16 = 1 << 0;
pub const OLED_FLAG_AOD_LOW_POWER: u16 = 1 << 1;
pub const OLED_FLAG_HDR10: u16 = 1 << 2;
pub const OLED_FLAG_VRR_120HZ: u16 = 1 << 3;

/// Element byte widths for the exact 16 `VUROSOA2` columns (`ZBusProtocol.VuroSoa2Column`).
pub const COL2_ELEM_SIZES: [usize; VUROSOA2_COLUMN_COUNT] = [
    4,  // 0: nodeId (u32)
    4,  // 1: parentIdx (u32)
    4,  // 2: kindFlags (u32)
    4,  // 3: posX (f32)
    4,  // 4: posY (f32)
    4,  // 5: width (f32)
    4,  // 6: height (f32)
    4,  // 7: rgbaColor (u32)
    8,  // 8: styleTextRef (u64)
    24, // 9: transform2d ([f32; 6])
    16, // 10: cornerRadius ([f32; 4])
    16, // 11: borderShadow ([f32; 4])
    16, // 12: clipScroll ([f32; 4])
    8,  // 13: textureDmaBuf (u64)
    8,  // 14: opacityZIndex (u64: f32 opacity | i32 z_index)
    8,  // 15: a11yRoleState (u64: u16 role | u16 state | u32 hit_test_mask)
];

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Col2Id {
    NodeId = 0,
    ParentIdx = 1,
    KindFlags = 2,
    PosX = 3,
    PosY = 4,
    Width = 5,
    Height = 6,
    RgbaColor = 7,
    StyleTextRef = 8,
    Transform2d = 9,
    CornerRadius = 10,
    BorderShadow = 11,
    ClipScroll = 12,
    TextureDmaBuf = 13,
    OpacityZIndex = 14,
    A11yRoleState = 15,
}

impl Col2Id {
    #[inline]
    pub const fn bit(self) -> u16 {
        1u16 << (self as u8)
    }
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

pub const COL2_MASK_ALL: u16 = 0xFFFF;

/// Physical smartphone OLED display cutout, rounded corner & AOD burn-in shift metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OledDisplayHeader {
    /// Cutout safe-area insets in pixels: `[top, bottom, left, right]`.
    pub display_cutout_insets: [u16; 4],
    /// Physical panel corner radii in pixels: `[top_left, top_right, bottom_right, bottom_left]`.
    pub corner_radii_px: [u16; 4],
    /// Always-On Display burn-in pixel shift `[dx, dy]`.
    pub aod_pixel_shift: [i16; 2],
    /// Panel refresh rate in Hz (e.g. `120`).
    pub refresh_hz: u16,
    /// OLED hardware flags (`OLED_FLAG_*`).
    pub oled_flags: u16,
    /// Panel viewport resolution `[width_px, height_px]`.
    pub viewport_px: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VuroSoa2Header {
    pub version: u16,
    pub flags: u16,
    pub node_count: u32,
    pub dirty_count: u32,
    pub total_bytes: u32,
    pub generation: u64,
    pub crc32: u32,
    pub base_node_count: u32,
    pub aux_offset: u32,
    pub aux_byte_len: u32,
    pub oled: OledDisplayHeader,
    pub col_offsets: [u32; VUROSOA2_COLUMN_COUNT],
    pub col_byte_lens: [u32; VUROSOA2_COLUMN_COUNT],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VuroSoa2Row {
    pub node_id: u32,
    pub parent_idx: u32,
    pub kind_flags: u32,
    pub pos_x: f32,
    pub pos_y: f32,
    pub width: f32,
    pub height: f32,
    pub rgba_color: u32,
    pub style_text_ref: u64,
    pub transform_2d: [f32; 6],
    pub corner_radius: [f32; 4],
    pub border_shadow: [f32; 4],
    pub clip_scroll: [f32; 4],
    pub texture_dmabuf: u64,
    pub opacity: f32,
    pub z_index: i32,
    pub a11y_role: u16,
    pub a11y_state: u16,
    pub hit_test_mask: u32,
}

impl Default for VuroSoa2Row {
    fn default() -> Self {
        Self {
            node_id: 0,
            parent_idx: VUROSOA2_ROOT_PARENT,
            kind_flags: 1,
            pos_x: 0.0,
            pos_y: 0.0,
            width: 0.0,
            height: 0.0,
            rgba_color: 0xFFFF_FFFF,
            style_text_ref: 0,
            transform_2d: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            corner_radius: [0.0; 4],
            border_shadow: [0.0; 4],
            clip_scroll: [0.0; 4],
            texture_dmabuf: 0,
            opacity: 1.0,
            z_index: 0,
            a11y_role: 0,
            a11y_state: 0,
            hit_test_mask: 0xFFFF_FFFF,
        }
    }
}

#[inline]
pub fn pack_opacity_zindex(opacity: f32, z_index: i32) -> u64 {
    (opacity.to_bits() as u64) | ((z_index as u32 as u64) << 32)
}

#[inline]
pub fn unpack_opacity_zindex(v: u64) -> (f32, i32) {
    (f32::from_bits(v as u32), (v >> 32) as u32 as i32)
}

#[inline]
pub fn pack_a11y_hit(role: u16, state: u16, hit_mask: u32) -> u64 {
    (role as u64) | ((state as u64) << 16) | ((hit_mask as u64) << 32)
}

#[inline]
pub fn unpack_a11y_hit(v: u64) -> (u16, u16, u32) {
    ((v & 0xFFFF) as u16, ((v >> 16) & 0xFFFF) as u16, (v >> 32) as u32)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VuroSoa2Error {
    TruncatedHeader,
    BadMagic,
    BadVersion(u16),
    UnknownFlags(u16),
    Crc32Mismatch { expected: u32, got: u32 },
    TotalBytesMismatch { header: u32, actual: usize },
    TooManyNodes(u32),
    ColumnNotAligned64 { col: usize, offset: u32 },
    ColumnOutOfBounds { col: usize, offset: u32, len: u32 },
    ColumnLenMismatch { col: usize, expected: u32, got: u32 },
    OverlappingSpans,
    AuxOutOfBounds,
    NonFiniteFloat { row: usize, field: &'static str },
    NegativeDimension { row: usize },
    ParentOutOfRange { row: usize, parent: u32 },
    ParentCycle { row: usize },
    SizeOverflow,
}

impl fmt::Display for VuroSoa2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

#[inline]
pub fn align_up_64(n: usize) -> Option<usize> {
    n.checked_add(VUROSOA2_CACHE_LINE - 1).map(|v| v & !(VUROSOA2_CACHE_LINE - 1))
}

pub fn compute_vurosoa2_crc32(buf: &[u8]) -> u32 {
    let mut crc = crc32_update(0, &buf[..32]);
    crc = crc32_update(crc, &[0u8; 4]);
    crc32_update(crc, &buf[36..])
}

impl VuroSoa2Header {
    pub fn write_into(&self, dst: &mut [u8; VUROSOA2_HEADER_BYTES]) {
        dst.fill(0);
        dst[0..8].copy_from_slice(&VUROSOA2_MAGIC);
        dst[8..10].copy_from_slice(&self.version.to_le_bytes());
        dst[10..12].copy_from_slice(&self.flags.to_le_bytes());
        dst[12..16].copy_from_slice(&self.node_count.to_le_bytes());
        dst[16..20].copy_from_slice(&self.dirty_count.to_le_bytes());
        dst[20..24].copy_from_slice(&self.total_bytes.to_le_bytes());
        dst[24..32].copy_from_slice(&self.generation.to_le_bytes());
        dst[32..36].copy_from_slice(&self.crc32.to_le_bytes());
        dst[36..40].copy_from_slice(&self.base_node_count.to_le_bytes());
        dst[40..44].copy_from_slice(&self.aux_offset.to_le_bytes());
        dst[44..48].copy_from_slice(&self.aux_byte_len.to_le_bytes());
        for i in 0..4 {
            dst[48 + i * 2..50 + i * 2].copy_from_slice(&self.oled.display_cutout_insets[i].to_le_bytes());
            dst[56 + i * 2..58 + i * 2].copy_from_slice(&self.oled.corner_radii_px[i].to_le_bytes());
        }
        dst[64..66].copy_from_slice(&self.oled.aod_pixel_shift[0].to_le_bytes());
        dst[66..68].copy_from_slice(&self.oled.aod_pixel_shift[1].to_le_bytes());
        dst[68..70].copy_from_slice(&self.oled.refresh_hz.to_le_bytes());
        dst[70..72].copy_from_slice(&self.oled.oled_flags.to_le_bytes());
        dst[72..76].copy_from_slice(&self.oled.viewport_px[0].to_le_bytes());
        dst[76..80].copy_from_slice(&self.oled.viewport_px[1].to_le_bytes());
        for i in 0..VUROSOA2_COLUMN_COUNT {
            dst[128 + i * 4..132 + i * 4].copy_from_slice(&self.col_offsets[i].to_le_bytes());
            dst[192 + i * 4..196 + i * 4].copy_from_slice(&self.col_byte_lens[i].to_le_bytes());
        }
    }

    pub fn parse(src: &[u8]) -> Result<Self, VuroSoa2Error> {
        if src.len() < VUROSOA2_HEADER_BYTES {
            return Err(VuroSoa2Error::TruncatedHeader);
        }
        if src[0..8] != VUROSOA2_MAGIC {
            return Err(VuroSoa2Error::BadMagic);
        }
        let version = u16::from_le_bytes([src[8], src[9]]);
        if version != VUROSOA2_VERSION {
            return Err(VuroSoa2Error::BadVersion(version));
        }
        let flags = u16::from_le_bytes([src[10], src[11]]);
        if (flags & !FLAG2_KNOWN_MASK) != 0 {
            return Err(VuroSoa2Error::UnknownFlags(flags));
        }
        let rd32 = |o: usize| u32::from_le_bytes([src[o], src[o + 1], src[o + 2], src[o + 3]]);
        let rd16 = |o: usize| u16::from_le_bytes([src[o], src[o + 1]]);
        let node_count = rd32(12);
        if node_count > VUROSOA2_MAX_NODES {
            return Err(VuroSoa2Error::TooManyNodes(node_count));
        }
        let dirty_count = rd32(16);
        let total_bytes = rd32(20);
        let generation = u64::from_le_bytes(src[24..32].try_into().unwrap());
        let crc32 = rd32(32);
        let base_node_count = rd32(36);
        let aux_offset = rd32(40);
        let aux_byte_len = rd32(44);
        let oled = OledDisplayHeader {
            display_cutout_insets: [rd16(48), rd16(50), rd16(52), rd16(54)],
            corner_radii_px: [rd16(56), rd16(58), rd16(60), rd16(62)],
            aod_pixel_shift: [rd16(64) as i16, rd16(66) as i16],
            refresh_hz: rd16(68),
            oled_flags: rd16(70),
            viewport_px: [rd32(72), rd32(76)],
        };
        let mut col_offsets = [0u32; VUROSOA2_COLUMN_COUNT];
        let mut col_byte_lens = [0u32; VUROSOA2_COLUMN_COUNT];
        for i in 0..VUROSOA2_COLUMN_COUNT {
            col_offsets[i] = rd32(128 + i * 4);
            col_byte_lens[i] = rd32(192 + i * 4);
        }
        Ok(Self {
            version,
            flags,
            node_count,
            dirty_count,
            total_bytes,
            generation,
            crc32,
            base_node_count,
            aux_offset,
            aux_byte_len,
            oled,
            col_offsets,
            col_byte_lens,
        })
    }
}

fn verify_row_valid(row: usize, r: &VuroSoa2Row) -> Result<(), VuroSoa2Error> {
    for (v, name) in [
        (r.pos_x, "pos_x"),
        (r.pos_y, "pos_y"),
        (r.width, "width"),
        (r.height, "height"),
        (r.opacity, "opacity"),
    ] {
        if !v.is_finite() {
            return Err(VuroSoa2Error::NonFiniteFloat { row, field: name });
        }
    }
    for v in r.transform_2d {
        if !v.is_finite() {
            return Err(VuroSoa2Error::NonFiniteFloat { row, field: "transform_2d" });
        }
    }
    for v in r.corner_radius {
        if !v.is_finite() {
            return Err(VuroSoa2Error::NonFiniteFloat { row, field: "corner_radius" });
        }
    }
    for v in r.border_shadow {
        if !v.is_finite() {
            return Err(VuroSoa2Error::NonFiniteFloat { row, field: "border_shadow" });
        }
    }
    for v in r.clip_scroll {
        if !v.is_finite() {
            return Err(VuroSoa2Error::NonFiniteFloat { row, field: "clip_scroll" });
        }
    }
    if r.width < 0.0 || r.height < 0.0 {
        return Err(VuroSoa2Error::NegativeDimension { row });
    }
    Ok(())
}

/// Iterative parent-DAG cycle detector (`O(N)`, zero recursion stack overflow risk).
pub fn verify_parent_dag(n: usize, parent_of: impl Fn(usize) -> u32) -> Result<(), VuroSoa2Error> {
    let mut state = vec![0u8; n]; // 0=unvisited, 1=visiting, 2=done
    let mut stack = Vec::new();
    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        let mut cur = start;
        loop {
            if state[cur] == 1 {
                return Err(VuroSoa2Error::ParentCycle { row: cur });
            }
            if state[cur] == 2 {
                break;
            }
            state[cur] = 1;
            stack.push(cur);
            let p = parent_of(cur);
            if p == VUROSOA2_ROOT_PARENT {
                break;
            }
            let pi = p as usize;
            if pi >= n {
                return Err(VuroSoa2Error::ParentOutOfRange { row: cur, parent: p });
            }
            cur = pi;
        }
        while let Some(node) = stack.pop() {
            state[node] = 2;
        }
    }
    Ok(())
}

/// Encode a 16-column 64B-aligned `VUROSOA2` scene buffer with OLED header & CRC-32.
pub fn encode_vurosoa2(
    rows: &[VuroSoa2Row],
    oled: OledDisplayHeader,
    generation: u64,
    dirty_count: u32,
    aux_bytes: &[u8],
) -> Result<Vec<u8>, VuroSoa2Error> {
    let n_u32 = u32::try_from(rows.len()).map_err(|_| VuroSoa2Error::TooManyNodes(u32::MAX))?;
    if n_u32 > VUROSOA2_MAX_NODES {
        return Err(VuroSoa2Error::TooManyNodes(n_u32));
    }
    for (i, r) in rows.iter().enumerate() {
        verify_row_valid(i, r)?;
    }
    verify_parent_dag(rows.len(), |i| rows[i].parent_idx)?;

    let mut col_offsets = [0u32; VUROSOA2_COLUMN_COUNT];
    let mut col_byte_lens = [0u32; VUROSOA2_COLUMN_COUNT];
    let mut cursor = VUROSOA2_HEADER_BYTES;
    for i in 0..VUROSOA2_COLUMN_COUNT {
        let raw_len = rows.len().checked_mul(COL2_ELEM_SIZES[i]).ok_or(VuroSoa2Error::SizeOverflow)?;
        col_offsets[i] = u32::try_from(cursor).map_err(|_| VuroSoa2Error::SizeOverflow)?;
        col_byte_lens[i] = u32::try_from(raw_len).map_err(|_| VuroSoa2Error::SizeOverflow)?;
        let slot = if raw_len == 0 {
            VUROSOA2_CACHE_LINE
        } else {
            align_up_64(raw_len).ok_or(VuroSoa2Error::SizeOverflow)?
        };
        cursor = cursor.checked_add(slot).ok_or(VuroSoa2Error::SizeOverflow)?;
    }

    let mut flags = FLAG2_DAG_VERIFIED | FLAG2_OLED_CUTOUT;
    if (oled.oled_flags & OLED_FLAG_AOD_LOW_POWER) != 0 {
        flags |= FLAG2_AOD_ACTIVE;
    }
    let (aux_offset, aux_byte_len) = if !aux_bytes.is_empty() {
        flags |= FLAG2_HAS_AUX;
        let alen = u32::try_from(aux_bytes.len()).map_err(|_| VuroSoa2Error::SizeOverflow)?;
        if alen > VUROSOA2_MAX_AUX_BYTES {
            return Err(VuroSoa2Error::AuxOutOfBounds);
        }
        let off = u32::try_from(cursor).map_err(|_| VuroSoa2Error::SizeOverflow)?;
        let slot = align_up_64(aux_bytes.len()).ok_or(VuroSoa2Error::SizeOverflow)?;
        cursor = cursor.checked_add(slot).ok_or(VuroSoa2Error::SizeOverflow)?;
        (off, alen)
    } else {
        (0, 0)
    };

    let total_bytes = u32::try_from(cursor).map_err(|_| VuroSoa2Error::SizeOverflow)?;
    let mut out = vec![0u8; cursor];
    let hdr = VuroSoa2Header {
        version: VUROSOA2_VERSION,
        flags,
        node_count: n_u32,
        dirty_count,
        total_bytes,
        generation,
        crc32: 0,
        base_node_count: n_u32,
        aux_offset,
        aux_byte_len,
        oled,
        col_offsets,
        col_byte_lens,
    };
    let mut hbuf = [0u8; VUROSOA2_HEADER_BYTES];
    hdr.write_into(&mut hbuf);
    out[..VUROSOA2_HEADER_BYTES].copy_from_slice(&hbuf);

    let o = col_offsets.map(|x| x as usize);
    for (i, r) in rows.iter().enumerate() {
        let (p4, p8, p16, p24) = (i * 4, i * 8, i * 16, i * 24);
        out[o[0] + p4..o[0] + p4 + 4].copy_from_slice(&r.node_id.to_le_bytes());
        out[o[1] + p4..o[1] + p4 + 4].copy_from_slice(&r.parent_idx.to_le_bytes());
        out[o[2] + p4..o[2] + p4 + 4].copy_from_slice(&r.kind_flags.to_le_bytes());
        out[o[3] + p4..o[3] + p4 + 4].copy_from_slice(&r.pos_x.to_bits().to_le_bytes());
        out[o[4] + p4..o[4] + p4 + 4].copy_from_slice(&r.pos_y.to_bits().to_le_bytes());
        out[o[5] + p4..o[5] + p4 + 4].copy_from_slice(&r.width.to_bits().to_le_bytes());
        out[o[6] + p4..o[6] + p4 + 4].copy_from_slice(&r.height.to_bits().to_le_bytes());
        out[o[7] + p4..o[7] + p4 + 4].copy_from_slice(&r.rgba_color.to_le_bytes());
        out[o[8] + p8..o[8] + p8 + 8].copy_from_slice(&r.style_text_ref.to_le_bytes());
        for k in 0..6 {
            out[o[9] + p24 + k * 4..o[9] + p24 + k * 4 + 4]
                .copy_from_slice(&r.transform_2d[k].to_bits().to_le_bytes());
        }
        for k in 0..4 {
            out[o[10] + p16 + k * 4..o[10] + p16 + k * 4 + 4]
                .copy_from_slice(&r.corner_radius[k].to_bits().to_le_bytes());
            out[o[11] + p16 + k * 4..o[11] + p16 + k * 4 + 4]
                .copy_from_slice(&r.border_shadow[k].to_bits().to_le_bytes());
            out[o[12] + p16 + k * 4..o[12] + p16 + k * 4 + 4]
                .copy_from_slice(&r.clip_scroll[k].to_bits().to_le_bytes());
        }
        out[o[13] + p8..o[13] + p8 + 8].copy_from_slice(&r.texture_dmabuf.to_le_bytes());
        out[o[14] + p8..o[14] + p8 + 8]
            .copy_from_slice(&pack_opacity_zindex(r.opacity, r.z_index).to_le_bytes());
        out[o[15] + p8..o[15] + p8 + 8]
            .copy_from_slice(&pack_a11y_hit(r.a11y_role, r.a11y_state, r.hit_test_mask).to_le_bytes());
    }
    if !aux_bytes.is_empty() {
        out[aux_offset as usize..aux_offset as usize + aux_bytes.len()].copy_from_slice(aux_bytes);
    }
    let crc = compute_vurosoa2_crc32(&out);
    out[32..36].copy_from_slice(&crc.to_le_bytes());
    Ok(out)
}

/// Zero-copy verified view directly borrowing a `VUROSOA2` byte buffer (0 marshaling copies!).
#[derive(Debug, Clone)]
pub struct VuroSoa2View<'a> {
    buf: &'a [u8],
    header: VuroSoa2Header,
}

impl<'a> VuroSoa2View<'a> {
    pub fn parse(buf: &'a [u8]) -> Result<Self, VuroSoa2Error> {
        let header = VuroSoa2Header::parse(buf)?;
        if header.total_bytes as usize != buf.len() {
            return Err(VuroSoa2Error::TotalBytesMismatch {
                header: header.total_bytes,
                actual: buf.len(),
            });
        }
        let got_crc = compute_vurosoa2_crc32(buf);
        if got_crc != header.crc32 {
            return Err(VuroSoa2Error::Crc32Mismatch {
                expected: header.crc32,
                got: got_crc,
            });
        }

        // Verify exact 16-column 64B alignment & strict pairwise disjoint spans (`ZBusProtocol.vurosoa2_columns_pairwise_disjoint`)
        let n = header.node_count as usize;
        let mut spans: Vec<(usize, usize)> = Vec::with_capacity(VUROSOA2_COLUMN_COUNT + 1);
        for i in 0..VUROSOA2_COLUMN_COUNT {
            let off = header.col_offsets[i] as usize;
            let len = header.col_byte_lens[i] as usize;
            let exp_len = n.checked_mul(COL2_ELEM_SIZES[i]).ok_or(VuroSoa2Error::SizeOverflow)?;
            if len != exp_len {
                return Err(VuroSoa2Error::ColumnLenMismatch {
                    col: i,
                    expected: exp_len as u32,
                    got: len as u32,
                });
            }
            if off < VUROSOA2_HEADER_BYTES || off % VUROSOA2_CACHE_LINE != 0 {
                return Err(VuroSoa2Error::ColumnNotAligned64 { col: i, offset: off as u32 });
            }
            let span_len = len.max(VUROSOA2_CACHE_LINE);
            let end = off.checked_add(span_len).ok_or(VuroSoa2Error::ColumnOutOfBounds {
                col: i,
                offset: off as u32,
                len: len as u32,
            })?;
            if end > buf.len() {
                return Err(VuroSoa2Error::ColumnOutOfBounds {
                    col: i,
                    offset: off as u32,
                    len: len as u32,
                });
            }
            spans.push((off, end));
        }
        if (header.flags & FLAG2_HAS_AUX) != 0 {
            let off = header.aux_offset as usize;
            let len = header.aux_byte_len as usize;
            if off < VUROSOA2_HEADER_BYTES || off % VUROSOA2_CACHE_LINE != 0 || off.saturating_add(len) > buf.len() {
                return Err(VuroSoa2Error::AuxOutOfBounds);
            }
            spans.push((off, off + len.max(VUROSOA2_CACHE_LINE)));
        }
        spans.sort_unstable_by_key(|&(s, _)| s);
        for w in spans.windows(2) {
            if w[0].1 > w[1].0 {
                return Err(VuroSoa2Error::OverlappingSpans);
            }
        }

        let view = Self { buf, header };
        for i in 0..n {
            let row = view.row(i).unwrap();
            verify_row_valid(i, &row)?;
        }
        verify_parent_dag(n, |i| view.col_u32(Col2Id::ParentIdx, i))?;
        Ok(view)
    }

    pub fn header(&self) -> &VuroSoa2Header {
        &self.header
    }

    pub fn node_count(&self) -> usize {
        self.header.node_count as usize
    }

    /// Direct zero-copy slice of any of the 16 64B-aligned columns.
    pub fn column_bytes(&self, col: Col2Id) -> &'a [u8] {
        let i = col.index();
        let off = self.header.col_offsets[i] as usize;
        let len = self.header.col_byte_lens[i] as usize;
        &self.buf[off..off + len]
    }

    pub fn aux_bytes(&self) -> &'a [u8] {
        if (self.header.flags & FLAG2_HAS_AUX) == 0 {
            &[]
        } else {
            let o = self.header.aux_offset as usize;
            let l = self.header.aux_byte_len as usize;
            &self.buf[o..o + l]
        }
    }

    fn col_u32(&self, col: Col2Id, idx: usize) -> u32 {
        let s = self.column_bytes(col);
        let p = idx * 4;
        u32::from_le_bytes([s[p], s[p + 1], s[p + 2], s[p + 3]])
    }

    fn col_f32(&self, col: Col2Id, idx: usize) -> f32 {
        f32::from_bits(self.col_u32(col, idx))
    }

    fn col_u64(&self, col: Col2Id, idx: usize) -> u64 {
        let s = self.column_bytes(col);
        let p = idx * 8;
        u64::from_le_bytes(s[p..p + 8].try_into().unwrap())
    }

    pub fn row(&self, idx: usize) -> Option<VuroSoa2Row> {
        if idx >= self.node_count() {
            return None;
        }
        let read_f32_arr = |col: Col2Id, k: usize, n: usize| -> Vec<f32> {
            let s = self.column_bytes(col);
            let base = k * n * 4;
            (0..n)
                .map(|j| f32::from_bits(u32::from_le_bytes(s[base + j * 4..base + j * 4 + 4].try_into().unwrap())))
                .collect()
        };
        let t = read_f32_arr(Col2Id::Transform2d, idx, 6);
        let cr = read_f32_arr(Col2Id::CornerRadius, idx, 4);
        let bs = read_f32_arr(Col2Id::BorderShadow, idx, 4);
        let cs = read_f32_arr(Col2Id::ClipScroll, idx, 4);
        let (opacity, z_index) = unpack_opacity_zindex(self.col_u64(Col2Id::OpacityZIndex, idx));
        let (a11y_role, a11y_state, hit_test_mask) = unpack_a11y_hit(self.col_u64(Col2Id::A11yRoleState, idx));
        Some(VuroSoa2Row {
            node_id: self.col_u32(Col2Id::NodeId, idx),
            parent_idx: self.col_u32(Col2Id::ParentIdx, idx),
            kind_flags: self.col_u32(Col2Id::KindFlags, idx),
            pos_x: self.col_f32(Col2Id::PosX, idx),
            pos_y: self.col_f32(Col2Id::PosY, idx),
            width: self.col_f32(Col2Id::Width, idx),
            height: self.col_f32(Col2Id::Height, idx),
            rgba_color: self.col_u32(Col2Id::RgbaColor, idx),
            style_text_ref: self.col_u64(Col2Id::StyleTextRef, idx),
            transform_2d: [t[0], t[1], t[2], t[3], t[4], t[5]],
            corner_radius: [cr[0], cr[1], cr[2], cr[3]],
            border_shadow: [bs[0], bs[1], bs[2], bs[3]],
            clip_scroll: [cs[0], cs[1], cs[2], cs[3]],
            texture_dmabuf: self.col_u64(Col2Id::TextureDmaBuf, idx),
            opacity,
            z_index,
            a11y_role,
            a11y_state,
            hit_test_mask,
        })
    }
}
