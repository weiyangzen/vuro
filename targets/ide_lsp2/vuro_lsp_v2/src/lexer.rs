// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Fast, lossless, panic-free Vuro v1.6 + v2.0 lexer with exact byte & 0-based LSP coordinates.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokKind {
    Ident, Keyword, PrimType, ContainerType, Number, StringLit, Comment, DocComment,
    At, ColonColon, Arrow, DotDot, Punct, Operator, Unknown,
}

#[derive(Debug, Clone)]
pub struct LexToken {
    pub kind: TokKind,
    pub text: String,
    pub start: usize,
    pub end: usize,
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
}

pub const VURO_KEYWORDS: &[&str] = &[
    "module", "use", "pub", "mod", "struct", "enum", "trait", "impl", "where", "type",
    "fn", "async", "await", "scope", "extern", "host", "webidl", "wit", "as",
    "let", "mut", "inout", "if", "else", "for", "in", "while", "match", "return",
    "lease", "effect", "pure", "io", "noalloc", "pre", "post", "signal", "derived",
    "true", "false", "some", "none", "ok", "err", "self", "Self",
];

pub const VURO_PRIMS: &[&str] = &[
    "u8", "i8", "u16", "i16", "u32", "i32", "u64", "i64",
    "f16", "f32", "f64", "u8_clamped", "bool", "str", "void",
];

pub const VURO_CONTAINERS: &[&str] = &[
    "Table", "Pool", "Handle", "Slice", "SharedSlice", "Buffer", "Option", "Result", "Arena",
];

pub fn is_keyword(s: &str) -> bool { VURO_KEYWORDS.contains(&s) }
pub fn is_prim_type(s: &str) -> bool { VURO_PRIMS.contains(&s) }
pub fn is_container_type(s: &str) -> bool { VURO_CONTAINERS.contains(&s) }

pub fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return false; };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !is_keyword(s) && !is_prim_type(s)
}

pub fn compute_line_offsets(src: &str) -> Vec<usize> {
    let mut offs = vec![0usize];
    for (i, b) in src.bytes().enumerate() { if b == b'\n' { offs.push(i + 1); } }
    offs
}

pub fn line_col_to_offset(src: &str, line_offsets: &[usize], line: u32, col: u32) -> usize {
    let li = (line as usize).min(line_offsets.len().saturating_sub(1));
    let start = line_offsets.get(li).copied().unwrap_or(0).min(src.len());
    let end = line_offsets.get(li + 1).copied().unwrap_or(src.len()).min(src.len());
    let line_str = &src[clamp_cb(src, start)..clamp_cb(src, end)];
    let mut byte_off = start;
    for (seen, ch) in line_str.chars().enumerate() {
        if seen == col as usize || ch == '\n' || ch == '\r' { break; }
        byte_off += ch.len_utf8();
    }
    byte_off.min(src.len())
}

fn clamp_cb(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) { idx -= 1; }
    idx
}

pub fn lex_vuro(src: &str) -> Vec<LexToken> {
    let bytes = src.as_bytes();
    let (mut i, mut line, mut col) = (0usize, 0u32, 0u32);
    let mut out = Vec::with_capacity(src.len() / 4);

    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') { i += 1; col += 1; continue; }
        if b == b'\n' { i += 1; line += 1; col = 0; continue; }
        let (start, sl, sc) = (i, line, col);

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let is_doc = i + 2 < bytes.len() && matches!(bytes[i + 2], b'/' | b'!');
            while i < bytes.len() && bytes[i] != b'\n' {
                let ch = src[i..].chars().next().unwrap_or(' ');
                i += ch.len_utf8(); col += 1;
            }
            out.push(LexToken { kind: if is_doc { TokKind::DocComment } else { TokKind::Comment }, text: src[start..i].into(), start, end: i, line: sl, col: sc, end_line: line, end_col: col });
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2; col += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' { depth += 1; i += 2; col += 2; }
                else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' { depth -= 1; i += 2; col += 2; }
                else if bytes[i] == b'\n' { i += 1; line += 1; col = 0; }
                else { let ch = src[i..].chars().next().unwrap_or(' '); i += ch.len_utf8(); col += 1; }
            }
            out.push(LexToken { kind: TokKind::Comment, text: src[start..i].into(), start, end: i, line: sl, col: sc, end_line: line, end_col: col });
            continue;
        }

        if b == b'"' {
            i += 1; col += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1; col += 1;
                    if bytes[i] == b'\n' { i += 1; line += 1; col = 0; }
                    else { let ch = src[i..].chars().next().unwrap_or(' '); i += ch.len_utf8(); col += 1; }
                    continue;
                }
                if bytes[i] == b'"' { i += 1; col += 1; break; }
                if bytes[i] == b'\n' { i += 1; line += 1; col = 0; }
                else { let ch = src[i..].chars().next().unwrap_or(' '); i += ch.len_utf8(); col += 1; }
            }
            out.push(LexToken { kind: TokKind::StringLit, text: src[start..i].into(), start, end: i, line: sl, col: sc, end_line: line, end_col: col });
            continue;
        }

        if b.is_ascii_alphabetic() || b == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; col += 1; }
            let text = &src[start..i];
            let kind = if is_keyword(text) { TokKind::Keyword }
                else if is_prim_type(text) { TokKind::PrimType }
                else if is_container_type(text) { TokKind::ContainerType }
                else { TokKind::Ident };
            out.push(LexToken { kind, text: text.into(), start, end: i, line: sl, col: sc, end_line: line, end_col: col });
            continue;
        }

        if b.is_ascii_digit() {
            if b == b'0' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B') {
                i += 2; col += 2;
                while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') { i += 1; col += 1; }
            } else {
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') { i += 1; col += 1; }
                if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    i += 1; col += 1;
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') { i += 1; col += 1; }
                }
                if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                    i += 1; col += 1;
                    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') { i += 1; col += 1; }
                    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') { i += 1; col += 1; }
                }
            }
            if i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; col += 1; }
            }
            out.push(LexToken { kind: TokKind::Number, text: src[start..i].into(), start, end: i, line: sl, col: sc, end_line: line, end_col: col });
            continue;
        }

        let next = if i + 1 < bytes.len() { bytes[i + 1] } else { 0 };
        let two = match (b, next) {
            (b':', b':') => Some(TokKind::ColonColon), (b'-', b'>') => Some(TokKind::Arrow),
            (b'.', b'.') => Some(TokKind::DotDot),
            (b'=', b'=') | (b'!', b'=') | (b'<', b'=') | (b'>', b'=') | (b'&', b'&') | (b'|', b'|')
            | (b'<', b'<') | (b'>', b'>') | (b'+', b'=') | (b'-', b'=') | (b'*', b'=') | (b'/', b'=') => Some(TokKind::Operator),
            _ => None,
        };
        if let Some(kind) = two {
            i += 2; col += 2;
            out.push(LexToken { kind, text: src[start..i].into(), start, end: i, line: sl, col: sc, end_line: line, end_col: col });
            continue;
        }

        let ch = src[i..].chars().next().unwrap_or('?');
        i += ch.len_utf8(); col += 1;
        let kind = match ch {
            '@' => TokKind::At,
            '(' | ')' | '{' | '}' | '[' | ']' | ',' | ';' | ':' | '.' => TokKind::Punct,
            '+' | '-' | '*' | '/' | '%' | '=' | '!' | '<' | '>' | '&' | '|' | '^' | '~' | '?' => TokKind::Operator,
            _ => TokKind::Unknown,
        };
        out.push(LexToken { kind, text: ch.to_string(), start, end: i, line: sl, col: sc, end_line: line, end_col: col });
    }
    out
}
