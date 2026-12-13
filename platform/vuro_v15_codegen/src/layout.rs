// SPDX-License-Identifier: Apache-2.0
//! Shared ABI layouts, Wasm32 value-type mapping, and `CheckReport` proof-elision index.

use std::collections::{BTreeMap, HashMap, HashSet};
use linear_contract_checker::{CheckKind, CheckReport, CheckStatus};
use vuro_v15_unified::{align_up, HirEnum, HirModule, HirStruct, HirType, PrimType, Span};

/// WebAssembly 1.0 MVP value types.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmValType {
    I32 = 0x7F,
    I64 = 0x7E,
    F32 = 0x7D,
    F64 = 0x7C,
}

impl WasmValType {
    pub const fn byte(self) -> u8 { self as u8 }
}

/// Maps any unified Vuro v1.5 `HirType` to its Wasm32 scalar or linear-memory pointer value type.
pub fn hir_to_wasm_valtype(ty: &HirType) -> Option<WasmValType> {
    match ty {
        HirType::Prim(PrimType::Void) => None,
        HirType::Prim(PrimType::I32 | PrimType::U32 | PrimType::U8 | PrimType::Bool) => Some(WasmValType::I32),
        HirType::Prim(PrimType::I64 | PrimType::U64) | HirType::Handle(_) => Some(WasmValType::I64),
        HirType::Prim(PrimType::F32) => Some(WasmValType::F32),
        HirType::Prim(PrimType::F64) => Some(WasmValType::F64),
        HirType::Struct(_) | HirType::Enum(_) | HirType::Table(_) | HirType::Pool(_)
        | HirType::Slice(_) | HirType::Buffer | HirType::SharedSlice(_) => Some(WasmValType::I32),
    }
}

/// True iff `ty` is passed/stored as a direct register scalar (vs a linear-memory aggregate or header).
pub fn is_scalar_type(ty: &HirType) -> bool {
    matches!(ty, HirType::Prim(_) | HirType::Handle(_))
}

/// True iff `ty` is an inline value-copied aggregate (`Struct` or `Enum`).
pub fn is_aggregate_type(ty: &HirType) -> bool {
    matches!(ty, HirType::Struct(_) | HirType::Enum(_))
}

/// True iff `ty` is a heap container descriptor (`Table`, `Pool`, `Slice`, `Buffer`, `SharedSlice`).
pub fn is_container_type(ty: &HirType) -> bool {
    matches!(ty, HirType::Table(_) | HirType::Pool(_) | HirType::Slice(_) | HirType::Buffer | HirType::SharedSlice(_))
}

/// Codegen telemetry recorded by both Tier C1 (Wasm32) and Tier C2 (C11).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodegenStats {
    pub elided_bounds_checks: usize,
    pub runtime_bounds_checks: usize,
    pub elided_div_checks: usize,
    pub runtime_div_checks: usize,
    pub emitted_functions: usize,
    pub stripped_functions: usize,
}

/// Indexed static proof decisions extracted from `linear_contract_checker::CheckReport`.
/// A site `(fn_name, kind, line, col)` is elided ONLY when >= 1 site exists and ALL sites
/// at that exact source coordinate are `CheckStatus::StaticProven` with `can_elide_runtime_check`.
#[derive(Debug, Clone, Default)]
pub struct ProofIndex {
    bounds_elidable: HashSet<(String, u32, u32)>,
    div_elidable: HashSet<(String, u32, u32)>,
}

impl ProofIndex {
    pub fn from_report(report: Option<&CheckReport>) -> Self {
        let Some(rep) = report else { return Self::default() };
        let mut bounds_map: HashMap<(String, u32, u32), bool> = HashMap::new();
        let mut div_map: HashMap<(String, u32, u32), bool> = HashMap::new();
        for site in &rep.sites {
            let key = (site.fn_name.clone(), site.line, site.col);
            let ok = site.status == CheckStatus::StaticProven && site.can_elide_runtime_check;
            match site.kind {
                CheckKind::Bounds => {
                    bounds_map.entry(key).and_modify(|v| *v = *v && ok).or_insert(ok);
                }
                CheckKind::Divisor => {
                    div_map.entry(key).and_modify(|v| *v = *v && ok).or_insert(ok);
                }
                _ => {}
            }
        }
        Self {
            bounds_elidable: bounds_map.into_iter().filter(|(_, ok)| *ok).map(|(k, _)| k).collect(),
            div_elidable: div_map.into_iter().filter(|(_, ok)| *ok).map(|(k, _)| k).collect(),
        }
    }

    pub fn can_elide_bounds(&self, fn_name: &str, span: Span) -> bool {
        self.bounds_elidable.contains(&(fn_name.to_string(), span.line, span.col))
    }

    pub fn can_elide_div(&self, fn_name: &str, span: Span) -> bool {
        self.div_elidable.contains(&(fn_name.to_string(), span.line, span.col))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldLayout {
    pub name: String,
    pub ty: HirType,
    pub offset: u32,
    pub size: u32,
    pub align: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructLayout {
    pub name: String,
    pub fields: Vec<FieldLayout>,
    pub size: u32,
    pub align: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantLayout {
    pub name: String,
    pub tag: u32,
    pub payload_fields: Vec<(HirType, u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumLayout {
    pub name: String,
    pub variants: Vec<VariantLayout>,
    pub payload_offset: u32,
    pub size: u32,
    pub align: u32,
}

/// Deterministic linear-memory layout table for all structs and enums in a `HirModule`.
#[derive(Debug, Clone)]
pub struct LayoutTable {
    pub structs: BTreeMap<String, StructLayout>,
    pub enums: BTreeMap<String, EnumLayout>,
}

impl LayoutTable {
    pub fn build(module: &HirModule) -> Self {
        let mut table = Self { structs: BTreeMap::new(), enums: BTreeMap::new() };
        let struct_map: HashMap<&str, &HirStruct> = module.structs.iter().map(|s| (s.name.as_str(), s)).collect();
        let enum_map: HashMap<&str, &HirEnum> = module.enums.iter().map(|e| (e.name.as_str(), e)).collect();
        let mut visiting = HashSet::new();
        for s in &module.structs {
            table.compute_struct(&s.name, &struct_map, &enum_map, &mut visiting);
        }
        for e in &module.enums {
            table.compute_enum(&e.name, &struct_map, &enum_map, &mut visiting);
        }
        table
    }

    pub fn type_size_align(&self, ty: &HirType) -> (u32, u32) {
        match ty {
            HirType::Prim(p) => (p.byte_size(), p.align()),
            HirType::Handle(_) => (8, 8),
            HirType::Struct(n) => self.structs.get(n).map(|l| (l.size, l.align)).unwrap_or((4, 4)),
            HirType::Enum(n) => self.enums.get(n).map(|l| (l.size, l.align)).unwrap_or((8, 4)),
            HirType::Table(_) | HirType::Pool(_) | HirType::Slice(_) | HirType::Buffer | HirType::SharedSlice(_) => (4, 4),
        }
    }

    pub fn type_size(&self, ty: &HirType) -> u32 { self.type_size_align(ty).0 }

    /// Resolve a dotted field path (`["pos", "x"]`) inside `struct_name` into `(byte_offset, leaf_ty)`.
    pub fn nested_field(&self, struct_name: &str, path: &[String]) -> Option<(u32, HirType)> {
        let mut cur_struct = struct_name.to_string();
        let mut total_off = 0u32;
        for (i, seg) in path.iter().enumerate() {
            let sl = self.structs.get(&cur_struct)?;
            let fl = sl.fields.iter().find(|f| f.name == *seg)?;
            total_off += fl.offset;
            if i + 1 == path.len() {
                return Some((total_off, fl.ty.clone()));
            }
            if let HirType::Struct(next) = &fl.ty {
                cur_struct = next.clone();
            } else {
                return None;
            }
        }
        None
    }

    fn size_align_rec(
        &mut self,
        ty: &HirType,
        structs: &HashMap<&str, &HirStruct>,
        enums: &HashMap<&str, &HirEnum>,
        visiting: &mut HashSet<String>,
    ) -> (u32, u32) {
        match ty {
            HirType::Prim(p) => (p.byte_size(), p.align()),
            HirType::Handle(_) => (8, 8),
            HirType::Struct(n) => {
                self.compute_struct(n, structs, enums, visiting);
                self.structs.get(n).map(|l| (l.size, l.align)).unwrap_or((4, 4))
            }
            HirType::Enum(n) => {
                self.compute_enum(n, structs, enums, visiting);
                self.enums.get(n).map(|l| (l.size, l.align)).unwrap_or((8, 4))
            }
            _ => (4, 4),
        }
    }

    fn compute_struct(
        &mut self,
        name: &str,
        structs: &HashMap<&str, &HirStruct>,
        enums: &HashMap<&str, &HirEnum>,
        visiting: &mut HashSet<String>,
    ) {
        if self.structs.contains_key(name) || !visiting.insert(format!("S:{}", name)) {
            return;
        }
        let Some(st) = structs.get(name) else { return };
        let (mut fields, mut off, mut max_align) = (Vec::with_capacity(st.fields.len()), 0u32, 1u32);
        for f in &st.fields {
            let (sz, al) = self.size_align_rec(&f.ty, structs, enums, visiting);
            off = align_up(off, al);
            max_align = max_align.max(al);
            fields.push(FieldLayout { name: f.name.clone(), ty: f.ty.clone(), offset: off, size: sz, align: al });
            off += sz;
        }
        let size = align_up(off, max_align).max(1);
        self.structs.insert(name.to_string(), StructLayout { name: name.to_string(), fields, size, align: max_align });
        visiting.remove(&format!("S:{}", name));
    }

    fn compute_enum(
        &mut self,
        name: &str,
        structs: &HashMap<&str, &HirStruct>,
        enums: &HashMap<&str, &HirEnum>,
        visiting: &mut HashSet<String>,
    ) {
        if self.enums.contains_key(name) || !visiting.insert(format!("E:{}", name)) {
            return;
        }
        let Some(en) = enums.get(name) else { return };
        let mut max_align = 4u32;
        let mut variant_sizes = Vec::with_capacity(en.variants.len());
        for v in &en.variants {
            let mut items = Vec::with_capacity(v.payload.len());
            for pty in &v.payload {
                let (sz, al) = self.size_align_rec(pty, structs, enums, visiting);
                max_align = max_align.max(al);
                items.push((pty.clone(), sz, al));
            }
            variant_sizes.push((v, items));
        }
        let payload_offset = align_up(4, max_align);
        let (mut variants, mut max_end) = (Vec::with_capacity(en.variants.len()), payload_offset);
        for (v, items) in variant_sizes {
            let (mut off, mut pfields) = (payload_offset, Vec::with_capacity(items.len()));
            for (pty, sz, al) in items {
                off = align_up(off, al);
                pfields.push((pty, off, sz));
                off += sz;
            }
            max_end = max_end.max(off);
            variants.push(VariantLayout { name: v.name.clone(), tag: v.tag, payload_fields: pfields });
        }
        let size = align_up(max_end, max_align).max(4);
        self.enums.insert(name.to_string(), EnumLayout {
            name: name.to_string(), variants, payload_offset, size, align: max_align,
        });
        visiting.remove(&format!("E:{}", name));
    }
}
