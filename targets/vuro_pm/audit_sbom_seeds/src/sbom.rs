// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Reproducible CycloneDX 1.5 and SPDX 2.3 JSON SBOM exporters with per-package BLAKE3/SHA-256
//! checksums, Ed25519 signatures, Merkle leaf indices, and transitive `effect(...)` properties.

use crate::capability_graph::CapabilityGraph;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use vuro_pm_cli::VuroLockfile;

/// Formats a deterministic RFC 4122 UUID derived from the first 16 bytes of a hex hash.
fn deterministic_uuid_from_hex(hex_hash: &str) -> String {
    let h = if hex_hash.len() >= 32 {
        &hex_hash[..32]
    } else {
        "00000000000040008000000000000000"
    };
    format!(
        "{}-{}-4{}-8{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

/// Emits a 100% deterministic, byte-reproducible CycloneDX 1.5 JSON SBOM.
pub fn emit_cyclonedx_1_5(lockfile: &VuroLockfile, cap_graph: &CapabilityGraph) -> Value {
    let trans_by_name: BTreeMap<&str, &[String]> = cap_graph
        .nodes
        .iter()
        .map(|n| (n.name.as_str(), n.transitive_effects.as_slice()))
        .collect();

    let root_ref = format!("pkg:vuro/{}@{}", lockfile.root_name, lockfile.root_version);
    let mut components = Vec::with_capacity(lockfile.packages.len());
    let mut dependencies = Vec::with_capacity(lockfile.packages.len() + 1);

    let mut root_dep_refs = Vec::new();
    for pkg in &lockfile.packages {
        let bom_ref = format!("pkg:vuro/{}@{}", pkg.name, pkg.version);
        root_dep_refs.push(bom_ref.clone());
        let trans_effs = trans_by_name
            .get(pkg.name.as_str())
            .map(|s| s.join(","))
            .unwrap_or_else(|| pkg.effects.join(","));

        components.push(json!({
            "type": "library",
            "bom-ref": bom_ref,
            "name": pkg.name,
            "version": pkg.version,
            "purl": bom_ref,
            "licenses": [{ "license": { "id": pkg.license } }],
            "hashes": [
                { "alg": "SHA-256", "content": pkg.sha256 },
                { "alg": "BLAKE3", "content": pkg.blake3 }
            ],
            "properties": [
                { "name": "vuro:effects", "value": format!("effect({})", pkg.effects.join(", ")) },
                { "name": "vuro:transitive_effects", "value": format!("effect({trans_effs})") },
                { "name": "vuro:publisher_pubkey", "value": pkg.publisher_pubkey },
                { "name": "vuro:signature_ed25519", "value": pkg.signature },
                { "name": "vuro:merkle_leaf_index", "value": pkg.merkle_leaf_index.to_string() },
                { "name": "vuro:yanked", "value": pkg.yanked.to_string() }
            ]
        }));

        let dep_refs: Vec<String> = pkg
            .dependencies
            .iter()
            .map(|(dn, dv)| format!("pkg:vuro/{dn}@{dv}"))
            .collect();
        dependencies.push(json!({
            "ref": bom_ref,
            "dependsOn": dep_refs,
        }));
    }

    dependencies.insert(
        0,
        json!({
            "ref": root_ref,
            "dependsOn": root_dep_refs,
        }),
    );

    json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": format!("urn:uuid:{}", deterministic_uuid_from_hex(&lockfile.lockfile_blake3)),
        "version": 1,
        "metadata": {
            "tools": {
                "components": [{
                    "type": "application",
                    "name": "vuro-audit",
                    "version": "2.0.0"
                }]
            },
            "component": {
                "type": "application",
                "bom-ref": root_ref,
                "name": lockfile.root_name,
                "version": lockfile.root_version,
                "purl": root_ref,
                "properties": [
                    { "name": "vuro:lockfile_blake3", "value": lockfile.lockfile_blake3 },
                    { "name": "vuro:root_effects", "value": format!("effect({})", cap_graph.root_effective_effects.join(", ")) }
                ]
            }
        },
        "components": components,
        "dependencies": dependencies
    })
}

/// Emits a 100% deterministic, byte-reproducible SPDX 2.3 JSON SBOM.
pub fn emit_spdx_2_3(lockfile: &VuroLockfile, cap_graph: &CapabilityGraph) -> Value {
    let trans_by_name: BTreeMap<&str, &[String]> = cap_graph
        .nodes
        .iter()
        .map(|n| (n.name.as_str(), n.transitive_effects.as_slice()))
        .collect();

    let spdx_id = |name: &str, ver: &str| {
        let clean: String = format!("{name}-{ver}")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '-' })
            .collect();
        format!("SPDXRef-Package-{clean}")
    };

    let root_spdx_id = spdx_id(&lockfile.root_name, &lockfile.root_version);
    let mut packages = Vec::with_capacity(lockfile.packages.len() + 1);
    let mut relationships = Vec::new();

    relationships.push(json!({
        "spdxElementId": "SPDXRef-DOCUMENT",
        "relationshipType": "DESCRIBES",
        "relatedSpdxElement": root_spdx_id
    }));

    packages.push(json!({
        "SPDXID": root_spdx_id,
        "name": lockfile.root_name,
        "versionInfo": lockfile.root_version,
        "downloadLocation": "NOASSERTION",
        "filesAnalyzed": false,
        "licenseConcluded": "Apache-2.0 WITH LLVM-exception",
        "licenseDeclared": "Apache-2.0 WITH LLVM-exception",
        "copyrightText": "NOASSERTION",
        "comment": format!("vuro:lockfile_blake3={}; vuro:effective_effects=effect({})", lockfile.lockfile_blake3, cap_graph.root_effective_effects.join(", "))
    }));

    for pkg in &lockfile.packages {
        let pid = spdx_id(&pkg.name, &pkg.version);
        let purl = format!("pkg:vuro/{}@{}", pkg.name, pkg.version);
        let trans_effs = trans_by_name
            .get(pkg.name.as_str())
            .map(|s| s.join(", "))
            .unwrap_or_else(|| pkg.effects.join(", "));

        packages.push(json!({
            "SPDXID": pid,
            "name": pkg.name,
            "versionInfo": pkg.version,
            "downloadLocation": format!("{}/api/v1/blobs/blake3/{}", pkg.source, pkg.blake3),
            "filesAnalyzed": false,
            "checksums": [
                { "algorithm": "SHA256", "checksumValue": pkg.sha256 },
                { "algorithm": "BLAKE3", "checksumValue": pkg.blake3 }
            ],
            "licenseConcluded": pkg.license,
            "licenseDeclared": pkg.license,
            "copyrightText": "NOASSERTION",
            "externalRefs": [{
                "referenceCategory": "PACKAGE-MANAGER",
                "referenceType": "purl",
                "referenceLocator": purl
            }],
            "annotations": [{
                "annotationType": "OTHER",
                "annotator": "Tool: vuro-audit-2.0.0",
                "annotationDate": "2026-01-01T00:00:00Z",
                "comment": format!(
                    "vuro:effects=effect({}); vuro:transitive_effects=effect({}); vuro:publisher_pubkey={}; vuro:merkle_leaf_index={}",
                    pkg.effects.join(", "),
                    trans_effs,
                    pkg.publisher_pubkey,
                    pkg.merkle_leaf_index
                )
            }]
        }));

        relationships.push(json!({
            "spdxElementId": root_spdx_id,
            "relationshipType": "DEPENDS_ON",
            "relatedSpdxElement": pid
        }));

        for (dn, dv) in &pkg.dependencies {
            relationships.push(json!({
                "spdxElementId": pid,
                "relationshipType": "DEPENDS_ON",
                "relatedSpdxElement": spdx_id(dn, dv)
            }));
        }
    }

    json!({
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": format!("{}-{}", lockfile.root_name, lockfile.root_version),
        "documentNamespace": format!("https://vuro.pm/spdx/{}/{}", lockfile.root_name, lockfile.lockfile_blake3),
        "creationInfo": {
            "created": "2026-01-01T00:00:00Z",
            "creators": ["Tool: vuro-audit-2.0.0"],
            "licenseListVersion": "3.24"
        },
        "packages": packages,
        "relationships": relationships
    })
}
