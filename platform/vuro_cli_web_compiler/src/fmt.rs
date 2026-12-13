// SPDX-License-Identifier: Apache-2.0
//! Deterministic canonical AST formatter for unified `Vuro v1.5` source files.

use std::fmt::Write as _;

use vuro_v15_unified::ast::{
    AssignOp, Attr, BinOp, EffectKind, EnumDef, Expr, ExprKind, ExternFnDef, FnDef, ForIter, Item,
    MatchArm, MatchBody, Module, Param, Pattern, Stmt, StructDef, TypeExpr, UnaryOp, VerifyMode,
};
use vuro_v15_unified::{diagnostics_to_json, lex, parse, Keyword, TokenKind};

/// Parse and format a Vuro v1.5 source file into canonical deterministic form.
pub fn format_source(src: &str) -> Result<String, String> {
    let tokens = lex(src).map_err(|ds| diagnostics_to_json(&ds))?;
    let module = parse(&tokens).map_err(|ds| diagnostics_to_json(&ds))?;
    let has_module_decl = matches!(tokens.first().map(|t| &t.kind), Some(TokenKind::Kw(Keyword::Module)));
    let leading_comments = extract_leading_comments(src);
    let mut f = Formatter::new();
    for line in leading_comments {
        f.out.push_str(&line);
        f.out.push('\n');
    }
    f.fmt_module(&module, has_module_decl);
    Ok(f.out)
}

fn extract_leading_comments(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in src.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("//") {
            out.push(trimmed.to_string());
        } else {
            break;
        }
    }
    out
}

fn bin_prec(op: BinOp) -> u8 {
    match op {
        BinOp::Or => 1,
        BinOp::And => 2,
        BinOp::BitOr => 3,
        BinOp::BitXor => 4,
        BinOp::BitAnd => 5,
        BinOp::Eq | BinOp::Ne => 6,
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 7,
        BinOp::Shl | BinOp::Shr => 8,
        BinOp::Add | BinOp::Sub => 9,
        BinOp::Mul | BinOp::Div | BinOp::Rem => 10,
    }
}

fn bin_op_str(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+", BinOp::Sub => "-", BinOp::Mul => "*", BinOp::Div => "/", BinOp::Rem => "%",
        BinOp::BitAnd => "&", BinOp::BitOr => "|", BinOp::BitXor => "^", BinOp::Shl => "<<", BinOp::Shr => ">>",
        BinOp::Eq => "==", BinOp::Ne => "!=", BinOp::Lt => "<", BinOp::Le => "<=", BinOp::Gt => ">", BinOp::Ge => ">=",
        BinOp::And => "&&", BinOp::Or => "||",
    }
}

fn assign_op_str(op: AssignOp) -> &'static str {
    match op {
        AssignOp::Assign => "=", AssignOp::AddAssign => "+=", AssignOp::SubAssign => "-=",
        AssignOp::MulAssign => "*=", AssignOp::DivAssign => "/=", AssignOp::RemAssign => "%=",
    }
}

fn effect_str(e: EffectKind) -> &'static str {
    match e { EffectKind::Pure => "pure", EffectKind::Io => "io" }
}

struct Formatter {
    out: String,
    indent: usize,
}

impl Formatter {
    fn new() -> Self {
        Self { out: String::with_capacity(1024), indent: 0 }
    }

    fn push_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn fmt_module(&mut self, m: &Module, has_module_decl: bool) {
        if has_module_decl {
            let _ = writeln!(self.out, "module {};", m.name.join("::"));
            if !m.items.is_empty() {
                self.out.push('\n');
            }
        }
        for (idx, item) in m.items.iter().enumerate() {
            if idx > 0 {
                self.out.push('\n');
            }
            self.fmt_item(item);
        }
    }

    fn fmt_item(&mut self, item: &Item) {
        match item {
            Item::Struct(s) => self.fmt_struct(s),
            Item::Enum(e) => self.fmt_enum(e),
            Item::ExternFn(ef) => self.fmt_extern_fn(ef),
            Item::Fn(f) => self.fmt_fn(f),
        }
    }

    fn fmt_type_params(&mut self, tps: &[String]) {
        if !tps.is_empty() {
            let _ = write!(self.out, "<{}>", tps.join(", "));
        }
    }

    fn fmt_struct(&mut self, s: &StructDef) {
        let _ = write!(self.out, "struct {}", s.name);
        self.fmt_type_params(&s.type_params);
        if s.fields.is_empty() {
            self.out.push_str(" {}\n");
            return;
        }
        self.out.push_str(" {\n");
        self.indent += 1;
        for f in &s.fields {
            self.push_indent();
            let _ = write!(self.out, "{}: ", f.name);
            self.fmt_type(&f.ty);
            self.out.push_str(",\n");
        }
        self.indent -= 1;
        self.out.push_str("}\n");
    }

    fn fmt_enum(&mut self, e: &EnumDef) {
        let _ = write!(self.out, "enum {}", e.name);
        self.fmt_type_params(&e.type_params);
        if e.variants.is_empty() {
            self.out.push_str(" {}\n");
            return;
        }
        self.out.push_str(" {\n");
        self.indent += 1;
        for v in &e.variants {
            self.push_indent();
            self.out.push_str(&v.name);
            if !v.payload.is_empty() {
                self.out.push('(');
                for (i, ty) in v.payload.iter().enumerate() {
                    if i > 0 { self.out.push_str(", "); }
                    self.fmt_type(ty);
                }
                self.out.push(')');
            }
            self.out.push_str(",\n");
        }
        self.indent -= 1;
        self.out.push_str("}\n");
    }

    fn fmt_extern_fn(&mut self, ef: &ExternFnDef) {
        self.out.push_str("extern ");
        if let Some(abi) = &ef.abi {
            let _ = write!(self.out, "\"{}\" ", abi);
        }
        let _ = write!(self.out, "fn {}", ef.name);
        self.fmt_params(&ef.params);
        self.out.push_str(" -> ");
        self.fmt_type(&ef.ret);
        if let Some(eff) = ef.effect {
            let _ = write!(self.out, " effect({})", effect_str(eff));
        }
        self.out.push_str(";\n");
    }

    fn fmt_attr(&mut self, a: &Attr) {
        match a {
            Attr::Shader { workgroup, .. } => { let _ = writeln!(self.out, "@shader(workgroup = {})", workgroup); }
            Attr::Export { target, .. } => { let _ = writeln!(self.out, "@export({})", target); }
            Attr::Verify { mode, .. } => {
                let m = match mode { VerifyMode::Tv => "tv", VerifyMode::StaticOnly => "static_only" };
                let _ = writeln!(self.out, "@verify({})", m);
            }
            Attr::FastMath { .. } => self.out.push_str("@fast_math\n"),
        }
    }

    fn fmt_fn(&mut self, f: &FnDef) {
        for a in &f.attrs {
            self.fmt_attr(a);
        }
        let _ = write!(self.out, "fn {}", f.name);
        self.fmt_type_params(&f.type_params);
        self.fmt_params(&f.params);
        self.out.push_str(" -> ");
        self.fmt_type(&f.ret);
        if let Some(eff) = f.effect {
            let _ = write!(self.out, " effect({})", effect_str(eff));
        }
        for pre in &f.preconditions {
            self.out.push_str(" pre(");
            self.fmt_expr(pre, 0, true);
            self.out.push(')');
        }
        self.out.push(' ');
        self.fmt_block(&f.body);
        self.out.push('\n');
    }

    fn fmt_params(&mut self, params: &[Param]) {
        self.out.push('(');
        for (i, p) in params.iter().enumerate() {
            if i > 0 { self.out.push_str(", "); }
            if p.is_inout { self.out.push_str("inout "); }
            else if p.is_mut { self.out.push_str("mut "); }
            let _ = write!(self.out, "{}: ", p.name);
            self.fmt_type(&p.ty);
        }
        self.out.push(')');
    }

    fn fmt_type(&mut self, ty: &TypeExpr) {
        match ty {
            TypeExpr::Named { name, args, .. } => {
                self.out.push_str(name);
                if !args.is_empty() {
                    self.out.push('<');
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 { self.out.push_str(", "); }
                        self.fmt_type(a);
                    }
                    self.out.push('>');
                }
            }
            TypeExpr::FnType { params, ret, .. } => {
                self.out.push_str("fn(");
                for (i, p) in params.iter().enumerate() {
                    if i > 0 { self.out.push_str(", "); }
                    self.fmt_type(p);
                }
                self.out.push_str(") -> ");
                self.fmt_type(ret);
            }
        }
    }

    fn fmt_block(&mut self, stmts: &[Stmt]) {
        if stmts.is_empty() {
            self.out.push_str("{}");
            return;
        }
        self.out.push_str("{\n");
        self.indent += 1;
        for s in stmts {
            self.push_indent();
            self.fmt_stmt(s);
            self.out.push('\n');
        }
        self.indent -= 1;
        self.push_indent();
        self.out.push('}');
    }

    fn fmt_stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let { name, is_mut, ty, value, .. } => {
                self.out.push_str(if *is_mut { "let mut " } else { "let " });
                self.out.push_str(name);
                if let Some(t) = ty {
                    self.out.push_str(": ");
                    self.fmt_type(t);
                }
                self.out.push_str(" = ");
                self.fmt_expr(value, 0, true);
                self.out.push(';');
            }
            Stmt::Assign { target, op, value, .. } => {
                self.fmt_expr(target, 0, true);
                let _ = write!(self.out, " {} ", assign_op_str(*op));
                self.fmt_expr(value, 0, true);
                self.out.push(';');
            }
            Stmt::If { cond, then_body, else_body, .. } => {
                self.fmt_if_stmt(cond, then_body, else_body);
            }
            Stmt::For { var, iter, body, .. } => {
                let _ = write!(self.out, "for {} in ", var);
                match iter {
                    ForIter::Range { start, end, inclusive } => {
                        self.fmt_range_bound(start);
                        self.out.push_str(if *inclusive { "..=" } else { ".." });
                        self.fmt_range_bound(end);
                    }
                    ForIter::Collection(c) => self.fmt_expr(c, 0, false),
                }
                self.out.push(' ');
                self.fmt_block(body);
            }
            Stmt::While { cond, body, .. } => {
                self.out.push_str("while ");
                self.fmt_expr(cond, 0, false);
                self.out.push(' ');
                self.fmt_block(body);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                self.out.push_str("match ");
                self.fmt_expr(scrutinee, 0, false);
                self.out.push(' ');
                self.fmt_match_arms(arms);
            }
            Stmt::Return { value, .. } => {
                self.out.push_str("return");
                if let Some(v) = value {
                    self.out.push(' ');
                    self.fmt_expr(v, 0, true);
                }
                self.out.push(';');
            }
            Stmt::Lease { targets, body, .. } => {
                let _ = write!(self.out, "lease({}) ", targets.join(", "));
                self.fmt_block(body);
            }
            Stmt::Pre { cond, .. } => {
                self.out.push_str("pre(");
                self.fmt_expr(cond, 0, true);
                self.out.push_str(");");
            }
            Stmt::ExprStmt { expr, .. } => {
                self.fmt_expr(expr, 0, true);
                self.out.push(';');
            }
        }
    }

    fn fmt_range_bound(&mut self, e: &Expr) {
        let wrap = matches!(e.kind, ExprKind::Binary { .. } | ExprKind::StructLit { .. });
        if wrap { self.out.push('('); }
        self.fmt_expr(e, 0, wrap);
        if wrap { self.out.push(')'); }
    }

    fn fmt_if_stmt(&mut self, cond: &Expr, then_body: &[Stmt], else_body: &[Stmt]) {
        self.out.push_str("if ");
        self.fmt_expr(cond, 0, false);
        self.out.push(' ');
        self.fmt_block(then_body);
        if !else_body.is_empty() {
            if else_body.len() == 1 {
                if let Stmt::If { cond: ec, then_body: et, else_body: ee, .. } = &else_body[0] {
                    self.out.push_str(" else ");
                    self.fmt_if_stmt(ec, et, ee);
                    return;
                }
            }
            self.out.push_str(" else ");
            self.fmt_block(else_body);
        }
    }

    fn fmt_match_arms(&mut self, arms: &[MatchArm]) {
        if arms.is_empty() {
            self.out.push_str("{}");
            return;
        }
        self.out.push_str("{\n");
        self.indent += 1;
        for arm in arms {
            self.push_indent();
            self.fmt_pattern(&arm.pattern);
            self.out.push_str(" => ");
            match &arm.body {
                MatchBody::Expr(e) => {
                    self.fmt_expr(e, 0, true);
                    self.out.push_str(",\n");
                }
                MatchBody::Block(stmts) => {
                    self.fmt_block(stmts);
                    self.out.push_str(",\n");
                }
            }
        }
        self.indent -= 1;
        self.push_indent();
        self.out.push('}');
    }

    fn fmt_pattern(&mut self, p: &Pattern) {
        match p {
            Pattern::Wildcard(_) => self.out.push('_'),
            Pattern::Binding(n, _) => self.out.push_str(n),
            Pattern::IntLit(v, _) => { let _ = write!(self.out, "{}", v); }
            Pattern::BoolLit(b, _) => self.out.push_str(if *b { "true" } else { "false" }),
            Pattern::Variant { enum_name, variant, bindings, .. } => {
                if let Some(en) = enum_name {
                    let _ = write!(self.out, "{}::", en);
                }
                self.out.push_str(variant);
                if !bindings.is_empty() {
                    self.out.push('(');
                    for (i, b) in bindings.iter().enumerate() {
                        if i > 0 { self.out.push_str(", "); }
                        self.fmt_pattern(b);
                    }
                    self.out.push(')');
                }
            }
        }
    }

    fn fmt_type_args(&mut self, targs: &[TypeExpr]) {
        if !targs.is_empty() {
            self.out.push_str("::<");
            for (i, t) in targs.iter().enumerate() {
                if i > 0 { self.out.push_str(", "); }
                self.fmt_type(t);
            }
            self.out.push('>');
        }
    }

    fn fmt_expr(&mut self, e: &Expr, parent_prec: u8, allow_struct: bool) {
        match &e.kind {
            ExprKind::IntLit { value, suffix } => {
                let _ = write!(self.out, "{}", value);
                if let Some(s) = suffix { self.out.push_str(s); }
            }
            ExprKind::FloatLit { value, suffix } => {
                let mut s = format!("{}", value);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    s.push_str(".0");
                }
                self.out.push_str(&s);
                if let Some(sf) = suffix { self.out.push_str(sf); }
            }
            ExprKind::BoolLit(b) => self.out.push_str(if *b { "true" } else { "false" }),
            ExprKind::Ident(id) => self.out.push_str(id),
            ExprKind::Unary { op, expr } => {
                let op_s = match op { UnaryOp::Neg => "-", UnaryOp::Not => "!", UnaryOp::BitNot => "~" };
                self.out.push_str(op_s);
                let wrap = matches!(expr.kind, ExprKind::Binary { .. } | ExprKind::Closure { .. });
                if wrap { self.out.push('('); }
                self.fmt_expr(expr, 11, allow_struct || wrap);
                if wrap { self.out.push(')'); }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let prec = bin_prec(*op);
                let wrap = prec < parent_prec;
                if wrap { self.out.push('('); }
                self.fmt_expr(lhs, prec, allow_struct || wrap);
                let _ = write!(self.out, " {} ", bin_op_str(*op));
                self.fmt_expr(rhs, prec + 1, allow_struct || wrap);
                if wrap { self.out.push(')'); }
            }
            ExprKind::Call { callee, type_args, args } => {
                self.out.push_str(callee);
                self.fmt_type_args(type_args);
                self.fmt_args(args);
            }
            ExprKind::MethodCall { receiver, method, args } => {
                self.fmt_postfix_base(receiver, allow_struct);
                let _ = write!(self.out, ".{}", method);
                self.fmt_args(args);
            }
            ExprKind::StaticCall { ty, method, args } => {
                if let TypeExpr::Named { name, args: targs, .. } = ty {
                    self.out.push_str(name);
                    self.fmt_type_args(targs);
                } else {
                    self.fmt_type(ty);
                }
                let _ = write!(self.out, "::{}", method);
                self.fmt_args(args);
            }
            ExprKind::Field { base, field } => {
                self.fmt_postfix_base(base, allow_struct);
                let _ = write!(self.out, ".{}", field);
            }
            ExprKind::Index { base, index } => {
                self.fmt_postfix_base(base, allow_struct);
                self.out.push('[');
                self.fmt_expr(index, 0, true);
                self.out.push(']');
            }
            ExprKind::StructLit { name, type_args, fields } => {
                let wrap = !allow_struct;
                if wrap { self.out.push('('); }
                self.out.push_str(name);
                self.fmt_type_args(type_args);
                if fields.is_empty() {
                    self.out.push_str(" {}");
                } else {
                    self.out.push_str(" { ");
                    for (i, (fnm, fv)) in fields.iter().enumerate() {
                        if i > 0 { self.out.push_str(", "); }
                        let _ = write!(self.out, "{}: ", fnm);
                        self.fmt_expr(fv, 0, true);
                    }
                    self.out.push_str(" }");
                }
                if wrap { self.out.push(')'); }
            }
            ExprKind::EnumLit { enum_name, type_args, variant, args } => {
                self.out.push_str(enum_name);
                self.fmt_type_args(type_args);
                let _ = write!(self.out, "::{}", variant);
                if !args.is_empty() {
                    self.fmt_args(args);
                }
            }
            ExprKind::Closure { params, ret, body } => {
                let wrap = parent_prec > 0;
                if wrap { self.out.push('('); }
                self.out.push('|');
                for (i, (pn, pt)) in params.iter().enumerate() {
                    if i > 0 { self.out.push_str(", "); }
                    self.out.push_str(pn);
                    if let Some(ty) = pt {
                        self.out.push_str(": ");
                        self.fmt_type(ty);
                    }
                }
                self.out.push('|');
                if let Some(r) = ret {
                    self.out.push_str(" -> ");
                    self.fmt_type(r);
                }
                self.out.push(' ');
                self.fmt_expr(body, 0, true);
                if wrap { self.out.push(')'); }
            }
            ExprKind::MatchExpr { scrutinee, arms } => {
                self.out.push_str("match ");
                self.fmt_expr(scrutinee, 0, false);
                self.out.push(' ');
                self.fmt_match_arms(arms);
            }
            ExprKind::IfExpr { cond, then_expr, else_expr } => {
                self.out.push_str("if ");
                self.fmt_expr(cond, 0, false);
                self.out.push(' ');
                self.fmt_expr_as_block(then_expr);
                self.out.push_str(" else ");
                if matches!(else_expr.kind, ExprKind::IfExpr { .. }) {
                    self.fmt_expr(else_expr, 0, true);
                } else {
                    self.fmt_expr_as_block(else_expr);
                }
            }
            ExprKind::BlockExpr { stmts, tail } => {
                self.fmt_block_expr(stmts, tail.as_deref());
            }
        }
    }

    fn fmt_postfix_base(&mut self, e: &Expr, allow_struct: bool) {
        let wrap = matches!(
            e.kind,
            ExprKind::Binary { .. } | ExprKind::Unary { .. } | ExprKind::Closure { .. } | ExprKind::IfExpr { .. }
        );
        if wrap { self.out.push('('); }
        self.fmt_expr(e, 12, allow_struct || wrap);
        if wrap { self.out.push(')'); }
    }

    fn fmt_expr_as_block(&mut self, e: &Expr) {
        if let ExprKind::BlockExpr { stmts, tail } = &e.kind {
            self.fmt_block_expr(stmts, tail.as_deref());
        } else {
            self.fmt_block_expr(&[], Some(e));
        }
    }

    fn fmt_block_expr(&mut self, stmts: &[Stmt], tail: Option<&Expr>) {
        if stmts.is_empty() && tail.is_none() {
            self.out.push_str("{}");
            return;
        }
        self.out.push_str("{\n");
        self.indent += 1;
        for s in stmts {
            self.push_indent();
            self.fmt_stmt(s);
            self.out.push('\n');
        }
        if let Some(t) = tail {
            self.push_indent();
            self.fmt_expr(t, 0, true);
            self.out.push('\n');
        }
        self.indent -= 1;
        self.push_indent();
        self.out.push('}');
    }

    fn fmt_args(&mut self, args: &[Expr]) {
        self.out.push('(');
        for (i, a) in args.iter().enumerate() {
            if i > 0 { self.out.push_str(", "); }
            self.fmt_expr(a, 0, true);
        }
        self.out.push(')');
    }
}
