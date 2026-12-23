// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `vuro audit` Supply-Chain Attestation, Reproducible CycloneDX 1.5 & SPDX 2.3 SBOM Exporter,
//! Transitive `effect(...)` Capability Graph, Signed Advisory Checker & 25 Official Seed Packages (`V2-PM-03`).

#![forbid(unsafe_code)]

pub mod advisory;
pub mod capability_graph;
pub mod sbom;
pub mod seed_verifier;

pub use advisory::{
    audit_lockfile, sign_advisory_feed, verify_advisory_feed, AdvisoryFeedBody, AuditReport,
    MatchedAdvisory, SecurityAdvisory, SignedAdvisoryFeed, ADVISORY_FEED_DOMAIN,
};
pub use capability_graph::{
    build_capability_graph, CapabilityEdge, CapabilityGraph, CapabilityNode,
};
pub use sbom::{emit_cyclonedx_1_5, emit_spdx_2_3};
pub use seed_verifier::{
    verify_all_seed_packages, SeedVerificationEntry, SeedsVerificationReport,
    OFFICIAL_SEED_PACKAGES,
};
