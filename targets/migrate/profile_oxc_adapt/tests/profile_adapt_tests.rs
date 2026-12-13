// SPDX-License-Identifier: Apache-2.0
//! Live End-to-End & Adversarial Test Suite for MIG-014:
//! - Real V8 `.cpuprofile` JSON aggregation + recursion dedup + FFI break-even matrix
//! - Real `oxc_parser` (MIT) TypeScript signature extraction + `SKIP_DYNAMIC_JS` rejection
//! - Live Node.js `v22.14.0` `--cpu-prof` -> `oxc_parser` -> `PLT-029` `.node` -> `diff_harness.mjs`
//!   bit-exact parity & `<1 KB` vs `8 KB` vs `64 KB` FFI crossover verification.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use vuro_profile_oxc_adapt::{
    adapt_typescript_source, analyze_cpuprofile_json, classify_ffi_breakeven, format_profile_table,
    materialize_and_verify_harness, profile_node_script, AdaptDisposition, AdaptOptions,
    FfiRecommendation, HotspotHint, ProfileOptions, VuroKernelType, WorkloadKind,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch_dir(tag: &str) -> PathBuf {
    let id = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "vuro_mig014_{}_{}_{}",
        std::process::id(),
        id,
        tag
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

// ---------------------------------------------------------------------------
// 1. V8 .cpuprofile Tree Aggregation, Recursion Dedup & FFI Break-Even Matrix
// ---------------------------------------------------------------------------

#[test]
fn test_v8_cpuprofile_aggregation_recursion_and_ffi_breakeven_matrix() {
    let cpuprof_json = r#"{
      "nodes": [
        {"id": 1, "callFrame": {"functionName": "(root)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1}, "hitCount": 0, "children": [2, 3, 4]},
        {"id": 2, "callFrame": {"functionName": "(idle)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1}, "hitCount": 1},
        {"id": 3, "callFrame": {"functionName": "(program)", "scriptId": "0", "url": "", "lineNumber": -1, "columnNumber": -1}, "hitCount": 1},
        {"id": 4, "callFrame": {"functionName": "driver", "scriptId": "10", "url": "file:///app/bench.mjs", "lineNumber": 1, "columnNumber": 0}, "hitCount": 1, "children": [5, 6, 7, 8]},
        {"id": 5, "callFrame": {"functionName": "hotScan64K", "scriptId": "11", "url": "file:///app/kernels.ts", "lineNumber": 9, "columnNumber": 16}, "hitCount": 4, "children": [9]},
        {"id": 9, "callFrame": {"functionName": "hotScan64K", "scriptId": "11", "url": "file:///app/kernels.ts", "lineNumber": 9, "columnNumber": 16}, "hitCount": 1},
        {"id": 6, "callFrame": {"functionName": "tiny256B", "scriptId": "11", "url": "file:///app/kernels.ts", "lineNumber": 24, "columnNumber": 16}, "hitCount": 2},
        {"id": 7, "callFrame": {"functionName": "domRender", "scriptId": "11", "url": "file:///app/kernels.ts", "lineNumber": 35, "columnNumber": 16}, "hitCount": 2},
        {"id": 8, "callFrame": {"functionName": "coldHelper", "scriptId": "11", "url": "file:///app/kernels.ts", "lineNumber": 48, "columnNumber": 16}, "hitCount": 1}
      ],
      "startTime": 1000000,
      "endTime": 1200000,
      "samples":    [2,     3,    5,     9,     5,     6,     7,     8,    4],
      "timeDeltas": [50000, 5000, 40000, 10000, 20000, 15000, 15000, 2000, -500]
    }"#;

    let mut hints = BTreeMap::new();
    hints.insert(
        "hotScan64K".into(),
        HotspotHint {
            payload_bytes: Some(65536),
            dom_or_object_heavy: Some(false),
            pure_numeric_or_buffer_loop: Some(true),
        },
    );
    hints.insert(
        "tiny256B".into(),
        HotspotHint {
            payload_bytes: Some(256),
            dom_or_object_heavy: Some(false),
            pure_numeric_or_buffer_loop: Some(true),
        },
    );
    hints.insert(
        "domRender".into(),
        HotspotHint {
            payload_bytes: Some(65536),
            dom_or_object_heavy: Some(true),
            pure_numeric_or_buffer_loop: Some(false),
        },
    );
    hints.insert(
        "coldHelper".into(),
        HotspotHint {
            payload_bytes: Some(65536),
            dom_or_object_heavy: Some(false),
            pure_numeric_or_buffer_loop: Some(true),
        },
    );

    let opts = ProfileOptions {
        payload_hints: hints,
        inspect_sources: false,
        ..ProfileOptions::default()
    };
    let report = analyze_cpuprofile_json(cpuprof_json, &opts, vec!["synthetic".into()]).unwrap();

    // Active CPU = 5000 + 40000 + 10000 + 20000 + 15000 + 15000 + 2000 + 0 = 107000 us (idle 50000 excluded!)
    assert!((report.active_cpu_ms - 107.0).abs() < 0.01, "active={}", report.active_cpu_ms);
    assert!((report.idle_ms - 50.0).abs() < 0.01);
    assert_eq!(report.hotspots[0].function_name, "hotScan64K");
    assert_eq!(report.hotspots[0].location, "/app/kernels.ts:10");
    // Merged self time across node 5 + recursive child node 9: 40000 + 20000 + 10000 = 70000 us
    assert_eq!(report.hotspots[0].self_us, 70000);
    assert_eq!(report.hotspots[0].recommendation, FfiRecommendation::RecommendVuroKernel);

    let tiny = report.hotspots.iter().find(|h| h.function_name == "tiny256B").unwrap();
    assert_eq!(tiny.recommendation, FfiRecommendation::KeepInJs);
    assert!(tiny.rationale.contains("1024 B") && tiny.rationale.contains("N-API FFI"));

    let dom = report.hotspots.iter().find(|h| h.function_name == "domRender").unwrap();
    assert_eq!(dom.recommendation, FfiRecommendation::KeepInJs);
    assert!(dom.rationale.contains("DOM/object-heavy"));

    let cold = report.hotspots.iter().find(|h| h.function_name == "coldHelper").unwrap();
    assert!(cold.self_cpu_pct < 5.0);
    assert_eq!(cold.recommendation, FfiRecommendation::KeepInJs);

    // Exhaustive FFI boundary check: 1023 B -> KEEP_IN_JS, 4096 B -> BORDERLINE_MEASURE, 8192 B -> RECOMMEND
    assert_eq!(
        classify_ffi_breakeven(25.0, Some(1023), WorkloadKind::PureNumericOrBufferLoop).0,
        FfiRecommendation::KeepInJs
    );
    assert_eq!(
        classify_ffi_breakeven(25.0, Some(4096), WorkloadKind::PureNumericOrBufferLoop).0,
        FfiRecommendation::BorderlineMeasure
    );
    assert_eq!(
        classify_ffi_breakeven(25.0, Some(8192), WorkloadKind::PureNumericOrBufferLoop).0,
        FfiRecommendation::RecommendVuroKernel
    );

    let tbl = format_profile_table(&report, 10);
    assert!(tbl.contains("RECOMMEND_VURO_KERNEL") && tbl.contains("KEEP_IN_JS"));
}

// ---------------------------------------------------------------------------
// 2. Real oxc_parser AST Extraction, Dynamic-JS Rejection & Zero Comment Stubs
// ---------------------------------------------------------------------------

#[test]
fn test_oxc_parser_signature_extraction_and_dynamic_js_rejection() {
    let ts_src = r#"
export function fnv1aChecksum(buf: Uint8Array): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < buf.length; i++) {
    h = Math.imul(h ^ buf[i], 16777619) >>> 0;
  }
  return h >>> 0;
}

export function countDelimiter(buf: Buffer, needle: number): number {
  let count = 0;
  for (let i = 0; i < buf.length; i++) {
    if (buf[i] === needle) {
      count++;
    }
  }
  return count;
}

export function scaleSumF32(xs: Float32Array, scale: number): number {
  let acc = 0.0;
  for (let i = 0; i < xs.length; i++) {
    acc += xs[i] * scale;
  }
  return acc;
}

export function sumInt32(xs: Int32Array): number {
  let total = 0 | 0;
  for (let i = 0; i < xs.length; i++) {
    total = (total + xs[i]) | 0;
  }
  return total | 0;
}

export function mixBigInt(seed: bigint, addend: bigint, flag: boolean): bigint {
  if (flag) {
    return seed + addend * 3n;
  }
  return seed - addend;
}

export const arrowXorFold = (buf: Uint8Array): number => {
  let acc = 0 >>> 0;
  for (let i = 0; i < buf.length; i++) {
    acc = (acc ^ buf[i]) >>> 0;
  }
  return acc >>> 0;
};

// Pure typed signature with switch (valid types, no dynamic JS -> clean compiling stub, NOT comment-stub transpiling)
export function dispatchMode(buf: Uint8Array, mode: number): number {
  switch (mode) {
    case 1: return buf.length;
    default: return 0;
  }
}

// --- Dynamic JS functions that MUST be rejected honestly as SKIP_DYNAMIC_JS ---
export function evalDanger(x: number): number {
  return eval("x + 1");
}

export function proxyDanger(buf: Uint8Array): number {
  const p = new Proxy(buf, {});
  return p.length;
}

export function anyTypedDanger(x: any): number {
  return x + 1;
}

export function protoMutateDanger(buf: Uint8Array): number {
  Object.setPrototypeOf(buf, null);
  return buf.length;
}

export function domClosureDanger(buf: Uint8Array): number {
  const updater = () => document.title;
  return updater().length + buf.length;
}

export function missingAnnotationDanger(buf): number {
  return buf.length;
}
"#;

    let report = adapt_typescript_source(
        ts_src,
        Path::new("mixed_kernels.ts"),
        None,
        &AdaptOptions::default(),
    )
    .expect("oxc_parser adaptation succeeded");

    assert!(report.parser.contains("oxc_parser"));
    assert!(report.verified_vuro_v15, "generated Vuro v1.5 must compile cleanly");
    assert_eq!(report.lowered_kernel_count, 6, "6 pure kernels lowered directly from oxc_ast");
    assert_eq!(report.stub_count, 1, "1 pure typed switch kernel emitted as clean compiling stub");
    assert_eq!(report.skipped_dynamic_count, 6, "all 6 dynamic JS functions rejected honestly");
    assert!(
        report.elided_bounds_checks >= 5,
        "expected >=5 statically proven elided bounds checks, got {}",
        report.elided_bounds_checks
    );

    let by_name = |name: &str| {
        report
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("missing function {name}"))
    };

    assert_eq!(by_name("fnv1aChecksum").disposition, AdaptDisposition::AdaptedKernel);
    assert_eq!(by_name("fnv1aChecksum").params[0].vuro_type, Some(VuroKernelType::BufferU8));
    assert_eq!(by_name("fnv1aChecksum").vuro_return_type, Some(VuroKernelType::U32));
    assert_eq!(by_name("countDelimiter").disposition, AdaptDisposition::AdaptedKernel);
    assert_eq!(by_name("scaleSumF32").disposition, AdaptDisposition::AdaptedKernel);
    assert_eq!(by_name("scaleSumF32").params[0].vuro_type, Some(VuroKernelType::SliceF32));
    assert_eq!(by_name("sumInt32").disposition, AdaptDisposition::AdaptedKernel);
    assert_eq!(by_name("sumInt32").params[0].vuro_type, Some(VuroKernelType::SliceI32));
    assert_eq!(by_name("mixBigInt").disposition, AdaptDisposition::AdaptedKernel);
    assert_eq!(by_name("mixBigInt").params[0].vuro_type, Some(VuroKernelType::I64));
    assert_eq!(by_name("mixBigInt").params[2].vuro_type, Some(VuroKernelType::Bool));
    assert_eq!(by_name("arrowXorFold").disposition, AdaptDisposition::AdaptedKernel);
    assert_eq!(by_name("dispatchMode").disposition, AdaptDisposition::AdaptedStub);

    // Verify exact AST skip reason codes on all 6 dynamic JS rejections!
    let assert_skip = |name: &str, expected_code: &str| {
        let f = by_name(name);
        assert_eq!(f.disposition, AdaptDisposition::SkipDynamicJs, "{name} should be SKIP_DYNAMIC_JS");
        assert!(
            f.skip_reasons.iter().any(|r| r.code == expected_code),
            "{name} missing reason {expected_code}, got {:?}",
            f.skip_reasons
        );
        assert!(
            !report.vuro_source.contains(&format!("fn {name}(")),
            "skipped function {name} must NEVER be emitted in .vuro"
        );
    };
    assert_skip("evalDanger", "DYNAMIC_EVAL");
    assert_skip("proxyDanger", "DYNAMIC_PROXY");
    assert_skip("anyTypedDanger", "UNTYPED_ANY");
    assert_skip("protoMutateDanger", "PROTOTYPE_MUTATION");
    assert_skip("domClosureDanger", "DOM_CLOSURE_CAPTURE");
    assert_skip("missingAnnotationDanger", "MISSING_TYPE_ANNOTATION");

    // ZERO legacy comment-stub lines anywhere in generated Vuro source!
    for legacy_stub in ["// if <cond>", "// loop { ... }", "// return <expr>", "// stmt"] {
        assert!(!report.vuro_source.contains(legacy_stub), "found legacy comment stub {legacy_stub}");
    }

    // Negative test: malformed TS syntax fails cleanly with oxc_parser diagnostic
    let bad_err = adapt_typescript_source(
        "export function broken(a: number { return ;;;",
        Path::new("broken.ts"),
        None,
        &AdaptOptions::default(),
    )
    .unwrap_err();
    assert!(bad_err.contains("oxc_parser failed"), "got: {bad_err}");
}

// ---------------------------------------------------------------------------
// 3. LIVE E2E: Real Node.js v22 --cpu-prof -> oxc_parser -> PLT-029 .node ->
//    diff_harness.mjs Bit-Exact Parity + <1 KB vs 8 KB vs 64 KB FFI Crossover!
// ---------------------------------------------------------------------------

#[test]
fn test_live_node_cpuprof_oxc_adapt_napi_parity_and_ffi_crossover() {
    let dir = scratch_dir("live_e2e");
    let ts_path = dir.join("kernels.ts");
    let workload_path = dir.join("workload.mts");
    let out_dir = dir.join("adapted_out");

    let ts_src = r#"
export function fnv1aChecksum(buf: Uint8Array): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < buf.length; i++) {
    h = Math.imul(h ^ buf[i], 16777619) >>> 0;
  }
  return h >>> 0;
}

export function countByte(buf: Buffer, needle: number): number {
  let count = 0;
  for (let i = 0; i < buf.length; i++) {
    if (buf[i] === needle) {
      count++;
    }
  }
  return count;
}

export function scaleSumF32(xs: Float32Array, scale: number): number {
  let acc = 0.0;
  for (let i = 0; i < xs.length; i++) {
    acc += xs[i] * scale;
  }
  return acc;
}

export function smallBufHash(buf: Uint8Array): number {
  let h = 5381 >>> 0;
  for (let i = 0; i < buf.length; i++) {
    h = ((h << 5) + h + buf[i]) >>> 0;
  }
  return h >>> 0;
}

export function tinyHelper(a: number, b: number): number {
  return a + b * 2;
}

export function dynamicEvalSkip(x: any): number {
  return eval("x + 1");
}
"#;

    let workload_src = r#"
import { fnv1aChecksum, countByte, scaleSumF32, smallBufHash, tinyHelper } from "./kernels.ts";

const bigU8 = new Uint8Array(65536);
const bigBuf = Buffer.alloc(65536);
const bigF32 = new Float32Array(16384);
const small256 = new Uint8Array(256);

for (let i = 0; i < 65536; i++) {
  bigU8[i] = (i * 31 + 7) & 0xff;
  bigBuf[i] = (i * 17 + 3) & 0xff;
}
for (let i = 0; i < 16384; i++) bigF32[i] = ((i % 64) - 32) * 0.25;
for (let i = 0; i < 256; i++) small256[i] = (i * 13) & 0xff;

let acc = 0;
for (let r = 0; r < 1400; r++) {
  acc = (acc + fnv1aChecksum(bigU8)) >>> 0;
  acc = (acc + countByte(bigBuf, 42)) >>> 0;
  acc = (acc + (scaleSumF32(bigF32, 1.5) | 0)) >>> 0;
}
for (let r = 0; r < 35000; r++) {
  acc = (acc + smallBufHash(small256)) >>> 0;
}
acc = (acc + tinyHelper(10, 20)) >>> 0;
console.log("workload_acc=" + acc);
"#;

    fs::write(&ts_path, ts_src).unwrap();
    fs::write(&workload_path, workload_src).unwrap();

    // 1. Live V8 --cpu-prof profiling!
    let profile = profile_node_script(
        &[workload_path.display().to_string()],
        &ProfileOptions::default(),
    )
    .expect("live Node.js --cpu-prof succeeded");

    println!("\n{}", format_profile_table(&profile, 10));
    assert!(profile.total_samples > 10, "expected real V8 CPU samples, got {}", profile.total_samples);
    assert!(profile.active_cpu_ms > 5.0, "expected real active CPU ms");
    assert!(
        profile.recommended_kernels.iter().any(|k| k == "fnv1aChecksum"),
        "expected V8 profiler to discover hot 64KB fnv1aChecksum as RECOMMEND_VURO_KERNEL; got {:?}",
        profile.recommended_kernels
    );

    // If smallBufHash appeared in V8 samples, verify it is HONESTLY classified KEEP_IN_JS (< 1 KB = 256 B)!
    if let Some(sb) = profile.hotspots.iter().find(|h| h.function_name == "smallBufHash") {
        assert_eq!(sb.payload_bytes, Some(256));
        assert_eq!(
            sb.recommendation,
            FfiRecommendation::KeepInJs,
            "256 B smallBufHash MUST be KEEP_IN_JS"
        );
    }

    // 2. Profile-guided oxc_parser adaptation + live PLT-029 .node build + live diff_harness.mjs!
    let (adapt, diff) = materialize_and_verify_harness(
        &ts_path,
        &out_dir,
        Some(&profile),
        AdaptOptions::default(),
        None,
    )
    .expect("live oxc_adapt + PLT-029 .node build + diff_harness.mjs succeeded");

    assert!(adapt.verified_vuro_v15);
    assert!(adapt.zero_node_gyp);
    assert!(adapt.napi_addon_bytes.unwrap_or(0) > 0);
    assert!(adapt.elided_bounds_checks >= 3);
    assert_eq!(adapt.skipped_dynamic_count, 1);
    assert_eq!(
        adapt.kept_in_js_count, 2,
        "both tinyHelper (0% CPU) and smallBufHash (256B < 1KB) must stay in JS"
    );
    assert_eq!(
        adapt.functions.iter().find(|f| f.name == "tinyHelper").unwrap().disposition,
        AdaptDisposition::KeepInJs
    );
    assert_eq!(
        adapt.functions.iter().find(|f| f.name == "smallBufHash").unwrap().disposition,
        AdaptDisposition::KeepInJs
    );
    assert_eq!(
        adapt.functions.iter().find(|f| f.name == "dynamicEvalSkip").unwrap().disposition,
        AdaptDisposition::SkipDynamicJs
    );
    assert!(diff.parity_ok, "bit-exact JS == Vuro N-API parity MUST pass");

    let fnv_diff = diff.kernels.iter().find(|k| k.name == "fnv1aChecksum").expect("fnv1aChecksum in diff");
    assert_eq!(fnv_diff.parity_checks, 6, "0B, 1B, 17B, 256B, 8KB, 64KB parity verified");
    assert_eq!(fnv_diff.tiers.len(), 3);
    assert_eq!(fnv_diff.tiers[0].payload_bytes, 256);
    assert_eq!(fnv_diff.tiers[1].payload_bytes, 8192);
    assert_eq!(fnv_diff.tiers[2].payload_bytes, 65536);

    for k in &diff.kernels {
        println!("[DIFF] kernel={} parity_checks={}", k.name, k.parity_checks);
        for t in &k.tiers {
            println!(
                "  payload={}B | js={:.1}ns | vuro_napi={:.1}ns | speedup={:.2}x | sample={} | {}",
                t.payload_bytes, t.js_ns_per_call, t.napi_ns_per_call, t.speedup_x, t.parity_sample, t.verdict
            );
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 4. Live N-API Parity Across All Supported TypedArray / BigInt / Bool Types
// ---------------------------------------------------------------------------

#[test]
fn test_all_supported_ts_types_live_napi_bit_exact_parity() {
    let dir = scratch_dir("all_types");
    let ts_path = dir.join("all_types.ts");
    let out_dir = dir.join("out");

    let ts_src = r#"
export function hashU8(buf: Uint8Array): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < buf.length; i++) {
    h = Math.imul(h ^ buf[i], 16777619) >>> 0;
  }
  return h >>> 0;
}

export function sumI32(xs: Int32Array): number {
  let acc = 0 | 0;
  for (let i = 0; i < xs.length; i++) {
    acc = (acc + xs[i]) | 0;
  }
  return acc | 0;
}

export function weightedF32(xs: Float32Array, k: number): number {
  let acc = 0.0;
  for (let i = 0; i < xs.length; i++) {
    acc += xs[i] * k;
  }
  return acc;
}

export function mixBig(seed: bigint, flag: boolean): bigint {
  if (flag) {
    return seed * 5n + 17n;
  }
  return seed - 9n;
}
"#;
    fs::write(&ts_path, ts_src).unwrap();

    let (adapt, diff) = materialize_and_verify_harness(
        &ts_path,
        &out_dir,
        None,
        AdaptOptions {
            respect_profile: false,
            ..AdaptOptions::default()
        },
        None,
    )
    .expect("all-types live N-API parity succeeded");

    assert_eq!(adapt.lowered_kernel_count, 4);
    assert_eq!(adapt.skipped_dynamic_count, 0);
    assert!(adapt.zero_node_gyp);
    assert!(diff.parity_ok);
    assert_eq!(diff.kernels.len(), 4);
    for k in &diff.kernels {
        assert_eq!(k.parity_checks, 6);
        assert!(k.body_lowered);
    }

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 5. Live CLI Binary Tests (`vuro-adapt profile`, `adapt`, `e2e`, negative)
// ---------------------------------------------------------------------------

#[test]
fn test_cli_binary_profile_adapt_and_e2e_subcommands() {
    let bin = env!("CARGO_BIN_EXE_vuro-adapt");
    let dir = scratch_dir("cli_e2e");
    let ts_path = dir.join("scanner.ts");
    let work_path = dir.join("work.mts");
    let prof_json = dir.join("prof.json");
    let adapt_dir = dir.join("adapt_out");
    let e2e_dir = dir.join("e2e_out");

    fs::write(
        &ts_path,
        r#"
export function scanNewlines(buf: Uint8Array): number {
  let lines = 0;
  for (let i = 0; i < buf.length; i++) {
    if (buf[i] === 10) {
      lines++;
    }
  }
  return lines;
}

export function tinyAdd(a: number, b: number): number {
  return a + b;
}

export function badProxy(buf: Uint8Array): number {
  const p = new Proxy(buf, {});
  return p.length;
}
"#,
    )
    .unwrap();

    fs::write(
        &work_path,
        r#"
import { scanNewlines, tinyAdd } from "./scanner.ts";
const payload = new Uint8Array(65536);
for (let i = 0; i < payload.length; i++) payload[i] = (i % 40 === 0) ? 10 : (65 + (i % 26));
let total = 0;
for (let r = 0; r < 6000; r++) total = (total + scanNewlines(payload)) >>> 0;
total = (total + tinyAdd(1, 2)) >>> 0;
console.log("lines_total=" + total);
"#,
    )
    .unwrap();

    // 1. `vuro-adapt profile --json --out prof.json -- node work.mts`
    let p_out = std::process::Command::new(bin)
        .args([
            "profile",
            "--json",
            "--out",
            prof_json.to_str().unwrap(),
            "--",
            "node",
            work_path.to_str().unwrap(),
        ])
        .output()
        .expect("run vuro-adapt profile");
    assert!(
        p_out.status.success(),
        "profile CLI failed: {}",
        String::from_utf8_lossy(&p_out.stderr)
    );
    let p_val: serde_json::Value = serde_json::from_slice(&p_out.stdout).unwrap();
    assert!(p_val["recommended_kernels"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "scanNewlines"));

    // 2. `vuro-adapt adapt scanner.ts --profile prof.json --out-dir adapt_out --build-napi --json`
    let a_out = std::process::Command::new(bin)
        .args([
            "adapt",
            ts_path.to_str().unwrap(),
            "--profile",
            prof_json.to_str().unwrap(),
            "--out-dir",
            adapt_dir.to_str().unwrap(),
            "--build-napi",
            "--json",
        ])
        .output()
        .expect("run vuro-adapt adapt");
    assert!(
        a_out.status.success(),
        "adapt CLI failed: {}",
        String::from_utf8_lossy(&a_out.stderr)
    );
    let a_val: serde_json::Value = serde_json::from_slice(&a_out.stdout).unwrap();
    assert_eq!(a_val["lowered_kernel_count"], 1);
    assert_eq!(a_val["skipped_dynamic_count"], 1);
    assert_eq!(a_val["kept_in_js_count"], 1);
    assert_eq!(a_val["zero_node_gyp"], true);
    assert!(adapt_dir.join("hot_kernels.vuro").is_file());
    assert!(adapt_dir.join("hot_kernels.d.ts").is_file());
    assert!(adapt_dir.join("hot_kernels.node").is_file());
    assert!(adapt_dir.join("diff_harness.mjs").is_file());

    // 3. `vuro-adapt e2e scanner.ts --workload work.mts --out-dir e2e_out --json`
    let e_out = std::process::Command::new(bin)
        .args([
            "e2e",
            ts_path.to_str().unwrap(),
            "--workload",
            work_path.to_str().unwrap(),
            "--out-dir",
            e2e_dir.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run vuro-adapt e2e");
    assert!(
        e_out.status.success(),
        "e2e CLI failed: {}",
        String::from_utf8_lossy(&e_out.stderr)
    );
    let e_val: serde_json::Value = serde_json::from_slice(&e_out.stdout).unwrap();
    assert_eq!(e_val["diff_harness"]["parity_ok"], true);
    assert_eq!(e_val["diff_harness"]["kernels"][0]["name"], "scanNewlines");
    assert_eq!(e_val["diff_harness"]["kernels"][0]["parity_checks"], 6);

    // 4. Negative CLI check: unknown subcommand exits non-zero
    let bad = std::process::Command::new(bin)
        .arg("nonexistent-subcommand")
        .output()
        .unwrap();
    assert!(!bad.status.success());

    let _ = fs::remove_dir_all(&dir);
}
