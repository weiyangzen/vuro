// SPDX-License-Identifier: Apache-2.0
//! `Vuro v1.5` Ring-1 Audited Production Iron (`PLT-031`):
//! - [`tls_ssrf`]: Audited RFC 8446 TLS 1.3 (`rustls` + `ring` + `rustls-native-certs` + `rcgen`)
//!   with fail-closed SSRF-pinned IP dialing (replaces quarantined `tls13_stream.rs`, `Q-08`)
//! - [`wasmtime_sandbox`]: Real `wasmtime` Tier-S2 AOT no-JIT `.vrb` (`VRB2` `\0asm`) sandbox host
//!   with deterministic `!Terminate` fuel preemption, hard `4 MiB` linear-memory ceiling, and
//!   zero-capability import gating
//! - [`hitl_v03`]: Canonical `vuro:hitl-signed-receipt@0.3.0` conformance library supporting both
//!   `es256-se` (low-S NIST P-256) and `ed25519` (RFC 8032 strict), zero symmetric MAC fallback,
//!   and atomic single-use replay defense

pub mod hitl_v03;
pub mod tls_ssrf;
pub mod wasmtime_sandbox;

pub const RING_CLASS: &str = "ring1";
pub const BLUEPRINT_ITEM: &str = "PLT-031";

pub use hitl_v03::{
    build_v3_preimage, sign_ed25519_receipt, sign_es256_se_receipt, verify_ed25519_strict,
    verify_es256_se_low_s, verify_wit_v03_parity_suite, AuthenticatorKind, HitlProposal,
    HitlSignedReceipt, HitlV03Verifier, HitlVerifierPolicy, ParitySuiteReport, RiskTier,
    SignatureAlg, VerifyError, DEFAULT_MAX_CLOCK_SKEW_MS, HITL_V3_DOMAIN_TAG,
    HITL_V3_WIT_EXPECTED_SHA256, SYMMETRIC_MAC_ALLOWED,
};
pub use tls_ssrf::{
    build_tls13_client_config, classify_ip_egress, classify_ipv4_egress, classify_ipv6_egress,
    validate_socket_addr_egress, DnsResolver, EphemeralCa, EphemeralTls13Server, LoopbackPolicy,
    PinnedTarget, RootStoreReport, SsrfDenyReason, SsrfPinnedTlsDialer, SsrfPolicy,
    StaticDnsResolver, SystemDnsResolver, Tls13Stream, TlsConnectionReceipt, TlsSsrfError,
    TrustRootMode,
};
pub use wasmtime_sandbox::{
    AotVrb2Artifact, CapabilityGate, ExecReceipt, SandboxError, SandboxInstance, SandboxLimits,
    WasmtimeSandboxHost, DEFAULT_FUEL_BUDGET, DEFAULT_MAX_MEMORY_BYTES,
};
