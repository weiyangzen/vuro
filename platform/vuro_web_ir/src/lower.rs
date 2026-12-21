// SPDX-License-Identifier: Apache-2.0
use super::*;
use linear_contract_checker::{CheckKind, CheckReport, CheckStatus};
use std::collections::BTreeMap;
use v::{
    EffectKind, HirExpr as Expr, HirExprKind as E, HirFn, HirModule, HirStmt as S, HirType as H,
    MathOp, PrimType as P, Span,
};

type Env = BTreeMap<String, Id>;

fn ty(t: &H) -> Result<Ty> {
    match t {
        H::Prim(P::F32) => Ok(Ty::F32),
        H::Prim(P::U32) => Ok(Ty::U32),
        H::Prim(P::I32) => Ok(Ty::I32),
        H::Prim(P::Bool) => Ok(Ty::Bool),
        _ => Err(format!("unsupported Web scalar {}", t.display_name())),
    }
}

fn path(e: &Expr) -> Option<String> {
    match &e.kind {
        E::Var(s) => Some(s.clone()),
        E::FieldGet { base, field } => Some(format!("{}.{field}", path(base)?)),
        _ => None,
    }
}

fn length(e: &Expr) -> Option<String> {
    match &e.kind {
        E::TableLen { table } => Some(table.clone()),
        E::SliceLen { slice } => path(slice),
        _ => None,
    }
}

fn pure(f: &HirFn) -> Result<()> {
    if f.effect != EffectKind::Pure || f.attrs.shader_workgroup == Some(0) {
        return Err(format!(
            "expected pure function and valid workgroup in {}",
            f.name
        ));
    }
    Ok(())
}

/// Accept only a fresh report over this HIR. Ignore nondeterministic timing.
/// Runtime sites must still be row-local and guarded at the map boundary.
pub fn lower(hir: &HirModule, report: &CheckReport, spec: &Interface) -> Result<Kernel> {
    spec.validate()?;
    v::verify_hir_module(hir).map_err(|d| v::diagnostics_to_json(&d))?;
    if !report.is_ok() || report.summary.errors != 0 {
        return Err(report.to_json());
    }
    let mut expected = linear_contract_checker::check_module(hir);
    expected.elapsed_us = report.elapsed_us;
    if expected != *report {
        return Err("contract report does not match HIR".into());
    }
    let f = hir
        .find_fn(&spec.entry)
        .ok_or_else(|| format!("missing entry {}", spec.entry))?;
    pure(f)?;
    let k = Kernel {
        interface: spec.clone(),
        buffers: vec![],
        inputs: vec![],
        domain: None,
        nodes: vec![],
        outputs: vec![],
        inlined_calls: 0,
        proven_accesses: 0,
        guarded_accesses: 0,
        _sealed: (),
    };
    let mut b = Builder {
        hir,
        report,
        k,
        stack: vec![f.name.clone()],
        index: None,
        writes: BTreeSet::new(),
    };
    let mut env = b.parameters(f)?;
    if !b.k.buffers.is_empty() {
        if f.ret != H::Prim(P::Void) {
            return Err("map loops must return void".into());
        }
        let body = match f.body.last() {
            Some(S::Return { value: None, .. }) => &f.body[..f.body.len() - 1],
            _ => &f.body,
        };
        let Some((
            S::ForRange {
                var,
                start,
                end,
                inclusive: false,
                body: rows,
                var_ty: P::U32,
                ..
            },
            prefix,
        )) = body.split_last()
        else {
            return Err("expected final for i in 0..buffer.len()".into());
        };
        if !matches!(start.kind, E::UIntLit(0) | E::IntLit(0)) {
            return Err("nonzero loop start".into());
        }
        let bound = length(end).ok_or("map domain must be a buffer length")?;
        let domain = b.buffer(&bound)?;
        b.k.domain = Some(domain);
        let mut all_pres: Vec<&Expr> = f.preconditions.iter().collect();
        let mut let_prefix = Vec::new();
        for s in prefix {
            match s {
                S::Pre { cond, .. } => all_pres.push(cond),
                S::Let { is_mut: false, .. } => let_prefix.push(s.clone()),
                _ => return Err("map prefix must be immutable".into()),
            }
        }
        for pre in all_pres {
            let E::Binary {
                op: BinOp::Eq,
                lhs,
                rhs,
            } = &pre.kind
            else {
                return Err("expected buffer length equality".into());
            };
            let a = b.buffer(&length(lhs).ok_or("expected length")?)?;
            let c = b.buffer(&length(rhs).ok_or("expected length")?)?;
            for i in [a, c] {
                if i != domain {
                    b.k.buffers[i].guard = true;
                }
            }
        }
        b.block(&let_prefix, &mut env)?;
        let index = b.push(Ty::U32, Op::Index)?;
        if env.insert(var.clone(), index).is_some() {
            return Err("shadowed index".into());
        }
        b.index = Some(var.clone());
        b.block(rows, &mut env)?;
        for i in &b.writes {
            let name = b.k.inputs[*i].name.clone();
            b.k.outputs.push(Output {
                name: name.clone(),
                value: env[&name],
                column: Some(*i),
            });
        }
    } else {
        if !f.preconditions.is_empty() {
            return Err("row functions cannot have preconditions".into());
        }
        let ret = b.returning(f, &mut env)?;
        for (mut name, value) in ret {
            if name.is_empty() {
                name = "result".into();
            }
            if spec.stage == Stage::Vertex && matches!(&f.ret,H::Struct(n) if n=="Vec4") {
                name = format!("position.{name}");
            }
            b.k.outputs.push(Output {
                name,
                value,
                column: None,
            });
        }
    }
    b.k.validate()?;
    Ok(b.k)
}

struct Builder<'a> {
    hir: &'a HirModule,
    report: &'a CheckReport,
    k: Kernel,
    stack: Vec<String>,
    index: Option<String>,
    writes: BTreeSet<usize>,
}

impl Builder<'_> {
    fn push(&mut self, ty: Ty, op: Op) -> Result<Id> {
        let id = self.k.nodes.len();
        if id >= 8192 {
            return Err("Web IR expansion exceeds 8192 nodes".into());
        }
        if self.k.infer(&op, ty) != Some(ty) {
            return Err(format!("illegal {op:?} for {ty:?}"));
        }
        self.k.nodes.push(Node { ty, op });
        Ok(id)
    }
    fn buffer(&self, name: &str) -> Result<usize> {
        self.k
            .buffers
            .iter()
            .position(|b| b.name == name)
            .ok_or_else(|| format!("unknown buffer {name}"))
    }
    fn fields(&self, t: &H) -> Result<Vec<(String, Ty)>> {
        if let H::Struct(name) | H::Table(name) = t {
            let l = self
                .hir
                .soa_layout(name)
                .ok_or("expected a flat structure")?;
            if l.columns.is_empty() {
                return Err("empty struct".into());
            }
            l.columns
                .iter()
                .map(|c| Ok((c.path.clone(), ty(&c.ty)?)))
                .collect()
        } else if let H::Slice(elem) = t {
            Ok(vec![("".into(), ty(elem)?)])
        } else {
            Ok(vec![("".into(), ty(t)?)])
        }
    }
    fn parameters(&mut self, f: &HirFn) -> Result<Env> {
        let mut env = Env::new();
        let spec = self.k.interface.clone();
        let looping = spec.stage.is_map()
            && f.params
                .iter()
                .any(|p| matches!(p.ty, H::Table(_) | H::Slice(_)));
        for key in spec
            .uniforms
            .iter()
            .chain(&spec.instances)
            .chain(&spec.samplers)
        {
            if !f.params.iter().any(|p| p.name == *key) {
                return Err(format!("unbound interface parameter {key}"));
            }
        }
        for p in &f.params {
            let name = &p.name;
            let fields = self.fields(&p.ty)?;
            let container = matches!(p.ty, H::Table(_) | H::Slice(_));
            if (p.is_mut || p.is_inout) && !(p.is_inout && container && looping) {
                return Err(format!("only inout map buffers may be mutable ({name})"));
            }
            let binding = if container && looping {
                if spec.uniforms.contains(name) || fields.iter().any(|x| x.1 == Ty::Bool) {
                    return Err("expected 32-bit column buffers".into());
                }
                let buffer = self.k.buffers.len();
                self.k.buffers.push(Buffer {
                    name: name.clone(),
                    writable: p.is_inout,
                    table: matches!(p.ty, H::Table(_)),
                    columns: fields.len(),
                    guard: false,
                });
                Binding::Column { buffer, column: 0 }
            } else if container && (spec.stage != Stage::Vertex || spec.uniforms.contains(name)) {
                return Err("graphics buffers require vertex attributes".into());
            } else if spec.samplers.contains(name) {
                if p.ty != H::Prim(P::U32) {
                    return Err("sampler handles must be u32".into());
                }
                Binding::Sampler
            } else if spec.uniforms.contains(name) || looping {
                Binding::Uniform
            } else if spec.instances.contains(name) {
                Binding::Instance
            } else if spec.stage == Stage::Fragment {
                Binding::Varying
            } else if spec.stage == Stage::Vertex
                && matches!(name.as_str(), "vertex_id" | "instance_id")
            {
                if p.ty != H::Prim(P::U32) {
                    return Err("vertex builtins must be u32".into());
                }
                if name == "vertex_id" {
                    Binding::VertexId
                } else {
                    Binding::InstanceId
                }
            } else {
                Binding::Attribute
            };
            let width = match &p.ty {
                H::Struct(s) => match s.as_str() {
                    "Vec2" => 2,
                    "Vec3" => 3,
                    "Vec4" => 4,
                    "Mat4" => 16,
                    _ => 1,
                },
                _ => 1,
            };
            if width != 1 && (fields.len() != width || fields.iter().any(|x| x.1 != Ty::F32)) {
                return Err(format!("invalid vector or matrix {name}"));
            }
            if width == 16 && binding != Binding::Uniform {
                return Err("Mat4 must be uniform".into());
            }
            for (column, (field, t)) in fields.into_iter().enumerate() {
                let full = if field.is_empty() {
                    name.clone()
                } else {
                    format!("{name}.{field}")
                };
                let binding = match binding {
                    Binding::Column { buffer, .. } => Binding::Column { buffer, column },
                    x => x,
                };
                if t == Ty::Bool && binding != Binding::Uniform {
                    return Err("bool requires uniform binding".into());
                }
                let i = self.k.inputs.len();
                self.k.inputs.push(Input {
                    name: full.clone(),
                    ty: t,
                    binding,
                    width,
                    component: column % width,
                });
                let id = self.push(t, Op::Input(i))?;
                if env.insert(full, id).is_some() {
                    return Err("duplicate parameter".into());
                }
            }
        }
        Ok(env)
    }

    fn access(&mut self, name: &str, index: &Expr, span: Span, write: bool) -> Result<()> {
        let col = self
            .k
            .inputs
            .iter()
            .position(|x| x.name == name)
            .ok_or("invalid column")?;
        let binding = self.k.inputs[col].binding;
        let E::Var(idx) = &index.kind else {
            return Err("only current row access is legal".into());
        };
        if self.k.stage() == Stage::Vertex && !write {
            let id = if binding == Binding::Instance {
                "instance_id"
            } else {
                "vertex_id"
            };
            if idx == id
                && self.k.inputs.iter().any(|x| {
                    x.name == id && matches!(x.binding, Binding::InstanceId | Binding::VertexId)
                })
            {
                return Ok(());
            }
            return Err(format!("vertex buffer requires {id}"));
        }
        let Binding::Column { buffer, .. } = binding else {
            return Err("expected a column".into());
        };
        if self.stack.len() != 1 || self.index.as_ref() != Some(idx) {
            return Err("cross-row or non-map access".into());
        }
        let mut sites = self
            .report
            .sites
            .iter()
            .filter(|s| {
                s.fn_name == self.k.entry()
                    && s.kind == CheckKind::Bounds
                    && s.line == span.line
                    && s.col == span.col
                    && s.target == name
            })
            .peekable();
        let proven = sites.peek().is_some()
            && sites.all(|s| s.status == CheckStatus::StaticProven && s.can_elide_runtime_check);
        if proven {
            self.k.proven_accesses += 1;
        } else {
            self.k.buffers[buffer].guard = true;
            self.k.guarded_accesses += 1;
        }
        if write {
            if !self.k.buffers[buffer].writable {
                return Err("read-only buffer".into());
            }
            self.writes.insert(col);
        }
        Ok(())
    }

    fn block(&mut self, stmts: &[S], env: &mut Env) -> Result<()> {
        for stmt in stmts {
            match stmt {
                S::Let { name, value, .. } => {
                    if self.k.buffers.iter().any(|b| b.name == *name)
                        || self.index.as_ref() == Some(name)
                    {
                        return Err("shadowed map binding".into());
                    }
                    for (field, id) in self.flatten(value, env)? {
                        let key = if field.is_empty() {
                            name.clone()
                        } else {
                            format!("{name}.{field}")
                        };
                        if env.insert(key, id).is_some() {
                            return Err("shadowed local".into());
                        }
                    }
                }
                S::Assign { name, value, .. } => {
                    let v = self.expr(value, env)?;
                    let prev = env.get_mut(name).ok_or("unbound local")?;
                    if self.k.ty(*prev) != self.k.ty(v) {
                        return Err("assignment type mismatch".into());
                    }
                    *prev = v;
                }
                S::IndexSet {
                    target,
                    index,
                    value,
                    span,
                    ..
                } => {
                    self.access(target, index, *span, true)?;
                    env.insert(target.clone(), self.expr(value, env)?);
                }
                S::TableColSet {
                    table,
                    col_path,
                    index,
                    value,
                    span,
                    ..
                } => {
                    let name = format!("{table}.{col_path}");
                    self.access(&name, index, *span, true)?;
                    env.insert(name, self.expr(value, env)?);
                }
                S::If {
                    cond,
                    then_body,
                    else_body,
                    ..
                } => {
                    let c = self.expr(cond, env)?;
                    let (mut t, mut f) = (env.clone(), env.clone());
                    self.block(then_body, &mut t)?;
                    self.block(else_body, &mut f)?;
                    for (name, id) in env.iter_mut() {
                        let (a, b) = (t[name], f[name]);
                        if a != b {
                            *id = self.push(self.k.ty(a), Op::Select(c, a, b))?;
                        } else {
                            *id = a;
                        }
                    }
                }
                _ => return Err("expected a row-local assignment, let or if".into()),
            }
        }
        Ok(())
    }

    fn returning(&mut self, f: &HirFn, env: &mut Env) -> Result<Vec<(String, Id)>> {
        let Some((
            S::Return {
                value: Some(value), ..
            },
            body,
        )) = f.body.split_last()
        else {
            return Err(format!("expected final return in {}", f.name));
        };
        self.block(body, env)?;
        self.flatten(value, env)
    }

    fn flatten(&mut self, e: &Expr, env: &Env) -> Result<Vec<(String, Id)>> {
        if let E::StructInit { fields, .. } = &e.kind {
            let mut values = BTreeMap::new();
            for (name, v) in fields {
                for (sub, id) in self.flatten(v, env)? {
                    let k = if sub.is_empty() {
                        name.clone()
                    } else {
                        format!("{name}.{sub}")
                    };
                    if values.insert(k, id).is_some() {
                        return Err("duplicate field".into());
                    }
                }
            }
            self.fields(&e.ty)?
                .into_iter()
                .map(|(k, t)| {
                    let id = values.remove(&k).ok_or("missing field")?;
                    if self.k.ty(id) != t {
                        return Err("incorrect field type".into());
                    }
                    Ok((k, id))
                })
                .collect()
        } else if let E::TableRowGet { table, index, .. } = &e.kind {
            self.fields(&e.ty)?
                .into_iter()
                .map(|(k, _)| {
                    let key = format!("{table}.{k}");
                    self.access(&key, index, e.span, false)?;
                    Ok((k, *env.get(&key).ok_or("unknown row field")?))
                })
                .collect()
        } else if matches!(e.ty, H::Struct(_)) {
            let base = path(e).ok_or("expected struct binding")?;
            self.fields(&e.ty)?
                .into_iter()
                .map(|(k, _)| {
                    let id = *env.get(&format!("{base}.{k}")).ok_or("unknown field")?;
                    Ok((k, id))
                })
                .collect()
        } else {
            Ok(vec![(String::new(), self.expr(e, env)?)])
        }
    }

    fn expr(&mut self, e: &Expr, env: &Env) -> Result<Id> {
        let t = ty(&e.ty)?;
        let get = |key: &str| {
            env.get(key)
                .copied()
                .ok_or_else(|| format!("unbound {key}"))
        };
        let op = match &e.kind {
            E::FloatLit(x) => Op::Const(Value::F32(*x as f32)),
            E::IntLit(x) => Op::Const(Value::I32(*x as i32)),
            E::UIntLit(x) => Op::Const(Value::U32(*x as u32)),
            E::BoolLit(x) => Op::Const(Value::Bool(*x)),
            E::Var(_) | E::FieldGet { .. } => {
                let key = path(e).ok_or("unsupported field expression")?;
                let id = get(&key)?;
                if matches!(self.k.nodes[id].op,Op::Input(i) if self.k.inputs[i].binding==Binding::Sampler)
                {
                    return Err("sampler may only appear in a texture sample".into());
                }
                return Ok(id);
            }
            E::TableColGet {
                table,
                col_path,
                index,
                ..
            } => {
                let key = format!("{table}.{col_path}");
                self.access(&key, index, e.span, false)?;
                return get(&key);
            }
            E::SliceGet { slice, index } => {
                let name = path(slice).ok_or("expected named slice")?;
                self.access(&name, index, e.span, false)?;
                return get(&name);
            }
            E::Binary { op, lhs, rhs } => {
                Op::Binary(*op, self.expr(lhs, env)?, self.expr(rhs, env)?)
            }
            E::Unary { op, expr } => Op::Unary(*op, self.expr(expr, env)?),
            E::Cast { expr, .. } => Op::Cast(self.expr(expr, env)?),
            E::IfExpr {
                cond,
                then_expr,
                else_expr,
            } => Op::Select(
                self.expr(cond, env)?,
                self.expr(then_expr, env)?,
                self.expr(else_expr, env)?,
            ),
            E::BlockExpr {
                stmts,
                tail: Some(tail),
            } => {
                let mut inner = env.clone();
                if !stmts.iter().all(|s| matches!(s, S::Let { .. })) {
                    return Err("block expression must be pure".into());
                }
                self.block(stmts, &mut inner)?;
                return self.expr(tail, &inner);
            }
            E::Intrinsic { op, args } => {
                let ids: Vec<Id> = args.iter().map(|a| self.expr(a, env)).collect::<Result<_>>()?;
                return self.lower_intrinsic(*op, &ids, t);
            }
            E::Call {
                callee,
                args,
                is_extern,
            } => {
                if *is_extern {
                    let ex = self
                        .hir
                        .externs
                        .iter()
                        .find(|x| x.name == *callee)
                        .ok_or("missing extern")?;
                    if ex.effect != EffectKind::Pure || ex.abi.as_deref() != Some("web") {
                        return Err(format!("external call {callee}"));
                    }
                    if let Some(channel) = SAMPLE.iter().position(|s| s == callee) {
                        let [tex, u, v] = args.as_slice() else {
                            return Err("invalid texture sample".into());
                        };
                        let Op::Input(sampler) =
                            self.k.nodes[get(&path(tex).ok_or("expected sampler")?)?].op
                        else {
                            return Err("expected sampler parameter".into());
                        };
                        Op::Sample {
                            sampler,
                            u: self.expr(u, env)?,
                            v: self.expr(v, env)?,
                            channel,
                        }
                    } else {
                        Op::Math(
                            Math::lookup(callee).ok_or("unknown intrinsic")?,
                            args.iter()
                                .map(|a| self.expr(a, env))
                                .collect::<Result<_>>()?,
                        )
                    }
                } else {
                    let f = self.hir.find_fn(callee).ok_or("unknown helper")?;
                    pure(f)?;
                    if self.stack.contains(callee)
                        || self.stack.len() >= 16
                        || self.k.inlined_calls >= 1024
                        || !f.preconditions.is_empty()
                        || f.params.len() != args.len()
                        || f.params.iter().any(|p| p.is_inout)
                    {
                        return Err(format!("invalid, recursive or oversized helper {callee}"));
                    }
                    let mut local = Env::new();
                    for (p, a) in f.params.iter().zip(args) {
                        if ty(&p.ty)? != ty(&a.ty)? {
                            return Err("helper argument type".into());
                        }
                        local.insert(p.name.clone(), self.expr(a, env)?);
                    }
                    self.stack.push(callee.clone());
                    self.k.inlined_calls += 1;
                    let ret = self.returning(f, &mut local)?;
                    self.stack.pop();
                    if ret.len() != 1 || self.k.ty(ret[0].1) != t {
                        return Err("expected scalar helper".into());
                    }
                    return Ok(ret[0].1);
                }
            }
            _ => {
                return Err(format!(
                    "unsupported Web expression at {}:{}",
                    e.span.line, e.span.col
                ))
            }
        };
        self.push(t, op)
    }

    fn lower_intrinsic(&mut self, op: MathOp, a: &[Id], t: Ty) -> Result<Id> {
        let f32c = |s: &mut Self, v: f32| s.push(Ty::F32, Op::Const(Value::F32(v)));
        if let Some(m) = Math::lookup(op.name()) {
            if t == Ty::F32 {
                return self.push(Ty::F32, Op::Math(m, a.to_vec()));
            }
        }
        match op {
            MathOp::Fract => {
                let fl = self.push(Ty::F32, Op::Math(Math::Floor, vec![a[0]]))?;
                self.push(Ty::F32, Op::Binary(BinOp::Sub, a[0], fl))
            }
            MathOp::Mix => {
                let d = self.push(Ty::F32, Op::Binary(BinOp::Sub, a[1], a[0]))?;
                let p = self.push(Ty::F32, Op::Binary(BinOp::Mul, d, a[2]))?;
                self.push(Ty::F32, Op::Binary(BinOp::Add, a[0], p))
            }
            MathOp::Smoothstep => {
                let num = self.push(Ty::F32, Op::Binary(BinOp::Sub, a[2], a[0]))?;
                let den = self.push(Ty::F32, Op::Binary(BinOp::Sub, a[1], a[0]))?;
                let raw = self.push(Ty::F32, Op::Binary(BinOp::Div, num, den))?;
                let z = f32c(self, 0.0)?;
                let one = f32c(self, 1.0)?;
                let s = self.push(Ty::F32, Op::Math(Math::Clamp, vec![raw, z, one]))?;
                let s2 = self.push(Ty::F32, Op::Binary(BinOp::Mul, s, s))?;
                let two = f32c(self, 2.0)?;
                let three = f32c(self, 3.0)?;
                let m2 = self.push(Ty::F32, Op::Binary(BinOp::Mul, two, s))?;
                let k = self.push(Ty::F32, Op::Binary(BinOp::Sub, three, m2))?;
                self.push(Ty::F32, Op::Binary(BinOp::Mul, s2, k))
            }
            MathOp::FastSin | MathOp::FastCos => {
                let x = if op == MathOp::FastCos {
                    let hp = f32c(self, 1.5707964)?;
                    self.push(Ty::F32, Op::Binary(BinOp::Add, a[0], hp))?
                } else { a[0] };
                let inv_tau = f32c(self, 0.15915494)?;
                let half = f32c(self, 0.5)?;
                let tau = f32c(self, 6.2831855)?;
                let tt = self.push(Ty::F32, Op::Binary(BinOp::Mul, x, inv_tau))?;
                let th = self.push(Ty::F32, Op::Binary(BinOp::Add, tt, half))?;
                let fl = self.push(Ty::F32, Op::Math(Math::Floor, vec![th]))?;
                let fr = self.push(Ty::F32, Op::Binary(BinOp::Sub, tt, fl))?;
                let r = self.push(Ty::F32, Op::Binary(BinOp::Mul, fr, tau))?;
                let ar = self.push(Ty::F32, Op::Math(Math::Abs, vec![r]))?;
                let c1 = f32c(self, 1.2732395)?;
                let c2 = f32c(self, 0.40528473)?;
                let t1 = self.push(Ty::F32, Op::Binary(BinOp::Mul, c1, r))?;
                let rr = self.push(Ty::F32, Op::Binary(BinOp::Mul, r, ar))?;
                let t2 = self.push(Ty::F32, Op::Binary(BinOp::Mul, c2, rr))?;
                let y = self.push(Ty::F32, Op::Binary(BinOp::Sub, t1, t2))?;
                let ay = self.push(Ty::F32, Op::Math(Math::Abs, vec![y]))?;
                let k1 = f32c(self, 0.775)?;
                let k2 = f32c(self, 0.225)?;
                let ky = self.push(Ty::F32, Op::Binary(BinOp::Mul, k2, ay))?;
                let sc = self.push(Ty::F32, Op::Binary(BinOp::Add, k1, ky))?;
                self.push(Ty::F32, Op::Binary(BinOp::Mul, y, sc))
            }
            MathOp::PackRgba8 => {
                let z = f32c(self, 0.0)?;
                let one = f32c(self, 1.0)?;
                let s255 = f32c(self, 255.0)?;
                let half = f32c(self, 0.5)?;
                let mask = self.push(Ty::U32, Op::Const(Value::U32(0xFF)))?;
                let mut acc = self.push(Ty::U32, Op::Const(Value::U32(0)))?;
                for (i, &ch) in a.iter().enumerate() {
                    let cl = self.push(Ty::F32, Op::Math(Math::Clamp, vec![ch, z, one]))?;
                    let sc = self.push(Ty::F32, Op::Binary(BinOp::Mul, cl, s255))?;
                    let rd = self.push(Ty::F32, Op::Binary(BinOp::Add, sc, half))?;
                    let u = self.push(Ty::U32, Op::Cast(rd))?;
                    let b = self.push(Ty::U32, Op::Binary(BinOp::BitAnd, u, mask))?;
                    let sh = if i == 0 { b } else {
                        let amt = self.push(Ty::U32, Op::Const(Value::U32((i * 8) as u32)))?;
                        self.push(Ty::U32, Op::Binary(BinOp::Shl, b, amt))?
                    };
                    acc = self.push(Ty::U32, Op::Binary(BinOp::BitOr, acc, sh))?;
                }
                Ok(acc)
            }
            MathOp::Abs if t == Ty::I32 => {
                let z = self.push(Ty::I32, Op::Const(Value::I32(0)))?;
                let neg = self.push(Ty::I32, Op::Unary(UnaryOp::Neg, a[0]))?;
                let c = self.push(Ty::Bool, Op::Binary(BinOp::Lt, a[0], z))?;
                self.push(Ty::I32, Op::Select(c, neg, a[0]))
            }
            MathOp::Min | MathOp::Max if t.integer() => {
                let cmp = if op == MathOp::Min { BinOp::Lt } else { BinOp::Gt };
                let c = self.push(Ty::Bool, Op::Binary(cmp, a[0], a[1]))?;
                self.push(t, Op::Select(c, a[0], a[1]))
            }
            MathOp::Clamp if t.integer() => {
                let c1 = self.push(Ty::Bool, Op::Binary(BinOp::Lt, a[0], a[1]))?;
                let lo = self.push(t, Op::Select(c1, a[1], a[0]))?;
                let c2 = self.push(Ty::Bool, Op::Binary(BinOp::Gt, lo, a[2]))?;
                self.push(t, Op::Select(c2, a[2], lo))
            }
            _ => Err(format!("unsupported Web intrinsic {}", op.name())),
        }
    }
}
