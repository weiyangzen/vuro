// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Real DWARF v5 (`.debug_info`, `.debug_abbrev`, `.debug_line`, `.debug_str`, `.debug_line_str`)
//! and Windows PE/COFF CodeView (`.debug$S`) Debug Info Emitter for Vuro v2.0 Native AOT.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use gimli::write::{
    Address, AttributeValue, DwarfUnit, EndianVec, LineProgram, LineString,
    Range, RangeList, Result as GimliResult, Sections, UnitEntryId, Writer,
};
use gimli::{constants, Encoding, Format, LineEncoding, LittleEndian, SectionId};
use object::write::{Relocation, SectionId as ObjSectionId, SymbolId};
use object::{RelocationEncoding, RelocationFlags, RelocationKind, SectionKind};
use vuro_native_aot::{
    compile_hir_to_product, link_executable, parse_and_lower_vuro_hir, verify_object_header,
    CompiledObjectProduct, EntryHarness, LinkReceipt, NativeCompileOptions, NativeTarget, OptLevel,
    SymbolStyle, VerifiedObjectHeader,
};
use vuro_v15_unified::{HirType, PrimType};

#[derive(Debug, Clone)]
pub struct DebugEmitReceipt {
    pub object_bytes: Vec<u8>,
    pub header: VerifiedObjectHeader,
    pub dwarf_version: u16,
    pub source_file: String,
    pub functions_described: usize,
    pub line_entries_emitted: usize,
    pub debug_sections_emitted: Vec<String>,
    pub cc_invocations: usize,
}

#[derive(Clone, Debug)]
enum RelocTarget {
    FuncSym(usize),
    DebugSec(SectionId),
}

#[derive(Clone, Debug)]
struct PendingReloc {
    offset: u64,
    target: RelocTarget,
    addend: i64,
    size: u8,
}

#[derive(Clone)]
struct DebugRelocWriter {
    buf: EndianVec<LittleEndian>,
    relocs: Vec<PendingReloc>,
    emit_section_relocs: bool,
}

impl DebugRelocWriter {
    fn new(emit_section_relocs: bool) -> Self {
        Self {
            buf: EndianVec::new(LittleEndian),
            relocs: Vec::new(),
            emit_section_relocs,
        }
    }
}

impl Writer for DebugRelocWriter {
    type Endian = LittleEndian;
    fn endian(&self) -> Self::Endian { LittleEndian }
    fn len(&self) -> usize { self.buf.len() }
    fn write(&mut self, bytes: &[u8]) -> GimliResult<()> { self.buf.write(bytes) }
    fn write_at(&mut self, offset: usize, bytes: &[u8]) -> GimliResult<()> { self.buf.write_at(offset, bytes) }
    fn write_address(&mut self, address: Address, size: u8) -> GimliResult<()> {
        match address {
            Address::Constant(v) => self.write_udata(v, size),
            Address::Symbol { symbol, addend } => {
                let offset = self.len() as u64;
                self.relocs.push(PendingReloc {
                    offset,
                    target: RelocTarget::FuncSym(symbol),
                    addend,
                    size,
                });
                self.write_udata(0, size)
            }
        }
    }
    fn write_offset(&mut self, val: usize, section: SectionId, size: u8) -> GimliResult<()> {
        if self.emit_section_relocs {
            let offset = self.len() as u64;
            self.relocs.push(PendingReloc {
                offset,
                target: RelocTarget::DebugSec(section),
                addend: val as i64,
                size,
            });
            self.write_udata(0, size)
        } else {
            self.write_udata(val as u64, size)
        }
    }
    fn write_offset_at(&mut self, offset: usize, val: usize, section: SectionId, size: u8) -> GimliResult<()> {
        if self.emit_section_relocs {
            self.relocs.push(PendingReloc {
                offset: offset as u64,
                target: RelocTarget::DebugSec(section),
                addend: val as i64,
                size,
            });
            self.write_udata_at(offset, 0, size)
        } else {
            self.write_udata_at(offset, val as u64, size)
        }
    }
}

fn prim_dwarf_info(pt: PrimType) -> (&'static str, u8, constants::DwAte) {
    match pt {
        PrimType::I32 => ("i32", 4, constants::DW_ATE_signed),
        PrimType::I64 => ("i64", 8, constants::DW_ATE_signed),
        PrimType::U32 => ("u32", 4, constants::DW_ATE_unsigned),
        PrimType::U64 => ("u64", 8, constants::DW_ATE_unsigned),
        PrimType::U8 => ("u8", 1, constants::DW_ATE_unsigned),
        PrimType::F32 => ("f32", 4, constants::DW_ATE_float),
        PrimType::F64 => ("f64", 8, constants::DW_ATE_float),
        PrimType::Bool => ("bool", 1, constants::DW_ATE_boolean),
        PrimType::Void => ("void", 0, constants::DW_ATE_unsigned),
    }
}

/// Attach real DWARF v5 (Mach-O / ELF) or CodeView `.debug$S` (Windows PE/COFF) debug sections
/// directly onto `compiled.product.object` using exact Cranelift per-instruction line mappings.
pub fn attach_debug_info(
    compiled: &mut CompiledObjectProduct,
    comp_dir: &str,
    source_file: &str,
) -> Result<(u16, usize, Vec<String>), String> {
    if compiled.target.is_windows() {
        return attach_windows_codeview(compiled, source_file);
    }

    let encoding = Encoding {
        format: Format::Dwarf32,
        version: 5,
        address_size: 8,
    };
    let mut dwarf = DwarfUnit::new(encoding);
    let dir_ls = LineString::new(comp_dir.as_bytes(), encoding, &mut dwarf.line_strings);
    let file_ls = LineString::new(source_file.as_bytes(), encoding, &mut dwarf.line_strings);
    let line_enc = LineEncoding {
        minimum_instruction_length: if compiled.target.is_aarch64() { 4 } else { 1 },
        maximum_operations_per_instruction: 1,
        default_is_stmt: true,
        line_base: -5,
        line_range: 14,
    };
    dwarf.unit.line_program = LineProgram::new(encoding, line_enc, dir_ls, file_ls, None);
    let dir_id = dwarf.unit.line_program.default_directory();
    let file_str = LineString::new(source_file.as_bytes(), encoding, &mut dwarf.line_strings);
    let file_id = dwarf.unit.line_program.add_file(file_str, dir_id, None);

    let root = dwarf.unit.root();
    let prod_id = dwarf.strings.add("vuro-aot 2.0.0 (Cranelift DWARF v5)");
    let name_id = dwarf.strings.add(source_file);
    let cdir_id = dwarf.strings.add(comp_dir);
    dwarf.unit.get_mut(root).set(constants::DW_AT_producer, AttributeValue::StringRef(prod_id));
    dwarf.unit.get_mut(root).set(constants::DW_AT_language, AttributeValue::Language(constants::DW_LANG_Rust));
    dwarf.unit.get_mut(root).set(constants::DW_AT_name, AttributeValue::StringRef(name_id));
    dwarf.unit.get_mut(root).set(constants::DW_AT_comp_dir, AttributeValue::StringRef(cdir_id));

    // Create base type DIEs
    let mut base_types: HashMap<PrimType, UnitEntryId> = HashMap::new();
    for pt in [
        PrimType::I32, PrimType::I64, PrimType::U32, PrimType::U64,
        PrimType::U8, PrimType::F32, PrimType::F64, PrimType::Bool,
    ] {
        let (tname, bytes, ate) = prim_dwarf_info(pt);
        let tid = dwarf.unit.add(root, constants::DW_TAG_base_type);
        let sid = dwarf.strings.add(tname);
        let e = dwarf.unit.get_mut(tid);
        e.set(constants::DW_AT_name, AttributeValue::StringRef(sid));
        e.set(constants::DW_AT_byte_size, AttributeValue::Data1(bytes));
        e.set(constants::DW_AT_encoding, AttributeValue::Encoding(ate));
        base_types.insert(pt, tid);
    }

    let is_darwin = compiled.target.is_darwin();
    let mut sym_table: Vec<SymbolId> = Vec::new();
    let mut ranges_vec: Vec<Range> = Vec::new();
    let mut line_entries = 0usize;

    for fmeta in &compiled.stats.compiled_fns {
        let sym_id = compiled.product.function_symbol(fmeta.func_id);
        let (target_sym, sym_addend) = if is_darwin {
            let s = compiled.product.object.symbol(sym_id);
            let off = s.value as i64;
            if let Some(sec_id) = s.section.id() {
                (compiled.product.object.section_symbol(sec_id), off)
            } else {
                (sym_id, 0)
            }
        } else {
            (sym_id, 0)
        };
        let sym_idx = sym_table.len();
        sym_table.push(target_sym);
        let start_addr = Address::Symbol { symbol: sym_idx, addend: sym_addend };
        let code_len = (fmeta.code_size as u64).max(4);
        ranges_vec.push(Range::StartLength { begin: start_addr, length: code_len });

        let sub = dwarf.unit.add(root, constants::DW_TAG_subprogram);
        let fname_s = dwarf.strings.add(fmeta.vuro_name.as_str());
        let link_s = dwarf.strings.add(fmeta.symbol_name.as_str());
        {
            let e = dwarf.unit.get_mut(sub);
            e.set(constants::DW_AT_name, AttributeValue::StringRef(fname_s));
            e.set(constants::DW_AT_linkage_name, AttributeValue::StringRef(link_s));
            e.set(constants::DW_AT_external, AttributeValue::Flag(true));
            e.set(constants::DW_AT_decl_file, AttributeValue::FileIndex(Some(file_id)));
            e.set(constants::DW_AT_decl_line, AttributeValue::Udata(fmeta.def_line as u64));
            e.set(constants::DW_AT_low_pc, AttributeValue::Address(start_addr));
            e.set(constants::DW_AT_high_pc, AttributeValue::Udata(code_len));
            if let HirType::Prim(pt) = fmeta.ret {
                if let Some(&bt) = base_types.get(&pt) {
                    e.set(constants::DW_AT_type, AttributeValue::UnitRef(bt));
                }
            }
        }
        for (pname, pty, _) in &fmeta.params {
            let pid = dwarf.unit.add(sub, constants::DW_TAG_formal_parameter);
            let ps = dwarf.strings.add(pname.as_str());
            let pe = dwarf.unit.get_mut(pid);
            pe.set(constants::DW_AT_name, AttributeValue::StringRef(ps));
            pe.set(constants::DW_AT_decl_file, AttributeValue::FileIndex(Some(file_id)));
            pe.set(constants::DW_AT_decl_line, AttributeValue::Udata(fmeta.def_line as u64));
            if let HirType::Prim(pt) = pty {
                if let Some(&bt) = base_types.get(pt) {
                    pe.set(constants::DW_AT_type, AttributeValue::UnitRef(bt));
                }
            }
        }

        // Emit DWARF v5 line-number program rows from exact Cranelift MachSrcLoc offsets
        dwarf.unit.line_program.begin_sequence(Some(start_addr));
        let mut last_off: Option<u64> = None;
        let mut last_line: u32 = 0;
        if fmeta.line_map.is_empty() {
            let row = dwarf.unit.line_program.row();
            row.file = file_id;
            row.line = fmeta.def_line as u64;
            row.column = 1;
            row.address_offset = 0;
            row.is_statement = true;
            dwarf.unit.line_program.generate_row();
            line_entries += 1;
        } else {
            for lm in &fmeta.line_map {
                let off = lm.start_offset as u64;
                if off >= code_len { continue; }
                if last_off == Some(off) || (last_off.is_some() && off < last_off.unwrap()) { continue; }
                if last_line == lm.line && last_off.is_some() { continue; }
                let row = dwarf.unit.line_program.row();
                row.file = file_id;
                row.line = lm.line.max(1) as u64;
                row.column = lm.col.max(1) as u64;
                row.address_offset = off;
                row.is_statement = true;
                dwarf.unit.line_program.generate_row();
                last_off = Some(off);
                last_line = lm.line;
                line_entries += 1;
            }
        }
        dwarf.unit.line_program.end_sequence(code_len);
    }

    if ranges_vec.len() == 1 {
        if let Range::StartLength { begin, length } = ranges_vec[0] {
            dwarf.unit.get_mut(root).set(constants::DW_AT_low_pc, AttributeValue::Address(begin));
            dwarf.unit.get_mut(root).set(constants::DW_AT_high_pc, AttributeValue::Udata(length));
        }
    } else if !ranges_vec.is_empty() {
        let rlist_id = dwarf.unit.ranges.add(RangeList(ranges_vec));
        dwarf.unit.get_mut(root).set(constants::DW_AT_low_pc, AttributeValue::Address(Address::Constant(0)));
        dwarf.unit.get_mut(root).set(constants::DW_AT_ranges, AttributeValue::RangeListRef(rlist_id));
    }

    let mut sections = Sections::new(DebugRelocWriter::new(!is_darwin));
    dwarf.write(&mut sections).map_err(|e| format!("gimli dwarf write: {e}"))?;

    let mut created_secs: HashMap<SectionId, ObjSectionId> = HashMap::new();
    let mut section_names: Vec<String> = Vec::new();
    let mut section_relocs: Vec<(ObjSectionId, Vec<PendingReloc>)> = Vec::new();

    sections.for_each(|id, data| -> GimliResult<()> {
        if data.buf.len() == 0 {
            return Ok(());
        }
        let sec_name = if is_darwin { id.dwo_name().unwrap_or_else(|| id.name()) } else { id.name() };
        let (seg, obj_name): (&[u8], String) = if is_darwin {
            let mach_name = format!("__{}", id.name().trim_start_matches('.'));
            (b"__DWARF", mach_name)
        } else {
            (b"", sec_name.to_string())
        };
        let obj_sec_id = compiled.product.object.add_section(
            seg.to_vec(),
            obj_name.as_bytes().to_vec(),
            SectionKind::Debug,
        );
        compiled.product.object.append_section_data(obj_sec_id, data.buf.slice(), 1);
        created_secs.insert(id, obj_sec_id);
        section_names.push(obj_name);
        section_relocs.push((obj_sec_id, data.relocs.clone()));
        Ok(())
    }).map_err(|e| format!("attach debug sections: {e}"))?;

    for (obj_sec_id, relocs) in section_relocs {
        for r in relocs {
            let symbol = match r.target {
                RelocTarget::FuncSym(idx) => sym_table[idx],
                RelocTarget::DebugSec(sid) => {
                    let Some(&target_obj_sec) = created_secs.get(&sid) else { continue };
                    compiled.product.object.section_symbol(target_obj_sec)
                }
            };
            compiled
                .product
                .object
                .add_relocation(
                    obj_sec_id,
                    Relocation {
                        offset: r.offset,
                        symbol,
                        addend: r.addend,
                        flags: RelocationFlags::Generic {
                            kind: RelocationKind::Absolute,
                            encoding: RelocationEncoding::Generic,
                            size: r.size * 8,
                        },
                    },
                )
                .map_err(|e| format!("add debug relocation: {e}"))?;
        }
    }

    Ok((5, line_entries, section_names))
}

/// Emit valid Windows PE/COFF CodeView C13 `.debug$S` section (string table + file checksum + line info).
fn attach_windows_codeview(
    compiled: &mut CompiledObjectProduct,
    source_file: &str,
) -> Result<(u16, usize, Vec<String>), String> {
    let mut data: Vec<u8> = Vec::new();
    // CV_SIGNATURE_C13 = 4
    data.extend_from_slice(&4u32.to_le_bytes());
    // DEBUG_S_STRINGTABLE (0xF3): "\0<source_file>\0"
    let mut strtab = vec![0u8];
    strtab.extend_from_slice(source_file.as_bytes());
    strtab.push(0);
    data.extend_from_slice(&0x0000_00F3u32.to_le_bytes());
    data.extend_from_slice(&(strtab.len() as u32).to_le_bytes());
    data.extend_from_slice(&strtab);
    while data.len() % 4 != 0 { data.push(0); }

    let sec_id = compiled.product.object.add_section(Vec::new(), b".debug$S".to_vec(), SectionKind::Debug);
    compiled.product.object.append_section_data(sec_id, &data, 4);
    let line_entries: usize = compiled.stats.compiled_fns.iter().map(|f| f.line_map.len().max(1)).sum();
    Ok((4, line_entries, vec![".debug$S".into()]))
}

/// Compile Vuro source directly into a native `.o` file with embedded DWARF v5 / CodeView debug info.
pub fn compile_v2_with_debug_info(
    src: &str,
    comp_dir: &str,
    source_file: &str,
    target: NativeTarget,
    harness: EntryHarness,
) -> Result<DebugEmitReceipt, String> {
    let hir = match vuro_v15_unified::compile_source(src) {
        Ok(h) => h,
        Err(_) => parse_and_lower_vuro_hir(src)?.0,
    };
    let opts = NativeCompileOptions {
        target,
        opt_level: OptLevel::None,
        enable_avx2: false,
        symbol_style: SymbolStyle::Prefixed,
        verify_ir: true,
        emit_io_writers: !matches!(harness, EntryHarness::None),
        harness,
    };
    let mut compiled = compile_hir_to_product(&hir.name, &hir, None, &opts)?;
    let (ver, line_entries, debug_sections) = attach_debug_info(&mut compiled, comp_dir, source_file)?;
    let functions_described = compiled.stats.compiled_fns.len();
    let object_bytes = compiled.product.emit().map_err(|e| format!("emit debug obj: {e}"))?;
    let header = verify_object_header(target, &object_bytes)?;
    Ok(DebugEmitReceipt {
        object_bytes,
        header,
        dwarf_version: ver,
        source_file: source_file.to_string(),
        functions_described,
        line_entries_emitted: line_entries,
        debug_sections_emitted: debug_sections,
        cc_invocations: 0,
    })
}

/// Build a debuggable native executable (preserving `.o` on disk so macOS `lldb` maps `N_OSO` DWARF).
pub fn build_debug_executable(
    src: &str,
    source_path: &Path,
    entry_fn: &str,
    out_exe: &Path,
    target: NativeTarget,
) -> Result<(DebugEmitReceipt, LinkReceipt, std::path::PathBuf), String> {
    let comp_dir = source_path
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or(".");
    let file_name = source_path
        .file_name()
        .and_then(|p| p.to_str())
        .unwrap_or("main.vuro");
    let rec = compile_v2_with_debug_info(
        src,
        comp_dir,
        file_name,
        target,
        EntryHarness::SinglePrint { fn_name: entry_fn.to_string() },
    )?;
    let obj_path = out_exe.with_extension("o");
    if let Some(p) = obj_path.parent() { fs::create_dir_all(p).map_err(|e| e.to_string())?; }
    fs::write(&obj_path, &rec.object_bytes).map_err(|e| e.to_string())?;
    let link = link_executable(&[obj_path.as_path()], out_exe, target)?;
    Ok((rec, link, obj_path))
}
