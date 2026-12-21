// SPDX-License-Identifier: Apache-2.0
//! Typed, monomorphized, Auto-SoA VuroHIR v1.5 and Anti-Cartesian Law verifier.

use std::collections::{BTreeMap, HashSet};
use crate::ast::{BinOp, EffectKind, UnaryOp, VerifyMode};
use crate::diag::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimType { I32, I64, U32, U64, U8, F32, F64, Bool, Void }

impl PrimType {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "i32" => Some(Self::I32), "i64" => Some(Self::I64), "u32" => Some(Self::U32),
            "u64" => Some(Self::U64), "u8" => Some(Self::U8), "f32" => Some(Self::F32),
            "f64" => Some(Self::F64), "bool" => Some(Self::Bool), "void" => Some(Self::Void),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::I32 => "i32", Self::I64 => "i64", Self::U32 => "u32", Self::U64 => "u64",
            Self::U8 => "u8", Self::F32 => "f32", Self::F64 => "f64", Self::Bool => "bool", Self::Void => "void",
        }
    }
    pub fn byte_size(self) -> u32 {
        match self { Self::U8 | Self::Bool => 1, Self::I32 | Self::U32 | Self::F32 => 4, Self::I64 | Self::U64 | Self::F64 => 8, Self::Void => 0 }
    }
    pub fn align(self) -> u32 { self.byte_size().max(1) }
    pub fn is_int(self) -> bool { matches!(self, Self::I32 | Self::I64 | Self::U32 | Self::U64 | Self::U8) }
    pub fn is_float(self) -> bool { matches!(self, Self::F32 | Self::F64) }
    pub fn is_numeric(self) -> bool { self.is_int() || self.is_float() }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HirType {
    Prim(PrimType), Struct(String), Enum(String), Table(String),
    Pool(Box<HirType>), Handle(Box<HirType>), Slice(Box<HirType>), Buffer, SharedSlice(Box<HirType>),
}

impl HirType {
    pub fn display_name(&self) -> String {
        match self {
            Self::Prim(p) => p.name().to_string(),
            Self::Struct(n) | Self::Enum(n) => n.clone(),
            Self::Table(n) => format!("Table<{}>", n),
            Self::Pool(t) => format!("Pool<{}>", t.display_name()),
            Self::Handle(t) => format!("Handle<{}>", t.display_name()),
            Self::Slice(t) => format!("Slice<{}>", t.display_name()),
            Self::Buffer => "Buffer<u8>".into(),
            Self::SharedSlice(t) => format!("SharedSlice<{}>", t.display_name()),
        }
    }
    pub fn mangle(&self) -> String {
        match self {
            Self::Prim(p) => p.name().to_string(),
            Self::Struct(n) | Self::Enum(n) => n.clone(),
            Self::Table(n) => format!("Table_{}", n),
            Self::Pool(t) => format!("Pool_{}", t.mangle()),
            Self::Handle(t) => format!("Handle_{}", t.mangle()),
            Self::Slice(t) => format!("Slice_{}", t.mangle()),
            Self::Buffer => "Buffer_u8".into(),
            Self::SharedSlice(t) => format!("SharedSlice_{}", t.mangle()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoaColumn {
    pub path: String, pub segments: Vec<String>, pub ty: HirType,
    pub byte_offset: u32, pub byte_size: u32, pub align: u32, pub col_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoaLayout { pub struct_name: String, pub columns: Vec<SoaColumn>, pub total_row_bytes: u32, pub max_align: u32 }

impl SoaLayout {
    pub fn column_paths(&self) -> Vec<&str> { self.columns.iter().map(|c| c.path.as_str()).collect() }
    pub fn find_column(&self, path: &str) -> Option<&SoaColumn> { self.columns.iter().find(|c| c.path == path) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirField { pub name: String, pub ty: HirType }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirStruct { pub name: String, pub fields: Vec<HirField>, pub soa_layout: Option<SoaLayout>, pub is_recursive: bool, pub span: Span }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirVariant { pub name: String, pub tag: u32, pub payload: Vec<HirType> }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirEnum { pub name: String, pub variants: Vec<HirVariant>, pub is_recursive: bool, pub byte_size: u32, pub align: u32, pub span: Span }

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FnAttrs {
    pub shader_workgroup: Option<u32>, pub export: Option<String>,
    pub verify: Option<VerifyMode>, pub fast_math: bool, pub is_lifted_closure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HirParam { pub name: String, pub ty: HirType, pub is_inout: bool, pub is_mut: bool }

#[derive(Debug, Clone, PartialEq)]
pub struct HirExternFn { pub abi: Option<String>, pub name: String, pub params: Vec<HirParam>, pub ret: HirType, pub effect: EffectKind, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub struct HirFn {
    pub name: String, pub params: Vec<HirParam>, pub ret: HirType, pub effect: EffectKind,
    pub attrs: FnAttrs, pub preconditions: Vec<HirExpr>, pub body: Vec<HirStmt>, pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReduceOp { Sum, Max }

/// Built-in pure mathematical intrinsics (0 host imports; user `fn` always shadows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MathOp { Sqrt, Abs, Min, Max, Floor, Ceil, Clamp, Sin, Cos, Atan2, Exp, Fract, Mix, Smoothstep, FastSin, FastCos, PackRgba8 }

impl MathOp {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "sqrt" => Self::Sqrt, "abs" => Self::Abs, "min" => Self::Min, "max" => Self::Max,
            "floor" => Self::Floor, "ceil" => Self::Ceil, "clamp" => Self::Clamp, "sin" => Self::Sin,
            "cos" => Self::Cos, "atan2" => Self::Atan2, "exp" => Self::Exp, "fract" => Self::Fract,
            "mix" => Self::Mix, "smoothstep" => Self::Smoothstep, "fast_sin" => Self::FastSin,
            "fast_cos" => Self::FastCos, "pack_rgba8" => Self::PackRgba8, _ => return None,
        })
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sqrt => "sqrt", Self::Abs => "abs", Self::Min => "min", Self::Max => "max",
            Self::Floor => "floor", Self::Ceil => "ceil", Self::Clamp => "clamp", Self::Sin => "sin",
            Self::Cos => "cos", Self::Atan2 => "atan2", Self::Exp => "exp", Self::Fract => "fract",
            Self::Mix => "mix", Self::Smoothstep => "smoothstep", Self::FastSin => "fast_sin",
            Self::FastCos => "fast_cos", Self::PackRgba8 => "pack_rgba8",
        }
    }
    pub const fn arity(self) -> usize {
        match self {
            Self::Min | Self::Max | Self::Atan2 => 2,
            Self::Clamp | Self::Mix | Self::Smoothstep => 3,
            Self::PackRgba8 => 4, _ => 1,
        }
    }
    pub const fn supports_int(self) -> bool { matches!(self, Self::Abs | Self::Min | Self::Max | Self::Clamp) }
}

#[derive(Debug, Clone, PartialEq)]
pub enum HirPattern {
    Wildcard, Binding(String), IntLit(i64), BoolLit(bool),
    Variant { variant: String, tag: u32, bindings: Vec<HirPattern> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirMatchArm { pub pattern: HirPattern, pub body: Vec<HirStmt>, pub value: Option<HirExpr>, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub enum HirStmt {
    Let { name: String, is_mut: bool, ty: HirType, value: HirExpr, span: Span },
    Assign { name: String, value: HirExpr, span: Span },
    FieldSet { var: String, path: Vec<String>, value: HirExpr, span: Span },
    IndexSet { target: String, target_ty: HirType, index: HirExpr, value: HirExpr, span: Span },
    TableColSet { table: String, struct_name: String, col_path: String, col_index: usize, index: HirExpr, value: HirExpr, span: Span },
    TableRowSet { table: String, struct_name: String, index: HirExpr, value: HirExpr, span: Span },
    If { cond: HirExpr, then_body: Vec<HirStmt>, else_body: Vec<HirStmt>, span: Span },
    ForRange { var: String, var_ty: PrimType, start: HirExpr, end: HirExpr, inclusive: bool, body: Vec<HirStmt>, span: Span },
    While { cond: HirExpr, body: Vec<HirStmt>, span: Span },
    Match { scrutinee: HirExpr, arms: Vec<HirMatchArm>, span: Span },
    Return { value: Option<HirExpr>, span: Span },
    Lease { targets: Vec<String>, body: Vec<HirStmt>, span: Span },
    Pre { cond: HirExpr, span: Span },
    /// Pre-reserved v2.0 async suspension slot (checked by Anti-Cartesian Laws 2 & 3).
    AwaitSlot { expr: Option<HirExpr>, span: Span },
    ExprStmt { expr: HirExpr, span: Span },
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirExpr { pub kind: HirExprKind, pub ty: HirType, pub span: Span }

macro_rules! walk_hir_children {
    ($kind:expr, $f:expr, $opt:ident) => {
        match $kind {
            HirExprKind::Unary { expr: e, .. } | HirExprKind::Cast { expr: e, .. }
            | HirExprKind::FieldGet { base: e, .. } | HirExprKind::TableNew { capacity: e, .. }
            | HirExprKind::TablePush { value: e, .. } | HirExprKind::TableColGet { index: e, .. }
            | HirExprKind::TableRowGet { index: e, .. } | HirExprKind::PoolNew { capacity: e, .. }
            | HirExprKind::PoolAlloc { value: e, .. } | HirExprKind::PoolGet { handle: e, .. }
            | HirExprKind::PoolFree { handle: e, .. } | HirExprKind::SliceNew { len: e, .. }
            | HirExprKind::SliceLen { slice: e } | HirExprKind::BufferNew { capacity: e }
            | HirExprKind::BufferPush { byte: e, .. } | HirExprKind::BufferLen { buffer: e }
            | HirExprKind::SharedSliceNew { len: e, .. } | HirExprKind::SharedAtomicLoad { index: e, .. }
            | HirExprKind::Reduce { source: e, .. } => $f(e),
            HirExprKind::Binary { lhs: a, rhs: b, .. } | HirExprKind::PoolSet { handle: a, value: b, .. }
            | HirExprKind::SliceGet { slice: a, index: b } | HirExprKind::BufferGet { buffer: a, index: b }
            | HirExprKind::SharedAtomicAdd { index: a, value: b, .. }
            | HirExprKind::SharedAtomicStore { index: a, value: b, .. } => { $f(a); $f(b); }
            HirExprKind::Call { args, .. } | HirExprKind::Intrinsic { args, .. } | HirExprKind::EnumInit { payload: args, .. } => { for a in args { $f(a); } }
            HirExprKind::StructInit { fields, .. } => { for (_, v) in fields { $f(v); } }
            HirExprKind::HigherOrderMap { source, captures, .. } | HirExprKind::HigherOrderFilter { source, captures, .. } => {
                $f(source); for c in captures { $f(c); }
            }
            HirExprKind::HigherOrderReduce { source, init, captures, .. } => { $f(source); $f(init); for c in captures { $f(c); } }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => { $f(cond); $f(then_expr); $f(else_expr); }
            HirExprKind::MatchExpr { scrutinee, arms } => { $f(scrutinee); for a in arms { if let Some(v) = a.value.$opt() { $f(v); } } }
            HirExprKind::BlockExpr { tail, .. } => { if let Some(t) = tail { $f(t); } }
            _ => {}
        }
    };
}

impl HirExpr {
    pub fn new(kind: HirExprKind, ty: HirType, span: Span) -> Self { Self { kind, ty, span } }
    pub fn for_each_child<'a>(&'a self, f: &mut impl FnMut(&'a HirExpr)) { walk_hir_children!(&self.kind, f, as_ref); }
    pub fn for_each_child_mut(&mut self, f: &mut impl FnMut(&mut HirExpr)) { walk_hir_children!(&mut self.kind, f, as_mut); }
}

#[derive(Debug, Clone, PartialEq)]
pub enum HirExprKind {
    IntLit(i64), UIntLit(u64), FloatLit(f64), BoolLit(bool), VoidLit, Var(String),
    Unary { op: UnaryOp, expr: Box<HirExpr> },
    Binary { op: BinOp, lhs: Box<HirExpr>, rhs: Box<HirExpr> },
    Cast { expr: Box<HirExpr>, to: PrimType },
    Call { callee: String, args: Vec<HirExpr>, is_extern: bool },
    Intrinsic { op: MathOp, args: Vec<HirExpr> },
    StructInit { struct_name: String, fields: Vec<(String, HirExpr)> },
    FieldGet { base: Box<HirExpr>, field: String },
    EnumInit { enum_name: String, variant: String, tag: u32, payload: Vec<HirExpr> },
    TableNew { struct_name: String, capacity: Box<HirExpr> },
    TablePush { table: String, value: Box<HirExpr> },
    TableLen { table: String },
    TableColGet { table: String, struct_name: String, col_path: String, col_index: usize, index: Box<HirExpr> },
    TableRowGet { table: String, struct_name: String, index: Box<HirExpr> },
    TableColSlice { table: String, struct_name: String, col_path: String, col_index: usize, elem_ty: HirType },
    PoolNew { elem_ty: HirType, capacity: Box<HirExpr> },
    PoolAlloc { pool: String, value: Box<HirExpr> },
    PoolGet { pool: String, handle: Box<HirExpr> },
    PoolSet { pool: String, handle: Box<HirExpr>, value: Box<HirExpr> },
    PoolFree { pool: String, handle: Box<HirExpr> },
    PoolLen { pool: String },
    SliceNew { elem_ty: HirType, len: Box<HirExpr> },
    SliceGet { slice: Box<HirExpr>, index: Box<HirExpr> },
    SliceLen { slice: Box<HirExpr> },
    BufferNew { capacity: Box<HirExpr> },
    BufferPush { buffer: String, byte: Box<HirExpr> },
    BufferGet { buffer: Box<HirExpr>, index: Box<HirExpr> },
    BufferLen { buffer: Box<HirExpr> },
    SharedSliceNew { elem_ty: HirType, len: Box<HirExpr> },
    SharedAtomicAdd { target: String, index: Box<HirExpr>, value: Box<HirExpr> },
    SharedAtomicLoad { target: String, index: Box<HirExpr> },
    SharedAtomicStore { target: String, index: Box<HirExpr>, value: Box<HirExpr> },
    SharedLen { target: String },
    Reduce { op: ReduceOp, source: Box<HirExpr> },
    HigherOrderMap { source: Box<HirExpr>, lifted_fn: String, captures: Vec<HirExpr> },
    HigherOrderFilter { source: Box<HirExpr>, lifted_fn: String, captures: Vec<HirExpr> },
    HigherOrderReduce { source: Box<HirExpr>, init: Box<HirExpr>, lifted_fn: String, captures: Vec<HirExpr> },
    IfExpr { cond: Box<HirExpr>, then_expr: Box<HirExpr>, else_expr: Box<HirExpr> },
    MatchExpr { scrutinee: Box<HirExpr>, arms: Vec<HirMatchArm> },
    BlockExpr { stmts: Vec<HirStmt>, tail: Option<Box<HirExpr>> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct HirModule {
    pub name: String, pub structs: Vec<HirStruct>, pub enums: Vec<HirEnum>,
    pub externs: Vec<HirExternFn>, pub functions: Vec<HirFn>, pub soa_layouts: BTreeMap<String, SoaLayout>,
    pub warnings: Vec<Diagnostic>,
}

impl HirModule {
    pub fn find_fn(&self, name: &str) -> Option<&HirFn> { self.functions.iter().find(|f| f.name == name) }
    pub fn find_struct(&self, name: &str) -> Option<&HirStruct> { self.structs.iter().find(|s| s.name == name) }
    pub fn find_enum(&self, name: &str) -> Option<&HirEnum> { self.enums.iter().find(|e| e.name == name) }
    pub fn soa_layout(&self, struct_name: &str) -> Option<&SoaLayout> { self.soa_layouts.get(struct_name) }
}

pub fn align_up(offset: u32, align: u32) -> u32 {
    if align <= 1 { offset } else { (offset + align - 1) & !(align - 1) }
}

/// Compute recursive flat-struct Auto-SoA column layout with exact byte offsets & alignments.
pub fn compute_soa_layout(
    struct_name: &str,
    structs: &BTreeMap<String, HirStruct>,
    enums: &BTreeMap<String, HirEnum>,
    span: Span,
) -> Result<SoaLayout, Diagnostic> {
    let (mut columns, mut visiting, mut prefix) = (Vec::new(), HashSet::new(), Vec::new());
    let (mut offset, mut max_align) = (0u32, 1u32);
    flatten_type(&HirType::Struct(struct_name.into()), structs, enums, &mut visiting, &mut prefix, &mut columns, &mut offset, &mut max_align, span)?;
    Ok(SoaLayout { struct_name: struct_name.into(), columns, total_row_bytes: align_up(offset, max_align), max_align })
}

#[allow(clippy::too_many_arguments)]
fn flatten_type(
    ty: &HirType, structs: &BTreeMap<String, HirStruct>, enums: &BTreeMap<String, HirEnum>,
    visiting: &mut HashSet<String>, prefix: &mut Vec<String>, columns: &mut Vec<SoaColumn>,
    offset: &mut u32, max_align: &mut u32, span: Span,
) -> Result<(), Diagnostic> {
    let mut push_col = |ty: HirType, sz: u32, al: u32, prefix: &[String]| {
        *offset = align_up(*offset, al);
        *max_align = (*max_align).max(al);
        columns.push(SoaColumn {
            path: if prefix.is_empty() { "value".into() } else { prefix.join(".") },
            segments: prefix.to_vec(), ty, byte_offset: *offset, byte_size: sz, align: al, col_index: columns.len(),
        });
        *offset += sz;
    };
    match ty {
        HirType::Prim(p) => { push_col(HirType::Prim(*p), p.byte_size(), p.align(), prefix); Ok(()) }
        HirType::Handle(_) => { push_col(ty.clone(), 8, 8, prefix); Ok(()) }
        HirType::Struct(name) => {
            let key = format!("S:{}", name);
            if !visiting.insert(key.clone()) {
                return Err(Diagnostic::new(
                    "E_RECURSIVE_IN_TABLE",
                    format!("recursive struct `{}` cannot be flattened into Table<T> Auto-SoA columns", name), span,
                    Some(format!("Store `{}` in `Pool<{}>` and reference it via `Handle<{}>`.", name, name, name)),
                ));
            }
            let st = structs.get(name).ok_or_else(|| Diagnostic::new("E_UNBOUND", format!("unknown struct `{}`", name), span, None))?;
            for f in &st.fields {
                prefix.push(f.name.clone());
                flatten_type(&f.ty, structs, enums, visiting, prefix, columns, offset, max_align, span)?;
                prefix.pop();
            }
            visiting.remove(&key);
            Ok(())
        }
        HirType::Enum(name) => {
            let en = enums.get(name).ok_or_else(|| Diagnostic::new("E_UNBOUND", format!("unknown enum `{}`", name), span, None))?;
            let key = format!("E:{}", name);
            if en.is_recursive || !visiting.insert(key.clone()) {
                return Err(Diagnostic::new(
                    "E_RECURSIVE_IN_TABLE",
                    format!("recursive ADT `{}` cannot be stored in Table<T> (Anti-Cartesian Law 1)", name), span,
                    Some(format!("Allocate `{}` in `Pool<{}>` and store `Handle<{}>` in `Table<T>`.", name, name, name)),
                ));
            }
            for v in &en.variants {
                for pty in &v.payload { check_flat_payload(pty, structs, enums, visiting, span)?; }
            }
            visiting.remove(&key);
            push_col(HirType::Enum(name.clone()), en.byte_size.max(4), en.align.max(4), prefix);
            Ok(())
        }
        other => Err(Diagnostic::new(
            "E_RECURSIVE_IN_TABLE",
            format!("non-flat container `{}` cannot be stored inside Table<T>", other.display_name()), span,
            Some("Use flat scalars, nested flat structs, flat enums, or `Handle<T>` inside `Table<T>`.".into()),
        )),
    }
}

fn check_flat_payload(
    ty: &HirType, structs: &BTreeMap<String, HirStruct>, enums: &BTreeMap<String, HirEnum>,
    visiting: &mut HashSet<String>, span: Span,
) -> Result<(), Diagnostic> {
    match ty {
        HirType::Struct(n) => {
            let key = format!("S:{}", n);
            if !visiting.insert(key.clone()) {
                return Err(Diagnostic::new("E_RECURSIVE_IN_TABLE", format!("recursive struct `{}` inside Table<T> (Law 1)", n), span, Some(format!("Use `Pool<{}>` + `Handle<{}>`.", n, n))));
            }
            if let Some(st) = structs.get(n) { for f in &st.fields { check_flat_payload(&f.ty, structs, enums, visiting, span)?; } }
            visiting.remove(&key);
            Ok(())
        }
        HirType::Enum(n) => {
            let key = format!("E:{}", n);
            if enums.get(n).map(|e| e.is_recursive).unwrap_or(false) || !visiting.insert(key.clone()) {
                return Err(Diagnostic::new("E_RECURSIVE_IN_TABLE", format!("recursive ADT `{}` inside Table<T> (Law 1)", n), span, Some(format!("Use `Pool<{}>` + `Handle<{}>`.", n, n))));
            }
            if let Some(en) = enums.get(n) { for v in &en.variants { for p in &v.payload { check_flat_payload(p, structs, enums, visiting, span)?; } } }
            visiting.remove(&key);
            Ok(())
        }
        _ => Ok(()),
    }
}

struct VerifyCtx<'a> {
    fn_effects: BTreeMap<&'a str, EffectKind>,
    structs: BTreeMap<String, HirStruct>,
    enums: BTreeMap<String, HirEnum>,
    diags: Vec<Diagnostic>,
}

/// Standalone HIR verifier enforcing Anti-Cartesian Laws 1, 2, 3, and 4 over any `HirModule`.
pub fn verify_hir_module(module: &HirModule) -> Result<(), Vec<Diagnostic>> {
    let mut ctx = VerifyCtx {
        fn_effects: module.functions.iter().map(|f| (f.name.as_str(), f.effect))
            .chain(module.externs.iter().map(|e| (e.name.as_str(), e.effect))).collect(),
        structs: module.structs.iter().map(|s| (s.name.clone(), s.clone())).collect(),
        enums: module.enums.iter().map(|e| (e.name.clone(), e.clone())).collect(),
        diags: Vec::new(),
    };
    for f in &module.functions {
        let is_shader = f.attrs.shader_workgroup.is_some();
        if is_shader && f.effect == EffectKind::Io {
            ctx.diags.push(Diagnostic::new(
                "E_SHADER_FORBIDDEN_EFFECT",
                format!("@shader function `{}` cannot have `effect(io)` (Anti-Cartesian Law 3)", f.name),
                f.span, Some("Change effect annotation to `effect(pure)`.".into()),
            ));
        }
        for p in &f.params { ctx.check_law1(&p.ty, f.span); }
        ctx.check_law1(&f.ret, f.span);
        let mut leased = Vec::new();
        ctx.check_stmts(&f.body, f.effect, is_shader, &mut leased);
    }
    if ctx.diags.is_empty() { Ok(()) } else { Err(ctx.diags) }
}

impl<'a> VerifyCtx<'a> {
    fn check_law1(&mut self, ty: &HirType, span: Span) {
        if let HirType::Table(name) = ty {
            if self.structs.contains_key(name) {
                if let Err(d) = compute_soa_layout(name, &self.structs, &self.enums, span) { self.diags.push(d); }
            } else if self.enums.get(name).map(|e| e.is_recursive).unwrap_or(false) {
                self.diags.push(Diagnostic::new(
                    "E_RECURSIVE_IN_TABLE",
                    format!("recursive ADT `{}` cannot be placed in Table<{}> (Anti-Cartesian Law 1)", name, name),
                    span, Some(format!("Store `{}` in `Pool<{}>` and use `Handle<{}>`.", name, name, name)),
                ));
            }
        }
    }

    fn check_stmts(&mut self, stmts: &[HirStmt], eff: EffectKind, sh: bool, leased: &mut Vec<String>) {
        for stmt in stmts {
            match stmt {
                HirStmt::Let { ty, value, span, .. } => { self.check_law1(ty, *span); self.check_expr(value, eff, sh, leased); }
                HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
                | HirStmt::Return { value: Some(value), .. } | HirStmt::Pre { cond: value, .. }
                | HirStmt::ExprStmt { expr: value, .. } => self.check_expr(value, eff, sh, leased),
                HirStmt::Return { value: None, .. } => {}
                HirStmt::IndexSet { target, target_ty, index, value, span } => {
                    if matches!(target_ty, HirType::SharedSlice(_)) {
                        self.diags.push(Diagnostic::new(
                            "E_SHARED_NON_ATOMIC_WRITE",
                            format!("direct non-atomic write to SharedSlice `{}` is forbidden (Anti-Cartesian Law 4)", target),
                            *span, Some(format!("Use `{}.atomic_store(i, v)` or `{}.atomic_add(i, v)`.", target, target)),
                        ));
                    }
                    self.check_expr(index, eff, sh, leased); self.check_expr(value, eff, sh, leased);
                }
                HirStmt::TableColSet { index, value, .. } | HirStmt::TableRowSet { index, value, .. } => { self.check_expr(index, eff, sh, leased); self.check_expr(value, eff, sh, leased); }
                HirStmt::If { cond, then_body, else_body, .. } => { self.check_expr(cond, eff, sh, leased); self.check_stmts(then_body, eff, sh, leased); self.check_stmts(else_body, eff, sh, leased); }
                HirStmt::ForRange { start, end, body, .. } => { self.check_expr(start, eff, sh, leased); self.check_expr(end, eff, sh, leased); self.check_stmts(body, eff, sh, leased); }
                HirStmt::While { cond, body, .. } => { self.check_expr(cond, eff, sh, leased); self.check_stmts(body, eff, sh, leased); }
                HirStmt::Match { scrutinee, arms, .. } => { self.check_expr(scrutinee, eff, sh, leased); for a in arms { self.check_stmts(&a.body, eff, sh, leased); if let Some(v) = &a.value { self.check_expr(v, eff, sh, leased); } } }
                HirStmt::Lease { targets, body, .. } => { let prev = leased.len(); leased.extend(targets.iter().cloned()); self.check_stmts(body, eff, sh, leased); leased.truncate(prev); }
                HirStmt::AwaitSlot { expr, span } => {
                    if !leased.is_empty() { self.diags.push(Diagnostic::new("E_LEASE_ACROSS_AWAIT", format!("`await` suspension point cannot occur inside active `lease({})` (Anti-Cartesian Law 2)", leased.join(", ")), *span, Some("Close lexical `lease(...)` before awaiting.".into()))); }
                    if sh { self.diags.push(Diagnostic::new("E_SHADER_FORBIDDEN_EFFECT", "@shader kernel cannot contain `await` suspension points (Anti-Cartesian Law 3)", *span, Some("Remove `await` from `@shader` kernels.".into()))); }
                    if let Some(e) = expr { self.check_expr(e, eff, sh, leased); }
                }
            }
        }
    }

    fn check_expr(&mut self, expr: &HirExpr, eff: EffectKind, sh: bool, leased: &mut Vec<String>) {
        match &expr.kind {
            HirExprKind::Call { callee, .. } if self.fn_effects.get(callee.as_str()) == Some(&EffectKind::Io) => {
                if sh { self.diags.push(Diagnostic::new("E_SHADER_FORBIDDEN_EFFECT", format!("@shader cannot call `effect(io)` function `{}` (Law 3)", callee), expr.span, Some("Use `effect(pure)` helpers only.".into()))); }
                else if eff == EffectKind::Pure { self.diags.push(Diagnostic::new("E_EFFECT_VIOLATION", format!("`effect(pure)` cannot call `effect(io)` function `{}`", callee), expr.span, Some("Mark caller `effect(io)` or refactor callee.".into()))); }
            }
            HirExprKind::PoolNew { .. } | HirExprKind::BufferNew { .. } | HirExprKind::TableNew { .. } | HirExprKind::SliceNew { .. } | HirExprKind::SharedSliceNew { .. } | HirExprKind::PoolAlloc { .. } | HirExprKind::PoolFree { .. } if sh => {
                self.diags.push(Diagnostic::new("E_SHADER_FORBIDDEN_EFFECT", "@shader kernel cannot allocate/free heap/Pool/container memory (Law 3)", expr.span, Some("Pre-allocate on host and pass into @shader.".into())));
            }
            HirExprKind::BufferPush { buffer: target, .. } | HirExprKind::TablePush { table: target, .. } => {
                if sh { self.diags.push(Diagnostic::new("E_SHADER_FORBIDDEN_EFFECT", "@shader kernel cannot dynamically resize/push containers (Law 3)", expr.span, None)); }
                if leased.iter().any(|l| l == target) { self.diags.push(Diagnostic::new("E_LEASE_CONFLICT", format!("cannot resize/push leased `{}` inside `lease({})`", target, target), expr.span, Some("Move `.push(...)` outside `lease(...)`.".into()))); }
            }
            HirExprKind::MatchExpr { arms, .. } => { for a in arms { self.check_stmts(&a.body, eff, sh, leased); } }
            HirExprKind::BlockExpr { stmts, .. } => self.check_stmts(stmts, eff, sh, leased),
            _ => {}
        }
        expr.for_each_child(&mut |child| self.check_expr(child, eff, sh, leased));
    }
}
