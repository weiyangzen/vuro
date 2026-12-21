// SPDX-License-Identifier: Apache-2.0
//! Checked UTF-8 byte slicing, char-boundary validation, Unicode scalar indexing,
//! and pure string predicates for Vuro v1.6 `Str` / `String`.

use std::fmt;

/// Runtime or compile-time error produced by invalid UTF-8 string slicing/indexing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Utf8SliceError {
    OutOfBounds { start: usize, end: usize, len: usize },
    NotCharBoundary { index: usize, len: usize },
    InvertedRange { start: usize, end: usize },
    InvalidStringHandle(u32),
    InvalidUtf8Byte(u8),
}

impl fmt::Display for Utf8SliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { start, end, len } => {
                write!(f, "UTF-8 slice [{start}..{end}] out of bounds for length {len}")
            }
            Self::NotCharBoundary { index, len } => {
                write!(f, "byte index {index} is not a UTF-8 char boundary (byte_len={len})")
            }
            Self::InvertedRange { start, end } => {
                write!(f, "UTF-8 slice start ({start}) > end ({end})")
            }
            Self::InvalidStringHandle(id) => write!(f, "invalid UTF-8 string handle 0x{id:08x}"),
            Self::InvalidUtf8Byte(b) => {
                write!(f, "byte 0x{b:02x} is not a valid standalone UTF-8 ASCII byte")
            }
        }
    }
}

/// Checked UTF-8 byte-range slicing.
/// Enforces `start <= end <= s.len()` and `is_char_boundary(start) && is_char_boundary(end)`.
/// Returns `(byte_offset_delta, byte_len)` for zero-copy `Str` subview construction.
pub fn slice_bytes(s: &str, start: usize, end: usize) -> Result<(usize, usize), Utf8SliceError> {
    let len = s.len();
    if start > end {
        return Err(Utf8SliceError::InvertedRange { start, end });
    }
    if end > len {
        return Err(Utf8SliceError::OutOfBounds { start, end, len });
    }
    if !s.is_char_boundary(start) {
        return Err(Utf8SliceError::NotCharBoundary { index: start, len });
    }
    if !s.is_char_boundary(end) {
        return Err(Utf8SliceError::NotCharBoundary { index: end, len });
    }
    Ok((start, end - start))
}

/// Checked UTF-8 character-index slicing (`[char_start..char_end]`).
/// Properly walks multi-byte UTF-8 Unicode scalar values (CJK, emoji, combining sequences).
/// Returns `(byte_offset_delta, byte_len)` guaranteed to lie on valid UTF-8 char boundaries.
pub fn slice_chars(
    s: &str,
    char_start: usize,
    char_end: usize,
) -> Result<(usize, usize), Utf8SliceError> {
    if char_start > char_end {
        return Err(Utf8SliceError::InvertedRange { start: char_start, end: char_end });
    }
    let mut byte_start: Option<usize> = None;
    let mut byte_end: Option<usize> = None;
    let mut count = 0usize;

    for (bidx, _) in s.char_indices() {
        if count == char_start {
            byte_start = Some(bidx);
        }
        if count == char_end {
            byte_end = Some(bidx);
            break;
        }
        count += 1;
    }
    if byte_start.is_none() && char_start == count {
        byte_start = Some(s.len());
    }
    if byte_end.is_none() && char_end == count {
        byte_end = Some(s.len());
    }

    match (byte_start, byte_end) {
        (Some(bs), Some(be)) => Ok((bs, be - bs)),
        _ => Err(Utf8SliceError::OutOfBounds { start: char_start, end: char_end, len: count }),
    }
}

/// Checked byte read `s.byte_at(idx)`.
pub fn byte_at(s: &str, idx: usize) -> Result<u8, Utf8SliceError> {
    let raw = s.as_bytes();
    raw.get(idx).copied().ok_or(Utf8SliceError::OutOfBounds {
        start: idx,
        end: idx.saturating_add(1),
        len: raw.len(),
    })
}

/// Checked Unicode scalar read `s.char_at(char_idx)` returning `u32` code point.
pub fn char_at(s: &str, char_idx: usize) -> Result<u32, Utf8SliceError> {
    let mut count = 0usize;
    for ch in s.chars() {
        if count == char_idx {
            return Ok(ch as u32);
        }
        count += 1;
    }
    Err(Utf8SliceError::OutOfBounds {
        start: char_idx,
        end: char_idx.saturating_add(1),
        len: count,
    })
}

pub fn str_len_bytes(s: &str) -> u32 {
    s.len() as u32
}

pub fn str_len_chars(s: &str) -> u32 {
    s.chars().count() as u32
}

pub fn str_eq(a: &str, b: &str) -> bool {
    a == b
}

pub fn str_starts_with(s: &str, prefix: &str) -> bool {
    s.starts_with(prefix)
}

pub fn str_ends_with(s: &str, suffix: &str) -> bool {
    s.ends_with(suffix)
}

pub fn str_contains(s: &str, needle: &str) -> bool {
    s.contains(needle)
}

pub fn str_find_byte(s: &str, target: u8) -> i32 {
    s.as_bytes().iter().position(|&b| b == target).map(|i| i as i32).unwrap_or(-1)
}

pub fn str_is_ascii(s: &str) -> bool {
    s.is_ascii()
}
