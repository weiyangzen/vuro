// SPDX-License-Identifier: Apache-2.0
//! CLI runner (`vuro-ring1-audit`) for live `PLT-031` self-verification across:
//! 1. Audited `rustls` TLS 1.3 + X.509 PKI + SSRF-pinned dialer + OS native roots
//! 2. Real `wasmtime` Tier-S2 AOT no-JIT `VRB2` sandbox (parity, fuel trap, OOM trap, UAF trap)
//! 3. Canonical `vuro:hitl-signed-receipt@0.3.0` 8/8 parity vector & atomic replay verification

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;

use ring1_net_wasm_hitl::*;
use serde::Serialize;
use vuro_v15_codegen::{compile_to_wasm, WasmEmitOptions};
use vuro_v15_unified::{EvalConfig, RefEval, Value};

#[derive(Serialize)]
struct SelfTestReport {
    status: &'static str,
    ring: &'static str,
    blueprint_item: &'static str,
    tls_pinned_ok: bool,
    tls_protocol: String,
    tls_cipher_suite: String,
    tls_rogue_ca_rejected: bool,
    tls_wrong_san_rejected: bool,
    ssrf_loopback_blocked: bool,
    ssrf_imds_blocked: bool,
    os_native_root_cas: usize,
    live_https_status: String,
    live_https_protocol: Option<String>,
    live_https_cipher_suite: Option<String>,
    wasm_particles_f32_bits: String,
    wasm_particles_aot_no_jit: bool,
    wasm_particles_fuel_consumed: u64,
    wasm_rfc5322_headers: u32,
    wasm_rfc5322_body_offset: u32,
    wasm_rfc5322_checksum: u32,
    wasm_infinite_loop_fuel_trapped: bool,
    wasm_infinite_loop_fuel_consumed: u64,
    wasm_oom_4mib_trapped: bool,
    wasm_oom_attempted_bytes: usize,
    wasm_uaf_trapped: bool,
    hitl_v03_vectors_passed: usize,
    hitl_v03_vectors_total: usize,
    hitl_v03_resign_matches: usize,
    hitl_v03_replay_rejections: usize,
    hitl_v03_wit_sha256: String,
}

fn find_repo_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or(manifest)
}

fn run_selftest(repo_root: &PathBuf) -> Result<SelfTestReport, String> {
    // --- 1. Audited rustls TLS 1.3 + rcgen P-256 PKI + SSRF-Pinned Dialer ---
    let trusted_ca = EphemeralCa::generate("Vuro Ring-1 Trusted CA").map_err(|e| e.to_string())?;
    let rogue_ca = EphemeralCa::generate("Rogue Untrusted CA").map_err(|e| e.to_string())?;
    let (chain, key) = trusted_ca
        .issue_server_leaf(vec!["ring1.vuro.test".to_string()])
        .map_err(|e| e.to_string())?;
    let server = EphemeralTls13Server::start(chain, key).map_err(|e| e.to_string())?;
    let port = server.addr().port();

    // Default strict SSRF policy blocks loopback & cloud IMDS BEFORE touching TCP.
    let strict_dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy { allowed_ports: vec![443, port], ..SsrfPolicy::strict_https() },
        StaticDnsResolver::single("ring1.vuro.test", IpAddr::V4(Ipv4Addr::LOCALHOST)),
    );
    let ssrf_loopback_blocked = matches!(
        strict_dialer.resolve_and_pin("ring1.vuro.test", port),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::Loopback))
    );
    let ssrf_imds_blocked = matches!(
        strict_dialer.resolve_and_pin("169.254.169.254", 443),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::CloudMetadataImds))
    );

    // Local test policy with pinned CA + valid SAN succeeds over TLS 1.3.
    let local_dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy::allow_loopback_for_local_test(port),
        StaticDnsResolver {
            entries: vec![
                ("ring1.vuro.test".into(), vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]),
                ("wrong-host.vuro.test".into(), vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]),
            ],
        },
    );
    let pinned_trust = TrustRootMode::PinnedCaDer(vec![trusted_ca.ca_der.clone()]);
    let (tls_rec, http_status) = local_dialer
        .https_head_probe("ring1.vuro.test", port, "/", &pinned_trust)
        .map_err(|e| e.to_string())?;
    let tls_pinned_ok = tls_rec.protocol_version == "TLSv1_3"
        && tls_rec.peer_leaf_sha256_hex == server.leaf_sha256_hex()
        && http_status.starts_with("HTTP/1.1 200");

    // Rogue CA & mismatched SAN fail closed.
    let rogue_trust = TrustRootMode::PinnedCaDer(vec![rogue_ca.ca_der.clone()]);
    let tls_rogue_ca_rejected = matches!(
        local_dialer.connect_tls13("ring1.vuro.test", port, &rogue_trust),
        Err(TlsSsrfError::TlsHandshakeFailed(_))
    );
    let tls_wrong_san_rejected = matches!(
        local_dialer.connect_tls13("wrong-host.vuro.test", port, &pinned_trust),
        Err(TlsSsrfError::TlsHandshakeFailed(_))
    );

    // OS native root CA store (`rustls-native-certs`, 0 MPL/GPL).
    let (_, os_roots_report) =
        build_tls13_client_config(&TrustRootMode::NativeOsRoots).map_err(|e| e.to_string())?;

    // Optional live public HTTPS TLS 1.3 check with strict SSRF policy & OS native roots.
    let wan_dialer = SsrfPinnedTlsDialer::new(SsrfPolicy {
        connect_timeout: std::time::Duration::from_secs(3),
        io_timeout: std::time::Duration::from_secs(3),
        ..SsrfPolicy::strict_https()
    });
    let (live_https_status, live_https_protocol, live_https_cipher_suite) =
        match wan_dialer.https_head_probe("example.com", 443, "/", &TrustRootMode::NativeOsRoots) {
            Ok((rec, status)) => (
                format!("live_verified: {}", status),
                Some(rec.protocol_version),
                Some(rec.cipher_suite),
            ),
            Err(e) => (format!("offline_skipped: {}", e), None, None),
        };

    // --- 2. Real wasmtime Tier-S2 AOT no-JIT VRB2 Sandbox ---
    let host = WasmtimeSandboxHost::new().map_err(|e| e.to_string())?;
    let gate = CapabilityGate::strict_pure();

    // 2a. Auto-SoA particles bit-exact parity vs RefEval
    let particles_src = r#"
module selftest::particles;
struct Vec3 { x: f32, y: f32, z: f32 }
struct Particle { pos: Vec3, vel: Vec3, mass: f32 }
fn step_particles(inout ps: Table<Particle>, dt: f32) -> f32 effect(pure) {
    for i in 0..ps.len() {
        ps[i].pos.x += ps[i].vel.x * dt;
        ps.pos.y[i] = ps.pos.y[i] + ps.vel.y[i] * dt;
        ps[i].pos.z += ps[i].vel.z * dt;
    }
    return reduce_sum(ps.pos.x) + reduce_max(ps.mass);
}
fn run_sim() -> f32 effect(pure) {
    let mut ps = Table::<Particle>::with_capacity(4);
    ps.push(Particle { pos: Vec3 { x: 1.0, y: 2.0, z: 3.0 }, vel: Vec3 { x: 2.0, y: 1.0, z: 0.0 }, mass: 5.0 });
    ps.push(Particle { pos: Vec3 { x: 10.0, y: 0.0, z: 0.0 }, vel: Vec3 { x: -1.0, y: 3.0, z: 0.5 }, mass: 12.5 });
    let s = step_particles(ps, 0.5);
    let p0 = ps[0];
    return s + p0.pos.y;
}
"#;
    let pw = compile_to_wasm(particles_src, &WasmEmitOptions::default())?;
    let mut ref_ev = RefEval::new(&pw.module, EvalConfig::default());
    let Value::F32(ref_f32) = ref_ev.call("run_sim", vec![]).map_err(|e| e.to_string())?.value else {
        return Err("expected F32 from RefEval".into());
    };
    let (_, mut p_inst) = host
        .instantiate_vrb2(&pw.vrb2, &gate, SandboxLimits::default())
        .map_err(|e| e.to_string())?;
    let p_rec = p_inst.call_f32("run_sim").map_err(|e| e.to_string())?;
    if p_rec.value.to_bits() != ref_f32.to_bits() {
        return Err(format!("particles bit mismatch: 0x{:08x} != 0x{:08x}", p_rec.value.to_bits(), ref_f32.to_bits()));
    }

    // 2b. RFC 5322 header scanner + checksum
    let scanner_src = r#"
module selftest::rfc5322;
struct ScanSummary { header_count: u32, body_offset: u32 }
fn scan_headers(buf: Buffer<u8>) -> ScanSummary effect(pure) pre(buf.len() > 0u32) {
    let mut headers = 0u32;
    let mut body_off = buf.len();
    let mut i = 0u32;
    let mut has_colon = false;
    let mut line_len = 0u32;
    lease(buf) {
        while i < buf.len() {
            let b = buf[i];
            if b == b':' { has_colon = true; }
            if b == b'\r' && i + 1u32 < buf.len() && buf[i + 1u32] == b'\n' {
                if line_len == 0u32 {
                    body_off = i + 2u32;
                    return ScanSummary { header_count: headers, body_offset: body_off };
                }
                if has_colon { headers += 1u32; }
                has_colon = false;
                line_len = 0u32;
                i += 2u32;
            } else {
                line_len += 1u32;
                i += 1u32;
            }
        }
    }
    return ScanSummary { header_count: headers, body_offset: body_off };
}
fn byte_checksum(buf: Buffer<u8>) -> u32 effect(pure) {
    let mut h = 2166136261u32;
    for i in 0..buf.len() {
        h = (h ^ u32(buf[i])) * 16777619u32;
    }
    return h;
}
"#;
    let sw = compile_to_wasm(scanner_src, &WasmEmitOptions::default())?;
    let sample_msg = b"From: alice@example.com\r\nSubject: Vuro v1.5\r\nX-Tag: ok\r\n\r\nHello!";
    let (_, mut s_inst) = host
        .instantiate_vrb2(&sw.vrb2, &gate, SandboxLimits::default())
        .map_err(|e| e.to_string())?;
    let scan_rec = s_inst
        .call_u32_pair_with_buffer("scan_headers", sample_msg)
        .map_err(|e| e.to_string())?;
    let sum_rec = s_inst
        .call_u32_with_buffer("byte_checksum", sample_msg)
        .map_err(|e| e.to_string())?;

    // 2c. Infinite loop -> deterministic !Terminate OutOfFuel trap
    let inf_src = r#"
module selftest::inf_loop;
fn spin_forever() -> i32 effect(pure) {
    let mut x = 0;
    while x >= 0 {
        x = (x + 1) & 1023;
    }
    return x;
}
"#;
    let iw = compile_to_wasm(inf_src, &WasmEmitOptions::default())?;
    let (_, mut i_inst) = host
        .instantiate_vrb2(&iw.vrb2, &gate, SandboxLimits::default().with_fuel(50_000))
        .map_err(|e| e.to_string())?;
    let (wasm_infinite_loop_fuel_trapped, wasm_infinite_loop_fuel_consumed) =
        match i_inst.call_i32_0("spin_forever") {
            Err(SandboxError::OutOfFuel { fuel_consumed, .. }) => (true, fuel_consumed),
            other => return Err(format!("expected OutOfFuel trap, got {:?}", other)),
        };

    // 2d. 4 MiB OOM spray -> MemoryLimitExceeded trap
    let oom_src = r#"
module selftest::oom_spray;
fn spray_oom() -> u32 effect(pure) {
    let b = Buffer::<u8>::new(5242880u32);
    return b.len();
}
"#;
    let ow = compile_to_wasm(oom_src, &WasmEmitOptions::default())?;
    let (_, mut o_inst) = host
        .instantiate_vrb2(&ow.vrb2, &gate, SandboxLimits::default().with_max_memory_bytes(4 * 1024 * 1024))
        .map_err(|e| e.to_string())?;
    let (wasm_oom_4mib_trapped, wasm_oom_attempted_bytes) = match o_inst.call_i32_0("spray_oom") {
        Err(SandboxError::MemoryLimitExceeded { attempted_bytes, .. }) => (true, attempted_bytes),
        other => return Err(format!("expected MemoryLimitExceeded trap, got {:?}", other)),
    };

    // 2e. Generational Pool<T> UAF -> deterministic RuntimeTrap
    let uaf_src = r#"
module selftest::pool_uaf;
fn pool_uaf() -> i32 effect(pure) {
    let mut p = Pool::<i32>::new();
    let h1 = p.alloc(42);
    p.free(h1);
    let _h2 = p.alloc(77);
    return p.get(h1);
}
"#;
    let uw = compile_to_wasm(uaf_src, &WasmEmitOptions::default())?;
    let (_, mut u_inst) = host
        .instantiate_vrb2(&uw.vrb2, &gate, SandboxLimits::default())
        .map_err(|e| e.to_string())?;
    let wasm_uaf_trapped = matches!(u_inst.call_i32_0("pool_uaf"), Err(SandboxError::RuntimeTrap { .. }));

    // --- 3. Canonical HitlSignedReceipt@0.3.0 8/8 Parity Suite ---
    let hitl = verify_wit_v03_parity_suite(repo_root)?;

    Ok(SelfTestReport {
        status: "ok",
        ring: RING_CLASS,
        blueprint_item: BLUEPRINT_ITEM,
        tls_pinned_ok,
        tls_protocol: tls_rec.protocol_version,
        tls_cipher_suite: tls_rec.cipher_suite,
        tls_rogue_ca_rejected,
        tls_wrong_san_rejected,
        ssrf_loopback_blocked,
        ssrf_imds_blocked,
        os_native_root_cas: os_roots_report.loaded_roots,
        live_https_status,
        live_https_protocol,
        live_https_cipher_suite,
        wasm_particles_f32_bits: format!("0x{:08x}", p_rec.value.to_bits()),
        wasm_particles_aot_no_jit: p_rec.aot_no_jit,
        wasm_particles_fuel_consumed: p_rec.fuel_consumed,
        wasm_rfc5322_headers: scan_rec.value.0,
        wasm_rfc5322_body_offset: scan_rec.value.1,
        wasm_rfc5322_checksum: sum_rec.value,
        wasm_infinite_loop_fuel_trapped,
        wasm_infinite_loop_fuel_consumed,
        wasm_oom_4mib_trapped,
        wasm_oom_attempted_bytes,
        wasm_uaf_trapped,
        hitl_v03_vectors_passed: hitl.vectors_passed,
        hitl_v03_vectors_total: hitl.vectors_total,
        hitl_v03_resign_matches: hitl.deterministic_resign_matches,
        hitl_v03_replay_rejections: hitl.replay_checks_passed,
        hitl_v03_wit_sha256: hitl.wit_sha256,
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        let repo_root = find_repo_root();
        match run_selftest(&repo_root) {
            Ok(report) => {
                println!("{}", serde_json::to_string_pretty(&report).expect("serialize report"));
            }
            Err(err) => {
                eprintln!("vuro-ring1-audit --selftest FAILED: {}", err);
                std::process::exit(1);
            }
        }
    } else {
        eprintln!("Usage: vuro-ring1-audit --selftest");
        std::process::exit(2);
    }
}
