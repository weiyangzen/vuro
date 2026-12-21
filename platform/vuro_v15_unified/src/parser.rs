// SPDX-License-Identifier: Apache-2.0
//! Recursive-descent parser for unified Vuro v1.5.

use crate::ast::*;
use crate::diag::{Diagnostic, Span};
use crate::lexer::{Keyword, Token, TokenKind};

pub fn parse(tokens: &[Token]) -> Result<Module, Vec<Diagnostic>> {
    let mut p = Parser { tokens, pos: 0, diags: Vec::new() };
    let m = p.parse_module();
    if p.diags.is_empty() { Ok(m) } else { Err(p.diags) }
}

struct Parser<'a> { tokens: &'a [Token], pos: usize, diags: Vec<Diagnostic> }

fn assign_op_of(k: &TokenKind) -> Option<AssignOp> {
    Some(match k {
        TokenKind::Eq => AssignOp::Assign, TokenKind::PlusEq => AssignOp::AddAssign,
        TokenKind::MinusEq => AssignOp::SubAssign, TokenKind::StarEq => AssignOp::MulAssign,
        TokenKind::SlashEq => AssignOp::DivAssign, TokenKind::PercentEq => AssignOp::RemAssign,
        _ => return None,
    })
}

impl<'a> Parser<'a> {
    fn cur(&self) -> &Token { &self.tokens[self.pos.min(self.tokens.len() - 1)] }
    fn peek(&self, off: usize) -> &Token { &self.tokens[(self.pos + off).min(self.tokens.len() - 1)] }
    fn at(&self, k: &TokenKind) -> bool { &self.cur().kind == k }
    fn at_kw(&self, kw: Keyword) -> bool { self.cur().kind == TokenKind::Kw(kw) }
    fn bump(&mut self) -> Token {
        let t = self.cur().clone();
        if self.pos + 1 < self.tokens.len() { self.pos += 1; }
        t
    }
    fn eat(&mut self, k: &TokenKind) -> bool { if self.at(k) { self.bump(); true } else { false } }
    fn eat_kw(&mut self, kw: Keyword) -> bool { if self.at_kw(kw) { self.bump(); true } else { false } }
    fn err(&mut self, msg: impl Into<String>, span: Span, hint: Option<String>) {
        self.diags.push(Diagnostic::new("E_PARSE", msg, span, hint));
    }
    fn expect(&mut self, k: &TokenKind, what: &str) -> Option<Span> {
        if self.at(k) { Some(self.bump().span) } else {
            let sp = self.cur().span;
            self.err(format!("expected {}, found `{:?}`", what, self.cur().kind), sp, None);
            None
        }
    }
    fn expect_ident(&mut self, what: &str) -> Option<(String, Span)> {
        match self.cur().kind.clone() {
            TokenKind::Ident(s) => { let sp = self.bump().span; Some((s, sp)) }
            _ => {
                let sp = self.cur().span;
                self.err(format!("expected {}, found `{:?}`", what, self.cur().kind), sp, None);
                None
            }
        }
    }

    fn parse_module(&mut self) -> Module {
        let start = self.cur().span;
        let mut name = vec!["main".to_string()];
        if self.eat_kw(Keyword::Module) {
            name.clear();
            if let Some((first, _)) = self.expect_ident("module name") {
                name.push(first);
                while self.eat(&TokenKind::ColonColon) {
                    if let Some((seg, _)) = self.expect_ident("module path segment") { name.push(seg); }
                }
            }
            self.expect(&TokenKind::Semi, "`;` after module declaration");
        }
        let mut imports = Vec::new();
        let mut items = Vec::new();
        while !self.at(&TokenKind::Eof) {
            let before = self.pos;
            if matches!(&self.cur().kind, TokenKind::Ident(s) if s == "import") {
                if let Some(imp) = self.parse_import() { imports.push(imp); }
            } else if let Some(item) = self.parse_item() {
                items.push(item);
            }
            if self.pos == before {
                let sp = self.cur().span;
                self.err(format!("unexpected token `{:?}` at top level", self.cur().kind), sp, None);
                self.bump();
            }
        }
        Module { name, imports, items, span: start.merge(self.cur().span) }
    }

    fn parse_attrs(&mut self) -> Vec<Attr> {
        let mut attrs = Vec::new();
        while self.at(&TokenKind::At) {
            let start = self.bump().span;
            let Some((name, _)) = self.expect_ident("attribute name") else { break };
            match name.as_str() {
                "shader" => {
                    let mut workgroup = 64u32;
                    if self.eat(&TokenKind::LParen) {
                        if let Some((k, _)) = self.expect_ident("shader key") {
                            if k == "workgroup" && self.expect(&TokenKind::Eq, "`=`").is_some() {
                                if let TokenKind::IntLit { value, .. } = self.cur().kind { workgroup = value as u32; self.bump(); }
                                else { self.err("expected integer workgroup size", self.cur().span, None); }
                            }
                        }
                        self.expect(&TokenKind::RParen, "`)`");
                    }
                    attrs.push(Attr::Shader { workgroup, span: start.merge(self.cur().span) });
                }
                "export" => {
                    let mut target = "c".to_string();
                    if self.eat(&TokenKind::LParen) {
                        if let Some((t, _)) = self.expect_ident("export target") { target = t; }
                        self.expect(&TokenKind::RParen, "`)`");
                    }
                    attrs.push(Attr::Export { target, span: start.merge(self.cur().span) });
                }
                "verify" => {
                    let mut mode = VerifyMode::Tv;
                    if self.eat(&TokenKind::LParen) {
                        if let Some((m, msp)) = self.expect_ident("verify mode") {
                            match m.as_str() {
                                "tv" => mode = VerifyMode::Tv,
                                "static_only" => mode = VerifyMode::StaticOnly,
                                _ => self.err(format!("unknown @verify mode `{}`", m), msp, Some("Use `tv` or `static_only`".into())),
                            }
                        }
                        self.expect(&TokenKind::RParen, "`)`");
                    }
                    attrs.push(Attr::Verify { mode, span: start.merge(self.cur().span) });
                }
                "fast_math" => attrs.push(Attr::FastMath { span: start.merge(self.cur().span) }),
                _ => self.err(format!("unknown attribute `@{}`", name), start, Some("Supported: @shader, @export, @verify, @fast_math".into())),
            }
        }
        attrs
    }

    fn parse_import(&mut self) -> Option<ImportDecl> {
        let start = self.bump().span; // contextual `import`
        let mut path = Vec::new();
        let (first, _) = self.expect_ident("import module path")?;
        path.push(first);
        let mut symbols = ImportSymbols::All;
        while self.eat(&TokenKind::ColonColon) {
            if self.eat(&TokenKind::Star) {
                symbols = ImportSymbols::All;
                break;
            }
            if self.eat(&TokenKind::LBrace) {
                let mut names = Vec::new();
                while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                    let (sym, _) = self.expect_ident("imported symbol")?;
                    names.push(sym);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RBrace, "`}`");
                symbols = ImportSymbols::Named(names);
                break;
            }
            let (seg, _) = self.expect_ident("import path segment")?;
            path.push(seg);
        }
        let alias = if matches!(&self.cur().kind, TokenKind::Ident(s) if s == "as") {
            self.bump();
            self.expect_ident("import alias").map(|(a, _)| a)
        } else {
            None
        };
        let end = self.expect(&TokenKind::Semi, "`;` after import").unwrap_or(self.cur().span);
        Some(ImportDecl { path, symbols, alias, span: start.merge(end) })
    }

    fn parse_item(&mut self) -> Option<Item> {
        let attrs = self.parse_attrs();
        if self.at_kw(Keyword::Struct) { return self.parse_struct().map(Item::Struct); }
        if self.at_kw(Keyword::Enum) { return self.parse_enum().map(Item::Enum); }
        if self.at_kw(Keyword::Extern) { return self.parse_extern_fn().map(Item::ExternFn); }
        if matches!(&self.cur().kind, TokenKind::Ident(s) if s == "async") && self.peek(1).kind == TokenKind::Kw(Keyword::Fn) {
            self.bump();
            return self.parse_fn(attrs, true).map(Item::Fn);
        }
        if self.at_kw(Keyword::Fn) { return self.parse_fn(attrs, false).map(Item::Fn); }
        if attrs.is_empty() {
            if matches!(&self.cur().kind, TokenKind::Ident(s) if s == "const") {
                return self.parse_const_def().map(Item::Const);
            }
            if matches!(&self.cur().kind, TokenKind::Ident(s) if s == "trait") {
                return self.parse_trait_def().map(Item::Trait);
            }
            if matches!(&self.cur().kind, TokenKind::Ident(s) if s == "impl") {
                return self.parse_impl_def().map(Item::Impl);
            }
        }
        if !attrs.is_empty() { self.err("attributes must precede a `fn`", self.cur().span, None); }
        None
    }

    fn parse_const_def(&mut self) -> Option<ConstDef> {
        let start = self.bump().span; // contextual `const`
        let (name, _) = self.expect_ident("const name")?;
        self.expect(&TokenKind::Colon, "`:`")?;
        let ty = self.parse_type()?;
        self.expect(&TokenKind::Eq, "`=`")?;
        let value = self.parse_expr(true)?;
        let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(value.span);
        Some(ConstDef { name, ty, value, span: start.merge(end) })
    }

    fn parse_trait_def(&mut self) -> Option<TraitDef> {
        let start = self.bump().span; // contextual `trait`
        let (name, _) = self.expect_ident("trait name")?;
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut methods = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if !self.eat_kw(Keyword::Fn) {
                self.err("expected `fn` in trait body", self.cur().span, None);
                self.bump();
                continue;
            }
            let mstart = self.cur().span;
            let (mname, _) = self.expect_ident("trait method name")?;
            let params = self.parse_params()?;
            let ret = self.parse_opt_ret()?;
            let (effect, effect_mask) = if self.at_kw(Keyword::Effect) {
                match self.parse_effect_clause() {
                    Some((ek, mask)) => (Some(ek), Some(mask)),
                    None => (None, None),
                }
            } else {
                (None, None)
            };
            let mend = self.expect(&TokenKind::Semi, "`;` after trait method").unwrap_or(self.cur().span);
            methods.push(TraitMethodSig { name: mname, params, ret, effect, effect_mask, span: mstart.merge(mend) });
        }
        let end = self.expect(&TokenKind::RBrace, "`}`").unwrap_or(self.cur().span);
        Some(TraitDef { name, type_params, methods, span: start.merge(end) })
    }

    fn parse_impl_def(&mut self) -> Option<ImplDef> {
        let start = self.bump().span; // contextual `impl`
        let (trait_name, _) = self.expect_ident("trait name")?;
        if !self.eat_kw(Keyword::For) {
            self.err("expected `for` in `impl Trait for Type`", self.cur().span, None);
            return None;
        }
        let target_type = self.parse_type()?;
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut methods = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let mattrs = self.parse_attrs();
            if self.at_kw(Keyword::Fn) {
                if let Some(m) = self.parse_fn(mattrs, false) { methods.push(m); }
            } else {
                self.err("expected `fn` inside `impl` block", self.cur().span, None);
                self.bump();
            }
        }
        let end = self.expect(&TokenKind::RBrace, "`}`").unwrap_or(self.cur().span);
        Some(ImplDef { trait_name, target_type, methods, span: start.merge(end) })
    }

    fn parse_fn_generic_params(&mut self) -> (Vec<String>, Vec<ConstParam>, Vec<(String, String)>) {
        let (mut tparams, mut cparams, mut bounds) = (Vec::new(), Vec::new(), Vec::new());
        if self.eat(&TokenKind::Lt) {
            while !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Eof) {
                if matches!(&self.cur().kind, TokenKind::Ident(s) if s == "const") {
                    let cstart = self.bump().span;
                    if let Some((cname, _)) = self.expect_ident("const generic parameter name") {
                        self.expect(&TokenKind::Colon, "`:`");
                        if let Some(cty) = self.parse_type() {
                            cparams.push(ConstParam { name: cname, span: cstart.merge(cty.span()), ty: cty });
                        }
                    }
                } else if let Some((tp, _)) = self.expect_ident("type parameter") {
                    if self.eat(&TokenKind::Colon) {
                        if let Some((tr, _)) = self.expect_ident("trait bound") {
                            bounds.push((tp.clone(), tr));
                        }
                    }
                    tparams.push(tp);
                } else {
                    break;
                }
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::Gt, "`>`");
        }
        (tparams, cparams, bounds)
    }

    fn parse_type_params(&mut self) -> Vec<String> {
        let mut params = Vec::new();
        if self.eat(&TokenKind::Lt) {
            while !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Eof) {
                if let Some((tp, _)) = self.expect_ident("type parameter") { params.push(tp); } else { break; }
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::Gt, "`>`");
        }
        params
    }

    fn parse_struct(&mut self) -> Option<StructDef> {
        let start = self.bump().span;
        let (name, _) = self.expect_ident("struct name")?;
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut fields = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let (fname, fsp) = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            let ty = self.parse_type()?;
            fields.push(FieldDef { name: fname, span: fsp.merge(ty.span()), ty });
            if !self.eat(&TokenKind::Comma) { break; }
        }
        let end = self.expect(&TokenKind::RBrace, "`}`").unwrap_or(self.cur().span);
        Some(StructDef { name, type_params, fields, span: start.merge(end) })
    }

    fn parse_enum(&mut self) -> Option<EnumDef> {
        let start = self.bump().span;
        let (name, _) = self.expect_ident("enum name")?;
        let type_params = self.parse_type_params();
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut variants = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let (vname, vsp) = self.expect_ident("variant name")?;
            let mut payload = Vec::new();
            if self.eat(&TokenKind::LParen) {
                while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                    payload.push(self.parse_type()?);
                    if !self.eat(&TokenKind::Comma) { break; }
                }
                self.expect(&TokenKind::RParen, "`)`");
            }
            variants.push(VariantDef { name: vname, payload, span: vsp.merge(self.cur().span) });
            if !self.eat(&TokenKind::Comma) { break; }
        }
        let end = self.expect(&TokenKind::RBrace, "`}`").unwrap_or(self.cur().span);
        Some(EnumDef { name, type_params, variants, span: start.merge(end) })
    }

    fn parse_extern_fn(&mut self) -> Option<ExternFnDef> {
        let start = self.bump().span;
        let abi = match self.cur().kind.clone() {
            TokenKind::StrLit(s) | TokenKind::Ident(s) => { self.bump(); Some(s) }
            _ => None,
        };
        if !self.eat_kw(Keyword::Fn) { self.err("expected `fn` after `extern`", self.cur().span, None); return None; }
        let (name, _) = self.expect_ident("extern function name")?;
        let params = self.parse_params()?;
        let ret = self.parse_opt_ret()?;
        let (effect, effect_mask) = if self.at_kw(Keyword::Effect) {
            match self.parse_effect_clause() {
                Some((ek, mask)) => (Some(ek), Some(mask)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(self.cur().span);
        Some(ExternFnDef { abi, name, params, ret, effect, effect_mask, span: start.merge(end) })
    }

    fn parse_opt_ret(&mut self) -> Option<TypeExpr> {
        if self.eat(&TokenKind::Arrow) { self.parse_type() }
        else { Some(TypeExpr::Named { name: "void".into(), args: vec![], span: self.cur().span }) }
    }

    fn parse_fn(&mut self, attrs: Vec<Attr>, is_async: bool) -> Option<FnDef> {
        let start = self.bump().span;
        let (name, _) = self.expect_ident("function name")?;
        let (type_params, const_params, trait_bounds) = self.parse_fn_generic_params();
        let params = self.parse_params()?;
        let ret = self.parse_opt_ret()?;
        let (mut effect, mut effect_mask, mut preconditions) = (None, None, Vec::new());
        loop {
            if self.at_kw(Keyword::Effect) {
                if let Some((ek, mask)) = self.parse_effect_clause() {
                    effect = Some(ek);
                    effect_mask = Some(mask);
                }
            } else if self.eat_kw(Keyword::Pre) {
                self.expect(&TokenKind::LParen, "`(`");
                if let Some(cond) = self.parse_expr(true) { preconditions.push(cond); }
                self.expect(&TokenKind::RParen, "`)`");
            } else { break; }
        }
        let body = self.parse_block()?;
        Some(FnDef { attrs, is_async, name, type_params, const_params, trait_bounds, params, ret, effect, effect_mask, preconditions, body, span: start.merge(self.cur().span) })
    }

    fn parse_effect_clause(&mut self) -> Option<(EffectKind, u32)> {
        let estart = self.bump().span;
        self.expect(&TokenKind::LParen, "`(`");
        let mut names = Vec::new();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            let (eff_name, _) = self.expect_ident("mobile capability effect (e.g. `pure`, `io`, `net`, `camera`, `ipc`)")?;
            names.push(eff_name);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        let eend = self.expect(&TokenKind::RParen, "`)`").unwrap_or(self.cur().span);
        match crate::mod_effect::parse_effect_row(&names, estart.merge(eend)) {
            Ok(row) => Some((row.to_effect_kind(), row.bits())),
            Err(d) => {
                self.diags.push(d);
                Some((EffectKind::Pure, 0))
            }
        }
    }

    fn parse_params(&mut self) -> Option<Vec<Param>> {
        self.expect(&TokenKind::LParen, "`(`")?;
        let mut params = Vec::new();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            let pstart = self.cur().span;
            let mut is_inout = self.eat_kw(Keyword::Inout);
            let mut is_mut = self.eat_kw(Keyword::Mut);
            let (name, _) = self.expect_ident("parameter name")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            if self.eat_kw(Keyword::Inout) { is_inout = true; }
            if self.eat_kw(Keyword::Mut) { is_mut = true; }
            if is_inout { is_mut = true; }
            let ty = self.parse_type()?;
            params.push(Param { name, is_inout, is_mut, span: pstart.merge(ty.span()), ty });
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen, "`)`");
        Some(params)
    }

    fn parse_type(&mut self) -> Option<TypeExpr> {
        if self.at_kw(Keyword::Fn) {
            let start = self.bump().span;
            self.expect(&TokenKind::LParen, "`(`")?;
            let mut params = Vec::new();
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                params.push(self.parse_type()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let ret = self.parse_opt_ret()?;
            let span = start.merge(ret.span());
            return Some(TypeExpr::FnType { params, ret: Box::new(ret), span });
        }
        let (name, start) = self.expect_ident("type name")?;
        let (mut args, mut end) = (Vec::new(), start);
        if self.eat(&TokenKind::Lt) {
            while !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Eof) {
                args.push(self.parse_type()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            end = self.expect(&TokenKind::Gt, "`>`").unwrap_or(self.cur().span);
        }
        Some(TypeExpr::Named { name, args, span: start.merge(end) })
    }

    fn parse_block(&mut self) -> Option<Vec<Stmt>> {
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let before = self.pos;
            if let Some(s) = self.parse_stmt() { stmts.push(s); }
            if self.pos == before { self.bump(); }
        }
        self.expect(&TokenKind::RBrace, "`}`");
        Some(stmts)
    }

    fn parse_stmt(&mut self) -> Option<Stmt> {
        if self.at_kw(Keyword::Let) {
            let start = self.bump().span;
            let is_mut = self.eat_kw(Keyword::Mut);
            let (name, _) = self.expect_ident("variable name")?;
            let ty = if self.eat(&TokenKind::Colon) { Some(self.parse_type()?) } else { None };
            self.expect(&TokenKind::Eq, "`=`")?;
            let value = self.parse_expr(true)?;
            let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(value.span);
            return Some(Stmt::Let { name, is_mut, ty, value, span: start.merge(end) });
        }
        if self.at_kw(Keyword::If) { return self.parse_if_stmt(); }
        if self.at_kw(Keyword::For) {
            let start = self.bump().span;
            let (var, _) = self.expect_ident("loop variable")?;
            if !self.eat_kw(Keyword::In) { self.err("expected `in`", self.cur().span, None); return None; }
            let first = self.parse_expr(false)?;
            let iter = if self.eat(&TokenKind::DotDotEq) {
                ForIter::Range { start: first, end: self.parse_expr(false)?, inclusive: true }
            } else if self.eat(&TokenKind::DotDot) {
                ForIter::Range { start: first, end: self.parse_expr(false)?, inclusive: false }
            } else { ForIter::Collection(first) };
            let body = self.parse_block()?;
            return Some(Stmt::For { var, iter, body, span: start.merge(self.cur().span) });
        }
        if self.at_kw(Keyword::While) {
            let start = self.bump().span;
            let cond = self.parse_expr(false)?;
            let body = self.parse_block()?;
            return Some(Stmt::While { cond, body, span: start.merge(self.cur().span) });
        }
        if self.at_kw(Keyword::Match) {
            let start = self.bump().span;
            let scrutinee = self.parse_expr(false)?;
            let arms = self.parse_match_arms(false)?;
            self.eat(&TokenKind::Semi);
            return Some(Stmt::Match { scrutinee, arms, span: start.merge(self.cur().span) });
        }
        if self.at_kw(Keyword::Return) {
            let start = self.bump().span;
            let value = if self.at(&TokenKind::Semi) { None } else { Some(self.parse_expr(true)?) };
            let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(self.cur().span);
            return Some(Stmt::Return { value, span: start.merge(end) });
        }
        if self.at_kw(Keyword::Lease) {
            let start = self.bump().span;
            self.expect(&TokenKind::LParen, "`(`")?;
            let mut targets = Vec::new();
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                if let Some((t, _)) = self.expect_ident("leased variable") { targets.push(t); }
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen, "`)`");
            let body = self.parse_block()?;
            return Some(Stmt::Lease { targets, body, span: start.merge(self.cur().span) });
        }
        if self.at_kw(Keyword::Pre) {
            let start = self.bump().span;
            self.expect(&TokenKind::LParen, "`(`")?;
            let cond = self.parse_expr(true)?;
            self.expect(&TokenKind::RParen, "`)`");
            let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(self.cur().span);
            return Some(Stmt::Pre { cond, span: start.merge(end) });
        }
        let expr = self.parse_expr(true)?;
        if let Some(op) = assign_op_of(&self.cur().kind) {
            self.bump();
            let value = self.parse_expr(true)?;
            let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(value.span);
            return Some(Stmt::Assign { span: expr.span.merge(end), target: expr, op, value });
        }
        let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(expr.span);
        Some(Stmt::ExprStmt { span: expr.span.merge(end), expr })
    }

    fn parse_if_stmt(&mut self) -> Option<Stmt> {
        let start = self.bump().span;
        let cond = self.parse_expr(false)?;
        let then_body = self.parse_block()?;
        let else_body = if self.eat_kw(Keyword::Else) {
            if self.at_kw(Keyword::If) { vec![self.parse_if_stmt()?] } else { self.parse_block()? }
        } else { Vec::new() };
        Some(Stmt::If { cond, then_body, else_body, span: start.merge(self.cur().span) })
    }

    fn parse_match_arms(&mut self, is_expr: bool) -> Option<Vec<MatchArm>> {
        self.expect(&TokenKind::LBrace, "`{`")?;
        let mut arms = Vec::new();
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            let pstart = self.cur().span;
            let pattern = self.parse_pattern()?;
            self.expect(&TokenKind::FatArrow, "`=>`")?;
            let body = if self.at(&TokenKind::LBrace) {
                if is_expr { MatchBody::Expr(self.parse_block_expr()?) } else { MatchBody::Block(self.parse_block()?) }
            } else { MatchBody::Expr(self.parse_expr(true)?) };
            self.eat(&TokenKind::Comma);
            arms.push(MatchArm { pattern, body, span: pstart.merge(self.cur().span) });
        }
        self.expect(&TokenKind::RBrace, "`}`");
        Some(arms)
    }

    fn parse_pattern(&mut self) -> Option<Pattern> {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::Ident(ref s) if s == "_" => { self.bump(); Some(Pattern::Wildcard(tok.span)) }
            TokenKind::BoolLit(b) => { self.bump(); Some(Pattern::BoolLit(b, tok.span)) }
            TokenKind::IntLit { value, .. } => { self.bump(); Some(Pattern::IntLit(value as i128, tok.span)) }
            TokenKind::Minus => {
                self.bump();
                if let TokenKind::IntLit { value, .. } = self.cur().kind {
                    let sp = tok.span.merge(self.bump().span);
                    Some(Pattern::IntLit(-(value as i128), sp))
                } else { self.err("expected integer after `-`", self.cur().span, None); None }
            }
            TokenKind::Ident(first) => {
                self.bump();
                if self.eat(&TokenKind::ColonColon) {
                    let (variant, vsp) = self.expect_ident("variant name")?;
                    let bindings = self.parse_pattern_bindings()?;
                    Some(Pattern::Variant { enum_name: Some(first), variant, bindings, span: tok.span.merge(vsp) })
                } else if self.at(&TokenKind::LParen) {
                    let bindings = self.parse_pattern_bindings()?;
                    Some(Pattern::Variant { enum_name: None, variant: first, bindings, span: tok.span.merge(self.cur().span) })
                } else { Some(Pattern::Binding(first, tok.span)) }
            }
            _ => { self.err(format!("expected pattern, found `{:?}`", tok.kind), tok.span, None); None }
        }
    }

    fn parse_pattern_bindings(&mut self) -> Option<Vec<Pattern>> {
        let mut out = Vec::new();
        if self.eat(&TokenKind::LParen) {
            while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
                out.push(self.parse_pattern()?);
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::RParen, "`)`");
        }
        Some(out)
    }

    fn parse_expr(&mut self, allow_struct: bool) -> Option<Expr> { self.parse_bin_expr(0, allow_struct) }

    fn bin_prec(k: &TokenKind) -> Option<(u8, BinOp)> {
        Some(match k {
            TokenKind::OrOr => (1, BinOp::Or), TokenKind::AndAnd => (2, BinOp::And),
            TokenKind::Pipe => (3, BinOp::BitOr), TokenKind::Caret => (4, BinOp::BitXor),
            TokenKind::Amp => (5, BinOp::BitAnd),
            TokenKind::EqEq => (6, BinOp::Eq), TokenKind::BangEq => (6, BinOp::Ne),
            TokenKind::Lt => (7, BinOp::Lt), TokenKind::LtEq => (7, BinOp::Le),
            TokenKind::Gt => (7, BinOp::Gt), TokenKind::GtEq => (7, BinOp::Ge),
            TokenKind::Shl => (8, BinOp::Shl), TokenKind::Shr => (8, BinOp::Shr),
            TokenKind::Plus => (9, BinOp::Add), TokenKind::Minus => (9, BinOp::Sub),
            TokenKind::Star => (10, BinOp::Mul), TokenKind::Slash => (10, BinOp::Div), TokenKind::Percent => (10, BinOp::Rem),
            _ => return None,
        })
    }

    fn parse_bin_expr(&mut self, min_prec: u8, allow_struct: bool) -> Option<Expr> {
        let mut lhs = self.parse_unary(allow_struct)?;
        while let Some((prec, op)) = Self::bin_prec(&self.cur().kind) {
            if prec < min_prec { break; }
            self.bump();
            let rhs = self.parse_bin_expr(prec + 1, allow_struct)?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr { kind: ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span };
        }
        Some(lhs)
    }

    fn parse_unary(&mut self, allow_struct: bool) -> Option<Expr> {
        let op = match self.cur().kind {
            TokenKind::Minus => Some(UnaryOp::Neg), TokenKind::Bang => Some(UnaryOp::Not),
            TokenKind::Tilde => Some(UnaryOp::BitNot), _ => None,
        };
        if let Some(op) = op {
            let start = self.bump().span;
            let expr = self.parse_unary(allow_struct)?;
            return Some(Expr { span: start.merge(expr.span), kind: ExprKind::Unary { op, expr: Box::new(expr) } });
        }
        self.parse_postfix(allow_struct)
    }

    fn parse_postfix(&mut self, allow_struct: bool) -> Option<Expr> {
        let mut expr = self.parse_primary(allow_struct)?;
        loop {
            if self.eat(&TokenKind::Dot) {
                let (name, nsp) = self.expect_ident("field or method name")?;
                if self.eat(&TokenKind::LParen) {
                    let args = self.parse_arg_list()?;
                    let span = expr.span.merge(self.cur().span);
                    expr = Expr { kind: ExprKind::MethodCall { receiver: Box::new(expr), method: name, args }, span };
                } else {
                    expr = Expr { span: expr.span.merge(nsp), kind: ExprKind::Field { base: Box::new(expr), field: name } };
                }
            } else if self.eat(&TokenKind::LBracket) {
                let index = self.parse_expr(true)?;
                let end = self.expect(&TokenKind::RBracket, "`]`").unwrap_or(index.span);
                expr = Expr { span: expr.span.merge(end), kind: ExprKind::Index { base: Box::new(expr), index: Box::new(index) } };
            } else { break; }
        }
        Some(expr)
    }

    fn parse_primary(&mut self, allow_struct: bool) -> Option<Expr> {
        let tok = self.cur().clone();
        match tok.kind {
            TokenKind::IntLit { value, suffix } => { self.bump(); Some(Expr { kind: ExprKind::IntLit { value, suffix }, span: tok.span }) }
            TokenKind::FloatLit { value, suffix } => { self.bump(); Some(Expr { kind: ExprKind::FloatLit { value, suffix }, span: tok.span }) }
            TokenKind::BoolLit(b) => { self.bump(); Some(Expr { kind: ExprKind::BoolLit(b), span: tok.span }) }
            TokenKind::StrLit(s) => { self.bump(); Some(Expr { kind: ExprKind::StrLit(s), span: tok.span }) }
            TokenKind::LParen => {
                self.bump(); let inner = self.parse_expr(true)?;
                self.expect(&TokenKind::RParen, "`)`"); Some(inner)
            }
            TokenKind::Pipe | TokenKind::OrOr => self.parse_closure(),
            TokenKind::Kw(Keyword::Match) => {
                self.bump();
                let scrutinee = self.parse_expr(false)?;
                let arms = self.parse_match_arms(true)?;
                Some(Expr { kind: ExprKind::MatchExpr { scrutinee: Box::new(scrutinee), arms }, span: tok.span.merge(self.cur().span) })
            }
            TokenKind::Kw(Keyword::If) => {
                self.bump();
                let cond = self.parse_expr(false)?;
                let then_expr = self.parse_block_expr()?;
                if !self.eat_kw(Keyword::Else) { self.err("`if` expr requires `else`", self.cur().span, None); return None; }
                let else_expr = if self.at_kw(Keyword::If) { self.parse_primary(allow_struct)? } else { self.parse_block_expr()? };
                Some(Expr { span: tok.span.merge(else_expr.span), kind: ExprKind::IfExpr { cond: Box::new(cond), then_expr: Box::new(then_expr), else_expr: Box::new(else_expr) } })
            }
            TokenKind::LBrace => self.parse_block_expr(),
            TokenKind::Ident(name) if name == "await" && !matches!(self.peek(1).kind, TokenKind::Semi | TokenKind::Comma | TokenKind::RParen | TokenKind::RBrace | TokenKind::Eq | TokenKind::Dot | TokenKind::ColonColon) => {
                self.bump();
                let inner = self.parse_unary(allow_struct)?;
                Some(Expr { span: tok.span.merge(inner.span), kind: ExprKind::Await(Box::new(inner)) })
            }
            TokenKind::Ident(name) => { self.bump(); self.parse_ident_expr(name, tok.span, allow_struct) }
            _ => { self.err(format!("expected expression, found `{:?}`", tok.kind), tok.span, None); None }
        }
    }

    fn parse_ident_expr(&mut self, name: String, start: Span, allow_struct: bool) -> Option<Expr> {
        let mut type_args = Vec::new();
        if (self.at(&TokenKind::ColonColon) && self.peek(1).kind == TokenKind::Lt)
            || (self.at(&TokenKind::Lt) && self.looks_like_generic_path(allow_struct))
        {
            if self.at(&TokenKind::ColonColon) { self.bump(); }
            self.bump(); // `<`
            while !self.at(&TokenKind::Gt) && !self.at(&TokenKind::Eof) {
                if let TokenKind::IntLit { value, .. } = self.cur().kind.clone() {
                    let sp = self.bump().span;
                    type_args.push(TypeExpr::Named { name: value.to_string(), args: vec![], span: sp });
                } else {
                    type_args.push(self.parse_type()?);
                }
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::Gt, "`>`");
        }
        if self.eat(&TokenKind::ColonColon) {
            let (member, msp) = self.expect_ident("associated item or variant")?;
            if matches!(name.as_str(), "Table" | "Pool" | "Slice" | "Buffer" | "SharedSlice" | "Str" | "String") {
                self.expect(&TokenKind::LParen, "`(`")?;
                let args = self.parse_arg_list()?;
                let ty = TypeExpr::Named { name, args: type_args, span: start };
                return Some(Expr { kind: ExprKind::StaticCall { ty, method: member, args }, span: start.merge(self.cur().span) });
            }
            let args = if self.eat(&TokenKind::LParen) { self.parse_arg_list()? } else { Vec::new() };
            return Some(Expr { kind: ExprKind::EnumLit { enum_name: name, type_args, variant: member, args }, span: start.merge(msp) });
        }
        if self.eat(&TokenKind::LParen) {
            let args = self.parse_arg_list()?;
            return Some(Expr { kind: ExprKind::Call { callee: name, type_args, args }, span: start.merge(self.cur().span) });
        }
        if allow_struct && self.at(&TokenKind::LBrace) {
            self.bump();
            let mut fields = Vec::new();
            while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
                let (fname, fsp) = self.expect_ident("struct field name")?;
                let val = if self.eat(&TokenKind::Colon) { self.parse_expr(true)? }
                else { Expr { kind: ExprKind::Ident(fname.clone()), span: fsp } };
                fields.push((fname, val));
                if !self.eat(&TokenKind::Comma) { break; }
            }
            let end = self.expect(&TokenKind::RBrace, "`}`").unwrap_or(self.cur().span);
            return Some(Expr { kind: ExprKind::StructLit { name, type_args, fields }, span: start.merge(end) });
        }
        Some(Expr { kind: ExprKind::Ident(name), span: start })
    }

    fn looks_like_generic_path(&self, allow_struct: bool) -> bool {
        let (mut depth, mut idx) = (0i32, self.pos);
        while idx < self.tokens.len() {
            match &self.tokens[idx].kind {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt => {
                    depth -= 1;
                    if depth == 0 {
                        let next = self.tokens.get(idx + 1).map(|t| &t.kind);
                        return matches!(next, Some(TokenKind::ColonColon))
                            || (allow_struct && matches!(next, Some(TokenKind::LBrace)));
                    }
                }
                TokenKind::Ident(_) | TokenKind::IntLit { .. } | TokenKind::Comma => {}
                _ => return false,
            }
            idx += 1;
        }
        false
    }

    fn parse_closure(&mut self) -> Option<Expr> {
        let start = self.cur().span;
        let mut params = Vec::new();
        if !self.eat(&TokenKind::OrOr) {
            self.expect(&TokenKind::Pipe, "`|`")?;
            while !self.at(&TokenKind::Pipe) && !self.at(&TokenKind::Eof) {
                let (pname, _) = self.expect_ident("closure parameter")?;
                let pty = if self.eat(&TokenKind::Colon) { Some(self.parse_type()?) } else { None };
                params.push((pname, pty));
                if !self.eat(&TokenKind::Comma) { break; }
            }
            self.expect(&TokenKind::Pipe, "`|`");
        }
        let ret = if self.eat(&TokenKind::Arrow) { Some(self.parse_type()?) } else { None };
        let body = self.parse_expr(true)?;
        Some(Expr { span: start.merge(body.span), kind: ExprKind::Closure { params, ret, body: Box::new(body) } })
    }

    fn parse_block_expr(&mut self) -> Option<Expr> {
        let start = self.expect(&TokenKind::LBrace, "`{`")?;
        let (mut stmts, mut tail) = (Vec::new(), None);
        while !self.at(&TokenKind::RBrace) && !self.at(&TokenKind::Eof) {
            if matches!(self.cur().kind, TokenKind::Kw(Keyword::Let | Keyword::For | Keyword::While | Keyword::Return | Keyword::Lease | Keyword::Pre)) {
                if let Some(s) = self.parse_stmt() { stmts.push(s); }
                continue;
            }
            let before = self.pos;
            let Some(e) = self.parse_expr(true) else { if self.pos == before { self.bump(); } continue; };
            if let Some(op) = assign_op_of(&self.cur().kind) {
                self.bump();
                let val = self.parse_expr(true)?;
                let end = self.expect(&TokenKind::Semi, "`;`").unwrap_or(val.span);
                stmts.push(Stmt::Assign { span: e.span.merge(end), target: e, op, value: val });
            } else if self.eat(&TokenKind::Semi) {
                stmts.push(Stmt::ExprStmt { span: e.span, expr: e });
            } else if self.at(&TokenKind::RBrace) {
                tail = Some(Box::new(e));
                break;
            } else {
                stmts.push(Stmt::ExprStmt { span: e.span, expr: e });
            }
        }
        let end = self.expect(&TokenKind::RBrace, "`}`").unwrap_or(self.cur().span);
        Some(Expr { kind: ExprKind::BlockExpr { stmts, tail }, span: start.merge(end) })
    }

    fn parse_arg_list(&mut self) -> Option<Vec<Expr>> {
        let mut args = Vec::new();
        while !self.at(&TokenKind::RParen) && !self.at(&TokenKind::Eof) {
            args.push(self.parse_expr(true)?);
            if !self.eat(&TokenKind::Comma) { break; }
        }
        self.expect(&TokenKind::RParen, "`)`");
        Some(args)
    }
}
