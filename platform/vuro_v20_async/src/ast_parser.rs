// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexer & Parser for Vuro v2.0 `async fn`, `await`, structured `scope` / `TaskGroup`,
//! lexical `lease`, `@shader`, and linear resource handle operations.

use vuro_v15_unified::{Diagnostic, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AsyncEffect {
    Pure = 0,
    Io = 1,
    Async = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Socket,
    Pipe,
    Timer,
    Channel,
    Handle,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AsyncModule {
    pub name: String,
    pub functions: Vec<AsyncFnDef>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AsyncFnDef {
    pub is_async: bool,
    pub is_shader: Option<u32>,
    pub name: String,
    pub params: Vec<(String, String)>,
    pub ret_ty: String,
    pub effect: AsyncEffect,
    pub body: Vec<AsyncStmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AsyncStmt {
    LetAcquire {
        var: String,
        kind: ResourceKind,
        arg: String,
        span: Span,
    },
    LetValue {
        var: String,
        expr: AsyncExpr,
        span: Span,
    },
    UseHandle {
        var: String,
        op: String,
        span: Span,
    },
    ConsumeHandle {
        var: String,
        op: String,
        span: Span,
    },
    Await {
        bind: Option<String>,
        target: AsyncExpr,
        span: Span,
    },
    Lease {
        targets: Vec<String>,
        body: Vec<AsyncStmt>,
        span: Span,
    },
    Scope {
        group_var: String,
        body: Vec<AsyncStmt>,
        span: Span,
    },
    Spawn {
        group_var: String,
        callee: String,
        args: Vec<String>,
        span: Span,
    },
    If {
        cond: String,
        then_body: Vec<AsyncStmt>,
        else_body: Vec<AsyncStmt>,
        span: Span,
    },
    While {
        cond: String,
        body: Vec<AsyncStmt>,
        span: Span,
    },
    Return {
        value: Option<AsyncExpr>,
        span: Span,
    },
    ExprStmt {
        expr: AsyncExpr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum AsyncExpr {
    IntLit(i64),
    Ident(String),
    Call { callee: String, args: Vec<String> },
    AwaitExpr { inner: Box<AsyncExpr>, span: Span },
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Int(i64),
    LParen, RParen, LBrace, RBrace,
    Eq, Comma, Semi, Colon, ColonColon, Dot, Arrow, At,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Tok,
    span: Span,
}

fn lex_async(src: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let b = src.as_bytes();
    let mut i = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;
    let mut out = Vec::new();
    let mut diags = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c == b' ' || c == b'\t' || c == b'\r' { i += 1; col += 1; continue; }
        if c == b'\n' { i += 1; line += 1; col = 1; continue; }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' { i += 1; }
            continue;
        }
        let start = i;
        let scol = col;
        if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') { i += 1; col += 1; }
            out.push(Token { kind: Tok::Ident(src[start..i].into()), span: Span { start, end: i, line, col: scol } });
            continue;
        }
        if c.is_ascii_digit() || (c == b'-' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            if c == b'-' { i += 1; col += 1; }
            while i < b.len() && b[i].is_ascii_digit() { i += 1; col += 1; }
            let v = src[start..i].parse::<i64>().unwrap_or(0);
            out.push(Token { kind: Tok::Int(v), span: Span { start, end: i, line, col: scol } });
            continue;
        }
        let nxt = if i + 1 < b.len() { b[i + 1] } else { 0 };
        let (tok, len) = match (c, nxt) {
            (b':', b':') => (Tok::ColonColon, 2),
            (b'-', b'>') => (Tok::Arrow, 2),
            (b'(', _) => (Tok::LParen, 1),
            (b')', _) => (Tok::RParen, 1),
            (b'{', _) => (Tok::LBrace, 1),
            (b'}', _) => (Tok::RBrace, 1),
            (b'=', _) => (Tok::Eq, 1),
            (b',', _) => (Tok::Comma, 1),
            (b';', _) => (Tok::Semi, 1),
            (b':', _) => (Tok::Colon, 1),
            (b'.', _) => (Tok::Dot, 1),
            (b'@', _) => (Tok::At, 1),
            _ => {
                diags.push(Diagnostic::new(
                    "E_LEX",
                    format!("unexpected character `{}` in async module", c as char),
                    Span { start, end: i + 1, line, col: scol },
                    None,
                ));
                i += 1; col += 1; continue;
            }
        };
        i += len; col += len as u32;
        out.push(Token { kind: tok, span: Span { start, end: i, line, col: scol } });
    }
    out.push(Token { kind: Tok::Eof, span: Span { start: i, end: i, line, col } });
    if diags.is_empty() { Ok(out) } else { Err(diags) }
}

pub fn parse_async_module(src: &str) -> Result<AsyncModule, Vec<Diagnostic>> {
    let tokens = lex_async(src)?;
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
    fn peek(&self) -> &Token { self.tokens.get(self.pos).unwrap_or_else(|| self.tokens.last().unwrap()) }
    fn span(&self) -> Span { self.peek().span }
    fn bump(&mut self) -> Token {
        let t = self.peek().clone();
        if self.pos + 1 < self.tokens.len() { self.pos += 1; }
        t
    }
    fn is_kw(&self, kw: &str) -> bool { matches!(&self.peek().kind, Tok::Ident(s) if s == kw) }
    fn eat_kw(&mut self, kw: &str) -> bool { if self.is_kw(kw) { self.bump(); true } else { false } }
    fn eat(&mut self, t: &Tok) -> bool { if &self.peek().kind == t { self.bump(); true } else { false } }
    fn expect(&mut self, t: &Tok) {
        if !self.eat(t) {
            let sp = self.span();
            self.diags.push(Diagnostic::new("E_PARSE", format!("expected `{:?}`, found `{:?}`", t, self.peek().kind), sp, None));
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

    fn parse_module(&mut self) -> AsyncModule {
        let mut name = "async_mod".to_string();
        if self.eat_kw("module") {
            let mut segs = vec![self.expect_ident().0];
            while self.eat(&Tok::ColonColon) { segs.push(self.expect_ident().0); }
            self.expect(&Tok::Semi);
            name = segs.join("::");
        }
        let mut functions = Vec::new();
        while !matches!(self.peek().kind, Tok::Eof) {
            let before = self.pos;
            functions.push(self.parse_fn());
            if self.pos == before { self.bump(); }
        }
        AsyncModule { name, functions }
    }

    fn parse_fn(&mut self) -> AsyncFnDef {
        let mut is_shader = None;
        while self.eat(&Tok::At) {
            let (aname, _) = self.expect_ident();
            if aname == "shader" {
                let mut wg = 64u32;
                if self.eat(&Tok::LParen) {
                    if self.eat_kw("workgroup") {
                        self.expect(&Tok::Eq);
                        if let Tok::Int(v) = self.bump().kind { wg = v as u32; }
                    }
                    self.expect(&Tok::RParen);
                }
                is_shader = Some(wg);
            }
        }
        let _ = self.eat_kw("pub");
        let span = self.span();
        let is_async = self.eat_kw("async");
        if !self.eat_kw("fn") {
            self.diags.push(Diagnostic::new("E_PARSE", "expected `fn`", span, None));
        }
        let (name, _) = self.expect_ident();
        self.expect(&Tok::LParen);
        let mut params = Vec::new();
        while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) {
            let _ = self.eat_kw("inout") || self.eat_kw("mut");
            let (pname, _) = self.expect_ident();
            self.expect(&Tok::Colon);
            let (pty, _) = self.expect_ident();
            params.push((pname, pty));
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(&Tok::RParen);
        let ret_ty = if self.eat(&Tok::Arrow) { self.expect_ident().0 } else { "void".into() };
        let mut effect = if is_async { AsyncEffect::Async } else { AsyncEffect::Pure };
        if self.eat_kw("effect") {
            self.expect(&Tok::LParen);
            let (e, _) = self.expect_ident();
            self.expect(&Tok::RParen);
            effect = match e.as_str() {
                "async" => AsyncEffect::Async,
                "io" => AsyncEffect::Io,
                _ => AsyncEffect::Pure,
            };
        }
        let body = self.parse_block();
        AsyncFnDef { is_async, is_shader, name, params, ret_ty, effect, body, span }
    }

    fn parse_block(&mut self) -> Vec<AsyncStmt> {
        self.expect(&Tok::LBrace);
        let mut out = Vec::new();
        while !matches!(self.peek().kind, Tok::RBrace | Tok::Eof) {
            let before = self.pos;
            out.push(self.parse_stmt());
            if self.pos == before { self.bump(); }
        }
        self.expect(&Tok::RBrace);
        out
    }

    fn parse_call_args_str(&mut self) -> Vec<String> {
        self.expect(&Tok::LParen);
        let mut args = Vec::new();
        while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) {
            match self.bump().kind {
                Tok::Ident(s) => args.push(s),
                Tok::Int(v) => args.push(v.to_string()),
                _ => {}
            }
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(&Tok::RParen);
        args
    }

    fn parse_expr(&mut self) -> AsyncExpr {
        let sp = self.span();
        if self.eat_kw("await") {
            let inner = self.parse_expr();
            return AsyncExpr::AwaitExpr { inner: Box::new(inner), span: sp };
        }
        let mut expr = match self.peek().kind.clone() {
            Tok::Int(v) => { self.bump(); AsyncExpr::IntLit(v) }
            Tok::Ident(s) => {
                self.bump();
                if matches!(self.peek().kind, Tok::LParen) {
                    let args = self.parse_call_args_str();
                    AsyncExpr::Call { callee: s, args }
                } else {
                    AsyncExpr::Ident(s)
                }
            }
            _ => { self.bump(); AsyncExpr::IntLit(0) }
        };
        while self.eat(&Tok::Dot) {
            let (m, msp) = self.expect_ident();
            if m == "await" {
                expr = AsyncExpr::AwaitExpr { inner: Box::new(expr), span: msp };
            } else if matches!(self.peek().kind, Tok::LParen) {
                let mut args = vec![expr_ident_hint(&expr)];
                args.extend(self.parse_call_args_str());
                expr = AsyncExpr::Call { callee: m, args };
            }
        }
        expr
    }

    fn parse_stmt(&mut self) -> AsyncStmt {
        let sp = self.span();
        if self.eat_kw("let") {
            let _ = self.eat_kw("mut");
            let (var, _) = self.expect_ident();
            if self.eat(&Tok::Colon) { let _ = self.expect_ident(); }
            self.expect(&Tok::Eq);
            let expr = self.parse_expr();
            self.expect(&Tok::Semi);
            return match expr {
                AsyncExpr::AwaitExpr { inner, span } => AsyncStmt::Await { bind: Some(var), target: *inner, span },
                AsyncExpr::Call { callee, args } if acquire_kind(&callee).is_some() => AsyncStmt::LetAcquire {
                    var,
                    kind: acquire_kind(&callee).unwrap(),
                    arg: args.first().cloned().unwrap_or_default(),
                    span: sp,
                },
                other => AsyncStmt::LetValue { var, expr: other, span: sp },
            };
        }
        if self.eat_kw("await") {
            let target = self.parse_expr();
            self.expect(&Tok::Semi);
            return AsyncStmt::Await { bind: None, target, span: sp };
        }
        if self.eat_kw("lease") {
            self.expect(&Tok::LParen);
            let mut targets = Vec::new();
            while !matches!(self.peek().kind, Tok::RParen | Tok::Eof) {
                targets.push(self.expect_ident().0);
                if !self.eat(&Tok::Comma) { break; }
            }
            self.expect(&Tok::RParen);
            let body = self.parse_block();
            return AsyncStmt::Lease { targets, body, span: sp };
        }
        if self.eat_kw("scope") {
            let group_var = if self.eat(&Tok::LParen) {
                let g = self.expect_ident().0;
                self.expect(&Tok::RParen);
                g
            } else {
                "group".into()
            };
            let body = self.parse_block();
            return AsyncStmt::Scope { group_var, body, span: sp };
        }
        if self.eat_kw("if") {
            let cond = match self.bump().kind { Tok::Ident(s) => s, Tok::Int(v) => v.to_string(), _ => "cond".into() };
            let then_body = self.parse_block();
            let else_body = if self.eat_kw("else") { self.parse_block() } else { Vec::new() };
            return AsyncStmt::If { cond, then_body, else_body, span: sp };
        }
        if self.eat_kw("while") {
            let cond = match self.bump().kind { Tok::Ident(s) => s, Tok::Int(v) => v.to_string(), _ => "cond".into() };
            let body = self.parse_block();
            return AsyncStmt::While { cond, body, span: sp };
        }
        if self.eat_kw("return") {
            let value = if self.eat(&Tok::Semi) { None } else { let e = self.parse_expr(); self.expect(&Tok::Semi); Some(e) };
            return AsyncStmt::Return { value, span: sp };
        }
        let expr = self.parse_expr();
        self.expect(&Tok::Semi);
        match expr {
            AsyncExpr::AwaitExpr { inner, span } => AsyncStmt::Await { bind: None, target: *inner, span },
            AsyncExpr::Call { ref callee, ref args } if callee == "spawn" && args.len() >= 2 => AsyncStmt::Spawn {
                group_var: args[0].clone(),
                callee: args[1].clone(),
                args: args[2..].to_vec(),
                span: sp,
            },
            AsyncExpr::Call { ref callee, ref args } if is_consume_op(callee) && !args.is_empty() => {
                AsyncStmt::ConsumeHandle { var: args[0].clone(), op: callee.clone(), span: sp }
            }
            AsyncExpr::Call { ref callee, ref args } if is_use_op(callee) && !args.is_empty() => {
                AsyncStmt::UseHandle { var: args[0].clone(), op: callee.clone(), span: sp }
            }
            other => AsyncStmt::ExprStmt { expr: other, span: sp },
        }
    }
}

fn expr_ident_hint(e: &AsyncExpr) -> String {
    match e {
        AsyncExpr::Ident(s) => s.clone(),
        AsyncExpr::IntLit(v) => v.to_string(),
        AsyncExpr::Call { callee, .. } => callee.clone(),
        AsyncExpr::AwaitExpr { inner, .. } => expr_ident_hint(inner),
    }
}

fn acquire_kind(callee: &str) -> Option<ResourceKind> {
    match callee {
        "tcp_connect" | "tcp_accept" | "tcp_open" => Some(ResourceKind::Socket),
        "pipe_open" => Some(ResourceKind::Pipe),
        "timer_arm" | "timer_open" => Some(ResourceKind::Timer),
        "channel_open" => Some(ResourceKind::Channel),
        "handle_open" | "pool_alloc" => Some(ResourceKind::Handle),
        _ => None,
    }
}

fn is_consume_op(callee: &str) -> bool {
    matches!(callee, "sock_close" | "tcp_close" | "pipe_close" | "timer_cancel" | "channel_close" | "handle_close" | "close")
}

fn is_use_op(callee: &str) -> bool {
    matches!(callee, "sock_send" | "sock_recv" | "pipe_read" | "pipe_write" | "handle_use" | "send" | "recv")
}
