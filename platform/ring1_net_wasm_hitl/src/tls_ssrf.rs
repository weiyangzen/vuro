// SPDX-License-Identifier: Apache-2.0
//! Ring-1 Audited RFC 8446 TLS 1.3 Client/Server + X.509 Validation + SSRF-Pinned Dialer.
//!
//! Permanently replaces the quarantined non-RFC-8446 hand-rolled `tls13_stream.rs` (`Q-08`)
//! with audited `rustls` + `ring` + `rustls-native-certs` + `rcgen` PKI, enforcing:
//! - TLS 1.3 ONLY (`&[&rustls::version::TLS13]`, zero downgrade to TLS 1.2 or plaintext)
//! - Full X.509 chain, SAN hostname, validity window, and TLS 1.3 `CertificateVerify` validation
//! - Fail-closed SSRF-pinned IP dialing rejecting loopback, RFC1918, link-local, cloud IMDS
//!   (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`), CGNAT, ULA,
//!   IPv4-mapped/tunnel IPv6 smuggling, obfuscated numeric IP literals, and DNS rebinding TOCTOU
//! - Explicit `LoopbackPolicy::AllowLoopbackForLocalTest` opt-in solely for local test servers

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_PIN_TTL: Duration = Duration::from_secs(60);
pub const DEFAULT_IO_TIMEOUT: Duration = Duration::from_secs(5);

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SsrfDenyReason {
    InvalidPortZero = 1,
    PortNotAllowlisted = 2,
    ForbiddenInternalHostname = 3,
    ObfuscatedNumericIpHost = 4,
    UnspecifiedOrBroadcast = 5,
    Loopback = 6,
    Rfc1918Private = 7,
    LinkLocal = 8,
    CloudMetadataImds = 9,
    CarrierGradeNat = 10,
    UniqueLocalIpv6 = 11,
    Multicast = 12,
    ReservedOrDocumentation = 13,
    Ipv4MappedOrTunnelSmuggling = 14,
    ForgedPinToken = 15,
    PinExpired = 16,
}

impl fmt::Display for SsrfDenyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

#[derive(Debug)]
pub enum TlsSsrfError {
    SsrfBlocked(SsrfDenyReason),
    DnsResolutionFailed(String),
    InvalidServerName(String),
    TrustStoreError(String),
    TlsConfigError(String),
    TcpConnectFailed(io::Error),
    TlsHandshakeFailed(io::Error),
    IoError(io::Error),
    CertGenError(String),
    ProtocolError(String),
}

impl fmt::Display for TlsSsrfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SsrfBlocked(r) => write!(f, "SSRF egress blocked: {}", r),
            Self::DnsResolutionFailed(h) => write!(f, "DNS resolution failed for `{}`", h),
            Self::InvalidServerName(h) => write!(f, "invalid TLS SNI server name `{}`", h),
            Self::TrustStoreError(e) => write!(f, "X.509 trust store error: {}", e),
            Self::TlsConfigError(e) => write!(f, "rustls TLS 1.3 config error: {}", e),
            Self::TcpConnectFailed(e) => write!(f, "TCP connect failed: {}", e),
            Self::TlsHandshakeFailed(e) => write!(f, "TLS 1.3 handshake/X.509 verification failed: {}", e),
            Self::IoError(e) => write!(f, "TLS I/O error: {}", e),
            Self::CertGenError(e) => write!(f, "ephemeral PKI generation error: {}", e),
            Self::ProtocolError(e) => write!(f, "protocol error: {}", e),
        }
    }
}

impl std::error::Error for TlsSsrfError {}

/// Explicit loopback handling policy. Default is fail-closed `Deny`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopbackPolicy {
    /// Production default: unconditionally reject `127.0.0.0/8` and `::1`.
    Deny,
    /// Explicit local-test opt-in: allow `127.0.0.1` / `::1` ONLY on the listed ports
    /// while STILL blocking RFC1918, link-local, IMDS, CGNAT, ULA, and IPv6 smuggling.
    AllowLoopbackForLocalTest { allowed_ports: Vec<u16> },
}

#[derive(Debug, Clone)]
pub struct SsrfPolicy {
    pub loopback: LoopbackPolicy,
    pub allowed_ports: Vec<u16>,
    pub pin_ttl: Duration,
    pub connect_timeout: Duration,
    pub io_timeout: Duration,
}

impl Default for SsrfPolicy {
    fn default() -> Self {
        Self {
            loopback: LoopbackPolicy::Deny,
            allowed_ports: vec![443],
            pin_ttl: DEFAULT_PIN_TTL,
            connect_timeout: DEFAULT_IO_TIMEOUT,
            io_timeout: DEFAULT_IO_TIMEOUT,
        }
    }
}

impl SsrfPolicy {
    /// Strict production HTTPS policy (port 443 only, loopback/RFC1918/IMDS all blocked).
    pub fn strict_https() -> Self {
        Self::default()
    }

    /// Explicit opt-in policy for local loopback TLS 1.3 test servers on a single ephemeral port.
    pub fn allow_loopback_for_local_test(port: u16) -> Self {
        Self {
            loopback: LoopbackPolicy::AllowLoopbackForLocalTest { allowed_ports: vec![port] },
            allowed_ports: vec![port],
            pin_ttl: DEFAULT_PIN_TTL,
            connect_timeout: Duration::from_secs(3),
            io_timeout: Duration::from_secs(3),
        }
    }

    fn is_loopback_permitted(&self, port: u16) -> bool {
        match &self.loopback {
            LoopbackPolicy::Deny => false,
            LoopbackPolicy::AllowLoopbackForLocalTest { allowed_ports } => {
                allowed_ports.is_empty() || allowed_ports.contains(&port)
            }
        }
    }
}

pub trait DnsResolver: Send + Sync {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, TlsSsrfError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDnsResolver;

impl DnsResolver for SystemDnsResolver {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, TlsSsrfError> {
        let addrs: Vec<SocketAddr> = (host, port)
            .to_socket_addrs()
            .map_err(|_| TlsSsrfError::DnsResolutionFailed(host.to_string()))?
            .collect();
        if addrs.is_empty() {
            return Err(TlsSsrfError::DnsResolutionFailed(host.to_string()));
        }
        Ok(addrs)
    }
}

/// Deterministic stub resolver for offline local-test SNI-to-loopback & DNS-rebinding tests.
#[derive(Debug, Clone)]
pub struct StaticDnsResolver {
    pub entries: Vec<(String, Vec<IpAddr>)>,
}

impl StaticDnsResolver {
    pub fn single(host: &str, ip: IpAddr) -> Self {
        Self { entries: vec![(host.to_ascii_lowercase(), vec![ip])] }
    }

    pub fn multi(host: &str, ips: Vec<IpAddr>) -> Self {
        Self { entries: vec![(host.to_ascii_lowercase(), ips)] }
    }
}

impl DnsResolver for StaticDnsResolver {
    fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, TlsSsrfError> {
        let low = host.to_ascii_lowercase();
        for (h, ips) in &self.entries {
            if h == &low {
                return Ok(ips.iter().map(|&ip| SocketAddr::new(ip, port)).collect());
            }
        }
        Err(TlsSsrfError::DnsResolutionFailed(host.to_string()))
    }
}

/// Classify an IPv4 address for SSRF egress safety.
pub fn classify_ipv4_egress(ip: Ipv4Addr) -> Result<(), SsrfDenyReason> {
    let o = ip.octets();
    if o[0] == 0 || o == [255, 255, 255, 255] {
        return Err(SsrfDenyReason::UnspecifiedOrBroadcast);
    }
    if o[0] == 127 {
        return Err(SsrfDenyReason::Loopback);
    }
    if o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168) {
        return Err(SsrfDenyReason::Rfc1918Private);
    }
    if o[0] == 169 && o[1] == 254 {
        if (o[2] == 169 && o[3] >= 250) || (o[2] == 170 && o[3] == 2) {
            return Err(SsrfDenyReason::CloudMetadataImds);
        }
        return Err(SsrfDenyReason::LinkLocal);
    }
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return Err(if o == [100, 100, 100, 200] {
            SsrfDenyReason::CloudMetadataImds
        } else {
            SsrfDenyReason::CarrierGradeNat
        });
    }
    if (o[0] & 0xf0) == 224 {
        return Err(SsrfDenyReason::Multicast);
    }
    if (o[0] & 0xf0) == 240
        || (o[0] == 192 && o[1] == 0 && (o[2] == 0 || o[2] == 2))
        || (o[0] == 192 && o[1] == 88 && o[2] == 99)
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)
    {
        return Err(SsrfDenyReason::ReservedOrDocumentation);
    }
    Ok(())
}

/// Classify an IPv6 address for SSRF egress safety (including IPv4-mapped & tunnel smuggling).
pub fn classify_ipv6_egress(ip: Ipv6Addr) -> Result<(), SsrfDenyReason> {
    let s = ip.segments();
    if ip.is_unspecified() {
        return Err(SsrfDenyReason::UnspecifiedOrBroadcast);
    }
    if ip.is_loopback() {
        return Err(SsrfDenyReason::Loopback);
    }
    let low_v4 = Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8);
    if (s[0..5] == [0; 5] && s[5] == 0xffff)
        || (s[0..4] == [0; 4] && s[4] == 0xffff && s[5] == 0)
        || s[0..6] == [0; 6]
    {
        return Err(SsrfDenyReason::Ipv4MappedOrTunnelSmuggling);
    }
    if s[0] == 0x0064 && s[1] == 0xff9b && (s[2..6] == [0; 4] || s[2] == 1) && classify_ipv4_egress(low_v4).is_err() {
        return Err(SsrfDenyReason::Ipv4MappedOrTunnelSmuggling);
    }
    if s[0] == 0x2002 {
        let v4 = Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8);
        if classify_ipv4_egress(v4).is_err() {
            return Err(SsrfDenyReason::Ipv4MappedOrTunnelSmuggling);
        }
    }
    if s[0] == 0x2001 && s[1] == 0 {
        let xor_c = Ipv4Addr::new(!((s[6] >> 8) as u8), !(s[6] as u8), !((s[7] >> 8) as u8), !(s[7] as u8));
        let srv = Ipv4Addr::new((s[2] >> 8) as u8, s[2] as u8, (s[3] >> 8) as u8, s[3] as u8);
        if classify_ipv4_egress(xor_c).is_err() || classify_ipv4_egress(srv).is_err() {
            return Err(SsrfDenyReason::Ipv4MappedOrTunnelSmuggling);
        }
        return Err(SsrfDenyReason::ReservedOrDocumentation);
    }
    if (s[0] & 0xfe00) == 0xfc00 {
        if s[0] == 0xfd00 && s[1] == 0x0ec2 && s[7] == 0x0254 {
            return Err(SsrfDenyReason::CloudMetadataImds);
        }
        return Err(SsrfDenyReason::UniqueLocalIpv6);
    }
    if (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xffc0) == 0xfec0 {
        return Err(SsrfDenyReason::LinkLocal);
    }
    if (s[0] & 0xff00) == 0xff00 {
        return Err(SsrfDenyReason::Multicast);
    }
    if (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] == 0x0100 && s[1..4] == [0; 3])
        || (s[0] == 0x2001 && s[1] == 2 && s[2] == 0)
    {
        return Err(SsrfDenyReason::ReservedOrDocumentation);
    }
    Ok(())
}

pub fn classify_ip_egress(ip: IpAddr) -> Result<(), SsrfDenyReason> {
    match ip {
        IpAddr::V4(v4) => classify_ipv4_egress(v4),
        IpAddr::V6(v6) => classify_ipv6_egress(v6),
    }
}

pub fn validate_socket_addr_egress(addr: SocketAddr, policy: &SsrfPolicy) -> Result<(), TlsSsrfError> {
    if addr.port() == 0 {
        return Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::InvalidPortZero));
    }
    if !policy.allowed_ports.is_empty() && !policy.allowed_ports.contains(&addr.port()) {
        return Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::PortNotAllowlisted));
    }
    match classify_ip_egress(addr.ip()) {
        Ok(()) => Ok(()),
        Err(SsrfDenyReason::Loopback) if policy.is_loopback_permitted(addr.port()) => Ok(()),
        Err(reason) => Err(TlsSsrfError::SsrfBlocked(reason)),
    }
}

fn detect_obfuscated_ipv4_host(host: &str) -> bool {
    if host.is_empty() || host.parse::<Ipv4Addr>().is_ok() {
        return false;
    }
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() <= 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && if let Some(h) = p.strip_prefix("0x").or_else(|| p.strip_prefix("0X")) {
                    !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())
                } else {
                    p.bytes().all(|b| b.is_ascii_digit())
                }
        })
}

fn validate_hostname_syntax(raw: &str, allow_loopback_name: bool) -> Result<String, SsrfDenyReason> {
    let t = raw.trim_end_matches('.');
    let h = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(t);
    if h.is_empty()
        || h.len() > 253
        || h.bytes().any(|b| b <= 0x20 || b >= 0x7f || matches!(b, b'@' | b'/' | b'\\' | b'?' | b'#' | b'%'))
    {
        return Err(SsrfDenyReason::ForbiddenInternalHostname);
    }
    let lo = h.to_ascii_lowercase();
    if !allow_loopback_name && (lo == "localhost" || lo.ends_with(".localhost")) {
        return Err(SsrfDenyReason::ForbiddenInternalHostname);
    }
    if lo == "metadata" || lo == "instance-data" || lo.ends_with(".internal") {
        return Err(SsrfDenyReason::ForbiddenInternalHostname);
    }
    if detect_obfuscated_ipv4_host(&lo) {
        return Err(SsrfDenyReason::ObfuscatedNumericIpHost);
    }
    Ok(lo)
}

/// Cryptographically MAC-bound resolved `(sni_host, SocketAddr)` preventing DNS-rebinding TOCTOU.
#[derive(Debug, Clone)]
pub struct PinnedTarget {
    sni_host: String,
    pinned_addr: SocketAddr,
    expires_at: Instant,
    nonce_tag: [u8; 32],
}

impl PinnedTarget {
    pub fn sni_host(&self) -> &str {
        &self.sni_host
    }

    pub fn socket_addr(&self) -> SocketAddr {
        self.pinned_addr
    }

    /// Return a tampered copy (for adversarial pin-forgery tests).
    pub fn with_forged_addr(&self, forged: SocketAddr) -> Self {
        let mut c = self.clone();
        c.pinned_addr = forged;
        c
    }
}

/// Trust root source for `rustls` X.509 certificate verification (0 MPL/GPL bundles).
#[derive(Debug, Clone)]
pub enum TrustRootMode {
    /// Load host OS system root CA certificates via `rustls-native-certs`.
    NativeOsRoots,
    /// Pin explicit DER-encoded CA root certificate(s); fail-closed on any other CA.
    PinnedCaDer(Vec<CertificateDer<'static>>),
}

#[derive(Debug, Clone)]
pub struct RootStoreReport {
    pub loaded_roots: usize,
    pub ignored_os_errors: usize,
}

#[allow(deprecated)]
fn ring_crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn build_tls13_client_config(trust: &TrustRootMode) -> Result<(Arc<ClientConfig>, RootStoreReport), TlsSsrfError> {
    let mut store = RootCertStore::empty();
    let report = match trust {
        TrustRootMode::NativeOsRoots => {
            let res = rustls_native_certs::load_native_certs();
            let mut loaded = 0usize;
            for cert in res.certs {
                if store.add(cert).is_ok() {
                    loaded += 1;
                }
            }
            if loaded == 0 {
                return Err(TlsSsrfError::TrustStoreError(format!(
                    "no valid OS native root CAs loaded (errors: {})",
                    res.errors.len()
                )));
            }
            RootStoreReport { loaded_roots: loaded, ignored_os_errors: res.errors.len() }
        }
        TrustRootMode::PinnedCaDer(ders) => {
            if ders.is_empty() {
                return Err(TlsSsrfError::TrustStoreError("empty pinned CA root list".into()));
            }
            for der in ders {
                store
                    .add(der.clone())
                    .map_err(|e| TlsSsrfError::TrustStoreError(format!("invalid pinned CA DER: {}", e)))?;
            }
            RootStoreReport { loaded_roots: ders.len(), ignored_os_errors: 0 }
        }
    };

    let provider = ring_crypto_provider();
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| TlsSsrfError::TlsConfigError(e.to_string()))?
        .with_root_certificates(store)
        .with_no_client_auth();

    Ok((Arc::new(cfg), report))
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TlsConnectionReceipt {
    pub sni_host: String,
    pub peer_addr: String,
    pub protocol_version: String,
    pub cipher_suite: String,
    pub peer_cert_chain_len: usize,
    pub peer_leaf_sha256_hex: String,
    pub loaded_root_cas: usize,
}

pub struct Tls13Stream {
    inner: StreamOwned<ClientConnection, TcpStream>,
    receipt: TlsConnectionReceipt,
}

impl Tls13Stream {
    pub fn receipt(&self) -> &TlsConnectionReceipt {
        &self.receipt
    }
}

impl Read for Tls13Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for Tls13Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub struct SsrfPinnedTlsDialer<R: DnsResolver = SystemDnsResolver> {
    policy: SsrfPolicy,
    resolver: R,
    pin_secret: [u8; 32],
}

impl SsrfPinnedTlsDialer<SystemDnsResolver> {
    pub fn new(policy: SsrfPolicy) -> Self {
        Self::with_resolver(policy, SystemDnsResolver)
    }
}

impl<R: DnsResolver> SsrfPinnedTlsDialer<R> {
    pub fn with_resolver(policy: SsrfPolicy, resolver: R) -> Self {
        let mut pin_secret = [0u8; 32];
        // Use ring CSPRNG via rustls default provider SecureRandom.
        let _ = ring_crypto_provider()
            .secure_random
            .fill(&mut pin_secret);
        Self { policy, resolver, pin_secret }
    }

    pub fn policy(&self) -> &SsrfPolicy {
        &self.policy
    }

    pub fn resolve_and_pin(&self, host: &str, port: u16) -> Result<PinnedTarget, TlsSsrfError> {
        if port == 0 {
            return Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::InvalidPortZero));
        }
        if !self.policy.allowed_ports.is_empty() && !self.policy.allowed_ports.contains(&port) {
            return Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::PortNotAllowlisted));
        }
        let allow_lb = self.policy.is_loopback_permitted(port);
        let norm = validate_hostname_syntax(host, allow_lb).map_err(TlsSsrfError::SsrfBlocked)?;
        let cands = if let Ok(ip) = norm.parse::<IpAddr>() {
            vec![SocketAddr::new(ip, port)]
        } else {
            self.resolver.resolve(&norm, port)?
        };
        if cands.is_empty() {
            return Err(TlsSsrfError::DnsResolutionFailed(norm));
        }
        // Validate EVERY candidate IP so mixed public+private DNS rebinding fails closed.
        for &c in &cands {
            validate_socket_addr_egress(c, &self.policy)?;
        }
        let chosen = cands[0];
        let expires_at = Instant::now() + self.policy.pin_ttl;
        let nonce_tag = self.compute_pin_tag(&norm, chosen);
        Ok(PinnedTarget { sni_host: norm, pinned_addr: chosen, expires_at, nonce_tag })
    }

    pub fn verify_pin(&self, pin: &PinnedTarget) -> Result<(), TlsSsrfError> {
        let expected = self.compute_pin_tag(&pin.sni_host, pin.pinned_addr);
        if !ct_eq_32(&expected, &pin.nonce_tag) {
            return Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::ForgedPinToken));
        }
        if Instant::now() > pin.expires_at {
            return Err(TlsSsrfError::SsrfBlocked(SsrfDenyReason::PinExpired));
        }
        validate_socket_addr_egress(pin.pinned_addr, &self.policy)
    }

    /// Connect to a pre-validated `PinnedTarget` and perform a full RFC 8446 TLS 1.3 handshake.
    pub fn connect_pinned_tls13(
        &self,
        pin: &PinnedTarget,
        trust: &TrustRootMode,
    ) -> Result<Tls13Stream, TlsSsrfError> {
        self.verify_pin(pin)?;
        let (cfg, root_report) = build_tls13_client_config(trust)?;
        let server_name = ServerName::try_from(pin.sni_host.clone())
            .map_err(|_| TlsSsrfError::InvalidServerName(pin.sni_host.clone()))?;

        let tcp = TcpStream::connect_timeout(&pin.pinned_addr, self.policy.connect_timeout)
            .map_err(TlsSsrfError::TcpConnectFailed)?;
        let _ = tcp.set_read_timeout(Some(self.policy.io_timeout));
        let _ = tcp.set_write_timeout(Some(self.policy.io_timeout));
        let _ = tcp.set_nodelay(true);

        let conn = ClientConnection::new(cfg, server_name)
            .map_err(|e| TlsSsrfError::TlsConfigError(e.to_string()))?;
        let mut stream = StreamOwned::new(conn, tcp);

        while stream.conn.is_handshaking() {
            stream
                .conn
                .complete_io(&mut stream.sock)
                .map_err(TlsSsrfError::TlsHandshakeFailed)?;
        }

        let proto = stream
            .conn
            .protocol_version()
            .ok_or_else(|| TlsSsrfError::ProtocolError("missing negotiated TLS version".into()))?;
        if proto != rustls::ProtocolVersion::TLSv1_3 {
            return Err(TlsSsrfError::ProtocolError(format!("unexpected TLS version {:?}", proto)));
        }
        let suite = stream
            .conn
            .negotiated_cipher_suite()
            .map(|cs| format!("{:?}", cs.suite()))
            .unwrap_or_else(|| "UNKNOWN".into());
        let certs = stream
            .conn
            .peer_certificates()
            .ok_or_else(|| TlsSsrfError::ProtocolError("server presented no X.509 certificate chain".into()))?;
        if certs.is_empty() {
            return Err(TlsSsrfError::ProtocolError("empty peer X.509 certificate chain".into()));
        }
        let leaf_digest = Sha256::digest(certs[0].as_ref());
        let receipt = TlsConnectionReceipt {
            sni_host: pin.sni_host.clone(),
            peer_addr: pin.pinned_addr.to_string(),
            protocol_version: format!("{:?}", proto),
            cipher_suite: suite,
            peer_cert_chain_len: certs.len(),
            peer_leaf_sha256_hex: to_hex(&leaf_digest),
            loaded_root_cas: root_report.loaded_roots,
        };
        Ok(Tls13Stream { inner: stream, receipt })
    }

    pub fn connect_tls13(
        &self,
        host: &str,
        port: u16,
        trust: &TrustRootMode,
    ) -> Result<Tls13Stream, TlsSsrfError> {
        let pin = self.resolve_and_pin(host, port)?;
        self.connect_pinned_tls13(&pin, trust)
    }

    /// Perform an authenticated HTTPS `HEAD` probe over TLS 1.3 and return receipt + HTTP status line.
    pub fn https_head_probe(
        &self,
        host: &str,
        port: u16,
        path: &str,
        trust: &TrustRootMode,
    ) -> Result<(TlsConnectionReceipt, String), TlsSsrfError> {
        let mut stream = self.connect_tls13(host, port, trust)?;
        let req = format!(
            "HEAD {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: vuro-ring1-tls13/1.5\r\nConnection: close\r\n\r\n",
            path, host
        );
        stream.write_all(req.as_bytes()).map_err(TlsSsrfError::IoError)?;
        stream.flush().map_err(TlsSsrfError::IoError)?;

        let mut resp = Vec::with_capacity(512);
        let mut chunk = [0u8; 512];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    resp.extend_from_slice(&chunk[..n]);
                    if resp.windows(4).any(|w| w == b"\r\n\r\n") || resp.len() >= 4096 {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(TlsSsrfError::IoError(e)),
            }
        }
        let text = String::from_utf8_lossy(&resp);
        let status_line = text
            .lines()
            .next()
            .map(str::trim)
            .filter(|l| l.starts_with("HTTP/1."))
            .ok_or_else(|| TlsSsrfError::ProtocolError("missing HTTP/1.x status line".into()))?
            .to_string();
        Ok((stream.receipt().clone(), status_line))
    }

    fn compute_pin_tag(&self, host: &str, addr: SocketAddr) -> [u8; 32] {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.pin_secret).expect("HMAC key len");
        mac.update(b"vuro.ring1.ssrf.pin.v1\0");
        mac.update(host.as_bytes());
        mac.update(&[0u8]);
        match addr.ip() {
            IpAddr::V4(v4) => {
                mac.update(&[4u8]);
                mac.update(&v4.octets());
            }
            IpAddr::V6(v6) => {
                mac.update(&[6u8]);
                mac.update(&v6.octets());
            }
        }
        mac.update(&addr.port().to_be_bytes());
        mac.finalize().into_bytes().into()
    }
}

// ---------------------------------------------------------------------------
// Ephemeral ECDSA P-256 PKI & Local TLS 1.3 Test Server (`rcgen` + `rustls`)
// ---------------------------------------------------------------------------

pub struct EphemeralCa {
    cert: Certificate,
    key: KeyPair,
    pub ca_der: CertificateDer<'static>,
}

impl EphemeralCa {
    pub fn generate(common_name: &str) -> Result<Self, TlsSsrfError> {
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, common_name);
        params.distinguished_name = dn;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| TlsSsrfError::CertGenError(e.to_string()))?;
        let cert = params
            .self_signed(&key)
            .map_err(|e| TlsSsrfError::CertGenError(e.to_string()))?;
        let ca_der = cert.der().clone();
        Ok(Self { cert, key, ca_der })
    }

    pub fn issue_server_leaf(
        &self,
        san_dns_names: Vec<String>,
    ) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), TlsSsrfError> {
        let mut params = CertificateParams::new(san_dns_names)
            .map_err(|e| TlsSsrfError::CertGenError(e.to_string()))?;
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let leaf_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| TlsSsrfError::CertGenError(e.to_string()))?;
        let leaf_cert = params
            .signed_by(&leaf_key, &self.cert, &self.key)
            .map_err(|e| TlsSsrfError::CertGenError(e.to_string()))?;
        let chain = vec![leaf_cert.der().clone(), self.ca_der.clone()];
        let pkcs8 = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
        Ok((chain, pkcs8))
    }
}

pub struct EphemeralTls13Server {
    addr: SocketAddr,
    leaf_sha256_hex: String,
    stop: Arc<AtomicBool>,
    handled: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl EphemeralTls13Server {
    pub fn start(
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<Self, TlsSsrfError> {
        let leaf_sha256_hex = to_hex(&Sha256::digest(chain[0].as_ref()));
        let provider = ring_crypto_provider();
        let server_cfg = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| TlsSsrfError::TlsConfigError(e.to_string()))?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(|e| TlsSsrfError::TlsConfigError(e.to_string()))?;
        let server_cfg = Arc::new(server_cfg);

        let listener = TcpListener::bind("127.0.0.1:0").map_err(TlsSsrfError::TcpConnectFailed)?;
        let addr = listener.local_addr().map_err(TlsSsrfError::TcpConnectFailed)?;
        let _ = listener.set_nonblocking(true);

        let stop = Arc::new(AtomicBool::new(false));
        let handled = Arc::new(AtomicUsize::new(0));
        let stop_bg = Arc::clone(&stop);
        let handled_bg = Arc::clone(&handled);

        let thread = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((sock, _)) => {
                        let _ = sock.set_nonblocking(false);
                        let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                        if let Ok(conn) = ServerConnection::new(Arc::clone(&server_cfg)) {
                            let mut tls = StreamOwned::new(conn, sock);
                            let mut buf = [0u8; 1024];
                            if tls.read(&mut buf).is_ok() {
                                let resp = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 17\r\nConnection: close\r\n\r\nvuro-ring1-tls13\n";
                                let _ = tls.write_all(resp);
                                let _ = tls.flush();
                                handled_bg.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self { addr, leaf_sha256_hex, stop, handled, thread: Some(thread) })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn leaf_sha256_hex(&self) -> &str {
        &self.leaf_sha256_hex
    }

    pub fn handled_requests(&self) -> usize {
        self.handled.load(Ordering::Relaxed)
    }
}

impl Drop for EphemeralTls13Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xF) as usize] as char);
    }
    s
}
