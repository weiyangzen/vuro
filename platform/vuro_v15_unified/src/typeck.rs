// SPDX-License-Identifier: Apache-2.0
//! Bidirectional local type inference, monomorphizer (MAX_MONO_DEPTH=16),
//! recursive flat-struct Auto-SoA lowering, exhaustive match checker,
//! non-escaping closure lambda-lifting, and Anti-Cartesian Law enforcement.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::hir::*;

/// Maximum recursive generic monomorphization depth before returning `E_MONO_DEPTH`.
pub const MAX_MONO_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
enum InferTy { Concrete(HirType), IntVar(usize), FloatVar(usize) }

#[derive(Debug, Clone)]
enum VarState { Unbound(VarKind), Link(usize), Bound(HirType) }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VarKind { Int, Float }

struct InferCtx { vars: Vec<VarState>, span_vars: HashMap<(usize, usize), InferTy> }

impl InferCtx {
    fn new() -> Self { Self { vars: Vec::new(), span_vars: HashMap::new() } }
    fn fresh(&mut self, kind: VarKind) -> InferTy {
        let id = self.vars.len();
        self.vars.push(VarState::Unbound(kind));
        if kind == VarKind::Int { InferTy::IntVar(id) } else { InferTy::FloatVar(id) }
    }
    fn record(&mut self, span: Span, ty: &InferTy) {
        if !matches!(ty, InferTy::Concrete(_)) { self.span_vars.insert((span.start, span.end), ty.clone()); }
    }
    fn resolve(&self, ty: &InferTy) -> InferTy {
        match ty {
            InferTy::Concrete(_) => ty.clone(),
            InferTy::IntVar(mut id) | InferTy::FloatVar(mut id) => loop {
                match &self.vars[id] {
                    VarState::Link(next) => id = *next,
                    VarState::Bound(h) => return InferTy::Concrete(h.clone()),
                    VarState::Unbound(VarKind::Int) => return InferTy::IntVar(id),
                    VarState::Unbound(VarKind::Float) => return InferTy::FloatVar(id),
                }
            },
        }
    }
    fn finalize_ty(&self, ty: &InferTy) -> HirType {
        match self.resolve(ty) {
            InferTy::Concrete(h) => h,
            InferTy::IntVar(_) => HirType::Prim(PrimType::I32),
            InferTy::FloatVar(_) => HirType::Prim(PrimType::F64),
        }
    }
    fn unify(&mut self, a: &InferTy, b: &InferTy, span: Span, diags: &mut Vec<Diagnostic>) -> InferTy {
        match (self.resolve(a), self.resolve(b)) {
            (InferTy::Concrete(ha), InferTy::Concrete(hb)) => {
                if ha != hb {
                    diags.push(Diagnostic::new("E_TYPE", format!("type mismatch: expected `{}`, found `{}`", ha.display_name(), hb.display_name()), span, None));
                }
                InferTy::Concrete(ha)
            }
            (InferTy::IntVar(id), InferTy::Concrete(h)) | (InferTy::Concrete(h), InferTy::IntVar(id)) => {
                if matches!(h, HirType::Prim(p) if p.is_int()) { self.vars[id] = VarState::Bound(h.clone()); }
                else { diags.push(Diagnostic::new("E_TYPE", format!("integer literal cannot unify with `{}`", h.display_name()), span, None)); }
                InferTy::Concrete(h)
            }
            (InferTy::FloatVar(id), InferTy::Concrete(h)) | (InferTy::Concrete(h), InferTy::FloatVar(id)) => {
                if matches!(h, HirType::Prim(p) if p.is_float()) { self.vars[id] = VarState::Bound(h.clone()); }
                else { diags.push(Diagnostic::new("E_TYPE", format!("float literal cannot unify with `{}`", h.display_name()), span, None)); }
                InferTy::Concrete(h)
            }
            (InferTy::IntVar(x), InferTy::IntVar(y)) => { if x != y { self.vars[y] = VarState::Link(x); } InferTy::IntVar(x) }
            (InferTy::FloatVar(x), InferTy::FloatVar(y)) => { if x != y { self.vars[y] = VarState::Link(x); } InferTy::FloatVar(x) }
            _ => {
                diags.push(Diagnostic::new("E_TYPE", "cannot unify integer literal with float literal", span, None));
                InferTy::Concrete(HirType::Prim(PrimType::F64))
            }
        }
    }
    fn patch_stmts(&self, stmts: &mut [HirStmt]) {
        for s in stmts.iter_mut() {
            match s {
                HirStmt::Let { ty, value, span, .. } => {
                    if let Some(iv) = self.span_vars.get(&(span.start, span.end)) { *ty = self.finalize_ty(iv); }
                    self.patch_expr(value);
                }
                HirStmt::Assign { value, .. } | HirStmt::FieldSet { value, .. }
                | HirStmt::Pre { cond: value, .. } | HirStmt::ExprStmt { expr: value, .. }
                | HirStmt::Return { value: Some(value), .. } | HirStmt::AwaitSlot { expr: Some(value), .. } => self.patch_expr(value),
                HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
                HirStmt::IndexSet { index, value, .. } | HirStmt::TableColSet { index, value, .. }
                | HirStmt::TableRowSet { index, value, .. } => { self.patch_expr(index); self.patch_expr(value); }
                HirStmt::If { cond, then_body, else_body, .. } => {
                    self.patch_expr(cond); self.patch_stmts(then_body); self.patch_stmts(else_body);
                }
                HirStmt::ForRange { var_ty, start, end, body, span, .. } => {
                    if let Some(iv) = self.span_vars.get(&(span.start, span.end)) {
                        if let HirType::Prim(p) = self.finalize_ty(iv) { *var_ty = p; }
                    }
                    self.patch_expr(start); self.patch_expr(end); self.patch_stmts(body);
                }
                HirStmt::While { cond, body, .. } => { self.patch_expr(cond); self.patch_stmts(body); }
                HirStmt::Match { scrutinee, arms, .. } => {
                    self.patch_expr(scrutinee);
                    for a in arms { self.patch_stmts(&mut a.body); if let Some(v) = &mut a.value { self.patch_expr(v); } }
                }
                HirStmt::Lease { body, .. } => self.patch_stmts(body),
            }
        }
    }
    fn patch_expr(&self, expr: &mut HirExpr) {
        if let Some(iv) = self.span_vars.get(&(expr.span.start, expr.span.end)) {
            expr.ty = self.finalize_ty(iv);
            if let HirExprKind::IntLit(v) = expr.kind {
                if matches!(expr.ty, HirType::Prim(PrimType::U8 | PrimType::U32 | PrimType::U64)) {
                    expr.kind = HirExprKind::UIntLit(v as u64);
                }
            }
        }
        match &mut expr.kind {
            HirExprKind::MatchExpr { arms, .. } => { for a in arms { self.patch_stmts(&mut a.body); } }
            HirExprKind::BlockExpr { stmts, .. } => self.patch_stmts(stmts),
            _ => {}
        }
        expr.for_each_child_mut(&mut |c| self.patch_expr(c));
    }
}

#[derive(Debug, Clone)]
struct LiftedClosureBinding {
    lifted_fn: String, cap_param_names: Vec<String>, cap_types: Vec<HirType>,
    param_types: Vec<HirType>, ret_type: HirType,
}

#[derive(Debug, Clone)]
struct LocalBinding { ty: InferTy, is_mut: bool }

pub fn check_and_lower(module: &Module) -> Result<HirModule, Vec<Diagnostic>> {
    let needs_desugar = module.items.iter().any(|it| match it {
        Item::Const(_) | Item::Trait(_) | Item::Impl(_) => true,
        Item::Fn(f) => !f.const_params.is_empty() || !f.trait_bounds.is_empty(),
        _ => false,
    });
    let owned_mod;
    let (effective_mod, const_values) = if needs_desugar {
        let mut m = module.clone();
        let summary = crate::mod_effect::desugar_traits_and_consts(&mut m)?;
        owned_mod = m;
        (&owned_mod, summary.const_values)
    } else {
        (module, BTreeMap::new())
    };
    let mut tc = TypeChecker::new(effective_mod);
    tc.const_values = const_values;
    tc.run()?;
    let hir = tc.into_hir_module();
    verify_hir_module(&hir)?;
    Ok(hir)
}

struct TypeChecker<'a> {
    ast_mod: &'a Module,
    struct_defs: HashMap<String, &'a StructDef>,
    enum_defs: HashMap<String, &'a EnumDef>,
    fn_defs: HashMap<String, &'a FnDef>,
    extern_defs: HashMap<String, &'a ExternFnDef>,
    hir_structs: BTreeMap<String, HirStruct>,
    hir_enums: BTreeMap<String, HirEnum>,
    hir_externs: Vec<HirExternFn>,
    hir_fns: Vec<HirFn>,
    soa_layouts: BTreeMap<String, SoaLayout>,
    fn_sigs: HashMap<String, (Vec<HirParam>, HirType, EffectKind)>,
    instantiating_structs: HashSet<String>,
    instantiating_enums: HashSet<String>,
    mono_fns: HashMap<String, String>,
    mono_depth: usize,
    closure_counter: usize,
    diags: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
    rodata_strings: crate::utf8_str::RodataStringTable,
    fn_effect_masks: BTreeMap<String, u32>,
    extern_effect_masks: BTreeMap<String, u32>,
    const_values: BTreeMap<String, i64>,
    async_fns: BTreeSet<String>,
}

impl<'a> TypeChecker<'a> {
    fn new(ast_mod: &'a Module) -> Self {
        let (mut struct_defs, mut enum_defs, mut fn_defs, mut extern_defs) =
            (HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new());
        for item in &ast_mod.items {
            match item {
                Item::Struct(s) => { struct_defs.insert(s.name.clone(), s); }
                Item::Enum(e) => { enum_defs.insert(e.name.clone(), e); }
                Item::Fn(f) => { fn_defs.insert(f.name.clone(), f); }
                Item::ExternFn(e) => { extern_defs.insert(e.name.clone(), e); }
                _ => {}
            }
        }
        Self {
            ast_mod, struct_defs, enum_defs, fn_defs, extern_defs,
            hir_structs: BTreeMap::new(), hir_enums: BTreeMap::new(), hir_externs: Vec::new(),
            hir_fns: Vec::new(), soa_layouts: BTreeMap::new(), fn_sigs: HashMap::new(),
            instantiating_structs: HashSet::new(), instantiating_enums: HashSet::new(),
            mono_fns: HashMap::new(), mono_depth: 0, closure_counter: 0, diags: Vec::new(), warnings: Vec::new(),
            rodata_strings: crate::utf8_str::RodataStringTable::new(),
            fn_effect_masks: BTreeMap::new(),
            extern_effect_masks: BTreeMap::new(),
            const_values: BTreeMap::new(),
            async_fns: BTreeSet::new(),
        }
    }

    fn table_row_type(&self, name: &str) -> HirType {
        if self.hir_enums.contains_key(name) { HirType::Enum(name.to_string()) } else { HirType::Struct(name.to_string()) }
    }

    fn err(&mut self, code: &str, msg: impl Into<String>, span: Span, hint: Option<String>) {
        self.diags.push(Diagnostic::new(code, msg, span, hint));
    }

    fn run(&mut self) -> Result<(), Vec<Diagnostic>> {
        for item in &self.ast_mod.items {
            match item {
                Item::Struct(s) if s.type_params.is_empty() => { let _ = self.instantiate_struct(&s.name, &[], s.span); }
                Item::Enum(e) if e.type_params.is_empty() => { let _ = self.instantiate_enum(&e.name, &[], e.span); }
                _ => {}
            }
        }
        let empty = HashMap::new();
        for item in &self.ast_mod.items {
            match item {
                Item::ExternFn(ex) => {
                    let params: Vec<HirParam> = ex.params.iter().filter_map(|p| {
                        self.resolve_type(&p.ty, &empty).map(|ty| HirParam { name: p.name.clone(), ty, is_inout: p.is_inout, is_mut: p.is_mut })
                    }).collect();
                    let ret = self.resolve_type(&ex.ret, &empty).unwrap_or(HirType::Prim(PrimType::Void));
                    let effect = ex.effect.unwrap_or(EffectKind::Io);
                    let eff_mask = match ex.effect_mask {
                        Some(0) if effect == EffectKind::Io => crate::mod_effect::CAP_IO,
                        Some(m) => m,
                        None => crate::mod_effect::ZCapRow::from_effect_kind(effect).bits(),
                    };
                    self.extern_effect_masks.insert(ex.name.clone(), eff_mask);
                    self.fn_sigs.insert(ex.name.clone(), (params.clone(), ret.clone(), effect));
                    self.hir_externs.push(HirExternFn { abi: ex.abi.clone(), name: ex.name.clone(), params, ret, effect, span: ex.span });
                }
                Item::Fn(f) => {
                    if MathOp::from_name(&f.name).is_some() {
                        self.warnings.push(Diagnostic::new(
                            "W_SHADOW_INTRINSIC",
                            format!("user function `{}` shadows built-in math intrinsic `{}` (user definition takes precedence)", f.name, f.name),
                            f.span,
                            Some("Remove or rename the function to use the built-in intrinsic, or keep it to override.".into()),
                        ));
                    }
                    if matches!(f.ret, TypeExpr::FnType { .. }) {
                        self.err("E_ESCAPING_CLOSURE", format!("function `{}` cannot return closure/fn type", f.name), f.ret.span(), Some("Pass closures downward instead of returning them.".into()));
                    }
                    if f.type_params.is_empty() && !f.params.iter().any(|p| matches!(p.ty, TypeExpr::FnType { .. })) {
                        let params: Vec<HirParam> = f.params.iter().filter_map(|p| {
                            self.resolve_type(&p.ty, &empty).map(|ty| HirParam { name: p.name.clone(), ty, is_inout: p.is_inout, is_mut: p.is_mut })
                        }).collect();
                        let ret = self.resolve_type(&f.ret, &empty).unwrap_or(HirType::Prim(PrimType::Void));
                        self.fn_sigs.insert(f.name.clone(), (params, ret, f.effect.unwrap_or(EffectKind::Pure)));
                    }
                }
                _ => {}
            }
        }
        let concrete_fns: Vec<&FnDef> = self.ast_mod.items.iter().filter_map(|it| match it {
            Item::Fn(f) if f.type_params.is_empty() && !f.params.iter().any(|p| matches!(p.ty, TypeExpr::FnType { .. })) => Some(f),
            _ => None,
        }).collect();
        for f in concrete_fns { let _ = self.instantiate_fn(f, &[], &HashMap::new(), f.span); }
        if self.diags.is_empty() { Ok(()) } else { Err(std::mem::take(&mut self.diags)) }
    }

    fn into_hir_module(self) -> HirModule {
        HirModule {
            name: self.ast_mod.name.join("::"),
            structs: self.hir_structs.into_values().collect(), enums: self.hir_enums.into_values().collect(),
            externs: self.hir_externs, functions: self.hir_fns, soa_layouts: self.soa_layouts,
            warnings: self.warnings,
            rodata_strings: self.rodata_strings,
            fn_effect_masks: self.fn_effect_masks,
            extern_effect_masks: self.extern_effect_masks,
            const_values: self.const_values,
            imports: self.ast_mod.imports.iter().map(|i| i.path.join("::")).collect(),
            async_fns: self.async_fns,
        }
    }

    fn ensure_str_struct(&mut self) {
        if !self.hir_structs.contains_key(crate::utf8_str::STR_STRUCT_NAME) {
            let st = crate::utf8_str::str_hir_struct();
            if let Some(ref lay) = st.soa_layout {
                self.soa_layouts.insert(st.name.clone(), lay.clone());
            }
            self.hir_structs.insert(st.name.clone(), st);
        }
    }

    fn ensure_string_struct(&mut self) {
        self.ensure_str_struct();
        if !self.hir_structs.contains_key(crate::utf8_str::STRING_STRUCT_NAME) {
            let st = crate::utf8_str::string_hir_struct();
            self.hir_structs.insert(st.name.clone(), st);
        }
    }

    fn resolve_type(&mut self, te: &TypeExpr, subst: &HashMap<String, HirType>) -> Option<HirType> {
        match te {
            TypeExpr::FnType { span, .. } => {
                self.err("E_ESCAPING_CLOSURE", "closure types cannot be stored as concrete values", *span, Some("Use closure types only as direct parameters of higher-order functions.".into()));
                None
            }
            TypeExpr::Named { name, args, span } => {
                if let Some(t) = subst.get(name) { return Some(t.clone()); }
                if let Some(p) = PrimType::from_name(name) { return Some(HirType::Prim(p)); }
                match name.as_str() {
                    "Table" => { let inner = self.resolve_type(args.first()?, subst)?; self.validate_table_elem(&inner, *span) }
                    "Pool" => Some(HirType::Pool(Box::new(self.resolve_type(args.first()?, subst)?))),
                    "Handle" => Some(HirType::Handle(Box::new(self.resolve_type(args.first()?, subst)?))),
                    "Slice" => Some(HirType::Slice(Box::new(self.resolve_type(args.first()?, subst)?))),
                    "SharedSlice" => Some(HirType::SharedSlice(Box::new(self.resolve_type(args.first()?, subst)?))),
                    "Str" => { self.ensure_str_struct(); Some(HirType::Struct(crate::utf8_str::STR_STRUCT_NAME.into())) }
                    "String" => { self.ensure_string_struct(); Some(HirType::Struct(crate::utf8_str::STRING_STRUCT_NAME.into())) }
                    "Buffer" => {
                        if let Some(first) = args.first() {
                            if let Some(t) = self.resolve_type(first, subst) {
                                if t != HirType::Prim(PrimType::U8) { self.err("E_TYPE", format!("Buffer requires `u8`, found `{}`", t.display_name()), *span, None); }
                            }
                        }
                        Some(HirType::Buffer)
                    }
                    _ => {
                        let rargs: Vec<HirType> = args.iter().filter_map(|a| self.resolve_type(a, subst)).collect();
                        if self.struct_defs.contains_key(name) { self.instantiate_struct(name, &rargs, *span).map(HirType::Struct) }
                        else if self.enum_defs.contains_key(name) { self.instantiate_enum(name, &rargs, *span).map(HirType::Enum) }
                        else { self.err("E_UNBOUND", format!("unknown type `{}`", name), *span, None); None }
                    }
                }
            }
        }
    }

    fn validate_table_elem(&mut self, inner: &HirType, span: Span) -> Option<HirType> {
        match inner {
            HirType::Struct(sname) => match compute_soa_layout(sname, &self.hir_structs, &self.hir_enums, span) {
                Ok(layout) => {
                    if let Some(st) = self.hir_structs.get_mut(sname) { st.soa_layout = Some(layout.clone()); }
                    self.soa_layouts.insert(sname.clone(), layout);
                    Some(HirType::Table(sname.clone()))
                }
                Err(d) => { self.diags.push(d); None }
            },
            HirType::Enum(ename) => {
                if self.hir_enums.get(ename).map(|e| e.is_recursive).unwrap_or(false) {
                    self.err("E_RECURSIVE_IN_TABLE", format!("recursive ADT `{}` cannot be placed in `Table<{}>` (Law 1)", ename, ename), span, Some(format!("Store `{}` in `Pool<{}>` and reference it with `Handle<{}>`.", ename, ename, ename)));
                    return None;
                }
                let en = self.hir_enums.get(ename)?.clone();
                let (sz, al) = (en.byte_size.max(4), en.align.max(4));
                self.soa_layouts.insert(ename.clone(), SoaLayout {
                    struct_name: ename.clone(),
                    columns: vec![SoaColumn { path: "value".into(), segments: vec![], ty: HirType::Enum(ename.clone()), byte_offset: 0, byte_size: sz, align: al, col_index: 0 }],
                    total_row_bytes: sz, max_align: al,
                });
                Some(HirType::Table(ename.clone()))
            }
            other => {
                self.err("E_RECURSIVE_IN_TABLE", format!("`Table<{}>` requires a flat non-recursive struct or flat enum", other.display_name()), span, Some("Use a flat struct or `Slice<T>`.".into()));
                None
            }
        }
    }

    fn instantiate_struct(&mut self, name: &str, type_args: &[HirType], span: Span) -> Option<String> {
        let def = *self.struct_defs.get(name)?;
        if def.type_params.len() != type_args.len() {
            self.err("E_ARITY", format!("struct `{}` expects {} type args, got {}", name, def.type_params.len(), type_args.len()), span, None);
            return None;
        }
        let mangled = mangle_name(name, type_args);
        if self.hir_structs.contains_key(&mangled) { return Some(mangled); }
        if !self.instantiating_structs.insert(mangled.clone()) {
            self.hir_structs.entry(mangled.clone()).or_insert(HirStruct { name: mangled.clone(), fields: vec![], soa_layout: None, is_recursive: true, span: def.span });
            return Some(mangled);
        }
        if self.mono_depth >= MAX_MONO_DEPTH {
            self.instantiating_structs.remove(&mangled);
            self.err("E_MONO_DEPTH", format!("monomorphization depth limit ({}) exceeded on struct `{}`", MAX_MONO_DEPTH, mangled), span, None);
            return None;
        }
        self.mono_depth += 1;
        let subst: HashMap<String, HirType> = def.type_params.iter().cloned().zip(type_args.iter().cloned()).collect();
        let fields: Vec<HirField> = def.fields.iter().filter_map(|f| self.resolve_type(&f.ty, &subst).map(|ty| HirField { name: f.name.clone(), ty })).collect();
        self.mono_depth -= 1;
        self.instantiating_structs.remove(&mangled);
        let was_rec = self.hir_structs.get(&mangled).map(|s| s.is_recursive).unwrap_or(false);
        self.hir_structs.insert(mangled.clone(), HirStruct { name: mangled.clone(), fields, soa_layout: None, is_recursive: was_rec, span: def.span });
        if !was_rec {
            if let Ok(layout) = compute_soa_layout(&mangled, &self.hir_structs, &self.hir_enums, def.span) {
                if let Some(st) = self.hir_structs.get_mut(&mangled) { st.soa_layout = Some(layout.clone()); }
                self.soa_layouts.insert(mangled.clone(), layout);
            }
        }
        Some(mangled)
    }

    fn instantiate_enum(&mut self, name: &str, type_args: &[HirType], span: Span) -> Option<String> {
        let def = *self.enum_defs.get(name)?;
        if def.type_params.len() != type_args.len() {
            self.err("E_ARITY", format!("enum `{}` expects {} type args, got {}", name, def.type_params.len(), type_args.len()), span, None);
            return None;
        }
        let mangled = mangle_name(name, type_args);
        if self.hir_enums.contains_key(&mangled) { return Some(mangled); }
        if !self.instantiating_enums.insert(mangled.clone()) {
            self.hir_enums.entry(mangled.clone()).or_insert(HirEnum { name: mangled.clone(), variants: vec![], is_recursive: true, byte_size: 8, align: 8, span: def.span });
            return Some(mangled);
        }
        if self.mono_depth >= MAX_MONO_DEPTH {
            self.instantiating_enums.remove(&mangled);
            self.err("E_MONO_DEPTH", format!("monomorphization depth limit ({}) exceeded on enum `{}`", MAX_MONO_DEPTH, mangled), span, None);
            return None;
        }
        self.mono_depth += 1;
        let subst: HashMap<String, HirType> = def.type_params.iter().cloned().zip(type_args.iter().cloned()).collect();
        let (mut variants, mut max_payload, mut max_align) = (Vec::new(), 0u32, 4u32);
        for (tag, v) in def.variants.iter().enumerate() {
            let (mut payload, mut off) = (Vec::new(), 0u32);
            for pte in &v.payload {
                if let Some(pty) = self.resolve_type(pte, &subst) {
                    let (sz, al) = self.type_size_align(&pty);
                    off = align_up(off, al) + sz;
                    max_align = max_align.max(al);
                    payload.push(pty);
                }
            }
            max_payload = max_payload.max(off);
            variants.push(HirVariant { name: v.name.clone(), tag: tag as u32, payload });
        }
        self.mono_depth -= 1;
        self.instantiating_enums.remove(&mangled);
        let was_rec = self.hir_enums.get(&mangled).map(|e| e.is_recursive).unwrap_or(false);
        let byte_size = align_up(align_up(4, max_align) + max_payload, max_align);
        self.hir_enums.insert(mangled.clone(), HirEnum { name: mangled.clone(), variants, is_recursive: was_rec, byte_size, align: max_align, span: def.span });
        Some(mangled)
    }

    fn type_size_align(&self, ty: &HirType) -> (u32, u32) {
        match ty {
            HirType::Prim(p) => (p.byte_size(), p.align()),
            HirType::Handle(_) => (8, 8),
            HirType::Struct(s) => self.hir_structs.get(s).and_then(|st| st.soa_layout.as_ref()).map(|l| (l.total_row_bytes, l.max_align)).unwrap_or((8, 8)),
            HirType::Enum(e) => self.hir_enums.get(e).map(|en| (en.byte_size, en.align)).unwrap_or((8, 4)),
            _ => (16, 8),
        }
    }

    fn instantiate_fn(
        &mut self, def: &'a FnDef, type_args: &[HirType],
        closure_bindings: &HashMap<String, LiftedClosureBinding>, call_span: Span,
    ) -> Option<String> {
        let mut mangled = mangle_name(&def.name, type_args);
        if !closure_bindings.is_empty() {
            let mut keys: Vec<&String> = closure_bindings.keys().collect();
            keys.sort();
            for k in keys { mangled.push_str("__"); mangled.push_str(&closure_bindings[k].lifted_fn); }
        }
        if let Some(existing) = self.mono_fns.get(&mangled) { return Some(existing.clone()); }
        if self.mono_depth >= MAX_MONO_DEPTH {
            self.err("E_MONO_DEPTH", format!("monomorphization depth limit ({}) exceeded instantiating `{}`", MAX_MONO_DEPTH, mangled), call_span, Some("Max generic recursion depth is 16.".into()));
            return None;
        }
        let subst: HashMap<String, HirType> = def.type_params.iter().cloned().zip(type_args.iter().cloned()).collect();
        let (mut hir_params, mut scopes) = (Vec::new(), vec![HashMap::new()]);
        for p in &def.params {
            if let Some(cb) = closure_bindings.get(&p.name) {
                for (cn, ct) in cb.cap_param_names.iter().zip(cb.cap_types.iter()) {
                    hir_params.push(HirParam { name: cn.clone(), ty: ct.clone(), is_inout: false, is_mut: false });
                    scopes[0].insert(cn.clone(), LocalBinding { ty: InferTy::Concrete(ct.clone()), is_mut: false });
                }
            } else {
                let ty = self.resolve_type(&p.ty, &subst)?;
                hir_params.push(HirParam { name: p.name.clone(), ty: ty.clone(), is_inout: p.is_inout, is_mut: p.is_mut });
                scopes[0].insert(p.name.clone(), LocalBinding { ty: InferTy::Concrete(ty), is_mut: p.is_mut || p.is_inout });
            }
        }
        let ret_ty = self.resolve_type(&def.ret, &subst).unwrap_or(HirType::Prim(PrimType::Void));
        let effect = def.effect.unwrap_or(EffectKind::Pure);
        let mut attrs = FnAttrs::default();
        for a in &def.attrs {
            match a {
                Attr::Shader { workgroup, .. } => attrs.shader_workgroup = Some(*workgroup),
                Attr::Export { target, .. } => attrs.export = Some(target.clone()),
                Attr::Verify { mode, .. } => attrs.verify = Some(*mode),
                Attr::FastMath { .. } => attrs.fast_math = true,
            }
        }
        self.mono_fns.insert(mangled.clone(), mangled.clone());
        self.fn_sigs.insert(mangled.clone(), (hir_params.clone(), ret_ty.clone(), effect));
        self.mono_depth += 1;
        let mut infer = InferCtx::new();
        let mut env = FnCheckEnv {
            scopes, ret_ty: ret_ty.clone(), effect, is_shader: attrs.shader_workgroup.is_some(),
            is_async: def.is_async, await_slot_counter: 0,
            subst, closure_bindings: closure_bindings.clone(), leased: Vec::new(),
        };
        let bool_ity = InferTy::Concrete(HirType::Prim(PrimType::Bool));
        let mut preconditions = Vec::new();
        for pe in &def.preconditions {
            if let Some((he, hty)) = self.check_expr(pe, Some(&bool_ity), &mut env, &mut infer) {
                infer.unify(&bool_ity, &hty, pe.span, &mut self.diags);
                preconditions.push(he);
            }
        }
        let mut body = self.check_stmts(&def.body, &mut env, &mut infer);
        for p in &mut preconditions { infer.patch_expr(p); }
        infer.patch_stmts(&mut body);
        self.mono_depth -= 1;
        let eff_mask = match def.effect_mask {
            Some(0) if effect == EffectKind::Io => crate::mod_effect::CAP_IO,
            Some(m) => m,
            None => crate::mod_effect::ZCapRow::from_effect_kind(effect).bits(),
        };
        if def.is_async {
            self.async_fns.insert(mangled.clone());
        }
        self.fn_effect_masks.insert(mangled.clone(), eff_mask);
        self.hir_fns.push(HirFn { name: mangled.clone(), params: hir_params, ret: ret_ty, effect, attrs, preconditions, body, span: def.span });
        Some(mangled)
    }

    fn check_stmts(&mut self, stmts: &[Stmt], env: &mut FnCheckEnv, infer: &mut InferCtx) -> Vec<HirStmt> {
        let mut out = Vec::with_capacity(stmts.len());
        for s in stmts {
            match s {
                Stmt::Let { name, is_mut, ty, value: Expr { kind: ExprKind::Await(inner), span: aspan }, span } => {
                    if !env.is_async {
                        self.err("E_AWAIT_OUTSIDE_ASYNC", "`await` can only be used inside an `async fn`", *aspan, Some("Declare the enclosing function as `async fn`.".into()));
                        continue;
                    }
                    let Some((h_inner, inner_ity)) = self.check_expr(inner, None, env, infer) else { continue };
                    let expected = ty.as_ref().and_then(|t| self.resolve_type(t, &env.subst)).map(InferTy::Concrete);
                    let final_ity = expected.unwrap_or(inner_ity);
                    let concrete_ty = infer.finalize_ty(&final_ity);
                    let slot = env.await_slot_counter;
                    env.await_slot_counter += 1;
                    out.push(HirStmt::AwaitSlot { expr: Some(h_inner), span: *aspan });
                    let take = HirExpr::new(
                        HirExprKind::Call {
                            callee: "__vuro_async_take_ready".into(),
                            args: vec![HirExpr::new(HirExprKind::UIntLit(slot as u64), HirType::Prim(PrimType::U32), *aspan)],
                            is_extern: false,
                        },
                        concrete_ty.clone(),
                        *aspan,
                    );
                    env.insert(name.clone(), LocalBinding { ty: final_ity, is_mut: *is_mut });
                    out.push(HirStmt::Let { name: name.clone(), is_mut: *is_mut, ty: concrete_ty, value: take, span: *span });
                }
                Stmt::Assign { target: Expr { kind: ExprKind::Ident(name), span: tsp }, op: AssignOp::Assign, value: Expr { kind: ExprKind::Await(inner), span: aspan }, span } => {
                    if !env.is_async {
                        self.err("E_AWAIT_OUTSIDE_ASYNC", "`await` can only be used inside an `async fn`", *aspan, Some("Declare the enclosing function as `async fn`.".into()));
                        continue;
                    }
                    self.require_mut_var(name, *tsp, env);
                    let Some((h_inner, inner_ity)) = self.check_expr(inner, None, env, infer) else { continue };
                    let target_ty = env.lookup(name).map(|b| infer.finalize_ty(&b.ty)).unwrap_or_else(|| infer.finalize_ty(&inner_ity));
                    let slot = env.await_slot_counter;
                    env.await_slot_counter += 1;
                    out.push(HirStmt::AwaitSlot { expr: Some(h_inner), span: *aspan });
                    let take = HirExpr::new(
                        HirExprKind::Call {
                            callee: "__vuro_async_take_ready".into(),
                            args: vec![HirExpr::new(HirExprKind::UIntLit(slot as u64), HirType::Prim(PrimType::U32), *aspan)],
                            is_extern: false,
                        },
                        target_ty,
                        *aspan,
                    );
                    out.push(HirStmt::Assign { name: name.clone(), value: take, span: *span });
                }
                Stmt::ExprStmt { expr: Expr { kind: ExprKind::Await(inner), span: aspan }, .. } => {
                    if !env.is_async {
                        self.err("E_AWAIT_OUTSIDE_ASYNC", "`await` can only be used inside an `async fn`", *aspan, Some("Declare the enclosing function as `async fn`.".into()));
                        continue;
                    }
                    let Some((h_inner, _)) = self.check_expr(inner, None, env, infer) else { continue };
                    env.await_slot_counter += 1;
                    out.push(HirStmt::AwaitSlot { expr: Some(h_inner), span: *aspan });
                }
                other => {
                    if let Some(hs) = self.check_stmt(other, env, infer) {
                        out.push(hs);
                    }
                }
            }
        }
        out
    }

    fn check_stmt(&mut self, stmt: &Stmt, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<HirStmt> {
        let bool_ity = InferTy::Concrete(HirType::Prim(PrimType::Bool));
        match stmt {
            Stmt::Let { name, is_mut, ty, value, span } => {
                if matches!(value.kind, ExprKind::Closure { .. }) {
                    self.err("E_ESCAPING_CLOSURE", format!("cannot bind closure to `{}` (non-escaping closures only)", name), value.span, Some("Pass closures directly to higher-order functions or `.map`/`.filter`/`.reduce`.".into()));
                    return None;
                }
                let expected = ty.as_ref().and_then(|t| self.resolve_type(t, &env.subst)).map(InferTy::Concrete);
                let (hval, vty) = self.check_expr(value, expected.as_ref(), env, infer)?;
                let final_ity = if let Some(exp) = &expected { infer.unify(exp, &vty, value.span, &mut self.diags) } else { vty };
                infer.record(*span, &final_ity);
                let concrete_ty = infer.finalize_ty(&final_ity);
                env.insert(name.clone(), LocalBinding { ty: final_ity, is_mut: *is_mut });
                Some(HirStmt::Let { name: name.clone(), is_mut: *is_mut, ty: concrete_ty, value: hval, span: *span })
            }
            Stmt::Assign { target, op, value, span } => self.check_assign(target, *op, value, *span, env, infer),
            Stmt::If { cond, then_body, else_body, span } => {
                let (hc, cty) = self.check_expr(cond, Some(&bool_ity), env, infer)?;
                infer.unify(&bool_ity, &cty, cond.span, &mut self.diags);
                env.push_scope(); let ht = self.check_stmts(then_body, env, infer); env.pop_scope();
                env.push_scope(); let he = self.check_stmts(else_body, env, infer); env.pop_scope();
                Some(HirStmt::If { cond: hc, then_body: ht, else_body: he, span: *span })
            }
            Stmt::For { var, iter, body, span } => match iter {
                ForIter::Range { start, end, inclusive } => {
                    let (hs, sty) = self.check_expr(start, None, env, infer)?;
                    let (he, ety) = self.check_expr(end, Some(&sty), env, infer)?;
                    let unified = infer.unify(&sty, &ety, *span, &mut self.diags);
                    infer.record(*span, &unified);
                    let var_prim = match infer.finalize_ty(&unified) {
                        HirType::Prim(p) if p.is_int() => p,
                        other => { self.err("E_TYPE", format!("`for` range requires integer bounds, found `{}`", other.display_name()), *span, None); PrimType::I32 }
                    };
                    env.push_scope();
                    env.insert(var.clone(), LocalBinding { ty: unified, is_mut: false });
                    let hbody = self.check_stmts(body, env, infer);
                    env.pop_scope();
                    Some(HirStmt::ForRange { var: var.clone(), var_ty: var_prim, start: hs, end: he, inclusive: *inclusive, body: hbody, span: *span })
                }
                ForIter::Collection(col_expr) => {
                    let (hcol, cty) = self.check_expr(col_expr, None, env, infer)?;
                    let idx_name = format!("__idx_{}", var);
                    let idx_var = HirExpr::new(HirExprKind::Var(idx_name.clone()), HirType::Prim(PrimType::U32), *span);
                    let (elem_ty, len_expr, get_kind) = match infer.finalize_ty(&cty) {
                        HirType::Slice(el) => (*el, HirExpr::new(HirExprKind::SliceLen { slice: Box::new(hcol.clone()) }, HirType::Prim(PrimType::U32), col_expr.span), HirExprKind::SliceGet { slice: Box::new(hcol), index: Box::new(idx_var) }),
                        HirType::Buffer => (HirType::Prim(PrimType::U8), HirExpr::new(HirExprKind::BufferLen { buffer: Box::new(hcol.clone()) }, HirType::Prim(PrimType::U32), col_expr.span), HirExprKind::BufferGet { buffer: Box::new(hcol), index: Box::new(idx_var) }),
                        other => { self.err("E_TYPE", format!("cannot iterate over `{}`", other.display_name()), col_expr.span, None); return None; }
                    };
                    env.push_scope();
                    env.insert(var.clone(), LocalBinding { ty: InferTy::Concrete(elem_ty.clone()), is_mut: false });
                    let mut hbody = vec![HirStmt::Let { name: var.clone(), is_mut: false, ty: elem_ty.clone(), value: HirExpr::new(get_kind, elem_ty, *span), span: *span }];
                    hbody.extend(self.check_stmts(body, env, infer));
                    env.pop_scope();
                    Some(HirStmt::ForRange { var: idx_name, var_ty: PrimType::U32, start: HirExpr::new(HirExprKind::UIntLit(0), HirType::Prim(PrimType::U32), *span), end: len_expr, inclusive: false, body: hbody, span: *span })
                }
            },
            Stmt::While { cond, body, span } => {
                let (hc, cty) = self.check_expr(cond, Some(&bool_ity), env, infer)?;
                infer.unify(&bool_ity, &cty, cond.span, &mut self.diags);
                env.push_scope(); let hb = self.check_stmts(body, env, infer); env.pop_scope();
                Some(HirStmt::While { cond: hc, body: hb, span: *span })
            }
            Stmt::Match { scrutinee, arms, span } => {
                let (hs, sty) = self.check_expr(scrutinee, None, env, infer)?;
                let harms = self.check_match_arms(&infer.finalize_ty(&sty), arms, None, *span, env, infer);
                Some(HirStmt::Match { scrutinee: hs, arms: harms, span: *span })
            }
            Stmt::Return { value, span } => {
                let ret_ity = InferTy::Concrete(env.ret_ty.clone());
                let hval = if let Some(v) = value {
                    if matches!(v.kind, ExprKind::Closure { .. }) {
                        self.err("E_ESCAPING_CLOSURE", "cannot return a closure from a function", v.span, None);
                        return None;
                    }
                    let (hv, vty) = self.check_expr(v, Some(&ret_ity), env, infer)?;
                    infer.unify(&ret_ity, &vty, v.span, &mut self.diags);
                    Some(hv)
                } else {
                    if env.ret_ty != HirType::Prim(PrimType::Void) { self.err("E_TYPE", format!("missing return value of `{}`", env.ret_ty.display_name()), *span, None); }
                    None
                };
                Some(HirStmt::Return { value: hval, span: *span })
            }
            Stmt::Lease { targets, body, span } => {
                for t in targets { if env.lookup(t).is_none() { self.err("E_UNBOUND", format!("cannot lease undefined `{}`", t), *span, None); } }
                let prev = env.leased.len();
                env.leased.extend(targets.iter().cloned());
                env.push_scope(); let hb = self.check_stmts(body, env, infer); env.pop_scope();
                env.leased.truncate(prev);
                Some(HirStmt::Lease { targets: targets.clone(), body: hb, span: *span })
            }
            Stmt::Pre { cond, span } => {
                let (hc, cty) = self.check_expr(cond, Some(&bool_ity), env, infer)?;
                infer.unify(&bool_ity, &cty, cond.span, &mut self.diags);
                Some(HirStmt::Pre { cond: hc, span: *span })
            }
            Stmt::ExprStmt { expr, span } => {
                if let ExprKind::Call { callee, args, .. } = &expr.kind {
                    if callee == "__v2_await" {
                        let inner = args.first().and_then(|a| self.check_expr(a, None, env, infer).map(|(h, _)| h));
                        return Some(HirStmt::AwaitSlot { expr: inner, span: *span });
                    }
                }
                let (he, _) = self.check_expr(expr, None, env, infer)?;
                Some(HirStmt::ExprStmt { expr: he, span: *span })
            }
        }
    }

    fn apply_assign_op(
        &mut self, op: AssignOp, lhs_read: HirExpr, lhs_ty: &InferTy, value: &Expr, span: Span,
        env: &mut FnCheckEnv, infer: &mut InferCtx,
    ) -> Option<HirExpr> {
        let (hrhs, rty) = self.check_expr(value, Some(lhs_ty), env, infer)?;
        let unified = infer.unify(lhs_ty, &rty, value.span, &mut self.diags);
        let bin = match op {
            AssignOp::Assign => return Some(hrhs),
            AssignOp::AddAssign => BinOp::Add, AssignOp::SubAssign => BinOp::Sub,
            AssignOp::MulAssign => BinOp::Mul, AssignOp::DivAssign => BinOp::Div, AssignOp::RemAssign => BinOp::Rem,
        };
        Some(HirExpr::new(HirExprKind::Binary { op: bin, lhs: Box::new(lhs_read), rhs: Box::new(hrhs) }, infer.finalize_ty(&unified), span))
    }

    fn check_assign(&mut self, target: &Expr, op: AssignOp, value: &Expr, span: Span, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<HirStmt> {
        // Case 1: Table Auto-SoA column write `t[i].pos.x = v` OR `t.pos.x[i] = v`
        if let Some((table, col_path, idx_expr)) = extract_table_col_access(target, env) {
            self.require_mut_var(&table, span, env);
            let HirType::Table(sname) = infer.finalize_ty(&env.lookup(&table)?.ty) else { unreachable!() };
            let layout = self.soa_layouts.get(&sname)?.clone();
            let Some(col) = layout.find_column(&col_path).cloned() else {
                self.err("E_UNBOUND", format!("no SoA column `{}` on `Table<{}>`", col_path, sname), target.span, None);
                return None;
            };
            let (hidx, _) = self.check_index_expr(idx_expr, env, infer)?;
            let lhs_read = HirExpr::new(HirExprKind::TableColGet { table: table.clone(), struct_name: sname.clone(), col_path: col.path.clone(), col_index: col.col_index, index: Box::new(hidx.clone()) }, col.ty.clone(), target.span);
            let fval = self.apply_assign_op(op, lhs_read, &InferTy::Concrete(col.ty), value, span, env, infer)?;
            return Some(HirStmt::TableColSet { table, struct_name: sname, col_path: col.path, col_index: col.col_index, index: hidx, value: fval, span });
        }
        // Case 2: Index write `arr[i] = v`
        if let ExprKind::Index { base, index } = &target.kind {
            if let ExprKind::Ident(vname) = &base.kind {
                let binding = env.lookup(vname).cloned()?;
                self.require_mut_var(vname, span, env);
                let base_ty = infer.finalize_ty(&binding.ty);
                let (hidx, _) = self.check_index_expr(index, env, infer)?;
                match &base_ty {
                    HirType::SharedSlice(_) => {
                        self.err("E_SHARED_NON_ATOMIC_WRITE", format!("direct non-atomic write `{}[i] = ...` on SharedSlice is forbidden (Law 4)", vname), span, Some(format!("Use `{}.atomic_store(i, v)` or `{}.atomic_add(i, v)`.", vname, vname)));
                        return None;
                    }
                    HirType::Table(sname) => {
                        let rty = self.table_row_type(sname);
                        let lhs = HirExpr::new(HirExprKind::TableRowGet { table: vname.clone(), struct_name: sname.clone(), index: Box::new(hidx.clone()) }, rty.clone(), target.span);
                        let fv = self.apply_assign_op(op, lhs, &InferTy::Concrete(rty), value, span, env, infer)?;
                        return Some(HirStmt::TableRowSet { table: vname.clone(), struct_name: sname.clone(), index: hidx, value: fv, span });
                    }
                    HirType::Slice(el) => {
                        let lhs = HirExpr::new(HirExprKind::SliceGet { slice: Box::new(HirExpr::new(HirExprKind::Var(vname.clone()), base_ty.clone(), base.span)), index: Box::new(hidx.clone()) }, (**el).clone(), target.span);
                        let fv = self.apply_assign_op(op, lhs, &InferTy::Concrete((**el).clone()), value, span, env, infer)?;
                        return Some(HirStmt::IndexSet { target: vname.clone(), target_ty: base_ty, index: hidx, value: fv, span });
                    }
                    HirType::Buffer => {
                        let u8_ty = HirType::Prim(PrimType::U8);
                        let lhs = HirExpr::new(HirExprKind::BufferGet { buffer: Box::new(HirExpr::new(HirExprKind::Var(vname.clone()), HirType::Buffer, base.span)), index: Box::new(hidx.clone()) }, u8_ty.clone(), target.span);
                        let fv = self.apply_assign_op(op, lhs, &InferTy::Concrete(u8_ty), value, span, env, infer)?;
                        return Some(HirStmt::IndexSet { target: vname.clone(), target_ty: HirType::Buffer, index: hidx, value: fv, span });
                    }
                    other => { self.err("E_TYPE", format!("`{}` does not support indexed assignment", other.display_name()), target.span, None); return None; }
                }
            }
        }
        // Case 3: Struct field write `s.pos.x = v`
        if let Some((var, path)) = extract_var_field_path(target) {
            if !path.is_empty() {
                self.require_mut_var(&var, span, env);
                let (lhs, lty) = self.check_expr(target, None, env, infer)?;
                let fv = self.apply_assign_op(op, lhs, &lty, value, span, env, infer)?;
                return Some(HirStmt::FieldSet { var, path, value: fv, span });
            }
        }
        // Case 4: Simple variable write `x = v`
        if let ExprKind::Ident(vname) = &target.kind {
            let Some(binding) = env.lookup(vname).cloned() else {
                self.err("E_UNBOUND", format!("undefined variable `{}`", vname), target.span, None);
                return None;
            };
            self.require_mut_var(vname, span, env);
            let lhs = HirExpr::new(HirExprKind::Var(vname.clone()), infer.finalize_ty(&binding.ty), target.span);
            infer.record(target.span, &binding.ty);
            let fv = self.apply_assign_op(op, lhs, &binding.ty, value, span, env, infer)?;
            return Some(HirStmt::Assign { name: vname.clone(), value: fv, span });
        }
        self.err("E_TYPE", "invalid assignment target", target.span, None);
        None
    }

    fn check_index_expr(&mut self, expr: &Expr, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<(HirExpr, InferTy)> {
        let (he, ity) = self.check_expr(expr, None, env, infer)?;
        match infer.resolve(&ity) {
            InferTy::IntVar(_) => Some((he, infer.unify(&ity, &InferTy::Concrete(HirType::Prim(PrimType::U32)), expr.span, &mut self.diags))),
            InferTy::Concrete(HirType::Prim(p)) if p.is_int() => Some((he, ity)),
            other => { self.err("E_TYPE", format!("index must be integer, found `{}`", infer.finalize_ty(&other).display_name()), expr.span, None); None }
        }
    }

    fn check_match_arms(
        &mut self, scrut_ty: &HirType, arms: &[MatchArm], expected_ret: Option<&InferTy>,
        span: Span, env: &mut FnCheckEnv, infer: &mut InferCtx,
    ) -> Vec<HirMatchArm> {
        let (mut cov_vars, mut cov_bools, mut has_wild) = (HashSet::new(), HashSet::new(), false);
        let mut arm_ret: Option<InferTy> = expected_ret.cloned();
        let mut out = Vec::new();
        for arm in arms {
            env.push_scope();
            let hpat = self.check_pattern(&arm.pattern, scrut_ty, &mut cov_vars, &mut cov_bools, &mut has_wild, env);
            let (body, value) = match &arm.body {
                MatchBody::Block(stmts) => (self.check_stmts(stmts, env, infer), None),
                MatchBody::Expr(e) => if let Some((he, ety)) = self.check_expr(e, arm_ret.as_ref(), env, infer) {
                    arm_ret = Some(if let Some(p) = &arm_ret { infer.unify(p, &ety, e.span, &mut self.diags) } else { ety });
                    (vec![], Some(he))
                } else { (vec![], None) },
            };
            env.pop_scope();
            out.push(HirMatchArm { pattern: hpat, body, value, span: arm.span });
        }
        if !has_wild {
            match scrut_ty {
                HirType::Enum(ename) => if let Some(en) = self.hir_enums.get(ename) {
                    let missing: Vec<String> = en.variants.iter().filter(|v| !cov_vars.contains(&v.name)).map(|v| format!("{}::{}", ename, v.name)).collect();
                    if !missing.is_empty() {
                        self.err("E_NON_EXHAUSTIVE_MATCH", format!("non-exhaustive `match` on `{}`: missing {}", ename, missing.join(", ")), span, Some(format!("Add arm(s) for {} or `_ => ...`.", missing.join(", "))));
                    }
                },
                HirType::Prim(PrimType::Bool) => if !cov_bools.contains(&true) || !cov_bools.contains(&false) {
                    self.err("E_NON_EXHAUSTIVE_MATCH", "non-exhaustive `match` on `bool`", span, Some("Cover both `true` and `false` or add `_`.".into()));
                },
                _ => self.err("E_NON_EXHAUSTIVE_MATCH", format!("non-exhaustive `match` on `{}`: `_` arm required", scrut_ty.display_name()), span, Some("Add a `_ => ...` arm.".into())),
            }
        }
        out
    }

    fn check_pattern(
        &mut self, pat: &Pattern, scrut_ty: &HirType, cov_vars: &mut HashSet<String>,
        cov_bools: &mut HashSet<bool>, has_wild: &mut bool, env: &mut FnCheckEnv,
    ) -> HirPattern {
        match pat {
            Pattern::Wildcard(_) => { *has_wild = true; HirPattern::Wildcard }
            Pattern::BoolLit(b, _) => { cov_bools.insert(*b); HirPattern::BoolLit(*b) }
            Pattern::IntLit(v, _) => HirPattern::IntLit(*v as i64),
            Pattern::Binding(name, sp) => {
                if let HirType::Enum(ename) = scrut_ty {
                    if let Some(en) = self.hir_enums.get(ename).cloned() {
                        if let Some(v) = en.variants.iter().find(|v| &v.name == name) {
                            if !v.payload.is_empty() { self.err("E_ARITY", format!("variant `{}::{}` needs {} binding(s)", ename, name, v.payload.len()), *sp, None); }
                            cov_vars.insert(v.name.clone());
                            return HirPattern::Variant { variant: v.name.clone(), tag: v.tag, bindings: vec![] };
                        }
                    }
                }
                *has_wild = true;
                env.insert(name.clone(), LocalBinding { ty: InferTy::Concrete(scrut_ty.clone()), is_mut: false });
                HirPattern::Binding(name.clone())
            }
            Pattern::Variant { enum_name, variant, bindings, span } => {
                let HirType::Enum(ename) = scrut_ty else {
                    self.err("E_TYPE", format!("variant `{}` on non-enum `{}`", variant, scrut_ty.display_name()), *span, None);
                    return HirPattern::Wildcard;
                };
                if let Some(pref) = enum_name { if !ename.starts_with(pref) { self.err("E_TYPE", format!("enum `{}` mismatch with `{}`", pref, ename), *span, None); } }
                let Some(en) = self.hir_enums.get(ename).cloned() else { return HirPattern::Wildcard; };
                let Some(v) = en.variants.iter().find(|v| &v.name == variant) else {
                    self.err("E_UNBOUND", format!("unknown variant `{}` on `{}`", variant, ename), *span, None);
                    return HirPattern::Wildcard;
                };
                if bindings.len() != v.payload.len() { self.err("E_ARITY", format!("`{}::{}` expects {} bindings, got {}", ename, variant, v.payload.len(), bindings.len()), *span, None); }
                cov_vars.insert(v.name.clone());
                let (mut dv, mut db, mut dw) = (HashSet::new(), HashSet::new(), false);
                let hbinds = bindings.iter().zip(v.payload.iter()).map(|(bp, pty)| self.check_pattern(bp, pty, &mut dv, &mut db, &mut dw, env)).collect();
                HirPattern::Variant { variant: v.name.clone(), tag: v.tag, bindings: hbinds }
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr, expected: Option<&InferTy>, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<(HirExpr, InferTy)> {
        if let Some((table, col_path, idx_expr)) = extract_table_col_access(expr, env) {
            return self.lower_table_col_read(&table, &col_path, idx_expr, expr.span, env, infer);
        }
        match &expr.kind {
            ExprKind::IntLit { value, suffix } => {
                let ity = if let Some(suf) = suffix {
                    match PrimType::from_name(suf) {
                        Some(p) if p.is_int() => InferTy::Concrete(HirType::Prim(p)),
                        _ => { self.err("E_TYPE", format!("invalid int suffix `{}`", suf), expr.span, None); InferTy::Concrete(HirType::Prim(PrimType::I32)) }
                    }
                } else {
                    match expected.map(|e| infer.resolve(e)) {
                        Some(InferTy::Concrete(HirType::Prim(p))) if p.is_int() => InferTy::Concrete(HirType::Prim(p)),
                        Some(InferTy::IntVar(id)) => InferTy::IntVar(id),
                        _ => infer.fresh(VarKind::Int),
                    }
                };
                infer.record(expr.span, &ity);
                let hty = infer.finalize_ty(&ity);
                let kind = if matches!(hty, HirType::Prim(PrimType::U8 | PrimType::U32 | PrimType::U64)) { HirExprKind::UIntLit(*value as u64) } else { HirExprKind::IntLit(*value as i64) };
                Some((HirExpr::new(kind, hty, expr.span), ity))
            }
            ExprKind::FloatLit { value, suffix } => {
                let ity = if let Some(suf) = suffix {
                    match PrimType::from_name(suf) {
                        Some(p) if p.is_float() => InferTy::Concrete(HirType::Prim(p)),
                        _ => { self.err("E_TYPE", format!("invalid float suffix `{}`", suf), expr.span, None); InferTy::Concrete(HirType::Prim(PrimType::F64)) }
                    }
                } else {
                    match expected.map(|e| infer.resolve(e)) {
                        Some(InferTy::Concrete(HirType::Prim(p))) if p.is_float() => InferTy::Concrete(HirType::Prim(p)),
                        Some(InferTy::FloatVar(id)) => InferTy::FloatVar(id),
                        _ => infer.fresh(VarKind::Float),
                    }
                };
                infer.record(expr.span, &ity);
                let hty = infer.finalize_ty(&ity);
                Some((HirExpr::new(HirExprKind::FloatLit(*value), hty, expr.span), ity))
            }
            ExprKind::BoolLit(b) => {
                let ty = HirType::Prim(PrimType::Bool);
                Some((HirExpr::new(HirExprKind::BoolLit(*b), ty.clone(), expr.span), InferTy::Concrete(ty)))
            }
            ExprKind::Await(inner) => {
                if !env.is_async {
                    self.err("E_AWAIT_OUTSIDE_ASYNC", "`await` can only be used inside an `async fn`", expr.span, Some("Declare the enclosing function as `async fn`.".into()));
                    return None;
                }
                let (h_inner, ity) = self.check_expr(inner, expected, env, infer)?;
                let concrete = infer.finalize_ty(&ity);
                Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_await".into(), args: vec![h_inner], is_extern: false }, concrete, expr.span), ity))
            }
            ExprKind::StrLit(s) => {
                self.ensure_str_struct();
                let entry = self.rodata_strings.intern(s);
                let u32_ty = HirType::Prim(PrimType::U32);
                let str_ty = HirType::Struct(crate::utf8_str::STR_STRUCT_NAME.into());
                let fields = vec![
                    ("id".into(), HirExpr::new(HirExprKind::UIntLit(entry.id as u64), u32_ty.clone(), expr.span)),
                    ("offset".into(), HirExpr::new(HirExprKind::UIntLit(0), u32_ty.clone(), expr.span)),
                    ("len".into(), HirExpr::new(HirExprKind::UIntLit(entry.byte_len as u64), u32_ty, expr.span)),
                ];
                Some((
                    HirExpr::new(HirExprKind::StructInit { struct_name: crate::utf8_str::STR_STRUCT_NAME.into(), fields }, str_ty.clone(), expr.span),
                    InferTy::Concrete(str_ty),
                ))
            }
            ExprKind::Ident(name) => {
                let Some(b) = env.lookup(name).cloned() else { self.err("E_UNBOUND", format!("undefined variable `{}`", name), expr.span, None); return None; };
                infer.record(expr.span, &b.ty);
                Some((HirExpr::new(HirExprKind::Var(name.clone()), infer.finalize_ty(&b.ty), expr.span), b.ty))
            }
            ExprKind::Unary { op, expr: inner } => {
                let exp = if *op == UnaryOp::Not { Some(InferTy::Concrete(HirType::Prim(PrimType::Bool))) } else { expected.cloned() };
                let (hi, ity) = self.check_expr(inner, exp.as_ref(), env, infer)?;
                let res = if *op == UnaryOp::Not { infer.unify(&InferTy::Concrete(HirType::Prim(PrimType::Bool)), &ity, expr.span, &mut self.diags) } else { ity };
                infer.record(expr.span, &res);
                Some((HirExpr::new(HirExprKind::Unary { op: *op, expr: Box::new(hi) }, infer.finalize_ty(&res), expr.span), res))
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let is_cmp = matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);
                let is_logic = matches!(op, BinOp::And | BinOp::Or);
                let op_exp = if is_logic { Some(InferTy::Concrete(HirType::Prim(PrimType::Bool))) } else if !is_cmp { expected.cloned() } else { None };
                let (hl, lty) = self.check_expr(lhs, op_exp.as_ref(), env, infer)?;
                let lt_fin = infer.finalize_ty(&lty);
                if crate::utf8_str::is_text_type(&lt_fin) {
                    let (hr, rty) = self.check_expr(rhs, None, env, infer)?;
                    let rt_fin = infer.finalize_ty(&rty);
                    if !crate::utf8_str::is_text_type(&rt_fin) {
                        self.err("E_TYPE", format!("cannot apply `{:?}` between `{}` and `{}`", op, lt_fin.display_name(), rt_fin.display_name()), expr.span, None);
                        return None;
                    }
                    match op {
                        BinOp::Eq => {
                            let bty = HirType::Prim(PrimType::Bool);
                            return Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_str_eq".into(), args: vec![hl, hr], is_extern: false }, bty.clone(), expr.span), InferTy::Concrete(bty)));
                        }
                        BinOp::Ne => {
                            let bty = HirType::Prim(PrimType::Bool);
                            let eq_call = HirExpr::new(HirExprKind::Call { callee: "__vuro_str_eq".into(), args: vec![hl, hr], is_extern: false }, bty.clone(), expr.span);
                            return Some((HirExpr::new(HirExprKind::Unary { op: UnaryOp::Not, expr: Box::new(eq_call) }, bty.clone(), expr.span), InferTy::Concrete(bty)));
                        }
                        BinOp::Add => {
                            self.ensure_string_struct();
                            let sty = HirType::Struct(crate::utf8_str::STRING_STRUCT_NAME.into());
                            return Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_str_concat".into(), args: vec![hl, hr], is_extern: false }, sty.clone(), expr.span), InferTy::Concrete(sty)));
                        }
                        _ => {
                            self.err("E_TYPE", format!("unsupported binary operator `{:?}` on `{}`", op, lt_fin.display_name()), expr.span, Some("Use `==`, `!=`, or `+` on `Str`/`String`.".into()));
                            return None;
                        }
                    }
                }
                let (hr, rty) = self.check_expr(rhs, Some(&lty), env, infer)?;
                let unified = infer.unify(&lty, &rty, expr.span, &mut self.diags);
                let res = if is_cmp || is_logic { InferTy::Concrete(HirType::Prim(PrimType::Bool)) } else { unified };
                infer.record(expr.span, &res);
                Some((HirExpr::new(HirExprKind::Binary { op: *op, lhs: Box::new(hl), rhs: Box::new(hr) }, infer.finalize_ty(&res), expr.span), res))
            }
            ExprKind::StaticCall { ty, method, args } => self.check_static_call(ty, method, args, expr.span, env, infer),
            ExprKind::MethodCall { receiver, method, args } => self.check_method_call(receiver, method, args, expr.span, env, infer),
            ExprKind::Call { callee, type_args, args } => self.check_call(callee, type_args, args, expected, expr.span, env, infer),
            ExprKind::Field { base, field } => {
                if let Some((table, col_path)) = extract_table_col_slice(expr, env) {
                    let HirType::Table(sname) = infer.finalize_ty(&env.lookup(&table)?.ty) else { unreachable!() };
                    let layout = self.soa_layouts.get(&sname)?.clone();
                    if let Some(col) = layout.find_column(&col_path) {
                        let st = HirType::Slice(Box::new(col.ty.clone()));
                        return Some((HirExpr::new(HirExprKind::TableColSlice { table, struct_name: sname, col_path: col.path.clone(), col_index: col.col_index, elem_ty: col.ty.clone() }, st.clone(), expr.span), InferTy::Concrete(st)));
                    }
                    self.err("E_UNBOUND", format!("column `{}` not found on `Table<{}>`", col_path, sname), expr.span, None);
                    return None;
                }
                let (hb, bty) = self.check_expr(base, None, env, infer)?;
                let HirType::Struct(sname) = infer.finalize_ty(&bty) else {
                    self.err("E_TYPE", format!("cannot access `.{}` on `{}`", field, infer.finalize_ty(&bty).display_name()), expr.span, None);
                    return None;
                };
                let fty = match self.hir_structs.get(&sname)?.fields.iter().find(|f| &f.name == field) {
                    Some(f) => f.ty.clone(),
                    None => { self.err("E_UNBOUND", format!("struct `{}` has no field `{}`", sname, field), expr.span, None); return None; }
                };
                Some((HirExpr::new(HirExprKind::FieldGet { base: Box::new(hb), field: field.clone() }, fty.clone(), expr.span), InferTy::Concrete(fty)))
            }
            ExprKind::Index { base, index } => {
                let (hb, bty) = self.check_expr(base, None, env, infer)?;
                let (hi, _) = self.check_index_expr(index, env, infer)?;
                match infer.finalize_ty(&bty) {
                    HirType::Table(sname) => {
                        let HirExprKind::Var(table) = &hb.kind else { self.err("E_TYPE", "table index requires variable binding", base.span, None); return None; };
                        let rty = self.table_row_type(&sname);
                        Some((HirExpr::new(HirExprKind::TableRowGet { table: table.clone(), struct_name: sname, index: Box::new(hi) }, rty.clone(), expr.span), InferTy::Concrete(rty)))
                    }
                    HirType::Slice(el) => Some((HirExpr::new(HirExprKind::SliceGet { slice: Box::new(hb), index: Box::new(hi) }, (*el).clone(), expr.span), InferTy::Concrete(*el))),
                    HirType::Buffer => Some((HirExpr::new(HirExprKind::BufferGet { buffer: Box::new(hb), index: Box::new(hi) }, HirType::Prim(PrimType::U8), expr.span), InferTy::Concrete(HirType::Prim(PrimType::U8)))),
                    ref t if crate::utf8_str::is_text_type(t) => Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_str_byte_at".into(), args: vec![hb, hi], is_extern: false }, HirType::Prim(PrimType::U8), expr.span), InferTy::Concrete(HirType::Prim(PrimType::U8)))),
                    HirType::SharedSlice(el) => {
                        let target = match &hb.kind { HirExprKind::Var(v) => v.clone(), _ => String::new() };
                        Some((HirExpr::new(HirExprKind::SharedAtomicLoad { target, index: Box::new(hi) }, (*el).clone(), expr.span), InferTy::Concrete(*el)))
                    }
                    other => { self.err("E_TYPE", format!("cannot index into `{}`", other.display_name()), expr.span, None); None }
                }
            }
            ExprKind::StructLit { name, type_args, fields } => {
                let rargs: Vec<HirType> = type_args.iter().filter_map(|t| self.resolve_type(t, &env.subst)).collect();
                let cname = self.instantiate_struct(name, &rargs, expr.span)?;
                let st = self.hir_structs.get(&cname)?.clone();
                let mut hfields = Vec::new();
                for sf in &st.fields {
                    let Some((_, fe)) = fields.iter().find(|(fnm, _)| fnm == &sf.name) else {
                        self.err("E_TYPE", format!("missing field `{}` in `{}`", sf.name, cname), expr.span, None); continue;
                    };
                    if matches!(fe.kind, ExprKind::Closure { .. }) { self.err("E_ESCAPING_CLOSURE", "cannot store closure in struct", fe.span, None); continue; }
                    let exp = InferTy::Concrete(sf.ty.clone());
                    if let Some((hv, vty)) = self.check_expr(fe, Some(&exp), env, infer) {
                        infer.unify(&exp, &vty, fe.span, &mut self.diags);
                        hfields.push((sf.name.clone(), hv));
                    }
                }
                let ty = HirType::Struct(cname.clone());
                Some((HirExpr::new(HirExprKind::StructInit { struct_name: cname, fields: hfields }, ty.clone(), expr.span), InferTy::Concrete(ty)))
            }
            ExprKind::EnumLit { enum_name, type_args, variant, args } => {
                let rargs: Vec<HirType> = type_args.iter().filter_map(|t| self.resolve_type(t, &env.subst)).collect();
                let cname = self.instantiate_enum(enum_name, &rargs, expr.span)?;
                let en = self.hir_enums.get(&cname)?.clone();
                let Some(v) = en.variants.iter().find(|v| &v.name == variant) else {
                    self.err("E_UNBOUND", format!("unknown variant `{}` on `{}`", variant, cname), expr.span, None); return None;
                };
                if args.len() != v.payload.len() { self.err("E_ARITY", format!("`{}::{}` expects {} args, got {}", cname, variant, v.payload.len(), args.len()), expr.span, None); return None; }
                let mut hpayload = Vec::new();
                for (a, pty) in args.iter().zip(v.payload.iter()) {
                    let exp = InferTy::Concrete(pty.clone());
                    let (ha, aty) = self.check_expr(a, Some(&exp), env, infer)?;
                    infer.unify(&exp, &aty, a.span, &mut self.diags);
                    hpayload.push(ha);
                }
                let ty = HirType::Enum(cname.clone());
                Some((HirExpr::new(HirExprKind::EnumInit { enum_name: cname, variant: v.name.clone(), tag: v.tag, payload: hpayload }, ty.clone(), expr.span), InferTy::Concrete(ty)))
            }
            ExprKind::Closure { .. } => {
                self.err("E_ESCAPING_CLOSURE", "closure used outside non-escaping higher-order call position", expr.span, Some("Pass closures directly to higher-order functions or `.map`/`.filter`/`.reduce`.".into()));
                None
            }
            ExprKind::IfExpr { cond, then_expr, else_expr } => {
                let bty = InferTy::Concrete(HirType::Prim(PrimType::Bool));
                let (hc, cty) = self.check_expr(cond, Some(&bty), env, infer)?;
                infer.unify(&bty, &cty, cond.span, &mut self.diags);
                let (ht, tty) = self.check_expr(then_expr, expected, env, infer)?;
                let (he, ety) = self.check_expr(else_expr, Some(&tty), env, infer)?;
                let u = infer.unify(&tty, &ety, expr.span, &mut self.diags);
                infer.record(expr.span, &u);
                Some((HirExpr::new(HirExprKind::IfExpr { cond: Box::new(hc), then_expr: Box::new(ht), else_expr: Box::new(he) }, infer.finalize_ty(&u), expr.span), u))
            }
            ExprKind::MatchExpr { scrutinee, arms } => {
                let (hs, sty) = self.check_expr(scrutinee, None, env, infer)?;
                let harms = self.check_match_arms(&infer.finalize_ty(&sty), arms, expected, expr.span, env, infer);
                let rty = harms.iter().find_map(|a| a.value.as_ref().map(|v| v.ty.clone())).unwrap_or(HirType::Prim(PrimType::Void));
                Some((HirExpr::new(HirExprKind::MatchExpr { scrutinee: Box::new(hs), arms: harms }, rty.clone(), expr.span), InferTy::Concrete(rty)))
            }
            ExprKind::BlockExpr { stmts, tail } => {
                env.push_scope();
                let hs = self.check_stmts(stmts, env, infer);
                let (htail, tty) = if let Some(t) = tail { let (ht, ty) = self.check_expr(t, expected, env, infer)?; (Some(Box::new(ht)), ty) }
                else { (None, InferTy::Concrete(HirType::Prim(PrimType::Void))) };
                env.pop_scope();
                Some((HirExpr::new(HirExprKind::BlockExpr { stmts: hs, tail: htail }, infer.finalize_ty(&tty), expr.span), tty))
            }
        }
    }

    fn lower_table_col_read(&mut self, table: &str, col_path: &str, idx_expr: &Expr, span: Span, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<(HirExpr, InferTy)> {
        let HirType::Table(sname) = infer.finalize_ty(&env.lookup(table)?.ty) else { return None };
        let layout = self.soa_layouts.get(&sname)?.clone();
        let (hidx, _) = self.check_index_expr(idx_expr, env, infer)?;
        if let Some(col) = layout.find_column(col_path) {
            return Some((HirExpr::new(HirExprKind::TableColGet { table: table.into(), struct_name: sname, col_path: col.path.clone(), col_index: col.col_index, index: Box::new(hidx) }, col.ty.clone(), span), InferTy::Concrete(col.ty.clone())));
        }
        let prefix = format!("{}.", col_path);
        if layout.columns.iter().any(|c| c.path.starts_with(&prefix)) {
            let mut cur = sname.clone();
            for seg in col_path.split('.') {
                let HirType::Struct(next) = &self.hir_structs.get(&cur)?.fields.iter().find(|f| f.name == seg)?.ty else { return None };
                cur = next.clone();
            }
            let sub_st = self.hir_structs.get(&cur)?.clone();
            let fields = sub_st.fields.iter().filter_map(|f| {
                let col = layout.find_column(&format!("{}.{}", col_path, f.name))?;
                Some((f.name.clone(), HirExpr::new(HirExprKind::TableColGet { table: table.into(), struct_name: sname.clone(), col_path: col.path.clone(), col_index: col.col_index, index: Box::new(hidx.clone()) }, col.ty.clone(), span)))
            }).collect();
            let ty = HirType::Struct(cur.clone());
            return Some((HirExpr::new(HirExprKind::StructInit { struct_name: cur, fields }, ty.clone(), span), InferTy::Concrete(ty)));
        }
        self.err("E_UNBOUND", format!("no field/column `{}` on `Table<{}>`", col_path, sname), span, None);
        None
    }

    fn check_static_call(&mut self, ty: &TypeExpr, method: &str, args: &[Expr], span: Span, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<(HirExpr, InferTy)> {
        let resolved = self.resolve_type(ty, &env.subst)?;
        if crate::utf8_str::is_str_type(&resolved) && method == "empty" {
            self.ensure_str_struct();
            let entry = self.rodata_strings.intern("");
            let u32_ty = HirType::Prim(PrimType::U32);
            let fields = vec![
                ("id".into(), HirExpr::new(HirExprKind::UIntLit(entry.id as u64), u32_ty.clone(), span)),
                ("offset".into(), HirExpr::new(HirExprKind::UIntLit(0), u32_ty.clone(), span)),
                ("len".into(), HirExpr::new(HirExprKind::UIntLit(0), u32_ty, span)),
            ];
            return Some((HirExpr::new(HirExprKind::StructInit { struct_name: crate::utf8_str::STR_STRUCT_NAME.into(), fields }, resolved.clone(), span), InferTy::Concrete(resolved)));
        }
        if crate::utf8_str::is_string_type(&resolved) {
            self.ensure_string_struct();
            match method {
                "new" => {
                    return Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_string_new".into(), args: vec![], is_extern: false }, resolved.clone(), span), InferTy::Concrete(resolved)));
                }
                "with_capacity" => {
                    let cap = if let Some(a) = args.first() { self.check_index_expr(a, env, infer)?.0 } else { HirExpr::new(HirExprKind::UIntLit(0), HirType::Prim(PrimType::U32), span) };
                    return Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_string_with_capacity".into(), args: vec![cap], is_extern: false }, resolved.clone(), span), InferTy::Concrete(resolved)));
                }
                "from_str" | "from" => {
                    let Some(a0) = args.first() else { self.err("E_ARITY", "String::from_str expects 1 argument", span, None); return None; };
                    let (hs, st) = self.check_expr(a0, None, env, infer)?;
                    if !crate::utf8_str::is_text_type(&infer.finalize_ty(&st)) {
                        self.err("E_TYPE", format!("String::from_str expects `Str` or `String`, found `{}`", infer.finalize_ty(&st).display_name()), a0.span, None);
                        return None;
                    }
                    return Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_string_from_str".into(), args: vec![hs], is_extern: false }, resolved.clone(), span), InferTy::Concrete(resolved)));
                }
                _ => {
                    self.err("E_UNBOUND", format!("unknown static method `String::{}`", method), span, None);
                    return None;
                }
            }
        }
        let cap = if let Some(a) = args.first() { self.check_index_expr(a, env, infer)?.0 }
        else { HirExpr::new(HirExprKind::UIntLit(0), HirType::Prim(PrimType::U32), span) };
        let kind = match (&resolved, method) {
            (HirType::Table(s), "with_capacity" | "new") => HirExprKind::TableNew { struct_name: s.clone(), capacity: Box::new(cap) },
            (HirType::Pool(el), "with_capacity" | "new") => HirExprKind::PoolNew { elem_ty: (**el).clone(), capacity: Box::new(cap) },
            (HirType::Buffer, "with_capacity" | "new") => HirExprKind::BufferNew { capacity: Box::new(cap) },
            (HirType::Slice(el), "new" | "with_capacity") => HirExprKind::SliceNew { elem_ty: (**el).clone(), len: Box::new(cap) },
            (HirType::SharedSlice(el), "new") => HirExprKind::SharedSliceNew { elem_ty: (**el).clone(), len: Box::new(cap) },
            _ => { self.err("E_UNBOUND", format!("unknown static method `{}::{}`", resolved.display_name(), method), span, None); return None; }
        };
        Some((HirExpr::new(kind, resolved.clone(), span), InferTy::Concrete(resolved)))
    }

    fn check_method_call(&mut self, receiver: &Expr, method: &str, args: &[Expr], span: Span, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<(HirExpr, InferTy)> {
        let (hrec, rty) = self.check_expr(receiver, None, env, infer)?;
        let rec_ty = infer.finalize_ty(&rty);
        let rec_var = match &hrec.kind { HirExprKind::Var(v) => Some(v.clone()), _ => None };
        let (u32_ty, void_ty) = (HirType::Prim(PrimType::U32), HirType::Prim(PrimType::Void));

        let (kind, out_ty) = match (&rec_ty, method) {
            (HirType::Table(_), "len") => (HirExprKind::TableLen { table: rec_var? }, u32_ty),
            (HirType::Table(sn), "push") => {
                let table = rec_var?; self.require_mut_var(&table, span, env);
                let exp = InferTy::Concrete(self.table_row_type(sn));
                let (hv, vt) = self.check_expr(args.first()?, Some(&exp), env, infer)?;
                infer.unify(&exp, &vt, span, &mut self.diags);
                (HirExprKind::TablePush { table, value: Box::new(hv) }, void_ty)
            }
            (HirType::Pool(el), "alloc") => {
                let pool = rec_var?; self.require_mut_var(&pool, span, env);
                let exp = InferTy::Concrete((**el).clone());
                let (hv, vt) = self.check_expr(args.first()?, Some(&exp), env, infer)?;
                infer.unify(&exp, &vt, span, &mut self.diags);
                (HirExprKind::PoolAlloc { pool, value: Box::new(hv) }, HirType::Handle(el.clone()))
            }
            (HirType::Pool(el), "get") => {
                let pool = rec_var?;
                let exp = InferTy::Concrete(HirType::Handle(el.clone()));
                let (hh, ht) = self.check_expr(args.first()?, Some(&exp), env, infer)?;
                infer.unify(&exp, &ht, span, &mut self.diags);
                (HirExprKind::PoolGet { pool, handle: Box::new(hh) }, (**el).clone())
            }
            (HirType::Pool(el), "set") => {
                let pool = rec_var?; self.require_mut_var(&pool, span, env);
                let (he, ve) = (InferTy::Concrete(HirType::Handle(el.clone())), InferTy::Concrete((**el).clone()));
                let (hh, ht) = self.check_expr(args.first()?, Some(&he), env, infer)?; infer.unify(&he, &ht, span, &mut self.diags);
                let (hv, vt) = self.check_expr(args.get(1)?, Some(&ve), env, infer)?; infer.unify(&ve, &vt, span, &mut self.diags);
                (HirExprKind::PoolSet { pool, handle: Box::new(hh), value: Box::new(hv) }, void_ty)
            }
            (HirType::Pool(el), "free") => {
                let pool = rec_var?; self.require_mut_var(&pool, span, env);
                let he = InferTy::Concrete(HirType::Handle(el.clone()));
                let (hh, ht) = self.check_expr(args.first()?, Some(&he), env, infer)?; infer.unify(&he, &ht, span, &mut self.diags);
                (HirExprKind::PoolFree { pool, handle: Box::new(hh) }, void_ty)
            }
            (HirType::Pool(_), "len") => (HirExprKind::PoolLen { pool: rec_var? }, u32_ty),
            (HirType::Buffer, "len") => (HirExprKind::BufferLen { buffer: Box::new(hrec) }, u32_ty),
            (HirType::Buffer, "push") => {
                let buffer = rec_var?; self.require_mut_var(&buffer, span, env);
                let exp = InferTy::Concrete(HirType::Prim(PrimType::U8));
                let (hb, bt) = self.check_expr(args.first()?, Some(&exp), env, infer)?; infer.unify(&exp, &bt, span, &mut self.diags);
                (HirExprKind::BufferPush { buffer, byte: Box::new(hb) }, void_ty)
            }
            (HirType::Slice(_), "len") => (HirExprKind::SliceLen { slice: Box::new(hrec) }, u32_ty),
            (HirType::Slice(el), "map") => {
                let (lifted_fn, captures, ret_ty) = self.lift_closure(args.first()?, &[(**el).clone()], None, env, infer)?;
                (HirExprKind::HigherOrderMap { source: Box::new(hrec), lifted_fn, captures }, HirType::Slice(Box::new(ret_ty)))
            }
            (HirType::Slice(el), "filter") => {
                let (lifted_fn, captures, _) = self.lift_closure(args.first()?, &[(**el).clone()], Some(HirType::Prim(PrimType::Bool)), env, infer)?;
                (HirExprKind::HigherOrderFilter { source: Box::new(hrec), lifted_fn, captures }, rec_ty)
            }
            (HirType::Slice(el), "reduce") => {
                let (hinit, it) = self.check_expr(args.first()?, None, env, infer)?;
                let acc = infer.finalize_ty(&it);
                let (lifted_fn, captures, ret_ty) = self.lift_closure(args.get(1)?, &[acc.clone(), (**el).clone()], Some(acc), env, infer)?;
                (HirExprKind::HigherOrderReduce { source: Box::new(hrec), init: Box::new(hinit), lifted_fn, captures }, ret_ty)
            }
            (HirType::SharedSlice(_), "len") => (HirExprKind::SharedLen { target: rec_var? }, u32_ty),
            (HirType::SharedSlice(el), "atomic_add") => {
                let (hi, _) = self.check_index_expr(args.first()?, env, infer)?;
                let exp = InferTy::Concrete((**el).clone());
                let (hv, vt) = self.check_expr(args.get(1)?, Some(&exp), env, infer)?; infer.unify(&exp, &vt, span, &mut self.diags);
                (HirExprKind::SharedAtomicAdd { target: rec_var?, index: Box::new(hi), value: Box::new(hv) }, (**el).clone())
            }
            (HirType::SharedSlice(el), "atomic_load") => {
                let (hi, _) = self.check_index_expr(args.first()?, env, infer)?;
                (HirExprKind::SharedAtomicLoad { target: rec_var?, index: Box::new(hi) }, (**el).clone())
            }
            (HirType::SharedSlice(el), "atomic_store") => {
                let (hi, _) = self.check_index_expr(args.first()?, env, infer)?;
                let exp = InferTy::Concrete((**el).clone());
                let (hv, vt) = self.check_expr(args.get(1)?, Some(&exp), env, infer)?; infer.unify(&exp, &vt, span, &mut self.diags);
                (HirExprKind::SharedAtomicStore { target: rec_var?, index: Box::new(hi), value: Box::new(hv) }, void_ty)
            }
            (ref t, m) if crate::utf8_str::is_text_type(t) => {
                let is_owned = crate::utf8_str::is_string_type(t);
                let str_ty = HirType::Struct(crate::utf8_str::STR_STRUCT_NAME.into());
                let string_ty = HirType::Struct(crate::utf8_str::STRING_STRUCT_NAME.into());
                let bool_ty = HirType::Prim(PrimType::Bool);
                let u8_ty = HirType::Prim(PrimType::U8);
                let i32_ty = HirType::Prim(PrimType::I32);
                let (callee, call_args, ret_t) = match m {
                    "len" | "len_bytes" => (if is_owned { "__vuro_string_len" } else { "__vuro_str_len" }, vec![hrec], u32_ty),
                    "len_chars" | "char_len" => (if is_owned { "__vuro_string_char_len" } else { "__vuro_str_char_len" }, vec![hrec], u32_ty),
                    "is_empty" => ("__vuro_str_is_empty", vec![hrec], bool_ty),
                    "is_ascii" => ("__vuro_str_is_ascii", vec![hrec], bool_ty),
                    "byte_at" => {
                        let (hi, _) = self.check_index_expr(args.first()?, env, infer)?;
                        ("__vuro_str_byte_at", vec![hrec, hi], u8_ty)
                    }
                    "char_at" => {
                        let (hi, _) = self.check_index_expr(args.first()?, env, infer)?;
                        ("__vuro_str_char_at", vec![hrec, hi], u32_ty)
                    }
                    "slice_bytes" => {
                        self.ensure_str_struct();
                        let (ha, _) = self.check_index_expr(args.first()?, env, infer)?;
                        let (hb, _) = self.check_index_expr(args.get(1)?, env, infer)?;
                        ("__vuro_str_slice_bytes", vec![hrec, ha, hb], str_ty)
                    }
                    "slice_chars" => {
                        self.ensure_str_struct();
                        let (ha, _) = self.check_index_expr(args.first()?, env, infer)?;
                        let (hb, _) = self.check_index_expr(args.get(1)?, env, infer)?;
                        ("__vuro_str_slice_chars", vec![hrec, ha, hb], str_ty)
                    }
                    "eq" | "starts_with" | "ends_with" | "contains" => {
                        let (ho, ot) = self.check_expr(args.first()?, None, env, infer)?;
                        if !crate::utf8_str::is_text_type(&infer.finalize_ty(&ot)) {
                            self.err("E_TYPE", format!(".{}() expects `Str` or `String`", m), span, None);
                            return None;
                        }
                        let sym = match m {
                            "eq" => "__vuro_str_eq",
                            "starts_with" => "__vuro_str_starts_with",
                            "ends_with" => "__vuro_str_ends_with",
                            _ => "__vuro_str_contains",
                        };
                        (sym, vec![hrec, ho], bool_ty)
                    }
                    "find_byte" => {
                        let exp = InferTy::Concrete(u8_ty.clone());
                        let (hb, bt) = self.check_expr(args.first()?, Some(&exp), env, infer)?;
                        infer.unify(&exp, &bt, span, &mut self.diags);
                        ("__vuro_str_find_byte", vec![hrec, hb], i32_ty)
                    }
                    "concat" => {
                        self.ensure_string_struct();
                        let (ho, ot) = self.check_expr(args.first()?, None, env, infer)?;
                        if !crate::utf8_str::is_text_type(&infer.finalize_ty(&ot)) {
                            self.err("E_TYPE", ".concat() expects `Str` or `String`", span, None);
                            return None;
                        }
                        ("__vuro_str_concat", vec![hrec, ho], string_ty)
                    }
                    "to_string" => {
                        self.ensure_string_struct();
                        ("__vuro_string_from_str", vec![hrec], string_ty)
                    }
                    "as_str" if is_owned => {
                        self.ensure_str_struct();
                        ("__vuro_string_as_str", vec![hrec], str_ty)
                    }
                    "clone" if is_owned => ("__vuro_string_clone", vec![hrec], string_ty),
                    "push_str" if is_owned => {
                        if let Some(ref vn) = rec_var { self.require_mut_var(vn, span, env); }
                        let (ho, ot) = self.check_expr(args.first()?, None, env, infer)?;
                        if !crate::utf8_str::is_text_type(&infer.finalize_ty(&ot)) {
                            self.err("E_TYPE", ".push_str() expects `Str` or `String`", span, None);
                            return None;
                        }
                        ("__vuro_string_push_str", vec![hrec, ho], void_ty)
                    }
                    "push_byte" if is_owned => {
                        if let Some(ref vn) = rec_var { self.require_mut_var(vn, span, env); }
                        let exp = InferTy::Concrete(u8_ty.clone());
                        let (hb, bt) = self.check_expr(args.first()?, Some(&exp), env, infer)?;
                        infer.unify(&exp, &bt, span, &mut self.diags);
                        ("__vuro_string_push_byte", vec![hrec, hb], void_ty)
                    }
                    "drop" if is_owned => ("__vuro_string_drop", vec![hrec], void_ty),
                    _ => {
                        self.err("E_UNBOUND", format!("unknown method `.{}()` on `{}`", m, t.display_name()), span, None);
                        return None;
                    }
                };
                (HirExprKind::Call { callee: callee.into(), args: call_args, is_extern: false }, ret_t)
            }
            _ => { self.err("E_UNBOUND", format!("unknown method `.{}()` on `{}`", method, rec_ty.display_name()), span, None); return None; }
        };
        Some((HirExpr::new(kind, out_ty.clone(), span), InferTy::Concrete(out_ty)))
    }

    fn require_mut_var(&mut self, name: &str, span: Span, env: &FnCheckEnv) {
        if let Some(b) = env.lookup(name) {
            if !b.is_mut { self.err("E_MUTABILITY", format!("cannot mutate immutable variable `{}`", name), span, Some(format!("Declare `{}` as `mut` or `inout`.", name))); }
        }
    }

    fn check_call(&mut self, callee: &str, type_args: &[TypeExpr], args: &[Expr], expected: Option<&InferTy>, span: Span, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<(HirExpr, InferTy)> {
        if let Some(prim) = PrimType::from_name(callee) {
            if args.len() != 1 { self.err("E_ARITY", format!("cast `{}(x)` expects 1 arg", callee), span, None); return None; }
            let (ha, _) = self.check_expr(&args[0], None, env, infer)?;
            let ty = HirType::Prim(prim);
            return Some((HirExpr::new(HirExprKind::Cast { expr: Box::new(ha), to: prim }, ty.clone(), span), InferTy::Concrete(ty)));
        }
        if callee == "format" || callee == "fmt" {
            let Some(first) = args.first() else {
                self.err("E_FMT_ARITY", format!("`{}` requires at least a format template string literal", callee), span, Some("Example: format(\"x = {}\", x)".into()));
                return None;
            };
            let ExprKind::StrLit(ref tmpl) = first.kind else {
                self.err("E_FMT_CONST_TEMPLATE", format!("`{}` first argument must be a compile-time string literal", callee), first.span, Some("Pass a literal template like `format(\"val: {}\", v)`.".into()));
                return None;
            };
            self.ensure_string_struct();
            let (htmpl, _) = self.check_expr(first, None, env, infer)?;
            let mut hargs = vec![htmpl];
            let mut arg_tys = Vec::with_capacity(args.len().saturating_sub(1));
            for a in &args[1..] {
                let (ha, at) = self.check_expr(a, None, env, infer)?;
                arg_tys.push(infer.finalize_ty(&at));
                hargs.push(ha);
            }
            if let Err(d) = crate::utf8_str::validate_format_call(tmpl, &arg_tys, span) {
                self.diags.push(d);
                return None;
            }
            let sty = HirType::Struct(crate::utf8_str::STRING_STRUCT_NAME.into());
            return Some((HirExpr::new(HirExprKind::Call { callee: "__vuro_str_fmt".into(), args: hargs, is_extern: false }, sty.clone(), span), InferTy::Concrete(sty)));
        }
        if callee == "reduce_sum" || callee == "reduce_max" {
            if args.len() != 1 { self.err("E_ARITY", format!("`{}` expects 1 arg", callee), span, None); return None; }
            let op = if callee == "reduce_sum" { ReduceOp::Sum } else { ReduceOp::Max };
            let (hsrc, sty) = self.check_expr(&args[0], None, env, infer)?;
            let rty = match infer.finalize_ty(&sty) {
                HirType::Slice(el) => *el,
                HirType::Buffer => HirType::Prim(if op == ReduceOp::Sum { PrimType::U64 } else { PrimType::U8 }),
                other => { self.err("E_TYPE", format!("`{}` requires Slice/Buffer/Table column, found `{}`", callee, other.display_name()), span, None); return None; }
            };
            return Some((HirExpr::new(HirExprKind::Reduce { op, source: Box::new(hsrc) }, rty.clone(), span), InferTy::Concrete(rty)));
        }
        if let Some(cb) = env.closure_bindings.get(callee).cloned() {
            if args.len() != cb.param_types.len() { self.err("E_ARITY", format!("closure `{}` expects {} args", callee, cb.param_types.len()), span, None); return None; }
            let mut full: Vec<HirExpr> = cb.cap_param_names.iter().zip(cb.cap_types.iter()).map(|(n, t)| HirExpr::new(HirExprKind::Var(n.clone()), t.clone(), span)).collect();
            for (a, pty) in args.iter().zip(cb.param_types.iter()) {
                let exp = InferTy::Concrete(pty.clone());
                let (ha, at) = self.check_expr(a, Some(&exp), env, infer)?; infer.unify(&exp, &at, a.span, &mut self.diags);
                full.push(ha);
            }
            return Some((HirExpr::new(HirExprKind::Call { callee: cb.lifted_fn, args: full, is_extern: false }, cb.ret_type.clone(), span), InferTy::Concrete(cb.ret_type)));
        }
        if self.extern_defs.contains_key(callee) {
            let (params, ret, _) = self.fn_sigs.get(callee)?.clone();
            if args.len() != params.len() { self.err("E_ARITY", format!("extern `{}` expects {} args", callee, params.len()), span, None); return None; }
            let mut hargs = Vec::new();
            for (a, p) in args.iter().zip(params.iter()) {
                let exp = InferTy::Concrete(p.ty.clone());
                let (ha, at) = self.check_expr(a, Some(&exp), env, infer)?; infer.unify(&exp, &at, a.span, &mut self.diags);
                hargs.push(ha);
            }
            return Some((HirExpr::new(HirExprKind::Call { callee: callee.into(), args: hargs, is_extern: true }, ret.clone(), span), InferTy::Concrete(ret)));
        }
        let Some(&fdef) = self.fn_defs.get(callee) else {
            if let Some(op) = MathOp::from_name(callee) {
                return self.check_intrinsic_call(op, args, expected, span, env, infer);
            }
            self.err("E_UNBOUND", format!("undefined function `{}`", callee), span, None);
            return None;
        };
        if args.len() != fdef.params.len() { self.err("E_ARITY", format!("`{}` expects {} args, got {}", callee, fdef.params.len(), args.len()), span, None); return None; }

        let mut tp_subst: HashMap<String, HirType> = fdef.type_params.iter().zip(type_args.iter())
            .filter_map(|(tp, ta)| self.resolve_type(ta, &env.subst).map(|ht| (tp.clone(), ht))).collect();
        let mut checked: Vec<Option<(HirExpr, InferTy)>> = vec![None; args.len()];
        for (idx, (p, a)) in fdef.params.iter().zip(args.iter()).enumerate() {
            if matches!(p.ty, TypeExpr::FnType { .. }) || matches!(a.kind, ExprKind::Closure { .. }) { continue; }
            let pexp = try_subst_concrete(&p.ty, &tp_subst, &env.subst, self).map(InferTy::Concrete);
            let (ha, aty) = self.check_expr(a, pexp.as_ref(), env, infer)?;
            if p.is_inout { if let ExprKind::Ident(vn) = &a.kind { self.require_mut_var(vn, a.span, env); } }
            if !fdef.type_params.is_empty() { infer_type_params(&p.ty, &infer.finalize_ty(&aty), &fdef.type_params, &mut tp_subst); }
            checked[idx] = Some((ha, aty));
        }
        if let Some(exp) = expected { infer_type_params(&fdef.ret, &infer.finalize_ty(exp), &fdef.type_params, &mut tp_subst); }
        let resolved_tps: Vec<HirType> = fdef.type_params.iter().map(|tp| tp_subst.get(tp).cloned().unwrap_or(HirType::Prim(PrimType::I32))).collect();

        let (mut closure_bindings, mut final_hargs) = (HashMap::new(), Vec::new());
        for (idx, (p, a)) in fdef.params.iter().zip(args.iter()).enumerate() {
            if let TypeExpr::FnType { params: fps, ret: fret, .. } = &p.ty {
                let p_types: Vec<HirType> = fps.iter().filter_map(|t| self.resolve_type(t, &tp_subst)).collect();
                let r_type = self.resolve_type(fret, &tp_subst)?;
                let (lifted_fn, caps, actual_ret) = self.lift_closure(a, &p_types, Some(r_type), env, infer)?;
                let (mut cnames, mut ctypes) = (Vec::new(), Vec::new());
                for (ci, ce) in caps.into_iter().enumerate() {
                    cnames.push(format!("__cap_{}_{}", p.name, ci));
                    ctypes.push(ce.ty.clone());
                    final_hargs.push(ce);
                }
                closure_bindings.insert(p.name.clone(), LiftedClosureBinding { lifted_fn, cap_param_names: cnames, cap_types: ctypes, param_types: p_types, ret_type: actual_ret });
            } else {
                let pty = self.resolve_type(&p.ty, &tp_subst)?;
                let (ha, aty) = checked[idx].take()?;
                infer.unify(&InferTy::Concrete(pty), &aty, a.span, &mut self.diags);
                final_hargs.push(ha);
            }
        }
        let target_fn = if !fdef.type_params.is_empty() || !closure_bindings.is_empty() {
            self.instantiate_fn(fdef, &resolved_tps, &closure_bindings, span)?
        } else { callee.to_string() };
        let ret_ty = self.fn_sigs.get(&target_fn).map(|s| s.1.clone())
            .unwrap_or_else(|| self.resolve_type(&fdef.ret, &tp_subst).unwrap_or(HirType::Prim(PrimType::Void)));
        Some((HirExpr::new(HirExprKind::Call { callee: target_fn, args: final_hargs, is_extern: false }, ret_ty.clone(), span), InferTy::Concrete(ret_ty)))
    }

    fn check_intrinsic_call(&mut self, op: MathOp, args: &[Expr], expected: Option<&InferTy>, span: Span, env: &mut FnCheckEnv, infer: &mut InferCtx) -> Option<(HirExpr, InferTy)> {
        if args.len() != op.arity() { self.err("E_ARITY", format!("intrinsic `{}` expects {} arg(s), got {}", op.name(), op.arity(), args.len()), span, None); return None; }
        if op == MathOp::PackRgba8 {
            let f32_exp = InferTy::Concrete(HirType::Prim(PrimType::F32));
            let mut hargs = Vec::with_capacity(4);
            for a in args { let (ha, at) = self.check_expr(a, Some(&f32_exp), env, infer)?; infer.unify(&f32_exp, &at, a.span, &mut self.diags); hargs.push(ha); }
            let rty = HirType::Prim(PrimType::U32);
            return Some((HirExpr::new(HirExprKind::Intrinsic { op, args: hargs }, rty.clone(), span), InferTy::Concrete(rty)));
        }
        let seed_exp = expected.and_then(|e| match infer.resolve(e) {
            r @ InferTy::Concrete(HirType::Prim(p)) if p.is_float() || (op.supports_int() && p.is_int()) => Some(r),
            r @ InferTy::FloatVar(_) => Some(r), r @ InferTy::IntVar(_) if op.supports_int() => Some(r), _ => None,
        });
        let (h0, t0) = self.check_expr(&args[0], seed_exp.as_ref(), env, infer)?;
        let mut common = if let Some(ref se) = seed_exp { infer.unify(se, &t0, args[0].span, &mut self.diags) } else { t0 };
        let mut hargs = Vec::with_capacity(args.len()); hargs.push(h0);
        for a in &args[1..] { let (ha, at) = self.check_expr(a, Some(&common), env, infer)?; common = infer.unify(&common, &at, a.span, &mut self.diags); hargs.push(ha); }
        let rty = infer.finalize_ty(&common);
        let ok = matches!(rty, HirType::Prim(p) if p.is_float()) || matches!(rty, HirType::Prim(PrimType::I32 | PrimType::I64)) && op == MathOp::Abs || matches!(rty, HirType::Prim(p) if p.is_int()) && matches!(op, MathOp::Min | MathOp::Max | MathOp::Clamp);
        if !ok { self.err("E_TYPE", format!("intrinsic `{}` does not support `{}`", op.name(), rty.display_name()), span, None); return None; }
        if !matches!(common, InferTy::Concrete(_)) { infer.span_vars.insert((span.start, span.end), common.clone()); }
        Some((HirExpr::new(HirExprKind::Intrinsic { op, args: hargs }, rty, span), common))
    }

    fn lift_closure(&mut self, expr: &Expr, param_types: &[HirType], expected_ret: Option<HirType>, env: &mut FnCheckEnv, outer_infer: &mut InferCtx) -> Option<(String, Vec<HirExpr>, HirType)> {
        let ExprKind::Closure { params, ret, body } = &expr.kind else { self.err("E_TYPE", "expected closure `|...| ...`", expr.span, None); return None; };
        if params.len() != param_types.len() { self.err("E_ARITY", format!("closure expects {} params, got {}", param_types.len(), params.len()), expr.span, None); return None; }
        let pnames: HashSet<String> = params.iter().map(|(n, _)| n.clone()).collect();
        let mut free_vars = Vec::new();
        collect_free_vars(body, &pnames, env, &mut free_vars);

        let (mut cap_exprs, mut lifted_params, mut cl_scopes) = (Vec::new(), Vec::new(), vec![HashMap::new()]);
        for fv in &free_vars {
            let cty = outer_infer.finalize_ty(&env.lookup(fv)?.ty);
            cap_exprs.push(HirExpr::new(HirExprKind::Var(fv.clone()), cty.clone(), expr.span));
            lifted_params.push(HirParam { name: fv.clone(), ty: cty.clone(), is_inout: false, is_mut: false });
            cl_scopes[0].insert(fv.clone(), LocalBinding { ty: InferTy::Concrete(cty), is_mut: false });
        }
        for ((pn, pann), ity) in params.iter().zip(param_types.iter()) {
            let pt = pann.as_ref().and_then(|a| self.resolve_type(a, &env.subst)).unwrap_or_else(|| ity.clone());
            lifted_params.push(HirParam { name: pn.clone(), ty: pt.clone(), is_inout: false, is_mut: false });
            cl_scopes[0].insert(pn.clone(), LocalBinding { ty: InferTy::Concrete(pt), is_mut: false });
        }
        let exp_ret = ret.as_ref().and_then(|r| self.resolve_type(r, &env.subst)).or(expected_ret);
        let mut cl_infer = InferCtx::new();
        let mut cl_env = FnCheckEnv {
            scopes: cl_scopes, ret_ty: exp_ret.clone().unwrap_or(HirType::Prim(PrimType::Void)),
            effect: env.effect, is_shader: env.is_shader, is_async: false, await_slot_counter: 0, subst: env.subst.clone(),
            closure_bindings: HashMap::new(), leased: env.leased.clone(),
        };
        let exp_ity = exp_ret.map(InferTy::Concrete);
        let (mut hbody, b_ity) = self.check_expr(body, exp_ity.as_ref(), &mut cl_env, &mut cl_infer)?;
        let final_ret = if let Some(e) = &exp_ity {
            let u = cl_infer.unify(e, &b_ity, body.span, &mut self.diags);
            cl_infer.finalize_ty(&u)
        } else { cl_infer.finalize_ty(&b_ity) };
        cl_infer.patch_expr(&mut hbody);

        let lifted_name = format!("__closure_{}", self.closure_counter);
        self.closure_counter += 1;
        let attrs = FnAttrs { is_lifted_closure: true, shader_workgroup: if env.is_shader { Some(1) } else { None }, ..FnAttrs::default() };
        self.fn_effect_masks.insert(lifted_name.clone(), crate::mod_effect::ZCapRow::from_effect_kind(env.effect).bits());
        self.fn_sigs.insert(lifted_name.clone(), (lifted_params.clone(), final_ret.clone(), env.effect));
        self.hir_fns.push(HirFn {
            name: lifted_name.clone(), params: lifted_params, ret: final_ret.clone(), effect: env.effect,
            attrs, preconditions: vec![], body: vec![HirStmt::Return { value: Some(hbody), span: body.span }], span: expr.span,
        });
        Some((lifted_name, cap_exprs, final_ret))
    }
}

struct FnCheckEnv {
    scopes: Vec<HashMap<String, LocalBinding>>, ret_ty: HirType, effect: EffectKind,
    is_shader: bool, is_async: bool, await_slot_counter: u32, subst: HashMap<String, HirType>,
    closure_bindings: HashMap<String, LiftedClosureBinding>, leased: Vec<String>,
}

impl FnCheckEnv {
    fn push_scope(&mut self) { self.scopes.push(HashMap::new()); }
    fn pop_scope(&mut self) { self.scopes.pop(); }
    fn insert(&mut self, name: String, b: LocalBinding) { if let Some(top) = self.scopes.last_mut() { top.insert(name, b); } }
    fn lookup(&self, name: &str) -> Option<&LocalBinding> { self.scopes.iter().rev().find_map(|s| s.get(name)) }
    fn is_table_var(&self, name: &str) -> bool { matches!(self.lookup(name), Some(LocalBinding { ty: InferTy::Concrete(HirType::Table(_)), .. })) }
}

fn mangle_name(base: &str, type_args: &[HirType]) -> String {
    if type_args.is_empty() { base.to_string() } else { format!("{}__{}", base, type_args.iter().map(HirType::mangle).collect::<Vec<_>>().join("__")) }
}

fn extract_table_col_access<'b>(expr: &'b Expr, env: &FnCheckEnv) -> Option<(String, String, &'b Expr)> {
    if let ExprKind::Index { base, index } = &expr.kind {
        if let Some((var, path)) = extract_var_field_path(base) {
            if !path.is_empty() && env.is_table_var(&var) { return Some((var, path.join("."), index)); }
        }
    }
    let (mut fields, mut cur) = (Vec::new(), expr);
    while let ExprKind::Field { base, field } = &cur.kind { fields.push(field.clone()); cur = base; }
    if !fields.is_empty() {
        if let ExprKind::Index { base, index } = &cur.kind {
            if let ExprKind::Ident(var) = &base.kind {
                if env.is_table_var(var) { fields.reverse(); return Some((var.clone(), fields.join("."), index)); }
            }
        }
    }
    None
}

fn extract_table_col_slice(expr: &Expr, env: &FnCheckEnv) -> Option<(String, String)> {
    let (var, path) = extract_var_field_path(expr)?;
    if !path.is_empty() && env.is_table_var(&var) { Some((var, path.join("."))) } else { None }
}

fn extract_var_field_path(expr: &Expr) -> Option<(String, Vec<String>)> {
    let (mut segs, mut cur) = (Vec::new(), expr);
    while let ExprKind::Field { base, field } = &cur.kind { segs.push(field.clone()); cur = base; }
    if let ExprKind::Ident(var) = &cur.kind { segs.reverse(); Some((var.clone(), segs)) } else { None }
}

fn try_subst_concrete(te: &TypeExpr, tp_subst: &HashMap<String, HirType>, outer: &HashMap<String, HirType>, tc: &mut TypeChecker) -> Option<HirType> {
    let mut merged = outer.clone();
    merged.extend(tp_subst.clone());
    if contains_unbound_tp(te, &merged, tc) { None } else { tc.resolve_type(te, &merged) }
}

fn contains_unbound_tp(te: &TypeExpr, subst: &HashMap<String, HirType>, tc: &TypeChecker) -> bool {
    match te {
        TypeExpr::FnType { params, ret, .. } => params.iter().any(|p| contains_unbound_tp(p, subst, tc)) || contains_unbound_tp(ret, subst, tc),
        TypeExpr::Named { name, args, .. } => {
            let known = PrimType::from_name(name).is_some() || subst.contains_key(name)
                || matches!(name.as_str(), "Table" | "Pool" | "Handle" | "Slice" | "Buffer" | "SharedSlice")
                || tc.struct_defs.contains_key(name) || tc.enum_defs.contains_key(name);
            !known || args.iter().any(|a| contains_unbound_tp(a, subst, tc))
        }
    }
}

fn infer_type_params(pat: &TypeExpr, actual: &HirType, tps: &[String], subst: &mut HashMap<String, HirType>) {
    if let TypeExpr::Named { name, args, .. } = pat {
        if tps.contains(name) { subst.entry(name.clone()).or_insert_with(|| actual.clone()); return; }
        match (name.as_str(), actual) {
            ("Slice", HirType::Slice(el)) | ("Pool", HirType::Pool(el)) | ("Handle", HirType::Handle(el)) | ("SharedSlice", HirType::SharedSlice(el)) => {
                if let Some(a0) = args.first() { infer_type_params(a0, el, tps, subst); }
            }
            _ => {}
        }
    }
}

fn collect_free_vars(expr: &Expr, bound: &HashSet<String>, env: &FnCheckEnv, out: &mut Vec<String>) {
    match &expr.kind {
        ExprKind::Ident(n) => if !bound.contains(n) && env.lookup(n).is_some() && !out.contains(n) { out.push(n.clone()); },
        ExprKind::Unary { expr: e, .. } | ExprKind::Field { base: e, .. } => collect_free_vars(e, bound, env, out),
        ExprKind::Binary { lhs, rhs, .. } | ExprKind::Index { base: lhs, index: rhs } => { collect_free_vars(lhs, bound, env, out); collect_free_vars(rhs, bound, env, out); }
        ExprKind::Call { args, .. } | ExprKind::StaticCall { args, .. } | ExprKind::EnumLit { args, .. } => { for a in args { collect_free_vars(a, bound, env, out); } }
        ExprKind::MethodCall { receiver, args, .. } => { collect_free_vars(receiver, bound, env, out); for a in args { collect_free_vars(a, bound, env, out); } }
        ExprKind::StructLit { fields, .. } => { for (_, v) in fields { collect_free_vars(v, bound, env, out); } }
        ExprKind::IfExpr { cond, then_expr, else_expr } => { collect_free_vars(cond, bound, env, out); collect_free_vars(then_expr, bound, env, out); collect_free_vars(else_expr, bound, env, out); }
        ExprKind::MatchExpr { scrutinee, arms } => {
            collect_free_vars(scrutinee, bound, env, out);
            for arm in arms {
                let mut nb = bound.clone(); collect_pat_bindings(&arm.pattern, &mut nb);
                match &arm.body { MatchBody::Expr(e) => collect_free_vars(e, &nb, env, out), MatchBody::Block(ss) => collect_stmt_free_vars(ss, &mut nb, env, out) }
            }
        }
        ExprKind::BlockExpr { stmts, tail } => { let mut nb = bound.clone(); collect_stmt_free_vars(stmts, &mut nb, env, out); if let Some(t) = tail { collect_free_vars(t, &nb, env, out); } }
        ExprKind::Closure { params, body, .. } => { let mut nb = bound.clone(); for (p, _) in params { nb.insert(p.clone()); } collect_free_vars(body, &nb, env, out); }
        ExprKind::Await(inner) => collect_free_vars(inner, bound, env, out),
        ExprKind::IntLit { .. } | ExprKind::FloatLit { .. } | ExprKind::BoolLit(_) | ExprKind::StrLit(_) => {}
    }
}

fn collect_stmt_free_vars(stmts: &[Stmt], bound: &mut HashSet<String>, env: &FnCheckEnv, out: &mut Vec<String>) {
    for s in stmts {
        match s {
            Stmt::Let { name, value, .. } => { collect_free_vars(value, bound, env, out); bound.insert(name.clone()); }
            Stmt::Assign { target, value, .. } => { collect_free_vars(target, bound, env, out); collect_free_vars(value, bound, env, out); }
            Stmt::If { cond, then_body, else_body, .. } => { collect_free_vars(cond, bound, env, out); collect_stmt_free_vars(then_body, &mut bound.clone(), env, out); collect_stmt_free_vars(else_body, &mut bound.clone(), env, out); }
            Stmt::Return { value: Some(v), .. } | Stmt::Pre { cond: v, .. } | Stmt::ExprStmt { expr: v, .. } => collect_free_vars(v, bound, env, out),
            Stmt::While { cond, body, .. } => { collect_free_vars(cond, bound, env, out); collect_stmt_free_vars(body, &mut bound.clone(), env, out); }
            _ => {}
        }
    }
}

fn collect_pat_bindings(pat: &Pattern, bound: &mut HashSet<String>) {
    match pat {
        Pattern::Binding(n, _) => { bound.insert(n.clone()); }
        Pattern::Variant { bindings, .. } => { for b in bindings { collect_pat_bindings(b, bound); } }
        _ => {}
    }
}
