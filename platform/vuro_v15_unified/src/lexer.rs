// SPDX-License-Identifier: Apache-2.0
//! Ring-0 lexer for Vuro v1.5 with the exact 18-keyword surface.

use crate::diag::{Diagnostic, Span};

/// Exact 18 keywords of the unified Vuro v1.5 language core.
pub const KEYWORDS: [&str; 18] = [
    "module", "extern", "struct", "enum", "fn", "let", "mut", "inout", "if",
    "else", "for", "in", "while", "match", "return", "lease", "effect", "pre",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyword {
    Module, Extern, Struct, Enum, Fn, Let, Mut, Inout, If,
    Else, For, In, While, Match, Return, Lease, Effect, Pre,
}

impl Keyword {
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "module" => Some(Self::Module), "extern" => Some(Self::Extern),
            "struct" => Some(Self::Struct), "enum" => Some(Self::Enum),
            "fn" => Some(Self::Fn), "let" => Some(Self::Let),
            "mut" => Some(Self::Mut), "inout" => Some(Self::Inout),
            "if" => Some(Self::If), "else" => Some(Self::Else),
            "for" => Some(Self::For), "in" => Some(Self::In),
            "while" => Some(Self::While), "match" => Some(Self::Match),
            "return" => Some(Self::Return), "lease" => Some(Self::Lease),
            "effect" => Some(Self::Effect), "pre" => Some(Self::Pre),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Kw(Keyword), Ident(String),
    IntLit { value: u128, suffix: Option<String> },
    FloatLit { value: f64, suffix: Option<String> },
    BoolLit(bool), StrLit(String),
    At, Arrow, FatArrow, ColonColon, DotDotEq, DotDot,
    EqEq, BangEq, LtEq, GtEq, AndAnd, OrOr, Shl, Shr,
    PlusEq, MinusEq, StarEq, SlashEq, PercentEq,
    Plus, Minus, Star, Slash, Percent, Amp, Pipe, Caret, Bang, Tilde, Lt, Gt, Eq,
    LParen, RParen, LBrace, RBrace, LBracket, RBracket, Comma, Semi, Colon, Dot, Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token { pub kind: TokenKind, pub span: Span }

pub fn lex(src: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let (mut i, mut line, mut col) = (0usize, 1u32, 1u32);
    let (mut tokens, mut diags) = (Vec::new(), Vec::new());

    let adv = |i: &mut usize, line: &mut u32, col: &mut u32| -> u8 {
        let b = bytes[*i];
        *i += 1;
        if b == b'\n' { *line += 1; *col = 1; } else { *col += 1; }
        b
    };

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() { adv(&mut i, &mut line, &mut col); continue; }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            while i < len && bytes[i] != b'\n' { adv(&mut i, &mut line, &mut col); }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let (start, sl, sc) = (i, line, col);
            adv(&mut i, &mut line, &mut col); adv(&mut i, &mut line, &mut col);
            let mut depth = 1u32;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1; adv(&mut i, &mut line, &mut col); adv(&mut i, &mut line, &mut col);
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1; adv(&mut i, &mut line, &mut col); adv(&mut i, &mut line, &mut col);
                } else { adv(&mut i, &mut line, &mut col); }
            }
            if depth > 0 {
                diags.push(Diagnostic::new("E_LEX", "unterminated block comment", Span::new(start, i, sl, sc), Some("Close with `*/`".into())));
            }
            continue;
        }
        let (start, sl, sc) = (i, line, col);

        // Byte literal b'x'
        if b == b'b' && i + 1 < len && bytes[i + 1] == b'\'' {
            adv(&mut i, &mut line, &mut col); adv(&mut i, &mut line, &mut col);
            let val = if i < len && bytes[i] == b'\\' {
                adv(&mut i, &mut line, &mut col);
                if i >= len { 0 } else {
                    match adv(&mut i, &mut line, &mut col) {
                        b'n' => b'\n', b'r' => b'\r', b't' => b'\t', b'\\' => b'\\', b'\'' => b'\'', b'0' => 0, o => o,
                    }
                }
            } else if i < len { adv(&mut i, &mut line, &mut col) } else { 0 };
            if i < len && bytes[i] == b'\'' {
                adv(&mut i, &mut line, &mut col);
                tokens.push(Token { kind: TokenKind::IntLit { value: val as u128, suffix: Some("u8".into()) }, span: Span::new(start, i, sl, sc) });
            } else {
                diags.push(Diagnostic::new("E_LEX", "unterminated byte literal", Span::new(start, i, sl, sc), None));
            }
            continue;
        }

        // Identifiers & exact 18 keywords (+ bool literals)
        if b.is_ascii_alphabetic() || b == b'_' {
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { adv(&mut i, &mut line, &mut col); }
            let text = &src[start..i];
            let kind = match Keyword::from_str(text) {
                Some(kw) => TokenKind::Kw(kw),
                None if text == "true" => TokenKind::BoolLit(true),
                None if text == "false" => TokenKind::BoolLit(false),
                None => TokenKind::Ident(text.to_string()),
            };
            tokens.push(Token { kind, span: Span::new(start, i, sl, sc) });
            continue;
        }

        // Numeric literals (hex, bin, int, float with optional suffix)
        if b.is_ascii_digit() {
            if b == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B') {
                let radix = if matches!(bytes[i + 1], b'x' | b'X') { 16 } else { 2 };
                adv(&mut i, &mut line, &mut col); adv(&mut i, &mut line, &mut col);
                let ns = i;
                while i < len && (bytes[i] == b'_' || (radix == 16 && bytes[i].is_ascii_hexdigit()) || (radix == 2 && matches!(bytes[i], b'0' | b'1'))) {
                    adv(&mut i, &mut line, &mut col);
                }
                let digits: String = src[ns..i].chars().filter(|&c| c != '_').collect();
                let suffix = lex_num_suffix(src, bytes, &mut i, &mut col);
                match u128::from_str_radix(&digits, radix) {
                    Ok(value) => tokens.push(Token { kind: TokenKind::IntLit { value, suffix }, span: Span::new(start, i, sl, sc) }),
                    Err(_) => diags.push(Diagnostic::new("E_LEX", "invalid radix integer literal", Span::new(start, i, sl, sc), None)),
                }
                continue;
            }
            let mut is_float = false;
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') { adv(&mut i, &mut line, &mut col); }
            if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                is_float = true; adv(&mut i, &mut line, &mut col);
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') { adv(&mut i, &mut line, &mut col); }
            }
            if i < len && matches!(bytes[i], b'e' | b'E') {
                is_float = true; adv(&mut i, &mut line, &mut col);
                if i < len && matches!(bytes[i], b'+' | b'-') { adv(&mut i, &mut line, &mut col); }
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') { adv(&mut i, &mut line, &mut col); }
            }
            let ne = i;
            let suffix = lex_num_suffix(src, bytes, &mut i, &mut col);
            let cleaned: String = src[start..ne].chars().filter(|&c| c != '_').collect();
            if is_float || matches!(suffix.as_deref(), Some("f32") | Some("f64")) {
                match cleaned.parse::<f64>() {
                    Ok(value) => tokens.push(Token { kind: TokenKind::FloatLit { value, suffix }, span: Span::new(start, i, sl, sc) }),
                    Err(_) => diags.push(Diagnostic::new("E_LEX", "invalid float literal", Span::new(start, i, sl, sc), None)),
                }
            } else {
                match cleaned.parse::<u128>() {
                    Ok(value) => tokens.push(Token { kind: TokenKind::IntLit { value, suffix }, span: Span::new(start, i, sl, sc) }),
                    Err(_) => diags.push(Diagnostic::new("E_LEX", "invalid integer literal", Span::new(start, i, sl, sc), None)),
                }
            }
            continue;
        }

        // Validated UTF-8 string literal (VUR-Z-001)
        if b == b'"' {
            match crate::utf8_str::lex_utf8_string_literal(src, start, sl, sc) {
                Ok((s, next_i, end_line, end_col)) => {
                    i = next_i;
                    line = end_line;
                    col = end_col;
                    tokens.push(Token { kind: TokenKind::StrLit(s), span: Span::new(start, i, sl, sc) });
                }
                Err(d) => {
                    diags.push(d);
                    // Advance past closing quote or EOL to prevent infinite loop.
                    adv(&mut i, &mut line, &mut col);
                    while i < len && bytes[i] != b'"' && bytes[i] != b'\n' {
                        adv(&mut i, &mut line, &mut col);
                    }
                    if i < len && bytes[i] == b'"' {
                        adv(&mut i, &mut line, &mut col);
                    }
                }
            }
            continue;
        }

        let next = bytes.get(i + 1).copied();
        let next2 = bytes.get(i + 2).copied();
        let (kind, count) = match (b, next, next2) {
            (b'.', Some(b'.'), Some(b'=')) => (TokenKind::DotDotEq, 3),
            (b'.', Some(b'.'), _) => (TokenKind::DotDot, 2),
            (b'-', Some(b'>'), _) => (TokenKind::Arrow, 2), (b'=', Some(b'>'), _) => (TokenKind::FatArrow, 2),
            (b':', Some(b':'), _) => (TokenKind::ColonColon, 2), (b'=', Some(b'='), _) => (TokenKind::EqEq, 2),
            (b'!', Some(b'='), _) => (TokenKind::BangEq, 2), (b'<', Some(b'='), _) => (TokenKind::LtEq, 2),
            (b'>', Some(b'='), _) => (TokenKind::GtEq, 2), (b'&', Some(b'&'), _) => (TokenKind::AndAnd, 2),
            (b'|', Some(b'|'), _) => (TokenKind::OrOr, 2), (b'<', Some(b'<'), _) => (TokenKind::Shl, 2),
            (b'>', Some(b'>'), _) => (TokenKind::Shr, 2), (b'+', Some(b'='), _) => (TokenKind::PlusEq, 2),
            (b'-', Some(b'='), _) => (TokenKind::MinusEq, 2), (b'*', Some(b'='), _) => (TokenKind::StarEq, 2),
            (b'/', Some(b'='), _) => (TokenKind::SlashEq, 2), (b'%', Some(b'='), _) => (TokenKind::PercentEq, 2),
            (b'@', _, _) => (TokenKind::At, 1), (b'+', _, _) => (TokenKind::Plus, 1), (b'-', _, _) => (TokenKind::Minus, 1),
            (b'*', _, _) => (TokenKind::Star, 1), (b'/', _, _) => (TokenKind::Slash, 1), (b'%', _, _) => (TokenKind::Percent, 1),
            (b'&', _, _) => (TokenKind::Amp, 1), (b'|', _, _) => (TokenKind::Pipe, 1), (b'^', _, _) => (TokenKind::Caret, 1),
            (b'!', _, _) => (TokenKind::Bang, 1), (b'~', _, _) => (TokenKind::Tilde, 1), (b'<', _, _) => (TokenKind::Lt, 1),
            (b'>', _, _) => (TokenKind::Gt, 1), (b'=', _, _) => (TokenKind::Eq, 1), (b'(', _, _) => (TokenKind::LParen, 1),
            (b')', _, _) => (TokenKind::RParen, 1), (b'{', _, _) => (TokenKind::LBrace, 1), (b'}', _, _) => (TokenKind::RBrace, 1),
            (b'[', _, _) => (TokenKind::LBracket, 1), (b']', _, _) => (TokenKind::RBracket, 1), (b',', _, _) => (TokenKind::Comma, 1),
            (b';', _, _) => (TokenKind::Semi, 1), (b':', _, _) => (TokenKind::Colon, 1), (b'.', _, _) => (TokenKind::Dot, 1),
            _ => {
                adv(&mut i, &mut line, &mut col);
                diags.push(Diagnostic::new("E_LEX", format!("unexpected character `{}`", b as char), Span::new(start, i, sl, sc), None));
                continue;
            }
        };
        for _ in 0..count { adv(&mut i, &mut line, &mut col); }
        tokens.push(Token { kind, span: Span::new(start, i, sl, sc) });
    }
    tokens.push(Token { kind: TokenKind::Eof, span: Span::new(len, len, line, col) });
    if diags.is_empty() { Ok(tokens) } else { Err(diags) }
}

fn lex_num_suffix(src: &str, bytes: &[u8], i: &mut usize, col: &mut u32) -> Option<String> {
    if *i < bytes.len() && bytes[*i].is_ascii_alphabetic() {
        let s = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_alphanumeric() { *i += 1; *col += 1; }
        Some(src[s..*i].to_string())
    } else { None }
}
