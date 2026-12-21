// SPDX-License-Identifier: Apache-2.0
//! Safe compile-time-checked formatting intrinsic (`format(...)` / `fmt(...)`) for Vuro v1.6.
//! Validates placeholder syntax, arity, and format-specifier type compatibility at compile time,
//! and renders deterministically with zero garbage collection.

use crate::diag::{Diagnostic, Span};
use crate::hir::{HirType, PrimType};
use crate::utf8_str::is_text_type;

/// Supported safe format specifiers inside `{...}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmtSpec {
    Default,
    LowerHex,
    UpperHex,
    Binary,
}

impl FmtSpec {
    pub fn requires_int(self) -> bool {
        matches!(self, Self::LowerHex | Self::UpperHex | Self::Binary)
    }

    pub fn display_token(self) -> &'static str {
        match self {
            Self::Default => "{}",
            Self::LowerHex => "{:x}",
            Self::UpperHex => "{:X}",
            Self::Binary => "{:b}",
        }
    }
}

/// Parsed segment of a compile-time format template string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FmtPart {
    Literal(String),
    Placeholder(FmtSpec),
}

/// Runtime value passed into `render_format`.
#[derive(Debug, Clone, PartialEq)]
pub enum FmtArgValue {
    I32(i32),
    I64(i64),
    U32(u32),
    U64(u64),
    U8(u8),
    F32(f32),
    F64(f64),
    Bool(bool),
    Text(String),
}

/// Parse a format template string at compile time, enforcing strict brace balance and
/// known specifiers (`{}`, `{:x}`, `{:X}`, `{:b}`, plus `{{` and `}}` escapes).
pub fn parse_format_template(template: &str, span: Span) -> Result<Vec<FmtPart>, Diagnostic> {
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0usize;
    let mut parts = Vec::new();
    let mut lit = String::new();

    while i < chars.len() {
        match chars[i] {
            '{' => {
                if i + 1 < chars.len() && chars[i + 1] == '{' {
                    lit.push('{');
                    i += 2;
                    continue;
                }
                if !lit.is_empty() {
                    parts.push(FmtPart::Literal(std::mem::take(&mut lit)));
                }
                let start = i;
                i += 1;
                let mut spec_buf = String::new();
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '}' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    if chars[i] == '{' {
                        return Err(Diagnostic::new(
                            "E_FMT_SYNTAX",
                            format!("nested `{{` inside format placeholder at offset {}", start),
                            span,
                            Some("Escape literal braces using `{{` and `}}`.".into()),
                        ));
                    }
                    spec_buf.push(chars[i]);
                    i += 1;
                }
                if !closed {
                    return Err(Diagnostic::new(
                        "E_FMT_SYNTAX",
                        "unclosed `{` in format template",
                        span,
                        Some("Close placeholder with `}` or escape a literal brace as `{{`.".into()),
                    ));
                }
                let spec = match spec_buf.as_str() {
                    "" => FmtSpec::Default,
                    ":x" => FmtSpec::LowerHex,
                    ":X" => FmtSpec::UpperHex,
                    ":b" => FmtSpec::Binary,
                    other => {
                        return Err(Diagnostic::new(
                            "E_FMT_SYNTAX",
                            format!("unsupported format specifier `{{{}}}`", other),
                            span,
                            Some("Use `{}`, `{:x}`, `{:X}`, or `{:b}`.".into()),
                        ));
                    }
                };
                parts.push(FmtPart::Placeholder(spec));
            }
            '}' => {
                if i + 1 < chars.len() && chars[i + 1] == '}' {
                    lit.push('}');
                    i += 2;
                    continue;
                }
                return Err(Diagnostic::new(
                    "E_FMT_SYNTAX",
                    "unmatched `}` in format template",
                    span,
                    Some("Escape a literal closing brace as `}}`.".into()),
                ));
            }
            ch => {
                lit.push(ch);
                i += 1;
            }
        }
    }
    if !lit.is_empty() {
        parts.push(FmtPart::Literal(lit));
    }
    Ok(parts)
}

/// Validate format template placeholder count and argument types at compile time.
pub fn validate_format_call(
    template: &str,
    arg_types: &[HirType],
    span: Span,
) -> Result<Vec<FmtPart>, Diagnostic> {
    let parts = parse_format_template(template, span)?;
    let placeholders: Vec<FmtSpec> = parts
        .iter()
        .filter_map(|p| match p {
            FmtPart::Placeholder(spec) => Some(*spec),
            FmtPart::Literal(_) => None,
        })
        .collect();

    if placeholders.len() != arg_types.len() {
        return Err(Diagnostic::new(
            "E_FMT_ARITY",
            format!(
                "format template expects {} argument(s), but {} were supplied",
                placeholders.len(),
                arg_types.len()
            ),
            span,
            Some(format!(
                "Pass exactly {} argument(s) matching the placeholders in the template.",
                placeholders.len()
            )),
        ));
    }

    for (idx, (spec, ty)) in placeholders.iter().zip(arg_types.iter()).enumerate() {
        let formattable = match ty {
            HirType::Prim(p) => *p != PrimType::Void,
            other => is_text_type(other),
        };
        if !formattable {
            return Err(Diagnostic::new(
                "E_FMT_TYPE",
                format!(
                    "format argument #{} of type `{}` is not formattable",
                    idx + 1,
                    ty.display_name()
                ),
                span,
                Some("Format only primitive scalars, `Str`, or `String` values.".into()),
            ));
        }
        if spec.requires_int() && !matches!(ty, HirType::Prim(p) if p.is_int()) {
            return Err(Diagnostic::new(
                "E_FMT_TYPE",
                format!(
                    "format specifier `{}` at arg #{} requires an integer type, found `{}`",
                    spec.display_token(),
                    idx + 1,
                    ty.display_name()
                ),
                span,
                Some("Use `{}` for non-integer arguments or pass an integer type.".into()),
            ));
        }
    }

    Ok(parts)
}

/// Render a validated format template with concrete runtime argument values into a UTF-8 `String`.
pub fn render_format(template: &str, args: &[FmtArgValue]) -> Result<String, String> {
    let parts = parse_format_template(template, Span::default()).map_err(|d| d.message)?;
    let mut out = String::with_capacity(template.len() + args.len() * 8);
    let mut arg_idx = 0usize;

    for part in parts {
        match part {
            FmtPart::Literal(s) => out.push_str(&s),
            FmtPart::Placeholder(spec) => {
                let arg = args.get(arg_idx).ok_or_else(|| {
                    format!("format argument #{} missing at runtime", arg_idx + 1)
                })?;
                arg_idx += 1;
                match (spec, arg) {
                    (FmtSpec::Default, FmtArgValue::I32(v)) => out.push_str(&v.to_string()),
                    (FmtSpec::Default, FmtArgValue::I64(v)) => out.push_str(&v.to_string()),
                    (FmtSpec::Default, FmtArgValue::U32(v)) => out.push_str(&v.to_string()),
                    (FmtSpec::Default, FmtArgValue::U64(v)) => out.push_str(&v.to_string()),
                    (FmtSpec::Default, FmtArgValue::U8(v)) => out.push_str(&v.to_string()),
                    (FmtSpec::Default, FmtArgValue::F32(v)) => out.push_str(&format!("{}", v)),
                    (FmtSpec::Default, FmtArgValue::F64(v)) => out.push_str(&format!("{}", v)),
                    (FmtSpec::Default, FmtArgValue::Bool(v)) => {
                        out.push_str(if *v { "true" } else { "false" })
                    }
                    (FmtSpec::Default, FmtArgValue::Text(s)) => out.push_str(s),
                    (FmtSpec::LowerHex, FmtArgValue::I32(v)) => out.push_str(&format!("{:x}", v)),
                    (FmtSpec::LowerHex, FmtArgValue::I64(v)) => out.push_str(&format!("{:x}", v)),
                    (FmtSpec::LowerHex, FmtArgValue::U32(v)) => out.push_str(&format!("{:x}", v)),
                    (FmtSpec::LowerHex, FmtArgValue::U64(v)) => out.push_str(&format!("{:x}", v)),
                    (FmtSpec::LowerHex, FmtArgValue::U8(v)) => out.push_str(&format!("{:x}", v)),
                    (FmtSpec::UpperHex, FmtArgValue::I32(v)) => out.push_str(&format!("{:X}", v)),
                    (FmtSpec::UpperHex, FmtArgValue::I64(v)) => out.push_str(&format!("{:X}", v)),
                    (FmtSpec::UpperHex, FmtArgValue::U32(v)) => out.push_str(&format!("{:X}", v)),
                    (FmtSpec::UpperHex, FmtArgValue::U64(v)) => out.push_str(&format!("{:X}", v)),
                    (FmtSpec::UpperHex, FmtArgValue::U8(v)) => out.push_str(&format!("{:X}", v)),
                    (FmtSpec::Binary, FmtArgValue::I32(v)) => out.push_str(&format!("{:b}", v)),
                    (FmtSpec::Binary, FmtArgValue::I64(v)) => out.push_str(&format!("{:b}", v)),
                    (FmtSpec::Binary, FmtArgValue::U32(v)) => out.push_str(&format!("{:b}", v)),
                    (FmtSpec::Binary, FmtArgValue::U64(v)) => out.push_str(&format!("{:b}", v)),
                    (FmtSpec::Binary, FmtArgValue::U8(v)) => out.push_str(&format!("{:b}", v)),
                    _ => return Err(format!("incompatible format specifier {:?}", spec)),
                }
            }
        }
    }
    if arg_idx != args.len() {
        return Err(format!("unused format arguments: expected {}, got {}", arg_idx, args.len()));
    }
    Ok(out)
}
