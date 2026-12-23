# Leaf 2: Production `vuro.pm` Sovereign Package Registry & Supply-Chain Security (`LEAF_VuroPM_Registry`)

```yaml
blueprint_id: LEAF_VuroPM_Registry
role: leaf
same_name_gantt: docs/blueprints_v2/12_LEAF_VuroPM_Registry_Gantt.md
stable_id_pattern: "^V2-PM-[0-9]{2}$"
revision: b3ehive-v3.3-v2_0
budget_enforcement: empirical
```

## Purpose

Upgrades `platform/sovereign_registry` from a local offline prototype into a live, deployable, zero-`postinstall`, cryptographically attested `vuro.pm` open-source package registry & CLI (`vuro add`, `vuro publish`, `vuro audit`, `vuro.lock`).

## Checklist

### L3 — Live `vuro.pm` Registry Service & Deterministic `vuro.lock` PubGrub Resolver

- [ ] [V2-PM-01] Live `vuro.pm` Content-Addressed Registry Server & Edge Storage (Cloudflare Workers/R2/D1 + Self-Hostable Rust Binary): serves immutable BLAKE3/SHA-256 content-addressed `.vpkg` tarballs + sparse SemVer index over HTTP/3, enforces immutable published versions (yank-only, never overwrite!), anti-typosquatting Levenshtein name guard, OIDC trusted publishing (GitHub Actions keyless + Ed25519 publisher keys), and Merkle transparency log append proofs. Gate PASS runs live local/edge registry server publishing, yanking, verifying Merkle inclusion proofs, and rejecting overwrite & typosquat attacks (`0` bypasses).
  - layer: L3
  - depends_on: [Vuro_V2_Master#V2-M-01, PLT_Vuro2_Core#V2-PLT-01, PLT_Vuro2_Core#V2-PLT-04]
  - owned_paths: targets/vuro_pm/registry_server/, verify/gates/V2-PM-01.sh
  - oracle: verify/gates/V2-PM-01.sh
  - tier: T3
  - budget: loc<4600
  - est_loc: 3950
  - estimate_basis: 1,450 retained (sovereign_registry protocol & hashing core) + 2,500 new (HTTP/3 sparse index server, R2/S3/disk blob backend, OIDC/Ed25519 publisher auth & Merkle log)
  - capability: vuropm_live_content_addressed_registry
  - canon: [C-VURO-V16, C-OPEN-LICENSE]

- [ ] [V2-PM-02] Deterministic PubGrub Dependency Resolver, `vuro.lock` & Zero-`postinstall` `vuro add/publish` CLI: implements complete PubGrub version conflict resolution with human-readable error explanations, deterministic `vuro.lock` pinning exact BLAKE3 hashes + Ed25519 signatures + declared `effect(...)` capability sets per transitive crate, offline vendor mirror (`vuro vendor`), and hard architectural prohibition of install-time scripts (`0` `postinstall` execution!). Gate PASS resolves a 120-package diamond dependency graph in `< 80 ms`, rejects tampered `.vpkg` hashes & undeclared `effect(net/fs)` escalations, and proves `0` subprocess spawns during `vuro install`.
  - layer: L3
  - depends_on: [V2-PM-01]
  - owned_paths: targets/vuro_pm/cli_resolver_lockfile/, verify/gates/V2-PM-02.sh
  - oracle: verify/gates/V2-PM-02.sh
  - tier: T3
  - budget: loc<4500
  - est_loc: 3650
  - estimate_basis: 1,150 retained (sovereign_build & lockfile parser core) + 2,500 new (PubGrub solver, effect-escalation gate, vuro add/publish/vendor CLI)
  - capability: vuropm_pubgrub_cli_zero_postinstall
  - canon: [C-VURO-V16, C-OPEN-LICENSE]

### L4 — Supply-Chain SBOM, Capability Audit & 25-Package Official Stdlib/Community Seed

- [ ] [V2-PM-03] `vuro audit` Supply-Chain Attestation, CycloneDX/SPDX SBOM Exporter & 25 Core `vuro.pm` Seed Packages: generates reproducible CycloneDX/SPDX SBOMs + per-dependency `effect(...)` capability graphs, audits lockfiles against signed advisory feeds, and publishes 25 verified official seed packages (`vuro-json`, `vuro-http`, `vuro-sql`, `vuro-crypto`, `vuro-regex`, `vuro-csv`, `vuro-toml`, `vuro-simd-math`, etc.) with 100% pass across Wasm & Native AOT. Gate PASS runs 25-package end-to-end `vuro publish -> vuro add -> vuro build --locked -> vuro audit` with `0` unsigned/unverified artifacts.
  - layer: L4
  - depends_on: [V2-PM-02]
  - owned_paths: targets/vuro_pm/audit_sbom_seeds/, verify/gates/V2-PM-03.sh
  - oracle: verify/gates/V2-PM-03.sh
  - tier: T3
  - budget: loc<4600
  - est_loc: 3850
  - estimate_basis: 650 retained (stdlib/ core wrappers) + 3,200 new (vuro audit & SBOM generator 1,250 + 25 tested seed packages & E2E publish/install gate 1,950)
  - capability: vuropm_supply_chain_audit_and_seeds
  - canon: [C-VURO-V16, C-OPEN-LICENSE]
