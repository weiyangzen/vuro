// SPDX-License-Identifier: Apache-2.0
//! High-Throughput `10,000,000+` (`10M`) Structure-Aware Multi-Target Fuzzer (Ring-0).
//!
//! Exercises 5 real parser/verifier/sanitizer attack surfaces in parallel using libFuzzer-style
//! byte & dictionary mutation operators under `catch_unwind`:
//!   1. `vuro_v15_unified::lex` (Vuro v1.5 lexer)
//!   2. `vuro_v15_unified::parse` (+ `check_and_lower` & `check_module` on parse-valid mutants)
//!   3. `vuro_v15_codegen::unpack_and_verify_vrb2` (VRB2 binary envelope & SHA-256 verifier)
//!   4. `scan_rfc5322_mime` (zero-panic RFC-5322 / MIME header & multipart boundary byte scanner)
//!   5. `sanitize_html_bytes` (zero-panic HTML sanitizer enforcing XSS/script/event-attr stripping)

use std::collections::HashSet;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

use linear_contract_checker::check_module;
use vuro_v15_codegen::{compile_to_wasm, unpack_and_verify_vrb2, WasmEmitOptions};
use vuro_v15_unified::{check_and_lower, lex, parse, Diagnostic};

use crate::gen::Rng;

#[derive(Debug, Clone, Default)]
pub struct FuzzTargetStats {
    pub executions: u64,
    pub ok_outcomes: u64,
    pub err_outcomes: u64,
    pub panics: u64,
    pub unique_signatures: usize,
}

#[derive(Debug, Clone)]
pub struct FuzzCampaignReport {
    pub total_executions: u64,
    pub total_panics: u64,
    pub elapsed_secs: f64,
    pub execs_per_sec: f64,
    pub lexer: FuzzTargetStats,
    pub parser: FuzzTargetStats,
    pub vrb2: FuzzTargetStats,
    pub mime: FuzzTargetStats,
    pub html: FuzzTargetStats,
    pub html_invariant_violations: u64,
}

// ---------------------------------------------------------------------------
// Real Zero-Panic RFC-5322 / MIME Header & Multipart Boundary Byte Scanner
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MimeScanResult {
    pub header_count: u32,
    pub folded_lines: u32,
    pub body_offset: u32,
    pub has_content_type: bool,
    pub boundary_markers: u32,
    pub malformed_lines: u32,
    pub checksum: u32,
}

/// Zero-allocation, zero-panic RFC-5322 / MIME byte scanner.
pub fn scan_rfc5322_mime(input: &[u8]) -> MimeScanResult {
    let mut res = MimeScanResult {
        body_offset: input.len() as u32,
        ..MimeScanResult::default()
    };
    let mut h: u32 = 2166136261;
    let mut i = 0usize;
    let n = input.len();
    let mut in_headers = true;
    let mut line_start = 0usize;
    let mut line_colon = false;

    while i < n {
        let b = input[i];
        h = (h ^ b as u32).wrapping_mul(16777619);

        if in_headers {
            if b == b':' {
                line_colon = true;
            }
            let is_crlf = b == b'\r' && i + 1 < n && input[i + 1] == b'\n';
            let is_lf = b == b'\n';
            if is_crlf || is_lf {
                let line = &input[line_start..i];
                let step = if is_crlf { 2 } else { 1 };
                if line.is_empty() {
                    in_headers = false;
                    res.body_offset = (i + step) as u32;
                } else if line[0] == b' ' || line[0] == b'\t' {
                    res.folded_lines = res.folded_lines.wrapping_add(1);
                } else if line_colon {
                    res.header_count = res.header_count.wrapping_add(1);
                    if line.len() >= 13 && line[..13].eq_ignore_ascii_case(b"content-type:") {
                        res.has_content_type = true;
                    }
                } else {
                    res.malformed_lines = res.malformed_lines.wrapping_add(1);
                }
                i += step;
                line_start = i;
                line_colon = false;
                continue;
            }
        } else if b == b'-' && i + 1 < n && input[i + 1] == b'-' {
            if i == res.body_offset as usize || (i > 0 && input[i - 1] == b'\n') {
                res.boundary_markers = res.boundary_markers.wrapping_add(1);
            }
        }
        i += 1;
    }
    if in_headers && line_start < n {
        if line_colon {
            res.header_count = res.header_count.wrapping_add(1);
        } else {
            res.malformed_lines = res.malformed_lines.wrapping_add(1);
        }
    }
    res.checksum = h;
    res
}

// ---------------------------------------------------------------------------
// Real Zero-Panic HTML Sanitizer State Machine (Strict Allowlist)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HtmlSanitizeStats {
    pub tags_kept: u32,
    pub tags_stripped: u32,
    pub attrs_stripped: u32,
    pub uris_blocked: u32,
}

const ALLOWED_TAGS: &[&[u8]] = &[
    b"p", b"b", b"i", b"u", b"em", b"strong", b"br", b"div", b"span", b"ul", b"ol", b"li", b"a",
    b"code", b"pre", b"blockquote", b"h1", b"h2", b"h3",
];

const DROP_BODY_TAGS: &[&[u8]] = &[b"script", b"style", b"iframe", b"object", b"embed", b"svg"];

fn is_ascii_eq_any(word: &[u8], list: &[&[u8]]) -> bool {
    list.iter().any(|&cand| word.eq_ignore_ascii_case(cand))
}

fn contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

fn is_safe_href(val: &[u8]) -> bool {
    let mut start = 0usize;
    let mut end = val.len();
    while start < end && val[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && val[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let s = &val[start..end];
    if s.is_empty() || s.len() > 2048 {
        return false;
    }
    // Reject any embedded whitespace/controls/quotes/angle brackets (prevents attribute smuggling).
    if s.iter().any(|&b| b <= 0x20 || b >= 0x7F || matches!(b, b'"' | b'\'' | b'<' | b'>')) {
        return false;
    }
    if contains_ci(s, b"javascript:") || contains_ci(s, b"vbscript:") || contains_ci(s, b"data:") {
        return false;
    }
    (s.len() >= 8 && s[..8].eq_ignore_ascii_case(b"https://"))
        || (s.len() >= 7 && s[..7].eq_ignore_ascii_case(b"http://"))
        || (s.len() >= 7 && s[..7].eq_ignore_ascii_case(b"mailto:"))
        || s.starts_with(b"/")
        || s.starts_with(b"#")
}

/// Strictly allowlist-sanitize raw HTML bytes into `out` (zero panics, strips `<script>`,
/// `<iframe>`, `on*=` handlers, and `javascript:`/`vbscript:`/`data:` URIs).
pub fn sanitize_html_bytes(input: &[u8], out: &mut Vec<u8>) -> HtmlSanitizeStats {
    out.clear();
    let mut stats = HtmlSanitizeStats::default();
    let n = input.len();
    let mut i = 0usize;
    let mut drop_until: Option<&'static [u8]> = None;

    while i < n {
        if input[i] != b'<' {
            if drop_until.is_none() {
                match input[i] {
                    b'>' => out.extend_from_slice(b"&gt;"),
                    0 => {}
                    b => out.push(b),
                }
            }
            i += 1;
            continue;
        }

        // Comment `<!-- ... -->`
        if i + 4 <= n && &input[i..i + 4] == b"<!--" {
            let mut j = i + 4;
            while j + 3 <= n && &input[j..j + 3] != b"-->" {
                j += 1;
            }
            i = if j + 3 <= n { j + 3 } else { n };
            stats.tags_stripped += 1;
            continue;
        }

        // Find matching `>` (respecting quotes)
        let mut j = i + 1;
        let mut quote: u8 = 0;
        while j < n {
            let c = input[j];
            if quote != 0 {
                if c == quote {
                    quote = 0;
                }
            } else if c == b'"' || c == b'\'' {
                quote = c;
            } else if c == b'>' {
                break;
            }
            j += 1;
        }
        if j >= n {
            // Unclosed `<`: escape as `&lt;` if not dropping.
            if drop_until.is_none() {
                out.extend_from_slice(b"&lt;");
            }
            i += 1;
            continue;
        }

        let inner = &input[(i + 1)..j];
        i = j + 1;

        let mut p = 0usize;
        while p < inner.len() && inner[p].is_ascii_whitespace() {
            p += 1;
        }
        let closing = p < inner.len() && inner[p] == b'/';
        if closing {
            p += 1;
        }
        let name_start = p;
        while p < inner.len() && (inner[p].is_ascii_alphanumeric() || inner[p] == b'-') {
            p += 1;
        }
        let tag_name = &inner[name_start..p];

        if let Some(target) = drop_until {
            if closing && tag_name.eq_ignore_ascii_case(target) {
                drop_until = None;
            }
            stats.tags_stripped += 1;
            continue;
        }

        if !closing {
            if let Some(&drop_tag) = DROP_BODY_TAGS.iter().find(|&&t| tag_name.eq_ignore_ascii_case(t)) {
                drop_until = Some(drop_tag);
                stats.tags_stripped += 1;
                continue;
            }
        }

        if !is_ascii_eq_any(tag_name, ALLOWED_TAGS) {
            stats.tags_stripped += 1;
            continue;
        }

        // Emit clean canonical tag (`<a>` allows only validated `href="..."`).
        out.push(b'<');
        if closing {
            out.push(b'/');
        }
        for &b in tag_name {
            out.push(b.to_ascii_lowercase());
        }

        if !closing && p < inner.len() {
            let rest = &inner[p..];
            let mut k = 0usize;
            while k < rest.len() {
                while k < rest.len() && (rest[k].is_ascii_whitespace() || rest[k] == b'/') {
                    k += 1;
                }
                let astart = k;
                while k < rest.len() && !rest[k].is_ascii_whitespace() && rest[k] != b'=' && rest[k] != b'/' {
                    k += 1;
                }
                let aname = &rest[astart..k];
                while k < rest.len() && rest[k].is_ascii_whitespace() {
                    k += 1;
                }
                let aval: &[u8] = if k < rest.len() && rest[k] == b'=' {
                    k += 1;
                    while k < rest.len() && rest[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if k < rest.len() && (rest[k] == b'"' || rest[k] == b'\'') {
                        let q = rest[k];
                        k += 1;
                        let vs = k;
                        while k < rest.len() && rest[k] != q {
                            k += 1;
                        }
                        let v = &rest[vs..k];
                        if k < rest.len() {
                            k += 1;
                        }
                        v
                    } else {
                        let vs = k;
                        while k < rest.len() && !rest[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        &rest[vs..k]
                    }
                } else {
                    b""
                };

                if !aname.is_empty() {
                    if tag_name.eq_ignore_ascii_case(b"a") && aname.eq_ignore_ascii_case(b"href") {
                        if is_safe_href(aval) {
                            let trimmed = aval.trim_ascii();
                            out.extend_from_slice(b" href=\"");
                            out.extend_from_slice(trimmed);
                            out.push(b'"');
                        } else {
                            stats.uris_blocked += 1;
                        }
                    } else {
                        stats.attrs_stripped += 1;
                    }
                }
            }
        }
        out.push(b'>');
        stats.tags_kept += 1;
    }
    stats
}

/// Check that sanitized HTML output contains zero dangerous tags, non-allowlisted tags,
/// event handler attributes (`on*=`), or dangerous URI schemes inside any emitted HTML tag.
pub fn html_output_is_safe(sanitized: &[u8]) -> bool {
    if contains_ci(sanitized, b"<script")
        || contains_ci(sanitized, b"<iframe")
        || contains_ci(sanitized, b"<object")
        || contains_ci(sanitized, b"<embed")
        || contains_ci(sanitized, b"<svg")
        || contains_ci(sanitized, b"<style")
    {
        return false;
    }
    let mut i = 0usize;
    while i < sanitized.len() {
        if sanitized[i] == b'<' {
            let Some(rel_end) = sanitized[(i + 1)..].iter().position(|&b| b == b'>') else {
                return false; // unescaped `<`
            };
            let tag = &sanitized[(i + 1)..(i + 1 + rel_end)];
            let name_start = usize::from(tag.first() == Some(&b'/'));
            let mut p = name_start;
            while p < tag.len() && !tag[p].is_ascii_whitespace() {
                p += 1;
            }
            let name = &tag[name_start..p];
            if !is_ascii_eq_any(name, ALLOWED_TAGS) {
                return false;
            }
            let attrs = &tag[p..];
            if contains_ci(attrs, b"javascript:")
                || contains_ci(attrs, b"vbscript:")
                || contains_ci(attrs, b"data:")
                || contains_ci(attrs, b" on")
            {
                return false;
            }
            i = i + 1 + rel_end + 1;
        } else {
            i += 1;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Structure-Aware Mutator + Corpus Seeds
// ---------------------------------------------------------------------------

const VURO_SEEDS: &[&[u8]] = &[
    b"module a; fn f(x: i32) -> i32 effect(pure) { return x + 1; }",
    b"struct V { x: f32, y: f32 } fn g(inout t: Table<V>) -> f32 effect(pure) { for i in 0..t.len() { t.x[i] += 1.0; } return reduce_sum(t.x); }",
    b"enum E { A(i32), B } fn m(e: E) -> i32 effect(pure) { return match e { E::A(v) => v, E::B => 0 }; }",
    b"@shader(workgroup = 64) fn k(xs: Slice<i32>) -> i32 effect(pure) { return reduce_max(xs); }",
    b"fn p(buf: Buffer<u8>) -> u32 effect(pure) pre(buf.len() > 0u32) { lease(buf) { return u32(buf[0]); } }",
    b"fn c(x: i32) -> i32 effect(pure) { let mut s = Slice::<i32>::new(2); return s.map(|v| v + x).reduce(0, |a, b| a + b); }",
    b"/* nested /* comment */ */ fn u() -> u8 effect(pure) { return 0xFFu8 ^ b'\\r' ^ 0b1010u8; }",
    b"extern \"c\" fn ext(x: i32) -> void effect(io); @verify(tv) @export(napi) fn n(x: i32) -> i32 effect(pure) { return ~x; }",
];

const VURO_DICT: &[&[u8]] = &[
    b"module ", b"struct ", b"enum ", b"fn ", b"let mut ", b"inout ", b"effect(pure)", b"effect(io)",
    b"pre(", b"lease(", b"@shader(workgroup = 64)", b"@export(napi)", b"@verify(tv)", b"Table<",
    b"Slice<", b"Buffer<u8>", b"Pool<", b"SharedSlice<", b"match ", b"reduce_sum(", b"reduce_max(",
    b"for i in 0..", b"while ", b"return ", b"::", b"=>", b"->", b"/*", b"*/", b"0xFFu8", b"b'\\n'",
];

const MIME_SEEDS: &[&[u8]] = &[
    b"From: alice@example.com\r\nTo: bob@example.com\r\nSubject: Hello\r\n\r\nBody text",
    b"Content-Type: multipart/mixed; boundary=abc\r\n folded: yes\r\n\r\n--abc\r\nPart 1\r\n--abc--\r\n",
    b"X-No-Newline: value",
    b"\r\n\r\nEmpty headers",
    b"MalformedLineWithoutColon\nAnother: ok\n\n--bound\n",
];

const MIME_DICT: &[&[u8]] = &[
    b"\r\n", b"\n", b": ", b"Content-Type:", b"multipart/", b"\r\n\r\n", b"--boundary\r\n", b"  folded",
];

const HTML_SEEDS: &[&[u8]] = &[
    b"<p>Hello <b>world</b></p>",
    b"<script>alert(1)</script><p>safe</p>",
    b"<a href=\"https://example.com\" onclick=\"evil()\">link</a>",
    b"<a href=\"javascript:alert(1)\">bad</a><iframe src=\"x\">y</iframe>",
    b"<!-- comment --><div onmouseover=alert(1)>hi</div><img src=x onerror=alert(1)>",
    b"<ScRiPt>bad</sCrIpT><SVG onload=alert(1)><a href=\"  JaVaScRiPt:x\">z</a>",
];

const HTML_DICT: &[&[u8]] = &[
    b"<script>", b"</script>", b"<iframe", b"javascript:", b"onerror=", b"onload=", b"<!--", b"-->",
    b"<a href=\"", b"https://a.b", b"\">", b"</a>", b"<p>", b"</p>", b"<svg ",
];

const INTERESTING_U8: &[u8] = &[0, 1, 2, 7, 8, 10, 13, 32, 34, 39, 47, 58, 60, 62, 127, 128, 254, 255];

fn mutate_bytes(buf: &mut Vec<u8>, seeds: &[&[u8]], dict: &[&[u8]], rng: &mut Rng, max_len: usize) {
    let steps = rng.range_usize(1, 5);
    for _ in 0..steps {
        match rng.range_usize(0, 9) {
            0 if !buf.is_empty() => {
                // Single bit flip
                let idx = rng.range_usize(0, buf.len());
                buf[idx] ^= 1u8 << (rng.next_u64() & 7);
            }
            1 if !buf.is_empty() => {
                // Byte overwrite with interesting boundary byte
                let idx = rng.range_usize(0, buf.len());
                buf[idx] = *rng.choose(INTERESTING_U8);
            }
            2 if !buf.is_empty() => {
                // Small arithmetic delta (+/- 1..35)
                let idx = rng.range_usize(0, buf.len());
                let delta = rng.range_u32(1, 35) as u8;
                buf[idx] = if rng.coin() { buf[idx].wrapping_add(delta) } else { buf[idx].wrapping_sub(delta) };
            }
            3 if buf.len() >= 4 => {
                // Inject interesting 32-bit LE integer (great for VRB2 lengths!)
                let idx = rng.range_usize(0, buf.len() - 3);
                let vals: [u32; 6] = [0, 1, 56, 0xFFFF, 0x7FFF_FFFF, u32::MAX];
                let v = *rng.choose(&vals);
                buf[idx..idx + 4].copy_from_slice(&v.to_le_bytes());
            }
            4 if buf.len() > 2 => {
                // Block delete
                let a = rng.range_usize(0, buf.len());
                let del = rng.range_usize(1, (buf.len() - a).min(16) + 1);
                buf.drain(a..(a + del));
            }
            5 if !buf.is_empty() && buf.len() < max_len => {
                // Block duplicate
                let a = rng.range_usize(0, buf.len());
                let len = rng.range_usize(1, (buf.len() - a).min(16) + 1);
                let copy: Vec<u8> = buf[a..(a + len)].to_vec();
                let pos = rng.range_usize(0, buf.len() + 1);
                let avail = max_len.saturating_sub(buf.len());
                let take = copy.len().min(avail);
                buf.splice(pos..pos, copy[..take].iter().copied());
            }
            6 if !dict.is_empty() && buf.len() < max_len => {
                // Dictionary token splice
                let tok = *rng.choose(dict);
                let pos = rng.range_usize(0, buf.len() + 1);
                let take = tok.len().min(max_len.saturating_sub(buf.len()));
                buf.splice(pos..pos, tok[..take].iter().copied());
            }
            7 if seeds.len() > 1 => {
                // Crossover with another corpus seed
                let other = *rng.choose(seeds);
                let cut1 = rng.range_usize(0, buf.len() + 1);
                let cut2 = rng.range_usize(0, other.len() + 1);
                buf.truncate(cut1);
                let take = (other.len() - cut2).min(max_len.saturating_sub(buf.len()));
                buf.extend_from_slice(&other[cut2..(cut2 + take)]);
            }
            _ => {
                // Truncate tail (tests EOF handling)
                if !buf.is_empty() {
                    let new_len = rng.range_usize(0, buf.len());
                    buf.truncate(new_len);
                }
            }
        }
    }
}

fn build_vrb2_seeds() -> Vec<Vec<u8>> {
    let progs = [
        "module s1; fn f(x: i32) -> i32 effect(pure) { return x + 1; }",
        "module s2; @shader(workgroup = 64) fn k(xs: Slice<i32>) -> i32 effect(pure) { return reduce_sum(xs); }",
    ];
    let mut seeds: Vec<Vec<u8>> = progs
        .iter()
        .filter_map(|p| compile_to_wasm(p, &WasmEmitOptions::default()).ok().map(|w| w.vrb2))
        .collect();
    // Add adversarial legacy VMOD and minimal/truncated envelopes.
    seeds.push(b"VMOD\x01\x00\x00\x00deadbeef".to_vec());
    seeds.push(b"VRB2\x02\x00\x01\x00".to_vec());
    seeds.push(vec![0u8; 64]);
    seeds
}

/// Run `total_iters` (`>= 10,000,000`) real mutated fuzz executions across all 5 surfaces in parallel.
pub fn run_fuzz_campaign(total_iters: u64, base_seed: u64, threads: usize) -> FuzzCampaignReport {
    let t0 = Instant::now();
    let workers = threads.max(1).min(32);
    let vrb2_owned = build_vrb2_seeds();
    let vrb2_slices: Vec<&[u8]> = vrb2_owned.iter().map(Vec::as_slice).collect();
    let vrb2_dict: &[&[u8]] = &[b"VRB2", b"VMOD", b"\0asm\x01\x00\x00\x00", b"\"schema\":\"vrb2.v15\""];

    let mut per_worker = vec![total_iters / workers as u64; workers];
    for slot in per_worker.iter_mut().take((total_iters % workers as u64) as usize) {
        *slot += 1;
    }

    #[derive(Default)]
    struct WorkerAcc {
        lex: (u64, u64, u64, u64, HashSet<u64>),
        parse: (u64, u64, u64, u64, HashSet<u64>),
        vrb2: (u64, u64, u64, u64, HashSet<u64>),
        mime: (u64, u64, u64, u64, HashSet<u64>),
        html: (u64, u64, u64, u64, HashSet<u64>),
        html_violations: u64,
    }

    let results: Vec<WorkerAcc> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for (tid, &iters) in per_worker.iter().enumerate() {
            let vrb2_ref = &vrb2_slices;
            handles.push(scope.spawn(move || {
                let mut acc = WorkerAcc::default();
                let mut rng = Rng::seeded(base_seed ^ 0xF022_CAFE, tid as u64 + 1);
                let mut buf = Vec::with_capacity(256);
                let mut html_out = Vec::with_capacity(256);
                let mut utf8_buf = String::with_capacity(256);

                for iter in 0..iters {
                    let bucket = (iter % 20) as u8;
                    buf.clear();
                    if bucket < 4 {
                        // Target 1 (20%): Vuro v1.5 Lexer
                        let seed = *rng.choose(VURO_SEEDS);
                        buf.extend_from_slice(seed);
                        mutate_bytes(&mut buf, VURO_SEEDS, VURO_DICT, &mut rng, 192);
                        utf8_buf.clear();
                        for &b in &buf {
                            utf8_buf.push(if b < 128 { b as char } else { char::from(b) });
                        }
                        acc.lex.0 += 1;
                        match catch_unwind(AssertUnwindSafe(|| lex(&utf8_buf))) {
                            Ok(Ok(toks)) => {
                                acc.lex.1 += 1;
                                if acc.lex.4.len() < 4096 {
                                    acc.lex.4.insert(toks.len() as u64);
                                }
                            }
                            Ok(Err(ds)) => {
                                acc.lex.2 += 1;
                                if acc.lex.4.len() < 4096 {
                                    acc.lex.4.insert(0x8000_0000 | ds.len() as u64);
                                }
                            }
                            Err(_) => acc.lex.3 += 1,
                        }
                    } else if bucket < 7 {
                        // Target 2 (15%): Vuro v1.5 Lexer + Parser (+ typeck/contract on valid AST)
                        let seed = *rng.choose(VURO_SEEDS);
                        buf.extend_from_slice(seed);
                        mutate_bytes(&mut buf, VURO_SEEDS, VURO_DICT, &mut rng, 192);
                        utf8_buf.clear();
                        for &b in &buf {
                            if b.is_ascii() {
                                utf8_buf.push(b as char);
                            }
                        }
                        acc.parse.0 += 1;
                        let run = catch_unwind(AssertUnwindSafe(|| {
                            let toks = lex(&utf8_buf)?;
                            let ast = parse(&toks)?;
                            if let Ok(hir) = check_and_lower(&ast) {
                                let _ = check_module(&hir);
                                Ok::<u64, Vec<Diagnostic>>(0x4000_0000 | hir.functions.len() as u64)
                            } else {
                                Ok(ast.items.len() as u64)
                            }
                        }));
                        match run {
                            Ok(Ok(sig)) => {
                                acc.parse.1 += 1;
                                if acc.parse.4.len() < 4096 {
                                    acc.parse.4.insert(sig);
                                }
                            }
                            Ok(Err(ds)) => {
                                acc.parse.2 += 1;
                                if acc.parse.4.len() < 4096 {
                                    acc.parse.4.insert(0x8000_0000 | ds.len() as u64);
                                }
                            }
                            Err(_) => acc.parse.3 += 1,
                        }
                    } else if bucket < 12 {
                        // Target 3 (25%): VRB2 Envelope Unpacker & SHA-256 Verifier
                        let seed = *rng.choose(vrb2_ref);
                        let take = seed.len().min(256);
                        buf.extend_from_slice(&seed[..take]);
                        if iter % 64 != 0 {
                            mutate_bytes(&mut buf, vrb2_ref, vrb2_dict, &mut rng, 256);
                        } else {
                            // Periodically test full uncorrupted real VRB2 envelope!
                            buf.clear();
                            buf.extend_from_slice(seed);
                        }
                        acc.vrb2.0 += 1;
                        match catch_unwind(AssertUnwindSafe(|| unpack_and_verify_vrb2(&buf))) {
                            Ok(Ok(v)) => {
                                acc.vrb2.1 += 1;
                                if acc.vrb2.4.len() < 4096 {
                                    acc.vrb2.4.insert(v.capability_mask);
                                }
                            }
                            Ok(Err(e)) => {
                                acc.vrb2.2 += 1;
                                if acc.vrb2.4.len() < 4096 {
                                    use vuro_v15_codegen::Vrb2Error;
                                    let code: u64 = match e {
                                        Vrb2Error::LegacyVmodRetired => 101,
                                        Vrb2Error::InvalidMagic(_) => 102,
                                        Vrb2Error::UnsupportedVersion(_) => 103,
                                        Vrb2Error::InvalidTargetIsa(_) => 104,
                                        Vrb2Error::MalformedEnvelope(_) => 105,
                                        Vrb2Error::IntegrityMismatch => 106,
                                        Vrb2Error::InvalidWasmPayload => 107,
                                        Vrb2Error::InvalidManifest(_) => 108,
                                    };
                                    acc.vrb2.4.insert(code);
                                }
                            }
                            Err(_) => acc.vrb2.3 += 1,
                        }
                    } else if bucket < 16 {
                        // Target 4 (20%): RFC-5322 / MIME Byte Scanner
                        let seed = *rng.choose(MIME_SEEDS);
                        buf.extend_from_slice(seed);
                        mutate_bytes(&mut buf, MIME_SEEDS, MIME_DICT, &mut rng, 256);
                        acc.mime.0 += 1;
                        match catch_unwind(AssertUnwindSafe(|| scan_rfc5322_mime(&buf))) {
                            Ok(r) => {
                                acc.mime.1 += 1;
                                if acc.mime.4.len() < 4096 {
                                    let sig = ((r.header_count as u64) << 16)
                                        | ((r.folded_lines as u64) << 8)
                                        | ((r.boundary_markers as u64) << 1)
                                        | (r.has_content_type as u64);
                                    acc.mime.4.insert(sig);
                                }
                            }
                            Err(_) => acc.mime.3 += 1,
                        }
                    } else {
                        // Target 5 (20%): HTML Sanitizer + Security Invariant Oracle
                        let seed = *rng.choose(HTML_SEEDS);
                        buf.extend_from_slice(seed);
                        mutate_bytes(&mut buf, HTML_SEEDS, HTML_DICT, &mut rng, 256);
                        acc.html.0 += 1;
                        match catch_unwind(AssertUnwindSafe(|| sanitize_html_bytes(&buf, &mut html_out))) {
                            Ok(st) => {
                                acc.html.1 += 1;
                                if !html_output_is_safe(&html_out) {
                                    acc.html_violations += 1;
                                }
                                if acc.html.4.len() < 4096 {
                                    let sig = ((st.tags_kept as u64) << 16)
                                        | ((st.tags_stripped as u64) << 8)
                                        | (st.uris_blocked as u64);
                                    acc.html.4.insert(sig);
                                }
                            }
                            Err(_) => acc.html.3 += 1,
                        }
                    }
                }
                acc
            }));
        }
        handles.into_iter().map(|h| h.join().expect("fuzz worker join")).collect()
    });

    fn merge(
        rows: impl Iterator<Item = (u64, u64, u64, u64, HashSet<u64>)>,
    ) -> FuzzTargetStats {
        let mut st = FuzzTargetStats::default();
        let mut sigs = HashSet::new();
        for (e, ok, err, p, set) in rows {
            st.executions += e;
            st.ok_outcomes += ok;
            st.err_outcomes += err;
            st.panics += p;
            sigs.extend(set);
        }
        st.unique_signatures = sigs.len();
        st
    }

    let mut html_violations = 0u64;
    let mut lv = Vec::new();
    let mut pv = Vec::new();
    let mut vv = Vec::new();
    let mut mv = Vec::new();
    let mut hv = Vec::new();
    for r in results {
        html_violations += r.html_violations;
        lv.push(r.lex);
        pv.push(r.parse);
        vv.push(r.vrb2);
        mv.push(r.mime);
        hv.push(r.html);
    }

    let lexer = merge(lv.into_iter());
    let parser = merge(pv.into_iter());
    let vrb2 = merge(vv.into_iter());
    let mime = merge(mv.into_iter());
    let html = merge(hv.into_iter());

    let total_executions = lexer.executions + parser.executions + vrb2.executions + mime.executions + html.executions;
    let total_panics = lexer.panics + parser.panics + vrb2.panics + mime.panics + html.panics;
    let elapsed_secs = t0.elapsed().as_secs_f64().max(1e-6);
    FuzzCampaignReport {
        total_executions,
        total_panics,
        elapsed_secs,
        execs_per_sec: total_executions as f64 / elapsed_secs,
        lexer,
        parser,
        vrb2,
        mime,
        html,
        html_invariant_violations: html_violations,
    }
}
