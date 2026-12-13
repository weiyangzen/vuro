// SPDX-License-Identifier: Apache-2.0
//! Automated Zeller `ddmin` Delta Shrinker & Out-of-Process Counterexample Minimizer.
//!
//! Reduces any failing `.vuro` differential counterexample to a minimal compiling reproducer
//! and persists it cleanly to disk. Includes a live self-test against a deliberately injected
//! C11 codegen mutation compiled and executed out-of-process with real `cc`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use linear_contract_checker::check_module;
use vuro_v15_codegen::{compile_c11_executable, emit_c11, C11BuildProfile};
use vuro_v15_unified::{compile_source, EvalConfig, RefEval, Value};

static SHRINK_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct ShrinkResult {
    pub initial_lines: usize,
    pub initial_stmts: usize,
    pub shrunk_lines: usize,
    pub shrunk_stmts: usize,
    pub oracle_calls: usize,
    pub reproduced_initially: bool,
    pub shrunk_source: String,
}

#[derive(Debug, Clone)]
pub struct ShrinkSelfTestReport {
    pub passed: bool,
    pub initial_lines: usize,
    pub initial_stmts: usize,
    pub shrunk_lines: usize,
    pub shrunk_stmts: usize,
    pub oracle_calls: usize,
    pub ref_val: i64,
    pub buggy_c11_val: i64,
    pub saved_path: Option<String>,
    pub shrunk_source: String,
}

/// Count non-empty lines in Vuro source.
pub fn count_non_empty_lines(src: &str) -> usize {
    src.lines().filter(|l| !l.trim().is_empty()).count()
}

/// Count semicolon-terminated statements + block control statements (`for`/`while`/`if`/`match`).
pub fn count_stmts(src: &str) -> usize {
    src.lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("module ")
                && !l.starts_with("fn ")
                && !l.starts_with("struct ")
                && !l.starts_with("enum ")
                && !l.starts_with('@')
                && *l != "}"
                && (l.ends_with(';')
                    || l.starts_with("for ")
                    || l.starts_with("while ")
                    || l.starts_with("if ")
                    || l.starts_with("match "))
        })
        .count()
}

/// Shrink `source` using Zeller `ddmin` chunk deletion + block collapse + dead-item removal +
/// statement/literal simplification while `oracle(&candidate)` continues returning `true`.
pub fn shrink_program<F>(source: &str, mut oracle: F) -> ShrinkResult
where
    F: FnMut(&str) -> bool,
{
    let initial_lines = count_non_empty_lines(source);
    let initial_stmts = count_stmts(source);
    let mut calls = 0usize;
    let mut cache: HashMap<u64, bool> = HashMap::new();

    let mut check = |cand: &str, calls: &mut usize| -> bool {
        let h = crate::gen::fnv1a_64(cand.as_bytes());
        if let Some(&cached) = cache.get(&h) {
            return cached;
        }
        *calls += 1;
        let ok = oracle(cand);
        cache.insert(h, ok);
        ok
    };

    if !check(source, &mut calls) {
        return ShrinkResult {
            initial_lines,
            initial_stmts,
            shrunk_lines: initial_lines,
            shrunk_stmts: initial_stmts,
            oracle_calls: calls,
            reproduced_initially: false,
            shrunk_source: source.to_string(),
        };
    }

    let mut best = normalize_lines(source);

    // Fixpoint reduction loop (bounded iterations for determinism).
    for _pass in 0..8 {
        let before = best.clone();

        // Phase 1: Drop whole unused top-level items (helper functions, structs, enums).
        best = drop_top_level_items(&best, &mut |c| check(c, &mut calls));

        // Phase 2: Zeller ddmin over balanced brace-blocks and individual lines inside functions.
        best = ddmin_statements(&best, &mut |c| check(c, &mut calls));

        // Phase 3: Collapse `if (...) { ... } else { ... }` or `for/while` blocks if body alone suffices.
        best = collapse_control_blocks(&best, &mut |c| check(c, &mut calls));

        // Phase 4: Inline simple constant `let [mut] v = LIT;` into downstream uses and delete the decl.
        best = inline_const_lets(&best, &mut |c| check(c, &mut calls));

        // Phase 5: Simplify compound return / integer literals toward small constants.
        best = simplify_small_literals(&best, &mut |c| check(c, &mut calls));

        if best == before {
            break;
        }
    }

    best = normalize_lines(&best);
    ShrinkResult {
        initial_lines,
        initial_stmts,
        shrunk_lines: count_non_empty_lines(&best),
        shrunk_stmts: count_stmts(&best),
        oracle_calls: calls,
        reproduced_initially: true,
        shrunk_source: best,
    }
}

fn normalize_lines(src: &str) -> String {
    let lines: Vec<&str> = src.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Find top-level balanced item ranges `[start_line..=end_line]` (excluding `module` and `fn entry`).
fn find_top_level_items(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if t.starts_with("module ") {
            i += 1;
            continue;
        }
        let start = i;
        while i < lines.len() && lines[i].trim().starts_with('@') {
            i += 1;
        }
        if i >= lines.len() {
            break;
        }
        let mut depth: i32 = 0;
        let mut saw_brace = false;
        let mut end = i;
        while end < lines.len() {
            for ch in lines[end].chars() {
                if ch == '{' {
                    depth += 1;
                    saw_brace = true;
                } else if ch == '}' {
                    depth -= 1;
                }
            }
            if saw_brace && depth <= 0 {
                break;
            }
            if !saw_brace && lines[end].trim().ends_with(';') {
                break;
            }
            end += 1;
        }
        let end_clamped = end.min(lines.len().saturating_sub(1));
        let header = lines[i].trim();
        if !header.starts_with("fn entry(") {
            ranges.push((start, end_clamped));
        }
        i = end_clamped + 1;
    }
    ranges
}

fn drop_top_level_items<F>(src: &str, oracle: &mut F) -> String
where
    F: FnMut(&str) -> bool,
{
    let mut current = src.to_string();
    loop {
        let lines: Vec<&str> = current.lines().collect();
        let items = find_top_level_items(&lines);
        let mut changed = false;
        for (s, e) in items.into_iter().rev() {
            let mut cand_lines = Vec::with_capacity(lines.len());
            for (idx, line) in lines.iter().enumerate() {
                if idx < s || idx > e {
                    cand_lines.push(*line);
                }
            }
            let cand = normalize_lines(&cand_lines.join("\n"));
            if oracle(&cand) {
                current = cand;
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    current
}

/// Partition the lines inside `fn entry(...) { ... }` into balanced statement units and apply Zeller ddmin.
fn ddmin_statements<F>(src: &str, oracle: &mut F) -> String
where
    F: FnMut(&str) -> bool,
{
    let lines: Vec<String> = src.lines().map(String::from).collect();
    let Some(entry_start) = lines.iter().position(|l| l.trim().starts_with("fn entry(")) else {
        return src.to_string();
    };
    let mut depth = 0i32;
    let mut entry_end = entry_start;
    for (idx, l) in lines.iter().enumerate().skip(entry_start) {
        for ch in l.chars() {
            if ch == '{' {
                depth += 1;
            } else if ch == '}' {
                depth -= 1;
            }
        }
        if depth == 0 && idx > entry_start {
            entry_end = idx;
            break;
        }
    }
    if entry_end <= entry_start + 1 {
        return src.to_string();
    }

    let prefix = &lines[..=entry_start];
    let body_lines = &lines[(entry_start + 1)..entry_end];
    let suffix = &lines[entry_end..];

    // Group body_lines into balanced top-level statement units.
    let mut units: Vec<Vec<String>> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut bdepth = 0i32;
    for l in body_lines {
        cur.push(l.clone());
        for ch in l.chars() {
            if ch == '{' {
                bdepth += 1;
            } else if ch == '}' {
                bdepth -= 1;
            }
        }
        if bdepth <= 0 {
            units.push(std::mem::take(&mut cur));
            bdepth = 0;
        }
    }
    if !cur.is_empty() {
        units.push(cur);
    }
    if units.len() <= 1 {
        return src.to_string();
    }

    let rebuild = |kept: &[Vec<String>]| -> String {
        let mut out: Vec<&str> = Vec::new();
        for l in prefix {
            out.push(l);
        }
        for u in kept {
            for l in u {
                out.push(l);
            }
        }
        for l in suffix {
            out.push(l);
        }
        normalize_lines(&out.join("\n"))
    };

    // Classic Zeller ddmin over `units`: test subsets (keep chunk) then complements (delete chunk).
    let mut n = 2usize;
    while units.len() >= 2 {
        let chunk_size = units.len().div_ceil(n);
        let mut reduced = false;
        // 1. Reduce to a single failing chunk (subset).
        let mut start = 0;
        while start < units.len() {
            let end = (start + chunk_size).min(units.len());
            if end - start < units.len() {
                let cand = rebuild(&units[start..end]);
                if oracle(&cand) {
                    units = units[start..end].to_vec();
                    n = 2;
                    reduced = true;
                    break;
                }
            }
            start = end;
        }
        if reduced {
            continue;
        }
        // 2. Reduce to complement (delete one chunk at a time).
        start = 0;
        while start < units.len() {
            let end = (start + chunk_size).min(units.len());
            let mut comp = Vec::with_capacity(units.len() - (end - start));
            comp.extend_from_slice(&units[..start]);
            comp.extend_from_slice(&units[end..]);
            if !comp.is_empty() {
                let cand = rebuild(&comp);
                if oracle(&cand) {
                    units = comp;
                    n = (n - 1).max(2);
                    reduced = true;
                    break;
                }
            }
            start = end;
        }
        if !reduced {
            if n >= units.len() {
                break;
            }
            n = (n * 2).min(units.len());
        }
    }

    rebuild(&units)
}

fn collapse_control_blocks<F>(src: &str, oracle: &mut F) -> String
where
    F: FnMut(&str) -> bool,
{
    let lines: Vec<&str> = src.lines().collect();
    for i in 0..lines.len() {
        let t = lines[i].trim();
        if !(t.starts_with("if ") || t.starts_with("for ") || t.starts_with("while ")) {
            continue;
        }
        if !t.ends_with('{') {
            continue;
        }
        let mut depth = 0i32;
        let mut end = i;
        while end < lines.len() {
            for ch in lines[end].chars() {
                if ch == '{' {
                    depth += 1;
                } else if ch == '}' {
                    depth -= 1;
                }
            }
            if depth == 0 {
                break;
            }
            end += 1;
        }
        if end > i + 1 && end < lines.len() {
            // Try unwrapping the outer control header & closing brace, keeping inner body statements.
            let mut cand_lines = Vec::new();
            cand_lines.extend_from_slice(&lines[..i]);
            cand_lines.extend_from_slice(&lines[(i + 1)..end]);
            cand_lines.extend_from_slice(&lines[(end + 1)..]);
            let cand = normalize_lines(&cand_lines.join("\n"));
            if oracle(&cand) {
                return cand;
            }
        }
    }
    src.to_string()
}

fn inline_const_lets<F>(src: &str, oracle: &mut F) -> String
where
    F: FnMut(&str) -> bool,
{
    let mut current = src.to_string();
    loop {
        let lines: Vec<String> = current.lines().map(String::from).collect();
        let mut changed = false;
        for i in 0..lines.len() {
            let t = lines[i].trim();
            let Some(rest) = t.strip_prefix("let ") else { continue };
            let rest = rest.strip_prefix("mut ").unwrap_or(rest);
            let Some((lhs, rhs_semi)) = rest.split_once('=') else { continue };
            let Some(rhs) = rhs_semi.trim().strip_suffix(';') else { continue };
            let var_name = lhs.split(':').next().unwrap_or("").trim();
            if var_name.is_empty() || !var_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let rhs_trim = rhs.trim();
            // Only inline simple integer literal or parenthesized constant/expression without side effects.
            if rhs_trim.contains('(') && !rhs_trim.starts_with('(') {
                continue;
            }
            let mut cand_lines = Vec::with_capacity(lines.len() - 1);
            for (idx, l) in lines.iter().enumerate() {
                if idx == i {
                    continue;
                }
                if idx > i {
                    cand_lines.push(replace_ident(l, var_name, &format!("({rhs_trim})")));
                } else {
                    cand_lines.push(l.clone());
                }
            }
            let cand = normalize_lines(&cand_lines.join("\n"));
            if oracle(&cand) {
                current = cand;
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    current
}

fn replace_ident(line: &str, ident: &str, replacement: &str) -> String {
    let bytes = line.as_bytes();
    let ib = ident.as_bytes();
    let mut out = String::with_capacity(line.len() + 16);
    let mut i = 0;
    while i < bytes.len() {
        if i + ib.len() <= bytes.len() && &bytes[i..i + ib.len()] == ib {
            let left_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let right_ok = i + ib.len() == bytes.len()
                || !(bytes[i + ib.len()].is_ascii_alphanumeric() || bytes[i + ib.len()] == b'_');
            if left_ok && right_ok {
                out.push_str(replacement);
                i += ib.len();
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn simplify_small_literals<F>(src: &str, oracle: &mut F) -> String
where
    F: FnMut(&str) -> bool,
{
    let mut best = src.to_string();
    // Try replacing multi-digit integer literals with small canonical values (1, 3, 5).
    let bytes = best.as_bytes().to_vec();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i - start >= 2 && (i == bytes.len() || !bytes[i].is_ascii_alphabetic()) {
                for small in ["1", "3"] {
                    let mut cand = String::with_capacity(best.len());
                    cand.push_str(&best[..start]);
                    cand.push_str(small);
                    cand.push_str(&best[i..]);
                    if cand != best && oracle(&cand) {
                        best = cand;
                        return best;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    best
}

/// Evaluate a single `.vuro` program via `RefEval` vs a REAL deliberately mutated C11 build
/// (mutating bitwise XOR `^` -> bitwise OR `|` in emitted ISO C11, compiled out-of-process
/// with `cc` and executed as native machine code).
fn eval_with_injected_c11_xor_bug(src: &str, tmp_dir: &Path) -> Option<(i64, i64)> {
    let hir = compile_source(src).ok()?;
    let report = check_module(&hir);
    if !report.is_ok() {
        return None;
    }
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    let Value::I64(ref_val) = ev.call("entry", vec![]).ok()?.value else {
        return None;
    };
    let c_art = emit_c11(&hir, Some(&report)).ok()?;
    // Inject deliberate backend compiler bug into emitted ISO C11: corrupt `^` to `|`!
    let mutated_c = c_art.source.replace(" ^ ", " | ");
    let full_c = format!(
        "{}\nint main(void) {{\n    printf(\"%lld\\n\", (long long)vf_entry());\n    return 0;\n}}\n",
        mutated_c
    );
    let seq = SHRINK_SEQ.fetch_add(1, Ordering::Relaxed);
    let bin = tmp_dir.join(format!("shrink_probe_{seq}"));
    compile_c11_executable(&full_c, &bin, C11BuildProfile::DevO0).ok()?;
    let out = Command::new(&bin).output().ok()?;
    let _ = fs::remove_file(&bin);
    let _ = fs::remove_file(bin.with_extension("c"));
    if !out.status.success() {
        return None;
    }
    let c11_val = String::from_utf8_lossy(&out.stdout).trim().parse::<i64>().ok()?;
    Some((ref_val, c11_val))
}

/// Live end-to-end Delta Shrinker self-test:
/// Generates a 22-statement `.vuro` program, runs it against the real injected C11 `^ -> |`
/// out-of-process compiler bug, shrinks it down to `<= 5` non-empty lines, and verifies the
/// minimized reproducer still triggers the exact mismatch out-of-process!
pub fn run_shrinker_self_test(counterexample_dir: Option<&Path>) -> ShrinkSelfTestReport {
    let initial_src = r#"module shrink::selftest;
fn decoy_mix(x: i32, y: i32) -> i32 effect(pure) {
    let t1 = x * 7 + y;
    let t2 = t1 - 13;
    return t2 + x;
}
fn entry() -> i64 effect(pure) {
    let mut d0 = 11;
    let mut d1 = 23;
    let mut d2 = 37;
    let mut d3 = 41;
    let mut d4 = 53;
    d0 = decoy_mix(d0, d1);
    d1 = d1 + d2;
    d2 = d2 * 3 - d0;
    d3 = d3 + d4;
    d4 = decoy_mix(d3, d2);
    for i in 0u32..4u32 {
        d0 = d0 + i32(i);
        d1 = d1 + 2;
        d2 = d2 - 1;
    }
    if d0 > 0 {
        d3 = d3 + 5;
        d4 = d4 - 3;
    }
    let a = 12345;
    let b = 6789;
    let mut d5 = d0 + d1;
    let mut d6 = d2 + d3;
    let mut d7 = d4 + d5 + d6;
    d7 = d7 + 9;
    let trigger = a ^ b;
    return i64(trigger);
}
"#;

    let tmp_dir = std::env::temp_dir().join(format!(
        "vuro_mig011_shrink_{}_{}",
        std::process::id(),
        SHRINK_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::create_dir_all(&tmp_dir);

    let res = shrink_program(initial_src, |cand| {
        matches!(eval_with_injected_c11_xor_bug(cand, &tmp_dir), Some((rv, cv)) if rv != cv)
    });

    let verified = eval_with_injected_c11_xor_bug(&res.shrunk_source, &tmp_dir);
    let _ = fs::remove_dir_all(&tmp_dir);

    let (ref_val, buggy_c11_val) = verified.unwrap_or((0, 0));
    let mismatch_confirmed = matches!(verified, Some((rv, cv)) if rv != cv);
    let passed = res.reproduced_initially
        && res.initial_stmts >= 20
        && res.shrunk_lines <= 5
        && mismatch_confirmed;

    let mut saved_path: Option<String> = None;
    if let Some(dir) = counterexample_dir {
        if fs::create_dir_all(dir).is_ok() {
            let p: PathBuf = dir.join("selftest_shrunk_reproducer.vuro");
            if fs::write(&p, &res.shrunk_source).is_ok() {
                saved_path = Some(p.display().to_string());
            }
        }
    }

    ShrinkSelfTestReport {
        passed,
        initial_lines: res.initial_lines,
        initial_stmts: res.initial_stmts,
        shrunk_lines: res.shrunk_lines,
        shrunk_stmts: res.shrunk_stmts,
        oracle_calls: res.oracle_calls,
        ref_val,
        buggy_c11_val,
        saved_path,
        shrunk_source: res.shrunk_source,
    }
}
