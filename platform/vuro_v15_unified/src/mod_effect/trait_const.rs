// SPDX-License-Identifier: Apache-2.0
//! Compile-time `const` evaluation, `const` generics monomorphization, and static
//! zero-vtable `trait`/`impl` resolution with capability effect subsumption (`VUR-Z-002`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ast::*;
use crate::diag::Diagnostic;
use crate::mod_effect::effect_row::ZCapRow;

/// Summary of evaluated `const` bindings and verified `trait`/`impl` contracts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraitConstSummary {
    pub const_values: BTreeMap<String, i64>,
    pub traits_checked: usize,
    pub impls_checked: usize,
    pub const_generic_instantiations: usize,
}

/// Evaluate a compile-time constant integer/boolean expression deterministically.
pub fn eval_const_expr(expr: &Expr, env: &BTreeMap<String, i128>) -> Result<i128, Diagnostic> {
    match &expr.kind {
        ExprKind::IntLit { value, .. } => Ok(*value as i128),
        ExprKind::BoolLit(b) => Ok(if *b { 1 } else { 0 }),
        ExprKind::Ident(name) => env.get(name).copied().ok_or_else(|| {
            Diagnostic::new(
                "E_CONST_UNBOUND",
                format!("unbound compile-time constant `{}`", name),
                expr.span,
                Some("Declare a top-level `const` or `const` generic parameter before use.".into()),
            )
        }),
        ExprKind::Unary { op, expr: inner } => {
            let v = eval_const_expr(inner, env)?;
            match op {
                UnaryOp::Neg => v.checked_neg().ok_or_else(|| {
                    Diagnostic::new("E_CONST_OVERFLOW", "constant negation overflow", expr.span, None)
                }),
                UnaryOp::Not => Ok(if v == 0 { 1 } else { 0 }),
                UnaryOp::BitNot => Ok(!v),
            }
        }
        ExprKind::Binary { op, lhs, rhs } => {
            let l = eval_const_expr(lhs, env)?;
            let r = eval_const_expr(rhs, env)?;
            match op {
                BinOp::Add => l.checked_add(r).ok_or_else(|| Diagnostic::new("E_CONST_OVERFLOW", "const add overflow", expr.span, None)),
                BinOp::Sub => l.checked_sub(r).ok_or_else(|| Diagnostic::new("E_CONST_OVERFLOW", "const sub overflow", expr.span, None)),
                BinOp::Mul => l.checked_mul(r).ok_or_else(|| Diagnostic::new("E_CONST_OVERFLOW", "const mul overflow", expr.span, None)),
                BinOp::Div => {
                    if r == 0 {
                        Err(Diagnostic::new("E_CONST_DIV_ZERO", "division by zero in const expression", expr.span, Some("Ensure divisor is non-zero.".into())))
                    } else {
                        l.checked_div(r).ok_or_else(|| Diagnostic::new("E_CONST_OVERFLOW", "const div overflow", expr.span, None))
                    }
                }
                BinOp::Rem => {
                    if r == 0 {
                        Err(Diagnostic::new("E_CONST_DIV_ZERO", "remainder by zero in const expression", expr.span, Some("Ensure divisor is non-zero.".into())))
                    } else {
                        Ok(l % r)
                    }
                }
                BinOp::BitAnd => Ok(l & r),
                BinOp::BitOr => Ok(l | r),
                BinOp::BitXor => Ok(l ^ r),
                BinOp::Shl => Ok(l.wrapping_shl(r as u32)),
                BinOp::Shr => Ok(l.wrapping_shr(r as u32)),
                BinOp::Eq => Ok(if l == r { 1 } else { 0 }),
                BinOp::Ne => Ok(if l != r { 1 } else { 0 }),
                BinOp::Lt => Ok(if l < r { 1 } else { 0 }),
                BinOp::Le => Ok(if l <= r { 1 } else { 0 }),
                BinOp::Gt => Ok(if l > r { 1 } else { 0 }),
                BinOp::Ge => Ok(if l >= r { 1 } else { 0 }),
                BinOp::And => Ok(if l != 0 && r != 0 { 1 } else { 0 }),
                BinOp::Or => Ok(if l != 0 || r != 0 { 1 } else { 0 }),
            }
        }
        _ => Err(Diagnostic::new(
            "E_CONST_NON_CONST",
            "expression is not a compile-time constant",
            expr.span,
            Some("Use integer literals, arithmetic/bitwise ops, or other `const` bindings.".into()),
        )),
    }
}

/// Desugar all top-level `const`, `trait`, `impl`, trait-bounded generics, and `const` generics
/// into concrete monomorphized AST items ready for `check_and_lower`.
pub fn desugar_traits_and_consts(module: &mut Module) -> Result<TraitConstSummary, Vec<Diagnostic>> {
    let mut diags = Vec::new();
    let mut const_defs: BTreeMap<String, ConstDef> = BTreeMap::new();
    let mut trait_defs: BTreeMap<String, TraitDef> = BTreeMap::new();
    let mut impl_defs: Vec<ImplDef> = Vec::new();
    let mut kept_items: Vec<Item> = Vec::new();

    for item in std::mem::take(&mut module.items) {
        match item {
            Item::Const(c) => {
                const_defs.insert(c.name.clone(), c);
            }
            Item::Trait(t) => {
                trait_defs.insert(t.name.clone(), t);
            }
            Item::Impl(im) => {
                impl_defs.push(im);
            }
            other => kept_items.push(other),
        }
    }

    // 1. Evaluate all top-level `const` items with cycle detection.
    let mut const_env: BTreeMap<String, i128> = BTreeMap::new();
    let mut const_types: BTreeMap<String, String> = BTreeMap::new();
    let mut resolved = BTreeSet::new();
    let mut visiting = BTreeSet::new();
    let const_names: Vec<String> = const_defs.keys().cloned().collect();
    for cname in &const_names {
        resolve_const_item(
            cname,
            &const_defs,
            &mut visiting,
            &mut resolved,
            &mut const_env,
            &mut const_types,
            &mut diags,
        );
    }

    // 2. Verify all `impl Trait for TargetType` declarations and lower impl methods
    //    into static mangled functions (`__impl_<Trait>__<Type>__<method>`).
    // Map `(trait_name, target_type_name)` -> verified impl method map `method_name -> mangled_fn`.
    let mut impl_table: BTreeMap<(String, String), BTreeMap<String, String>> = BTreeMap::new();
    // Map `(target_type_name, method_name)` -> mangled_fn for direct `Type::method(...)` or `x.method(...)`.
    let mut type_method_table: BTreeMap<(String, String), String> = BTreeMap::new();
    let mut lowered_impl_fns: Vec<FnDef> = Vec::new();

    for im in &impl_defs {
        let Some(tdef) = trait_defs.get(&im.trait_name) else {
            diags.push(Diagnostic::new(
                "E_TRAIT_UNKNOWN",
                format!("`impl {} for {}`: unknown trait `{}`", im.trait_name, type_expr_name(&im.target_type), im.trait_name),
                im.span,
                Some(format!("Define `trait {} {{ ... }}` before implementing it.", im.trait_name)),
            ));
            continue;
        };
        let target_name = type_expr_name(&im.target_type);
        let mut impl_methods: HashMap<String, &FnDef> = HashMap::new();
        for m in &im.methods {
            impl_methods.insert(m.name.clone(), m);
        }

        let mut method_map = BTreeMap::new();
        for req in &tdef.methods {
            let Some(mdef) = impl_methods.get(&req.name) else {
                diags.push(Diagnostic::new(
                    "E_TRAIT_MISSING_METHOD",
                    format!(
                        "`impl {} for {}` is missing required trait method `{}`",
                        im.trait_name, target_name, req.name
                    ),
                    im.span,
                    Some(format!(
                        "Implement `fn {}(...)` inside `impl {} for {}`.",
                        req.name, im.trait_name, target_name
                    )),
                ));
                continue;
            };

            if mdef.params.len() != req.params.len() {
                diags.push(Diagnostic::new(
                    "E_TRAIT_SIG_MISMATCH",
                    format!(
                        "impl method `{}` for `{}` expects {} param(s) per trait `{}`, got {}",
                        req.name,
                        target_name,
                        req.params.len(),
                        im.trait_name,
                        mdef.params.len()
                    ),
                    mdef.span,
                    Some("Match the exact parameter count of the trait signature.".into()),
                ));
            }

            // Effect row subsumption: impl effect mask MUST be subset of trait method effect mask!
            let trait_row = ZCapRow(req.effect_mask.unwrap_or_else(|| {
                ZCapRow::from_effect_kind(req.effect.unwrap_or(EffectKind::Pure)).bits()
            }));
            let impl_row = ZCapRow(mdef.effect_mask.unwrap_or_else(|| {
                ZCapRow::from_effect_kind(mdef.effect.unwrap_or(EffectKind::Pure)).bits()
            }));
            let extra = impl_row.missing_from(trait_row);
            if !extra.is_pure() {
                diags.push(Diagnostic::new(
                    "E_TRAIT_EFFECT_ESCALATION",
                    format!(
                        "impl method `{}::{}` for `{}` escalates capability effects [{}] beyond trait contract [{}]",
                        im.trait_name,
                        req.name,
                        target_name,
                        impl_row.format_clause(),
                        trait_row.format_clause()
                    ),
                    mdef.span,
                    Some(format!(
                        "Restrict impl method to `effect({})` or widen trait `{}` method `{}` to include [{}].",
                        trait_row.format_clause(),
                        im.trait_name,
                        req.name,
                        extra.format_clause()
                    )),
                ));
            }

            let mangled = format!("__impl_{}__{}__{}", im.trait_name, target_name, req.name);
            let mut lowered = (*mdef).clone();
            lowered.name = mangled.clone();
            subst_self_in_fn(&mut lowered, &im.target_type);
            lowered_impl_fns.push(lowered);
            method_map.insert(req.name.clone(), mangled.clone());
            type_method_table.insert((target_name.clone(), req.name.clone()), mangled);
        }
        impl_table.insert((im.trait_name.clone(), target_name), method_map);
    }

    // 3. Collect all functions (including trait-bounded & const-generic templates).
    let mut fn_templates: BTreeMap<String, FnDef> = BTreeMap::new();
    let mut non_template_items: Vec<Item> = Vec::new();
    for item in kept_items {
        match item {
            Item::Fn(mut f) => {
                // Substitute top-level `const` bindings inside function bodies.
                subst_consts_in_stmts(&mut f.body, &const_env, &const_types);
                subst_consts_in_exprs(&mut f.preconditions, &const_env, &const_types);
                if !f.const_params.is_empty() || !f.trait_bounds.is_empty() {
                    fn_templates.insert(f.name.clone(), f);
                } else {
                    non_template_items.push(Item::Fn(f));
                }
            }
            other => non_template_items.push(other),
        }
    }
    for mut lf in lowered_impl_fns {
        subst_consts_in_stmts(&mut lf.body, &const_env, &const_types);
        non_template_items.push(Item::Fn(lf));
    }

    // 4. Rewrite direct `Type::trait_method(...)` calls and instantiate const-generic / trait-bounded calls.
    let mut instantiated_fns: BTreeMap<String, FnDef> = BTreeMap::new();
    let mut const_gen_count = 0usize;

    for item in &mut non_template_items {
        if let Item::Fn(f) = item {
            rewrite_stmts_calls(
                &mut f.body,
                &fn_templates,
                &impl_table,
                &type_method_table,
                &const_env,
                &const_types,
                &mut instantiated_fns,
                &mut const_gen_count,
                &mut diags,
            );
        }
    }

    // Also rewrite inside newly instantiated functions (1 level of transitive instantiation).
    let keys: Vec<String> = instantiated_fns.keys().cloned().collect();
    for k in keys {
        if let Some(mut f) = instantiated_fns.remove(&k) {
            rewrite_stmts_calls(
                &mut f.body,
                &fn_templates,
                &impl_table,
                &type_method_table,
                &const_env,
                &const_types,
                &mut instantiated_fns,
                &mut const_gen_count,
                &mut diags,
            );
            instantiated_fns.insert(k, f);
        }
    }

    for (_, f) in instantiated_fns {
        non_template_items.push(Item::Fn(f));
    }
    module.items = non_template_items;

    let const_values: BTreeMap<String, i64> =
        const_env.into_iter().map(|(k, v)| (k, v as i64)).collect();

    if diags.is_empty() {
        Ok(TraitConstSummary {
            const_values,
            traits_checked: trait_defs.len(),
            impls_checked: impl_defs.len(),
            const_generic_instantiations: const_gen_count,
        })
    } else {
        Err(diags)
    }
}

fn resolve_const_item(
    name: &str,
    defs: &BTreeMap<String, ConstDef>,
    visiting: &mut BTreeSet<String>,
    resolved: &mut BTreeSet<String>,
    env: &mut BTreeMap<String, i128>,
    types: &mut BTreeMap<String, String>,
    diags: &mut Vec<Diagnostic>,
) {
    if resolved.contains(name) {
        return;
    }
    let Some(def) = defs.get(name) else { return };
    if !visiting.insert(name.to_string()) {
        diags.push(Diagnostic::new(
            "E_CONST_CYCLE",
            format!("cyclic `const` definition involving `{}`", name),
            def.span,
            Some("Break the circular dependency between top-level `const` declarations.".into()),
        ));
        return;
    }
    // Resolve referenced const identifiers first.
    let mut refs = Vec::new();
    collect_expr_idents(&def.value, &mut refs);
    for r in refs {
        if defs.contains_key(&r) && !resolved.contains(&r) {
            resolve_const_item(&r, defs, visiting, resolved, env, types, diags);
        }
    }
    match eval_const_expr(&def.value, env) {
        Ok(val) => {
            env.insert(name.to_string(), val);
            types.insert(name.to_string(), type_expr_name(&def.ty));
        }
        Err(d) => diags.push(d),
    }
    visiting.remove(name);
    resolved.insert(name.to_string());
}

fn collect_expr_idents(expr: &Expr, out: &mut Vec<String>) {
    match &expr.kind {
        ExprKind::Ident(n) => out.push(n.clone()),
        ExprKind::Unary { expr: inner, .. } => collect_expr_idents(inner, out),
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_expr_idents(lhs, out);
            collect_expr_idents(rhs, out);
        }
        _ => {}
    }
}

fn type_expr_name(te: &TypeExpr) -> String {
    match te {
        TypeExpr::Named { name, .. } => name.clone(),
        TypeExpr::FnType { .. } => "fn".into(),
    }
}

fn subst_self_in_type(te: &mut TypeExpr, target: &TypeExpr) {
    match te {
        TypeExpr::Named { name, args, .. } => {
            if name == "Self" {
                *te = target.clone();
                return;
            }
            for a in args {
                subst_self_in_type(a, target);
            }
        }
        TypeExpr::FnType { params, ret, .. } => {
            for p in params {
                subst_self_in_type(p, target);
            }
            subst_self_in_type(ret, target);
        }
    }
}

fn subst_self_in_fn(f: &mut FnDef, target: &TypeExpr) {
    for p in &mut f.params {
        subst_self_in_type(&mut p.ty, target);
    }
    subst_self_in_type(&mut f.ret, target);
}

fn subst_type_param_in_type(te: &mut TypeExpr, tp: &str, replacement: &TypeExpr) {
    match te {
        TypeExpr::Named { name, args, .. } => {
            if name == tp && args.is_empty() {
                *te = replacement.clone();
                return;
            }
            for a in args {
                subst_type_param_in_type(a, tp, replacement);
            }
        }
        TypeExpr::FnType { params, ret, .. } => {
            for p in params {
                subst_type_param_in_type(p, tp, replacement);
            }
            subst_type_param_in_type(ret, tp, replacement);
        }
    }
}

fn subst_consts_in_exprs(exprs: &mut [Expr], env: &BTreeMap<String, i128>, types: &BTreeMap<String, String>) {
    for e in exprs {
        subst_consts_in_expr(e, env, types);
    }
}

fn subst_consts_in_stmts(stmts: &mut [Stmt], env: &BTreeMap<String, i128>, types: &BTreeMap<String, String>) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } => subst_consts_in_expr(value, env, types),
            Stmt::Assign { target, value, .. } => {
                subst_consts_in_expr(target, env, types);
                subst_consts_in_expr(value, env, types);
            }
            Stmt::If { cond, then_body, else_body, .. } => {
                subst_consts_in_expr(cond, env, types);
                subst_consts_in_stmts(then_body, env, types);
                subst_consts_in_stmts(else_body, env, types);
            }
            Stmt::For { iter, body, .. } => {
                match iter {
                    ForIter::Range { start, end, .. } => {
                        subst_consts_in_expr(start, env, types);
                        subst_consts_in_expr(end, env, types);
                    }
                    ForIter::Collection(c) => subst_consts_in_expr(c, env, types),
                }
                subst_consts_in_stmts(body, env, types);
            }
            Stmt::While { cond, body, .. } => {
                subst_consts_in_expr(cond, env, types);
                subst_consts_in_stmts(body, env, types);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                subst_consts_in_expr(scrutinee, env, types);
                for a in arms {
                    match &mut a.body {
                        MatchBody::Expr(e) => subst_consts_in_expr(e, env, types),
                        MatchBody::Block(bs) => subst_consts_in_stmts(bs, env, types),
                    }
                }
            }
            Stmt::Return { value: Some(v), .. } => subst_consts_in_expr(v, env, types),
            Stmt::Return { value: None, .. } => {}
            Stmt::Lease { body, .. } => subst_consts_in_stmts(body, env, types),
            Stmt::Pre { cond, .. } => subst_consts_in_expr(cond, env, types),
            Stmt::ExprStmt { expr, .. } => subst_consts_in_expr(expr, env, types),
        }
    }
}

fn subst_consts_in_expr(expr: &mut Expr, env: &BTreeMap<String, i128>, types: &BTreeMap<String, String>) {
    match &mut expr.kind {
        ExprKind::Ident(n) => {
            if let Some(&val) = env.get(n.as_str()) {
                let ty_name = types.get(n.as_str()).map(|s| s.as_str()).unwrap_or("i32");
                if ty_name == "bool" {
                    expr.kind = ExprKind::BoolLit(val != 0);
                } else if val < 0 {
                    expr.kind = ExprKind::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(Expr {
                            kind: ExprKind::IntLit {
                                value: val.unsigned_abs(),
                                suffix: Some(ty_name.to_string()),
                            },
                            span: expr.span,
                        }),
                    };
                } else {
                    expr.kind = ExprKind::IntLit {
                        value: val as u128,
                        suffix: Some(ty_name.to_string()),
                    };
                }
            }
        }
        ExprKind::Unary { expr: inner, .. } => subst_consts_in_expr(inner, env, types),
        ExprKind::Binary { lhs, rhs, .. } => {
            subst_consts_in_expr(lhs, env, types);
            subst_consts_in_expr(rhs, env, types);
        }
        ExprKind::Call { args, .. } | ExprKind::StaticCall { args, .. } | ExprKind::EnumLit { args, .. } => {
            subst_consts_in_exprs(args, env, types);
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            subst_consts_in_expr(receiver, env, types);
            subst_consts_in_exprs(args, env, types);
        }
        ExprKind::Field { base, .. } => subst_consts_in_expr(base, env, types),
        ExprKind::Index { base, index } => {
            subst_consts_in_expr(base, env, types);
            subst_consts_in_expr(index, env, types);
        }
        ExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                subst_consts_in_expr(fe, env, types);
            }
        }
        ExprKind::Closure { body, .. } => subst_consts_in_expr(body, env, types),
        ExprKind::MatchExpr { scrutinee, arms } => {
            subst_consts_in_expr(scrutinee, env, types);
            for a in arms {
                match &mut a.body {
                    MatchBody::Expr(e) => subst_consts_in_expr(e, env, types),
                    MatchBody::Block(bs) => subst_consts_in_stmts(bs, env, types),
                }
            }
        }
        ExprKind::IfExpr { cond, then_expr, else_expr } => {
            subst_consts_in_expr(cond, env, types);
            subst_consts_in_expr(then_expr, env, types);
            subst_consts_in_expr(else_expr, env, types);
        }
        ExprKind::BlockExpr { stmts, tail } => {
            subst_consts_in_stmts(stmts, env, types);
            if let Some(t) = tail {
                subst_consts_in_expr(t, env, types);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn rewrite_stmts_calls(
    stmts: &mut [Stmt],
    templates: &BTreeMap<String, FnDef>,
    impl_table: &BTreeMap<(String, String), BTreeMap<String, String>>,
    type_method_table: &BTreeMap<(String, String), String>,
    const_env: &BTreeMap<String, i128>,
    const_types: &BTreeMap<String, String>,
    instantiated: &mut BTreeMap<String, FnDef>,
    const_gen_count: &mut usize,
    diags: &mut Vec<Diagnostic>,
) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } => rewrite_expr_calls(value, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
            Stmt::Assign { target, value, .. } => {
                rewrite_expr_calls(target, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
                rewrite_expr_calls(value, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
            Stmt::If { cond, then_body, else_body, .. } => {
                rewrite_expr_calls(cond, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
                rewrite_stmts_calls(then_body, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
                rewrite_stmts_calls(else_body, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
            Stmt::For { iter, body, .. } => {
                match iter {
                    ForIter::Range { start, end, .. } => {
                        rewrite_expr_calls(start, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
                        rewrite_expr_calls(end, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
                    }
                    ForIter::Collection(c) => rewrite_expr_calls(c, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
                }
                rewrite_stmts_calls(body, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
            Stmt::While { cond, body, .. } => {
                rewrite_expr_calls(cond, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
                rewrite_stmts_calls(body, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                rewrite_expr_calls(scrutinee, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
                for a in arms {
                    match &mut a.body {
                        MatchBody::Expr(e) => rewrite_expr_calls(e, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
                        MatchBody::Block(bs) => rewrite_stmts_calls(bs, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
                    }
                }
            }
            Stmt::Return { value: Some(v), .. } => rewrite_expr_calls(v, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
            Stmt::Return { value: None, .. } => {}
            Stmt::Lease { body, .. } => rewrite_stmts_calls(body, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
            Stmt::Pre { cond, .. } => rewrite_expr_calls(cond, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
            Stmt::ExprStmt { expr, .. } => rewrite_expr_calls(expr, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rewrite_expr_calls(
    expr: &mut Expr,
    templates: &BTreeMap<String, FnDef>,
    impl_table: &BTreeMap<(String, String), BTreeMap<String, String>>,
    type_method_table: &BTreeMap<(String, String), String>,
    const_env: &BTreeMap<String, i128>,
    const_types: &BTreeMap<String, String>,
    instantiated: &mut BTreeMap<String, FnDef>,
    const_gen_count: &mut usize,
    diags: &mut Vec<Diagnostic>,
) {
    let span = expr.span;
    match &mut expr.kind {
        ExprKind::EnumLit { enum_name, variant, args, .. } => {
            for a in args.iter_mut() {
                rewrite_expr_calls(a, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
            // Rewrite `Type::trait_method(args...)` to resolved static impl call!
            if let Some(mangled) = type_method_table.get(&(enum_name.clone(), variant.clone())) {
                let moved_args = std::mem::take(args);
                expr.kind = ExprKind::Call {
                    callee: mangled.clone(),
                    type_args: Vec::new(),
                    args: moved_args,
                };
            }
        }
        ExprKind::Call { callee, type_args, args } => {
            for a in args.iter_mut() {
                rewrite_expr_calls(a, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
            if let Some(tdef) = templates.get(callee.as_str()) {
                let expected_total = tdef.type_params.len() + tdef.const_params.len();
                if type_args.len() != expected_total {
                    diags.push(Diagnostic::new(
                        "E_GENERIC_ARITY",
                        format!(
                            "generic function `{}` expects {} generic arg(s) ({} type, {} const), got {}",
                            callee,
                            expected_total,
                            tdef.type_params.len(),
                            tdef.const_params.len(),
                            type_args.len()
                        ),
                        span,
                        Some(format!("Supply explicit generic arguments `{}::<...>(...)`.", callee)),
                    ));
                    return;
                }

                // Split type_args into type args and const args (represented as Named { name: "16" } or const name).
                let t_args = &type_args[..tdef.type_params.len()];
                let c_args = &type_args[tdef.type_params.len()..];

                // Check trait bounds for every type parameter.
                let mut tp_map: HashMap<String, TypeExpr> = HashMap::new();
                for (tp, ta) in tdef.type_params.iter().zip(t_args.iter()) {
                    tp_map.insert(tp.clone(), ta.clone());
                }
                for (tp, trait_name) in &tdef.trait_bounds {
                    if let Some(concrete) = tp_map.get(tp) {
                        let cname = type_expr_name(concrete);
                        if !impl_table.contains_key(&(trait_name.clone(), cname.clone())) {
                            diags.push(Diagnostic::new(
                                "E_TRAIT_BOUND_UNSATISFIED",
                                format!(
                                    "type `{}` does not satisfy trait bound `{}: {}` required by `{}`",
                                    cname, tp, trait_name, callee
                                ),
                                span,
                                Some(format!("Add `impl {} for {} {{ ... }}`.", trait_name, cname)),
                            ));
                            return;
                        }
                    }
                }

                // Resolve const generic values.
                let mut local_const_env = const_env.clone();
                let mut local_const_types = const_types.clone();
                let mut mangle_parts: Vec<String> = Vec::new();
                for ta in t_args {
                    mangle_parts.push(type_expr_name(ta));
                }
                for (cp, ca) in tdef.const_params.iter().zip(c_args.iter()) {
                    let raw = type_expr_name(ca);
                    let val: i128 = if let Ok(v) = raw.parse::<i128>() {
                        v
                    } else if let Some(&v) = const_env.get(&raw) {
                        v
                    } else {
                        diags.push(Diagnostic::new(
                            "E_CONST_ARG",
                            format!("invalid const generic argument `{}` for `{}`", raw, cp.name),
                            span,
                            Some("Pass an integer literal or top-level `const` identifier.".into()),
                        ));
                        return;
                    };
                    local_const_env.insert(cp.name.clone(), val);
                    local_const_types.insert(cp.name.clone(), type_expr_name(&cp.ty));
                    mangle_parts.push(format!("c{}", val));
                }

                let mangled = format!("{}__{}", callee, mangle_parts.join("__"));
                if !instantiated.contains_key(&mangled) {
                    let mut mono = tdef.clone();
                    mono.name = mangled.clone();
                    mono.type_params.clear();
                    mono.const_params.clear();
                    mono.trait_bounds.clear();
                    for (tp, concrete) in &tp_map {
                        for p in &mut mono.params {
                            subst_type_param_in_type(&mut p.ty, tp, concrete);
                        }
                        subst_type_param_in_type(&mut mono.ret, tp, concrete);
                        rewrite_tp_qualified_calls(&mut mono.body, tp, &type_expr_name(concrete));
                    }
                    subst_consts_in_stmts(&mut mono.body, &local_const_env, &local_const_types);
                    subst_consts_in_exprs(&mut mono.preconditions, &local_const_env, &local_const_types);
                    instantiated.insert(mangled.clone(), mono);
                    *const_gen_count += 1;
                }
                *callee = mangled;
                type_args.clear();
            }
        }
        ExprKind::Unary { expr: inner, .. } => rewrite_expr_calls(inner, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
        ExprKind::Binary { lhs, rhs, .. } => {
            rewrite_expr_calls(lhs, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            rewrite_expr_calls(rhs, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            rewrite_expr_calls(receiver, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            for a in args {
                rewrite_expr_calls(a, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
        }
        ExprKind::StaticCall { args, .. } => {
            for a in args {
                rewrite_expr_calls(a, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
        }
        ExprKind::Field { base, .. } => rewrite_expr_calls(base, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags),
        ExprKind::Index { base, index } => {
            rewrite_expr_calls(base, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            rewrite_expr_calls(index, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
        }
        ExprKind::StructLit { fields, .. } => {
            for (_, fe) in fields {
                rewrite_expr_calls(fe, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
        }
        ExprKind::IfExpr { cond, then_expr, else_expr } => {
            rewrite_expr_calls(cond, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            rewrite_expr_calls(then_expr, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            rewrite_expr_calls(else_expr, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
        }
        ExprKind::BlockExpr { stmts, tail } => {
            rewrite_stmts_calls(stmts, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            if let Some(t) = tail {
                rewrite_expr_calls(t, templates, impl_table, type_method_table, const_env, const_types, instantiated, const_gen_count, diags);
            }
        }
        _ => {}
    }
}

fn rewrite_tp_qualified_calls(stmts: &mut [Stmt], tp: &str, concrete: &str) {
    for s in stmts {
        match s {
            Stmt::Let { value, .. } | Stmt::Pre { cond: value, .. } | Stmt::ExprStmt { expr: value, .. } => {
                rewrite_tp_in_expr(value, tp, concrete);
            }
            Stmt::Assign { target, value, .. } => {
                rewrite_tp_in_expr(target, tp, concrete);
                rewrite_tp_in_expr(value, tp, concrete);
            }
            Stmt::Return { value: Some(v), .. } => rewrite_tp_in_expr(v, tp, concrete),
            Stmt::Return { value: None, .. } => {}
            Stmt::If { cond, then_body, else_body, .. } => {
                rewrite_tp_in_expr(cond, tp, concrete);
                rewrite_tp_qualified_calls(then_body, tp, concrete);
                rewrite_tp_qualified_calls(else_body, tp, concrete);
            }
            Stmt::For { body, .. } | Stmt::While { body, .. } | Stmt::Lease { body, .. } => {
                rewrite_tp_qualified_calls(body, tp, concrete);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                rewrite_tp_in_expr(scrutinee, tp, concrete);
                for a in arms {
                    match &mut a.body {
                        MatchBody::Expr(e) => rewrite_tp_in_expr(e, tp, concrete),
                        MatchBody::Block(bs) => rewrite_tp_qualified_calls(bs, tp, concrete),
                    }
                }
            }
        }
    }
}

fn rewrite_tp_in_expr(expr: &mut Expr, tp: &str, concrete: &str) {
    match &mut expr.kind {
        ExprKind::EnumLit { enum_name, args, .. } => {
            if enum_name == tp {
                *enum_name = concrete.to_string();
            }
            for a in args {
                rewrite_tp_in_expr(a, tp, concrete);
            }
        }
        ExprKind::Call { args, .. } | ExprKind::StaticCall { args, .. } => {
            for a in args {
                rewrite_tp_in_expr(a, tp, concrete);
            }
        }
        ExprKind::MethodCall { receiver, args, .. } => {
            rewrite_tp_in_expr(receiver, tp, concrete);
            for a in args {
                rewrite_tp_in_expr(a, tp, concrete);
            }
        }
        ExprKind::Unary { expr: inner, .. } => rewrite_tp_in_expr(inner, tp, concrete),
        ExprKind::Binary { lhs, rhs, .. } => {
            rewrite_tp_in_expr(lhs, tp, concrete);
            rewrite_tp_in_expr(rhs, tp, concrete);
        }
        ExprKind::IfExpr { cond, then_expr, else_expr } => {
            rewrite_tp_in_expr(cond, tp, concrete);
            rewrite_tp_in_expr(then_expr, tp, concrete);
            rewrite_tp_in_expr(else_expr, tp, concrete);
        }
        ExprKind::BlockExpr { stmts, tail } => {
            rewrite_tp_qualified_calls(stmts, tp, concrete);
            if let Some(t) = tail {
                rewrite_tp_in_expr(t, tp, concrete);
            }
        }
        _ => {}
    }
}
