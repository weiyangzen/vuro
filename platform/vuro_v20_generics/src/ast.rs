// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vuro v2.0 Generics, Trait Bounds, Associated Types, and Polymorphic SoA AST.

use vuro_v15_unified::{BinOp, EffectKind, Span, UnaryOp};

#[derive(Debug, Clone, PartialEq)]
pub struct V2Module {
    pub package_name: String,
    pub module_path: Vec<String>,
    pub items: Vec<V2Item>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum V2Item {
    Struct(V2StructDef),
    Enum(V2EnumDef),
    Trait(V2TraitDef),
    Impl(V2ImplDef),
    Fn(V2FnDef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraitBound {
    pub trait_name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeParam {
    pub name: String,
    pub bounds: Vec<TraitBound>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WherePredicate {
    pub target: String,
    pub bounds: Vec<TraitBound>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V2TypeExpr {
    Named {
        name: String,
        args: Vec<V2TypeExpr>,
        span: Span,
    },
    Assoc {
        base: Box<V2TypeExpr>,
        assoc_name: String,
        span: Span,
    },
}

impl V2TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            Self::Named { span, .. } | Self::Assoc { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct V2StructDef {
    pub is_external: bool,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub where_preds: Vec<WherePredicate>,
    pub fields: Vec<(String, V2TypeExpr, Span)>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V2EnumDef {
    pub is_external: bool,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub variants: Vec<(String, Vec<V2TypeExpr>, Span)>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitAssocDecl {
    pub name: String,
    pub bounds: Vec<TraitBound>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitMethodSig {
    pub name: String,
    pub params: Vec<V2Param>,
    pub ret: V2TypeExpr,
    pub effect: EffectKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V2TraitDef {
    pub is_external: bool,
    pub name: String,
    pub supertraits: Vec<TraitBound>,
    pub assoc_types: Vec<TraitAssocDecl>,
    pub methods: Vec<TraitMethodSig>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V2ImplDef {
    pub type_params: Vec<TypeParam>,
    pub trait_name: Option<String>,
    pub target_ty: V2TypeExpr,
    pub where_preds: Vec<WherePredicate>,
    pub assoc_bindings: Vec<(String, V2TypeExpr, Span)>,
    pub methods: Vec<V2FnDef>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V2Param {
    pub name: String,
    pub is_inout: bool,
    pub is_mut: bool,
    pub ty: V2TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct V2FnDef {
    pub is_shader: Option<u32>,
    pub name: String,
    pub type_params: Vec<TypeParam>,
    pub params: Vec<V2Param>,
    pub ret: V2TypeExpr,
    pub effect: EffectKind,
    pub where_preds: Vec<WherePredicate>,
    pub body: Vec<V2Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V2AssignOp {
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
}

#[derive(Debug, Clone, PartialEq)]
pub enum V2Stmt {
    Let {
        name: String,
        is_mut: bool,
        ty: Option<V2TypeExpr>,
        value: V2Expr,
        span: Span,
    },
    Assign {
        target: V2Expr,
        op: V2AssignOp,
        value: V2Expr,
        span: Span,
    },
    If {
        cond: V2Expr,
        then_body: Vec<V2Stmt>,
        else_body: Vec<V2Stmt>,
        span: Span,
    },
    ForRange {
        var: String,
        start: V2Expr,
        end: V2Expr,
        body: Vec<V2Stmt>,
        span: Span,
    },
    While {
        cond: V2Expr,
        body: Vec<V2Stmt>,
        span: Span,
    },
    Return {
        value: Option<V2Expr>,
        span: Span,
    },
    Lease {
        targets: Vec<String>,
        body: Vec<V2Stmt>,
        span: Span,
    },
    ExprStmt {
        expr: V2Expr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct V2Expr {
    pub kind: V2ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum V2ExprKind {
    IntLit { value: i64, suffix: Option<String> },
    FloatLit { value: f64, suffix: Option<String> },
    BoolLit(bool),
    Ident(String),
    Unary { op: UnaryOp, expr: Box<V2Expr> },
    Binary { op: BinOp, lhs: Box<V2Expr>, rhs: Box<V2Expr> },
    Call { callee: String, type_args: Vec<V2TypeExpr>, args: Vec<V2Expr> },
    MethodCall { receiver: Box<V2Expr>, method: String, type_args: Vec<V2TypeExpr>, args: Vec<V2Expr> },
    StaticCall { ty: V2TypeExpr, method: String, args: Vec<V2Expr> },
    Field { base: Box<V2Expr>, field: String },
    Index { base: Box<V2Expr>, index: Box<V2Expr> },
    StructLit { name: String, type_args: Vec<V2TypeExpr>, fields: Vec<(String, V2Expr)> },
    EnumLit { enum_name: String, type_args: Vec<V2TypeExpr>, variant: String, args: Vec<V2Expr> },
}
