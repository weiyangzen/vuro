// SPDX-License-Identifier: Apache-2.0
//! Typed, straight-line SSA for pure row-local Web kernels and graphics stages.
//! Each node refers only to earlier nodes. A column write updates the binding
//! seen by subsequent reads. Only final values are committed at the row boundary.
mod eval;
mod lower;
mod manifest;
pub use eval::RefEval;
pub use lower::lower;
pub use manifest::{parse_manifest, Interface, Stage, TfMode};
use std::collections::BTreeSet;
use vuro_v15_unified::{self as v, ast::Item};
pub use vuro_v15_unified::{BinOp, UnaryOp};

pub type Result<T> = std::result::Result<T, String>;
pub type Id = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ty {
    F32,
    I32,
    U32,
    Bool,
}
impl Ty {
    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::I32 => "i32",
            Self::U32 => "u32",
            Self::Bool => "bool",
        }
    }
    pub fn integer(self) -> bool {
        matches!(self, Self::I32 | Self::U32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    F32(f32),
    I32(i32),
    U32(u32),
    Bool(bool),
}
impl Value {
    pub fn ty(self) -> Ty {
        match self {
            Self::F32(_) => Ty::F32,
            Self::I32(_) => Ty::I32,
            Self::U32(_) => Ty::U32,
            Self::Bool(_) => Ty::Bool,
        }
    }
    pub fn bits(self) -> u32 {
        match self {
            Self::F32(x) => x.to_bits(),
            Self::I32(x) => x as u32,
            Self::U32(x) => x,
            Self::Bool(x) => x as u32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Math {
    Sqrt,
    Abs,
    Min,
    Max,
    Floor,
    Ceil,
    Clamp,
    Sin,
    Cos,
    Atan2,
    Exp,
}
impl Math {
    pub const ALL: [Self; 11] = [
        Self::Sqrt,
        Self::Abs,
        Self::Min,
        Self::Max,
        Self::Floor,
        Self::Ceil,
        Self::Clamp,
        Self::Sin,
        Self::Cos,
        Self::Atan2,
        Self::Exp,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Sqrt => "sqrt",
            Self::Abs => "abs",
            Self::Min => "min",
            Self::Max => "max",
            Self::Floor => "floor",
            Self::Ceil => "ceil",
            Self::Clamp => "clamp",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Atan2 => "atan2",
            Self::Exp => "exp",
        }
    }
    pub fn arity(self) -> usize {
        match self {
            Self::Min | Self::Max | Self::Atan2 => 2,
            Self::Clamp => 3,
            _ => 1,
        }
    }
    pub fn lookup(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    Column { buffer: usize, column: usize },
    Attribute,
    Instance,
    Uniform,
    Varying,
    VertexId,
    InstanceId,
    Sampler,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub name: String,
    pub ty: Ty,
    pub binding: Binding,
    /// Number of components for a declared Vec2/Vec3/Vec4 or column-major Mat4.
    pub width: usize,
    pub component: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buffer {
    pub name: String,
    pub table: bool,
    pub writable: bool,
    pub columns: usize,
    /// Set if the checker cannot prove every access or length equality is required.
    pub guard: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Input(usize),
    Index,
    Const(Value),
    Unary(UnaryOp, Id),
    Binary(BinOp, Id, Id),
    Cast(Id),
    Math(Math, Vec<Id>),
    Select(Id, Id, Id),
    Sample {
        sampler: usize,
        u: Id,
        v: Id,
        channel: usize,
    },
}

impl Op {
    pub fn args(&self) -> Vec<Id> {
        match *self {
            Self::Unary(_, i) | Self::Cast(i) => vec![i],
            Self::Binary(_, a, b) | Self::Sample { u: a, v: b, .. } => vec![a, b],
            Self::Math(_, ref ids) => ids.clone(),
            Self::Select(c, t, f) => vec![c, t, f],
            _ => vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub ty: Ty,
    pub op: Op,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub name: String,
    pub value: Id,
    pub column: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Kernel {
    pub interface: Interface,
    pub inputs: Vec<Input>,
    pub buffers: Vec<Buffer>,
    pub domain: Option<usize>,
    pub nodes: Vec<Node>,
    pub outputs: Vec<Output>,
    pub inlined_calls: usize,
    pub proven_accesses: usize,
    pub guarded_accesses: usize,
    // Only the verified lowering constructs a kernel.
    _sealed: (),
}
impl Kernel {
    pub fn entry(&self) -> &str {
        &self.interface.entry
    }
    pub fn stage(&self) -> Stage {
        self.interface.stage
    }
    pub fn ty(&self, id: Id) -> Ty {
        self.nodes[id].ty
    }

    /// Reachable nodes only, in dependency order. This also drops unused
    /// attributes such as the initial value of a write-only output.
    pub fn live(&self) -> Vec<bool> {
        let mut live = vec![false; self.nodes.len()];
        for o in &self.outputs {
            live[o.value] = true;
        }
        for (i, n) in self.nodes.iter().enumerate().rev() {
            if live[i] {
                for j in n.op.args() {
                    live[j] = true;
                }
            }
        }
        live
    }

    pub fn validate(&self) -> Result<()> {
        self.interface.validate()?;
        if self.outputs.is_empty()
            || self.domain.is_some_and(|d| d >= self.buffers.len())
            || self.domain.is_none() != self.buffers.is_empty()
        {
            return Err("missing output or invalid iteration domain".into());
        }
        let mut names = BTreeSet::new();
        for x in &self.inputs {
            if !names.insert(&x.name)
                || !x.name.split('.').all(manifest::ident)
                || ![1, 2, 3, 4, 16].contains(&x.width)
                || x.component >= x.width
            {
                return Err(format!("bad input {}", x.name));
            }
            if let Binding::Column { buffer, column } = x.binding {
                if self.buffers.get(buffer).is_none_or(|b| column >= b.columns) {
                    return Err("invalid SoA column".into());
                }
            }
        }
        for (id, n) in self.nodes.iter().enumerate() {
            if n.op.args().iter().any(|i| *i >= id) || self.infer(&n.op, n.ty) != Some(n.ty) {
                return Err(format!("invalid operand or type at node {id}"));
            }
        }
        names.clear();
        for o in &self.outputs {
            if !o.name.split('.').all(manifest::ident)
                || !names.insert(&o.name)
                || o.value >= self.nodes.len()
            {
                return Err(format!("invalid output {}", o.name));
            }
            if let Some(i) = o.column {
                let x = self.inputs.get(i).ok_or("unknown store")?;
                if x.ty != self.ty(o.value)
                    || x.name != o.name
                    || !matches!(x.binding,Binding::Column {buffer,..} if self.buffers[buffer].writable)
                {
                    return Err("store type or access mismatch".into());
                }
            } else if self.domain.is_some() {
                return Err("expected column store".into());
            }
        }
        if matches!(self.stage(), Stage::Vertex | Stage::Fragment) {
            let pos = self.stage() == Stage::Vertex;
            let channels = self
                .outputs
                .iter()
                .filter(|o| !pos || o.name.starts_with("position."))
                .collect::<Vec<_>>();
            if channels.len() != 4 || channels.iter().any(|o| self.ty(o.value) != Ty::F32) {
                return Err(
                    "graphics result must provide four f32 position or color components".into(),
                );
            }
        }
        Ok(())
    }

    fn infer(&self, op: &Op, ty: Ty) -> Option<Ty> {
        use BinOp::*;
        use Ty::*;
        Some(match *op {
            Op::Const(Value::F32(x)) if !x.is_finite() => return None,
            Op::Const(v) => v.ty(),
            Op::Input(i) => self.inputs.get(i)?.ty,
            Op::Index => U32,
            Op::Unary(op, a) => match (op, self.ty(a)) {
                (UnaryOp::Neg, F32 | I32) | (UnaryOp::BitNot, I32 | U32) | (UnaryOp::Not, Bool) => {
                    self.ty(a)
                }
                _ => return None,
            },
            Op::Binary(op, a, b) if self.ty(a) == self.ty(b) => {
                let t = self.ty(a);
                match op {
                    Add | Sub | Mul if t != Bool => t,
                    Div if t == F32 => t,
                    Eq | Ne => Bool,
                    Lt | Le | Gt | Ge if t != Bool => Bool,
                    BitAnd | BitOr | BitXor | Shl | Shr if t.integer() => t,
                    And | Or if t == Bool => Bool,
                    _ => return None,
                }
            }
            Op::Cast(a) => match (self.ty(a), ty) {
                (F32, F32 | I32 | U32) | (I32 | U32 | Bool, F32 | I32 | U32 | Bool) => ty,
                _ => return None,
            },
            Op::Math(m, ref args)
                if m.arity() == args.len() && args.iter().all(|a| self.ty(*a) == F32) =>
            {
                F32
            }
            Op::Select(c, a, b) if self.ty(c) == Bool && self.ty(a) == self.ty(b) => self.ty(a),
            Op::Sample {
                sampler,
                u,
                v,
                channel,
            } if self.stage() == Stage::Fragment
                && channel < 4
                && self.inputs.get(sampler)?.binding == Binding::Sampler
                && self.ty(u) == F32
                && self.ty(v) == F32 =>
            {
                F32
            }
            _ => return None,
        })
    }
}

const SAMPLE: [&str; 4] = ["sample_r", "sample_g", "sample_b", "sample_a"];

/// Parse and lower Vuro source through unified v1.6 frontend (with pure math intrinsics built-in).
/// Only texture sampler hooks (`sample_r/g/b/a`) are injected when absent.
pub fn frontend(src: &str) -> Result<v::HirModule> {
    let diagnostics = |ds: Vec<v::Diagnostic>| v::diagnostics_to_json(&ds);
    let parse = |s: &str| v::parse(&v::lex(s).map_err(diagnostics)?).map_err(diagnostics);
    let mut ast = parse(src)?;
    let mut seen = BTreeSet::new();
    for item in &ast.items {
        let name = match item {
            Item::Fn(f) => &f.name,
            Item::ExternFn(f) => &f.name,
            _ => continue,
        };
        if !seen.insert(name.clone()) || SAMPLE.contains(&name.as_str()) {
            return Err(format!("duplicate or reserved function {name}"));
        }
    }
    let mut prelude = String::new();
    for f in SAMPLE {
        prelude.push_str(&format!(
            "extern \"web\" fn {f}(s:u32,u:f32,v:f32) -> f32 effect(pure);\n"
        ));
    }
    ast.items.extend(parse(&prelude)?.items);
    v::check_and_lower(&ast).map_err(diagnostics)
}

/// Automatically infer a default `wasm-kernel` `Interface` when `--interface` is omitted.
pub fn infer_default_interface(hir: &v::HirModule, entry_fn: Option<&str>) -> Result<Interface> {
    let f = if let Some(name) = entry_fn {
        hir.find_fn(name).ok_or_else(|| format!("entry function `{name}` not found"))?
    } else {
        hir.functions
            .iter()
            .find(|f| f.attrs.shader_workgroup.is_some())
            .or_else(|| {
                hir.functions
                    .iter()
                    .rev()
                    .find(|f| !f.attrs.is_lifted_closure && f.params.iter().any(|p| matches!(p.ty, v::HirType::Table(_) | v::HirType::Slice(_))))
            })
            .or_else(|| hir.functions.iter().rev().find(|f| !f.attrs.is_lifted_closure))
            .ok_or_else(|| "no entry function found to infer wasm-kernel interface".to_string())?
    };
    let mut uniforms = BTreeSet::new();
    for p in &f.params {
        if !matches!(p.ty, v::HirType::Table(_) | v::HirType::Slice(_)) {
            uniforms.insert(p.name.clone());
        }
    }
    Ok(Interface {
        entry: f.name.clone(),
        stage: Stage::WasmKernel,
        uniforms,
        instances: BTreeSet::new(),
        samplers: BTreeSet::new(),
        tf_mode: TfMode::Auto,
    })
}

pub fn compile(source: &str, manifest: &str) -> Result<Vec<Kernel>> {
    let stages = parse_manifest(manifest)?;
    let hir = frontend(source)?;
    let report = linear_contract_checker::check_module(&hir);
    stages.iter().map(|s| lower(&hir, &report, s)).collect()
}

pub fn compile_auto(source: &str, manifest: Option<&str>, entry_fn: Option<&str>) -> Result<Vec<Kernel>> {
    let hir = frontend(source)?;
    let report = linear_contract_checker::check_module(&hir);
    match manifest {
        Some(m) => {
            let stages = parse_manifest(m)?;
            stages.iter().map(|s| lower(&hir, &report, s)).collect()
        }
        None => {
            let spec = infer_default_interface(&hir, entry_fn)?;
            Ok(vec![lower(&hir, &report, &spec)?])
        }
    }
}
