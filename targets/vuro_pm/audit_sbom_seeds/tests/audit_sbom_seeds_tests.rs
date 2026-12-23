// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end integration tests for `vuro-audit`, CycloneDX 1.5 / SPDX 2.3 SBOMs,
//! signed advisory feeds, capability graphs, and 3-way Wasm + Native C11 parity on all 25 seed packages.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use vuro_pm_audit::*;
use vuro_pm_cli::{cmd_add, cmd_install_locked, cmd_publish, VuroLockfile};
use vuro_pm_registry::{spawn_registry_server, RegistryCore};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vuro_pm03_{}_{}_{}", std::process::id(), id, tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn seeds_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("seeds")
}

#[test]
fn test_all_25_seed_packages_compile_and_pass_3way_wasm_native_parity() {
    let rep = verify_all_seed_packages(&seeds_dir(), true).expect("verify 25 seeds");
    assert_eq!(rep.status, "ok");
    assert_eq!(rep.total_seeds, 25);
    assert_eq!(rep.passed_seeds, 25);
    assert_eq!(rep.wasm_verified, 25);
    assert_eq!(rep.native_aot_verified, 25);
    for e in &rep.entries {
        assert!(e.parity_ok, "parity failed for {}", e.name);
        assert!(e.wasm_bytes > 0);
        assert!(e.c11_bytes > 0);
        assert_eq!(e.vpkg_blake3.len(), 64);
    }
}

#[test]
fn test_live_25_package_publish_add_install_audit_sbom_and_advisories() {
    let root = scratch_dir("e2e25");
    let reg_dir = root.join("reg");
    let reg_seed = [0x31u8; 32];
    let pub_seed_hex = hex::encode([0x61u8; 32]);
    let adv_seed = [0x71u8; 32];

    let core = RegistryCore::open(&reg_dir, "vuro.pm", reg_seed, None).expect("open reg");
    let reg_pk = core.registry_pubkey_hex();
    let mut srv = spawn_registry_server("127.0.0.1:0", core).expect("spawn");
    let url = srv.base_url();

    // 1. Publish all 25 official seed packages signed with official Ed25519 key
    let sdir = seeds_dir();
    for name in OFFICIAL_SEED_PACKAGES {
        let resp = cmd_publish(&sdir.join(name), &url, Some(&pub_seed_hex), None)
            .unwrap_or_else(|e| panic!("publish `{name}` failed: {e}"));
        assert_eq!(resp.name, name);
        assert_eq!(resp.blake3.len(), 64);
    }

    // 2. Consumer project depending on top-level ecosystem roots (resolves all 25 transitively!)
    let app_dir = root.join("ecosystem_app");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("vuro.toml"),
        "[package]\nname = \"vuro-ecosystem-consumer\"\nversion = \"2.0.0\"\nedition = \"2026\"\nlicense = \"Apache-2.0 WITH LLVM-exception\"\nentry = \"src/main.vuro\"\neffects = [\"net\", \"io\", \"fs_read\", \"clock\", \"env\"]\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.vuro"),
        "module vuro_ecosystem_consumer::main;\nfn main_ok() -> i32 effect(pure) { return 25; }\n",
    )
    .unwrap();

    let roots = [
        "vuro-json",
        "vuro-http",
        "vuro-sql",
        "vuro-crypto",
        "vuro-regex",
        "vuro-csv",
        "vuro-toml",
        "vuro-uuid",
        "vuro-base64",
        "vuro-tar",
        "vuro-cli-args",
        "vuro-test",
        "vuro-bench",
        "vuro-matrix",
    ];
    let mut final_lf = None;
    for r in roots {
        final_lf = Some(
            cmd_add(&app_dir, &format!("{r}@^2.0.0"), &url, None)
                .unwrap_or_else(|e| panic!("add `{r}` failed: {e}")),
        );
    }
    let lf = final_lf.unwrap();
    assert_eq!(lf.packages.len(), 25, "expected all 25 transitive seed packages locked");

    // 3. Install --locked with full BLAKE3 + Ed25519 + Merkle proof verification & 0 subprocess spawns
    let inst = cmd_install_locked(&app_dir, Some(&url), None, Some(&reg_pk)).expect("install --locked");
    assert_eq!(inst.packages_installed, 25);
    assert_eq!(inst.merkle_proofs_verified, 25);
    assert_eq!(inst.subprocess_spawns, 0);

    // 4. Signed clean advisory feed -> audit PASS with 0 unsigned/unverified artifacts
    let clean_feed = sign_advisory_feed(
        AdvisoryFeedBody {
            feed_version: 2,
            issuer: "security@vuro.pm".into(),
            generated_at: "2026-12-23T00:00:00Z".into(),
            advisories: vec![SecurityAdvisory {
                id: "VUROSA-2026-0001".into(),
                package: "vuro-http".into(),
                affected_range: "<2.0.0".into(),
                severity: "HIGH".into(),
                title: "Header smuggling in legacy v1 parser".into(),
                cve: "CVE-2026-00001".into(),
                patched_versions: ">=2.0.0".into(),
            }],
        },
        &adv_seed,
    );
    let parsed_lf = VuroLockfile::parse_and_verify(&fs::read_to_string(app_dir.join("vuro.lock")).unwrap()).unwrap();
    let audit = audit_lockfile(&parsed_lf, Some((&clean_feed, Some(&clean_feed.authority_pubkey)))).expect("audit");
    assert_eq!(audit.status, "pass");
    assert_eq!(audit.total_packages, 25);
    assert_eq!(audit.verified_signed_packages, 25);
    assert_eq!(audit.unsigned_artifacts, 0);
    assert_eq!(audit.unverified_artifacts, 0);
    assert!(audit.advisory_feed_verified);
    assert!(audit.matched_advisories.is_empty());

    // 5. Reproducible CycloneDX 1.5 & SPDX 2.3 SBOM generation (byte-identical across calls!)
    let cdx1 = serde_json::to_string_pretty(&emit_cyclonedx_1_5(&parsed_lf, &audit.capability_graph)).unwrap();
    let cdx2 = serde_json::to_string_pretty(&emit_cyclonedx_1_5(&parsed_lf, &audit.capability_graph)).unwrap();
    assert_eq!(cdx1, cdx2, "CycloneDX 1.5 SBOM must be byte-reproducible");
    let cdx_val: serde_json::Value = serde_json::from_str(&cdx1).unwrap();
    assert_eq!(cdx_val["bomFormat"], "CycloneDX");
    assert_eq!(cdx_val["specVersion"], "1.5");
    assert_eq!(cdx_val["components"].as_array().unwrap().len(), 25);

    let spdx1 = serde_json::to_string_pretty(&emit_spdx_2_3(&parsed_lf, &audit.capability_graph)).unwrap();
    let spdx2 = serde_json::to_string_pretty(&emit_spdx_2_3(&parsed_lf, &audit.capability_graph)).unwrap();
    assert_eq!(spdx1, spdx2, "SPDX 2.3 SBOM must be byte-reproducible");
    let spdx_val: serde_json::Value = serde_json::from_str(&spdx1).unwrap();
    assert_eq!(spdx_val["spdxVersion"], "SPDX-2.3");
    assert_eq!(spdx_val["packages"].as_array().unwrap().len(), 26); // root + 25 seeds

    // 6. Matching vulnerability advisory detected + forged advisory feed rejected fail-closed!
    let hit_feed = sign_advisory_feed(
        AdvisoryFeedBody {
            feed_version: 2,
            issuer: "security@vuro.pm".into(),
            generated_at: "2026-12-23T00:00:00Z".into(),
            advisories: vec![SecurityAdvisory {
                id: "VUROSA-2026-9999".into(),
                package: "vuro-tar".into(),
                affected_range: "^2.0.0".into(),
                severity: "CRITICAL".into(),
                title: "Synthetic gate test advisory".into(),
                cve: "CVE-2026-99999".into(),
                patched_versions: ">=2.0.1".into(),
            }],
        },
        &adv_seed,
    );
    let hit_audit = audit_lockfile(&parsed_lf, Some((&hit_feed, Some(&hit_feed.authority_pubkey)))).unwrap();
    assert_eq!(hit_audit.matched_advisories.len(), 1);
    assert_eq!(hit_audit.matched_advisories[0].advisory_id, "VUROSA-2026-9999");

    let mut forged = hit_feed.clone();
    forged.advisories[0].severity = "LOW".into();
    assert!(audit_lockfile(&parsed_lf, Some((&forged, Some(&forged.authority_pubkey)))).is_err());

    srv.stop();
    let _ = fs::remove_dir_all(&root);
}
