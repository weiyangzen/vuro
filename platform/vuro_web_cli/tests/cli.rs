// SPDX-License-Identifier: Apache-2.0
use std::{fs, process::Command};
use vuro_wasm_simd_opt::decode::{exports, Instruction};
use vuro_web_cli::build;

const SAMPLE: &str = include_str!("../examples/wave.vuro");
const SPEC: &str = include_str!("../examples/wave.web.json");
const ALL: &str = "wasm32-simd128,wasm32-scalar,glsl300";

#[test]
fn reproducible_order_and_target_subsets() {
    let files = build(SAMPLE, SPEC, ALL).unwrap();
    assert_eq!(
        files,
        build(SAMPLE, SPEC, "glsl300,wasm32-scalar,wasm32-simd128").unwrap()
    );
    for target in ALL.split(',') {
        let subset = build(SAMPLE, SPEC, target).unwrap();
        for (name, bytes) in subset {
            if name == "manifest.json" {
                continue;
            }
            assert_eq!(files[&name], bytes);
            if target == "glsl300" {
                assert!(!name.ends_with(".wasm"));
                continue;
            }
            assert!(name.ends_with(&format!("{target}.wasm")));
            let funcs = exports(&bytes).unwrap();
            let simd = funcs
                .values()
                .flatten()
                .any(|d| matches!(d.instruction, Instruction::Simd(_)));
            assert_eq!(simd, target == "wasm32-simd128");
        }
    }
}

#[test]
fn invalid_input_and_name_collisions() {
    for target in ["", "wasm32-scalar,", "aarch64", "glsl300,glsl300"] {
        assert!(build(SAMPLE, SPEC, target).is_err());
    }
    for spec in [
        r#"{"entry":"not_there","stage":"vertex"}"#,
        r#"{"entry":"../escape","stage":"tf-map"}"#,
        r#"{"entry":"paint","stage":"fragment","samplers":["image"]}"#,
        r#"{"entry":"advance","stage":"vertex"}"#,
    ] {
        assert!(build(SAMPLE, spec, ALL).is_err());
    }
    assert!(build(
        "fn run(x:f32)->f32{return x;} fn RUN(x:f32)->f32{return -x;}",
        r#"{"stages":[{"entry":"run","stage":"tf-map"},{"entry":"RUN","stage":"tf-map"}]}"#,
        ALL
    )
    .is_err());
}

#[test]
fn real_cli_errors_and_build() {
    let bin = env!("CARGO_BIN_EXE_vuro-web");
    let dir = std::env::temp_dir().join(format!("vuro-web-cli-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let command = |target: &str| {
        Command::new(bin)
            .args([
                "build",
                "examples/wave.vuro",
                "--interface",
                "examples/wave.web.json",
                "--target",
                target,
                "--out-dir",
            ])
            .arg(&dir)
            .output()
            .unwrap()
    };
    assert!(!command("invalid").status.success());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    assert!(command(ALL).status.success());
    for (name, bytes) in build(SAMPLE, SPEC, ALL).unwrap() {
        assert_eq!(fs::read(dir.join(name)).unwrap(), bytes);
    }
    assert!(!command("invalid").status.success());
    assert!(dir.join("manifest.json").is_file());
    fs::remove_dir_all(dir).unwrap();
}
