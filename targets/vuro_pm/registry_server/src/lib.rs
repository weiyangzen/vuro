// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Live `vuro.pm` Content-Addressed Registry Server (`V2-PM-01`).
//!
//! Serves immutable BLAKE3/SHA-256 content-addressed `.vpkg` tarballs + sparse SemVer indexes,
//! enforces yank-only immutable releases (HTTP 409 on overwrite), anti-typosquatting Levenshtein
//! distance `<= 2` guard (HTTP 422), real Ed25519 (`ed25519-dalek`) & GitHub OIDC trusted
//! publisher verification, and an append-only RFC 6962 Merkle transparency log.

#![forbid(unsafe_code)]

pub mod crypto;
pub mod http_server;
pub mod merkle;
pub mod registry;
pub mod tarball;
pub mod typosquat;

pub use crypto::{
    blake3_bytes, blake3_hex, canonical_checkpoint_message, canonical_publish_message,
    canonical_yank_message, decode_hex_exact, ed25519_pubkey_from_seed, ed25519_sign_bytes,
    ed25519_verify_bytes, mint_oidc_jwt, sha256_bytes, sha256_hex, verify_github_oidc_jwt,
    OidcClaims, OidcTrustPolicy, DEFAULT_OIDC_AUDIENCE, GITHUB_OIDC_ISSUER,
};
pub use http_server::{spawn_registry_server, RunningServer};
pub use merkle::{
    rfc6962_leaf_hash, rfc6962_node_hash, rfc6962_tree_hash, verify_checkpoint,
    verify_consistency_proof, verify_inclusion_proof, ConsistencyProof, InclusionProof,
    LogLeafPayload, SignedCheckpoint, TransparencyLog,
};
pub use registry::{
    ApiError, ConsistencyResponse, ProofResponse, PublishRequest, PublishResponse, RegistryCore,
    SparseIndexEntry, YankResponse,
};
pub use tarball::{
    extract_vpkg_safe, inspect_and_verify_vpkg, is_valid_semver, normalize_effects, pack_vpkg_dir,
    pack_vpkg_map, parse_vpkg_manifest, validate_permissive_license, InspectedVpkg, ManifestDep,
    VpkgManifest,
};
pub use typosquat::{
    check_typosquat, confusable_skeleton, damerau_levenshtein, levenshtein, sparse_index_path,
    validate_package_name, TyposquatViolation,
};
