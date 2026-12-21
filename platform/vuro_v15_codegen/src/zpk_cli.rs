// SPDX-License-Identifier: Apache-2.0
//! Live `.zpk` Packager & Fail-Closed Verifier (`VUR-Z-015`).
//!
//! Wires `VUR-Z-006` (`vuro_hardening::subpage_cage::SubpageCage`),
//! `VUR-Z-007` (`vrb2_veat` `112B` VRB2 header + `148B` Ed25519-signed VEAT + 32-bit ZCap),
//! and `VUR-Z-009` (`wasm32_simd128` fallback emitter) into the `vuro-build-zpk` CLI binary.

use std::fs;
use std::path::PathBuf;

use vuro_hardening::subpage_cage::{SubpageCage, MAX_MARGINAL_CAGE_BYTES};
use vuro_hardening::provision_zpk_subpage_cage;
use vuro_v15_unified::{compile_source, diagnostics_to_json};

use crate::vrb2_veat::{
    ct_eq, ed25519_public_key, pack_reconciled_vrb2, sha256, unpack_and_verify_reconciled_vrb2,
    PackSpec, TargetIsa, TierS2HostPool, TIER_S2_MIN_MEMORY_BYTES, VEAT_MIN_TRAILER_LEN_148,
    VRB2_HEADER_LEN_112, ZCAP_ALLOC, ZCAP_UI_VUROSOA2, ZCAP_ZBUS_RECV, ZCAP_ZBUS_SEND,
};
use crate::wasm32_simd128::{emit_wasm32_simd128, FreelistConfig};

/// Default sub-page tenant footprint provisioned during `.zpk` verification (`<= 12 KiB`).
pub const DEFAULT_ZPK_CAGE_BYTES: usize = 4096;
/// Backing slab size reserved for the `SubpageCage` verifier check (`256 KiB`).
pub const ZPK_VERIFY_SLAB_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct ZpkPackRequest {
    pub elf_bytes: Vec<u8>,
    pub app_id: String,
    pub zcap_mask: u32,
    pub sign_key_seed: [u8; 32],
    pub cage_bytes: usize,
    pub wasm_fallback_bytes: Option<Vec<u8>>,
    pub wasm_simd128_ops: usize,
}

#[derive(Debug, Clone)]
pub struct ZpkPackReport {
    pub zpk_bytes: Vec<u8>,
    pub app_id: String,
    pub target_isa: TargetIsa,
    pub header_bytes: usize,
    pub veat_trailer_bytes: usize,
    pub elf_bytes: usize,
    pub elf_sha256_hex: String,
    pub merkle_root_hex: String,
    pub sri_sha384: String,
    pub zcap_mask: u32,
    pub pubkey_hex: String,
    pub wasm_fallback_bytes: usize,
    pub wasm_simd128_ops: usize,
    pub cage_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct ZpkVerifyRequest {
    pub zpk_bytes: Vec<u8>,
    pub pubkey: [u8; 32],
    pub require_zcap: Option<u32>,
    pub cage_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct ZpkVerifyReport {
    pub app_id: String,
    pub target_isa: TargetIsa,
    pub header_bytes: usize,
    pub veat_trailer_bytes: usize,
    pub elf_bytes: usize,
    pub elf_sha256_hex: String,
    pub merkle_root_hex: String,
    pub sri_sha384: String,
    pub granted_zcap: u32,
    pub required_zcap: u32,
    pub cage_slot_id: u32,
    pub cage_gen_tag: u32,
    pub cage_mte_tag: u8,
    pub cage_marginal_bytes: usize,
    pub cage_out_of_band: bool,
    pub wasm_fallback_bytes: usize,
    pub wasm_fallback_verified: bool,
    pub hostpool_instance_id: u32,
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn parse_hex_32(raw: &str, label: &str) -> Result<[u8; 32], String> {
    let s = raw.trim().strip_prefix("0x").or_else(|| raw.trim().strip_prefix("0X")).unwrap_or(raw.trim());
    if s.len() != 64 {
        return Err(format!("{label}: expected 64 hex chars (32 bytes), got {} chars", s.len()));
    }
    let mut out = [0u8; 32];
    let bytes = s.as_bytes();
    for i in 0..32 {
        let hi = hex_nibble(bytes[2 * i]).ok_or_else(|| format!("{label}: invalid hex char"))?;
        let lo = hex_nibble(bytes[2 * i + 1]).ok_or_else(|| format!("{label}: invalid hex char"))?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn parse_zcap_u32(raw: &str, label: &str) -> Result<u32, String> {
    let t = raw.trim();
    let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    if hex.is_empty() || hex.len() > 8 {
        return Err(format!("{label}: invalid 32-bit hex mask `{raw}`"));
    }
    u32::from_str_radix(hex, 16).map_err(|_| format!("{label}: invalid 32-bit hex mask `{raw}`"))
}

pub fn derive_zpk_pubkey_hex(seed_hex: &str) -> Result<String, String> {
    let seed = parse_hex_32(seed_hex, "sign-key")?;
    Ok(hex_lower(&ed25519_public_key(&seed)))
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn extract_json_str(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let idx = json.find(&pat)?;
    let rest = &json[idx + pat.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn isa_name(isa: TargetIsa) -> &'static str {
    match isa {
        TargetIsa::Wasm32MvpSimd => "wasm32-simd128",
        TargetIsa::NativeAotArm64 => "aarch64-elf",
        TargetIsa::NativeAotX86_64 => "x86_64-elf",
        TargetIsa::VuroHirBc => "vuro-hir-bc",
        TargetIsa::NativeAotRiscv64 => "riscv64-elf",
    }
}

/// Auto-detects `TargetIsa` from real ELF64 `e_machine` header or WebAssembly `\0asm` header.
pub fn detect_payload_isa(payload: &[u8]) -> Result<TargetIsa, String> {
    if payload.len() >= 20 && &payload[0..4] == b"\x7fELF" {
        let e_machine = u16::from_le_bytes([payload[18], payload[19]]);
        return match e_machine {
            62 => Ok(TargetIsa::NativeAotX86_64),
            183 => Ok(TargetIsa::NativeAotArm64),
            243 => Ok(TargetIsa::NativeAotRiscv64),
            other => Err(format!("unsupported ELF e_machine={other} (expected 62/x86_64, 183/arm64, or 243/rv64)")),
        };
    }
    if payload.len() >= 8 && &payload[0..8] == b"\0asm\x01\x00\x00\x00" {
        return Ok(TargetIsa::Wasm32MvpSimd);
    }
    Err("payload is neither a valid ELF64 binary (\\x7fELF) nor a valid Wasm32 binary (\\0asm)".into())
}

/// Packs a real ELF payload (plus optional Wasm32-SIMD128 fallback blob) into a signed `.zpk`
/// envelope (`112B` VRB2 header + payload + metadata + optional fallback + `148B` Ed25519 VEAT).
pub fn pack_zpk(req: &ZpkPackRequest) -> Result<ZpkPackReport, String> {
    if req.app_id.trim().is_empty() {
        return Err("app-id must be non-empty".into());
    }
    if req.cage_bytes == 0 || req.cage_bytes > MAX_MARGINAL_CAGE_BYTES {
        return Err(format!(
            "cage-bytes {} out of range (1..={})",
            req.cage_bytes, MAX_MARGINAL_CAGE_BYTES
        ));
    }
    let target_isa = detect_payload_isa(&req.elf_bytes)?;
    let elf_digest = sha256(&req.elf_bytes);
    let elf_sha256_hex = hex_lower(&elf_digest);

    let fallback_slice: &[u8] = match &req.wasm_fallback_bytes {
        Some(wb) => {
            if wb.len() < 8 || &wb[0..8] != b"\0asm\x01\x00\x00\x00" {
                return Err("wasm fallback blob does not start with \\0asm\\x01\\x00\\x00\\x00".into());
            }
            wb.as_slice()
        }
        None => b"",
    };
    let fallback_sha256_hex = if fallback_slice.is_empty() {
        String::new()
    } else {
        hex_lower(&sha256(fallback_slice))
    };

    let metadata = format!(
        "{{\"schema\":\"zroid.zpk.v1\",\"app_id\":\"{}\",\"target_isa\":\"{}\",\"elf_bytes\":{},\"elf_sha256\":\"{}\",\"zcap_mask\":\"0x{:08x}\",\"cage_bytes\":{},\"wasm_fallback_bytes\":{},\"wasm_fallback_sha256\":\"{}\",\"wasm_simd128_ops\":{}}}",
        json_escape(&req.app_id),
        isa_name(target_isa),
        req.elf_bytes.len(),
        elf_sha256_hex,
        req.zcap_mask,
        req.cage_bytes,
        fallback_slice.len(),
        fallback_sha256_hex,
        req.wasm_simd128_ops
    );

    let zpk_bytes = pack_reconciled_vrb2(&PackSpec {
        target_isa,
        zcap_mask: req.zcap_mask,
        payload: &req.elf_bytes,
        metadata: metadata.as_bytes(),
        sourcemap: fallback_slice,
        has_dwarf: false,
        canonical_veat_text: "",
        ed25519_seed: Some(&req.sign_key_seed),
    })
    .map_err(|e| format!("pack_reconciled_vrb2 failed: {e}"))?;

    let pubkey = ed25519_public_key(&req.sign_key_seed);
    let self_ver = unpack_and_verify_reconciled_vrb2(&zpk_bytes, Some(&pubkey))
        .map_err(|e| format!("internal self-verify failed: {e}"))?;

    Ok(ZpkPackReport {
        zpk_bytes,
        app_id: req.app_id.clone(),
        target_isa,
        header_bytes: VRB2_HEADER_LEN_112,
        veat_trailer_bytes: self_ver.trailer_len,
        elf_bytes: req.elf_bytes.len(),
        elf_sha256_hex,
        merkle_root_hex: hex_lower(&self_ver.header.merkle_root),
        sri_sha384: self_ver.sri_string,
        zcap_mask: req.zcap_mask,
        pubkey_hex: hex_lower(&pubkey),
        wasm_fallback_bytes: fallback_slice.len(),
        wasm_simd128_ops: req.wasm_simd128_ops,
        cage_bytes: req.cage_bytes,
    })
}

/// Verifies a `.zpk` envelope fail-closed:
/// 1. `112B VRB2` magic, version, flags, ISA payload header & constant-time SHA-384 SRI.
/// 2. `148B` Ed25519-signed `VEAT` capability trailer & Merkle root binding.
/// 3. Independent SHA-256 payload digest against Merkle root AND metadata `elf_sha256`.
/// 4. Optional `--require-zcap` bitmask subset check.
/// 5. Optional embedded Wasm32-SIMD128 fallback integrity check.
/// 6. Live `vuro_hardening::subpage_cage::SubpageCage` allocation (`<= 12 KiB` marginal footprint),
///    PAC + MTE + generation-tag readback, out-of-band metadata proof, and `TierS2HostPool` ZCap check.
pub fn verify_zpk(req: &ZpkVerifyRequest) -> Result<ZpkVerifyReport, String> {
    let ver = unpack_and_verify_reconciled_vrb2(&req.zpk_bytes, Some(&req.pubkey))
        .map_err(|e| format!("VRB2/VEAT verification failed: {e}"))?;

    if ver.veat.is_none() || ver.trailer_len < VEAT_MIN_TRAILER_LEN_148 {
        return Err("missing signed 148B VEAT capability trailer".into());
    }

    let elf_sha256 = sha256(&ver.payload);
    let meta_sha256 = sha256(&ver.metadata);
    let sm_sha256 = sha256(&ver.sourcemap);
    let mut merkle_in = [0u8; 96];
    merkle_in[0..32].copy_from_slice(&elf_sha256);
    merkle_in[32..64].copy_from_slice(&meta_sha256);
    merkle_in[64..96].copy_from_slice(&sm_sha256);
    let expected_merkle = sha256(&merkle_in);
    if !ct_eq(&expected_merkle, &ver.header.merkle_root) {
        return Err("SHA-256 Merkle root mismatch".into());
    }

    let elf_sha256_hex = hex_lower(&elf_sha256);
    let meta_str = std::str::from_utf8(&ver.metadata)
        .map_err(|_| "metadata section is not valid UTF-8".to_string())?;
    let app_id = extract_json_str(meta_str, "app_id")
        .ok_or_else(|| "metadata missing required app_id field".to_string())?;
    let meta_elf_sha = extract_json_str(meta_str, "elf_sha256")
        .ok_or_else(|| "metadata missing required elf_sha256 field".to_string())?;
    if !ct_eq(meta_elf_sha.as_bytes(), elf_sha256_hex.as_bytes()) {
        return Err("metadata elf_sha256 does not match payload SHA-256 digest".into());
    }

    let granted_zcap = ver.header.effect_mask as u32;
    let required_zcap = req.require_zcap.unwrap_or(0);
    if (granted_zcap & required_zcap) != required_zcap {
        let missing = required_zcap & !granted_zcap;
        return Err(format!(
            "ZCap capability check failed: granted=0x{granted_zcap:08x}, required=0x{required_zcap:08x}, missing=0x{missing:08x}"
        ));
    }

    let wasm_fallback_verified = if !ver.sourcemap.is_empty() {
        if ver.sourcemap.len() < 8 || &ver.sourcemap[0..8] != b"\0asm\x01\x00\x00\x00" {
            return Err("embedded wasm fallback blob has invalid \\0asm header".into());
        }
        let expected_fb = extract_json_str(meta_str, "wasm_fallback_sha256").unwrap_or_default();
        let actual_fb = hex_lower(&sm_sha256);
        if !ct_eq(expected_fb.as_bytes(), actual_fb.as_bytes()) {
            return Err("embedded wasm fallback SHA-256 mismatch".into());
        }
        true
    } else {
        false
    };

    let (mut cage, slot_ptr, stats): (SubpageCage, _, _) =
        provision_zpk_subpage_cage(ZPK_VERIFY_SLAB_BYTES, req.cage_bytes)
            .map_err(|e| format!("SubpageCage allocation failed: {e}"))?;
    let mut seal = [0u8; 40];
    seal[0..32].copy_from_slice(&elf_sha256);
    seal[32..40].copy_from_slice(&ver.header.effect_mask.to_le_bytes());
    cage.write_bytes(slot_ptr, &seal)
        .map_err(|e| format!("SubpageCage write failed: {e}"))?;
    let roundtrip = cage
        .read_bytes(slot_ptr, seal.len())
        .map_err(|e| format!("SubpageCage PAC/MTE readback failed: {e}"))?;
    if !ct_eq(&roundtrip, &seal) {
        return Err("SubpageCage readback digest mismatch".into());
    }
    let cage_out_of_band = cage.metadata_is_out_of_band();
    if !cage_out_of_band || stats.marginal_bytes_per_tenant > MAX_MARGINAL_CAGE_BYTES {
        return Err(format!(
            "SubpageCage invariant violated: oob={cage_out_of_band}, marginal={} > {}",
            stats.marginal_bytes_per_tenant, MAX_MARGINAL_CAGE_BYTES
        ));
    }

    let mut host_pool = TierS2HostPool::new(TIER_S2_MIN_MEMORY_BYTES * 2);
    let inst = host_pool
        .spawn(TIER_S2_MIN_MEMORY_BYTES, ver.header.effect_mask, 10_000, 16)
        .map_err(|e| format!("TierS2HostPool spawn failed: {e}"))?;
    let hostpool_instance_id = inst.instance_id;
    host_pool.release(inst);

    Ok(ZpkVerifyReport {
        app_id,
        target_isa: ver.header.target_isa,
        header_bytes: VRB2_HEADER_LEN_112,
        veat_trailer_bytes: ver.trailer_len,
        elf_bytes: ver.payload.len(),
        elf_sha256_hex,
        merkle_root_hex: hex_lower(&ver.header.merkle_root),
        sri_sha384: ver.sri_string,
        granted_zcap,
        required_zcap,
        cage_slot_id: slot_ptr.slot_id,
        cage_gen_tag: slot_ptr.gen_tag,
        cage_mte_tag: slot_ptr.mte_tag,
        cage_marginal_bytes: stats.marginal_bytes_per_tenant,
        cage_out_of_band,
        wasm_fallback_bytes: ver.sourcemap.len(),
        wasm_fallback_verified,
        hostpool_instance_id,
    })
}

fn emit_default_wasm_fallback(vuro_path: Option<&PathBuf>) -> Result<(Vec<u8>, usize), String> {
    let hir = if let Some(p) = vuro_path {
        let src = fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display()))?;
        Some(compile_source(&src).map_err(|ds| diagnostics_to_json(&ds))?)
    } else {
        None
    };
    let art = emit_wasm32_simd128(hir.as_ref(), FreelistConfig::default())?;
    Ok((art.bytes, art.simd128_ops_emitted))
}

fn next_arg<'a>(args: &'a [String], idx: &mut usize, flag: &str) -> Result<&'a str, String> {
    if *idx + 1 >= args.len() {
        return Err(format!("missing value for `{flag}`"));
    }
    *idx += 1;
    Ok(args[*idx].as_str())
}

/// Top-level CLI dispatcher for `vuro-build-zpk`.
pub fn run_zpk_cli(args: &[String]) -> Result<String, String> {
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        return Err(usage_text());
    };
    match cmd {
        "pack" => cmd_pack(&args[1..]),
        "verify" => cmd_verify(&args[1..]),
        "pubkey" => cmd_pubkey(&args[1..]),
        "selftest" => cmd_selftest(),
        "-h" | "--help" | "help" => Ok(usage_text()),
        other => Err(format!("unknown subcommand `{other}`\n{}", usage_text())),
    }
}

fn usage_text() -> String {
    [
        "usage:",
        "  vuro-build-zpk pack --elf <app.elf> --app-id <id> --zcap <hex_mask> --sign-key <seed_hex> --out <app.zpk> [--wasm-fallback <file.wasm> | --wasm-fallback-vuro <file.vuro> | --emit-wasm-fallback] [--cage-bytes <n>]",
        "  vuro-build-zpk verify --zpk <app.zpk> --pubkey <hex> [--require-zcap <hex>] [--cage-bytes <n>]",
        "  vuro-build-zpk pubkey --sign-key <seed_hex>",
        "  vuro-build-zpk selftest",
    ]
    .join("\n")
}

fn cmd_pack(args: &[String]) -> Result<String, String> {
    let mut elf_path: Option<PathBuf> = None;
    let mut app_id: Option<String> = None;
    let mut zcap_raw: Option<String> = None;
    let mut sign_key_raw: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut wasm_fb_path: Option<PathBuf> = None;
    let mut wasm_fb_vuro: Option<PathBuf> = None;
    let mut emit_wasm_fb = false;
    let mut cage_bytes = DEFAULT_ZPK_CAGE_BYTES;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--elf" => elf_path = Some(PathBuf::from(next_arg(args, &mut i, "--elf")?)),
            "--app-id" => app_id = Some(next_arg(args, &mut i, "--app-id")?.to_string()),
            "--zcap" => zcap_raw = Some(next_arg(args, &mut i, "--zcap")?.to_string()),
            "--sign-key" => sign_key_raw = Some(next_arg(args, &mut i, "--sign-key")?.to_string()),
            "--out" => out_path = Some(PathBuf::from(next_arg(args, &mut i, "--out")?)),
            "--wasm-fallback" => wasm_fb_path = Some(PathBuf::from(next_arg(args, &mut i, "--wasm-fallback")?)),
            "--wasm-fallback-vuro" => wasm_fb_vuro = Some(PathBuf::from(next_arg(args, &mut i, "--wasm-fallback-vuro")?)),
            "--emit-wasm-fallback" => emit_wasm_fb = true,
            "--cage-bytes" => {
                let v = next_arg(args, &mut i, "--cage-bytes")?;
                cage_bytes = v.parse::<usize>().map_err(|_| format!("invalid --cage-bytes `{v}`"))?;
            }
            other => return Err(format!("unknown option `{other}` for `pack`")),
        }
        i += 1;
    }

    let elf_p = elf_path.ok_or("pack requires --elf <app.elf>")?;
    let app_id = app_id.ok_or("pack requires --app-id <id>")?;
    let zcap_mask = parse_zcap_u32(&zcap_raw.ok_or("pack requires --zcap <hex_mask>")?, "--zcap")?;
    let sign_key_seed = parse_hex_32(&sign_key_raw.ok_or("pack requires --sign-key <seed_hex>")?, "--sign-key")?;
    let out_p = out_path.ok_or("pack requires --out <app.zpk>")?;

    let elf_bytes = fs::read(&elf_p).map_err(|e| format!("read {}: {e}", elf_p.display()))?;
    let (wasm_fallback_bytes, wasm_simd128_ops) = if let Some(p) = wasm_fb_path {
        let bytes = fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
        (Some(bytes), 0usize)
    } else if let Some(vp) = wasm_fb_vuro {
        let (b, ops) = emit_default_wasm_fallback(Some(&vp))?;
        (Some(b), ops)
    } else if emit_wasm_fb {
        let (b, ops) = emit_default_wasm_fallback(None)?;
        (Some(b), ops)
    } else {
        (None, 0usize)
    };

    let rep = pack_zpk(&ZpkPackRequest {
        elf_bytes,
        app_id,
        zcap_mask,
        sign_key_seed,
        cage_bytes,
        wasm_fallback_bytes,
        wasm_simd128_ops,
    })?;
    if let Some(parent) = out_p.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
    }
    fs::write(&out_p, &rep.zpk_bytes).map_err(|e| format!("write {}: {e}", out_p.display()))?;

    Ok(format!(
        "{{\"status\":\"ok\",\"cmd\":\"pack\",\"app_id\":\"{}\",\"target_isa\":\"{}\",\"header_bytes\":{},\"veat_trailer_bytes\":{},\"elf_bytes\":{},\"zpk_bytes\":{},\"elf_sha256\":\"{}\",\"merkle_root\":\"{}\",\"zcap_mask\":\"0x{:08x}\",\"pubkey\":\"{}\",\"sri\":\"{}\",\"wasm_fallback_bytes\":{},\"wasm_simd128_ops\":{},\"out\":\"{}\"}}",
        json_escape(&rep.app_id),
        isa_name(rep.target_isa),
        rep.header_bytes,
        rep.veat_trailer_bytes,
        rep.elf_bytes,
        rep.zpk_bytes.len(),
        rep.elf_sha256_hex,
        rep.merkle_root_hex,
        rep.zcap_mask,
        rep.pubkey_hex,
        rep.sri_sha384,
        rep.wasm_fallback_bytes,
        rep.wasm_simd128_ops,
        json_escape(&out_p.display().to_string()),
    ))
}

fn cmd_verify(args: &[String]) -> Result<String, String> {
    let mut zpk_path: Option<PathBuf> = None;
    let mut pubkey_raw: Option<String> = None;
    let mut require_zcap: Option<u32> = None;
    let mut cage_bytes = DEFAULT_ZPK_CAGE_BYTES;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--zpk" => zpk_path = Some(PathBuf::from(next_arg(args, &mut i, "--zpk")?)),
            "--pubkey" => pubkey_raw = Some(next_arg(args, &mut i, "--pubkey")?.to_string()),
            "--require-zcap" => {
                require_zcap = Some(parse_zcap_u32(next_arg(args, &mut i, "--require-zcap")?, "--require-zcap")?);
            }
            "--cage-bytes" => {
                let v = next_arg(args, &mut i, "--cage-bytes")?;
                cage_bytes = v.parse::<usize>().map_err(|_| format!("invalid --cage-bytes `{v}`"))?;
            }
            other => return Err(format!("unknown option `{other}` for `verify`")),
        }
        i += 1;
    }

    let zpk_p = zpk_path.ok_or("verify requires --zpk <app.zpk>")?;
    let pubkey = parse_hex_32(&pubkey_raw.ok_or("verify requires --pubkey <hex>")?, "--pubkey")?;
    let zpk_bytes = fs::read(&zpk_p).map_err(|e| format!("read {}: {e}", zpk_p.display()))?;

    let rep = verify_zpk(&ZpkVerifyRequest {
        zpk_bytes,
        pubkey,
        require_zcap,
        cage_bytes,
    })?;

    Ok(format!(
        "{{\"status\":\"ok\",\"cmd\":\"verify\",\"app_id\":\"{}\",\"target_isa\":\"{}\",\"header_bytes\":{},\"veat_trailer_bytes\":{},\"elf_bytes\":{},\"elf_sha256\":\"{}\",\"merkle_root\":\"{}\",\"sri\":\"{}\",\"granted_zcap\":\"0x{:08x}\",\"required_zcap\":\"0x{:08x}\",\"cage_slot_id\":{},\"cage_gen_tag\":{},\"cage_mte_tag\":{},\"cage_marginal_bytes\":{},\"cage_max_bytes\":{},\"cage_out_of_band\":{},\"wasm_fallback_bytes\":{},\"wasm_fallback_verified\":{},\"hostpool_instance_id\":{}}}",
        json_escape(&rep.app_id),
        isa_name(rep.target_isa),
        rep.header_bytes,
        rep.veat_trailer_bytes,
        rep.elf_bytes,
        rep.elf_sha256_hex,
        rep.merkle_root_hex,
        rep.sri_sha384,
        rep.granted_zcap,
        rep.required_zcap,
        rep.cage_slot_id,
        rep.cage_gen_tag,
        rep.cage_mte_tag,
        rep.cage_marginal_bytes,
        MAX_MARGINAL_CAGE_BYTES,
        rep.cage_out_of_band,
        rep.wasm_fallback_bytes,
        rep.wasm_fallback_verified,
        rep.hostpool_instance_id,
    ))
}

fn cmd_pubkey(args: &[String]) -> Result<String, String> {
    let mut sign_key_raw: Option<String> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--sign-key" => sign_key_raw = Some(next_arg(args, &mut i, "--sign-key")?.to_string()),
            other => return Err(format!("unknown option `{other}` for `pubkey`")),
        }
        i += 1;
    }
    derive_zpk_pubkey_hex(&sign_key_raw.ok_or("pubkey requires --sign-key <seed_hex>")?)
}

fn cmd_selftest() -> Result<String, String> {
    let mut elf = vec![0u8; 128];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[18..20].copy_from_slice(&62u16.to_le_bytes());
    let seed = [0x37u8; 32];
    let pk = ed25519_public_key(&seed);
    let zcap = (ZCAP_ALLOC | ZCAP_ZBUS_SEND | ZCAP_ZBUS_RECV | ZCAP_UI_VUROSOA2) as u32;
    let (fb, ops) = emit_default_wasm_fallback(None)?;
    let packed = pack_zpk(&ZpkPackRequest {
        elf_bytes: elf,
        app_id: "org.zroid.selftest".into(),
        zcap_mask: zcap,
        sign_key_seed: seed,
        cage_bytes: 4096,
        wasm_fallback_bytes: Some(fb),
        wasm_simd128_ops: ops,
    })?;
    let verified = verify_zpk(&ZpkVerifyRequest {
        zpk_bytes: packed.zpk_bytes.clone(),
        pubkey: pk,
        require_zcap: Some(zcap),
        cage_bytes: 4096,
    })?;
    let mut tampered = packed.zpk_bytes;
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    if verify_zpk(&ZpkVerifyRequest {
        zpk_bytes: tampered,
        pubkey: pk,
        require_zcap: Some(zcap),
        cage_bytes: 4096,
    })
    .is_ok()
    {
        return Err("selftest security failure: 1-bit VEAT tamper was not rejected".into());
    }
    Ok(format!(
        "{{\"status\":\"ok\",\"cmd\":\"selftest\",\"header_bytes\":{},\"veat_trailer_bytes\":{},\"cage_marginal_bytes\":{},\"wasm_fallback_bytes\":{},\"wasm_simd128_ops\":{},\"tamper_rejected\":true}}",
        verified.header_bytes,
        verified.veat_trailer_bytes,
        verified.cage_marginal_bytes,
        verified.wasm_fallback_bytes,
        ops,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vrb2_veat::{ZCAP_CAMERA, ZCAP_NET};

    fn sample_x86_elf() -> Vec<u8> {
        let mut b = vec![0x90u8; 256];
        b[0..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[16..18].copy_from_slice(&2u16.to_le_bytes());
        b[18..20].copy_from_slice(&62u16.to_le_bytes());
        b
    }

    #[test]
    fn zpk_pack_verify_subpage_cage_and_wasm_fallback_roundtrip() {
        let seed = [0x5Au8; 32];
        let pk = ed25519_public_key(&seed);
        let zcap = (ZCAP_ALLOC | ZCAP_ZBUS_SEND | ZCAP_ZBUS_RECV | ZCAP_UI_VUROSOA2) as u32;
        let (fb, ops) = emit_default_wasm_fallback(None).expect("simd128 fallback");
        assert!(ops > 0);

        let pack = pack_zpk(&ZpkPackRequest {
            elf_bytes: sample_x86_elf(),
            app_id: "org.zroid.calculator".into(),
            zcap_mask: zcap,
            sign_key_seed: seed,
            cage_bytes: 4096,
            wasm_fallback_bytes: Some(fb),
            wasm_simd128_ops: ops,
        })
        .expect("pack zpk");
        assert_eq!(pack.header_bytes, 112);
        assert_eq!(pack.veat_trailer_bytes, 148);

        let ver = verify_zpk(&ZpkVerifyRequest {
            zpk_bytes: pack.zpk_bytes.clone(),
            pubkey: pk,
            require_zcap: Some(zcap),
            cage_bytes: 4096,
        })
        .expect("verify zpk");
        assert_eq!(ver.app_id, "org.zroid.calculator");
        assert_eq!(ver.header_bytes, 112);
        assert_eq!(ver.veat_trailer_bytes, 148);
        assert!(ver.cage_out_of_band);
        assert!(ver.cage_marginal_bytes <= MAX_MARGINAL_CAGE_BYTES);
        assert!(ver.wasm_fallback_verified);

        for &offset in &[10usize, 120usize, pack.zpk_bytes.len() - 10, pack.zpk_bytes.len() - 1] {
            let mut bad = pack.zpk_bytes.clone();
            bad[offset] ^= 0x01;
            assert!(
                verify_zpk(&ZpkVerifyRequest {
                    zpk_bytes: bad,
                    pubkey: pk,
                    require_zcap: Some(zcap),
                    cage_bytes: 4096,
                })
                .is_err(),
                "1-bit tamper at offset {offset} must fail closed"
            );
        }

        assert!(verify_zpk(&ZpkVerifyRequest {
            zpk_bytes: pack.zpk_bytes.clone(),
            pubkey: pk,
            require_zcap: Some(zcap | (ZCAP_CAMERA as u32)),
            cage_bytes: 4096,
        })
        .is_err());
        assert!(verify_zpk(&ZpkVerifyRequest {
            zpk_bytes: pack.zpk_bytes.clone(),
            pubkey: pk,
            require_zcap: Some(ZCAP_NET as u32),
            cage_bytes: 4096,
        })
        .is_err());
        assert!(verify_zpk(&ZpkVerifyRequest {
            zpk_bytes: pack.zpk_bytes,
            pubkey: pk,
            require_zcap: Some(zcap),
            cage_bytes: MAX_MARGINAL_CAGE_BYTES + 64,
        })
        .is_err());
    }

    #[test]
    fn compile_to_wasm_simd128_live_lib_path_works() {
        let src = r#"
module test::simd_live;
fn saxpy(a: f32, x: Slice<f32>, inout y: Slice<f32>) -> void effect(pure) pre(x.len() == y.len()) {
    for i in 0..x.len() { y[i] = a * x[i] + y[i]; }
}
"#;
        let seed = [0x11u8; 32];
        let pk = ed25519_public_key(&seed);
        let out = crate::compile_to_wasm_simd128(src, FreelistConfig::default(), ZCAP_ALLOC as u32, Some(&seed))
            .expect("compile_to_wasm_simd128");
        assert!(out.wasm.simd128_ops_emitted > 0);
        let ver = unpack_and_verify_reconciled_vrb2(&out.vrb2_veat, Some(&pk)).expect("verify vrb2_veat");
        assert_eq!(ver.trailer_len, 148);
    }
}
