// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexer & Recursive-Descent Parser for Vuro v2.0 Generics, Traits, Associated Types,
//! `where` Clauses, Turbofish Calls, and Polymorphic SoA `Table<T>`.

use crate::ast::*;
use vuro_v15_unified::{BinOp, Diagnostic, EffectKind, Span, UnaryOp};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(i64, Option<String>),
    Float(f64, Option<String>),
    LParen, RParen, LBrace, RBrace, LBracket, RBracket,
    LAngle, RAngle, Le, Ge, EqEq, Ne, AndAnd, OrOr,
    Plus, Minus, Star, Slash, Percent, Bang, Amp, Pipe, Caret, Shl, Shr,
    Eq, PlusEq, MinusEq, StarEq,
    Comma, Semi, Colon, ColonColon, Dot, DotDot, Arrow, At,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Tok,
    span: Span,
}

fn lex_v2(src: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;
    let mut out = Vec::new();
    let mut diags = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1; col += 1; continue;
        }
        if b == b'\n' {
            i += 1; line += 1; col = 1; continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' { i += 1; }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2; col += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                    depth += 1; i += 2; col += 2;
                } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    depth -= 1; i += 2; col += 2;
                } else if bytes[i] == b'\n' {
                    i += 1; line += 1; col = 1;
                } else {
                    i += 1; col += 1;
                }
            }
            continue;
        }
        let start = i;
        let start_col = col;
        if b.is_ascii_alphabetic() || b == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1; col += 1;
            }
            let s = src[start..i].to_string();
            out.push(Token { kind: Tok::Ident(s), span: Span { start, end: i, line, col: start_col } });
            continue;
        }
        if b.is_ascii_digit() {
            let mut is_float = false;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1; col += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                is_float = true;
                i += 1; col += 1;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1; col += 1;
                }
            }
            let num_end = i;
            let suffix = if i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                let s0 = i;
                while i < bytes.len() && bytes[i].is_ascii_alphanumeric() { i += 1; col += 1; }
                Some(src[s0..i].to_string())
            } else {
                None
            };
            let clean = src[start..num_end].replace('_', "");
            let span = Span { start, end: i, line, col: start_col };
            if is_float || matches!(suffix.as_deref(), Some("f32" | "f64")) {
                match clean.parse::<f64>() {
                    Ok(v) => out.push(Token { kind: Tok::Float(v, suffix), span }),
                    Err(_) => diags.push(Diagnostic::new("E_LEX", format!("invalid float `{}`", clean), span, None)),
                }
            } else {
                match clean.parse::<i64>() {
                    Ok(v) => out.push(Token { kind: Tok::Int(v, suffix), span }),
                    Err(_) => diags.push(Diagnostic::new("E_LEX", format!("invalid int `{}`", clean), span, None)),
                }
            }
            continue;
        }
        let next = if i + 1 < bytes.len() { bytes[i + 1] } else { 0 };
        let (tok, len) = match (b, next) {
            (b':', b':') => (Tok::ColonColon, 2),
            (b'-', b'>') => (Tok::Arrow, 2),
            (b'.', b'.') => (Tok::DotDot, 2),
            (b'=', b'=') => (Tok::EqEq, 2),
            (b'!', b'=') => (Tok::Ne, 2),
            (b'<', b'=') => (Tok::Le, 2),
            (b'>', b'=') => (Tok::Ge, 2),
            (b'&', b'&') => (Tok::AndAnd, 2),
            (b'|', b'|') => (Tok::OrOr, 2),
            (b'+', b'=') => (Tok::PlusEq, 2),
            (b'-', b'=') => (Tok::MinusEq, 2),
            (b'*', b'=') => (Tok::StarEq, 2),
            (b'<', b'<') => (Tok::Shl, 2),
            (b'>', b'>') => (Tok::Shr, 2),
            (b'(', _) => (Tok::LParen, 1),
            (b')', _) => (Tok::RParen, 1),
            (b'{', _) => (Tok::LBrace, 1),
            (b'}', _) => (Tok::RBrace, 1),
            (b'[', _) => (Tok::LBracket, 1),
            (b']', _) => (Tok::RBracket, 1),
            (b'<', _) => (Tok::LAngle, 1),
            (b'>', _) => (Tok::RAngle, 1),
            (b'+', _) => (Tok::Plus, 1),
            (b'-', _) => (Tok::Minus, 1),
            (b'*', _) => (Tok::Star, 1),
            (b'/', _) => (Tok::Slash, 1),
            (b'%', _) => (Tok::Percent, 1),
            (b'!', _) => (Tok::Bang, 1),
            (b'&', _) => (Tok::Amp, 1),
            (b'|', _) => (Tok::Pipe, 1),
            (b'^', _) => (Tok::Caret, 1),
            (b'=', _) => (Tok::Eq, 1),
            (b',', _) => (Tok::Comma, 1),
            (b';', _) => (Tok::Semi, 1),
            (b':', _) => (Tok::Colon, 1),
            (b'.', _) => (Tok::Dot, 1),
            (b'@', _) => (Tok::At, 1),
            _ => {
                diags.push(Diagnostic::new(
                    "E_LEX",
                    format!("unexpected character `{}`", b as char),
                    Span { start, end: i + 1, line, col: start_col },
                    None,
                ));
                i += 1; col += 1;
                continue;
            }
        };
        i += len; col += len as u32;
        out.push(Token { kind: tok, span: Span { start, end: i, line, col: start_col } });
    }
    out.push(Token { kind: Tok::Eof, span: Span { start: i, end: i, line, col } });
    if diags.is_empty() { Ok(out) } else { Err(diags) }
}

pub fn parse_v2_module(src: &str) -> Result<V2Module, Vec<Diagnostic>> {
    let tokens = lex_v2(src)?;
    let mut p = Parser { tokens, pos: 0, diags: Vec::new() };
    let m = p.parse_module();
    if p.diags.is_empty() { Ok(m) } else { Err(p.diags) }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    diags: Vec<Diagnostic>,
}

impl Parser {
    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or_else(|| self.tokens.last().unwrap())
    }
    fn peek_at(&self, off: usize) -> &Token {
        self.tokens.get(self.pos + off).unwrap_or_else(|| self.tokens.last().unwrap())
    }
    fn span(&self) -> Span { self.peek().span }
    fn bump(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos + 1 < self.tokens.len() { self.pos += 1; }
        t
    }
    fn is_kw(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, Tok::Ident(s) if s == kw)
    }
    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) { self.bump(); true } else { false }
    }
    fn expect_kw(&mut self, kw: &str) {
        if !self.eat_kw(kw) {
            let sp = self.span();
            self.diags.push(Diagnostic::new("E_PARSE", format!("expected keyword `{}`", kw), sp, None));
        }
    }
    fn eat(&mut self, tok: &Tok) -> bool {
        if &self.peek().kind == tok { self.bump(); true } else { false }
    }
    fn expect(&mut self, tok: &Tok) {
        if !self.eat(tok) {
            let sp = self.span();
            self.diags.push(Diagnostic::new("E_PARSE", format!("expected `{:?}`, found `{:?}`", tok, self.peek().kind), sp, None));
        }
    }
    fn expect_ident(&mut self) -> (String, Span) {
        let sp = self.span();
        match self.bump().kind {
            Tok::Ident(s) => (s, sp),
            other => {
                self.diags.push(Diagnostic::new("E_PARSE", format!("expected identifier, found `{:?}`", other), sp, None));
                ("_err".into(), sp)
            }
        }
    }

    fn parse_module(&mut self) -> V2Module {
        let start = self.span();
        let mut module_path = vec!["main".to_string()];
        if self.eat_kw("module") {
            module_path.clear();
            let (first, _) = self.expect_ident();
            module_path.push(first);
            while self.eat(&Tok::ColonColon) {
                let (seg, _) = self.expect_ident();
                module_path.push(seg);
            }
            self.expect(&Tok::Semi);
        }
        let package_name = module_path.first().cloned().unwrap_or_else(|| "main".into());
        let mut items = Vec::new();
        while !matches!(self.peek().kind, Tok::Eof) {
            let before = self.pos;
            if let Some(it) = self.parse_item() {
                items.push(it);
            }
            if self.pos == before {
                self.bump();
            }
        }
        V2Module { package_name, module_path, items, span: start }
    }

    fn parse_item(&mut self) -> Option<V2Item> {
        let mut is_external = false;
        let mut shader_wg: Option<u32> = None;
        while self.eat(&Tok::At) {
            let (attr_name, _) = self.expect_ident();
            if attr_name == "external" || attr_name == "external_trait" || attr_name == "external_type" {
                is_external = true;
            } else if attr_name == "shader" {
                let mut wg = 64u32;
                if self.eat(&Tok::LParen) {
                    if self.eat_kw("workgroup") {
                        self.expect(&Tok::Eq);
                        if let Tok::Int(v, _) = self.bump().kind { wg = v as u32; }
                    }
                    self.expect(&Tok::RParen);
                }
                shader_wg = Some(wg);
            } else if self.eat(&Tok::LParen) {
                while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) { self.bump(); }
                self.expect(&Tok::RParen);
            }
        }
        let _ = self.eat_kw("pub");
        if self.is_kw("struct") {
            Some(V2Item::Struct(self.parse_struct(is_external)))
        } else if self.is_kw("enum") {
            Some(V2Item::Enum(self.parse_enum(is_external)))
        } else if self.is_kw("trait") {
            Some(V2Item::Trait(self.parse_trait(is_external)))
        } else if self.is_kw("impl") {
            Some(V2Item::Impl(self.parse_impl()))
        } else if self.is_kw("fn") {
            Some(V2Item::Fn(self.parse_fn(shader_wg)))
        } else {
            let sp = self.span();
            self.diags.push(Diagnostic::new("E_PARSE", format!("unexpected token `{:?}` at item level", self.peek().kind), sp, None));
            None
        }
    }

    fn parse_type_params(&mut self) -> Vec<TypeParam> {
        let mut params = Vec::new();
        if !self.eat(&Tok::LAngle) { return params; }
        while !matches!(self.peek().kind, Tok::RAngle | Tok::Eof) {
            let (name, span) = self.expect_ident();
            let mut bounds = Vec::new();
            if self.eat(&Tok::Colon) {
                bounds = self.parse_bounds();
            }
            params.push(TypeParam { name, bounds, span });
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(&Tok::RAngle);
        params
    }

    fn parse_bounds(&mut self) -> Vec<TraitBound> {
        let mut bounds = Vec::new();
        loop {
            let (trait_name, span) = self.expect_ident();
            bounds.push(TraitBound { trait_name, span });
            if !self.eat(&Tok::Plus) { break; }
        }
        bounds
    }

    fn parse_where_clause(&mut self) -> Vec<WherePredicate> {
        let mut preds = Vec::new();
        if !self.eat_kw("where") { return preds; }
        while !matches!(self.peek().kind, Tok::LBrace | Tok::Semi | Tok::Eof) {
            let (target, span) = self.expect_ident();
            self.expect(&Tok::Colon);
            let bounds = self.parse_bounds();
            preds.push(WherePredicate { target, bounds, span });
            if !self.eat(&Tok::Comma) { break; }
        }
        preds
    }

    fn parse_type_expr(&mut self) -> V2TypeExpr {
        let (name, span) = self.expect_ident();
        let mut args = Vec::new();
        if self.eat(&Tok::LAngle) {
            while !matches!(self.peek().kind, Tok::RAngle | Tok::Shr | Tok::Eof) {
                args.push(self.parse_type_expr());
                if !self.eat(&Tok::Comma) { break; }
            }
            self.expect_rangle_in_type();
        }
        let mut ty = V2TypeExpr::Named { name, args, span };
        while self.eat(&Tok::ColonColon) {
            let (assoc_name, asp) = self.expect_ident();
            ty = V2TypeExpr::Assoc { base: Box::new(ty), assoc_name, span: asp };
        }
        ty
    }

    fn expect_rangle_in_type(&mut self) {
        if self.eat(&Tok::RAngle) {
            return;
        }
        if matches!(self.peek().kind, Tok::Shr) {
            let sp = self.peek().span;
            self.tokens[self.pos] = Token { kind: Tok::RAngle, span: sp };
            return;
        }
        let sp = self.span();
        self.diags.push(Diagnostic::new("E_PARSE", "expected `>` closing generic arguments", sp, None));
    }

    fn parse_struct(&mut self, is_external: bool) -> V2StructDef {
        let span = self.span();
        self.expect_kw("struct");
        let (name, _) = self.expect_ident();
        let type_params = self.parse_type_params();
        let where_preds = self.parse_where_clause();
        self.expect(&Tok::LBrace);
        let mut fields = Vec::new();
        while !matches!(self.peek().kind, Tok::RBrace | Tok::Eof) {
            let _ = self.eat_kw("pub");
            let (fname, fspan) = self.expect_ident();
            self.expect(&Tok::Colon);
            let fty = self.parse_type_expr();
            fields.push((fname, fty, fspan));
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(&Tok::RBrace);
        V2StructDef { is_external, name, type_params, where_preds, fields, span }
    }

    fn parse_enum(&mut self, is_external: bool) -> V2EnumDef {
        let span = self.span();
        self.expect_kw("enum");
        let (name, _) = self.expect_ident();
        let type_params = self.parse_type_params();
        self.expect(&Tok::LBrace);
        let mut variants = Vec::new();
        while !matches!(self.peek().kind, Tok::RBrace | Tok::Eof) {
            let (vname, vspan) = self.expect_ident();
            let mut payload = Vec::new();
            if self.eat(&Tok::LParen) {
                while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) {
                    payload.push(self.parse_type_expr());
                    if !self.eat(&Tok::Comma) { break; }
                }
                self.expect(&Tok::RParen);
            }
            variants.push((vname, payload, vspan));
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(&Tok::RBrace);
        V2EnumDef { is_external, name, type_params, variants, span }
    }

    fn parse_trait(&mut self, is_external: bool) -> V2TraitDef {
        let span = self.span();
        self.expect_kw("trait");
        let (name, _) = self.expect_ident();
        let supertraits = if self.eat(&Tok::Colon) { self.parse_bounds() } else { Vec::new() };
        self.expect(&Tok::LBrace);
        let mut assoc_types = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.peek().kind, Tok::RBrace | Tok::Eof) {
            if self.eat_kw("type") {
                let (aname, aspan) = self.expect_ident();
                let bounds = if self.eat(&Tok::Colon) { self.parse_bounds() } else { Vec::new() };
                self.expect(&Tok::Semi);
                assoc_types.push(TraitAssocDecl { name: aname, bounds, span: aspan });
            } else if self.eat_kw("fn") {
                let mspan = self.span();
                let (mname, _) = self.expect_ident();
                let params = self.parse_params();
                let ret = if self.eat(&Tok::Arrow) {
                    self.parse_type_expr()
                } else {
                    V2TypeExpr::Named { name: "void".into(), args: vec![], span: mspan }
                };
                let effect = self.parse_effect();
                self.expect(&Tok::Semi);
                methods.push(TraitMethodSig { name: mname, params, ret, effect, span: mspan });
            } else {
                let sp = self.span();
                self.diags.push(Diagnostic::new("E_PARSE", "expected `type` or `fn` inside trait block", sp, None));
                self.bump();
            }
        }
        self.expect(&Tok::RBrace);
        V2TraitDef { is_external, name, supertraits, assoc_types, methods, span }
    }

    fn parse_impl(&mut self) -> V2ImplDef {
        let span = self.span();
        self.expect_kw("impl");
        let type_params = self.parse_type_params();
        let first_ty = self.parse_type_expr();
        let (trait_name, target_ty) = if self.eat_kw("for") {
            let tname = match first_ty {
                V2TypeExpr::Named { name, .. } => name,
                _ => {
                    self.diags.push(Diagnostic::new("E_PARSE", "expected trait name before `for`", span, None));
                    "_err".into()
                }
            };
            (Some(tname), self.parse_type_expr())
        } else {
            (None, first_ty)
        };
        let where_preds = self.parse_where_clause();
        self.expect(&Tok::LBrace);
        let mut assoc_bindings = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.peek().kind, Tok::RBrace | Tok::Eof) {
            if self.eat_kw("type") {
                let (aname, aspan) = self.expect_ident();
                self.expect(&Tok::Eq);
                let aty = self.parse_type_expr();
                self.expect(&Tok::Semi);
                assoc_bindings.push((aname, aty, aspan));
            } else if self.is_kw("fn") {
                methods.push(self.parse_fn(None));
            } else {
                let sp = self.span();
                self.diags.push(Diagnostic::new("E_PARSE", "expected `type` or `fn` inside impl block", sp, None));
                self.bump();
            }
        }
        self.expect(&Tok::RBrace);
        V2ImplDef { type_params, trait_name, target_ty, where_preds, assoc_bindings, methods, span }
    }

    fn parse_params(&mut self) -> Vec<V2Param> {
        self.expect(&Tok::LParen);
        let mut params = Vec::new();
        while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) {
            let pspan = self.span();
            let is_inout = self.eat_kw("inout");
            let is_mut = self.eat_kw("mut");
            let (name, _) = self.expect_ident();
            let ty = if name == "self" && !matches!(self.peek().kind, Tok::Colon) {
                V2TypeExpr::Named { name: "Self".into(), args: vec![], span: pspan }
            } else {
                self.expect(&Tok::Colon);
                self.parse_type_expr()
            };
            params.push(V2Param { name, is_inout, is_mut, ty, span: pspan });
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(&Tok::RParen);
        params
    }

    fn parse_effect(&mut self) -> EffectKind {
        if self.eat_kw("effect") {
            self.expect(&Tok::LParen);
            let (e, _) = self.expect_ident();
            self.expect(&Tok::RParen);
            if e == "io" { EffectKind::Io } else { EffectKind::Pure }
        } else {
            EffectKind::Pure
        }
    }

    fn parse_fn(&mut self, is_shader: Option<u32>) -> V2FnDef {
        let span = self.span();
        self.expect_kw("fn");
        let (name, _) = self.expect_ident();
        let type_params = self.parse_type_params();
        let params = self.parse_params();
        let ret = if self.eat(&Tok::Arrow) {
            self.parse_type_expr()
        } else {
            V2TypeExpr::Named { name: "void".into(), args: vec![], span }
        };
        let effect = self.parse_effect();
        let where_preds = self.parse_where_clause();
        let body = self.parse_block();
        V2FnDef { is_shader, name, type_params, params, ret, effect, where_preds, body, span }
    }

    fn parse_block(&mut self) -> Vec<V2Stmt> {
        self.expect(&Tok::LBrace);
        let mut stmts = Vec::new();
        while !matches!(self.peek().kind, Tok::RBrace | Tok::Eof) {
            let before = self.pos;
            stmts.push(self.parse_stmt());
            if self.pos == before { self.bump(); }
        }
        self.expect(&Tok::RBrace);
        stmts
    }

    fn parse_stmt(&mut self) -> V2Stmt {
        let span = self.span();
        if self.eat_kw("let") {
            let is_mut = self.eat_kw("mut");
            let (name, _) = self.expect_ident();
            let ty = if self.eat(&Tok::Colon) { Some(self.parse_type_expr()) } else { None };
            self.expect(&Tok::Eq);
            let value = self.parse_expr();
            self.expect(&Tok::Semi);
            return V2Stmt::Let { name, is_mut, ty, value, span };
        }
        if self.eat_kw("return") {
            let value = if self.eat(&Tok::Semi) {
                None
            } else {
                let e = self.parse_expr();
                self.expect(&Tok::Semi);
                Some(e)
            };
            return V2Stmt::Return { value, span };
        }
        if self.eat_kw("if") {
            let cond = self.parse_expr();
            let then_body = self.parse_block();
            let else_body = if self.eat_kw("else") {
                if self.is_kw("if") { vec![self.parse_stmt()] } else { self.parse_block() }
            } else {
                Vec::new()
            };
            return V2Stmt::If { cond, then_body, else_body, span };
        }
        if self.eat_kw("for") {
            let (var, _) = self.expect_ident();
            self.expect_kw("in");
            let start = self.parse_expr();
            self.expect(&Tok::DotDot);
            let end = self.parse_expr();
            let body = self.parse_block();
            return V2Stmt::ForRange { var, start, end, body, span };
        }
        if self.eat_kw("while") {
            let cond = self.parse_expr();
            let body = self.parse_block();
            return V2Stmt::While { cond, body, span };
        }
        if self.eat_kw("lease") {
            self.expect(&Tok::LParen);
            let mut targets = Vec::new();
            while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) {
                let (t, _) = self.expect_ident();
                targets.push(t);
                if !self.eat(&Tok::Comma) { break; }
            }
            self.expect(&Tok::RParen);
            let body = self.parse_block();
            return V2Stmt::Lease { targets, body, span };
        }
        let expr = self.parse_expr();
        let assign_op = match self.peek().kind {
            Tok::Eq => Some(V2AssignOp::Assign),
            Tok::PlusEq => Some(V2AssignOp::AddAssign),
            Tok::MinusEq => Some(V2AssignOp::SubAssign),
            Tok::StarEq => Some(V2AssignOp::MulAssign),
            _ => None,
        };
        if let Some(op) = assign_op {
            self.bump();
            let value = self.parse_expr();
            self.expect(&Tok::Semi);
            V2Stmt::Assign { target: expr, op, value, span }
        } else {
            self.expect(&Tok::Semi);
            V2Stmt::ExprStmt { expr, span }
        }
    }

    fn parse_expr(&mut self) -> V2Expr { self.parse_or() }

    fn parse_or(&mut self) -> V2Expr {
        let mut lhs = self.parse_and();
        while self.eat(&Tok::OrOr) {
            let rhs = self.parse_and();
            let sp = lhs.span;
            lhs = V2Expr { kind: V2ExprKind::Binary { op: BinOp::Or, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span: sp };
        }
        lhs
    }

    fn parse_and(&mut self) -> V2Expr {
        let mut lhs = self.parse_cmp();
        while self.eat(&Tok::AndAnd) {
            let rhs = self.parse_cmp();
            let sp = lhs.span;
            lhs = V2Expr { kind: V2ExprKind::Binary { op: BinOp::And, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span: sp };
        }
        lhs
    }

    fn parse_cmp(&mut self) -> V2Expr {
        let mut lhs = self.parse_add();
        loop {
            let op = match self.peek().kind {
                Tok::EqEq => BinOp::Eq, Tok::Ne => BinOp::Ne,
                Tok::LAngle => BinOp::Lt, Tok::Le => BinOp::Le,
                Tok::RAngle => BinOp::Gt, Tok::Ge => BinOp::Ge,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add();
            let sp = lhs.span;
            lhs = V2Expr { kind: V2ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span: sp };
        }
        lhs
    }

    fn parse_add(&mut self) -> V2Expr {
        let mut lhs = self.parse_mul();
        loop {
            let op = match self.peek().kind {
                Tok::Plus => BinOp::Add, Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul();
            let sp = lhs.span;
            lhs = V2Expr { kind: V2ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span: sp };
        }
        lhs
    }

    fn parse_mul(&mut self) -> V2Expr {
        let mut lhs = self.parse_unary();
        loop {
            let op = match self.peek().kind {
                Tok::Star => BinOp::Mul, Tok::Slash => BinOp::Div, Tok::Percent => BinOp::Rem,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_unary();
            let sp = lhs.span;
            lhs = V2Expr { kind: V2ExprKind::Binary { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, span: sp };
        }
        lhs
    }

    fn parse_unary(&mut self) -> V2Expr {
        let sp = self.span();
        if self.eat(&Tok::Minus) {
            let e = self.parse_unary();
            return V2Expr { kind: V2ExprKind::Unary { op: UnaryOp::Neg, expr: Box::new(e) }, span: sp };
        }
        if self.eat(&Tok::Bang) {
            let e = self.parse_unary();
            return V2Expr { kind: V2ExprKind::Unary { op: UnaryOp::Not, expr: Box::new(e) }, span: sp };
        }
        self.parse_postfix()
    }

    fn parse_arg_list(&mut self) -> Vec<V2Expr> {
        self.expect(&Tok::LParen);
        let mut args = Vec::new();
        while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) {
            args.push(self.parse_expr());
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(&Tok::RParen);
        args
    }

    fn parse_turbofish_args(&mut self) -> Vec<V2TypeExpr> {
        let mut targs = Vec::new();
        self.expect(&Tok::LAngle);
        while !matches!(self.peek().kind, Tok::RAngle | Tok::Shr | Tok::Eof) {
            targs.push(self.parse_type_expr());
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect_rangle_in_type();
        targs
    }

    fn parse_postfix(&mut self) -> V2Expr {
        let mut expr = self.parse_primary();
        loop {
            if self.eat(&Tok::Dot) {
                let (field, sp) = self.expect_ident();
                let mut targs = Vec::new();
                if matches!(self.peek().kind, Tok::ColonColon) && matches!(self.peek_at(1).kind, Tok::LAngle) {
                    self.bump();
                    targs = self.parse_turbofish_args();
                }
                if matches!(self.peek().kind, Tok::LParen) {
                    let args = self.parse_arg_list();
                    expr = V2Expr {
                        kind: V2ExprKind::MethodCall { receiver: Box::new(expr), method: field, type_args: targs, args },
                        span: sp,
                    };
                } else {
                    expr = V2Expr { kind: V2ExprKind::Field { base: Box::new(expr), field }, span: sp };
                }
            } else if self.eat(&Tok::LBracket) {
                let sp = expr.span;
                let index = self.parse_expr();
                self.expect(&Tok::RBracket);
                expr = V2Expr { kind: V2ExprKind::Index { base: Box::new(expr), index: Box::new(index) }, span: sp };
            } else {
                break;
            }
        }
        expr
    }

    fn parse_primary(&mut self) -> V2Expr {
        let sp = self.span();
        match self.peek().kind.clone() {
            Tok::Int(v, sfx) => {
                self.bump();
                V2Expr { kind: V2ExprKind::IntLit { value: v, suffix: sfx }, span: sp }
            }
            Tok::Float(v, sfx) => {
                self.bump();
                V2Expr { kind: V2ExprKind::FloatLit { value: v, suffix: sfx }, span: sp }
            }
            Tok::LParen => {
                self.bump();
                let e = self.parse_expr();
                self.expect(&Tok::RParen);
                e
            }
            Tok::Ident(name) => {
                self.bump();
                if name == "true" { return V2Expr { kind: V2ExprKind::BoolLit(true), span: sp }; }
                if name == "false" { return V2Expr { kind: V2ExprKind::BoolLit(false), span: sp }; }
                let mut type_args = Vec::new();
                if matches!(self.peek().kind, Tok::ColonColon) && matches!(self.peek_at(1).kind, Tok::LAngle) {
                    self.bump();
                    type_args = self.parse_turbofish_args();
                }
                if self.eat(&Tok::ColonColon) {
                    let (member, _) = self.expect_ident();
                    let args = if matches!(self.peek().kind, Tok::LParen) {
                        self.parse_arg_list()
                    } else {
                        Vec::new()
                    };
                    if name == "Table" || name == "Pool" || member == "with_capacity" || member.chars().next().map(|c| c.is_lowercase()).unwrap_or(false) {
                        return V2Expr {
                            kind: V2ExprKind::StaticCall {
                                ty: V2TypeExpr::Named { name, args: type_args, span: sp },
                                method: member,
                                args,
                            },
                            span: sp,
                        };
                    }
                    return V2Expr {
                        kind: V2ExprKind::EnumLit { enum_name: name, type_args, variant: member, args },
                        span: sp,
                    };
                }
                if matches!(self.peek().kind, Tok::LParen) {
                    let args = self.parse_arg_list();
                    return V2Expr { kind: V2ExprKind::Call { callee: name, type_args, args }, span: sp };
                }
                if matches!(self.peek().kind, Tok::LBrace)
                    && name.chars().next().map(|c| c.is_uppercase()).unwrap_or(false)
                {
                    self.bump();
                    let mut fields = Vec::new();
                    while !matches!(self.peek().kind, Tok::RBrace | Tok::Eof) {
                        let (fname, _) = self.expect_ident();
                        self.expect(&Tok::Colon);
                        let fval = self.parse_expr();
                        fields.push((fname, fval));
                        if !self.eat(&Tok::Comma) { break; }
                    }
                    self.expect(&Tok::RBrace);
                    return V2Expr { kind: V2ExprKind::StructLit { name, type_args, fields }, span: sp };
                }
                V2Expr { kind: V2ExprKind::Ident(name), span: sp }
            }
            other => {
                self.bump();
                self.diags.push(Diagnostic::new("E_PARSE", format!("unexpected token `{:?}` in expression", other), sp, None));
                V2Expr { kind: V2ExprKind::IntLit { value: 0, suffix: None }, span: sp }
            }
        }
    }
}
