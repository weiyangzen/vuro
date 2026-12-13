// SPDX-License-Identifier: Apache-2.0
//! Comprehensive Live & Adversarial Conformance Suite for `PLT-031` (`ring1_net_wasm_hitl`).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ring1_net_wasm_hitl::*;
use sha2::{Digest, Sha256};
use vuro_v15_codegen::{compile_to_wasm, WasmEmitOptions};
use vuro_v15_unified::{EvalConfig, EvalError, RefEval, Value};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

// ===========================================================================
// Module 1: Audited `rustls` TLS 1.3 + X.509 PKI + SSRF-Pinned Dialer Tests
// ===========================================================================

#[test]
fn test_tls13_ephemeral_ecdsa_p256_pinned_ca_pass() {
    let ca = EphemeralCa::generate("Vuro Test Root CA").expect("gen CA");
    let (chain, key) = ca
        .issue_server_leaf(vec!["api.vuro.test".into()])
        .expect("issue leaf");
    let server = EphemeralTls13Server::start(chain, key).expect("start TLS 1.3 server");
    let port = server.addr().port();

    let dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy::allow_loopback_for_local_test(port),
        StaticDnsResolver::single("api.vuro.test", IpAddr::V4(Ipv4Addr::LOCALHOST)),
    );
    let trust = TrustRootMode::PinnedCaDer(vec![ca.ca_der.clone()]);
    let (receipt, status) = dialer
        .https_head_probe("api.vuro.test", port, "/health", &trust)
        .expect("pinned TLS 1.3 handshake must succeed");

    assert_eq!(receipt.protocol_version, "TLSv1_3");
    assert!(receipt.cipher_suite.starts_with("TLS13_"), "unexpected suite {}", receipt.cipher_suite);
    assert_eq!(receipt.peer_leaf_sha256_hex, server.leaf_sha256_hex());
    assert_eq!(receipt.peer_cert_chain_len, 2);
    assert_eq!(receipt.loaded_root_cas, 1);
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(server.handled_requests(), 1);
}

#[test]
fn test_tls13_rogue_ca_and_wrong_hostname_fail_closed() {
    let trusted_ca = EphemeralCa::generate("Trusted CA").unwrap();
    let rogue_ca = EphemeralCa::generate("Rogue CA").unwrap();
    let (chain, key) = trusted_ca
        .issue_server_leaf(vec!["good.vuro.test".into()])
        .unwrap();
    let server = EphemeralTls13Server::start(chain, key).unwrap();
    let port = server.addr().port();

    let dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy::allow_loopback_for_local_test(port),
        StaticDnsResolver {
            entries: vec![
                ("good.vuro.test".into(), vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]),
                ("wrong.vuro.test".into(), vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]),
            ],
        },
    );

    // 1. Rogue CA pinned -> unknown issuer failure.
    let rogue_trust = TrustRootMode::PinnedCaDer(vec![rogue_ca.ca_der.clone()]);
    let err_rogue = dialer.connect_tls13("good.vuro.test", port, &rogue_trust);
    assert!(matches!(err_rogue, Err(TlsSsrfError::TlsHandshakeFailed(_))));

    // 2. Trusted CA pinned, wrong SNI/SAN hostname -> hostname verification failure.
    let trusted_trust = TrustRootMode::PinnedCaDer(vec![trusted_ca.ca_der.clone()]);
    let err_san = dialer.connect_tls13("wrong.vuro.test", port, &trusted_trust);
    assert!(matches!(err_san, Err(TlsSsrfError::TlsHandshakeFailed(_))));

    // 3. Server presenting rogue-CA cert for matching SAN -> fail-closed.
    let (rogue_chain, rogue_key) = rogue_ca
        .issue_server_leaf(vec!["good.vuro.test".into()])
        .unwrap();
    let rogue_srv = EphemeralTls13Server::start(rogue_chain, rogue_key).unwrap();
    let rogue_port = rogue_srv.addr().port();
    let rogue_dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy::allow_loopback_for_local_test(rogue_port),
        StaticDnsResolver::single("good.vuro.test", IpAddr::V4(Ipv4Addr::LOCALHOST)),
    );
    let err_srv_rogue = rogue_dialer.connect_tls13("good.vuro.test", rogue_port, &trusted_trust);
    assert!(matches!(err_srv_rogue, Err(TlsSsrfError::TlsHandshakeFailed(_))));
}

#[test]
fn test_ssrf_blocks_loopback_rfc1918_imds_linklocal_ipv6_smuggling_and_obfuscated_ips() {
    let strict = SsrfPinnedTlsDialer::new(SsrfPolicy::strict_https());

    let blocked_cases: &[(&str, u16, SsrfDenyReason)] = &[
        ("127.0.0.1", 443, SsrfDenyReason::Loopback),
        ("::1", 443, SsrfDenyReason::Loopback),
        ("localhost", 443, SsrfDenyReason::ForbiddenInternalHostname),
        ("api.localhost", 443, SsrfDenyReason::ForbiddenInternalHostname),
        ("metadata.google.internal", 443, SsrfDenyReason::ForbiddenInternalHostname),
        ("instance-data", 443, SsrfDenyReason::ForbiddenInternalHostname),
        ("10.0.0.1", 443, SsrfDenyReason::Rfc1918Private),
        ("172.16.42.9", 443, SsrfDenyReason::Rfc1918Private),
        ("192.168.1.50", 443, SsrfDenyReason::Rfc1918Private),
        ("169.254.169.254", 443, SsrfDenyReason::CloudMetadataImds),
        ("169.254.170.2", 443, SsrfDenyReason::CloudMetadataImds),
        ("100.100.100.200", 443, SsrfDenyReason::CloudMetadataImds),
        ("fd00:ec2::254", 443, SsrfDenyReason::CloudMetadataImds),
        ("169.254.1.10", 443, SsrfDenyReason::LinkLocal),
        ("fe80::1", 443, SsrfDenyReason::LinkLocal),
        ("100.64.0.1", 443, SsrfDenyReason::CarrierGradeNat),
        ("fc00::1", 443, SsrfDenyReason::UniqueLocalIpv6),
        ("::ffff:127.0.0.1", 443, SsrfDenyReason::Ipv4MappedOrTunnelSmuggling),
        ("::ffff:169.254.169.254", 443, SsrfDenyReason::Ipv4MappedOrTunnelSmuggling),
        ("64:ff9b::10.0.0.1", 443, SsrfDenyReason::Ipv4MappedOrTunnelSmuggling),
        ("2002:0a00:0001::1", 443, SsrfDenyReason::Ipv4MappedOrTunnelSmuggling),
        ("0x7f000001", 443, SsrfDenyReason::ObfuscatedNumericIpHost),
        ("2130706433", 443, SsrfDenyReason::ObfuscatedNumericIpHost),
        ("0177.0.0.1", 443, SsrfDenyReason::ObfuscatedNumericIpHost),
        ("0.0.0.0", 443, SsrfDenyReason::UnspecifiedOrBroadcast),
        ("224.0.0.1", 443, SsrfDenyReason::Multicast),
        ("93.184.216.34", 0, SsrfDenyReason::InvalidPortZero),
        ("93.184.216.34", 8080, SsrfDenyReason::PortNotAllowlisted),
    ];
    for &(host, port, expected) in blocked_cases {
        let res = strict.resolve_and_pin(host, port);
        assert!(
            matches!(res, Err(TlsSsrfError::SsrfBlocked(r)) if r == expected),
            "host `{}`:{} expected {:?}, got {:?}",
            host, port, expected, res
        );
    }

    // Public routable IPv4 & IPv6 pass classification.
    assert!(classify_ip_egress(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))).is_ok());
    assert!(classify_ip_egress(IpAddr::V6("2606:2800:220:1:248:1893:25c8:1946".parse::<Ipv6Addr>().unwrap())).is_ok());
}

#[test]
fn test_ssrf_dns_rebinding_mixed_answer_and_pin_forgery_rejected() {
    // Mixed DNS response containing 1 public IP + 1 IMDS IP MUST fail closed.
    let rebind_dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy::strict_https(),
        StaticDnsResolver::multi(
            "rebind.attacker.test",
            vec![
                IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
                IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            ],
        ),
    );
    assert!(matches!(
        rebind_dialer.resolve_and_pin("rebind.attacker.test", 443),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::CloudMetadataImds))
    ));

    // Tampering a valid PinnedTarget to point at loopback MUST fail MAC check.
    let ok_dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy::strict_https(),
        StaticDnsResolver::single("good.public.test", IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))),
    );
    let pin = ok_dialer.resolve_and_pin("good.public.test", 443).unwrap();
    let forged = pin.with_forged_addr(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 443));
    assert!(matches!(
        ok_dialer.verify_pin(&forged),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::ForgedPinToken))
    ));

    // AllowLoopbackForLocalTest STILL rejects IMDS & RFC1918 & non-allowlisted ports!
    let local_dialer = SsrfPinnedTlsDialer::new(SsrfPolicy::allow_loopback_for_local_test(8443));
    assert!(matches!(
        local_dialer.resolve_and_pin("169.254.169.254", 8443),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::CloudMetadataImds))
    ));
    assert!(matches!(
        local_dialer.resolve_and_pin("10.0.0.5", 8443),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::Rfc1918Private))
    ));
    assert!(matches!(
        local_dialer.resolve_and_pin("127.0.0.1", 443),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::PortNotAllowlisted))
    ));

    // Expired pin fails closed.
    let exp_dialer = SsrfPinnedTlsDialer::with_resolver(
        SsrfPolicy { pin_ttl: Duration::from_nanos(1), ..SsrfPolicy::strict_https() },
        StaticDnsResolver::single("good.public.test", IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))),
    );
    let epin = exp_dialer.resolve_and_pin("good.public.test", 443).unwrap();
    thread::sleep(Duration::from_millis(2));
    assert!(matches!(
        exp_dialer.verify_pin(&epin),
        Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::PinExpired))
    ));
}

#[test]
fn test_os_native_root_ca_store_and_optional_live_https_tls13() {
    let (_, report) = build_tls13_client_config(&TrustRootMode::NativeOsRoots)
        .expect("OS native root CA store must load cleanly");
    assert!(report.loaded_roots > 0, "expected >=1 OS native root CA");

    let wan_dialer = SsrfPinnedTlsDialer::new(SsrfPolicy {
        connect_timeout: Duration::from_secs(3),
        io_timeout: Duration::from_secs(3),
        ..SsrfPolicy::strict_https()
    });
    match wan_dialer.https_head_probe("example.com", 443, "/", &TrustRootMode::NativeOsRoots) {
        Ok((rec, status)) => {
            assert_eq!(rec.protocol_version, "TLSv1_3");
            assert!(rec.peer_cert_chain_len >= 1);
            assert!(status.starts_with("HTTP/1."), "unexpected HTTP status: {}", status);
            eprintln!(
                "[LIVE HTTPS PASS] example.com:443 -> {} {} (roots={}, status={})",
                rec.protocol_version, rec.cipher_suite, rec.loaded_root_cas, status
            );
        }
        Err(e) => {
            eprintln!("[LIVE HTTPS SKIPPED - OFFLINE/NO WAN] {}", e);
        }
    }
}

// ===========================================================================
// Module 2: Real `wasmtime` Tier-S2 AOT no-JIT `.vrb` Sandbox Tests
// ===========================================================================

#[test]
fn test_wasmtime_aot_auto_soa_particles_bit_exact_vs_ref_eval() {
    let src = r#"
module sbx::particles;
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
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).expect("compile particles");
    let mut ev = RefEval::new(&compiled.module, EvalConfig::default());
    let Value::F32(ref_val) = ev.call("run_sim", vec![]).unwrap().value else { panic!() };
    assert_eq!(ref_val, 26.5_f32);

    let host = WasmtimeSandboxHost::new().unwrap();
    let gate = CapabilityGate::strict_pure();
    let (aot, mut inst) = host
        .instantiate_vrb2(&compiled.vrb2, &gate, SandboxLimits::default())
        .unwrap();
    assert!(!aot.cwasm_bytes.is_empty());

    let rec1 = inst.call_f32("run_sim").unwrap();
    assert_eq!(rec1.value.to_bits(), ref_val.to_bits());
    assert!(rec1.aot_no_jit);
    assert!(rec1.fuel_consumed > 0 && rec1.fuel_consumed < DEFAULT_FUEL_BUDGET);
    assert!(rec1.peak_memory_bytes <= DEFAULT_MAX_MEMORY_BYTES);

    // Tenant pool reuse: reset heap & refuel yields identical bit-exact result.
    inst.reset_heap_and_refuel(DEFAULT_FUEL_BUDGET).unwrap();
    let rec2 = inst.call_f32("run_sim").unwrap();
    assert_eq!(rec2.value.to_bits(), ref_val.to_bits());
    assert_eq!(rec2.fuel_consumed, rec1.fuel_consumed);
}

#[test]
fn test_wasmtime_aot_rfc5322_scanner_and_checksum_parity_vs_ref_eval() {
    let src = r#"
module sbx::rfc5322;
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
    let msg = b"From: alice@example.com\r\nSubject: Vuro v1.5\r\nX-Tag: ok\r\n\r\nHello!".to_vec();
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let mut ev = RefEval::new(&compiled.module, EvalConfig::default());
    let Value::Struct { fields, .. } = ev.call("scan_headers", vec![Value::Buffer(msg.clone())]).unwrap().value else {
        panic!();
    };
    let Value::U32(ref_hash) = ev.call("byte_checksum", vec![Value::Buffer(msg.clone())]).unwrap().value else {
        panic!();
    };
    assert_eq!(fields["header_count"], Value::U32(3));
    assert_eq!(fields["body_offset"], Value::U32(58));

    let host = WasmtimeSandboxHost::new().unwrap();
    let (_, mut inst) = host
        .instantiate_vrb2(&compiled.vrb2, &CapabilityGate::strict_pure(), SandboxLimits::default())
        .unwrap();
    let scan_rec = inst.call_u32_pair_with_buffer("scan_headers", &msg).unwrap();
    assert_eq!(scan_rec.value, (3, 58));
    let hash_rec = inst.call_u32_with_buffer("byte_checksum", &msg).unwrap();
    assert_eq!(hash_rec.value, ref_hash);

    // Precondition `pre(buf.len() > 0u32)` MUST trap on empty buffer!
    let empty_err = inst.call_u32_pair_with_buffer("scan_headers", b"");
    assert!(matches!(empty_err, Err(SandboxError::RuntimeTrap { .. })));
}

#[test]
fn test_wasmtime_aot_closures_and_hof_parity_vs_ref_eval() {
    let src = r#"
module sbx::closures;
fn apply_twice<T>(x: T, f: fn(T) -> T) -> T effect(pure) {
    return f(f(x));
}
fn run_closures(scale: i32, bias: i32) -> i32 effect(pure) {
    let twice = apply_twice(3, |v| v * scale + bias);
    let mut xs = Slice::<i32>::new(5);
    for i in 0..5 { xs[i] = i32(i) + 1; }
    let doubled = xs.map(|x| x * scale);
    let big = doubled.filter(|x| x > 4);
    let sum = big.reduce(0, |acc, x| acc + x);
    return twice + sum;
}
"#;
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let mut ev = RefEval::new(&compiled.module, EvalConfig::default());
    let Value::I32(ref_val) = ev.call("run_closures", vec![Value::I32(2), Value::I32(1)]).unwrap().value else {
        panic!();
    };
    assert_eq!(ref_val, 39);

    let host = WasmtimeSandboxHost::new().unwrap();
    let (_, mut inst) = host
        .instantiate_vrb2(&compiled.vrb2, &CapabilityGate::strict_pure(), SandboxLimits::default())
        .unwrap();
    let rec = inst.call_i32_2("run_closures", 2, 1).unwrap();
    assert_eq!(rec.value, ref_val);
}

#[test]
fn test_wasmtime_deterministic_fuel_preemption_infinite_loop_trap() {
    let src = r#"
module sbx::inf_loop;
fn spin_forever() -> i32 effect(pure) {
    let mut x = 0;
    while x >= 0 {
        x = (x + 1) & 1023;
    }
    return x;
}
"#;
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let host = WasmtimeSandboxHost::new().unwrap();
    let budget = 25_000u64;
    let (_, mut inst) = host
        .instantiate_vrb2(
            &compiled.vrb2,
            &CapabilityGate::strict_pure(),
            SandboxLimits::default().with_fuel(budget),
        )
        .unwrap();

    let res = inst.call_i32_0("spin_forever");
    match res {
        Err(SandboxError::OutOfFuel { fuel_budget, fuel_consumed }) => {
            assert_eq!(fuel_budget, budget);
            assert!(fuel_consumed >= budget - 16 && fuel_consumed <= budget);
        }
        other => panic!("expected OutOfFuel trap, got {:?}", other),
    }
}

#[test]
fn test_wasmtime_hard_4mib_memory_ceiling_oom_spray_trap() {
    let src = r#"
module sbx::oom_spray;
fn spray_single() -> u32 effect(pure) {
    let b = Buffer::<u8>::new(5242880u32);
    return b.len();
}
fn spray_incremental() -> u32 effect(pure) {
    let mut total = 0u32;
    let mut i = 0u32;
    while i < 128u32 {
        let chunk = Buffer::<u8>::new(65536u32);
        total += chunk.len();
        i += 1u32;
    }
    return total;
}
"#;
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let host = WasmtimeSandboxHost::new().unwrap();
    let cap = 4 * 1024 * 1024;
    let limits = SandboxLimits::default().with_max_memory_bytes(cap);

    let (aot, mut inst1) = host
        .instantiate_vrb2(&compiled.vrb2, &CapabilityGate::strict_pure(), limits)
        .unwrap();
    match inst1.call_i32_0("spray_single") {
        Err(SandboxError::MemoryLimitExceeded { limit_bytes, attempted_bytes, peak_bytes, .. }) => {
            assert_eq!(limit_bytes, cap);
            assert!(attempted_bytes > cap);
            assert!(peak_bytes <= cap);
        }
        other => panic!("expected MemoryLimitExceeded for 5 MiB alloc, got {:?}", other),
    }

    let mut inst2 = host
        .instantiate_aot(&aot, &CapabilityGate::strict_pure(), limits)
        .unwrap();
    match inst2.call_i32_0("spray_incremental") {
        Err(SandboxError::MemoryLimitExceeded { limit_bytes, attempted_bytes, peak_bytes, .. }) => {
            assert_eq!(limit_bytes, cap);
            assert!(attempted_bytes > cap);
            assert!(peak_bytes <= cap);
        }
        other => panic!("expected MemoryLimitExceeded for incremental OOM spray, got {:?}", other),
    }
}

#[test]
fn test_wasmtime_generational_pool_uaf_trap_parity_vs_ref_eval() {
    let src = r#"
module sbx::pool;
fn pool_ok() -> i32 effect(pure) {
    let mut p = Pool::<i32>::with_capacity(4);
    let h1 = p.alloc(10);
    let h2 = p.alloc(20);
    p.set(h1, 15);
    let s = p.get(h1) + p.get(h2);
    p.free(h1);
    let h3 = p.alloc(99);
    return s + p.get(h3) + i32(p.len());
}
fn pool_uaf() -> i32 effect(pure) {
    let mut p = Pool::<i32>::new();
    let h1 = p.alloc(42);
    p.free(h1);
    let _h2 = p.alloc(77);
    return p.get(h1);
}
"#;
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let mut ev = RefEval::new(&compiled.module, EvalConfig::default());
    assert_eq!(ev.call("pool_ok", vec![]).unwrap().value, Value::I32(136));
    assert!(matches!(ev.call("pool_uaf", vec![]), Err(EvalError::UseAfterFree { .. })));

    let host = WasmtimeSandboxHost::new().unwrap();
    let (_, mut inst) = host
        .instantiate_vrb2(&compiled.vrb2, &CapabilityGate::strict_pure(), SandboxLimits::default())
        .unwrap();
    assert_eq!(inst.call_i32_0("pool_ok").unwrap().value, 136);
    assert!(matches!(inst.call_i32_0("pool_uaf"), Err(SandboxError::RuntimeTrap { .. })));
}

#[test]
fn test_wasmtime_capability_import_gating_vmod_and_tamper_rejection() {
    let host = WasmtimeSandboxHost::new().unwrap();
    let gate = CapabilityGate::strict_pure();

    // 1. Legacy VMOD bytes permanently retired.
    let vmod_fake = b"VMOD\x00\x01\x02\x03fake_line_hash_payload";
    assert!(matches!(host.precompile_vrb2(vmod_fake, &gate), Err(SandboxError::Vrb2Rejected(_))));

    // 2. 1-byte tampered VRB2 rejected before compilation.
    let pure_src = "module sbx::tiny;\nfn answer() -> i32 effect(pure) { return 42; }\n";
    let compiled = compile_to_wasm(pure_src, &WasmEmitOptions::default()).unwrap();
    let mut tampered = compiled.vrb2.clone();
    *tampered.last_mut().unwrap() ^= 0x01;
    assert!(matches!(host.precompile_vrb2(&tampered, &gate), Err(SandboxError::Vrb2Rejected(_))));

    // 3. 1-byte tampered AOT .cwasm rejected before unsafe deserialize.
    let mut aot = host.precompile_vrb2(&compiled.vrb2, &gate).unwrap();
    aot.cwasm_bytes[0] ^= 0xFF;
    assert!(matches!(
        host.instantiate_aot(&aot, &gate, SandboxLimits::default()),
        Err(SandboxError::AotIntegrityMismatch)
    ));

    // 4. Vuro module declaring an extern host import (`CAP_EXTERN_IMPORT`) blocked by strict_pure.
    let ext_src = r#"
module sbx::with_extern;
extern fn host_secret(x: i32) -> i32 effect(io);
fn call_ext() -> i32 effect(io) { return host_secret(7); }
"#;
    let ext_compiled = compile_to_wasm(ext_src, &WasmEmitOptions::default()).unwrap();
    assert!(matches!(
        host.precompile_vrb2(&ext_compiled.vrb2, &gate),
        Err(SandboxError::CapabilityDenied { .. })
    ));

    // 5. Raw Wasm binary attempting to import `wasi_snapshot_preview1::fd_write` blocked BEFORE instantiation.
    // Minimal valid Wasm module importing `wasi_snapshot_preview1::fd_write (i32, i32, i32, i32) -> i32`.
    let wasi_import_wasm: Vec<u8> = vec![
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // \0asm v1
        0x01, 0x09, 0x01, 0x60, 0x04, 0x7f, 0x7f, 0x7f, 0x7f, 0x01, 0x7f, // type 0: (i32*4)->i32
        0x02, 0x23, 0x01, // import section (1 import)
        0x16, b'w', b'a', b's', b'i', b'_', b's', b'n', b'a', b'p', b's', b'h', b'o', b't',
        b'_', b'p', b'r', b'e', b'v', b'i', b'e', b'w', b'1', // "wasi_snapshot_preview1"
        0x08, b'f', b'd', b'_', b'w', b'r', b'i', b't', b'e', // "fd_write"
        0x00, 0x00, // func type 0
    ];
    let wasi_err = host.instantiate_raw_wasm(&wasi_import_wasm, &gate, SandboxLimits::default());
    assert!(matches!(
        wasi_err,
        Err(SandboxError::UnauthorizedImport { ref module, ref name })
            if module == "wasi_snapshot_preview1" && name == "fd_write"
    ));
}

// ===========================================================================
// Module 3: Canonical `vuro:hitl-signed-receipt@0.3.0` Conformance Tests
// ===========================================================================

#[test]
fn test_hitl_v03_all_8_golden_parity_vectors_and_deterministic_resign() {
    let report = verify_wit_v03_parity_suite(&repo_root())
        .expect("all 8 WIT@0.3.0 parity vectors must pass");
    assert_eq!(report.wit_sha256, HITL_V3_WIT_EXPECTED_SHA256);
    assert_eq!(report.vectors_total, 8);
    assert_eq!(report.vectors_passed, 8);
    assert_eq!(report.valid_vectors, 2);
    assert_eq!(report.negative_vectors, 6);
    assert_eq!(report.deterministic_resign_matches, 2);
    assert_eq!(report.replay_checks_passed, 2);
}

#[test]
fn test_hitl_v03_concurrent_atomic_replay_and_both_algorithms() {
    let payload = b"vuro:ring1:concurrent-replay-test:v3";
    let payload_sha = Sha256::digest(payload).to_vec();

    let ed_prop = HitlProposal {
        proposal_id: "prop-concurrent-ed25519".into(),
        capability_scope: "deploy:prod".into(),
        action_summary: "Promote release artifact".into(),
        risk: RiskTier::Critical,
        payload_sha256: payload_sha.clone(),
        issued_at_ms: 1_760_100_000_000,
        expires_at_ms: 1_760_100_060_000,
    };
    let ed_seed = [0x42u8; 32];
    let ed_receipt = Arc::new(sign_ed25519_receipt(
        &ed_seed,
        ed_prop,
        AuthenticatorKind::HardwareSecurityKey,
        vec![0x11; 24],
        1_760_100_001_000,
    ));

    let verifier = Arc::new(HitlV03Verifier::new(HitlVerifierPolicy::default()));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let v = Arc::clone(&verifier);
        let r = Arc::clone(&ed_receipt);
        let sha = payload_sha.clone();
        handles.push(thread::spawn(move || {
            v.verify_and_consume(&r, &sha, 1_760_100_005_000)
        }));
    }
    let mut ok_cnt = 0usize;
    let mut replay_cnt = 0usize;
    for h in handles {
        match h.join().unwrap() {
            Ok(_) => ok_cnt += 1,
            Err(VerifyError::NonceReplayed) => replay_cnt += 1,
            Err(other) => panic!("unexpected error in replay race: {:?}", other),
        }
    }
    assert_eq!(ok_cnt, 1, "exactly ONE concurrent thread may consume a single-use receipt");
    assert_eq!(replay_cnt, 7, "all 7 concurrent replays must fail with NonceReplayed");

    // Reusing the same `proposal_id` with a fresh nonce MUST also fail with NonceReplayed.
    let same_prop_new_nonce = sign_ed25519_receipt(
        &ed_seed,
        ed_receipt.proposal.clone(),
        AuthenticatorKind::HardwareSecurityKey,
        vec![0x22; 24],
        1_760_100_002_000,
    );
    assert_eq!(
        verifier.verify_and_consume(&same_prop_new_nonce, &payload_sha, 1_760_100_005_000),
        Err(VerifyError::NonceReplayed)
    );

    // Live es256-se sign -> verify -> replay-reject.
    let p256_prop = HitlProposal {
        proposal_id: "prop-live-es256se".into(),
        capability_scope: "se:sign".into(),
        action_summary: "Authorize enclave key op".into(),
        risk: RiskTier::Irreversible,
        payload_sha256: payload_sha.clone(),
        issued_at_ms: 1_760_100_000_000,
        expires_at_ms: 1_760_100_060_000,
    };
    let p256_sk = [0x33u8; 32];
    let p256_receipt = sign_es256_se_receipt(
        &p256_sk,
        p256_prop,
        AuthenticatorKind::HardwareSecurityKey,
        vec![0xAB; 32],
        1_760_100_001_500,
    )
    .unwrap();
    assert!(verifier.verify_and_consume(&p256_receipt, &payload_sha, 1_760_100_005_000).is_ok());
    assert_eq!(
        verifier.verify_and_consume(&p256_receipt, &payload_sha, 1_760_100_005_000),
        Err(VerifyError::NonceReplayed)
    );
}

#[test]
fn test_hitl_v03_all_10_wit_verify_error_variants() {
    let payload_sha = Sha256::digest(b"vuro:v03:all-10-errors").to_vec();
    let base_prop = HitlProposal {
        proposal_id: "prop-err-matrix".into(),
        capability_scope: "vault:rotate".into(),
        action_summary: "Rotate master key".into(),
        risk: RiskTier::Critical,
        payload_sha256: payload_sha.clone(),
        issued_at_ms: 1_760_200_000_000,
        expires_at_ms: 1_760_200_060_000,
    };
    let sk = [0x55u8; 32];
    let valid = sign_es256_se_receipt(
        &sk,
        base_prop.clone(),
        AuthenticatorKind::PlatformBiometric,
        vec![0x77; 16],
        1_760_200_001_000,
    )
    .unwrap();
    let now = 1_760_200_005_000;
    let verifier = HitlV03Verifier::new(HitlVerifierPolicy::default());

    // 1. InvalidFrame (nonce < 16 bytes)
    let mut bad_frame = valid.clone();
    bad_frame.nonce = vec![1, 2, 3];
    assert_eq!(verifier.verify_and_consume(&bad_frame, &payload_sha, now), Err(VerifyError::InvalidFrame));

    // 2. UnsupportedAlgorithm (symmetric MAC ordinal=2)
    let mut bad_alg = valid.clone();
    bad_alg.alg_ordinal = 2;
    assert_eq!(verifier.verify_and_consume(&bad_alg, &payload_sha, now), Err(VerifyError::UnsupportedAlgorithm));

    // 3. UntrustedSigner
    let strict_trust = HitlV03Verifier::new(
        HitlVerifierPolicy::default().with_trusted_signer(SignatureAlg::Ed25519, vec![0xAA; 32]),
    );
    assert_eq!(strict_trust.verify_and_consume(&valid, &payload_sha, now), Err(VerifyError::UntrustedSigner));

    // 4. AuthenticatorInsufficient (`Irreversible` with `SecureEnclavePin`)
    let mut irrev_prop = base_prop.clone();
    irrev_prop.risk = RiskTier::Irreversible;
    let irrev = sign_es256_se_receipt(
        &sk,
        irrev_prop,
        AuthenticatorKind::SecureEnclavePin,
        vec![0x78; 16],
        1_760_200_001_000,
    )
    .unwrap();
    assert_eq!(verifier.verify_and_consume(&irrev, &payload_sha, now), Err(VerifyError::AuthenticatorInsufficient));

    // 5. ExpiredReceipt
    assert_eq!(
        verifier.verify_and_consume(&valid, &payload_sha, valid.proposal.expires_at_ms + 1),
        Err(VerifyError::ExpiredReceipt)
    );

    // 6. ClockSkewFuture
    let future_signed = sign_es256_se_receipt(
        &sk,
        base_prop.clone(),
        AuthenticatorKind::PlatformBiometric,
        vec![0x79; 16],
        now + DEFAULT_MAX_CLOCK_SKEW_MS + 1,
    )
    .unwrap();
    assert_eq!(verifier.verify_and_consume(&future_signed, &payload_sha, now), Err(VerifyError::ClockSkewFuture));

    // 7. PayloadSha256Mismatch
    let mut wrong_sha = payload_sha.clone();
    wrong_sha[0] ^= 0x01;
    assert_eq!(verifier.verify_and_consume(&valid, &wrong_sha, now), Err(VerifyError::PayloadSha256Mismatch));

    // 8. InvalidSignature (1-byte tampered signature)
    let mut tampered = valid.clone();
    tampered.signature[63] ^= 0x01;
    assert_eq!(verifier.verify_and_consume(&tampered, &payload_sha, now), Err(VerifyError::InvalidSignature));

    // 9. MalleableHighSSignature (construct exact twin (r, n - s))
    let p256_n: [u8; 32] = [
        0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9, 0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
    ];
    let mut high_s_receipt = valid.clone();
    let mut borrow = 0u16;
    for i in (0..32).rev() {
        let ni = p256_n[i] as u16;
        let si = valid.signature[32 + i] as u16 + borrow;
        if ni >= si {
            high_s_receipt.signature[32 + i] = (ni - si) as u8;
            borrow = 0;
        } else {
            high_s_receipt.signature[32 + i] = (256 + ni - si) as u8;
            borrow = 1;
        }
    }
    assert_eq!(
        verifier.verify_and_consume(&high_s_receipt, &payload_sha, now),
        Err(VerifyError::MalleableHighSSignature)
    );

    // 10. NonceReplayed (valid consumes once, second fails)
    assert!(verifier.verify_and_consume(&valid, &payload_sha, now).is_ok());
    assert_eq!(verifier.verify_and_consume(&valid, &payload_sha, now), Err(VerifyError::NonceReplayed));
}

#[test]
fn test_hitl_v03_cross_version_v02_domain_separation_rejected() {
    use ed25519_dalek::{Signer, SigningKey};
    let payload_sha = Sha256::digest(b"vuro:cross-version-replay-defense").to_vec();
    let prop = HitlProposal {
        proposal_id: "prop-v2-domain-replay".into(),
        capability_scope: "ledger:transfer".into(),
        action_summary: "Cross-version domain tag test".into(),
        risk: RiskTier::Critical,
        payload_sha256: payload_sha.clone(),
        issued_at_ms: 1_760_300_000_000,
        expires_at_ms: 1_760_300_060_000,
    };
    let sk = SigningKey::from_bytes(&[0x66u8; 32]);
    let mut r = HitlSignedReceipt {
        alg_ordinal: SignatureAlg::Ed25519.ordinal(),
        proposal: prop,
        authenticator: AuthenticatorKind::HardwareSecurityKey,
        signer_pubkey: sk.verifying_key().to_bytes().to_vec(),
        nonce: vec![0x99; 24],
        signed_at_ms: 1_760_300_001_000,
        signature: Vec::new(),
    };
    // Forge a valid Ed25519 signature over the frozen @0.2.0 domain tag instead of @0.3.0.
    let mut v2_preimage = build_v3_preimage(&r);
    v2_preimage[0..21].copy_from_slice(b"vuro.hitl.receipt.v2\0");
    r.signature = sk.sign(&v2_preimage).to_bytes().to_vec();

    let verifier = HitlV03Verifier::new(HitlVerifierPolicy::default());
    assert_eq!(
        verifier.verify_and_consume(&r, &payload_sha, 1_760_300_005_000),
        Err(VerifyError::InvalidSignature)
    );
}

#[test]
fn test_wasmtime_initial_memory_exceeds_ceiling_rejected_at_instantiation() {
    // Minimal valid Wasm module requesting 80 initial memory pages (5 MiB > 4 MiB ceiling).
    let huge_mem_wasm: Vec<u8> = vec![
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // \0asm v1
        0x05, 0x03, 0x01, 0x00, 0x50, // memory section: 1 memory, min=80 pages (5 MiB)
    ];
    let host = WasmtimeSandboxHost::new().unwrap();
    let res = host.instantiate_raw_wasm(
        &huge_mem_wasm,
        &CapabilityGate::strict_pure(),
        SandboxLimits::default().with_max_memory_bytes(4 * 1024 * 1024),
    );
    assert!(matches!(
        res,
        Err(SandboxError::MemoryLimitExceeded { limit_bytes: 4_194_304, attempted_bytes: 5_242_880, .. })
    ));
}

#[test]
fn test_wasmtime_100_tenant_aot_isolation_and_zero_cross_contamination() {
    let src = r#"
module sbx::tenant_hash;
fn mix_tenant(seed: i32, steps: i32) -> i32 effect(pure) {
    let mut acc = seed;
    let mut i = 0;
    while i < steps {
        acc = (acc * 31 + i + 7) & 1048575;
        i += 1;
    }
    return acc;
}
"#;
    let compiled = compile_to_wasm(src, &WasmEmitOptions::default()).unwrap();
    let host = WasmtimeSandboxHost::new().unwrap();
    let gate = CapabilityGate::strict_pure();
    let aot = host.precompile_vrb2(&compiled.vrb2, &gate).unwrap();
    let limits = SandboxLimits::default()
        .with_fuel(200_000)
        .with_max_memory_bytes(2 * 1024 * 1024);

    let mut tenants = Vec::with_capacity(100);
    for _ in 0..100 {
        tenants.push(host.instantiate_aot(&aot, &gate, limits).unwrap());
    }
    for (idx, inst) in tenants.iter_mut().enumerate() {
        let seed = (idx as i32) * 13 + 5;
        let rec = inst.call_i32_2("mix_tenant", seed, 64).unwrap();
        let mut exp = seed;
        for i in 0..64 {
            exp = (exp * 31 + i + 7) & 1_048_575;
        }
        assert_eq!(rec.value, exp);
        assert!(rec.aot_no_jit);
        assert!(rec.peak_memory_bytes <= 2 * 1024 * 1024);
    }
}
