// SPDX-License-Identifier: Apache-2.0
//! Module 1: Real V8 `--cpu-prof` Hotspot Profiler & Honest FFI Break-Even Classifier.
//!
//! Executes `node --cpu-prof --cpu-prof-dir=<tmp> <script>` (or parses any V8 `.cpuprofile`),
//! aggregates self & total time per JS/TS function (`nodes`, `samples`, `timeDeltas`), ranks
//! hotspots (`% self CPU`, `ms`, `file:line`), and classifies FFI break-even honestly:
//! - Payload `< 1 KB`, DOM/object-heavy, or `< 5%` self-CPU -> `KEEP_IN_JS`
//! - Pure numeric / `Buffer` / `Uint8Array` / `Float32Array` loop `>= 8 KB` with `>= 5%` self-CPU -> `RECOMMEND_VURO_KERNEL`

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use crate::oxc_adapt::{infer_script_callsite_payloads, inspect_source_workloads};

pub const FFI_KEEP_JS_MAX_BYTES: usize = 1024;
pub const FFI_RECOMMEND_MIN_BYTES: usize = 8192;
pub const HOTSPOT_MIN_SELF_CPU_PCT: f64 = 5.0;

static PROF_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct V8CpuProfile {
    pub nodes: Vec<V8ProfileNode>,
    #[serde(rename = "startTime", default)] pub start_time: i64,
    #[serde(rename = "endTime", default)] pub end_time: i64,
    #[serde(default)] pub samples: Vec<u32>,
    #[serde(rename = "timeDeltas", default)] pub time_deltas: Vec<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct V8ProfileNode {
    pub id: u32,
    #[serde(rename = "callFrame")] pub call_frame: V8CallFrame,
    #[serde(rename = "hitCount", default)] pub hit_count: u32,
    #[serde(default)] pub children: Vec<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct V8CallFrame {
    #[serde(rename = "functionName", default)] pub function_name: String,
    #[serde(rename = "scriptId", default)] pub script_id: String,
    #[serde(default)] pub url: String,
    #[serde(rename = "lineNumber", default)] pub line_number: i32,
    #[serde(rename = "columnNumber", default)] pub column_number: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorkloadKind { PureNumericOrBufferLoop, DomOrObjectHeavy, ScalarOrTiny, InternalRuntime, Unknown }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FfiRecommendation { RecommendVuroKernel, KeepInJs, BorderlineMeasure }

impl FfiRecommendation {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RecommendVuroKernel => "RECOMMEND_VURO_KERNEL",
            Self::KeepInJs => "KEEP_IN_JS",
            Self::BorderlineMeasure => "BORDERLINE_MEASURE",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HotspotHint {
    pub payload_bytes: Option<usize>,
    pub dom_or_object_heavy: Option<bool>,
    pub pure_numeric_or_buffer_loop: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileOptions {
    pub node_bin: Option<String>,
    pub sample_interval_us: u32,
    pub payload_hints: BTreeMap<String, HotspotHint>,
    pub default_payload_bytes: Option<usize>,
    pub inspect_sources: bool,
}

impl Default for ProfileOptions {
    fn default() -> Self {
        Self { node_bin: None, sample_interval_us: 200, payload_hints: BTreeMap::new(), default_payload_bytes: None, inspect_sources: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FfiBreakEvenGuidance {
    pub keep_in_js_below_bytes: usize,
    pub recommend_vuro_min_bytes: usize,
    pub min_self_cpu_pct: f64,
    pub summary: String,
}

impl Default for FfiBreakEvenGuidance {
    fn default() -> Self {
        Self {
            keep_in_js_below_bytes: FFI_KEEP_JS_MAX_BYTES,
            recommend_vuro_min_bytes: FFI_RECOMMEND_MIN_BYTES,
            min_self_cpu_pct: HOTSPOT_MIN_SELF_CPU_PCT,
            summary: "Payloads < 1 KB or DOM/object-heavy code MUST stay in JS (N-API FFI call overhead ~40-120 ns exceeds native speedup). Pure numeric / Buffer / Uint8Array / Float32Array loops >= 8 KB consuming >= 5% self-CPU cross FFI break-even cleanly for Vuro @export(napi) kernels.".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotspotEntry {
    pub rank: usize,
    pub function_name: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub location: String,
    pub self_us: u64,
    pub total_us: u64,
    pub self_ms: f64,
    pub total_ms: f64,
    pub self_cpu_pct: f64,
    pub total_cpu_pct: f64,
    pub sample_hits: u64,
    pub is_internal: bool,
    pub payload_bytes: Option<usize>,
    pub workload_kind: WorkloadKind,
    pub recommendation: FfiRecommendation,
    pub rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileReport {
    pub command: Vec<String>,
    pub profile_path: Option<String>,
    pub wall_ms: f64,
    pub total_profile_ms: f64,
    pub active_cpu_ms: f64,
    pub idle_ms: f64,
    pub total_samples: usize,
    pub total_nodes: usize,
    pub hotspots: Vec<HotspotEntry>,
    pub internal_hotspots: Vec<HotspotEntry>,
    pub recommended_kernels: Vec<String>,
    pub kept_in_js: Vec<String>,
    pub ffi_guidance: FfiBreakEvenGuidance,
    pub stdout_preview: String,
}

pub fn resolve_node_binary(explicit: Option<&str>) -> String {
    if let Some(p) = explicit { if !p.is_empty() { return p.to_string(); } }
    if let Ok(home) = std::env::var("HOME") {
        let nvm = format!("{home}/.nvm/versions/node/v22.14.0/bin/node");
        if Path::new(&nvm).is_file() { return nvm; }
    }
    "node".to_string()
}

pub fn profile_node_script(script_and_args: &[String], opts: &ProfileOptions) -> Result<ProfileReport, String> {
    if script_and_args.is_empty() {
        return Err("profile requires a Node.js script path (e.g. `vuro-adapt profile -- node app.js`)".into());
    }
    let node = resolve_node_binary(opts.node_bin.as_deref());
    let seq = PROF_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_dir = std::env::temp_dir().join(format!("vuro_cpuprof_{}_{}", std::process::id(), seq));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("create cpu-prof temp dir: {e}"))?;

    let mut cmd = Command::new(&node);
    cmd.arg("--cpu-prof")
        .arg(format!("--cpu-prof-dir={}", tmp_dir.display()))
        .arg(format!("--cpu-prof-interval={}", opts.sample_interval_us.max(50)));
    let has_ts = script_and_args.iter().any(|a| a.ends_with(".ts") || a.ends_with(".mts"));
    if has_ts && !script_and_args.iter().any(|a| a.contains("experimental-strip-types")) {
        cmd.arg("--no-warnings").arg("--experimental-strip-types");
    }
    cmd.args(script_and_args);

    let t0 = Instant::now();
    let out = cmd.output().map_err(|e| { let _ = fs::remove_dir_all(&tmp_dir); format!("spawn `{node}`: {e}") })?;
    let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    if !out.status.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!("Node.js failed ({}):\nstdout: {}\nstderr: {}", out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
    }

    let prof_path = find_cpuprofile_file(&tmp_dir)?;
    let prof_json = fs::read_to_string(&prof_path).map_err(|e| format!("read {}: {e}", prof_path.display()))?;
    let mut cmd_line = vec![node];
    cmd_line.extend(script_and_args.iter().cloned());

    let mut report = analyze_cpuprofile_json(&prof_json, opts, cmd_line)?;
    report.wall_ms = round3(wall_ms);
    report.profile_path = Some(prof_path.display().to_string());
    let stdout_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
    report.stdout_preview = if stdout_str.len() > 240 { format!("{}...", &stdout_str[..240]) } else { stdout_str };
    let _ = fs::remove_dir_all(&tmp_dir);
    Ok(report)
}

fn find_cpuprofile_file(dir: &Path) -> Result<PathBuf, String> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir).map_err(|e| format!("read cpu-prof dir: {e}"))?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("cpuprofile"))
        .collect();
    found.sort();
    found.into_iter().next().ok_or_else(|| format!("V8 did not emit .cpuprofile in {}", dir.display()))
}

pub fn analyze_cpuprofile_file(path: &Path, opts: &ProfileOptions) -> Result<ProfileReport, String> {
    let json = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut report = analyze_cpuprofile_json(&json, opts, vec![path.display().to_string()])?;
    report.profile_path = Some(path.display().to_string());
    Ok(report)
}

pub fn analyze_cpuprofile_json(json: &str, opts: &ProfileOptions, command: Vec<String>) -> Result<ProfileReport, String> {
    let profile: V8CpuProfile = serde_json::from_str(json).map_err(|e| format!("parse V8 .cpuprofile JSON: {e}"))?;
    analyze_cpuprofile(&profile, opts, command)
}

pub fn analyze_cpuprofile(profile: &V8CpuProfile, opts: &ProfileOptions, command: Vec<String>) -> Result<ProfileReport, String> {
    if profile.nodes.is_empty() { return Err("V8 .cpuprofile contains 0 nodes".into()); }
    let mut parent_of: HashMap<u32, u32> = HashMap::with_capacity(profile.nodes.len());
    for n in &profile.nodes {
        for &cid in &n.children { parent_of.insert(cid, n.id); }
    }

    let (mut node_self_us, mut node_total_us, mut node_hits) = (HashMap::new(), HashMap::new(), HashMap::new());
    let mut attr_sample = |nid: u32, dt_us: u64, hits: u64| {
        *node_self_us.entry(nid).or_insert(0) += dt_us;
        *node_hits.entry(nid).or_insert(0) += hits;
        let mut seen = HashSet::new();
        let mut cur = Some(nid);
        while let Some(c) = cur {
            if !seen.insert(c) { break; }
            *node_total_us.entry(c).or_insert(0) += dt_us;
            cur = parent_of.get(&c).copied();
        }
    };

    if !profile.samples.is_empty() {
        for (idx, &nid) in profile.samples.iter().enumerate() {
            let dt = profile.time_deltas.get(idx).copied().map(|d| d.max(0) as u64).unwrap_or(1000);
            attr_sample(nid, dt, 1);
        }
    } else {
        let th: u64 = profile.nodes.iter().map(|n| u64::from(n.hit_count)).sum();
        let span = (profile.end_time - profile.start_time).max(0) as u64;
        let per = if th > 0 && span > 0 { (span / th).max(1) } else { 1000 };
        for n in &profile.nodes {
            if n.hit_count > 0 { attr_sample(n.id, u64::from(n.hit_count) * per, u64::from(n.hit_count)); }
        }
    }

    #[derive(Default)]
    struct Agg { self_us: u64, total_us: u64, hits: u64, col: u32, is_internal: bool }
    let mut agg_map: BTreeMap<(String, String, u32), Agg> = BTreeMap::new();
    let (mut idle_us, mut active_cpu_us, mut sampled_total_us) = (0u64, 0u64, 0u64);

    for n in &profile.nodes {
        let (su, tu, hits) = (
            node_self_us.get(&n.id).copied().unwrap_or(0),
            node_total_us.get(&n.id).copied().unwrap_or(0),
            node_hits.get(&n.id).copied().unwrap_or(0),
        );
        if su == 0 && tu == 0 && hits == 0 { continue; }
        let fn_name = normalize_fn_name(&n.call_frame.function_name);
        let clean_file = normalize_v8_url(&n.call_frame.url);
        let is_internal = is_internal_frame(&fn_name, &clean_file);
        let line = if n.call_frame.line_number >= 0 { (n.call_frame.line_number + 1) as u32 } else { 0 };
        let col = if n.call_frame.column_number >= 0 { (n.call_frame.column_number + 1) as u32 } else { 0 };
        sampled_total_us += su;
        if fn_name == "(idle)" { idle_us += su; } else if fn_name != "(root)" { active_cpu_us += su; }
        let e = agg_map.entry((fn_name, clean_file, line)).or_insert_with(|| Agg { col, is_internal, ..Agg::default() });
        e.self_us += su; e.total_us += tu; e.hits += hits;
        if e.col == 0 && col > 0 { e.col = col; }
    }

    let (mut src_workloads, mut src_payloads): (HashMap<(String, String), WorkloadKind>, HashMap<String, usize>) = (HashMap::new(), HashMap::new());
    if opts.inspect_sources {
        let files: HashSet<String> = agg_map.iter()
            .filter(|((_, f, _), a)| !a.is_internal && !f.is_empty() && Path::new(f).is_file())
            .map(|((_, f, _), _)| f.clone()).collect();
        for fp in files {
            if let Ok(src) = fs::read_to_string(&fp) {
                for (fnm, wk) in inspect_source_workloads(&src, Path::new(&fp)) { src_workloads.insert((fp.clone(), fnm), wk); }
                for (fnm, sz) in infer_script_callsite_payloads(&src, Path::new(&fp)) {
                    src_payloads.entry(fnm).and_modify(|p| *p = (*p).max(sz)).or_insert(sz);
                }
            }
        }
    }

    let denom_us = active_cpu_us.max(sampled_total_us).max(1) as f64;
    let total_prof_us = if profile.end_time > profile.start_time { (profile.end_time - profile.start_time) as u64 } else { sampled_total_us };
    let (mut user_entries, mut internal_entries) = (Vec::new(), Vec::new());

    for ((fn_name, file, line), a) in agg_map {
        let self_cpu_pct = round2((a.self_us as f64 / denom_us) * 100.0);
        let total_cpu_pct = round2((a.total_us as f64 / denom_us) * 100.0);
        let location = if file.is_empty() { fn_name.clone() } else if line > 0 { format!("{file}:{line}") } else { file.clone() };
        if a.is_internal {
            internal_entries.push(HotspotEntry {
                rank: 0, function_name: fn_name, file, line, column: a.col, location,
                self_us: a.self_us, total_us: a.total_us, self_ms: round3(a.self_us as f64 / 1000.0), total_ms: round3(a.total_us as f64 / 1000.0),
                self_cpu_pct, total_cpu_pct, sample_hits: a.hits, is_internal: true, payload_bytes: None,
                workload_kind: WorkloadKind::InternalRuntime, recommendation: FfiRecommendation::KeepInJs,
                rationale: "V8/Node runtime internal frame; not a user kernel.".into(),
            });
            continue;
        }
        let hint = opts.payload_hints.get(&fn_name);
        let workload_kind = if hint.and_then(|h| h.dom_or_object_heavy) == Some(true) { WorkloadKind::DomOrObjectHeavy }
            else if hint.and_then(|h| h.pure_numeric_or_buffer_loop) == Some(true) { WorkloadKind::PureNumericOrBufferLoop }
            else { src_workloads.get(&(file.clone(), fn_name.clone())).copied().unwrap_or(WorkloadKind::Unknown) };
        let payload_bytes = hint.and_then(|h| h.payload_bytes)
            .or_else(|| src_payloads.get(&fn_name).copied())
            .or_else(|| if workload_kind == WorkloadKind::ScalarOrTiny { Some(16) } else { opts.default_payload_bytes });
        let (recommendation, rationale) = classify_ffi_breakeven(self_cpu_pct, payload_bytes, workload_kind);
        user_entries.push(HotspotEntry {
            rank: 0, function_name: fn_name, file, line, column: a.col, location,
            self_us: a.self_us, total_us: a.total_us, self_ms: round3(a.self_us as f64 / 1000.0), total_ms: round3(a.total_us as f64 / 1000.0),
            self_cpu_pct, total_cpu_pct, sample_hits: a.hits, is_internal: false, payload_bytes, workload_kind, recommendation, rationale,
        });
    }

    let cmp = |a: &HotspotEntry, b: &HotspotEntry| b.self_us.cmp(&a.self_us).then_with(|| b.total_us.cmp(&a.total_us)).then_with(|| a.location.cmp(&b.location));
    user_entries.sort_by(cmp); internal_entries.sort_by(cmp);
    for (i, e) in user_entries.iter_mut().enumerate() { e.rank = i + 1; }
    for (i, e) in internal_entries.iter_mut().enumerate() { e.rank = i + 1; }

    let recommended_kernels = user_entries.iter().filter(|h| h.recommendation == FfiRecommendation::RecommendVuroKernel).map(|h| h.function_name.clone()).collect();
    let kept_in_js = user_entries.iter().filter(|h| h.recommendation == FfiRecommendation::KeepInJs).map(|h| h.function_name.clone()).collect();

    Ok(ProfileReport {
        command, profile_path: None, wall_ms: round3(total_prof_us as f64 / 1000.0), total_profile_ms: round3(total_prof_us as f64 / 1000.0),
        active_cpu_ms: round3(active_cpu_us as f64 / 1000.0), idle_ms: round3(idle_us as f64 / 1000.0),
        total_samples: profile.samples.len(), total_nodes: profile.nodes.len(), hotspots: user_entries, internal_hotspots: internal_entries,
        recommended_kernels, kept_in_js, ffi_guidance: FfiBreakEvenGuidance::default(), stdout_preview: String::new(),
    })
}

pub fn classify_ffi_breakeven(self_cpu_pct: f64, payload_bytes: Option<usize>, wk: WorkloadKind) -> (FfiRecommendation, String) {
    if wk == WorkloadKind::DomOrObjectHeavy {
        return (FfiRecommendation::KeepInJs, "DOM/object-heavy workload: JS object marshaling & N-API property lookup overhead exceeds native speedup; keep in JS.".into());
    }
    if let Some(b) = payload_bytes {
        if b < FFI_KEEP_JS_MAX_BYTES {
            return (FfiRecommendation::KeepInJs, format!("Payload {b} B < {FFI_KEEP_JS_MAX_BYTES} B (1 KB): N-API FFI call boundary overhead (~40-120 ns/call) exceeds native kernel speedup; keep in JS."));
        }
    }
    if wk == WorkloadKind::ScalarOrTiny {
        return (FfiRecommendation::KeepInJs, "Scalar/tiny helper without bulk Buffer/TypedArray payload (< 1 KB effective work): N-API FFI overhead exceeds V8 TurboFan inline execution; keep in JS.".into());
    }
    if self_cpu_pct < HOTSPOT_MIN_SELF_CPU_PCT {
        return (FfiRecommendation::KeepInJs, format!("Self CPU {self_cpu_pct:.2}% < {HOTSPOT_MIN_SELF_CPU_PCT:.1}% threshold: not a runtime CPU hotspot; keep in JS."));
    }
    match (wk, payload_bytes) {
        (WorkloadKind::PureNumericOrBufferLoop, Some(b)) if b >= FFI_RECOMMEND_MIN_BYTES =>
            (FfiRecommendation::RecommendVuroKernel, format!("Hot pure numeric/Buffer/TypedArray loop ({self_cpu_pct:.2}% self CPU, {b} B >= 8 KB): zero-copy N-API Buffer/TypedArray amortizes FFI overhead cleanly.")),
        (WorkloadKind::PureNumericOrBufferLoop, Some(b)) =>
            (FfiRecommendation::BorderlineMeasure, format!("Hot pure loop ({self_cpu_pct:.2}% self CPU) in 1-8 KB crossover zone ({b} B): benchmark with diff_harness.mjs before migrating.")),
        (WorkloadKind::PureNumericOrBufferLoop, None) =>
            (FfiRecommendation::BorderlineMeasure, format!("Hot pure loop ({self_cpu_pct:.2}% self CPU) with unknown payload: pass --payload-bytes fn=N or run diff_harness.mjs.")),
        (_, Some(b)) if b >= FFI_RECOMMEND_MIN_BYTES =>
            (FfiRecommendation::BorderlineMeasure, format!("Hot frame ({self_cpu_pct:.2}% self CPU, {b} B >= 8 KB) with unverified AST purity: inspect with `vuro-adapt adapt`.")),
        _ => (FfiRecommendation::KeepInJs, format!("Unverified non-kernel frame ({self_cpu_pct:.2}% self CPU) without confirmed >= 8 KB pure Buffer/TypedArray payload; keep in JS.")),
    }
}

pub fn format_profile_table(report: &ProfileReport, max_rows: usize) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "V8 --cpu-prof Hotspot Report | active_cpu={:.2} ms | total_profile={:.2} ms | samples={} | nodes={}",
        report.active_cpu_ms, report.total_profile_ms, report.total_samples, report.total_nodes);
    let _ = writeln!(out, "{:<4} {:<24} {:>8} {:>9} {:>9} {:>9} {:<22} {}",
        "Rank", "Function", "%SelfCPU", "Self(ms)", "Tot(ms)", "Payload", "Recommendation", "Location");
    for h in report.hotspots.iter().take(max_rows) {
        let pstr = h.payload_bytes.map(|b| format!("{b}B")).unwrap_or_else(|| "-".into());
        let _ = writeln!(out, "{:<4} {:<24} {:>7.2}% {:>9.3} {:>9.3} {:>9} {:<22} {}",
            h.rank, h.function_name, h.self_cpu_pct, h.self_ms, h.total_ms, pstr, h.recommendation.as_str(), h.location);
    }
    let _ = writeln!(out, "FFI Guidance: {}", report.ffi_guidance.summary);
    out
}

fn normalize_fn_name(raw: &str) -> String { let t = raw.trim(); if t.is_empty() { "(anonymous)".into() } else { t.to_string() } }
pub fn normalize_v8_url(url: &str) -> String { url.strip_prefix("file://").unwrap_or(url).replace("%20", " ") }
fn is_internal_frame(fn_name: &str, file: &str) -> bool {
    matches!(fn_name, "(root)" | "(program)" | "(idle)" | "(garbage collector)")
        || file.is_empty() || file.starts_with("node:") || file.starts_with("internal/") || file.starts_with("wasm://")
        || fn_name.starts_with("node:") || fn_name.starts_with("wasm-function[")
}
fn round2(v: f64) -> f64 { (v * 100.0).round() / 100.0 }
fn round3(v: f64) -> f64 { (v * 1000.0).round() / 1000.0 }
