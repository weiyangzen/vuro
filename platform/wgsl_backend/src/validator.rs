// SPDX-License-Identifier: Apache-2.0
//! Strict WebGPU WGSL Syntax, Binding & Uniform-Barrier Verifier +
//! Deterministic Lock-Step CPU WGSL Workgroup Simulator (Ring-0, wasm32-portable).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use vuro_v15_unified::ReduceOp;

use crate::emit_wgsl::{WgslAccess, WgslArtifact, WgslScalarTy, MAX_WGSL_WORKGROUP_SIZE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationError {
    LexError { line: u32, col: u32, msg: String },
    UnbalancedDelimiter { line: u32, col: u32, msg: String },
    IllegalKeywordOrIdent { line: u32, col: u32, token: String },
    ParseError { line: u32, col: u32, msg: String },
    DuplicateBinding { group: u32, binding: u32, var_name: String },
    InvalidWorkgroupSize { fn_name: String, x: u32, y: u32, z: u32 },
    MissingComputeEntryPoint,
    ComputeEntryHasReturnType { fn_name: String },
    NonHostShareableType { struct_name: String, field: String, ty: String },
    NonUniformBarrier { fn_name: String, line: u32, col: u32, reason: String },
    ArtifactMismatch { detail: String },
}
impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{self:?}") }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    pub entry_points: Vec<(String, [u32; 3])>,
    pub bindings: Vec<(u32, u32, String, WgslAccess)>,
    pub workgroup_vars: Vec<(String, String, u32)>,
    pub barrier_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WgslBufferData { F32(Vec<f32>), I32(Vec<i32>), U32(Vec<u32>), UniformBytes(Vec<u8>) }

#[derive(Debug, Clone, PartialEq)]
pub enum SimValue {
    F32(f32), I32(i32), U32(u32), Bool(bool), Vec3U32([u32; 3]),
    Struct { name: String, fields: Vec<(String, SimValue)> }, Void,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WgslSimResult {
    pub bindings: BTreeMap<u32, WgslBufferData>,
    pub total_invocations: u64, pub barriers_executed: u64, pub steps_executed: u64,
}

#[derive(Debug, Clone, PartialEq)]
enum TokKind {
    Ident(String), IntI32(i32), IntU32(u32), FloatF32(f32), AbstractInt(i64),
    At, LParen, RParen, LBrace, RBrace, LBracket, RBracket, Semi, Comma, Colon, Dot, Arrow,
    Plus, Minus, Star, Slash, Percent, Eq, EqEq, Ne, Lt, Le, Gt, Ge,
    AndAnd, OrOr, Bang, Tilde, Amp, Pipe, Caret, Shl, Shr,
    PlusEq, MinusEq, StarEq, SlashEq, PercentEq, Eof,
}
#[derive(Debug, Clone)]
struct Tok { kind: TokKind, line: u32, col: u32 }

const ILLEGAL_WGSL_TOKENS: &[&str] = &[
    "f64", "i64", "u64", "double", "null", "nullptr", "goto", "sizeof", "class", "malloc", "free", "extern",
];

fn tokenize_wgsl(src: &str) -> Result<Vec<Tok>, Vec<ValidationError>> {
    let (bytes, len) = (src.as_bytes(), src.len());
    let (mut i, mut line, mut col) = (0usize, 1u32, 1u32);
    let (mut toks, mut errs, mut stack) = (Vec::new(), Vec::new(), Vec::new());
    while i < len {
        let b = bytes[i];
        if matches!(b, b' ' | b'\t' | b'\r') { i += 1; col += 1; continue; }
        if b == b'\n' { i += 1; line += 1; col = 1; continue; }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' { while i < len && bytes[i] != b'\n' { i += 1; } continue; }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2; col += 2; let mut d = 1usize;
            while i < len && d > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' { d += 1; i += 2; col += 2; }
                else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' { d -= 1; i += 2; col += 2; }
                else if bytes[i] == b'\n' { i += 1; line += 1; col = 1; } else { i += 1; col += 1; }
            }
            if d > 0 { errs.push(ValidationError::LexError { line, col, msg: "unterminated comment".into() }); }
            continue;
        }
        let (sl, sc) = (line, col);
        if b.is_ascii_alphabetic() || b == b'_' {
            let st = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; col += 1; }
            let id = &src[st..i];
            if id.starts_with("__") || ILLEGAL_WGSL_TOKENS.contains(&id) {
                errs.push(ValidationError::IllegalKeywordOrIdent { line: sl, col: sc, token: id.into() });
            }
            toks.push(Tok { kind: TokKind::Ident(id.into()), line: sl, col: sc });
            continue;
        }
        if b.is_ascii_digit() {
            let st = i;
            let hex = b == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X');
            if hex { i += 2; col += 2; while i < len && bytes[i].is_ascii_hexdigit() { i += 1; col += 1; } }
            else { while i < len && bytes[i].is_ascii_digit() { i += 1; col += 1; } }
            let mut is_f = false;
            if !hex && i < len && bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit() {
                is_f = true; i += 1; col += 1; while i < len && bytes[i].is_ascii_digit() { i += 1; col += 1; }
            }
            if !hex && i < len && matches!(bytes[i], b'e' | b'E') {
                is_f = true; i += 1; col += 1;
                if i < len && matches!(bytes[i], b'+' | b'-') { i += 1; col += 1; }
                while i < len && bytes[i].is_ascii_digit() { i += 1; col += 1; }
            }
            let end = i;
            let suf = if i < len && matches!(bytes[i], b'f' | b'i' | b'u' | b'h') { let c = bytes[i] as char; i += 1; col += 1; Some(c) } else { None };
            let raw = &src[st..end];
            let tk = match suf {
                Some('f') => raw.parse::<f32>().map(TokKind::FloatF32).ok(),
                Some('u') => (if hex { u32::from_str_radix(&raw[2..], 16) } else { raw.parse::<u32>() }).map(TokKind::IntU32).ok(),
                Some('i') => (if hex { i32::from_str_radix(&raw[2..], 16) } else { raw.parse::<i32>() }).map(TokKind::IntI32).ok(),
                None if is_f => raw.parse::<f32>().map(TokKind::FloatF32).ok(),
                _ => (if hex { i64::from_str_radix(&raw[2..], 16) } else { raw.parse::<i64>() }).map(TokKind::AbstractInt).ok(),
            };
            if let Some(kind) = tk { toks.push(Tok { kind, line: sl, col: sc }); }
            else { errs.push(ValidationError::LexError { line: sl, col: sc, msg: format!("bad literal `{raw}`") }); }
            continue;
        }
        let two = if i + 1 < len { match (b, bytes[i + 1]) {
            (b'-', b'>') => Some(TokKind::Arrow), (b'=', b'=') => Some(TokKind::EqEq), (b'!', b'=') => Some(TokKind::Ne),
            (b'<', b'=') => Some(TokKind::Le), (b'>', b'=') => Some(TokKind::Ge), (b'&', b'&') => Some(TokKind::AndAnd),
            (b'|', b'|') => Some(TokKind::OrOr), (b'<', b'<') => Some(TokKind::Shl), (b'>', b'>') => Some(TokKind::Shr),
            (b'+', b'=') => Some(TokKind::PlusEq), (b'-', b'=') => Some(TokKind::MinusEq), (b'*', b'=') => Some(TokKind::StarEq),
            (b'/', b'=') => Some(TokKind::SlashEq), (b'%', b'=') => Some(TokKind::PercentEq), _ => None,
        }} else { None };
        if let Some(kind) = two { i += 2; col += 2; toks.push(Tok { kind, line: sl, col: sc }); continue; }
        let one = match b {
            b'@' => Some(TokKind::At), b'(' => { stack.push(('(', sl, sc)); Some(TokKind::LParen) }
            b')' => { check_close(&mut stack, '(', ')', sl, sc, &mut errs); Some(TokKind::RParen) }
            b'{' => { stack.push(('{', sl, sc)); Some(TokKind::LBrace) }
            b'}' => { check_close(&mut stack, '{', '}', sl, sc, &mut errs); Some(TokKind::RBrace) }
            b'[' => { stack.push(('[', sl, sc)); Some(TokKind::LBracket) }
            b']' => { check_close(&mut stack, '[', ']', sl, sc, &mut errs); Some(TokKind::RBracket) }
            b';' => Some(TokKind::Semi), b',' => Some(TokKind::Comma), b':' => Some(TokKind::Colon),
            b'.' => Some(TokKind::Dot), b'+' => Some(TokKind::Plus), b'-' => Some(TokKind::Minus),
            b'*' => Some(TokKind::Star), b'/' => Some(TokKind::Slash), b'%' => Some(TokKind::Percent),
            b'=' => Some(TokKind::Eq), b'<' => Some(TokKind::Lt), b'>' => Some(TokKind::Gt),
            b'!' => Some(TokKind::Bang), b'~' => Some(TokKind::Tilde), b'&' => Some(TokKind::Amp),
            b'|' => Some(TokKind::Pipe), b'^' => Some(TokKind::Caret), _ => None,
        };
        if let Some(kind) = one { i += 1; col += 1; toks.push(Tok { kind, line: sl, col: sc }); }
        else { errs.push(ValidationError::LexError { line: sl, col: sc, msg: format!("unexpected `{}`", b as char) }); i += 1; col += 1; }
    }
    for (o, l, c) in stack { errs.push(ValidationError::UnbalancedDelimiter { line: l, col: c, msg: format!("unclosed `{o}`") }); }
    toks.push(Tok { kind: TokKind::Eof, line, col });
    if errs.is_empty() { Ok(toks) } else { Err(errs) }
}

fn check_close(stack: &mut Vec<(char, u32, u32)>, exp: char, got: char, line: u32, col: u32, errs: &mut Vec<ValidationError>) {
    match stack.pop() {
        Some((c, _, _)) if c == exp => {}
        Some((c, l, _)) => errs.push(ValidationError::UnbalancedDelimiter { line, col, msg: format!("mismatched `{got}` closing `{c}` from line {l}") }),
        None => errs.push(ValidationError::UnbalancedDelimiter { line, col, msg: format!("unexpected `{got}`") }),
    }
}

#[derive(Debug, Clone)]
struct WStruct { name: String, fields: Vec<(String, String)> }
#[derive(Debug, Clone)]
struct WBindingVar { group: u32, binding: u32, access: WgslAccess, name: String, ty_name: String }
#[derive(Debug, Clone)]
struct WWorkgroupVar { name: String, elem_ty: String, len: u32 }
#[derive(Debug, Clone)]
struct WParam { name: String, is_ptr: bool, builtin: Option<String> }
#[derive(Debug, Clone)]
struct WFn { name: String, is_compute: bool, workgroup_size: Option<[u32; 3]>, params: Vec<WParam>, ret_ty: Option<String>, body: Vec<WStmt> }

#[derive(Debug, Clone)]
enum WStmt {
    VarDecl { name: String, ty: Option<String>, init: Option<WExpr> },
    Assign { lhs: WExpr, op: AssignKind, rhs: WExpr },
    Phony(WExpr), Expr(WExpr), If { cond: WExpr, then_b: Vec<WStmt>, else_b: Vec<WStmt> },
    While { cond: WExpr, body: Vec<WStmt> },
    For { init: Option<Box<WStmt>>, cond: Option<WExpr>, update: Option<Box<WStmt>>, body: Vec<WStmt> },
    Block(Vec<WStmt>), Return { value: Option<WExpr> }, WorkgroupBarrier { line: u32, col: u32 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssignKind { Set, Add, Sub, Mul, Div, Rem }

#[derive(Debug, Clone)]
enum WExpr {
    F32(f32), I32(i32), U32(u32), Bool(bool), AbstractInt(i64), Ident(String),
    Unary { op: WUnaryOp, expr: Box<WExpr> }, Binary { op: WBinOp, lhs: Box<WExpr>, rhs: Box<WExpr> },
    Index { base: Box<WExpr>, idx: Box<WExpr> }, Field { base: Box<WExpr>, field: String },
    Call { callee: String, args: Vec<WExpr> }, AddrOf(Box<WExpr>), Deref(Box<WExpr>),
}
#[derive(Debug, Clone, Copy)]
enum WUnaryOp { Neg, Not, BitNot }
#[derive(Debug, Clone, Copy)]
enum WBinOp { Add, Sub, Mul, Div, Rem, BitAnd, BitOr, BitXor, Shl, Shr, Eq, Ne, Lt, Le, Gt, Ge, And, Or }

#[derive(Debug, Clone)]
struct WgslProgram { structs: BTreeMap<String, WStruct>, bindings: Vec<WBindingVar>, workgroup_vars: Vec<WWorkgroupVar>, functions: Vec<WFn> }

struct Parser { toks: Vec<Tok>, pos: usize, errs: Vec<ValidationError> }
impl Parser {
    fn new(toks: Vec<Tok>) -> Self { Self { toks, pos: 0, errs: Vec::new() } }
    fn cur(&self) -> &Tok { self.toks.get(self.pos).unwrap_or_else(|| self.toks.last().unwrap()) }
    fn bump(&mut self) -> Tok { let t = self.cur().clone(); if self.pos + 1 < self.toks.len() { self.pos += 1; } t }
    fn at(&self, k: &TokKind) -> bool { &self.cur().kind == k }
    fn at_ident(&self, s: &str) -> bool { matches!(&self.cur().kind, TokKind::Ident(n) if n == s) }
    fn eat(&mut self, k: &TokKind) -> bool { if self.at(k) { self.bump(); true } else { false } }
    fn eat_ident(&mut self, s: &str) -> bool { if self.at_ident(s) { self.bump(); true } else { false } }
    fn expect(&mut self, k: &TokKind, what: &str) -> bool {
        if self.eat(k) { true } else { let t = self.cur(); self.errs.push(ValidationError::ParseError { line: t.line, col: t.col, msg: format!("expected {what}, got {:?}", t.kind) }); false }
    }
    fn expect_gt(&mut self) -> bool {
        if self.eat(&TokKind::Gt) { true } else if self.at(&TokKind::Shr) { self.toks[self.pos].kind = TokKind::Gt; true } else { self.expect(&TokKind::Gt, "`>`") }
    }
    fn expect_ident(&mut self, what: &str) -> Option<String> {
        if let TokKind::Ident(s) = &self.cur().kind { let r = s.clone(); self.bump(); Some(r) }
        else { let t = self.cur(); self.errs.push(ValidationError::ParseError { line: t.line, col: t.col, msg: format!("expected {what}, got {:?}", t.kind) }); None }
    }
    fn expect_u32(&mut self) -> Option<u32> {
        let t = self.cur().clone();
        match t.kind {
            TokKind::IntU32(v) => { self.bump(); Some(v) }
            TokKind::AbstractInt(v) if v >= 0 => { self.bump(); Some(v as u32) }
            TokKind::IntI32(v) if v >= 0 => { self.bump(); Some(v as u32) }
            _ => { self.errs.push(ValidationError::ParseError { line: t.line, col: t.col, msg: format!("expected u32, got {:?}", t.kind) }); None }
        }
    }

    fn parse_program(&mut self) -> WgslProgram {
        let mut p = WgslProgram { structs: BTreeMap::new(), bindings: Vec::new(), workgroup_vars: Vec::new(), functions: Vec::new() };
        while !self.at(&TokKind::Eof) {
            let attrs = self.parse_attrs();
            if self.eat_ident("struct") { if let Some(s) = self.parse_struct() { p.structs.insert(s.name.clone(), s); } }
            else if self.eat_ident("var") { self.parse_global_var(&attrs, &mut p); }
            else if self.eat_ident("fn") { if let Some(f) = self.parse_fn(&attrs) { p.functions.push(f); } }
            else { let t = self.bump(); self.errs.push(ValidationError::ParseError { line: t.line, col: t.col, msg: format!("unexpected top-level {:?}", t.kind) }); }
        }
        p
    }

    fn parse_attrs(&mut self) -> Vec<(String, Vec<String>)> {
        let mut out = Vec::new();
        while self.eat(&TokKind::At) {
            let Some(name) = self.expect_ident("attr") else { break };
            let mut args = Vec::new();
            if self.eat(&TokKind::LParen) {
                while !self.at(&TokKind::RParen) && !self.at(&TokKind::Eof) {
                    match self.bump().kind {
                        TokKind::Ident(s) => args.push(s), TokKind::AbstractInt(v) => args.push(v.to_string()),
                        TokKind::IntU32(v) => args.push(v.to_string()), TokKind::IntI32(v) => args.push(v.to_string()), _ => {}
                    }
                    let _ = self.eat(&TokKind::Comma);
                }
                self.expect(&TokKind::RParen, "`)`");
            }
            out.push((name, args));
        }
        out
    }

    fn parse_struct(&mut self) -> Option<WStruct> {
        let name = self.expect_ident("struct")?; self.expect(&TokKind::LBrace, "`{`");
        let mut fields = Vec::new();
        while !self.at(&TokKind::RBrace) && !self.at(&TokKind::Eof) {
            let f = self.expect_ident("field")?; self.expect(&TokKind::Colon, "`:`");
            fields.push((f, self.parse_type_str())); let _ = self.eat(&TokKind::Comma);
        }
        self.expect(&TokKind::RBrace, "`}`"); let _ = self.eat(&TokKind::Semi);
        Some(WStruct { name, fields })
    }

    fn parse_global_var(&mut self, attrs: &[(String, Vec<String>)], prog: &mut WgslProgram) {
        let (mut space, mut acc_s) = (String::new(), String::new());
        if self.eat(&TokKind::Lt) {
            space = self.expect_ident("space").unwrap_or_default();
            if self.eat(&TokKind::Comma) { acc_s = self.expect_ident("access").unwrap_or_default(); }
            self.expect_gt();
        }
        let Some(name) = self.expect_ident("var") else { return };
        self.expect(&TokKind::Colon, "`:`");
        if space == "workgroup" {
            let (et, len) = if self.eat_ident("array") && self.eat(&TokKind::Lt) {
                let e = self.parse_type_str(); self.expect(&TokKind::Comma, "`,`");
                let l = self.expect_u32().unwrap_or(0); self.expect_gt(); (e, l)
            } else { (self.parse_type_str(), 1) };
            self.expect(&TokKind::Semi, "`;`");
            prog.workgroup_vars.push(WWorkgroupVar { name, elem_ty: et, len });
            return;
        }
        let ty_name = self.parse_type_str(); self.expect(&TokKind::Semi, "`;`");
        let group = attrs.iter().find(|(a, _)| a == "group").and_then(|(_, v)| v.first()?.parse().ok()).unwrap_or(0);
        let binding = attrs.iter().find(|(a, _)| a == "binding").and_then(|(_, v)| v.first()?.parse().ok()).unwrap_or(u32::MAX);
        let access = match (space.as_str(), acc_s.as_str()) {
            ("uniform", _) => WgslAccess::Uniform, ("storage", "read_write") => WgslAccess::ReadWrite,
            ("storage", "read" | "") => WgslAccess::Read,
            _ => { let t = self.cur(); self.errs.push(ValidationError::ParseError { line: t.line, col: t.col, msg: format!("invalid var<{space},{acc_s}>") }); WgslAccess::Read }
        };
        prog.bindings.push(WBindingVar { group, binding, access, name, ty_name });
    }

    fn parse_type_str(&mut self) -> String {
        let Some(base) = self.expect_ident("type") else { return String::new() };
        if (base == "array" || base == "atomic") && self.eat(&TokKind::Lt) {
            let inner = self.parse_type_str();
            if base == "array" && self.eat(&TokKind::Comma) { let _ = self.expect_u32(); }
            self.expect_gt(); return inner;
        }
        if base == "ptr" && self.eat(&TokKind::Lt) {
            let _ = self.expect_ident("space"); self.expect(&TokKind::Comma, "`,`");
            let inner = self.parse_type_str();
            if self.eat(&TokKind::Comma) { let _ = self.expect_ident("access"); }
            self.expect_gt(); return format!("ptr<{inner}>");
        }
        if self.eat(&TokKind::Lt) { let inner = self.parse_type_str(); self.expect_gt(); return format!("{base}<{inner}>"); }
        base
    }

    fn parse_fn(&mut self, attrs: &[(String, Vec<String>)]) -> Option<WFn> {
        let name = self.expect_ident("fn")?;
        let is_compute = attrs.iter().any(|(a, _)| a == "compute");
        let workgroup_size = attrs.iter().find(|(a, _)| a == "workgroup_size").map(|(_, v)| [
            v.first().and_then(|s| s.parse().ok()).unwrap_or(0),
            v.get(1).and_then(|s| s.parse().ok()).unwrap_or(1),
            v.get(2).and_then(|s| s.parse().ok()).unwrap_or(1),
        ]);
        self.expect(&TokKind::LParen, "`(`");
        let mut params = Vec::new();
        while !self.at(&TokKind::RParen) && !self.at(&TokKind::Eof) {
            let pattrs = self.parse_attrs();
            let builtin = pattrs.iter().find(|(a, _)| a == "builtin").and_then(|(_, v)| v.first()).cloned();
            let pname = self.expect_ident("param")?; self.expect(&TokKind::Colon, "`:`");
            let ty = self.parse_type_str();
            params.push(WParam { name: pname, is_ptr: ty.starts_with("ptr<"), builtin });
            if !self.eat(&TokKind::Comma) { break; }
        }
        self.expect(&TokKind::RParen, "`)`");
        let ret_ty = if self.eat(&TokKind::Arrow) { Some(self.parse_type_str()) } else { None };
        Some(WFn { name, is_compute, workgroup_size, params, ret_ty, body: self.parse_block() })
    }

    fn parse_block(&mut self) -> Vec<WStmt> {
        self.expect(&TokKind::LBrace, "`{`");
        let mut out = Vec::new();
        while !self.at(&TokKind::RBrace) && !self.at(&TokKind::Eof) { if let Some(s) = self.parse_stmt() { out.push(s); } else { self.bump(); } }
        self.expect(&TokKind::RBrace, "`}`"); out
    }

    fn parse_stmt(&mut self) -> Option<WStmt> {
        let (sl, sc) = (self.cur().line, self.cur().col);
        if self.at(&TokKind::LBrace) { return Some(WStmt::Block(self.parse_block())); }
        if self.eat_ident("let") || self.eat_ident("var") { let s = self.parse_var_body()?; self.expect(&TokKind::Semi, "`;`"); return Some(s); }
        if self.eat_ident("if") {
            let cond = self.parse_cond()?; let then_b = self.parse_block();
            let else_b = if self.eat_ident("else") { if self.at_ident("if") { vec![self.parse_stmt()?] } else { self.parse_block() } } else { vec![] };
            return Some(WStmt::If { cond, then_b, else_b });
        }
        if self.eat_ident("while") { let c = self.parse_cond()?; return Some(WStmt::While { cond: c, body: self.parse_block() }); }
        if self.eat_ident("for") {
            self.expect(&TokKind::LParen, "`(`");
            let init = if !self.at(&TokKind::Semi) {
                if self.eat_ident("var") || self.eat_ident("let") { self.parse_var_body().map(Box::new) } else { self.parse_assign_or_expr().map(Box::new) }
            } else { None };
            self.expect(&TokKind::Semi, "`;`");
            let cond = if !self.at(&TokKind::Semi) { self.parse_expr() } else { None };
            self.expect(&TokKind::Semi, "`;`");
            let update = if !self.at(&TokKind::RParen) { self.parse_assign_or_expr().map(Box::new) } else { None };
            self.expect(&TokKind::RParen, "`)`");
            return Some(WStmt::For { init, cond, update, body: self.parse_block() });
        }
        if self.eat_ident("return") { let v = if self.at(&TokKind::Semi) { None } else { self.parse_expr() }; self.expect(&TokKind::Semi, "`;`"); return Some(WStmt::Return { value: v }); }
        if self.eat_ident("workgroupBarrier") { self.expect(&TokKind::LParen, "`(`"); self.expect(&TokKind::RParen, "`)`"); self.expect(&TokKind::Semi, "`;`"); return Some(WStmt::WorkgroupBarrier { line: sl, col: sc }); }
        if self.eat_ident("_") { self.expect(&TokKind::Eq, "`=`"); let e = self.parse_expr()?; self.expect(&TokKind::Semi, "`;`"); return Some(WStmt::Phony(e)); }
        let s = self.parse_assign_or_expr()?; self.expect(&TokKind::Semi, "`;`"); Some(s)
    }

    fn parse_var_body(&mut self) -> Option<WStmt> {
        let name = self.expect_ident("var")?;
        let ty = if self.eat(&TokKind::Colon) { Some(self.parse_type_str()) } else { None };
        let init = if self.eat(&TokKind::Eq) { self.parse_expr() } else { None };
        Some(WStmt::VarDecl { name, ty, init })
    }
    fn parse_cond(&mut self) -> Option<WExpr> { if self.eat(&TokKind::LParen) { let e = self.parse_expr()?; self.expect(&TokKind::RParen, "`)`"); Some(e) } else { self.parse_expr() } }
    fn parse_assign_or_expr(&mut self) -> Option<WStmt> {
        let lhs = self.parse_expr()?;
        let op = match self.cur().kind {
            TokKind::Eq => Some(AssignKind::Set), TokKind::PlusEq => Some(AssignKind::Add), TokKind::MinusEq => Some(AssignKind::Sub),
            TokKind::StarEq => Some(AssignKind::Mul), TokKind::SlashEq => Some(AssignKind::Div), TokKind::PercentEq => Some(AssignKind::Rem), _ => None,
        };
        if let Some(ak) = op { self.bump(); Some(WStmt::Assign { lhs, op: ak, rhs: self.parse_expr()? }) } else { Some(WStmt::Expr(lhs)) }
    }
    fn parse_expr(&mut self) -> Option<WExpr> { self.parse_bin(0) }
    fn parse_bin(&mut self, min_p: u8) -> Option<WExpr> {
        let mut lhs = self.parse_unary()?;
        while let Some((p, op)) = bin_op_info(&self.cur().kind) {
            if p < min_p { break; }
            self.bump(); lhs = WExpr::Binary { op, lhs: Box::new(lhs), rhs: Box::new(self.parse_bin(p + 1)?) };
        }
        Some(lhs)
    }
    fn parse_unary(&mut self) -> Option<WExpr> {
        match self.cur().kind {
            TokKind::Minus => { self.bump(); Some(WExpr::Unary { op: WUnaryOp::Neg, expr: Box::new(self.parse_unary()?) }) }
            TokKind::Bang => { self.bump(); Some(WExpr::Unary { op: WUnaryOp::Not, expr: Box::new(self.parse_unary()?) }) }
            TokKind::Tilde => { self.bump(); Some(WExpr::Unary { op: WUnaryOp::BitNot, expr: Box::new(self.parse_unary()?) }) }
            TokKind::Amp => { self.bump(); Some(WExpr::AddrOf(Box::new(self.parse_unary()?))) }
            TokKind::Star => { self.bump(); Some(WExpr::Deref(Box::new(self.parse_unary()?))) }
            _ => self.parse_postfix(),
        }
    }
    fn parse_postfix(&mut self) -> Option<WExpr> {
        let mut e = self.parse_primary()?;
        loop {
            if self.eat(&TokKind::LBracket) { let i = self.parse_expr()?; self.expect(&TokKind::RBracket, "`]`"); e = WExpr::Index { base: Box::new(e), idx: Box::new(i) }; }
            else if self.eat(&TokKind::Dot) { e = WExpr::Field { base: Box::new(e), field: self.expect_ident("field")? }; }
            else { break; }
        }
        Some(e)
    }
    fn parse_primary(&mut self) -> Option<WExpr> {
        let t = self.bump();
        match t.kind {
            TokKind::FloatF32(v) => Some(WExpr::F32(v)), TokKind::IntI32(v) => Some(WExpr::I32(v)),
            TokKind::IntU32(v) => Some(WExpr::U32(v)), TokKind::AbstractInt(v) => Some(WExpr::AbstractInt(v)),
            TokKind::LParen => { let e = self.parse_expr()?; self.expect(&TokKind::RParen, "`)`"); Some(e) }
            TokKind::Ident(s) if s == "true" => Some(WExpr::Bool(true)), TokKind::Ident(s) if s == "false" => Some(WExpr::Bool(false)),
            TokKind::Ident(s) => if self.eat(&TokKind::LParen) {
                let mut args = Vec::new();
                while !self.at(&TokKind::RParen) && !self.at(&TokKind::Eof) { args.push(self.parse_expr()?); if !self.eat(&TokKind::Comma) { break; } }
                self.expect(&TokKind::RParen, "`)`"); Some(WExpr::Call { callee: s, args })
            } else { Some(WExpr::Ident(s)) },
            other => { self.errs.push(ValidationError::ParseError { line: t.line, col: t.col, msg: format!("unexpected expr {:?}", other) }); None }
        }
    }
}

fn bin_op_info(k: &TokKind) -> Option<(u8, WBinOp)> {
    Some(match k {
        TokKind::OrOr => (1, WBinOp::Or), TokKind::AndAnd => (2, WBinOp::And), TokKind::Pipe => (3, WBinOp::BitOr),
        TokKind::Caret => (4, WBinOp::BitXor), TokKind::Amp => (5, WBinOp::BitAnd), TokKind::EqEq => (6, WBinOp::Eq),
        TokKind::Ne => (6, WBinOp::Ne), TokKind::Lt => (7, WBinOp::Lt), TokKind::Le => (7, WBinOp::Le),
        TokKind::Gt => (7, WBinOp::Gt), TokKind::Ge => (7, WBinOp::Ge), TokKind::Shl => (8, WBinOp::Shl),
        TokKind::Shr => (8, WBinOp::Shr), TokKind::Plus => (9, WBinOp::Add), TokKind::Minus => (9, WBinOp::Sub),
        TokKind::Star => (10, WBinOp::Mul), TokKind::Slash => (10, WBinOp::Div), TokKind::Percent => (10, WBinOp::Rem),
        _ => return None,
    })
}

pub fn validate_wgsl(wgsl: &str) -> Result<ValidationReport, Vec<ValidationError>> {
    let toks = tokenize_wgsl(wgsl)?;
    let mut parser = Parser::new(toks);
    let prog = parser.parse_program();
    let mut errs = parser.errs;
    let (mut seen, mut rep_b) = (HashSet::new(), Vec::new());
    for b in &prog.bindings {
        if b.binding == u32::MAX || !seen.insert((b.group, b.binding)) {
            errs.push(ValidationError::DuplicateBinding { group: b.group, binding: b.binding, var_name: b.name.clone() });
        }
        if let Some(st) = prog.structs.get(&b.ty_name) {
            for (fnm, fty) in &st.fields { if fty == "bool" { errs.push(ValidationError::NonHostShareableType { struct_name: st.name.clone(), field: fnm.clone(), ty: fty.clone() }); } }
        } else if b.ty_name == "bool" {
            errs.push(ValidationError::NonHostShareableType { struct_name: b.name.clone(), field: "element".into(), ty: "bool".into() });
        }
        rep_b.push((b.group, b.binding, b.name.clone(), b.access));
    }
    let (mut eps, mut total_barriers) = (Vec::new(), 0usize);
    for f in &prog.functions {
        if f.is_compute {
            let [x, y, z] = f.workgroup_size.unwrap_or([0, 0, 0]);
            if x == 0 || y == 0 || z == 0 || x.saturating_mul(y).saturating_mul(z) > MAX_WGSL_WORKGROUP_SIZE {
                errs.push(ValidationError::InvalidWorkgroupSize { fn_name: f.name.clone(), x, y, z });
            }
            if f.ret_ty.is_some() { errs.push(ValidationError::ComputeEntryHasReturnType { fn_name: f.name.clone() }); }
            eps.push((f.name.clone(), [x, y, z]));
            let nu: HashSet<String> = f.params.iter()
                .filter(|p| matches!(p.builtin.as_deref(), Some("global_invocation_id" | "local_invocation_id" | "local_invocation_index")))
                .map(|p| p.name.clone()).collect();
            let mut st = BarrierCheck { fn_name: &f.name, nu, depth: 0, tainted: false, barriers: 0, errs: &mut errs };
            st.check(&f.body); total_barriers += st.barriers;
        }
    }
    if eps.is_empty() { errs.push(ValidationError::MissingComputeEntryPoint); }
    let wg_vars = prog.workgroup_vars.iter().map(|w| (w.name.clone(), w.elem_ty.clone(), w.len)).collect();
    if errs.is_empty() { Ok(ValidationReport { entry_points: eps, bindings: rep_b, workgroup_vars: wg_vars, barrier_count: total_barriers }) } else { Err(errs) }
}

pub fn validate_artifact(art: &WgslArtifact) -> Result<ValidationReport, Vec<ValidationError>> {
    let rep = validate_wgsl(&art.wgsl_source)?;
    let mut errs = Vec::new();
    for ep in &art.entry_points {
        if !rep.entry_points.iter().any(|(n, wg)| n == &ep.name && wg[0] == ep.workgroup_size) {
            errs.push(ValidationError::ArtifactMismatch { detail: format!("entry `{}` mismatched", ep.name) });
        }
    }
    for b in &art.bindings {
        if !rep.bindings.iter().any(|(g, bi, v, acc)| *g == b.group && *bi == b.binding && v == &b.wgsl_var && *acc == b.access) {
            errs.push(ValidationError::ArtifactMismatch { detail: format!("binding ({},{}) `{}` mismatched", b.group, b.binding, b.wgsl_var) });
        }
    }
    if errs.is_empty() { Ok(rep) } else { Err(errs) }
}

struct BarrierCheck<'a> { fn_name: &'a str, nu: HashSet<String>, depth: usize, tainted: bool, barriers: usize, errs: &'a mut Vec<ValidationError> }
impl<'a> BarrierCheck<'a> {
    fn is_nu(&self, e: &WExpr) -> bool {
        match e {
            WExpr::Ident(n) => self.nu.contains(n),
            WExpr::Unary { expr, .. } | WExpr::AddrOf(expr) | WExpr::Deref(expr) | WExpr::Field { base: expr, .. } => self.is_nu(expr),
            WExpr::Binary { lhs, rhs, .. } | WExpr::Index { base: lhs, idx: rhs } => self.is_nu(lhs) || self.is_nu(rhs),
            WExpr::Call { args, .. } => args.iter().any(|a| self.is_nu(a)), _ => false,
        }
    }
    fn check(&mut self, stmts: &[WStmt]) {
        for s in stmts {
            match s {
                WStmt::VarDecl { name, init, .. } => if self.depth > 0 || init.as_ref().map(|e| self.is_nu(e)).unwrap_or(false) { self.nu.insert(name.clone()); },
                WStmt::Assign { lhs: WExpr::Ident(n), rhs, .. } => if self.depth > 0 || self.is_nu(rhs) { self.nu.insert(n.clone()); },
                WStmt::If { cond, then_b, else_b } => { let nu = self.is_nu(cond); if nu { self.depth += 1; } self.check(then_b); self.check(else_b); if nu { self.depth -= 1; } }
                WStmt::While { cond, body } => { let nu = self.is_nu(cond); if nu { self.depth += 1; } self.check(body); if nu { self.depth -= 1; self.tainted = true; } }
                WStmt::For { init, cond, body, .. } => {
                    if let Some(i) = init { self.check(std::slice::from_ref(i.as_ref())); }
                    let nu = cond.as_ref().map(|c| self.is_nu(c)).unwrap_or(false);
                    if nu { self.depth += 1; } self.check(body); if nu { self.depth -= 1; self.tainted = true; }
                }
                WStmt::Block(b) => self.check(b),
                WStmt::Return { .. } => if self.depth > 0 { self.tainted = true; },
                WStmt::WorkgroupBarrier { line, col } => {
                    self.barriers += 1;
                    if self.depth > 0 || self.tainted {
                        self.errs.push(ValidationError::NonUniformBarrier {
                            fn_name: self.fn_name.into(), line: *line, col: *col,
                            reason: if self.depth > 0 { "barrier inside non-uniform control flow".into() } else { "barrier after non-uniform return/loop".into() },
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn finalize_reduce_partials(op: ReduceOp, buf: &WgslBufferData) -> Result<SimValue, String> {
    match buf {
        WgslBufferData::F32(v) => Ok(SimValue::F32(if v.is_empty() { if op == ReduceOp::Sum { 0.0 } else { f32::NEG_INFINITY } }
            else { v.iter().copied().skip(1).fold(v[0], |a, x| if op == ReduceOp::Sum { a + x } else if x > a { x } else { a }) })),
        WgslBufferData::I32(v) => Ok(SimValue::I32(if v.is_empty() { if op == ReduceOp::Sum { 0 } else { i32::MIN } }
            else { v.iter().copied().skip(1).fold(v[0], |a, x| if op == ReduceOp::Sum { a.wrapping_add(x) } else { a.max(x) }) })),
        WgslBufferData::U32(v) => Ok(SimValue::U32(if v.is_empty() { 0 }
            else { v.iter().copied().skip(1).fold(v[0], |a, x| if op == ReduceOp::Sum { a.wrapping_add(x) } else { a.max(x) }) })),
        WgslBufferData::UniformBytes(_) => Err("cannot reduce UniformBytes".into()),
    }
}

pub fn eval_wgsl_bindings(art: &WgslArtifact, entry_point: &str, num_wg: u32, mut bindings: BTreeMap<u32, WgslBufferData>) -> Result<WgslSimResult, String> {
    let toks = tokenize_wgsl(&art.wgsl_source).map_err(|es| format!("WGSL lex: {es:?}"))?;
    let mut parser = Parser::new(toks);
    let prog = parser.parse_program();
    if !parser.errs.is_empty() { return Err(format!("WGSL parse: {:?}", parser.errs)); }
    let entry_fn = prog.functions.iter().find(|f| f.is_compute && f.name == entry_point)
        .ok_or_else(|| format!("entry `{entry_point}` not found"))?.clone();
    let [wx, wy, wz] = entry_fn.workgroup_size.unwrap_or([64, 1, 1]);
    let wg_size = wx * wy * wz;
    let fn_map: HashMap<String, WFn> = prog.functions.iter().map(|f| (f.name.clone(), f.clone())).collect();
    let var_to_b: HashMap<String, u32> = prog.bindings.iter().map(|b| (b.name.clone(), b.binding)).collect();
    let ro_vars: HashSet<String> = prog.bindings.iter().filter(|b| b.access == WgslAccess::Read).map(|b| b.name.clone()).collect();
    let mut uniforms = HashMap::new();
    for b in &prog.bindings {
        if b.access == WgslAccess::Uniform {
            let Some(WgslBufferData::UniformBytes(bytes)) = bindings.get(&b.binding) else { continue; };
            let st = prog.structs.get(&b.ty_name).ok_or_else(|| format!("missing struct `{}`", b.ty_name))?;
            let fields = st.fields.iter().enumerate().map(|(i, (fnm, fty))| {
                let off = i * 4;
                if off + 4 > bytes.len() { return Err(format!("uniform `{}` too small", b.name)); }
                let arr: [u8; 4] = bytes[off..off + 4].try_into().unwrap();
                let v = match fty.as_str() { "f32" => SimValue::F32(f32::from_le_bytes(arr)), "i32" => SimValue::I32(i32::from_le_bytes(arr)), _ => SimValue::U32(u32::from_le_bytes(arr)) };
                Ok((fnm.clone(), v))
            }).collect::<Result<Vec<_>, String>>()?;
            uniforms.insert(b.name.clone(), SimValue::Struct { name: st.name.clone(), fields });
        }
    }
    let (mut total_inv, mut barriers, mut steps) = (0u64, 0u64, 0u64);
    for wid_x in 0..num_wg {
        let mut wg_mem: HashMap<String, Vec<SimValue>> = prog.workgroup_vars.iter()
            .map(|w| (w.name.clone(), vec![default_sim_val(&w.elem_ty, &prog.structs); w.len as usize])).collect();
        let mut threads: Vec<ThreadState> = (0..wg_size).map(|tid| {
            total_inv += 1;
            let s0: HashMap<String, SimValue> = entry_fn.params.iter().map(|p| (p.name.clone(), match p.builtin.as_deref() {
                Some("global_invocation_id") => SimValue::Vec3U32([wid_x * wg_size + tid, 0, 0]),
                Some("local_invocation_id") => SimValue::Vec3U32([tid, 0, 0]),
                Some("workgroup_id") => SimValue::Vec3U32([wid_x, 0, 0]),
                Some("num_workgroups") => SimValue::Vec3U32([num_wg, 1, 1]),
                Some("local_invocation_index") => SimValue::U32(tid),
                _ => SimValue::U32(0),
            })).collect();
            ThreadState { scopes: vec![s0], frames: vec![ExecFrame::Block { stmts: entry_fn.body.clone(), idx: 0, pop_scope: false }], finished: false }
        }).collect();
        let mut env = SharedEnv {
            prog: &prog, fn_map: &fn_map, var_to_b: &var_to_b, ro_vars: &ro_vars,
            uniforms: &uniforms, bindings: &mut bindings, wg_mem: &mut wg_mem, steps: 0, step_limit: 4_000_000,
        };
        loop {
            let (mut hit_b, mut done) = (0usize, 0usize);
            for th in &mut threads {
                if th.finished { done += 1; continue; }
                match step_thread(th, &mut env)? { StepOutcome::Barrier => hit_b += 1, StepOutcome::Finished => { th.finished = true; done += 1; } }
            }
            if done == threads.len() { break; }
            if hit_b == threads.len() { barriers += 1; continue; }
            return Err(format!("workgroupBarrier deadlock in `{entry_point}` wg {wid_x}: {hit_b} barrier vs {done} done"));
        }
        steps += env.steps;
    }
    Ok(WgslSimResult { bindings, total_invocations: total_inv, barriers_executed: barriers, steps_executed: steps })
}

enum StepOutcome { Barrier, Finished }
enum ExecFrame {
    Block { stmts: Vec<WStmt>, idx: usize, pop_scope: bool },
    While { cond: WExpr, body: Vec<WStmt> },
    For { cond: Option<WExpr>, update: Option<Box<WStmt>>, body: Vec<WStmt>, need_update: bool, pop_scope: bool },
}
struct ThreadState { scopes: Vec<HashMap<String, SimValue>>, frames: Vec<ExecFrame>, finished: bool }
impl ThreadState { fn push(&mut self) { self.scopes.push(HashMap::new()); } fn pop(&mut self) { self.scopes.pop(); } }

struct SharedEnv<'a> {
    prog: &'a WgslProgram, fn_map: &'a HashMap<String, WFn>, var_to_b: &'a HashMap<String, u32>,
    ro_vars: &'a HashSet<String>, uniforms: &'a HashMap<String, SimValue>,
    bindings: &'a mut BTreeMap<u32, WgslBufferData>, wg_mem: &'a mut HashMap<String, Vec<SimValue>>,
    steps: u64, step_limit: u64,
}
impl<'a> SharedEnv<'a> {
    fn tick(&mut self) -> Result<(), String> { self.steps += 1; if self.steps > self.step_limit { Err("step budget exceeded".into()) } else { Ok(()) } }
}

fn step_thread(th: &mut ThreadState, env: &mut SharedEnv<'_>) -> Result<StepOutcome, String> {
    while let Some(frame) = th.frames.last_mut() {
        env.tick()?;
        match frame {
            ExecFrame::Block { stmts, idx, pop_scope } => {
                if *idx >= stmts.len() { let dp = *pop_scope; th.frames.pop(); if dp { th.pop(); } continue; }
                let stmt = stmts[*idx].clone(); *idx += 1;
                match stmt {
                    WStmt::WorkgroupBarrier { .. } => return Ok(StepOutcome::Barrier),
                    WStmt::Return { .. } => { th.frames.clear(); return Ok(StepOutcome::Finished); }
                    WStmt::Block(inner) => { th.push(); th.frames.push(ExecFrame::Block { stmts: inner, idx: 0, pop_scope: true }); }
                    WStmt::If { cond, then_b, else_b } => {
                        let br = if as_bool(&eval_wexpr(&cond, &mut th.scopes, env)?)? { then_b } else { else_b };
                        if !br.is_empty() { th.push(); th.frames.push(ExecFrame::Block { stmts: br, idx: 0, pop_scope: true }); }
                    }
                    WStmt::While { cond, body } => th.frames.push(ExecFrame::While { cond, body }),
                    WStmt::For { init, cond, update, body } => {
                        th.push(); if let Some(in_s) = init { exec_simple(&in_s, &mut th.scopes, env)?; }
                        th.frames.push(ExecFrame::For { cond, update, body, need_update: false, pop_scope: true });
                    }
                    other => exec_simple(&other, &mut th.scopes, env)?,
                }
            }
            ExecFrame::While { cond, body } => {
                let (c, b) = (cond.clone(), body.clone());
                if as_bool(&eval_wexpr(&c, &mut th.scopes, env)?)? { th.push(); th.frames.push(ExecFrame::Block { stmts: b, idx: 0, pop_scope: true }); }
                else { th.frames.pop(); }
            }
            ExecFrame::For { cond, update, body, need_update, pop_scope } => {
                if *need_update { if let Some(u) = update.clone() { exec_simple(&u, &mut th.scopes, env)?; } *need_update = false; }
                let keep = cond.clone().map(|c| as_bool(&eval_wexpr(&c, &mut th.scopes, env)?)).transpose()?.unwrap_or(true);
                if keep { let b = body.clone(); *need_update = true; th.push(); th.frames.push(ExecFrame::Block { stmts: b, idx: 0, pop_scope: true }); }
                else { let dp = *pop_scope; th.frames.pop(); if dp { th.pop(); } }
            }
        }
    }
    Ok(StepOutcome::Finished)
}

fn exec_simple(stmt: &WStmt, scopes: &mut Vec<HashMap<String, SimValue>>, env: &mut SharedEnv<'_>) -> Result<(), String> {
    match stmt {
        WStmt::VarDecl { name, ty, init } => {
            let v = match init {
                Some(e) => { let r = eval_wexpr(e, scopes, env)?; if let Some(t) = ty { coerce_sim(r, t) } else { r } }
                None => default_sim_val(ty.as_deref().unwrap_or("u32"), &env.prog.structs),
            };
            if let Some(top) = scopes.last_mut() { top.insert(name.clone(), v); }
            Ok(())
        }
        WStmt::Assign { lhs, op, rhs } => {
            let rv = eval_wexpr(rhs, scopes, env)?;
            let nv = if *op == AssignKind::Set { rv } else {
                let cur = eval_wexpr(lhs, scopes, env)?;
                eval_wbin(match op { AssignKind::Add => WBinOp::Add, AssignKind::Sub => WBinOp::Sub, AssignKind::Mul => WBinOp::Mul, AssignKind::Div => WBinOp::Div, AssignKind::Rem => WBinOp::Rem, AssignKind::Set => unreachable!() }, cur, rv)?
            };
            assign_lvalue(lhs, nv, scopes, env)
        }
        WStmt::Phony(e) | WStmt::Expr(e) => { let _ = eval_wexpr(e, scopes, env)?; Ok(()) }
        _ => Err("unexpected control stmt".into()),
    }
}

fn assign_lvalue(lhs: &WExpr, val: SimValue, scopes: &mut [HashMap<String, SimValue>], env: &mut SharedEnv<'_>) -> Result<(), String> {
    match lhs {
        WExpr::Ident(n) => { *scopes.iter_mut().rev().find_map(|s| s.get_mut(n)).ok_or_else(|| format!("unbound `{n}`"))? = val; Ok(()) }
        WExpr::Deref(inner) => assign_lvalue(inner, val, scopes, env),
        WExpr::Field { base, field } => {
            let (mut path, mut cur) = (vec![field.clone()], base.as_ref());
            while let WExpr::Field { base: b, field: f } = cur { path.push(f.clone()); cur = b.as_ref(); }
            if let WExpr::Deref(inner) = cur { cur = inner.as_ref(); }
            let WExpr::Ident(root) = cur else { return Err("complex field lvalue".into()); };
            path.reverse();
            set_struct_field(scopes.iter_mut().rev().find_map(|s| s.get_mut(root)).ok_or("unbound")?, &path, val)
        }
        WExpr::Index { base, idx } => {
            let WExpr::Ident(arr) = base.as_ref() else { return Err("index target must be ident".into()); };
            let i = as_usize(&eval_wexpr(idx, scopes, env)?)?;
            if let Some(wg) = env.wg_mem.get_mut(arr) { *wg.get_mut(i).ok_or("wg OOB")? = val; return Ok(()); }
            if env.ro_vars.contains(arr) { return Err(format!("write to read-only `{arr}`")); }
            let &b = env.var_to_b.get(arr).ok_or_else(|| format!("unknown `{arr}`"))?;
            match (env.bindings.get_mut(&b).ok_or("missing buf")?, val) {
                (WgslBufferData::F32(v), SimValue::F32(x)) => { *v.get_mut(i).ok_or("F32 OOB")? = x; Ok(()) }
                (WgslBufferData::I32(v), SimValue::I32(x)) => { *v.get_mut(i).ok_or("I32 OOB")? = x; Ok(()) }
                (WgslBufferData::U32(v), SimValue::U32(x)) => { *v.get_mut(i).ok_or("U32 OOB")? = x; Ok(()) }
                _ => Err(format!("storage type mismatch on `{arr}`")),
            }
        }
        _ => Err("invalid assignment target".into()),
    }
}

fn eval_wexpr(expr: &WExpr, scopes: &mut [HashMap<String, SimValue>], env: &mut SharedEnv<'_>) -> Result<SimValue, String> {
    env.tick()?;
    match expr {
        WExpr::F32(v) => Ok(SimValue::F32(*v)), WExpr::I32(v) => Ok(SimValue::I32(*v)), WExpr::U32(v) => Ok(SimValue::U32(*v)),
        WExpr::Bool(b) => Ok(SimValue::Bool(*b)), WExpr::AbstractInt(v) => Ok(SimValue::I32(*v as i32)),
        WExpr::Ident(n) => scopes.iter().rev().find_map(|s| s.get(n)).or_else(|| env.uniforms.get(n)).cloned().ok_or_else(|| format!("unbound `{n}`")),
        WExpr::Deref(inner) | WExpr::AddrOf(inner) => eval_wexpr(inner, scopes, env),
        WExpr::Unary { op, expr: inner } => match (op, eval_wexpr(inner, scopes, env)?) {
            (WUnaryOp::Neg, SimValue::F32(x)) => Ok(SimValue::F32(-x)), (WUnaryOp::Neg, SimValue::I32(x)) => Ok(SimValue::I32(x.wrapping_neg())),
            (WUnaryOp::Not, SimValue::Bool(b)) => Ok(SimValue::Bool(!b)), (WUnaryOp::BitNot, SimValue::I32(x)) => Ok(SimValue::I32(!x)),
            (WUnaryOp::BitNot, SimValue::U32(x)) => Ok(SimValue::U32(!x)), _ => Err("invalid unary op".into()),
        },
        WExpr::Binary { op, lhs, rhs } => {
            if matches!(op, WBinOp::And) { return if !as_bool(&eval_wexpr(lhs, scopes, env)?)? { Ok(SimValue::Bool(false)) } else { eval_wexpr(rhs, scopes, env) }; }
            if matches!(op, WBinOp::Or) { return if as_bool(&eval_wexpr(lhs, scopes, env)?)? { Ok(SimValue::Bool(true)) } else { eval_wexpr(rhs, scopes, env) }; }
            let (lv, rv) = (eval_wexpr(lhs, scopes, env)?, eval_wexpr(rhs, scopes, env)?);
            eval_wbin(*op, lv, rv)
        }
        WExpr::Field { base, field } => match eval_wexpr(base, scopes, env)? {
            SimValue::Vec3U32(a) => match field.as_str() { "x" => Ok(SimValue::U32(a[0])), "y" => Ok(SimValue::U32(a[1])), "z" => Ok(SimValue::U32(a[2])), _ => Err("bad vec3 field".into()) },
            SimValue::Struct { fields, .. } => fields.into_iter().find(|(k, _)| k == field).map(|(_, v)| v).ok_or_else(|| format!("no field `{field}`")),
            _ => Err("field on non-struct".into()),
        },
        WExpr::Index { base, idx } => {
            let WExpr::Ident(arr) = base.as_ref() else { return Err("index base must be ident".into()); };
            let i = as_usize(&eval_wexpr(idx, scopes, env)?)?;
            if let Some(wg) = env.wg_mem.get(arr) { return wg.get(i).cloned().ok_or("wg OOB".into()); }
            let &b = env.var_to_b.get(arr).ok_or_else(|| format!("unknown `{arr}`"))?;
            match env.bindings.get(&b).ok_or("missing buf")? {
                WgslBufferData::F32(v) => v.get(i).copied().map(SimValue::F32).ok_or("F32 OOB".into()),
                WgslBufferData::I32(v) => v.get(i).copied().map(SimValue::I32).ok_or("I32 OOB".into()),
                WgslBufferData::U32(v) => v.get(i).copied().map(SimValue::U32).ok_or("U32 OOB".into()),
                WgslBufferData::UniformBytes(_) => Err("cannot index UniformBytes".into()),
            }
        }
        WExpr::Call { callee, args } => eval_wcall(callee, args, scopes, env),
    }
}

fn eval_wcall(callee: &str, args: &[WExpr], scopes: &mut [HashMap<String, SimValue>], env: &mut SharedEnv<'_>) -> Result<SimValue, String> {
    match callee {
        "arrayLength" => {
            let Some(WExpr::AddrOf(inner)) = args.first() else { return Err("arrayLength expects &buf".into()); };
            let WExpr::Ident(name) = inner.as_ref() else { return Err("arrayLength expects &ident".into()); };
            let &b = env.var_to_b.get(name).ok_or("unknown buf")?;
            let len = match env.bindings.get(&b) { Some(WgslBufferData::F32(v)) => v.len(), Some(WgslBufferData::I32(v)) => v.len(), Some(WgslBufferData::U32(v)) => v.len(), _ => return Err("bad buf".into()) };
            Ok(SimValue::U32(len as u32))
        }
        "atomicLoad" => { let Some(WExpr::AddrOf(inner)) = args.first() else { return Err("atomicLoad".into()); }; eval_wexpr(inner, scopes, env) }
        "atomicStore" => { let Some(WExpr::AddrOf(inner)) = args.first() else { return Err("atomicStore".into()); }; let v = eval_wexpr(&args[1], scopes, env)?; assign_lvalue(inner, v, scopes, env)?; Ok(SimValue::Void) }
        "atomicAdd" => {
            let Some(WExpr::AddrOf(inner)) = args.first() else { return Err("atomicAdd".into()); };
            let old = eval_wexpr(inner, scopes, env)?;
            let next = eval_wbin(WBinOp::Add, old.clone(), eval_wexpr(&args[1], scopes, env)?)?;
            assign_lvalue(inner, next, scopes, env)?; Ok(old)
        }
        "f32" | "i32" | "u32" | "bool" => Ok(cast_sim(eval_wexpr(&args[0], scopes, env)?, callee)),
        "select" => { let (f, t, c) = (eval_wexpr(&args[0], scopes, env)?, eval_wexpr(&args[1], scopes, env)?, as_bool(&eval_wexpr(&args[2], scopes, env)?)?); Ok(if c { t } else { f }) }
        "max" | "min" => {
            let (a, b, mx) = (eval_wexpr(&args[0], scopes, env)?, eval_wexpr(&args[1], scopes, env)?, callee == "max");
            match (a, b) {
                (SimValue::F32(x), SimValue::F32(y)) => Ok(SimValue::F32(if mx { x.max(y) } else { x.min(y) })),
                (SimValue::I32(x), SimValue::I32(y)) => Ok(SimValue::I32(if mx { x.max(y) } else { x.min(y) })),
                (SimValue::U32(x), SimValue::U32(y)) => Ok(SimValue::U32(if mx { x.max(y) } else { x.min(y) })),
                _ => Err("bad max/min types".into()),
            }
        }
        "abs" => match eval_wexpr(&args[0], scopes, env)? { SimValue::F32(x) => Ok(SimValue::F32(x.abs())), SimValue::I32(x) => Ok(SimValue::I32(x.wrapping_abs())), _ => Err("bad abs".into()) },
        "sqrt" => match eval_wexpr(&args[0], scopes, env)? { SimValue::F32(x) => Ok(SimValue::F32(x.sqrt())), _ => Err("bad sqrt".into()) },
        _ => {
            if let Some(st) = env.prog.structs.get(callee).cloned() {
                let fields = st.fields.iter().zip(args.iter()).map(|((n, _), a)| Ok((n.clone(), eval_wexpr(a, scopes, env)?))).collect::<Result<Vec<_>, String>>()?;
                return Ok(SimValue::Struct { name: st.name, fields });
            }
            let h = env.fn_map.get(callee).cloned().ok_or_else(|| format!("unknown callee `{callee}`"))?;
            let (mut hs, mut wb) = (vec![HashMap::new()], Vec::new());
            for (p, a) in h.params.iter().zip(args.iter()) {
                if p.is_ptr { if let WExpr::AddrOf(inner) = a { hs[0].insert(p.name.clone(), eval_wexpr(inner, scopes, env)?); wb.push((p.name.clone(), (**inner).clone())); continue; } }
                hs[0].insert(p.name.clone(), eval_wexpr(a, scopes, env)?);
            }
            let ret = exec_helper(&h.body, &mut hs, env)?;
            for (pn, tgt) in wb { if let Some(u) = hs[0].get(&pn).cloned() { assign_lvalue(&tgt, u, scopes, env)?; } }
            Ok(ret.unwrap_or(SimValue::Void))
        }
    }
}

fn exec_helper(stmts: &[WStmt], scopes: &mut Vec<HashMap<String, SimValue>>, env: &mut SharedEnv<'_>) -> Result<Option<SimValue>, String> {
    for s in stmts {
        env.tick()?;
        match s {
            WStmt::Return { value } => return Ok(Some(match value { Some(e) => eval_wexpr(e, scopes, env)?, None => SimValue::Void })),
            WStmt::Block(inner) => { scopes.push(HashMap::new()); let r = exec_helper(inner, scopes, env)?; scopes.pop(); if r.is_some() { return Ok(r); } }
            WStmt::If { cond, then_b, else_b } => {
                let br = if as_bool(&eval_wexpr(cond, scopes, env)?)? { then_b } else { else_b };
                scopes.push(HashMap::new()); let r = exec_helper(br, scopes, env)?; scopes.pop(); if r.is_some() { return Ok(r); }
            }
            WStmt::While { cond, body } => while as_bool(&eval_wexpr(cond, scopes, env)?)? {
                scopes.push(HashMap::new()); let r = exec_helper(body, scopes, env)?; scopes.pop(); if r.is_some() { return Ok(r); }
            },
            WStmt::For { init, cond, update, body } => {
                scopes.push(HashMap::new()); if let Some(i) = init { exec_simple(i, scopes, env)?; }
                while cond.as_ref().map(|c| as_bool(&eval_wexpr(c, scopes, env)?)).transpose()?.unwrap_or(true) {
                    scopes.push(HashMap::new()); let r = exec_helper(body, scopes, env)?; scopes.pop();
                    if r.is_some() { scopes.pop(); return Ok(r); }
                    if let Some(u) = update { exec_simple(u, scopes, env)?; }
                }
                scopes.pop();
            }
            WStmt::WorkgroupBarrier { .. } => return Err("barrier inside helper".into()),
            other => exec_simple(other, scopes, env)?,
        }
    }
    Ok(None)
}

macro_rules! int_wbin {
    ($op:expr, $a:expr, $b:expr, $v:ident) => { Ok(match $op {
        WBinOp::Add => SimValue::$v($a.wrapping_add($b)), WBinOp::Sub => SimValue::$v($a.wrapping_sub($b)),
        WBinOp::Mul => SimValue::$v($a.wrapping_mul($b)),
        WBinOp::Div => if $b == 0 { return Err("div by zero".into()); } else { SimValue::$v($a.wrapping_div($b)) },
        WBinOp::Rem => if $b == 0 { return Err("rem by zero".into()); } else { SimValue::$v($a.wrapping_rem($b)) },
        WBinOp::BitAnd => SimValue::$v($a & $b), WBinOp::BitOr => SimValue::$v($a | $b), WBinOp::BitXor => SimValue::$v($a ^ $b),
        WBinOp::Shl => SimValue::$v($a.wrapping_shl($b as u32)), WBinOp::Shr => SimValue::$v($a.wrapping_shr($b as u32)),
        WBinOp::Eq => SimValue::Bool($a == $b), WBinOp::Ne => SimValue::Bool($a != $b), WBinOp::Lt => SimValue::Bool($a < $b),
        WBinOp::Le => SimValue::Bool($a <= $b), WBinOp::Gt => SimValue::Bool($a > $b), WBinOp::Ge => SimValue::Bool($a >= $b),
        _ => return Err("unsupported int op".into()),
    }) };
}

fn eval_wbin(op: WBinOp, lv: SimValue, rv: SimValue) -> Result<SimValue, String> {
    match (lv, rv) {
        (SimValue::F32(a), SimValue::F32(b)) => Ok(match op {
            WBinOp::Add => SimValue::F32(a + b), WBinOp::Sub => SimValue::F32(a - b), WBinOp::Mul => SimValue::F32(a * b),
            WBinOp::Div => SimValue::F32(a / b), WBinOp::Rem => SimValue::F32(a % b),
            WBinOp::Eq => SimValue::Bool(a == b), WBinOp::Ne => SimValue::Bool(a != b), WBinOp::Lt => SimValue::Bool(a < b),
            WBinOp::Le => SimValue::Bool(a <= b), WBinOp::Gt => SimValue::Bool(a > b), WBinOp::Ge => SimValue::Bool(a >= b),
            _ => return Err("unsupported f32 op".into()),
        }),
        (SimValue::I32(a), SimValue::U32(b)) if matches!(op, WBinOp::Shl | WBinOp::Shr) =>
            Ok(SimValue::I32(if matches!(op, WBinOp::Shl) { a.wrapping_shl(b) } else { a.wrapping_shr(b) })),
        (SimValue::I32(a), SimValue::I32(b)) => int_wbin!(op, a, b, I32),
        (SimValue::U32(a), SimValue::U32(b)) => int_wbin!(op, a, b, U32),
        (SimValue::Bool(a), SimValue::Bool(b)) => Ok(match op {
            WBinOp::Eq => SimValue::Bool(a == b), WBinOp::Ne => SimValue::Bool(a != b),
            WBinOp::And => SimValue::Bool(a && b), WBinOp::Or => SimValue::Bool(a || b), _ => return Err("unsupported bool op".into()),
        }),
        (a, b) => Err(format!("binary type mismatch: {a:?} {op:?} {b:?}")),
    }
}

fn cast_sim(v: SimValue, to: &str) -> SimValue {
    let (f, i, u) = match v {
        SimValue::F32(x) => (x, x as i32, x as u32), SimValue::I32(x) => (x as f32, x, x as u32),
        SimValue::U32(x) => (x as f32, x as i32, x), SimValue::Bool(b) => (if b { 1.0 } else { 0.0 }, i32::from(b), u32::from(b)), _ => (0.0, 0, 0),
    };
    match to { "f32" => SimValue::F32(f), "i32" => SimValue::I32(i), "u32" => SimValue::U32(u), "bool" => SimValue::Bool(u != 0), _ => v }
}
fn coerce_sim(v: SimValue, ty: &str) -> SimValue {
    match (&v, ty) { (SimValue::I32(x), "u32") => SimValue::U32(*x as u32), (SimValue::U32(x), "i32") => SimValue::I32(*x as i32), _ => v }
}
fn default_sim_val(ty: &str, structs: &BTreeMap<String, WStruct>) -> SimValue {
    match ty {
        "f32" => SimValue::F32(0.0), "i32" => SimValue::I32(0), "u32" => SimValue::U32(0), "bool" => SimValue::Bool(false),
        o => structs.get(o).map(|s| SimValue::Struct { name: s.name.clone(), fields: s.fields.iter().map(|(n, t)| (n.clone(), default_sim_val(t, structs))).collect() }).unwrap_or(SimValue::U32(0)),
    }
}
fn set_struct_field(target: &mut SimValue, path: &[String], val: SimValue) -> Result<(), String> {
    let mut cur = target;
    for (i, seg) in path.iter().enumerate() {
        let SimValue::Struct { fields, .. } = cur else { return Err("field write on non-struct".into()); };
        let e = fields.iter_mut().find(|(k, _)| k == seg).ok_or("missing field")?;
        if i + 1 == path.len() { e.1 = val; return Ok(()); }
        cur = &mut e.1;
    }
    Ok(())
}
fn as_bool(v: &SimValue) -> Result<bool, String> { match v { SimValue::Bool(b) => Ok(*b), o => Err(format!("expected bool, got {o:?}")) } }
fn as_usize(v: &SimValue) -> Result<usize, String> { match v { SimValue::U32(x) => Ok(*x as usize), SimValue::I32(x) if *x >= 0 => Ok(*x as usize), o => Err(format!("bad idx {o:?}")) } }
pub const fn wgsl_storage_scalar(ty: WgslScalarTy) -> &'static str { ty.wgsl_storage_name() }
