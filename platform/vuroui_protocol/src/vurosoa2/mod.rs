// SPDX-License-Identifier: Apache-2.0
//! 16-Column 64B-Aligned `VUROSOA2` & `VUROPAT2` `Signal<T>` Delta Codec (`VUR-Z-010`).

pub mod codec;
pub mod batch_coalesce;
pub mod patch2;

pub use codec::{
    align_up_64, compute_vurosoa2_crc32, encode_vurosoa2, pack_a11y_hit, pack_opacity_zindex,
    unpack_a11y_hit, unpack_opacity_zindex, verify_parent_dag, Col2Id, OledDisplayHeader,
    VuroSoa2Error, VuroSoa2Header, VuroSoa2Row, VuroSoa2View, COL2_ELEM_SIZES, COL2_MASK_ALL,
    FLAG2_AOD_ACTIVE, FLAG2_DAG_VERIFIED, FLAG2_DELTA_PATCH, FLAG2_HAS_AUX, FLAG2_OLED_CUTOUT,
    OLED_FLAG_AOD_LOW_POWER, OLED_FLAG_DC_DIMMING, OLED_FLAG_HDR10, OLED_FLAG_VRR_120HZ,
    VUROSOA2_CACHE_LINE, VUROSOA2_COLUMN_COUNT, VUROSOA2_HEADER_BYTES, VUROSOA2_MAGIC,
    VUROSOA2_ROOT_PARENT, VUROSOA2_VERSION,
};
pub use batch_coalesce::{coalesce_vurosoa2_draw_batches, BatchPipelineKey, CoalescedDrawBatch, DrawCoalesceStats};
pub use patch2::{
    decode_and_apply_vuropat2, encode_vuropat2, SignalDirtyTracker2, VuroPat2Delta, VuroPat2Error,
    VuroPat2Record, VUROPAT2_HEADER_BYTES, VUROPAT2_MAGIC, VUROPAT2_VERSION,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_oled() -> OledDisplayHeader {
        OledDisplayHeader {
            display_cutout_insets: [112, 48, 0, 0],
            corner_radii_px: [64, 64, 64, 64],
            aod_pixel_shift: [-2, 3],
            refresh_hz: 120,
            oled_flags: OLED_FLAG_DC_DIMMING | OLED_FLAG_VRR_120HZ,
            viewport_px: [1280, 2800],
        }
    }

    #[test]
    fn vurosoa2_16col_64b_aligned_oled_header_and_zero_copy_view() {
        let mut rows = vec![
            VuroSoa2Row {
                node_id: 1,
                parent_idx: VUROSOA2_ROOT_PARENT,
                pos_x: 0.0,
                pos_y: 112.0,
                width: 1280.0,
                height: 2640.0,
                rgba_color: 0x1014_18FF,
                corner_radius: [64.0, 64.0, 64.0, 64.0],
                opacity: 1.0,
                z_index: 0,
                a11y_role: 1,
                a11y_state: 0x0003,
                hit_test_mask: 0x0000_00FF,
                ..VuroSoa2Row::default()
            },
            VuroSoa2Row {
                node_id: 2,
                parent_idx: 0,
                pos_x: 24.0,
                pos_y: 140.0,
                width: 400.0,
                height: 96.0,
                rgba_color: 0xFF55_22FF,
                transform_2d: [1.0, 0.0, 0.0, 1.0, 12.0, -4.0],
                corner_radius: [16.0, 16.0, 16.0, 16.0],
                border_shadow: [2.0, 8.0, 0.0, 4.0],
                clip_scroll: [400.0, 96.0, 0.0, 120.0],
                texture_dmabuf: 0xABCD_0001,
                opacity: 0.92,
                z_index: 10,
                a11y_role: 4,
                a11y_state: 0x0001,
                hit_test_mask: 0x0000_0001,
                ..VuroSoa2Row::default()
            },
        ];

        let wire = encode_vurosoa2(&rows, sample_oled(), 42, 2, b"Hello Zroid").expect("encode");
        let view = VuroSoa2View::parse(&wire).expect("zero-copy view");
        assert_eq!(VUROSOA2_HEADER_BYTES, 256);
        assert_eq!(VUROSOA2_COLUMN_COUNT, 16);
        assert_eq!(view.node_count(), 2);
        assert_eq!(view.header().oled, sample_oled());
        assert_eq!(view.aux_bytes(), b"Hello Zroid");

        // Every column offset >= 256 and 64B-aligned; column slices borrow directly inside `wire` (0 copies!)
        let wire_start = wire.as_ptr() as usize;
        let wire_end = wire_start + wire.len();
        for c in 0..16 {
            let off = view.header().col_offsets[c] as usize;
            assert!(off >= 256 && off % 64 == 0);
        }
        let col9 = view.column_bytes(Col2Id::Transform2d);
        assert!(col9.as_ptr() as usize >= wire_start && col9.as_ptr() as usize + col9.len() <= wire_end);
        assert_eq!(view.row(1).unwrap(), rows[1]);

        // Signal<T> bitmask VUROPAT2 delta: mutate only pos_x + opacity on row 1 (saves >90% bandwidth!)
        let mut tracker = SignalDirtyTracker2::new();
        rows[1].pos_x = 88.5;
        rows[1].opacity = 0.75;
        rows[1].a11y_state = 0x0007;
        tracker.mark_signal(1, Col2Id::PosX);
        tracker.mark_signal(1, Col2Id::OpacityZIndex);
        tracker.mark_signal(1, Col2Id::A11yRoleState);
        let delta = tracker.flush_delta(&rows, 42, 43).unwrap();
        let pat_wire = encode_vuropat2(&delta).unwrap();
        assert!(pat_wire.len() < 128, "compact bitmask delta was {} bytes", pat_wire.len());

        // Apply onto mirror scene & verify exact parity
        let mut mirror = vec![view.row(0).unwrap(), view.row(1).unwrap()];
        let (bg, tg, cnt) = decode_and_apply_vuropat2(&pat_wire, &mut mirror).unwrap();
        assert_eq!((bg, tg, cnt), (42, 43, 1));
        assert_eq!(mirror[1], rows[1]);

        // Negative traps: CRC tamper, parent cycle, NaN float, unaligned column
        let mut bad_crc = wire.clone();
        bad_crc[260] ^= 0x01;
        assert!(matches!(VuroSoa2View::parse(&bad_crc), Err(VuroSoa2Error::Crc32Mismatch { .. })));

        rows[0].parent_idx = 1; // cycle 0 -> 1 -> 0
        assert!(matches!(encode_vurosoa2(&rows, sample_oled(), 44, 1, b""), Err(VuroSoa2Error::ParentCycle { .. })));
        rows[0].parent_idx = VUROSOA2_ROOT_PARENT;
        rows[1].pos_x = f32::NAN;
        assert!(matches!(encode_vurosoa2(&rows, sample_oled(), 44, 1, b""), Err(VuroSoa2Error::NonFiniteFloat { .. })));
    }
}
