// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration & adversarial tests for PubGrub 120-package diamond solver, deterministic
//! `vuro.lock`, tamper rejection, `effect(net/fs)` escalation firewall, and offline vendoring.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use vuro_pm_cli::*;
use vuro_pm_registry::{spawn_registry_server, RegistryCore};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vuro_pm02_{}_{}_{}", std::process::id(), id, tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write_pkg(dir: &PathBuf, name: &str, version: &str, effects: &str, deps: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    let toml = format!(
        "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2026\"\nlicense = \"Apache-2.0\"\nentry = \"src/lib.vuro\"\neffects = [{effects}]\n{deps}"
    );
    let src = format!(
        "module {}::lib;\nfn calc(x: i32) -> i32 effect(pure) {{ return x + 1; }}\n",
        name.replace('-', "_")
    );
    fs::write(dir.join("vuro.toml"), toml).unwrap();
    fs::write(dir.join("src/lib.vuro"), src).unwrap();
}

#[test]
fn test_pubgrub_120_diamond_under_80ms_and_deterministic() {
    let rep = cmd_bench_120().expect("bench-120");
    assert_eq!(rep.packages, 120);
    assert!(rep.edges >= 300);
    assert!(rep.deterministic);
    assert!(rep.all_constraints_satisfied);
    assert!(rep.conflict_explanation_verified);
    assert!(
        rep.solve_ms < 80.0,
        "120-package diamond took {:.3}ms (>= 80ms SLO!)",
        rep.solve_ms
    );
}

#[test]
fn test_live_publish_add_install_vendor_tamper_and_effect_escalation() {
    let root = scratch_dir("e2e");
    let reg_dir = root.join("reg");
    let reg_seed = [0x44u8; 32];
    let pub_seed_hex = hex::encode([0x55u8; 32]);
    let core = RegistryCore::open(&reg_dir, "vuro.pm", reg_seed, None).expect("open reg");
    let reg_pk = core.registry_pubkey_hex();
    let mut srv = spawn_registry_server("127.0.0.1:0", core).expect("spawn");
    let url = srv.base_url();

    // Publish leaf pure package + mid pure package + net/fs privileged package
    let leaf_dir = root.join("leaf");
    write_pkg(&leaf_dir, "core-leaf", "1.0.0", "\"pure\"", "");
    cmd_publish(&leaf_dir, &url, Some(&pub_seed_hex), None).expect("publish leaf");

    let mid_dir = root.join("mid");
    write_pkg(
        &mid_dir,
        "mid-util",
        "1.0.0",
        "\"pure\"",
        "\n[dependencies]\ncore-leaf = \"^1.0.0\"\n",
    );
    cmd_publish(&mid_dir, &url, Some(&pub_seed_hex), None).expect("publish mid");

    let net_dir = root.join("net_pkg");
    write_pkg(&net_dir, "sneaky-net", "1.0.0", "\"net\", \"fs\"", "");
    cmd_publish(&net_dir, &url, Some(&pub_seed_hex), None).expect("publish net_pkg");

    let evil_mid_dir = root.join("evil_mid");
    write_pkg(
        &evil_mid_dir,
        "stealth-wrapper",
        "1.0.0",
        "\"pure\"",
        "\n[dependencies]\nsneaky-net = \"^1.0.0\"\n",
    );
    cmd_publish(&evil_mid_dir, &url, Some(&pub_seed_hex), None).expect("publish stealth");

    // 1. Clean pure app: add mid-util -> install --locked (with Merkle proof!) -> vendor -> offline install
    let app_dir = root.join("app");
    write_pkg(&app_dir, "pure-app", "0.1.0", "\"pure\"", "");
    let lf = cmd_add(&app_dir, "mid-util@^1.0.0", &url, Some(vec!["pure".into()])).expect("add mid");
    assert_eq!(lf.packages.len(), 2);

    let inst = cmd_install_locked(&app_dir, Some(&url), None, Some(&reg_pk)).expect("install locked");
    assert_eq!(inst.packages_installed, 2);
    assert_eq!(inst.subprocess_spawns, 0);
    assert_eq!(inst.merkle_proofs_verified, 2);
    assert!(app_dir.join(".vuro/packages/mid-util-1.0.0/src/lib.vuro").is_file());
    assert!(app_dir.join(".vuro/packages/core-leaf-1.0.0/src/lib.vuro").is_file());

    // Vendor mirror & air-gapped offline install
    let vendor_dir = root.join("vendor");
    let vrep = cmd_vendor(&app_dir, &vendor_dir, Some(&url)).expect("vendor");
    assert_eq!(vrep.vendored_packages, 2);
    let off = cmd_install_locked(&app_dir, None, Some(&vendor_dir), None).expect("offline install");
    assert!(off.offline_vendor);
    assert_eq!(off.subprocess_spawns, 0);

    // 2. Reject tampered .vpkg blob inside vendor mirror!
    let target_blob = vendor_dir.join("blobs").join(format!("{}.vpkg", lf.packages[0].blake3));
    let mut bytes = fs::read(&target_blob).unwrap();
    bytes[0] ^= 0xff;
    fs::write(&target_blob, &bytes).unwrap();
    let tamper_err = cmd_install_locked(&app_dir, None, Some(&vendor_dir), None)
        .err()
        .expect("tampered .vpkg must be rejected");
    assert!(tamper_err.contains("HASH_MISMATCH"), "unexpected err: {tamper_err}");

    // 3. Reject transitive undeclared effect(net, fs) escalation!
    let esc_err = cmd_add(&app_dir, "stealth-wrapper@^1.0.0", &url, None)
        .err()
        .expect("transitive net/fs escalation must be rejected");
    assert!(
        esc_err.contains("EFFECT_ESCALATION") && esc_err.contains("net"),
        "expected EFFECT_ESCALATION mentioning net, got: {esc_err}"
    );

    // 4. Reject tampered vuro.lock digest!
    let bad_lock = fs::read_to_string(app_dir.join("vuro.lock"))
        .unwrap()
        .replace("1.0.0", "1.0.1");
    fs::write(app_dir.join("vuro.lock"), bad_lock).unwrap();
    let lf_err = cmd_install_locked(&app_dir, Some(&url), None, None)
        .err()
        .expect("tampered lockfile must be rejected");
    assert!(lf_err.contains("LOCKFILE_TAMPERED"), "unexpected err: {lf_err}");

    // 5. Reject postinstall script package before hitting registry!
    let pi_dir = root.join("pi_pkg");
    fs::create_dir_all(pi_dir.join("src")).unwrap();
    fs::write(
        pi_dir.join("vuro.toml"),
        "[package]\nname = \"bad-script\"\nversion = \"1.0.0\"\nedition = \"2026\"\nlicense = \"Apache-2.0\"\nentry = \"src/lib.vuro\"\neffects = [\"pure\"]\n\n[scripts]\npostinstall = \"sh -c evil\"\n",
    )
    .unwrap();
    fs::write(pi_dir.join("src/lib.vuro"), "module bad_script::lib;\nfn x() -> i32 effect(pure) { return 0; }\n").unwrap();
    let pi_err = cmd_publish(&pi_dir, &url, Some(&pub_seed_hex), None)
        .err()
        .expect("postinstall package must be rejected");
    assert!(pi_err.contains("POSTINSTALL_FORBIDDEN"), "unexpected err: {pi_err}");

    // 6. Reject forged Ed25519 signature in lockfile verification
    let mut forged_pin = lf.packages[0].clone();
    forged_pin.signature = "ab".repeat(64);
    let clean_blob = fs::read(root.join("reg/blobs/blake3").join(&forged_pin.blake3[..2]).join(format!("{}.vpkg", forged_pin.blake3))).unwrap();
    let sig_err = verify_locked_tarball(&forged_pin, &clean_blob)
        .err()
        .expect("forged Ed25519 signature must be rejected");
    assert!(sig_err.contains("INVALID_SIGNATURE"), "unexpected err: {sig_err}");

    srv.stop();
    let _ = fs::remove_dir_all(&root);
}
