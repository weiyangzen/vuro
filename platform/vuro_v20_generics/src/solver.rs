// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Constraint-Based Hindley-Milner Type Unifier, Trait Solver, Associated Type Projector,
//! and Deterministic Coherence Checker (Orphan Rule + Non-Overlap Rule).

use std::collections::{BTreeMap, HashMap, HashSet};
use crate::ast::*;
use vuro_v15_unified::{Diagnostic, PrimType, Span};

pub const MAX_SOLVER_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    Prim(PrimType),
    Nominal { name: String, args: Vec<Ty> },
    Table(Box<Ty>),
    Var(usize),
    Param(String),
}

impl Ty {
    pub fn display(&self) -> String {
        match self {
            Self::Prim(p) => p.name().to_string(),
            Self::Nominal { name, args } if args.is_empty() => name.clone(),
            Self::Nominal { name, args } => {
                let s: Vec<String> = args.iter().map(Self::display).collect();
                format!("{}<{}>", name, s.join(", "))
            }
            Self::Table(inner) => format!("Table<{}>", inner.display()),
            Self::Var(id) => format!("?T{}", id),
            Self::Param(n) => n.clone(),
        }
    }

    pub fn mangle(&self) -> String {
        match self {
            Self::Prim(p) => p.name().to_string(),
            Self::Nominal { name, args } if args.is_empty() => name.clone(),
            Self::Nominal { name, args } => {
                let s: Vec<String> = args.iter().map(Self::mangle).collect();
                format!("{}__{}", name, s.join("__"))
            }
            Self::Table(inner) => format!("Table__{}", inner.mangle()),
            Self::Var(id) => format!("var{}", id),
            Self::Param(n) => n.clone(),
        }
    }

    pub fn is_concrete(&self) -> bool {
        match self {
            Self::Prim(_) => true,
            Self::Nominal { args, .. } => args.iter().all(Self::is_concrete),
            Self::Table(inner) => inner.is_concrete(),
            Self::Var(_) | Self::Param(_) => false,
        }
    }

    pub fn head_name(&self) -> Option<&str> {
        match self {
            Self::Prim(p) => Some(p.name()),
            Self::Nominal { name, .. } => Some(name.as_str()),
            Self::Table(_) => Some("Table"),
            Self::Var(_) | Self::Param(_) => None,
        }
    }

    pub fn subst_params(&self, map: &HashMap<String, Ty>) -> Ty {
        match self {
            Self::Param(n) => map.get(n).cloned().unwrap_or_else(|| self.clone()),
            Self::Nominal { name, args } => Self::Nominal {
                name: name.clone(),
                args: args.iter().map(|a| a.subst_params(map)).collect(),
            },
            Self::Table(inner) => Self::Table(Box::new(inner.subst_params(map))),
            _ => self.clone(),
        }
    }
}

/// Union-find Hindley-Milner unifier with occurs check.
#[derive(Debug, Default)]
pub struct Unifier {
    vars: Vec<Option<Ty>>,
}

impl Unifier {
    pub fn fresh(&mut self) -> Ty {
        let id = self.vars.len();
        self.vars.push(None);
        Ty::Var(id)
    }

    pub fn resolve(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Var(id) => match &self.vars[*id] {
                Some(t) => self.resolve(t),
                None => Ty::Var(*id),
            },
            Ty::Nominal { name, args } => Ty::Nominal {
                name: name.clone(),
                args: args.iter().map(|a| self.resolve(a)).collect(),
            },
            Ty::Table(inner) => Ty::Table(Box::new(self.resolve(inner))),
            _ => ty.clone(),
        }
    }

    fn occurs(&self, id: usize, ty: &Ty) -> bool {
        match self.resolve(ty) {
            Ty::Var(v) => v == id,
            Ty::Nominal { args, .. } => args.iter().any(|a| self.occurs(id, a)),
            Ty::Table(inner) => self.occurs(id, &inner),
            _ => false,
        }
    }

    pub fn unify(&mut self, a: &Ty, b: &Ty, span: Span) -> Result<Ty, Diagnostic> {
        let ra = self.resolve(a);
        let rb = self.resolve(b);
        if ra == rb { return Ok(ra); }
        match (ra, rb) {
            (Ty::Var(id), other) | (other, Ty::Var(id)) => {
                if self.occurs(id, &other) {
                    return Err(Diagnostic::new(
                        "E_TYPE",
                        format!("infinite recursive type constraint `?T{} = {}`", id, other.display()),
                        span,
                        None,
                    ));
                }
                self.vars[id] = Some(other.clone());
                Ok(other)
            }
            (Ty::Table(x), Ty::Table(y)) => Ok(Ty::Table(Box::new(self.unify(&x, &y, span)?))),
            (Ty::Nominal { name: n1, args: a1 }, Ty::Nominal { name: n2, args: a2 }) if n1 == n2 && a1.len() == a2.len() => {
                let mut out = Vec::with_capacity(a1.len());
                for (x, y) in a1.iter().zip(a2.iter()) {
                    out.push(self.unify(x, y, span)?);
                }
                Ok(Ty::Nominal { name: n1, args: out })
            }
            (x, y) => Err(Diagnostic::new(
                "E_TYPE",
                format!("type mismatch: expected `{}`, found `{}`", x.display(), y.display()),
                span,
                None,
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedImpl {
    pub impl_index: usize,
    pub trait_name: Option<String>,
    pub type_params: Vec<TypeParam>,
    pub where_preds: Vec<WherePredicate>,
    pub target_ty: Ty,
    pub assoc_bindings: BTreeMap<String, V2TypeExpr>,
    pub methods: Vec<V2FnDef>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SolvedImplMatch {
    pub impl_index: usize,
    pub subst: HashMap<String, Ty>,
    pub assoc_types: BTreeMap<String, Ty>,
}

pub struct TraitSolver<'a> {
    pub structs: HashMap<String, &'a V2StructDef>,
    pub enums: HashMap<String, &'a V2EnumDef>,
    pub traits: HashMap<String, &'a V2TraitDef>,
    pub impls: Vec<ResolvedImpl>,
    pub fns: HashMap<String, &'a V2FnDef>,
}

impl<'a> TraitSolver<'a> {
    pub fn build(module: &'a V2Module) -> Result<Self, Vec<Diagnostic>> {
        let mut structs = HashMap::new();
        let mut enums = HashMap::new();
        let mut traits = HashMap::new();
        let mut fns = HashMap::new();
        let mut raw_impls = Vec::new();
        let mut diags = Vec::new();

        for item in &module.items {
            match item {
                V2Item::Struct(s) => { structs.insert(s.name.clone(), s); }
                V2Item::Enum(e) => { enums.insert(e.name.clone(), e); }
                V2Item::Trait(t) => { traits.insert(t.name.clone(), t); }
                V2Item::Fn(f) => { fns.insert(f.name.clone(), f); }
                V2Item::Impl(im) => raw_impls.push(im),
            }
        }

        let mut impls = Vec::new();
        for (idx, im) in raw_impls.into_iter().enumerate() {
            let tparam_names: HashSet<&str> = im.type_params.iter().map(|tp| tp.name.as_str()).collect();
            let target_ty = lower_type_pattern(&im.target_ty, &tparam_names);
            let mut assoc_bindings = BTreeMap::new();
            for (an, aty, _) in &im.assoc_bindings {
                assoc_bindings.insert(an.clone(), aty.clone());
            }
            impls.push(ResolvedImpl {
                impl_index: idx,
                trait_name: im.trait_name.clone(),
                type_params: im.type_params.clone(),
                where_preds: im.where_preds.clone(),
                target_ty,
                assoc_bindings,
                methods: im.methods.clone(),
                span: im.span,
            });
        }

        let solver = Self { structs, enums, traits, impls, fns };
        solver.check_coherence_and_well_formed(&mut diags);
        if diags.is_empty() { Ok(solver) } else { Err(diags) }
    }

    /// Enforce Orphan Rule, Non-Overlap Coherence, Associated Type completeness,
    /// Supertrait obligations, and Trait method signature conformance.
    fn check_coherence_and_well_formed(&self, diags: &mut Vec<Diagnostic>) {
        // 1. Validate every impl block against its trait definition & orphan rule.
        for im in &self.impls {
            if let Some(tr_name) = &im.trait_name {
                let Some(tr_def) = self.traits.get(tr_name) else {
                    diags.push(Diagnostic::new(
                        "E_TRAIT_UNKNOWN",
                        format!("unknown trait `{}` in impl block", tr_name),
                        im.span,
                        None,
                    ));
                    continue;
                };

                // Orphan rule: either trait OR head nominal type must be local (not external/primitive).
                let target_is_local = match &im.target_ty {
                    Ty::Nominal { name, .. } => {
                        self.structs.get(name).map(|s| !s.is_external).unwrap_or(false)
                            || self.enums.get(name).map(|e| !e.is_external).unwrap_or(false)
                    }
                    _ => false,
                };
                if tr_def.is_external && !target_is_local {
                    diags.push(Diagnostic::new(
                        "E_TRAIT_ORPHAN",
                        format!(
                            "orphan impl rejected: external trait `{}` cannot be implemented for non-local type `{}`",
                            tr_name,
                            im.target_ty.display()
                        ),
                        im.span,
                        Some("Define a local wrapper struct or implement a local trait.".into()),
                    ));
                }

                // Associated types completeness
                for assoc in &tr_def.assoc_types {
                    if !im.assoc_bindings.contains_key(&assoc.name) {
                        diags.push(Diagnostic::new(
                            "E_ASSOC_TYPE_MISSING",
                            format!("impl `{}` for `{}` is missing associated type `{}`", tr_name, im.target_ty.display(), assoc.name),
                            im.span,
                            Some(format!("Add `type {} = <ConcreteType>;` inside this impl block.", assoc.name)),
                        ));
                    }
                }

                // Required trait methods & arity/effect conformance
                for sig in &tr_def.methods {
                    match im.methods.iter().find(|m| m.name == sig.name) {
                        None => diags.push(Diagnostic::new(
                            "E_TRAIT_METHOD_MISSING",
                            format!("impl `{}` for `{}` is missing required method `{}`", tr_name, im.target_ty.display(), sig.name),
                            im.span,
                            None,
                        )),
                        Some(m) => {
                            if m.params.len() != sig.params.len() {
                                diags.push(Diagnostic::new(
                                    "E_TRAIT_SIG_MISMATCH",
                                    format!(
                                        "method `{}` in impl `{}` expects {} param(s), found {}",
                                        sig.name, tr_name, sig.params.len(), m.params.len()
                                    ),
                                    m.span,
                                    None,
                                ));
                            }
                            if sig.effect == vuro_v15_unified::EffectKind::Pure
                                && m.effect == vuro_v15_unified::EffectKind::Io
                            {
                                diags.push(Diagnostic::new(
                                    "E_EFFECT_VIOLATION",
                                    format!(
                                        "impl method `{}` escalates effect from `pure` to `io`",
                                        sig.name
                                    ),
                                    m.span,
                                    None,
                                ));
                            }
                        }
                    }
                }

                // Concrete supertrait check
                if im.type_params.is_empty() && im.target_ty.is_concrete() {
                    for sup in &tr_def.supertraits {
                        if self.solve_trait(&im.target_ty, &sup.trait_name, im.span, 0).is_err() {
                            diags.push(Diagnostic::new(
                                "E_TRAIT_UNSATISFIED",
                                format!(
                                    "impl `{}` for `{}` requires supertrait `{}` to be implemented",
                                    tr_name, im.target_ty.display(), sup.trait_name
                                ),
                                im.span,
                                Some(format!("Add `impl {} for {} {{ ... }}`.", sup.trait_name, im.target_ty.display())),
                            ));
                        }
                    }
                }
            }
        }

        // 2. Non-Overlap Coherence: no two impls for the same trait may unify under alpha-renaming.
        for i in 0..self.impls.len() {
            let Some(tr_i) = &self.impls[i].trait_name else { continue; };
            for j in (i + 1)..self.impls.len() {
                if self.impls[j].trait_name.as_deref() != Some(tr_i.as_str()) { continue; }
                let mut u = Unifier::default();
                let ti = instantiate_params_fresh(&self.impls[i].target_ty, &self.impls[i].type_params, &mut u);
                let tj = instantiate_params_fresh(&self.impls[j].target_ty, &self.impls[j].type_params, &mut u);
                if u.unify(&ti, &tj, self.impls[j].span).is_ok() {
                    diags.push(Diagnostic::new(
                        "E_TRAIT_OVERLAP",
                        format!(
                            "conflicting overlapping implementations of trait `{}` for `{}` and `{}`",
                            tr_i,
                            self.impls[i].target_ty.display(),
                            self.impls[j].target_ty.display()
                        ),
                        self.impls[j].span,
                        Some("Remove or narrow one of the conflicting `impl` blocks.".into()),
                    ));
                }
            }
        }
    }

    pub fn resolve_concrete_type(
        &self,
        te: &V2TypeExpr,
        subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<Ty, Diagnostic> {
        match te {
            V2TypeExpr::Named { name, args, span: nsp } => {
                if let Some(bound) = subst.get(name) {
                    if !args.is_empty() {
                        return Err(Diagnostic::new("E_TYPE_ARITY", format!("type parameter `{}` cannot take type arguments", name), *nsp, None));
                    }
                    return Ok(bound.clone());
                }
                if let Some(p) = PrimType::from_name(name) {
                    if !args.is_empty() {
                        return Err(Diagnostic::new("E_TYPE_ARITY", format!("primitive `{}` takes 0 type arguments", name), *nsp, None));
                    }
                    return Ok(Ty::Prim(p));
                }
                if name == "Table" {
                    if args.len() != 1 {
                        return Err(Diagnostic::new("E_TYPE_ARITY", "Table<T> requires exactly 1 type argument", *nsp, None));
                    }
                    let inner = self.resolve_concrete_type(&args[0], subst, *nsp)?;
                    return Ok(Ty::Table(Box::new(inner)));
                }
                let mut rargs = Vec::with_capacity(args.len());
                for a in args {
                    rargs.push(self.resolve_concrete_type(a, subst, a.span())?);
                }
                if let Some(st) = self.structs.get(name) {
                    if st.type_params.len() != rargs.len() {
                        return Err(Diagnostic::new(
                            "E_TYPE_ARITY",
                            format!("struct `{}` expects {} type arg(s), found {}", name, st.type_params.len(), rargs.len()),
                            *nsp,
                            None,
                        ));
                    }
                    let mut st_subst = HashMap::new();
                    for (tp, arg) in st.type_params.iter().zip(rargs.iter()) {
                        st_subst.insert(tp.name.clone(), arg.clone());
                    }
                    self.verify_bounds(&st.type_params, &st.where_preds, &st_subst, *nsp)?;
                    Ok(Ty::Nominal { name: name.clone(), args: rargs })
                } else if let Some(en) = self.enums.get(name) {
                    if en.type_params.len() != rargs.len() {
                        return Err(Diagnostic::new(
                            "E_TYPE_ARITY",
                            format!("enum `{}` expects {} type arg(s), found {}", name, en.type_params.len(), rargs.len()),
                            *nsp,
                            None,
                        ));
                    }
                    Ok(Ty::Nominal { name: name.clone(), args: rargs })
                } else {
                    Err(Diagnostic::new("E_UNBOUND", format!("unknown type `{}`", name), *nsp, None))
                }
            }
            V2TypeExpr::Assoc { base, assoc_name, span: asp } => {
                let base_ty = self.resolve_concrete_type(base, subst, *asp)?;
                // Search all matching trait impls on base_ty defining assoc_name
                for tr_name in self.traits.keys() {
                    if let Ok(m) = self.solve_trait(&base_ty, tr_name, *asp, 0) {
                        if let Some(proj) = m.assoc_types.get(assoc_name) {
                            return Ok(proj.clone());
                        }
                    }
                }
                Err(Diagnostic::new(
                    "E_ASSOC_TYPE_MISSING",
                    format!("associated type `{}::{}` could not be resolved", base_ty.display(), assoc_name),
                    span,
                    None,
                ))
            }
        }
    }

    pub fn verify_bounds(
        &self,
        type_params: &[TypeParam],
        where_preds: &[WherePredicate],
        subst: &HashMap<String, Ty>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for tp in type_params {
            let Some(concrete) = subst.get(&tp.name) else { continue; };
            for b in &tp.bounds {
                self.solve_trait(concrete, &b.trait_name, span, 0)?;
            }
        }
        for wp in where_preds {
            let Some(concrete) = subst.get(&wp.target) else { continue; };
            for b in &wp.bounds {
                self.solve_trait(concrete, &b.trait_name, span, 0)?;
            }
        }
        Ok(())
    }

    /// Constraint solver resolving `ty : trait_name` across concrete & generic blanket impls.
    pub fn solve_trait(
        &self,
        ty: &Ty,
        trait_name: &str,
        span: Span,
        depth: usize,
    ) -> Result<SolvedImplMatch, Diagnostic> {
        if depth > MAX_SOLVER_DEPTH {
            return Err(Diagnostic::new(
                "E_MONO_DEPTH",
                format!("trait solver recursion depth exceeded ({}) for `{}: {}`", MAX_SOLVER_DEPTH, ty.display(), trait_name),
                span,
                None,
            ));
        }
        let Some(tr_def) = self.traits.get(trait_name) else {
            return Err(Diagnostic::new("E_TRAIT_UNKNOWN", format!("unknown trait `{}`", trait_name), span, None));
        };

        for im in &self.impls {
            if im.trait_name.as_deref() != Some(trait_name) { continue; }
            let mut u = Unifier::default();
            let mut param_vars = HashMap::new();
            for tp in &im.type_params {
                param_vars.insert(tp.name.clone(), u.fresh());
            }
            let pattern = im.target_ty.subst_params(&param_vars);
            if u.unify(&pattern, ty, span).is_ok() {
                let mut subst = HashMap::new();
                subst.insert("Self".into(), ty.clone());
                for tp in &im.type_params {
                    let resolved = u.resolve(&param_vars[&tp.name]);
                    if !resolved.is_concrete() {
                        return Err(Diagnostic::new(
                            "E_TYPE_AMBIGUOUS",
                            format!("ambiguous unconstrained type parameter `{}` when solving `{}: {}`", tp.name, ty.display(), trait_name),
                            span,
                            None,
                        ));
                    }
                    subst.insert(tp.name.clone(), resolved);
                }
                // Recursively verify impl's own type-param bounds & where predicates!
                let mut bounds_ok = true;
                for tp in &im.type_params {
                    let arg = &subst[&tp.name];
                    for b in &tp.bounds {
                        if self.solve_trait(arg, &b.trait_name, span, depth + 1).is_err() {
                            bounds_ok = false;
                            break;
                        }
                    }
                }
                if bounds_ok {
                    for wp in &im.where_preds {
                        if let Some(arg) = subst.get(&wp.target) {
                            for b in &wp.bounds {
                                if self.solve_trait(arg, &b.trait_name, span, depth + 1).is_err() {
                                    bounds_ok = false;
                                    break;
                                }
                            }
                        }
                    }
                }
                if !bounds_ok { continue; }

                // Check supertraits on concrete target
                for sup in &tr_def.supertraits {
                    self.solve_trait(ty, &sup.trait_name, span, depth + 1)?;
                }

                // Resolve associated type projections and check their declared bounds
                let mut assoc_types = BTreeMap::new();
                for (aname, aty_expr) in &im.assoc_bindings {
                    let aty = self.resolve_concrete_type(aty_expr, &subst, span)?;
                    if let Some(decl) = tr_def.assoc_types.iter().find(|d| d.name == *aname) {
                        for ab in &decl.bounds {
                            self.solve_trait(&aty, &ab.trait_name, span, depth + 1)?;
                        }
                    }
                    assoc_types.insert(aname.clone(), aty);
                }
                return Ok(SolvedImplMatch { impl_index: im.impl_index, subst, assoc_types });
            }
        }

        Err(Diagnostic::new(
            "E_TRAIT_UNSATISFIED",
            format!("the trait bound `{}: {}` is not satisfied", ty.display(), trait_name),
            span,
            Some(format!("Implement `impl {} for {} {{ ... }}`.", trait_name, ty.display())),
        ))
    }

    pub fn find_method_impl(
        &self,
        recv_ty: &Ty,
        method: &str,
        span: Span,
    ) -> Result<(usize, usize, SolvedImplMatch), Diagnostic> {
        let mut matches = Vec::new();
        for im in &self.impls {
            let Some((m_idx, _)) = im.methods.iter().enumerate().find(|(_, m)| m.name == method) else { continue; };
            if let Some(tr_name) = &im.trait_name {
                if let Ok(sm) = self.solve_trait(recv_ty, tr_name, span, 0) {
                    if sm.impl_index == im.impl_index {
                        matches.push((im.impl_index, m_idx, sm));
                    }
                }
            } else {
                // Inherent impl matching
                let mut u = Unifier::default();
                let mut pv = HashMap::new();
                for tp in &im.type_params { pv.insert(tp.name.clone(), u.fresh()); }
                let pat = im.target_ty.subst_params(&pv);
                if u.unify(&pat, recv_ty, span).is_ok() {
                    let mut subst = HashMap::new();
                    subst.insert("Self".into(), recv_ty.clone());
                    let mut ok = true;
                    for tp in &im.type_params {
                        let r = u.resolve(&pv[&tp.name]);
                        if !r.is_concrete() { ok = false; break; }
                        subst.insert(tp.name.clone(), r);
                    }
                    if ok && self.verify_bounds(&im.type_params, &im.where_preds, &subst, span).is_ok() {
                        matches.push((im.impl_index, m_idx, SolvedImplMatch {
                            impl_index: im.impl_index,
                            subst,
                            assoc_types: BTreeMap::new(),
                        }));
                    }
                }
            }
        }
        match matches.len() {
            1 => Ok(matches.remove(0)),
            0 => Err(Diagnostic::new(
                "E_TRAIT_UNSATISFIED",
                format!("no method named `{}` found for concrete type `{}`", method, recv_ty.display()),
                span,
                None,
            )),
            _ => Err(Diagnostic::new(
                "E_TRAIT_OVERLAP",
                format!("ambiguous method `{}` on type `{}` ({} matching impls)", method, recv_ty.display(), matches.len()),
                span,
                None,
            )),
        }
    }
}

pub fn lower_type_pattern(te: &V2TypeExpr, tparams: &HashSet<&str>) -> Ty {
    match te {
        V2TypeExpr::Named { name, args, .. } => {
            if tparams.contains(name.as_str()) {
                Ty::Param(name.clone())
            } else if let Some(p) = PrimType::from_name(name) {
                Ty::Prim(p)
            } else if name == "Table" && args.len() == 1 {
                Ty::Table(Box::new(lower_type_pattern(&args[0], tparams)))
            } else {
                Ty::Nominal {
                    name: name.clone(),
                    args: args.iter().map(|a| lower_type_pattern(a, tparams)).collect(),
                }
            }
        }
        V2TypeExpr::Assoc { base, assoc_name, .. } => Ty::Param(format!("{}::{}", lower_type_pattern(base, tparams).display(), assoc_name)),
    }
}

fn instantiate_params_fresh(pat: &Ty, tparams: &[TypeParam], u: &mut Unifier) -> Ty {
    let mut map = HashMap::new();
    for tp in tparams {
        map.insert(tp.name.clone(), u.fresh());
    }
    pat.subst_params(&map)
}
