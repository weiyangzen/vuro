// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Bounded Zero-GC Monomorphization Engine (`MAX_MONO_DEPTH = 16`), Trait Method
//! Devirtualization (0 Vtables / 0 Heap Boxing), and Polymorphic Auto-SoA `Table<T>` Lowering.

use std::collections::{BTreeMap, HashMap, HashSet};
use crate::ast::*;
use crate::solver::{lower_type_pattern, TraitSolver, Ty, Unifier};
use vuro_v15_unified::{
    align_up, BinOp, Diagnostic, EffectKind, HirModule, PrimType, Span, UnaryOp,
};

/// Maximum nested generic specialization depth before static `E_MONO_DEPTH` rejection.
pub const MAX_MONO_DEPTH: usize = 16;

/// Frozen `vuro_rt_v1` SIMD128 SoA column base alignment in bytes.
pub const VURO_RT_V1_SOA_ALIGN: u32 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonoSoaColumn {
    pub path: String,
    pub ty_name: String,
    pub byte_offset: u32,
    pub byte_size: u32,
    pub align: u32,
    pub buffer_align_bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonoSoaTableInfo {
    pub struct_name: String,
    pub columns: Vec<MonoSoaColumn>,
    pub total_row_bytes: u32,
    pub padded_row_stride_16b: u32,
    pub zero_heap_boxing: bool,
}

#[derive(Debug, Clone)]
pub struct MonomorphOutput {
    pub lowered_v16_source: String,
    pub hir: HirModule,
    pub specialized_structs: Vec<String>,
    pub specialized_enums: Vec<String>,
    pub specialized_fns: Vec<String>,
    pub devirtualized_trait_calls: usize,
    pub polymorphic_soa_tables: BTreeMap<String, MonoSoaTableInfo>,
    pub max_mono_depth_seen: usize,
    pub zero_vtable_calls: bool,
    pub zero_heap_boxing: bool,
}

#[derive(Clone)]
struct EmittedStruct {
    mangled: String,
    fields: Vec<(String, Ty)>,
}

#[derive(Clone)]
struct EmittedEnum {
    mangled: String,
    variants: Vec<(String, Vec<Ty>)>,
}

struct EmittedFn {
    is_shader: Option<u32>,
    name: String,
    params: Vec<(String, bool, bool, Ty)>,
    ret: Ty,
    effect: EffectKind,
    body_code: String,
}

pub fn monomorphize_module(module: &V2Module) -> Result<MonomorphOutput, Vec<Diagnostic>> {
    let solver = TraitSolver::build(module)?;
    let mut mono = Monomorphizer {
        module,
        solver,
        structs_done: BTreeMap::new(),
        enums_done: BTreeMap::new(),
        fn_sigs: HashMap::new(),
        fns_done: Vec::new(),
        fns_started: HashSet::new(),
        active_stack: Vec::new(),
        struct_visiting: HashSet::new(),
        soa_tables: BTreeMap::new(),
        devirtualized_calls: 0,
        max_depth_seen: 0,
        diags: Vec::new(),
    };
    mono.run()?;
    let lowered = mono.emit_v16_source();
    let hir = vuro_v15_unified::compile_source(&lowered)?;
    let mut polymorphic_soa_tables = BTreeMap::new();
    for (sname, layout) in &hir.soa_layouts {
        let cols = layout
            .columns
            .iter()
            .map(|c| MonoSoaColumn {
                path: c.path.clone(),
                ty_name: c.ty.display_name(),
                byte_offset: c.byte_offset,
                byte_size: c.byte_size,
                align: c.align,
                buffer_align_bytes: VURO_RT_V1_SOA_ALIGN,
            })
            .collect();
        polymorphic_soa_tables.insert(
            sname.clone(),
            MonoSoaTableInfo {
                struct_name: sname.clone(),
                columns: cols,
                total_row_bytes: layout.total_row_bytes,
                padded_row_stride_16b: align_up(layout.total_row_bytes, VURO_RT_V1_SOA_ALIGN),
                zero_heap_boxing: true,
            },
        );
    }
    Ok(MonomorphOutput {
        lowered_v16_source: lowered,
        hir,
        specialized_structs: mono.structs_done.keys().cloned().collect(),
        specialized_enums: mono.enums_done.keys().cloned().collect(),
        specialized_fns: mono.fns_done.iter().map(|f| f.name.clone()).collect(),
        devirtualized_trait_calls: mono.devirtualized_calls,
        polymorphic_soa_tables,
        max_mono_depth_seen: mono.max_depth_seen,
        zero_vtable_calls: true,
        zero_heap_boxing: true,
    })
}

struct Monomorphizer<'a> {
    module: &'a V2Module,
    solver: TraitSolver<'a>,
    structs_done: BTreeMap<String, EmittedStruct>,
    enums_done: BTreeMap<String, EmittedEnum>,
    fn_sigs: HashMap<String, (Vec<Ty>, Ty)>,
    fns_done: Vec<EmittedFn>,
    fns_started: HashSet<String>,
    active_stack: Vec<String>,
    struct_visiting: HashSet<String>,
    soa_tables: BTreeMap<String, Span>,
    devirtualized_calls: usize,
    max_depth_seen: usize,
    diags: Vec<Diagnostic>,
}

impl<'a> Monomorphizer<'a> {
    fn run(&mut self) -> Result<(), Vec<Diagnostic>> {
        // 1. Instantiate all concrete (non-generic) structs and enums
        for item in &self.module.items {
            match item {
                V2Item::Struct(s) if s.type_params.is_empty() && !s.is_external => {
                    let _ = self.ensure_struct(&s.name, &[], s.span);
                }
                V2Item::Enum(e) if e.type_params.is_empty() && !e.is_external => {
                    let _ = self.ensure_enum(&e.name, &[], e.span);
                }
                _ => {}
            }
        }
        // 2. Instantiate all concrete top-level functions (which transitively monomorphize generics & traits)
        let concrete_fns: Vec<&'a V2FnDef> = self
            .module
            .items
            .iter()
            .filter_map(|it| match it {
                V2Item::Fn(f) if f.type_params.is_empty() => Some(f),
                _ => None,
            })
            .collect();
        for f in concrete_fns {
            let _ = self.instantiate_fn(f, &[], HashMap::new(), f.name.clone(), f.span);
        }
        // 3. Validate all polymorphic SoA Table<T> targets for Law 1 (no recursive ADT/struct)
        let tables: Vec<(String, Span)> = self.soa_tables.iter().map(|(k, v)| (k.clone(), *v)).collect();
        for (tname, sp) in tables {
            self.check_soa_non_recursive(&tname, &mut HashSet::new(), sp);
        }
        if self.diags.is_empty() {
            Ok(())
        } else {
            Err(std::mem::take(&mut self.diags))
        }
    }

    fn check_soa_non_recursive(&mut self, name: &str, visiting: &mut HashSet<String>, span: Span) {
        if !visiting.insert(name.to_string()) {
            self.diags.push(Diagnostic::new(
                "E_RECURSIVE_IN_TABLE",
                format!("recursive type `{}` cannot be placed in polymorphic Table<T> (Anti-Cartesian Law 1)", name),
                span,
                Some(format!("Store `{}` in `Pool<{}>` and use `Handle<{}>`.", name, name, name)),
            ));
            return;
        }
        if let Some(st) = self.structs_done.get(name).cloned() {
            for (_, fty) in &st.fields {
                self.check_soa_ty_non_recursive(fty, visiting, span);
            }
        } else if let Some(en) = self.enums_done.get(name).cloned() {
            for (_, payload) in &en.variants {
                for pty in payload {
                    self.check_soa_ty_non_recursive(pty, visiting, span);
                }
            }
        }
        visiting.remove(name);
    }

    fn check_soa_ty_non_recursive(&mut self, ty: &Ty, visiting: &mut HashSet<String>, span: Span) {
        if let Ty::Nominal { name, args } = ty {
            let mangled = Ty::Nominal { name: name.clone(), args: args.clone() }.mangle();
            self.check_soa_non_recursive(&mangled, visiting, span);
        }
    }

    fn ensure_ty_instantiated(&mut self, ty: &Ty, span: Span) {
        match ty {
            Ty::Prim(_) | Ty::Var(_) | Ty::Param(_) => {}
            Ty::Table(inner) => {
                self.ensure_ty_instantiated(inner, span);
                if let Ty::Nominal { .. } = inner.as_ref() {
                    self.soa_tables.insert(inner.mangle(), span);
                }
            }
            Ty::Nominal { name, args } => {
                if self.solver.structs.contains_key(name) {
                    let _ = self.ensure_struct(name, args, span);
                } else if self.solver.enums.contains_key(name) {
                    let _ = self.ensure_enum(name, args, span);
                }
            }
        }
    }

    fn ensure_struct(&mut self, name: &str, args: &[Ty], span: Span) -> Result<String, ()> {
        let mangled = Ty::Nominal { name: name.into(), args: args.to_vec() }.mangle();
        if self.structs_done.contains_key(&mangled) || self.struct_visiting.contains(&mangled) {
            return Ok(mangled);
        }
        let Some(&sdef) = self.solver.structs.get(name) else {
            self.diags.push(Diagnostic::new("E_UNBOUND", format!("unknown struct `{}`", name), span, None));
            return Err(());
        };
        if sdef.type_params.len() != args.len() {
            self.diags.push(Diagnostic::new(
                "E_TYPE_ARITY",
                format!("struct `{}` expects {} type arg(s), found {}", name, sdef.type_params.len(), args.len()),
                span,
                None,
            ));
            return Err(());
        }
        let mut subst = HashMap::new();
        for (tp, arg) in sdef.type_params.iter().zip(args.iter()) {
            subst.insert(tp.name.clone(), arg.clone());
        }
        if let Err(d) = self.solver.verify_bounds(&sdef.type_params, &sdef.where_preds, &subst, span) {
            self.diags.push(d);
            return Err(());
        }
        self.struct_visiting.insert(mangled.clone());
        let mut fields = Vec::new();
        for (fname, fty_expr, fsp) in &sdef.fields {
            match self.solver.resolve_concrete_type(fty_expr, &subst, *fsp) {
                Ok(fty) => {
                    self.ensure_ty_instantiated(&fty, *fsp);
                    fields.push((fname.clone(), fty));
                }
                Err(d) => self.diags.push(d),
            }
        }
        self.struct_visiting.remove(&mangled);
        self.structs_done.insert(mangled.clone(), EmittedStruct { mangled: mangled.clone(), fields });
        Ok(mangled)
    }

    fn ensure_enum(&mut self, name: &str, args: &[Ty], span: Span) -> Result<String, ()> {
        let mangled = Ty::Nominal { name: name.into(), args: args.to_vec() }.mangle();
        if self.enums_done.contains_key(&mangled) || self.struct_visiting.contains(&mangled) {
            return Ok(mangled);
        }
        let Some(&edef) = self.solver.enums.get(name) else {
            self.diags.push(Diagnostic::new("E_UNBOUND", format!("unknown enum `{}`", name), span, None));
            return Err(());
        };
        let mut subst = HashMap::new();
        for (tp, arg) in edef.type_params.iter().zip(args.iter()) {
            subst.insert(tp.name.clone(), arg.clone());
        }
        self.struct_visiting.insert(mangled.clone());
        let mut variants = Vec::new();
        for (vname, payload_exprs, vsp) in &edef.variants {
            let mut ptys = Vec::new();
            for pe in payload_exprs {
                match self.solver.resolve_concrete_type(pe, &subst, *vsp) {
                    Ok(pty) => {
                        self.ensure_ty_instantiated(&pty, *vsp);
                        ptys.push(pty);
                    }
                    Err(d) => self.diags.push(d),
                }
            }
            variants.push((vname.clone(), ptys));
        }
        self.struct_visiting.remove(&mangled);
        self.enums_done.insert(mangled.clone(), EmittedEnum { mangled: mangled.clone(), variants });
        Ok(mangled)
    }

    fn instantiate_fn(
        &mut self,
        fdef: &V2FnDef,
        type_args: &[Ty],
        mut subst: HashMap<String, Ty>,
        mangled_name: String,
        call_span: Span,
    ) -> Result<(String, Vec<Ty>, Ty), ()> {
        if let Some((ptys, rty)) = self.fn_sigs.get(&mangled_name).cloned() {
            return Ok((mangled_name, ptys, rty));
        }
        let depth = self.active_stack.len() + 1;
        if depth > self.max_depth_seen {
            self.max_depth_seen = depth;
        }
        if depth > MAX_MONO_DEPTH {
            self.diags.push(Diagnostic::new(
                "E_MONO_DEPTH",
                format!(
                    "generic monomorphization depth exceeded MAX_MONO_DEPTH={} while instantiating `{}` (chain: {})",
                    MAX_MONO_DEPTH,
                    mangled_name,
                    self.active_stack.join(" -> ")
                ),
                call_span,
                Some("Break infinite polymorphic recursion or bound generic nesting depth <= 16.".into()),
            ));
            return Err(());
        }

        if fdef.type_params.len() != type_args.len() {
            self.diags.push(Diagnostic::new(
                "E_TYPE_ARITY",
                format!("function `{}` expects {} type arg(s), found {}", fdef.name, fdef.type_params.len(), type_args.len()),
                call_span,
                None,
            ));
            return Err(());
        }
        for (tp, arg) in fdef.type_params.iter().zip(type_args.iter()) {
            subst.insert(tp.name.clone(), arg.clone());
        }
        if let Err(d) = self.solver.verify_bounds(&fdef.type_params, &fdef.where_preds, &subst, call_span) {
            self.diags.push(d);
            return Err(());
        }

        let mut params = Vec::new();
        let mut param_tys = Vec::new();
        let mut locals: HashMap<String, Ty> = HashMap::new();
        for p in &fdef.params {
            let pty = match self.solver.resolve_concrete_type(&p.ty, &subst, p.span) {
                Ok(t) => t,
                Err(d) => { self.diags.push(d); return Err(()); }
            };
            self.ensure_ty_instantiated(&pty, p.span);
            let pname = if p.name == "self" { "__self".to_string() } else { p.name.clone() };
            locals.insert(p.name.clone(), pty.clone());
            param_tys.push(pty.clone());
            params.push((pname, p.is_inout, p.is_mut, pty));
        }
        let ret = match self.solver.resolve_concrete_type(&fdef.ret, &subst, fdef.ret.span()) {
            Ok(t) => t,
            Err(d) => { self.diags.push(d); return Err(()); }
        };
        self.ensure_ty_instantiated(&ret, fdef.span);

        self.fn_sigs.insert(mangled_name.clone(), (param_tys.clone(), ret.clone()));
        if !self.fns_started.insert(mangled_name.clone()) {
            return Ok((mangled_name, param_tys, ret));
        }

        self.active_stack.push(mangled_name.clone());
        let mut body_code = String::new();
        for s in &fdef.body {
            self.lower_stmt(s, &subst, &mut locals, &mut body_code, 1);
        }
        self.active_stack.pop();

        self.fns_done.push(EmittedFn {
            is_shader: fdef.is_shader,
            name: mangled_name.clone(),
            params,
            ret: ret.clone(),
            effect: fdef.effect,
            body_code,
        });
        Ok((mangled_name, param_tys, ret))
    }

    fn lower_stmt(
        &mut self,
        stmt: &V2Stmt,
        subst: &HashMap<String, Ty>,
        locals: &mut HashMap<String, Ty>,
        out: &mut String,
        indent: usize,
    ) {
        let pad = "    ".repeat(indent);
        match stmt {
            V2Stmt::Let { name, is_mut, ty, value, span } => {
                let expected = ty.as_ref().and_then(|t| match self.solver.resolve_concrete_type(t, subst, *span) {
                    Ok(ct) => { self.ensure_ty_instantiated(&ct, *span); Some(ct) }
                    Err(d) => { self.diags.push(d); None }
                });
                let (val_code, val_ty) = self.lower_expr(value, subst, locals, expected.as_ref());
                let final_ty = if let Some(exp) = expected {
                    if val_ty != exp && !matches!(val_ty, Ty::Var(_)) {
                        self.diags.push(Diagnostic::new(
                            "E_TYPE",
                            format!("let `{}` type mismatch: expected `{}`, found `{}`", name, exp.display(), val_ty.display()),
                            *span,
                            None,
                        ));
                    }
                    exp
                } else {
                    val_ty
                };
                self.ensure_ty_instantiated(&final_ty, *span);
                locals.insert(name.clone(), final_ty.clone());
                let mut_kw = if *is_mut { "mut " } else { "" };
                out.push_str(&format!("{}let {}{}: {} = {};\n", pad, mut_kw, name, emit_ty(&final_ty), val_code));
            }
            V2Stmt::Assign { target, op, value, .. } => {
                let (tcode, tty) = self.lower_expr(target, subst, locals, None);
                let (vcode, _) = self.lower_expr(value, subst, locals, Some(&tty));
                let op_s = match op {
                    V2AssignOp::Assign => "=",
                    V2AssignOp::AddAssign => "+=",
                    V2AssignOp::SubAssign => "-=",
                    V2AssignOp::MulAssign => "*=",
                };
                out.push_str(&format!("{}{} {} {};\n", pad, tcode, op_s, vcode));
            }
            V2Stmt::If { cond, then_body, else_body, .. } => {
                let (ccode, _) = self.lower_expr(cond, subst, locals, Some(&Ty::Prim(PrimType::Bool)));
                out.push_str(&format!("{}if {} {{\n", pad, ccode));
                let mut then_locals = locals.clone();
                for s in then_body { self.lower_stmt(s, subst, &mut then_locals, out, indent + 1); }
                if else_body.is_empty() {
                    out.push_str(&format!("{}}}\n", pad));
                } else {
                    out.push_str(&format!("{}}} else {{\n", pad));
                    let mut else_locals = locals.clone();
                    for s in else_body { self.lower_stmt(s, subst, &mut else_locals, out, indent + 1); }
                    out.push_str(&format!("{}}}\n", pad));
                }
            }
            V2Stmt::ForRange { var, start, end, body, .. } => {
                let (scode, sty) = self.lower_expr(start, subst, locals, None);
                let (ecode, _) = self.lower_expr(end, subst, locals, Some(&sty));
                let mut loop_locals = locals.clone();
                let vty = if matches!(sty, Ty::Prim(p) if p.is_int()) { sty } else { Ty::Prim(PrimType::U32) };
                loop_locals.insert(var.clone(), vty);
                out.push_str(&format!("{}for {} in {}..{} {{\n", pad, var, scode, ecode));
                for s in body { self.lower_stmt(s, subst, &mut loop_locals, out, indent + 1); }
                out.push_str(&format!("{}}}\n", pad));
            }
            V2Stmt::While { cond, body, .. } => {
                let (ccode, _) = self.lower_expr(cond, subst, locals, Some(&Ty::Prim(PrimType::Bool)));
                out.push_str(&format!("{}while {} {{\n", pad, ccode));
                let mut loop_locals = locals.clone();
                for s in body { self.lower_stmt(s, subst, &mut loop_locals, out, indent + 1); }
                out.push_str(&format!("{}}}\n", pad));
            }
            V2Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    let (vcode, _) = self.lower_expr(v, subst, locals, None);
                    out.push_str(&format!("{}return {};\n", pad, vcode));
                } else {
                    out.push_str(&format!("{}return;\n", pad));
                }
            }
            V2Stmt::Lease { targets, body, .. } => {
                out.push_str(&format!("{}lease({}) {{\n", pad, targets.join(", ")));
                let mut l_locals = locals.clone();
                for s in body { self.lower_stmt(s, subst, &mut l_locals, out, indent + 1); }
                out.push_str(&format!("{}}}\n", pad));
            }
            V2Stmt::ExprStmt { expr, .. } => {
                let (ecode, _) = self.lower_expr(expr, subst, locals, None);
                out.push_str(&format!("{}{};\n", pad, ecode));
            }
        }
    }

    fn lower_expr(
        &mut self,
        expr: &V2Expr,
        subst: &HashMap<String, Ty>,
        locals: &HashMap<String, Ty>,
        expected: Option<&Ty>,
    ) -> (String, Ty) {
        match &expr.kind {
            V2ExprKind::IntLit { value, suffix } => {
                let ty = if let Some(sfx) = suffix {
                    PrimType::from_name(sfx).map(Ty::Prim).unwrap_or(Ty::Prim(PrimType::I32))
                } else if let Some(Ty::Prim(p)) = expected {
                    if p.is_int() { Ty::Prim(*p) } else { Ty::Prim(PrimType::I32) }
                } else {
                    Ty::Prim(PrimType::I32)
                };
                let lit = match ty {
                    Ty::Prim(PrimType::U32) => format!("{}u32", value),
                    Ty::Prim(PrimType::U64) => format!("{}u64", value),
                    Ty::Prim(PrimType::I64) => format!("{}i64", value),
                    Ty::Prim(PrimType::U8) => format!("{}u8", value),
                    _ => format!("{}", value),
                };
                (lit, ty)
            }
            V2ExprKind::FloatLit { value, suffix } => {
                let ty = if let Some(sfx) = suffix {
                    PrimType::from_name(sfx).map(Ty::Prim).unwrap_or(Ty::Prim(PrimType::F32))
                } else if let Some(Ty::Prim(p)) = expected {
                    if p.is_float() { Ty::Prim(*p) } else { Ty::Prim(PrimType::F32) }
                } else {
                    Ty::Prim(PrimType::F32)
                };
                let mut s = format!("{}", value);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') { s.push_str(".0"); }
                let lit = match ty {
                    Ty::Prim(PrimType::F64) => format!("{}f64", s),
                    _ => format!("{}f32", s),
                };
                (lit, ty)
            }
            V2ExprKind::BoolLit(b) => (if *b { "true" } else { "false" }.into(), Ty::Prim(PrimType::Bool)),
            V2ExprKind::Ident(name) => {
                let emitted = if name == "self" { "__self".to_string() } else { name.clone() };
                let ty = locals.get(name).cloned().unwrap_or(Ty::Prim(PrimType::I32));
                (emitted, ty)
            }
            V2ExprKind::Unary { op, expr: inner } => {
                let (code, ty) = self.lower_expr(inner, subst, locals, expected);
                let sym = match op { UnaryOp::Neg => "-", UnaryOp::Not => "!", UnaryOp::BitNot => "~" };
                (format!("({}{})", sym, code), ty)
            }
            V2ExprKind::Binary { op, lhs, rhs } => {
                let (lc, lt) = self.lower_expr(lhs, subst, locals, expected);
                let (rc, rt) = self.lower_expr(rhs, subst, locals, Some(&lt));
                if lt != rt && !matches!(lt, Ty::Var(_)) && !matches!(rt, Ty::Var(_)) {
                    self.diags.push(Diagnostic::new(
                        "E_TYPE",
                        format!("binary operator `{:?}` type mismatch: `{}` vs `{}`", op, lt.display(), rt.display()),
                        expr.span,
                        None,
                    ));
                }
                let sym = match op {
                    BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*", BinOp::Div => "/", BinOp::Rem => "%",
                    BinOp::Eq => "==", BinOp::Ne => "!=", BinOp::Lt => "<", BinOp::Le => "<=",
                    BinOp::Gt => ">", BinOp::Ge => ">=", BinOp::And => "&&", BinOp::Or => "||",
                    BinOp::BitAnd => "&", BinOp::BitOr => "|", BinOp::BitXor => "^",
                    BinOp::Shl => "<<", BinOp::Shr => ">>",
                };
                let out_ty = match op {
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::And | BinOp::Or => {
                        Ty::Prim(PrimType::Bool)
                    }
                    _ => lt,
                };
                (format!("({} {} {})", lc, sym, rc), out_ty)
            }
            V2ExprKind::Field { base, field } => {
                let (bc, bty) = self.lower_expr(base, subst, locals, None);
                let fty = match &bty {
                    Ty::Nominal { name, args } => {
                        let mangled = Ty::Nominal { name: name.clone(), args: args.clone() }.mangle();
                        self.structs_done
                            .get(&mangled)
                            .and_then(|s| s.fields.iter().find(|(fn_, _)| fn_ == field).map(|(_, t)| t.clone()))
                            .unwrap_or(Ty::Prim(PrimType::F32))
                    }
                    Ty::Table(inner) => {
                        // Auto-SoA column projection `ps.pos` -> keeps tracking nested struct field type
                        if let Ty::Nominal { name, args } = inner.as_ref() {
                            let mangled = Ty::Nominal { name: name.clone(), args: args.clone() }.mangle();
                            self.structs_done
                                .get(&mangled)
                                .and_then(|s| s.fields.iter().find(|(fn_, _)| fn_ == field).map(|(_, t)| t.clone()))
                                .unwrap_or(Ty::Prim(PrimType::F32))
                        } else {
                            Ty::Prim(PrimType::F32)
                        }
                    }
                    _ => Ty::Prim(PrimType::F32),
                };
                (format!("{}.{}", bc, field), fty)
            }
            V2ExprKind::Index { base, index } => {
                let (bc, bty) = self.lower_expr(base, subst, locals, None);
                let (ic, _) = self.lower_expr(index, subst, locals, Some(&Ty::Prim(PrimType::U32)));
                let elem_ty = match bty {
                    Ty::Table(inner) => *inner,
                    other => other,
                };
                (format!("{}[{}]", bc, ic), elem_ty)
            }
            V2ExprKind::StructLit { name, type_args, fields } => {
                let Some(&sdef) = self.solver.structs.get(name) else {
                    self.diags.push(Diagnostic::new("E_UNBOUND", format!("unknown struct `{}`", name), expr.span, None));
                    return ("0".into(), Ty::Prim(PrimType::I32));
                };
                let resolved_targs = self.infer_struct_type_args(sdef, type_args, fields, subst, locals, expected, expr.span);
                let mangled = match self.ensure_struct(name, &resolved_targs, expr.span) {
                    Ok(m) => m,
                    Err(()) => return ("0".into(), Ty::Prim(PrimType::I32)),
                };
                let mut f_codes = Vec::new();
                let expected_fields = self.structs_done.get(&mangled).map(|s| s.fields.clone()).unwrap_or_default();
                for (fname, fval) in fields {
                    let exp_fty = expected_fields.iter().find(|(n, _)| n == fname).map(|(_, t)| t);
                    let (fc, fty) = self.lower_expr(fval, subst, locals, exp_fty);
                    if let Some(ef) = exp_fty {
                        if &fty != ef && !matches!(fty, Ty::Var(_)) {
                            self.diags.push(Diagnostic::new(
                                "E_TYPE",
                                format!("field `{}.{}` expects `{}`, found `{}`", mangled, fname, ef.display(), fty.display()),
                                fval.span,
                                None,
                            ));
                        }
                    }
                    f_codes.push(format!("{}: {}", fname, fc));
                }
                let ty = Ty::Nominal { name: name.clone(), args: resolved_targs };
                (format!("{} {{ {} }}", mangled, f_codes.join(", ")), ty)
            }
            V2ExprKind::EnumLit { enum_name, type_args, variant, args } => {
                let mut rtargs = Vec::new();
                for ta in type_args {
                    if let Ok(t) = self.solver.resolve_concrete_type(ta, subst, ta.span()) { rtargs.push(t); }
                }
                let mangled = self.ensure_enum(enum_name, &rtargs, expr.span).unwrap_or_else(|_| enum_name.clone());
                let acodes: Vec<String> = args.iter().map(|a| self.lower_expr(a, subst, locals, None).0).collect();
                let ty = Ty::Nominal { name: enum_name.clone(), args: rtargs };
                if acodes.is_empty() {
                    (format!("{}::{}", mangled, variant), ty)
                } else {
                    (format!("{}::{}({})", mangled, variant, acodes.join(", ")), ty)
                }
            }
            V2ExprKind::StaticCall { ty, method, args } => {
                let cty = match self.solver.resolve_concrete_type(ty, subst, ty.span()) {
                    Ok(t) => t,
                    Err(d) => { self.diags.push(d); return ("0".into(), Ty::Prim(PrimType::I32)); }
                };
                self.ensure_ty_instantiated(&cty, expr.span);
                if let Ty::Table(inner) = &cty {
                    let acodes: Vec<String> = args.iter().map(|a| self.lower_expr(a, subst, locals, Some(&Ty::Prim(PrimType::U32))).0).collect();
                    return (format!("Table::<{}>::{}({})", inner.mangle(), method, acodes.join(", ")), cty);
                }
                // Static trait/inherent method call: `T::zero()` or `Vec2::<f32>::zero()`
                match self.solver.find_method_impl(&cty, method, expr.span) {
                    Ok((impl_idx, m_idx, sm)) => {
                        self.devirtualized_calls += 1;
                        let im = self.solver.impls[impl_idx].clone();
                        let mdef = im.methods[m_idx].clone();
                        let tr_tag = im.trait_name.as_deref().unwrap_or("inherent");
                        let mangled_fn = format!("__impl_{}_{}_{}", cty.mangle(), tr_tag, mdef.name);
                        let mut acodes = Vec::new();
                        for a in args {
                            acodes.push(self.lower_expr(a, subst, locals, None).0);
                        }
                        if let Ok((mname, _, rty)) = self.instantiate_fn(&mdef, &[], sm.subst, mangled_fn, expr.span) {
                            (format!("{}({})", mname, acodes.join(", ")), rty)
                        } else {
                            ("0".into(), Ty::Prim(PrimType::I32))
                        }
                    }
                    Err(d) => {
                        self.diags.push(d);
                        ("0".into(), Ty::Prim(PrimType::I32))
                    }
                }
            }
            V2ExprKind::MethodCall { receiver, method, args, .. } => {
                let (rc, rty) = self.lower_expr(receiver, subst, locals, None);
                // Built-in Table<T> methods
                if let Ty::Table(inner) = &rty {
                    if method == "len" {
                        return (format!("{}.len()", rc), Ty::Prim(PrimType::U32));
                    }
                    if method == "push" {
                        let ac: Vec<String> = args.iter().map(|a| self.lower_expr(a, subst, locals, Some(inner)).0).collect();
                        return (format!("{}.push({})", rc, ac.join(", ")), Ty::Prim(PrimType::Void));
                    }
                }
                // Trait / Inherent method call devirtualization (0 vtables!)
                match self.solver.find_method_impl(&rty, method, expr.span) {
                    Ok((impl_idx, m_idx, sm)) => {
                        self.devirtualized_calls += 1;
                        let im = self.solver.impls[impl_idx].clone();
                        let mdef = im.methods[m_idx].clone();
                        let tr_tag = im.trait_name.as_deref().unwrap_or("inherent");
                        let mangled_fn = format!("__impl_{}_{}_{}", rty.mangle(), tr_tag, mdef.name);
                        let mut acodes = vec![rc];
                        for (i, a) in args.iter().enumerate() {
                            let exp = mdef.params.get(i + 1).and_then(|p| self.solver.resolve_concrete_type(&p.ty, &sm.subst, p.span).ok());
                            acodes.push(self.lower_expr(a, subst, locals, exp.as_ref()).0);
                        }
                        if let Ok((mname, _, rty_out)) = self.instantiate_fn(&mdef, &[], sm.subst, mangled_fn, expr.span) {
                            (format!("{}({})", mname, acodes.join(", ")), rty_out)
                        } else {
                            ("0".into(), Ty::Prim(PrimType::I32))
                        }
                    }
                    Err(d) => {
                        self.diags.push(d);
                        ("0".into(), Ty::Prim(PrimType::I32))
                    }
                }
            }
            V2ExprKind::Call { callee, type_args, args } => {
                // Built-in primitive casts & reductions & math intrinsics
                if let Some(p) = PrimType::from_name(callee) {
                    let ac: Vec<String> = args.iter().map(|a| self.lower_expr(a, subst, locals, None).0).collect();
                    return (format!("{}({})", callee, ac.join(", ")), Ty::Prim(p));
                }
                if callee == "reduce_sum" || callee == "reduce_max" {
                    let (ac, aty) = self.lower_expr(&args[0], subst, locals, None);
                    return (format!("{}({})", callee, ac), aty);
                }
                if vuro_v15_unified::MathOp::from_name(callee).is_some() {
                    let mut ac = Vec::new();
                    let mut first_ty = Ty::Prim(PrimType::F32);
                    for (idx, a) in args.iter().enumerate() {
                        let (c, t) = self.lower_expr(a, subst, locals, if idx == 0 { expected } else { Some(&first_ty) });
                        if idx == 0 { first_ty = t; }
                        ac.push(c);
                    }
                    return (format!("{}({})", callee, ac.join(", ")), first_ty);
                }

                let Some(&fdef) = self.solver.fns.get(callee) else {
                    self.diags.push(Diagnostic::new("E_UNBOUND", format!("unknown function `{}`", callee), expr.span, None));
                    return ("0".into(), Ty::Prim(PrimType::I32));
                };
                if fdef.params.len() != args.len() {
                    self.diags.push(Diagnostic::new(
                        "E_ARITY",
                        format!("function `{}` expects {} arg(s), found {}", callee, fdef.params.len(), args.len()),
                        expr.span,
                        None,
                    ));
                    return ("0".into(), Ty::Prim(PrimType::I32));
                }

                // Hindley-Milner inference of omitted generic type arguments
                let resolved_targs = self.infer_fn_type_args(fdef, type_args, args, subst, locals, expected, expr.span);
                let mut arg_codes = Vec::new();
                let mut fn_subst = HashMap::new();
                for (tp, ta) in fdef.type_params.iter().zip(resolved_targs.iter()) {
                    fn_subst.insert(tp.name.clone(), ta.clone());
                }
                for (p, a) in fdef.params.iter().zip(args.iter()) {
                    let exp = self.solver.resolve_concrete_type(&p.ty, &fn_subst, p.span).ok();
                    let (ac, aty) = self.lower_expr(a, subst, locals, exp.as_ref());
                    if let Some(ef) = exp {
                        if aty != ef && !matches!(aty, Ty::Var(_)) {
                            self.diags.push(Diagnostic::new(
                                "E_TYPE",
                                format!("argument `{}` to `{}` expects `{}`, found `{}`", p.name, callee, ef.display(), aty.display()),
                                a.span,
                                None,
                            ));
                        }
                    }
                    arg_codes.push(ac);
                }
                let mangled = if resolved_targs.is_empty() {
                    fdef.name.clone()
                } else {
                    let s: Vec<String> = resolved_targs.iter().map(Ty::mangle).collect();
                    format!("{}__{}", fdef.name, s.join("__"))
                };
                match self.instantiate_fn(fdef, &resolved_targs, HashMap::new(), mangled, expr.span) {
                    Ok((mname, _, rty)) => (format!("{}({})", mname, arg_codes.join(", ")), rty),
                    Err(()) => ("0".into(), Ty::Prim(PrimType::I32)),
                }
            }
        }
    }

    fn infer_struct_type_args(
        &mut self,
        sdef: &V2StructDef,
        explicit: &[V2TypeExpr],
        fields: &[(String, V2Expr)],
        subst: &HashMap<String, Ty>,
        locals: &HashMap<String, Ty>,
        expected: Option<&Ty>,
        span: Span,
    ) -> Vec<Ty> {
        if !explicit.is_empty() || sdef.type_params.is_empty() {
            return explicit
                .iter()
                .filter_map(|t| match self.solver.resolve_concrete_type(t, subst, t.span()) {
                    Ok(ct) => Some(ct),
                    Err(d) => { self.diags.push(d); None }
                })
                .collect();
        }
        let mut u = Unifier::default();
        let tp_set: HashSet<&str> = sdef.type_params.iter().map(|tp| tp.name.as_str()).collect();
        let mut vars: HashMap<String, Ty> = HashMap::new();
        for tp in &sdef.type_params { vars.insert(tp.name.clone(), u.fresh()); }
        if let Some(Ty::Nominal { name, args }) = expected {
            if name == &sdef.name && args.len() == sdef.type_params.len() {
                for (tp, arg) in sdef.type_params.iter().zip(args.iter()) {
                    let _ = u.unify(&vars[&tp.name], arg, span);
                }
            }
        }
        for (fname, fexpr) in fields {
            if let Some((_, fty_expr, _)) = sdef.fields.iter().find(|(n, _, _)| n == fname) {
                let pat = lower_type_pattern(fty_expr, &tp_set).subst_params(&vars);
                let (_, val_ty) = self.lower_expr(fexpr, subst, locals, None);
                if let Err(d) = u.unify(&pat, &val_ty, fexpr.span) {
                    self.diags.push(d);
                }
            }
        }
        let mut out = Vec::new();
        for tp in &sdef.type_params {
            let r = u.resolve(&vars[&tp.name]);
            if !r.is_concrete() {
                self.diags.push(Diagnostic::new(
                    "E_TYPE_AMBIGUOUS",
                    format!("cannot infer type parameter `{}` for struct `{}`", tp.name, sdef.name),
                    span,
                    Some(format!("Specify explicit turbofish `{}::<T>`.", sdef.name)),
                ));
                out.push(Ty::Prim(PrimType::I32));
            } else {
                out.push(r);
            }
        }
        out
    }

    fn infer_fn_type_args(
        &mut self,
        fdef: &V2FnDef,
        explicit: &[V2TypeExpr],
        args: &[V2Expr],
        subst: &HashMap<String, Ty>,
        locals: &HashMap<String, Ty>,
        expected: Option<&Ty>,
        span: Span,
    ) -> Vec<Ty> {
        if !explicit.is_empty() || fdef.type_params.is_empty() {
            return explicit
                .iter()
                .filter_map(|t| match self.solver.resolve_concrete_type(t, subst, t.span()) {
                    Ok(ct) => Some(ct),
                    Err(d) => { self.diags.push(d); None }
                })
                .collect();
        }
        let mut u = Unifier::default();
        let tp_set: HashSet<&str> = fdef.type_params.iter().map(|tp| tp.name.as_str()).collect();
        let mut vars: HashMap<String, Ty> = HashMap::new();
        for tp in &fdef.type_params { vars.insert(tp.name.clone(), u.fresh()); }
        for (p, a) in fdef.params.iter().zip(args.iter()) {
            if matches!(p.ty, V2TypeExpr::Assoc { .. }) {
                continue;
            }
            let pat = lower_type_pattern(&p.ty, &tp_set).subst_params(&vars);
            let (_, aty) = self.lower_expr(a, subst, locals, None);
            if let Err(d) = u.unify(&pat, &aty, a.span) {
                self.diags.push(d);
            }
        }
        if let Some(exp) = expected {
            if !matches!(fdef.ret, V2TypeExpr::Assoc { .. }) {
                let rpat = lower_type_pattern(&fdef.ret, &tp_set).subst_params(&vars);
                let _ = u.unify(&rpat, exp, span);
            }
        }
        let mut out = Vec::new();
        for tp in &fdef.type_params {
            let r = u.resolve(&vars[&tp.name]);
            if !r.is_concrete() {
                self.diags.push(Diagnostic::new(
                    "E_TYPE_AMBIGUOUS",
                    format!("cannot infer unconstrained type parameter `{}` in call to `{}`", tp.name, fdef.name),
                    span,
                    Some(format!("Pass explicit type arguments `{}::<...>(...)`.", fdef.name)),
                ));
                out.push(Ty::Prim(PrimType::I32));
            } else {
                out.push(r);
            }
        }
        out
    }

    fn emit_v16_source(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("module {};\n\n", self.module.module_path.join("::")));
        for st in self.structs_done.values() {
            let fs: Vec<String> = st.fields.iter().map(|(n, t)| format!("{}: {}", n, emit_ty(t))).collect();
            out.push_str(&format!("struct {} {{ {} }}\n", st.mangled, fs.join(", ")));
        }
        for en in self.enums_done.values() {
            let vs: Vec<String> = en
                .variants
                .iter()
                .map(|(vn, ps)| {
                    if ps.is_empty() {
                        vn.clone()
                    } else {
                        let p_s: Vec<String> = ps.iter().map(emit_ty).collect();
                        format!("{}({})", vn, p_s.join(", "))
                    }
                })
                .collect();
            out.push_str(&format!("enum {} {{ {} }}\n", en.mangled, vs.join(", ")));
        }
        out.push('\n');
        for f in &self.fns_done {
            if let Some(wg) = f.is_shader {
                out.push_str(&format!("@shader(workgroup = {})\n", wg));
            }
            let ps: Vec<String> = f
                .params
                .iter()
                .map(|(n, inout, is_mut, t)| {
                    let pfx = if *inout { "inout " } else if *is_mut { "mut " } else { "" };
                    format!("{}{}: {}", pfx, n, emit_ty(t))
                })
                .collect();
            let eff = match f.effect { EffectKind::Pure => "pure", EffectKind::Io => "io" };
            out.push_str(&format!(
                "fn {}({}) -> {} effect({}) {{\n{}}}\n\n",
                f.name,
                ps.join(", "),
                emit_ty(&f.ret),
                eff,
                f.body_code
            ));
        }
        out
    }
}

fn emit_ty(ty: &Ty) -> String {
    match ty {
        Ty::Prim(p) => p.name().to_string(),
        Ty::Nominal { .. } => ty.mangle(),
        Ty::Table(inner) => format!("Table<{}>", inner.mangle()),
        Ty::Var(_) | Ty::Param(_) => "i32".into(),
    }
}
