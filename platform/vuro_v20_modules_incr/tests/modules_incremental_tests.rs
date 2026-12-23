// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! V2-PLT-04 Comprehensive Multi-File Module Graph, `vuro.toml`, Visibility, Cycle Rejection,
//! Pure-Rust BLAKE3 Official Vectors, and 50-Module Incremental Cache Benchmark Test Suite.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use vuro_v20_modules_incr::*;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("vuro_v2_plt04_{}_{}_{}", std::process::id(), n, tag));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn test_blake3_official_reference_vectors() {
    // Official BLAKE3 test vectors (https://github.com/BLAKE3-team/BLAKE3/blob/master/test_vectors/test_vectors.json)
    // 1. Empty input (0 bytes)
    assert_eq!(
        blake3_hex(b""),
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
    // 2. "abc"
    assert_eq!(
        blake3_hex(b"abc"),
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    );
    // 3. Official 1025-byte sequential input (i % 251) crossing chunk boundary into Merkle parent
    let v1025: Vec<u8> = (0..1025usize).map(|i| (i % 251) as u8).collect();
    assert_eq!(
        blake3_hex(&v1025),
        "d00278ae47eb27b34faecf67b4fe263f82d5412916c1ffd97c8cb7fb814b8444"
    );
    // 4. 4096-byte (4-chunk Merkle tree) streaming byte-by-byte == chunked == single-shot + avalanche
    let v4096: Vec<u8> = (0..4096usize).map(|i| (i % 251) as u8).collect();
    let single = blake3_hex(&v4096);
    let mut h_byte = Blake3Hasher::new();
    for b in &v4096 { h_byte.update(&[*b]); }
    assert_eq!(to_hex(&h_byte.finalize()), single);
    let mut h_chunk7 = Blake3Hasher::new();
    for ch in v4096.chunks(7) { h_chunk7.update(ch); }
    assert_eq!(to_hex(&h_chunk7.finalize()), single);
    let mut v4096_flip = v4096.clone();
    v4096_flip[2048] ^= 1;
    assert_ne!(blake3_hex(&v4096_flip), single);
}

#[test]
fn test_vuro_toml_manifest_parsing_and_policy_rejection() {
    let ok = r#"
[package]
name = "demo_app"
version = "2.0.0"
edition = "2026"
license = "Apache-2.0 WITH LLVM-exception"
entry = "src/main.vuro"

[dependencies]
math = { path = "../math", version = "1.0.0" }

[build]
target = "wasm"
cache_dir = ".vuro_cache"
"#;
    let m = parse_vuro_toml(ok).expect("valid vuro.toml");
    assert_eq!(m.name, "demo_app");
    assert_eq!(m.version, "2.0.0");
    assert_eq!(m.dependencies["math"].path.as_deref(), Some("../math"));

    let bad_gpl = "[package]\nname = \"x\"\nversion = \"1.0.0\"\nlicense = \"GPL-3.0\"\n";
    let errs = parse_vuro_toml(bad_gpl).unwrap_err();
    assert!(errs.iter().any(|d| d.code == "E_LICENSE_FORBIDDEN"));

    let bad_semver = "[package]\nname = \"x\"\nversion = \"not-a-ver\"\n";
    let errs2 = parse_vuro_toml(bad_semver).unwrap_err();
    assert!(errs2.iter().any(|d| d.code == "E_MANIFEST_SEMVER"));
}

#[test]
fn test_cyclic_import_rejection_with_exact_cycle_diagnostics() {
    let dir = scratch_dir("cycle_3node");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("vuro.toml"), "[package]\nname = \"cyc\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(dir.join("src/a.vuro"), "module cyc::a;\nuse cyc::b::fb;\npub fn fa(x: i32) -> i32 effect(pure) { return x; }\n").unwrap();
    fs::write(dir.join("src/b.vuro"), "module cyc::b;\nuse cyc::c::fc;\npub fn fb(x: i32) -> i32 effect(pure) { return x; }\n").unwrap();
    fs::write(dir.join("src/c.vuro"), "module cyc::c;\nuse cyc::a::fa;\npub fn fc(x: i32) -> i32 effect(pure) { return x; }\n").unwrap();

    let errs = resolve_project_graph(&dir).unwrap_err();
    assert!(errs.iter().any(|d| d.code == "E_IMPORT_CYCLE"), "expected E_IMPORT_CYCLE, got {:?}", errs);
    let msg = &errs[0].message;
    assert!(msg.contains("cyc::a") && msg.contains("cyc::b") && msg.contains("cyc::c"), "cycle msg must name exact cycle: {}", msg);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_visibility_enforcement_pub_pub_pkg_and_private() {
    let root = scratch_dir("vis");
    let lib_dir = root.join("lib_pkg");
    let app_dir = root.join("app_pkg");
    fs::create_dir_all(lib_dir.join("src")).unwrap();
    fs::create_dir_all(app_dir.join("src")).unwrap();

    fs::write(lib_dir.join("vuro.toml"), "[package]\nname = \"lib_pkg\"\nversion = \"1.0.0\"\n").unwrap();
    fs::write(
        lib_dir.join("src/core.vuro"),
        "module lib_pkg::core;\n\
         pub fn public_fn(x: i32) -> i32 effect(pure) { return x + 1; }\n\
         pub(pkg) fn pkg_only_fn(x: i32) -> i32 effect(pure) { return x + 2; }\n\
         fn secret_fn(x: i32) -> i32 effect(pure) { return x + 3; }\n",
    ).unwrap();
    // Same-package import of `pub(pkg)` MUST succeed
    fs::write(
        lib_dir.join("src/helper.vuro"),
        "module lib_pkg::helper;\nuse lib_pkg::core::pkg_only_fn;\npub fn ok_fn(x: i32) -> i32 effect(pure) { return x; }\n",
    ).unwrap();

    // Case 1: Cross-package import of `pub` succeeds
    fs::write(
        app_dir.join("vuro.toml"),
        "[package]\nname = \"app_pkg\"\nversion = \"1.0.0\"\n\n[dependencies]\nlib_pkg = { path = \"../lib_pkg\" }\n",
    ).unwrap();
    fs::write(
        app_dir.join("src/main.vuro"),
        "module app_pkg::main;\nuse lib_pkg::core::public_fn;\npub fn run(x: i32) -> i32 effect(pure) { return x; }\n",
    ).unwrap();
    assert!(resolve_project_graph(&app_dir).is_ok());

    // Case 2: Cross-package import of `pub(pkg)` rejected with E_VISIBILITY_DENIED
    fs::write(
        app_dir.join("src/main.vuro"),
        "module app_pkg::main;\nuse lib_pkg::core::pkg_only_fn;\npub fn run(x: i32) -> i32 effect(pure) { return x; }\n",
    ).unwrap();
    let e_pkg = resolve_project_graph(&app_dir).unwrap_err();
    assert!(e_pkg.iter().any(|d| d.code == "E_VISIBILITY_DENIED"));

    // Case 3: Cross-module import of private `secret_fn` rejected with E_VISIBILITY_DENIED
    fs::write(
        app_dir.join("src/main.vuro"),
        "module app_pkg::main;\nuse lib_pkg::core::secret_fn;\npub fn run(x: i32) -> i32 effect(pure) { return x; }\n",
    ).unwrap();
    let e_priv = resolve_project_graph(&app_dir).unwrap_err();
    assert!(e_priv.iter().any(|d| d.code == "E_VISIBILITY_DENIED"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_50_module_project_cold_under_150ms_incremental_under_20ms_and_byte_identical() {
    let dir = scratch_dir("bench50");
    let leaf = generate_50_module_project(&dir).expect("gen 50-module project");

    // 1. Cold build (< 150 ms)
    let cold = build_project_incremental(&dir, None).expect("cold build");
    assert_eq!(cold.total_modules, 50);
    assert_eq!(cold.recompiled_modules, 50);
    assert_eq!(cold.cache_hits, 0);
    assert!(cold.elapsed_ms() < 150.0, "cold 50-module build exceeded 150ms: {:.3} ms", cold.elapsed_ms());

    // 2. Warm no-op rebuild (50/50 hits)
    let warm = build_project_incremental(&dir, None).expect("warm build");
    assert_eq!(warm.cache_hits, 50);
    assert_eq!(warm.recompiled_modules, 0);
    assert_eq!(warm.bundle_blake3, cold.bundle_blake3);

    // 3. Single-leaf body edit -> early-cutoff invalidation (recompiled == 1, hits == 49, P95 < 20 ms)
    let mut times_ms = Vec::new();
    let mut final_incr_hash = String::new();
    for k in 0..10u32 {
        fs::write(
            &leaf,
            format!(
                "module bench50::m48;\nuse bench50::m47::compute_47;\nuse bench50::m43::compute_43;\npub fn compute_48(x: i32) -> i32 effect(pure) {{\n    return x * 3 + {};\n}}\n",
                500 + k
            ),
        ).unwrap();
        let incr = build_project_incremental(&dir, None).expect("incr build");
        assert_eq!(incr.recompiled_modules, 1);
        assert_eq!(incr.cache_hits, 49);
        assert_eq!(incr.recompiled_ids, vec!["bench50::m48".to_string()]);
        times_ms.push(incr.elapsed_ms());
        final_incr_hash = incr.bundle_blake3;
    }
    times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p95 = times_ms[(times_ms.len() * 95 / 100).min(times_ms.len() - 1)];
    assert!(p95 < 20.0, "incremental 50-module P95 exceeded 20ms: {:.3} ms", p95);

    // 4. Clean build from empty cache matches incremental bundle byte-for-byte!
    let clean_dir = dir.join(".clean_cache");
    let clean = build_project_incremental(&dir, Some(&clean_dir)).expect("clean build");
    assert_eq!(clean.recompiled_modules, 50);
    assert_eq!(clean.bundle_blake3, final_incr_hash, "incremental vs clean output MUST be byte-identical");

    // 5. Public signature change on m48 propagates to dependent m49 (invalidates m48 + m49 = 2 modules!)
    fs::write(
        &leaf,
        "module bench50::m48;\nuse bench50::m47::compute_47;\nuse bench50::m43::compute_43;\npub fn compute_48(x: i32, y: i32) -> i32 effect(pure) {\n    return x + y;\n}\n",
    ).unwrap();
    let sig_change = build_project_incremental(&dir, None).expect("sig change rebuild");
    assert_eq!(sig_change.recompiled_modules, 2, "signature edit on m48 must invalidate m48 and its direct dependent m49");
    assert_eq!(sig_change.cache_hits, 48);

    let _ = fs::remove_dir_all(&dir);
}
