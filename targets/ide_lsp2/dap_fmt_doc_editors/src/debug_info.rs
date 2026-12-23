// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Standard Binary Debug Info Consumer: DWARF v5 `.debug_line` (ELF/Mach-O),
//! CodeView PDB (`RSDS` / `C13` line records), and Wasm / Wasmtime `name` + debug hook sections.
//! Zero cross-leaf coupling — consumes standard container formats directly.

use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugFormat {
    DwarfV5,
    CodeViewPdb,
    WasmDebugHooks,
    SourceMapOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEntry {
    pub address: u64,
    pub file: String,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct DebugInfoSummary {
    pub format: DebugFormat,
    pub dwarf_version: Option<u16>,
    pub pdb_path: Option<String>,
    pub wasm_functions: Vec<String>,
    pub line_entries: Vec<LineEntry>,
}

/// Inspect raw container or binary bytes (ELF/Mach-O DWARF v5, PE/COFF CodeView RSDS PDB,
/// or Wasmtime/Wasm custom sections) and extract standard line & symbol debug metadata.
pub fn parse_binary_debug_info(bytes: &[u8]) -> DebugInfoSummary {
    if bytes.starts_with(b"\x00asm\x01\x00\x00\x00") {
        return parse_wasm_debug_hooks(bytes);
    }
    if let Some(pdb) = find_codeview_rsds(bytes) {
        return DebugInfoSummary {
            format: DebugFormat::CodeViewPdb,
            dwarf_version: None,
            pdb_path: Some(pdb),
            wasm_functions: Vec::new(),
            line_entries: Vec::new(),
        };
    }
    if let Some((ver, entries)) = parse_dwarf_v5_line_table(bytes) {
        return DebugInfoSummary {
            format: DebugFormat::DwarfV5,
            dwarf_version: Some(ver),
            pdb_path: None,
            wasm_functions: Vec::new(),
            line_entries: entries,
        };
    }
    DebugInfoSummary {
        format: DebugFormat::SourceMapOnly,
        dwarf_version: None,
        pdb_path: None,
        wasm_functions: Vec::new(),
        line_entries: Vec::new(),
    }
}

pub fn parse_binary_debug_file(path: &Path) -> Option<DebugInfoSummary> {
    fs::read(path).ok().map(|b| parse_binary_debug_info(&b))
}

/// Parse standard Wasm binary custom sections (`name` function map & `.debug_line` hooks).
fn parse_wasm_debug_hooks(bytes: &[u8]) -> DebugInfoSummary {
    let mut funcs = Vec::new();
    let mut lines = Vec::new();
    let mut pos = 8usize;
    while pos < bytes.len() {
        let sec_id = bytes[pos];
        pos += 1;
        let Some((sec_len, n)) = read_uleb128(&bytes[pos..]) else { break; };
        pos += n;
        let sec_end = (pos + sec_len as usize).min(bytes.len());
        if sec_id == 0 {
            let sec = &bytes[pos..sec_end];
            if let Some((nlen, nn)) = read_uleb128(sec) {
                let nend = nn + nlen as usize;
                if nend <= sec.len() {
                    let sec_name = std::str::from_utf8(&sec[nn..nend]).unwrap_or("");
                    let payload = &sec[nend..];
                    if sec_name == "name" {
                        parse_wasm_name_subsections(payload, &mut funcs);
                    } else if sec_name == ".debug_line" {
                        if let Some((_, entries)) = parse_dwarf_v5_line_table(payload) {
                            lines.extend(entries);
                        }
                    }
                }
            }
        }
        pos = sec_end;
    }
    DebugInfoSummary {
        format: DebugFormat::WasmDebugHooks,
        dwarf_version: if lines.is_empty() { None } else { Some(5) },
        pdb_path: None,
        wasm_functions: funcs,
        line_entries: lines,
    }
}

fn parse_wasm_name_subsections(mut data: &[u8], funcs: &mut Vec<String>) {
    while !data.is_empty() {
        let sub_id = data[0];
        data = &data[1..];
        let Some((sub_len, n)) = read_uleb128(data) else { break; };
        data = &data[n..];
        let take = (sub_len as usize).min(data.len());
        let sub = &data[..take];
        data = &data[take..];
        if sub_id == 1 {
            // Function name map: count followed by (index, name_len, utf8)
            if let Some((cnt, mut p)) = read_uleb128(sub) {
                for _ in 0..cnt {
                    let Some((_, a)) = read_uleb128(&sub[p..]) else { break; };
                    p += a;
                    let Some((nl, b)) = read_uleb128(&sub[p..]) else { break; };
                    p += b;
                    let end = (p + nl as usize).min(sub.len());
                    if let Ok(name) = std::str::from_utf8(&sub[p..end]) {
                        funcs.push(name.to_string());
                    }
                    p = end;
                }
            }
        }
    }
}

/// Detect CodeView `RSDS` (NB10/RSDS) PDB record inside PE/COFF binaries.
fn find_codeview_rsds(bytes: &[u8]) -> Option<String> {
    let idx = bytes.windows(4).position(|w| w == b"RSDS")?;
    // RSDS(4) + GUID(16) + Age(4) + NUL-terminated UTF-8 PDB path
    let path_start = idx + 24;
    if path_start >= bytes.len() { return None; }
    let end = bytes[path_start..].iter().position(|&b| b == 0).unwrap_or(bytes.len() - path_start);
    let path = std::str::from_utf8(&bytes[path_start..path_start + end]).ok()?;
    if path.is_empty() { None } else { Some(path.to_string()) }
}

/// Scan for a DWARF v5 `.debug_line` header (`unit_length: u32`, `version: u16 == 5`,
/// `address_size: u8`, `segment_selector_size: u8`) inside ELF/Mach-O or raw section bytes.
fn parse_dwarf_v5_line_table(bytes: &[u8]) -> Option<(u16, Vec<LineEntry>)> {
    // Check raw DWARF v5 header at offset 0 or after `DWRF5` marker / ELF / Mach-O section
    let start = if bytes.len() >= 8 && u16::from_le_bytes([bytes[4], bytes[5]]) == 5 && matches!(bytes[6], 4 | 8) {
        0
    } else if let Some(pos) = bytes.windows(11).position(|w| w == b".debug_line") {
        let mut off = pos + 11;
        while off + 8 < bytes.len() {
            if u16::from_le_bytes([bytes[off + 4], bytes[off + 5]]) == 5 && matches!(bytes[off + 6], 4 | 8) {
                break;
            }
            off += 1;
        }
        if off + 8 >= bytes.len() { return None; }
        off
    } else {
        return None;
    };
    let ver = u16::from_le_bytes([bytes[start + 4], bytes[start + 5]]);
    let unit_len = u32::from_le_bytes([bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3]]) as usize;
    let end = (start + 4 + unit_len).min(bytes.len());
    let mut entries = Vec::new();
    // Parse standard DWARF extended opcode `DW_LNE_set_address` (0x00, len, 0x02, addr) + `DW_LNS_advance_line` (0x03) + `DW_LNS_copy` (0x01)
    let mut p = start + 8;
    let (mut cur_addr, mut cur_line) = (0u64, 1i64);
    while p < end {
        match bytes[p] {
            0x00 if p + 3 < end => {
                let elen = bytes[p + 1] as usize;
                if bytes[p + 2] == 0x02 && elen >= 9 && p + 2 + elen <= end {
                    cur_addr = u64::from_le_bytes(bytes[p + 3..p + 11].try_into().unwrap_or([0; 8]));
                }
                p += 2 + elen.max(1);
            }
            0x03 if p + 1 < end => {
                p += 1;
                if let Some((delta, n)) = read_sleb128(&bytes[p..end]) { cur_line += delta; p += n; } else { break; }
            }
            0x01 => {
                entries.push(LineEntry { address: cur_addr, file: "source.vuro".into(), line: cur_line.max(1) as u32, col: 1 });
                p += 1;
            }
            _ => p += 1,
        }
    }
    Some((ver, entries))
}

fn read_uleb128(data: &[u8]) -> Option<(u64, usize)> {
    let (mut val, mut shift) = (0u64, 0u32);
    for (i, &b) in data.iter().enumerate() {
        val |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 { return Some((val, i + 1)); }
        shift += 7;
        if shift >= 64 { return None; }
    }
    None
}

fn read_sleb128(data: &[u8]) -> Option<(i64, usize)> {
    let (mut val, mut shift) = (0i64, 0u32);
    for (i, &b) in data.iter().enumerate() {
        val |= ((b & 0x7f) as i64) << shift;
        shift += 7;
        if b & 0x80 == 0 {
            if shift < 64 && (b & 0x40) != 0 { val |= !0i64 << shift; }
            return Some((val, i + 1));
        }
        if shift >= 64 { return None; }
    }
    None
}
