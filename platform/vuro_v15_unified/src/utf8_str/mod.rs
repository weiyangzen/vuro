// SPDX-License-Identifier: Apache-2.0
//! Vuro v1.6 Runtime UTF-8 `Str` / `String` Literals, Interned `.rodata` Table,
//! Safe Byte/Char Slicing, Compile-Time Checked Formatting, and Zero-GC Ownership (`VUR-Z-001`).

pub mod eval;
pub mod format;
pub mod ownership;
pub mod rodata;
pub mod slicing;

pub use eval::{eval_str_intrinsic, resolve_str_bytes, StringArena};
pub use format::{parse_format_template, render_format, validate_format_call, FmtArgValue, FmtPart, FmtSpec};
pub use ownership::{verify_string_ownership, StringDropPlan, StringDropPoint, StringMoveEvent};
pub use rodata::{fnv1a64, RodataEntry, RodataStringTable};
pub use slicing::{
    byte_at, char_at, slice_bytes, slice_chars, str_contains, str_ends_with, str_eq,
    str_find_byte, str_is_ascii, str_len_bytes, str_len_chars, str_starts_with, Utf8SliceError,
};

use crate::diag::{Diagnostic, Span};
use crate::hir::{HirField, HirStruct, HirType, PrimType, SoaColumn, SoaLayout};

/// Canonical built-in borrowed UTF-8 string view type name (`Copy`, 12 bytes).
pub const STR_STRUCT_NAME: &str = "Str";
/// Canonical built-in owned UTF-8 string type name (affine, zero-GC Perceus-dropped, 12 bytes).
pub const STRING_STRUCT_NAME: &str = "String";
/// High bit marking a dynamic `StringArena` handle vs a static `.rodata` intern ID.
pub const ARENA_TAG_BIT: u32 = 0x8000_0000;

/// Returns true if `ty` is the built-in borrowed UTF-8 `Str` type.
pub fn is_str_type(ty: &HirType) -> bool {
    matches!(ty, HirType::Struct(n) if n == STR_STRUCT_NAME)
}

/// Returns true if `ty` is the built-in owned UTF-8 `String` type.
pub fn is_string_type(ty: &HirType) -> bool {
    matches!(ty, HirType::Struct(n) if n == STRING_STRUCT_NAME)
}

/// Returns true if `ty` is either `Str` or `String`.
pub fn is_text_type(ty: &HirType) -> bool {
    is_str_type(ty) || is_string_type(ty)
}

/// Build the canonical flat `HirStruct` descriptor for `Str { id: u32, offset: u32, len: u32 }`.
pub fn str_hir_struct() -> HirStruct {
    let u32_ty = HirType::Prim(PrimType::U32);
    let cols = vec![
        SoaColumn { path: "id".into(), segments: vec!["id".into()], ty: u32_ty.clone(), byte_offset: 0, byte_size: 4, align: 4, col_index: 0 },
        SoaColumn { path: "offset".into(), segments: vec!["offset".into()], ty: u32_ty.clone(), byte_offset: 4, byte_size: 4, align: 4, col_index: 1 },
        SoaColumn { path: "len".into(), segments: vec!["len".into()], ty: u32_ty.clone(), byte_offset: 8, byte_size: 4, align: 4, col_index: 2 },
    ];
    HirStruct {
        name: STR_STRUCT_NAME.into(),
        fields: vec![
            HirField { name: "id".into(), ty: u32_ty.clone() },
            HirField { name: "offset".into(), ty: u32_ty.clone() },
            HirField { name: "len".into(), ty: u32_ty },
        ],
        soa_layout: Some(SoaLayout {
            struct_name: STR_STRUCT_NAME.into(),
            columns: cols,
            total_row_bytes: 12,
            max_align: 4,
        }),
        is_recursive: false,
        span: Span::default(),
    }
}

/// Build the canonical `HirStruct` descriptor for owned `String { arena_id: u32, len: u32, cap: u32 }`.
pub fn string_hir_struct() -> HirStruct {
    let u32_ty = HirType::Prim(PrimType::U32);
    HirStruct {
        name: STRING_STRUCT_NAME.into(),
        fields: vec![
            HirField { name: "arena_id".into(), ty: u32_ty.clone() },
            HirField { name: "len".into(), ty: u32_ty.clone() },
            HirField { name: "cap".into(), ty: u32_ty },
        ],
        soa_layout: None,
        is_recursive: false,
        span: Span::default(),
    }
}

/// Structured UTF-8 validation error for raw byte buffers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utf8ErrorInfo {
    pub valid_up_to: usize,
    pub error_len: Option<usize>,
}

/// Strictly validate raw bytes as UTF-8.
pub fn validate_utf8_bytes(bytes: &[u8]) -> Result<&str, Utf8ErrorInfo> {
    std::str::from_utf8(bytes).map_err(|e| Utf8ErrorInfo {
        valid_up_to: e.valid_up_to(),
        error_len: e.error_len(),
    })
}

/// Decode a UTF-8 string literal starting at the opening `"` byte index `start_quote` in `src`.
/// Properly preserves multi-byte UTF-8 characters (CJK, emoji, combining marks) and validates
/// `\n`, `\r`, `\t`, `\\`, `\"`, `\0`, `\xHH` (strict ASCII `<= 0x7F`), and `\u{HHHH}` escapes.
/// Returns `(decoded_string, next_byte_index_after_closing_quote, end_line, end_col)`.
pub fn lex_utf8_string_literal(
    src: &str,
    start_quote: usize,
    start_line: u32,
    start_col: u32,
) -> Result<(String, usize, u32, u32), Diagnostic> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = start_quote + 1;
    let mut line = start_line;
    let mut col = start_col + 1;
    let mut out = String::new();

    while i < len {
        let ch = src[i..].chars().next().ok_or_else(|| {
            Diagnostic::new(
                "E_UTF8_INVALID",
                "invalid UTF-8 sequence inside string literal",
                Span::new(start_quote, i, start_line, start_col),
                Some("Ensure source file is valid UTF-8.".into()),
            )
        })?;
        i += ch.len_utf8();
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }

        if ch == '"' {
            return Ok((out, i, line, col));
        }
        if ch == '\\' {
            if i >= len {
                return Err(Diagnostic::new(
                    "E_LEX",
                    "unterminated escape sequence in string literal",
                    Span::new(start_quote, i, start_line, start_col),
                    Some("Close the string literal with `\"`.".into()),
                ));
            }
            let esc = src[i..].chars().next().unwrap();
            i += esc.len_utf8();
            col += 1;
            match esc {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                '0' => out.push('\0'),
                'x' => {
                    if i + 2 > len {
                        return Err(Diagnostic::new(
                            "E_UTF8_INVALID",
                            "truncated `\\xHH` escape in string literal",
                            Span::new(start_quote, i, start_line, start_col),
                            Some("Provide exactly 2 hex digits (`\\x00`..`\\x7F`).".into()),
                        ));
                    }
                    let hex = &src[i..i + 2];
                    let val = u8::from_str_radix(hex, 16).map_err(|_| {
                        Diagnostic::new(
                            "E_UTF8_INVALID",
                            format!("invalid hex escape `\\x{}`", hex),
                            Span::new(start_quote, i + 2, start_line, start_col),
                            Some("Use valid hex digits `0-9`, `a-f`, `A-F`.".into()),
                        )
                    })?;
                    i += 2;
                    col += 2;
                    if val > 0x7F {
                        return Err(Diagnostic::new(
                            "E_UTF8_INVALID",
                            format!("non-ASCII `\\x{:02X}` byte escape forbidden in UTF-8 string literal", val),
                            Span::new(start_quote, i, start_line, start_col),
                            Some(format!("Use Unicode scalar escape `\\u{{{:04X}}}` instead of `\\x{:02X}`.", val, val)),
                        ));
                    }
                    out.push(val as char);
                }
                'u' => {
                    if i >= len || bytes[i] != b'{' {
                        return Err(Diagnostic::new(
                            "E_UTF8_INVALID",
                            "expected `{` after `\\u` in Unicode escape",
                            Span::new(start_quote, i, start_line, start_col),
                            Some("Write Unicode escapes as `\\u{1F680}`.".into()),
                        ));
                    }
                    i += 1;
                    col += 1;
                    let hex_start = i;
                    while i < len && bytes[i] != b'}' {
                        i += 1;
                        col += 1;
                    }
                    if i >= len {
                        return Err(Diagnostic::new(
                            "E_UTF8_INVALID",
                            "unterminated `\\u{...}` Unicode escape",
                            Span::new(start_quote, i, start_line, start_col),
                            Some("Close Unicode escape with `}`.".into()),
                        ));
                    }
                    let hex = &src[hex_start..i];
                    i += 1; // consume '}'
                    col += 1;
                    if hex.is_empty() || hex.len() > 6 {
                        return Err(Diagnostic::new(
                            "E_UTF8_INVALID",
                            format!("invalid Unicode escape length `\\u{{{}}}`", hex),
                            Span::new(start_quote, i, start_line, start_col),
                            Some("Unicode escape must contain 1 to 6 hex digits.".into()),
                        ));
                    }
                    let code = u32::from_str_radix(hex, 16).map_err(|_| {
                        Diagnostic::new(
                            "E_UTF8_INVALID",
                            format!("invalid hex scalar `\\u{{{}}}`", hex),
                            Span::new(start_quote, i, start_line, start_col),
                            Some("Use valid hex digits inside `\\u{...}`.".into()),
                        )
                    })?;
                    let scalar = char::from_u32(code).ok_or_else(|| {
                        Diagnostic::new(
                            "E_UTF8_INVALID",
                            format!("invalid Unicode scalar value `\\u{{{:X}}}` (surrogate or > U+10FFFF)", code),
                            Span::new(start_quote, i, start_line, start_col),
                            Some("Use a valid Unicode scalar value outside U+D800..=U+DFFF and <= U+10FFFF.".into()),
                        )
                    })?;
                    out.push(scalar);
                }
                other => {
                    return Err(Diagnostic::new(
                        "E_UTF8_INVALID",
                        format!("unknown string escape `\\{}`", other),
                        Span::new(start_quote, i, start_line, start_col),
                        Some("Supported escapes: \\n, \\r, \\t, \\\\, \\\", \\0, \\xHH, \\u{HHHH}.".into()),
                    ));
                }
            }
        } else {
            out.push(ch);
        }
    }

    Err(Diagnostic::new(
        "E_LEX",
        "unterminated string literal",
        Span::new(start_quote, i, start_line, start_col),
        Some("Add closing `\"` to terminate the UTF-8 string literal.".into()),
    ))
}

/// Intrinsic symbol prefix for lowered UTF-8 `Str` / `String` runtime operations.
pub const STR_INTRINSIC_PREFIX: &str = "__vuro_str";
/// Intrinsic symbol prefix for lowered owned `String` operations.
pub const STRING_INTRINSIC_PREFIX: &str = "__vuro_string";

/// Returns true if a HIR function call targets a built-in UTF-8 `Str`/`String` intrinsic.
pub fn is_str_intrinsic_symbol(name: &str) -> bool {
    name.starts_with(STR_INTRINSIC_PREFIX) || name.starts_with(STRING_INTRINSIC_PREFIX)
}

/// Returns true if the intrinsic allocates heap/arena memory (disallowed in `@shader`).
pub fn intrinsic_allocates(name: &str) -> bool {
    matches!(
        name,
        "__vuro_string_new"
            | "__vuro_string_with_capacity"
            | "__vuro_string_from_str"
            | "__vuro_string_push_str"
            | "__vuro_string_push_byte"
            | "__vuro_string_clone"
            | "__vuro_str_concat"
            | "__vuro_str_fmt"
    )
}

#[cfg(test)]
mod tests;
