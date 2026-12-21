// SPDX-License-Identifier: Apache-2.0
//! CLI conformance probe for the `VUROSOA1` columnar scene protocol (`PLT-026`).

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::mem::size_of;
use std::process::ExitCode;
use std::time::Instant;

use vuro_host_abi_v2::shm::ShmRegion;
use vuro_host_abi_v2::{VuroBufferLeaseV2, VuroShmRingHdr, VURO_CAP_BUF_ALL, VURO_CAP_BUF_READ};
use vuro_vuroui_protocol::soa_codec::{OFF_COL_OFFSETS, OFF_CRC32, OFF_HEADER_PAD};
use vuro_vuroui_protocol::{
    compute_header_crc32, decode_scene, pack_dirty_patch, pack_sparse_delta_vurosoa1,
    DecodeOptions, DirtyPatchV1, LeaseFrameError, ReactiveGraph, SceneDirtyTracker,
    SceneLeaseChannel, SceneLeaseSlot, SceneNodeRow, SignalError, SoaCodecError, SoaScene,
    WidgetKind, CACHE_LINE_BYTES, COLUMN_COUNT, HEADER_LEN, NODE_VISIBLE, ROOT_PARENT,
    VUROSOA1_VERSION,
};

fn build_demo_scene(count: u32) -> SoaScene {
    let mut scene = SoaScene::with_capacity(count as usize);
    scene.generation = 1;
    let label = scene.intern_aux_bytes(b"vuro-ui-root").expect("intern aux");
    for i in 0..count {
        let parent = if i == 0 { ROOT_PARENT } else { (i - 1) / 4 };
        let style = if i == 0 { label.to_raw() } else { (i as u64) + 1 };
        let row = SceneNodeRow::new(
            1000 + i,
            parent,
            if i == 0 { WidgetKind::Container } else { WidgetKind::ListRow },
            NODE_VISIBLE,
            [(i % 16) as f32 * 12.0, (i / 16) as f32 * 24.0, 120.0, 22.0],
            0x2040_60FFu32.wrapping_add(i),
            style,
        );
        scene.push_node(row).expect("valid demo node");
    }
    scene
}

fn reseal(buf: &mut [u8]) {
    let crc = compute_header_crc32(buf);
    buf[OFF_CRC32..OFF_CRC32 + 4].copy_from_slice(&crc.to_le_bytes());
}

fn run_selftest() -> Result<String, String> {
    const N: u32 = 10_000;
    const MUTATED: u32 = 32;
    let mut scene = build_demo_scene(N);
    let mut mirror_patch = scene.clone();
    let mut mirror_delta = scene.clone();

    let t_enc = Instant::now();
    let encoded_10k = scene.encode().map_err(|e| format!("encode 10k: {e}"))?;
    let encode_us = t_enc.elapsed().as_micros();

    let t_dec = Instant::now();
    let decoded_10k = decode_scene(&encoded_10k).map_err(|e| format!("decode 10k: {e}"))?;
    let decode_us = t_dec.elapsed().as_micros();
    assert_eq!(decoded_10k.node_count(), N as usize);

    let base_gen = scene.generation;
    scene.bump_generation();
    let mut tracker = SceneDirtyTracker::new(N as usize);
    for k in 0..MUTATED {
        let idx = (k * 251) as usize % (N as usize);
        scene.x[idx] += 7.5;
        scene.rgba_color[idx] ^= 0x00FF_0000;
        tracker.mark(idx as u32, vuro_vuroui_protocol::COL_MASK_X | vuro_vuroui_protocol::COL_MASK_RGBA_COLOR);
    }
    scene.dirty_count = tracker.dirty_count() as u32;
    let patch_bytes = pack_dirty_patch(&scene, &tracker, base_gen)
        .and_then(|p| p.encode_bytes())
        .map_err(|e| format!("pack patch: {e}"))?;
    let decoded_patch = DirtyPatchV1::decode_bytes(&patch_bytes).map_err(|e| format!("decode patch: {e}"))?;
    mirror_patch.apply_dirty_patch(&decoded_patch).map_err(|e| format!("apply patch 1: {e}"))?;
    mirror_patch.apply_dirty_patch(&decoded_patch).map_err(|e| format!("apply patch 2: {e}"))?;
    let dirty_patch_eq = mirror_patch.bit_eq(&scene);

    let delta_bytes = pack_sparse_delta_vurosoa1(&scene, &tracker, base_gen)
        .map_err(|e| format!("pack delta: {e}"))?;
    let delta_view = decode_scene(&delta_bytes).map_err(|e| format!("decode delta: {e}"))?;
    mirror_delta.apply_delta_vurosoa1(&delta_view).map_err(|e| format!("apply delta: {e}"))?;
    let sparse_delta_eq = mirror_delta.bit_eq(&scene);

    let small = build_demo_scene(32).encode().map_err(|e| format!("encode small: {e}"))?;
    let col_off = |c: usize| u64::from_le_bytes(small[OFF_COL_OFFSETS + c * 8..OFF_COL_OFFSETS + c * 8 + 8].try_into().unwrap()) as usize;
    let tamper = |do_reseal: bool, f: &dyn Fn(&mut [u8])| {
        let mut b = small.clone();
        f(&mut b);
        if do_reseal { reseal(&mut b); }
        decode_scene(&b).err()
    };
    let overlap_rejected = matches!(tamper(true, &|b| b[OFF_COL_OFFSETS + 8..OFF_COL_OFFSETS + 16].copy_from_slice(&(col_off(0) as u64).to_le_bytes())), Some(SoaCodecError::OverlappingColumns { .. }));
    let unaligned_rejected = matches!(tamper(true, &|b| b[OFF_COL_OFFSETS..OFF_COL_OFFSETS + 8].copy_from_slice(&196u64.to_le_bytes())), Some(SoaCodecError::UnalignedColumnOffset { .. }));
    let overflow_rejected = matches!(tamper(true, &|b| b[OFF_COL_OFFSETS..OFF_COL_OFFSETS + 8].copy_from_slice(&(u64::MAX & !63).to_le_bytes())), Some(SoaCodecError::ArithmeticOverflow { .. }));
    let nan_rejected = matches!(tamper(true, &|b| b[col_off(3)..col_off(3) + 4].copy_from_slice(&f32::NAN.to_bits().to_le_bytes())), Some(SoaCodecError::NonFiniteFloat { .. }));
    let neg_dim_rejected = matches!(tamper(true, &|b| b[col_off(5)..col_off(5) + 4].copy_from_slice(&(-1.0f32).to_bits().to_le_bytes())), Some(SoaCodecError::NegativeDimension { .. }));
    let cycle_rejected = matches!(tamper(true, &|b| { let p = col_off(1); for (i, v) in [2u32, 0, 1].into_iter().enumerate() { b[p + i * 4..p + i * 4 + 4].copy_from_slice(&v.to_le_bytes()); } }), Some(SoaCodecError::ParentCycle { .. }));
    let crc_flip_rejected = matches!(tamper(false, &|b| b[OFF_HEADER_PAD - 1] ^= 0x01), Some(SoaCodecError::CrcMismatch { .. }));

    let shm = ShmRegion::new_anonymous(8192).map_err(|e| format!("shm: {e:?}"))?;
    let writer = SceneLeaseSlot::init_resizable(&shm, 7, 0, 64, 4096, VURO_CAP_BUF_ALL)
        .map_err(|e| format!("lease init: {e}"))?;
    let reader = SceneLeaseSlot::attach(&shm, 7, 0, VURO_CAP_BUF_READ)
        .map_err(|e| format!("lease attach: {e}"))?;
    let env1 = writer.publish(&small).map_err(|e| format!("publish 1: {e}"))?;
    let vls2_roundtrip_ok = reader.read_copy_out(&env1, DecodeOptions::default()).is_ok();
    let env2 = writer.publish(&small).map_err(|e| format!("publish 2: {e}"))?;
    let vls2_stale_epoch_rejected = matches!(
        reader.read_copy_out(&env1, DecodeOptions::default()),
        Err(LeaseFrameError::StaleEpoch { .. })
    );
    writer.overwrite_in_place(HEADER_LEN, &[0xFF]).map_err(|e| format!("overwrite: {e}"))?;
    let vls2_mutation_crc_rejected = matches!(
        reader.read_copy_out(&env2, DecodeOptions::default()),
        Err(LeaseFrameError::CrcMismatch { .. })
    );
    writer.detach().map_err(|e| format!("detach: {e}"))?;
    let vls2_detached_rejected = matches!(
        reader.read_copy_out(&env2, DecodeOptions::default()),
        Err(LeaseFrameError::Lease(vuro_host_abi_v2::lease_v2::LeaseV2Error::Detached))
    );

    let chan = SceneLeaseChannel::new(4, 2, 4096).map_err(|e| format!("channel: {e}"))?;
    chan.publish(0, &small).map_err(|e| format!("chan pub: {e}"))?;
    let vuroring_channel_ok = chan.try_recv(DecodeOptions::default()).map(|f| f.header.node_count == 32).unwrap_or(false);

    let mut g = ReactiveGraph::<i64>::new();
    let a = g.create_signal(10);
    let b = g.create_derived(vec![a.key()], |v| v[0] * 2).map_err(|e| format!("{e}"))?;
    let c = g.create_derived(vec![a.key()], |v| v[0] + 5).map_err(|e| format!("{e}"))?;
    let d = g.create_derived(vec![b.key(), c.key()], |v| v[0] + v[1]).map_err(|e| format!("{e}"))?;
    g.set(a, 20).map_err(|e| format!("{e}"))?;
    g.flush().map_err(|e| format!("{e}"))?;
    let diamond_recomputations = g.recompute_count(d).map_err(|e| format!("{e}"))? - 1;
    let signal_cycle_rejected = matches!(g.set_derived_deps(b, vec![d.key()]), Err(SignalError::SignalCycle { .. }));

    let flags = [
        dirty_patch_eq, sparse_delta_eq, overlap_rejected, unaligned_rejected, overflow_rejected,
        nan_rejected, neg_dim_rejected, cycle_rejected, crc_flip_rejected, vls2_roundtrip_ok,
        vls2_stale_epoch_rejected, vls2_mutation_crc_rejected, vls2_detached_rejected,
        vuroring_channel_ok, diamond_recomputations == 1, signal_cycle_rejected,
    ];
    let passed = flags.iter().filter(|&&b| b).count();
    let ratio = (patch_bytes.len() as f64) / (encoded_10k.len() as f64);
    let delta_ratio = (delta_bytes.len() as f64) / (encoded_10k.len() as f64);
    if passed != flags.len() {
        return Err(format!("selftest failed: {passed}/{} checks passed", flags.len()));
    }
    Ok(format!(
        "{{\"status\":\"ok\",\"protocol\":\"VUROSOA1\",\"version\":{VUROSOA1_VERSION},\
\"header_bytes\":{HEADER_LEN},\"cache_line_bytes\":{CACHE_LINE_BYTES},\"columns\":{COLUMN_COUNT},\
\"vls2_struct_bytes\":{},\"vuroring_hdr_bytes\":{},\
\"nodes_benchmarked\":{N},\"full_10k_bytes\":{},\"encode_10k_nodes_us\":{encode_us},\
\"decode_10k_nodes_us\":{decode_us},\"dirty_nodes_mutated\":{MUTATED},\
\"dirty_patch_bytes\":{},\"sparse_delta_vurosoa1_bytes\":{},\
\"dirty_patch_ratio\":{ratio:.6},\"sparse_delta_ratio\":{delta_ratio:.6},\
\"dirty_patch_equivalent\":{dirty_patch_eq},\"sparse_delta_equivalent\":{sparse_delta_eq},\
\"overlap_rejected\":{overlap_rejected},\"unaligned_rejected\":{unaligned_rejected},\
\"overflow_rejected\":{overflow_rejected},\"nan_rejected\":{nan_rejected},\
\"negative_dim_rejected\":{neg_dim_rejected},\"cycle_rejected\":{cycle_rejected},\
\"crc_flip_rejected\":{crc_flip_rejected},\"vls2_roundtrip_ok\":{vls2_roundtrip_ok},\
\"vls2_detached_rejected\":{vls2_detached_rejected},\
\"vls2_stale_epoch_rejected\":{vls2_stale_epoch_rejected},\
\"vls2_mutation_crc_rejected\":{vls2_mutation_crc_rejected},\
\"vuroring_channel_ok\":{vuroring_channel_ok},\
\"diamond_recomputations\":{diamond_recomputations},\
\"signal_cycle_rejected\":{signal_cycle_rejected},\
\"checks_passed\":{passed},\"unsafe_code\":\"forbidden\",\
\"execution_mode\":\"live_in_process_map_shared\"}}",
        size_of::<VuroBufferLeaseV2>(),
        size_of::<VuroShmRingHdr>(),
        encoded_10k.len(),
        patch_bytes.len(),
        delta_bytes.len(),
    ))
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--selftest") => match run_selftest() {
            Ok(json) => { println!("{json}"); ExitCode::SUCCESS }
            Err(err) => { eprintln!("{{\"status\":\"error\",\"message\":\"{err}\"}}"); ExitCode::FAILURE }
        },
        Some("--verify") => match args.get(2) {
            Some(path) => match fs::read(path) {
                Ok(bytes) => match decode_scene(&bytes) {
                    Ok(view) => {
                        let h = view.header();
                        println!(
                            "{{\"status\":\"ok\",\"node_count\":{},\"dirty_count\":{},\"total_bytes\":{},\"generation\":{},\"is_delta\":{},\"has_aux_table\":{}}}",
                            h.node_count, h.dirty_count, h.total_bytes, h.generation, h.is_delta(), h.has_aux_table()
                        );
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        println!("{{\"status\":\"error\",\"error\":\"{e}\"}}");
                        ExitCode::FAILURE
                    }
                },
                Err(e) => {
                    eprintln!("{{\"status\":\"error\",\"error\":\"io: {e}\"}}");
                    ExitCode::FAILURE
                }
            },
            None => { eprintln!("usage: vuroui-proto-check --verify <file>"); ExitCode::FAILURE }
        },
        Some("--selftest-soa2") => {
            let rows = vec![vuro_vuroui_protocol::VuroSoa2Row {
                node_id: 1,
                parent_idx: vuro_vuroui_protocol::vurosoa2::VUROSOA2_ROOT_PARENT,
                pos_x: 0.0,
                pos_y: 44.0,
                width: 540.0,
                height: 1078.0,
                rgba_color: 0x1014_18FF,
                opacity: 1.0,
                ..vuro_vuroui_protocol::VuroSoa2Row::default()
            }];
            let oled = vuro_vuroui_protocol::OledDisplayHeader {
                display_cutout_insets: [44, 48, 0, 0],
                corner_radii_px: [32, 32, 32, 32],
                aod_pixel_shift: [0, 0],
                refresh_hz: 120,
                oled_flags: 0,
                viewport_px: [540, 1170],
            };
            match vuro_vuroui_protocol::encode_vurosoa2(&rows, oled, 1, 1, b"zroid")
                .and_then(|wire| vuro_vuroui_protocol::VuroSoa2View::parse(&wire).map(|v| (wire.len(), v.node_count())))
            {
                Ok((bytes, nodes)) => {
                    println!("{{\"status\":\"ok\",\"vurosoa2_bytes\":{bytes},\"nodes\":{nodes}}}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{{\"status\":\"error\",\"error\":\"{e:?}\"}}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("--emit-sample") => {
            let Some(path) = args.get(2) else {
                eprintln!("usage: vuroui-proto-check --emit-sample <file> [node_count]");
                return ExitCode::FAILURE;
            };
            let count = args.get(3).and_then(|s| s.parse::<u32>().ok()).unwrap_or(16);
            match build_demo_scene(count).encode().and_then(|b| {
                fs::write(path, b).map_err(|_| SoaCodecError::EncodedSizeOverflow)
            }) {
                Ok(()) => { println!("{{\"status\":\"ok\",\"node_count\":{count}}}"); ExitCode::SUCCESS }
                Err(e) => { eprintln!("{{\"status\":\"error\",\"error\":\"{e}\"}}"); ExitCode::FAILURE }
            }
        }
        _ => {
            eprintln!("usage: vuroui-proto-check [--selftest | --verify <file> | --emit-sample <file> [n]]");
            ExitCode::FAILURE
        }
    }
}
