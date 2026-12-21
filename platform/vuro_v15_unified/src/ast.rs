// SPDX-License-Identifier: Apache-2.0
//! Abstract Syntax Tree for the unified Vuro v1.6 frontend (with `VUR-Z-001` & `VUR-Z-002`).

use crate::diag::Span;

#[derive(Debug, Clone, PartialEq)]
pub enum ImportSymbols {
    All,
    Named(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportDecl {
    pub path: Vec<String>,
    pub symbols: ImportSymbols,
    pub alias: Option<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstParam {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstDef {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitMethodSig {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: TypeExpr,
    pub effect: Option<EffectKind>,
    pub effect_mask: Option<u32>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitDef {
    pub name: String,
    pub type_params: Vec<String>,
    pub methods: Vec<TraitMethodSig>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImplDef {
    pub trait_name: String,
    pub target_type: TypeExpr,
    pub methods: Vec<FnDef>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub name: Vec<String>,
    pub imports: Vec<ImportDecl>,
    pub items: Vec<Item>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode { Tv, StaticOnly }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attr {
    Shader { workgroup: u32, span: Span },
    Export { target: String, span: Span },
    Verify { mode: VerifyMode, span: Span },
    FastMath { span: Span },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind { Pure, Io }

#[derive(Debug, Clone, PartialEq)]
pub enum TypeExpr {
    Named { name: String, args: Vec<TypeExpr>, span: Span },
    FnType { params: Vec<TypeExpr>, ret: Box<TypeExpr>, span: Span },
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self { Self::Named { span, .. } | Self::FnType { span, .. } => *span }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Struct(StructDef),
    Enum(EnumDef),
    Fn(FnDef),
    ExternFn(ExternFnDef),
    Const(ConstDef),
    Trait(TraitDef),
    Impl(ImplDef),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructDef { pub name: String, pub type_params: Vec<String>, pub fields: Vec<FieldDef>, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDef { pub name: String, pub ty: TypeExpr, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDef { pub name: String, pub type_params: Vec<String>, pub variants: Vec<VariantDef>, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub struct VariantDef { pub name: String, pub payload: Vec<TypeExpr>, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub struct Param { pub name: String, pub is_inout: bool, pub is_mut: bool, pub ty: TypeExpr, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub struct FnDef {
    pub attrs: Vec<Attr>,
    pub is_async: bool,
    pub name: String,
    pub type_params: Vec<String>,
    pub const_params: Vec<ConstParam>,
    pub trait_bounds: Vec<(String, String)>,
    pub params: Vec<Param>,
    pub ret: TypeExpr,
    pub effect: Option<EffectKind>,
    pub effect_mask: Option<u32>,
    pub preconditions: Vec<Expr>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExternFnDef {
    pub abi: Option<String>,
    pub name: String,
    pub params: Vec<Param>,
    pub ret: TypeExpr,
    pub effect: Option<EffectKind>,
    pub effect_mask: Option<u32>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp { Assign, AddAssign, SubAssign, MulAssign, DivAssign, RemAssign }

#[derive(Debug, Clone, PartialEq)]
pub enum ForIter {
    Range { start: Expr, end: Expr, inclusive: bool },
    Collection(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let { name: String, is_mut: bool, ty: Option<TypeExpr>, value: Expr, span: Span },
    Assign { target: Expr, op: AssignOp, value: Expr, span: Span },
    If { cond: Expr, then_body: Vec<Stmt>, else_body: Vec<Stmt>, span: Span },
    For { var: String, iter: ForIter, body: Vec<Stmt>, span: Span },
    While { cond: Expr, body: Vec<Stmt>, span: Span },
    Match { scrutinee: Expr, arms: Vec<MatchArm>, span: Span },
    Return { value: Option<Expr>, span: Span },
    Lease { targets: Vec<String>, body: Vec<Stmt>, span: Span },
    Pre { cond: Expr, span: Span },
    ExprStmt { expr: Expr, span: Span },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm { pub pattern: Pattern, pub body: MatchBody, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub enum MatchBody { Expr(Expr), Block(Vec<Stmt>) }

#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Wildcard(Span),
    Binding(String, Span),
    IntLit(i128, Span),
    BoolLit(bool, Span),
    Variant { enum_name: Option<String>, variant: String, bindings: Vec<Pattern>, span: Span },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp { Neg, Not, BitNot }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add, Sub, Mul, Div, Rem,
    BitAnd, BitOr, BitXor, Shl, Shr,
    Eq, Ne, Lt, Le, Gt, Ge, And, Or,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr { pub kind: ExprKind, pub span: Span }

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    IntLit { value: u128, suffix: Option<String> },
    FloatLit { value: f64, suffix: Option<String> },
    BoolLit(bool),
    StrLit(String),
    Await(Box<Expr>),
    Ident(String),
    Unary { op: UnaryOp, expr: Box<Expr> },
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    Call { callee: String, type_args: Vec<TypeExpr>, args: Vec<Expr> },
    MethodCall { receiver: Box<Expr>, method: String, args: Vec<Expr> },
    StaticCall { ty: TypeExpr, method: String, args: Vec<Expr> },
    Field { base: Box<Expr>, field: String },
    Index { base: Box<Expr>, index: Box<Expr> },
    StructLit { name: String, type_args: Vec<TypeExpr>, fields: Vec<(String, Expr)> },
    EnumLit { enum_name: String, type_args: Vec<TypeExpr>, variant: String, args: Vec<Expr> },
    Closure { params: Vec<(String, Option<TypeExpr>)>, ret: Option<TypeExpr>, body: Box<Expr> },
    MatchExpr { scrutinee: Box<Expr>, arms: Vec<MatchArm> },
    IfExpr { cond: Box<Expr>, then_expr: Box<Expr>, else_expr: Box<Expr> },
    BlockExpr { stmts: Vec<Stmt>, tail: Option<Box<Expr>> },
}
