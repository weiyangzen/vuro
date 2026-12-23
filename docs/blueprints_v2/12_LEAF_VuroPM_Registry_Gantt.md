# 12_LEAF_VuroPM_Registry — Read-Only Gantt Projection

> **READ-ONLY PROJECTION** generated from `docs/blueprints_v2/12_LEAF_VuroPM_Registry_Blueprint.md` (`blueprint_id: LEAF_VuroPM_Registry`, `sha256: a63bbf0819dd7f4c`).
> Do not edit manually or parse back as authority (b3ehive Law 1).

- Items: **3** | Accepted `[x]`: **3** | Submitted `[_]`: **0** | Open `[ ]`: **0** | Total Est LOC: **11,450**

| Layer | Mark | ID | Title | Est / Budget | Depends On | Oracle |
|:---:|:---:|:---:|---|:---:|---|---|
| `L3` | `[x]` | `V2-PM-01` | Live `vuro.pm` Content-Addressed Registry Server & Edge Storage (Cloudflare Workers/R2/D1 + Self-Hostable Rust Binary): serves immutable BLAKE3/SHA-256 content-addressed `.vpkg` tarballs + sparse SemVer index over HTTP/3, enforces immutable published versions (yank-only, never overwrite!), anti-typosquatting Levenshtein name guard, OIDC trusted publishing (GitHub Actions keyless + Ed25519 publisher keys), and Merkle transparency log append proofs. Gate PASS runs live local/edge registry server publishing, yanking, verifying Merkle inclusion proofs, and rejecting overwrite & typosquat attacks (`0` bypasses). | `3,950 / loc<4600` | `[Vuro_V2_Master#V2-M-01, PLT_Vuro2_Core#V2-PLT-01, PLT_Vuro2_Core#V2-PLT-04]` | `verify/gates/V2-PM-01.sh` |
| `L3` | `[x]` | `V2-PM-02` | Deterministic PubGrub Dependency Resolver, `vuro.lock` & Zero-`postinstall` `vuro add/publish` CLI: implements complete PubGrub version conflict resolution with human-readable error explanations, deterministic `vuro.lock` pinning exact BLAKE3 hashes + Ed25519 signatures + declared `effect(...)` capability sets per transitive crate, offline vendor mirror (`vuro vendor`), and hard architectural prohibition of install-time scripts (`0` `postinstall` execution!). Gate PASS resolves a 120-package diamond dependency graph in `< 80 ms`, rejects tampered `.vpkg` hashes & undeclared `effect(net/fs)` escalations, and proves `0` subprocess spawns during `vuro install`. | `3,650 / loc<4500` | `[V2-PM-01]` | `verify/gates/V2-PM-02.sh` |
| `L4` | `[x]` | `V2-PM-03` | `vuro audit` Supply-Chain Attestation, CycloneDX/SPDX SBOM Exporter & 25 Core `vuro.pm` Seed Packages: generates reproducible CycloneDX/SPDX SBOMs + per-dependency `effect(...)` capability graphs, audits lockfiles against signed advisory feeds, and publishes 25 verified official seed packages (`vuro-json`, `vuro-http`, `vuro-sql`, `vuro-crypto`, `vuro-regex`, `vuro-csv`, `vuro-toml`, `vuro-simd-math`, etc.) with 100% pass across Wasm & Native AOT. Gate PASS runs 25-package end-to-end `vuro publish -> vuro add -> vuro build --locked -> vuro audit` with `0` unsigned/unverified artifacts. | `3,850 / loc<4600` | `[V2-PM-02]` | `verify/gates/V2-PM-03.sh` |

```mermaid
flowchart LR
    V2_PM_01["V2-PM-01 [x]"]
    V2_PM_02["V2-PM-02 [x]"]
    V2_PM_03["V2-PM-03 [x]"]
    V2_PM_01 --> V2_PM_02
    V2_PM_02 --> V2_PM_03
```
