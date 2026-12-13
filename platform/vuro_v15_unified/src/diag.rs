// SPDX-License-Identifier: Apache-2.0
//! Source spans and structured JSON-serializable compiler diagnostics.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: u32,
    pub col: u32,
}

impl Span {
    pub const fn new(start: usize, end: usize, line: u32, col: u32) -> Self {
        Self { start, end, line, col }
    }
    pub const fn merge(self, o: Span) -> Span {
        Span {
            start: if self.start <= o.start { self.start } else { o.start },
            end: if self.end >= o.end { self.end } else { o.end },
            line: self.line,
            col: self.col,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    pub line: u32,
    pub col: u32,
    pub fix_hint: Option<String>,
}

impl Diagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>, span: Span, fix_hint: Option<String>) -> Self {
        Self { code: code.into(), message: message.into(), line: span.line, col: span.col, fix_hint }
    }

    pub fn to_json(&self) -> String {
        let hint = self.fix_hint.as_ref().map(|h| format!("\"{}\"", json_escape(h))).unwrap_or_else(|| "null".into());
        format!(
            "{{\"code\":\"{}\",\"message\":\"{}\",\"line\":{},\"col\":{},\"fix_hint\":{}}}",
            json_escape(&self.code), json_escape(&self.message), self.line, self.col, hint
        )
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}:{}: {}", self.code, self.line, self.col, self.message)?;
        if let Some(h) = &self.fix_hint { write!(f, " (hint: {})", h)?; }
        Ok(())
    }
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn diagnostics_to_json(diags: &[Diagnostic]) -> String {
    format!("[{}]", diags.iter().map(Diagnostic::to_json).collect::<Vec<_>>().join(","))
}
