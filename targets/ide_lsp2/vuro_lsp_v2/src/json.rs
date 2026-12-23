// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-dependency JSON-RPC 2.0 parser, serializer, and `Content-Length:` stdio framing.

use std::fmt::Write as _;
use std::io::{self, BufRead, Write};

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn obj(entries: Vec<(&str, JsonValue)>) -> Self {
        Self::Object(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    pub fn obj_owned(entries: Vec<(String, JsonValue)>) -> Self { Self::Object(entries) }
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        if let Self::Object(e) = self { e.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v) } else { None }
    }
    pub fn as_str(&self) -> Option<&str> { if let Self::Str(s) = self { Some(s.as_str()) } else { None } }
    pub fn as_bool(&self) -> Option<bool> { if let Self::Bool(b) = self { Some(*b) } else { None } }
    pub fn as_i64(&self) -> Option<i64> {
        match self { Self::Int(n) => Some(*n), Self::Float(f) => Some(*f as i64), _ => None }
    }
    pub fn as_u32(&self) -> Option<u32> { self.as_i64().and_then(|v| u32::try_from(v).ok()) }
    pub fn as_usize(&self) -> Option<usize> { self.as_i64().and_then(|v| usize::try_from(v).ok()) }
    pub fn as_array(&self) -> Option<&[JsonValue]> { if let Self::Array(a) = self { Some(a.as_slice()) } else { None } }
    pub fn to_json(&self) -> String { let mut out = String::with_capacity(128); self.write_json(&mut out); out }

    pub fn write_json(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Self::Int(n) => { let _ = write!(out, "{n}"); }
            Self::Float(f) => if f.is_finite() { let _ = write!(out, "{f}"); } else { out.push_str("null"); },
            Self::Str(s) => write_json_str(out, s),
            Self::Array(items) => {
                out.push('[');
                for (i, it) in items.iter().enumerate() { if i > 0 { out.push(','); } it.write_json(out); }
                out.push(']');
            }
            Self::Object(entries) => {
                out.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    write_json_str(out, k);
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }
}

pub fn write_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""), '\\' => out.push_str("\\\\"), '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"), '\t' => out.push_str("\\t"), '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => { let _ = write!(out, "\\u{:04x}", c as u32); }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn parse_json(src: &str) -> Result<JsonValue, String> {
    let mut p = JsonParser { bytes: src.as_bytes(), pos: 0 };
    let val = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() { return Err(format!("trailing JSON bytes at {}", p.pos)); }
    Ok(val)
}

struct JsonParser<'a> { bytes: &'a [u8], pos: usize }

impl<'a> JsonParser<'a> {
    fn peek(&self) -> Option<u8> { self.bytes.get(self.pos).copied() }
    fn bump(&mut self) -> Option<u8> { let b = self.peek()?; self.pos += 1; Some(b) }
    fn skip_ws(&mut self) { while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) { self.pos += 1; } }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_ws();
        match self.peek().ok_or("unexpected EOF")? {
            b'n' => { self.expect_lit(b"null")?; Ok(JsonValue::Null) }
            b't' => { self.expect_lit(b"true")?; Ok(JsonValue::Bool(true)) }
            b'f' => { self.expect_lit(b"false")?; Ok(JsonValue::Bool(false)) }
            b'"' => Ok(JsonValue::Str(self.parse_string()?)),
            b'[' => self.parse_array(),
            b'{' => self.parse_object(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            c => Err(format!("unexpected JSON char '{}' at {}", c as char, self.pos)),
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) { self.pos += lit.len(); Ok(()) }
        else { Err(format!("expected '{}' at {}", String::from_utf8_lossy(lit), self.pos)) }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bump() != Some(b'"') { return Err("expected '\"'".into()); }
        let mut out = String::new();
        while let Some(b) = self.bump() {
            match b {
                b'"' => return Ok(out),
                b'\\' => match self.bump().ok_or("unterminated escape")? {
                    b'"' => out.push('"'), b'\\' => out.push('\\'), b'/' => out.push('/'),
                    b'n' => out.push('\n'), b'r' => out.push('\r'), b't' => out.push('\t'),
                    b'b' => out.push('\u{08}'), b'f' => out.push('\u{0C}'),
                    b'u' => {
                        let hex = self.bytes.get(self.pos..self.pos + 4).ok_or("short \\u")?;
                        let code = u32::from_str_radix(std::str::from_utf8(hex).map_err(|_| "utf8")?, 16).map_err(|_| "hex")?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code) { out.push(ch); }
                    }
                    other => return Err(format!("unknown escape \\{}", other as char)),
                },
                c if c < 0x80 => out.push(c as char),
                _ => {
                    self.pos -= 1;
                    let ch = std::str::from_utf8(&self.bytes[self.pos..]).map_err(|_| "utf8")?.chars().next().ok_or("eof")?;
                    out.push(ch); self.pos += ch.len_utf8();
                }
            }
        }
        Err("unterminated string".into())
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') { self.pos += 1; }
        while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
        let mut is_float = false;
        if self.peek() == Some(b'.') { is_float = true; self.pos += 1; while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; } }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true; self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) { self.pos += 1; }
            while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "num")?;
        if is_float { s.parse::<f64>().map(JsonValue::Float).map_err(|e| e.to_string()) }
        else { s.parse::<i64>().map(JsonValue::Int).map_err(|e| e.to_string()) }
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; let mut items = Vec::new(); self.skip_ws();
        if self.peek() == Some(b']') { self.pos += 1; return Ok(JsonValue::Array(items)); }
        loop {
            items.push(self.parse_value()?); self.skip_ws();
            match self.bump() { Some(b',') => continue, Some(b']') => return Ok(JsonValue::Array(items)), _ => return Err("bad array".into()) }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; let mut entries = Vec::new(); self.skip_ws();
        if self.peek() == Some(b'}') { self.pos += 1; return Ok(JsonValue::Object(entries)); }
        loop {
            self.skip_ws(); let key = self.parse_string()?; self.skip_ws();
            if self.bump() != Some(b':') { return Err("expected ':'".into()); }
            let val = self.parse_value()?; entries.push((key, val)); self.skip_ws();
            match self.bump() { Some(b',') => continue, Some(b'}') => return Ok(JsonValue::Object(entries)), _ => return Err("bad object".into()) }
        }
    }
}

pub fn read_framed_message<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let (mut content_len, mut line) = (None, String::new());
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 { return Ok(None); }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            if content_len.is_some() { break; }
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") { content_len = v.trim().parse::<usize>().ok(); }
        }
    }
    let Some(len) = content_len else { return Ok(None); };
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    String::from_utf8(buf).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn write_framed_message<W: Write>(writer: &mut W, payload: &str) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n{}", payload.len(), payload)?;
    writer.flush()
}
