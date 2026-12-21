// SPDX-License-Identifier: Apache-2.0
//! Deterministic interned `.rodata` UTF-8 string table with deduplication,
//! NUL-terminated packing, stable FNV-1a 64-bit hashes, and C11/Wasm32 emission.

use std::collections::BTreeMap;

use crate::utf8_str::slicing::Utf8SliceError;

/// Deterministic 64-bit FNV-1a content hash for `.rodata` deduplication and caching.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Metadata descriptor for one interned UTF-8 string entry in `.rodata`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RodataEntry {
    pub id: u32,
    pub offset: u32,
    pub byte_len: u32,
    pub char_len: u32,
    pub hash64: u64,
}

/// Deduplicated, NUL-terminated, strictly valid UTF-8 `.rodata` string table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RodataStringTable {
    entries: Vec<RodataEntry>,
    blob: Vec<u8>,
    index: BTreeMap<String, u32>,
}

impl RodataStringTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Intern a validated UTF-8 string into `.rodata`, deduplicating identical literals.
    pub fn intern(&mut self, s: &str) -> RodataEntry {
        if let Some(&existing_id) = self.index.get(s) {
            return self.entries[existing_id as usize];
        }
        let id = self.entries.len() as u32;
        let offset = self.blob.len() as u32;
        let raw = s.as_bytes();
        let byte_len = raw.len() as u32;
        let char_len = s.chars().count() as u32;
        let hash64 = fnv1a64(raw);

        self.blob.extend_from_slice(raw);
        self.blob.push(0u8); // NUL terminator for zero-copy C/FFI interop

        let entry = RodataEntry { id, offset, byte_len, char_len, hash64 };
        self.entries.push(entry);
        self.index.insert(s.to_string(), id);
        entry
    }

    /// Number of unique interned strings.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Contiguous NUL-terminated `.rodata` byte image.
    pub fn blob(&self) -> &[u8] {
        &self.blob
    }

    /// All entry descriptors in deterministic intern ID order.
    pub fn entries(&self) -> &[RodataEntry] {
        &self.entries
    }

    /// Look up metadata for an interned string ID.
    pub fn entry(&self, id: u32) -> Option<RodataEntry> {
        self.entries.get(id as usize).copied()
    }

    /// Retrieve the full validated UTF-8 string by intern ID.
    pub fn get_str(&self, id: u32) -> Option<&str> {
        let e = self.entries.get(id as usize)?;
        let start = e.offset as usize;
        let end = start + e.byte_len as usize;
        std::str::from_utf8(self.blob.get(start..end)?).ok()
    }

    /// Retrieve a checked UTF-8 byte sub-slice of an interned string.
    pub fn get_slice(&self, id: u32, sub_offset: u32, sub_len: u32) -> Result<&str, Utf8SliceError> {
        let full = self.get_str(id).ok_or(Utf8SliceError::InvalidStringHandle(id))?;
        let start = sub_offset as usize;
        let end = start
            .checked_add(sub_len as usize)
            .ok_or(Utf8SliceError::OutOfBounds { start, end: usize::MAX, len: full.len() })?;
        if end > full.len() {
            return Err(Utf8SliceError::OutOfBounds { start, end, len: full.len() });
        }
        if !full.is_char_boundary(start) {
            return Err(Utf8SliceError::NotCharBoundary { index: start, len: full.len() });
        }
        if !full.is_char_boundary(end) {
            return Err(Utf8SliceError::NotCharBoundary { index: end, len: full.len() });
        }
        Ok(&full[start..end])
    }

    /// Emit deterministic ISO C11 static `.rodata` table declarations for zero-GC C11 lowering.
    pub fn emit_c11_rodata(&self) -> String {
        let mut out = String::new();
        out.push_str("static const uint8_t vuro_rodata_blob[] = {");
        if self.blob.is_empty() {
            out.push_str("0");
        } else {
            for (idx, b) in self.blob.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if idx % 16 == 0 {
                    out.push('\n');
                    out.push_str("    ");
                }
                out.push_str(&format!("0x{:02x}", b));
            }
            out.push('\n');
        }
        out.push_str("};\n");
        out.push_str("typedef struct { uint32_t offset; uint32_t byte_len; uint32_t char_len; } VuroRodataDesc;\n");
        out.push_str("static const VuroRodataDesc vuro_rodata_table[] = {\n");
        if self.entries.is_empty() {
            out.push_str("    { 0u, 0u, 0u }\n");
        } else {
            for e in &self.entries {
                out.push_str(&format!("    {{ {}u, {}u, {}u }},\n", e.offset, e.byte_len, e.char_len));
            }
        }
        out.push_str("};\n");
        out
    }

    /// Return deterministic binary descriptor table + blob for Wasm32 linear-memory data segments.
    /// Layout: `[entry_count: u32 LE][entries: (offset: u32, byte_len: u32, char_len: u32)*][blob bytes]`
    pub fn emit_wasm_rodata_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(4 + self.entries.len() * 12 + self.blob.len());
        buf.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for e in &self.entries {
            buf.extend_from_slice(&e.offset.to_le_bytes());
            buf.extend_from_slice(&e.byte_len.to_le_bytes());
            buf.extend_from_slice(&e.char_len.to_le_bytes());
        }
        buf.extend_from_slice(&self.blob);
        buf
    }

    /// Merge another `.rodata` table into `self`, returning old_id -> new_id mapping.
    pub fn merge_from(&mut self, other: &RodataStringTable) -> Vec<u32> {
        let mut remap = Vec::with_capacity(other.entries.len());
        for e in &other.entries {
            let s = other.get_str(e.id).unwrap_or("");
            let new_entry = self.intern(s);
            remap.push(new_entry.id);
        }
        remap
    }
}
