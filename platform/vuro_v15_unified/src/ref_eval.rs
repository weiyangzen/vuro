// SPDX-License-Identifier: Apache-2.0
//! Deterministic executable Reference Evaluator (`RefEval`) over lowered VuroHIR v1.5.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use crate::ast::{BinOp, UnaryOp};
use crate::hir::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntMode { Wrapping, Checked }

#[derive(Debug, Clone, Copy)]
pub struct EvalConfig { pub step_budget: u64, pub int_mode: IntMode }

impl Default for EvalConfig {
    fn default() -> Self { Self { step_budget: 1_000_000, int_mode: IntMode::Wrapping } }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableVal { pub struct_name: String, pub col_paths: Vec<String>, pub columns: Vec<Vec<Value>>, pub len: usize }

#[derive(Debug, Clone, PartialEq)]
pub struct PoolSlot { pub gen: u32, pub alive: bool, pub value: Option<Value> }

#[derive(Debug, Clone, PartialEq)]
pub struct PoolVal { pub slots: Vec<PoolSlot>, pub free_list: Vec<u32>, pub alive_count: usize }

impl PoolVal {
    pub fn with_capacity(cap: usize) -> Self { Self { slots: Vec::with_capacity(cap), free_list: Vec::new(), alive_count: 0 } }
    pub fn alloc(&mut self, value: Value) -> Value {
        self.alive_count += 1;
        if let Some(slot) = self.free_list.pop() {
            let s = &mut self.slots[slot as usize];
            s.alive = true; s.value = Some(value);
            Value::Handle { slot, gen: s.gen }
        } else {
            let slot = self.slots.len() as u32;
            self.slots.push(PoolSlot { gen: 1, alive: true, value: Some(value) });
            Value::Handle { slot, gen: 1 }
        }
    }
    pub fn get(&self, slot: u32, gen: u32) -> Result<Value, EvalError> {
        let s = self.slots.get(slot as usize).ok_or(EvalError::UseAfterFree { slot, expected_gen: 0, got_gen: gen })?;
        if !s.alive || s.gen != gen { return Err(EvalError::UseAfterFree { slot, expected_gen: s.gen, got_gen: gen }); }
        s.value.clone().ok_or(EvalError::UseAfterFree { slot, expected_gen: s.gen, got_gen: gen })
    }
    pub fn set(&mut self, slot: u32, gen: u32, val: Value) -> Result<(), EvalError> {
        let s = self.slots.get_mut(slot as usize).ok_or(EvalError::UseAfterFree { slot, expected_gen: 0, got_gen: gen })?;
        if !s.alive || s.gen != gen { return Err(EvalError::UseAfterFree { slot, expected_gen: s.gen, got_gen: gen }); }
        s.value = Some(val); Ok(())
    }
    pub fn free(&mut self, slot: u32, gen: u32) -> Result<(), EvalError> {
        let s = self.slots.get_mut(slot as usize).ok_or(EvalError::UseAfterFree { slot, expected_gen: 0, got_gen: gen })?;
        if !s.alive || s.gen != gen { return Err(EvalError::UseAfterFree { slot, expected_gen: s.gen, got_gen: gen }); }
        s.alive = false; s.value = None; s.gen = s.gen.wrapping_add(1).max(1);
        self.alive_count -= 1; self.free_list.push(slot); Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    I32(i32), I64(i64), U32(u32), U64(u64), U8(u8), F32(f32), F64(f64), Bool(bool), Void,
    Struct { name: String, fields: BTreeMap<String, Value> },
    Enum { name: String, variant: String, tag: u32, payload: Vec<Value> },
    Handle { slot: u32, gen: u32 },
    Table(TableVal), Pool(PoolVal), Slice(Vec<Value>), Buffer(Vec<u8>), SharedSlice(Vec<Value>),
}

impl Value {
    pub fn default_for(ty: &HirType, module: &HirModule) -> Self {
        match ty {
            HirType::Prim(PrimType::I32) => Value::I32(0), HirType::Prim(PrimType::I64) => Value::I64(0),
            HirType::Prim(PrimType::U32) => Value::U32(0), HirType::Prim(PrimType::U64) => Value::U64(0),
            HirType::Prim(PrimType::U8) => Value::U8(0), HirType::Prim(PrimType::F32) => Value::F32(0.0),
            HirType::Prim(PrimType::F64) => Value::F64(0.0), HirType::Prim(PrimType::Bool) => Value::Bool(false),
            HirType::Prim(PrimType::Void) => Value::Void, HirType::Handle(_) => Value::Handle { slot: 0, gen: 0 },
            HirType::Struct(name) => {
                let mut fields = BTreeMap::new();
                if let Some(st) = module.find_struct(name) {
                    for f in &st.fields { fields.insert(f.name.clone(), Value::default_for(&f.ty, module)); }
                }
                Value::Struct { name: name.clone(), fields }
            }
            HirType::Enum(name) => Value::Enum { name: name.clone(), variant: String::new(), tag: 0, payload: vec![] },
            HirType::Table(sn) => make_empty_table(sn, 0, module),
            HirType::Pool(_) => Value::Pool(PoolVal::with_capacity(0)),
            HirType::Slice(_) => Value::Slice(vec![]), HirType::Buffer => Value::Buffer(vec![]),
            HirType::SharedSlice(_) => Value::SharedSlice(vec![]),
        }
    }
    fn as_usize_index(&self) -> Result<usize, EvalError> {
        let v: i64 = match *self {
            Value::I32(x) => x as i64, Value::I64(x) => x, Value::U32(x) => x as i64,
            Value::U64(x) => x as i64, Value::U8(x) => x as i64,
            _ => return Err(EvalError::TypeError("index must be integer".into())),
        };
        if v < 0 { Err(EvalError::IndexOutOfBounds { index: v, len: 0 }) } else { Ok(v as usize) }
    }
}

fn make_empty_table(struct_name: &str, cap: usize, module: &HirModule) -> Value {
    let col_paths: Vec<String> = module.soa_layout(struct_name).map(|l| l.columns.iter().map(|c| c.path.clone()).collect()).unwrap_or_default();
    let columns = col_paths.iter().map(|_| Vec::with_capacity(cap)).collect();
    Value::Table(TableVal { struct_name: struct_name.into(), col_paths, columns, len: 0 })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    StepBudgetExceeded { limit: u64 },
    DivisionByZero, IntOverflow,
    IndexOutOfBounds { index: i64, len: usize },
    UseAfterFree { slot: u32, expected_gen: u32, got_gen: u32 },
    PreconditionFailed { fn_name: String, index: usize },
    LeaseViolation { var: String, op: String },
    UnknownFunction(String), TypeError(String), AwaitUnsupportedInV15,
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{:?}", self) }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EvalResult { pub value: Value, pub inout_outs: Vec<(String, Value)>, pub steps_used: u64 }

pub struct RefEval<'a> { module: &'a HirModule, config: EvalConfig, steps: u64, str_arena: crate::utf8_str::StringArena }

struct Frame { scopes: Vec<HashMap<String, Value>>, leased: Vec<String> }

impl Frame {
    fn new() -> Self { Self { scopes: vec![HashMap::new()], leased: Vec::new() } }
    fn push(&mut self) { self.scopes.push(HashMap::new()); }
    fn pop(&mut self) { self.scopes.pop(); }
    fn def(&mut self, name: String, val: Value) { if let Some(top) = self.scopes.last_mut() { top.insert(name, val); } }
    fn get(&self, name: &str) -> Option<&Value> { self.scopes.iter().rev().find_map(|s| s.get(name)) }
    fn get_mut(&mut self, name: &str) -> Option<&mut Value> { self.scopes.iter_mut().rev().find_map(|s| s.get_mut(name)) }
    fn is_leased(&self, name: &str) -> bool { self.leased.iter().any(|x| x == name) }
}

enum Flow { Next, Return(Value) }

impl<'a> RefEval<'a> {
    pub fn new(module: &'a HirModule, config: EvalConfig) -> Self { Self { module, config, steps: 0, str_arena: crate::utf8_str::StringArena::new() } }

    /// Resolve a `Str` or `String` runtime `Value` into its UTF-8 text using `.rodata` + arena.
    pub fn read_str_value(&self, val: &Value) -> Result<String, EvalError> {
        crate::utf8_str::resolve_str_bytes(val, &self.module.rodata_strings, &self.str_arena)
            .map(|s| s.to_string())
    }

    /// Access the zero-GC `StringArena` for allocation/drop inspection.
    pub fn string_arena(&self) -> &crate::utf8_str::StringArena {
        &self.str_arena
    }

    pub fn call(&mut self, fn_name: &str, args: Vec<Value>) -> Result<EvalResult, EvalError> {
        self.steps = 0;
        let (value, inout_outs) = self.call_internal(fn_name, args)?;
        Ok(EvalResult { value, inout_outs, steps_used: self.steps })
    }

    fn tick(&mut self) -> Result<(), EvalError> {
        self.steps += 1;
        if self.steps > self.config.step_budget { Err(EvalError::StepBudgetExceeded { limit: self.config.step_budget }) } else { Ok(()) }
    }

    fn call_internal(&mut self, fn_name: &str, args: Vec<Value>) -> Result<(Value, Vec<(String, Value)>), EvalError> {
        self.tick()?;
        let func = self.module.find_fn(fn_name).ok_or_else(|| EvalError::UnknownFunction(fn_name.into()))?;
        if args.len() != func.params.len() {
            return Err(EvalError::TypeError(format!("fn `{}` expected {} args, got {}", fn_name, func.params.len(), args.len())));
        }
        let mut frame = Frame::new();
        for (p, v) in func.params.iter().zip(args.into_iter()) { frame.def(p.name.clone(), v); }
        for (idx, pre) in func.preconditions.iter().enumerate() {
            if self.eval_expr(pre, &mut frame)? != Value::Bool(true) {
                return Err(EvalError::PreconditionFailed { fn_name: fn_name.into(), index: idx });
            }
        }
        let ret_val = match self.eval_stmts(&func.body, &mut frame, fn_name)? { Flow::Return(v) => v, Flow::Next => Value::Void };
        let outs = func.params.iter().filter(|p| p.is_inout)
            .filter_map(|p| frame.get(&p.name).map(|v| (p.name.clone(), v.clone()))).collect();
        Ok((ret_val, outs))
    }

    fn eval_stmts(&mut self, stmts: &[HirStmt], frame: &mut Frame, fn_name: &str) -> Result<Flow, EvalError> {
        for stmt in stmts {
            if let Flow::Return(v) = self.eval_stmt(stmt, frame, fn_name)? { return Ok(Flow::Return(v)); }
        }
        Ok(Flow::Next)
    }

    fn eval_stmt(&mut self, stmt: &HirStmt, frame: &mut Frame, fn_name: &str) -> Result<Flow, EvalError> {
        self.tick()?;
        match stmt {
            HirStmt::Let { name, value, .. } => { let v = self.eval_expr(value, frame)?; frame.def(name.clone(), v); Ok(Flow::Next) }
            HirStmt::Assign { name, value, .. } => {
                let v = self.eval_expr(value, frame)?;
                *frame.get_mut(name).ok_or_else(|| EvalError::TypeError(format!("unbound `{}`", name)))? = v;
                Ok(Flow::Next)
            }
            HirStmt::FieldSet { var, path, value, .. } => {
                let v = self.eval_expr(value, frame)?;
                set_nested_field(frame.get_mut(var).ok_or_else(|| EvalError::TypeError("unbound".into()))?, path, v)?;
                Ok(Flow::Next)
            }
            HirStmt::IndexSet { target, index, value, .. } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                let val = self.eval_expr(value, frame)?;
                match frame.get_mut(target).ok_or_else(|| EvalError::TypeError("unbound".into()))? {
                    Value::Slice(vec) => { let len = vec.len(); *vec.get_mut(idx).ok_or(EvalError::IndexOutOfBounds { index: idx as i64, len })? = val; }
                    Value::Buffer(bytes) => {
                        let Value::U8(b) = val else { return Err(EvalError::TypeError("Buffer<u8> requires u8".into())); };
                        let len = bytes.len(); *bytes.get_mut(idx).ok_or(EvalError::IndexOutOfBounds { index: idx as i64, len })? = b;
                    }
                    _ => return Err(EvalError::TypeError("invalid IndexSet target".into())),
                }
                Ok(Flow::Next)
            }
            HirStmt::TableColSet { table, col_index, index, value, .. } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                let val = self.eval_expr(value, frame)?;
                let Some(Value::Table(tv)) = frame.get_mut(table) else { return Err(EvalError::TypeError("expected Table".into())); };
                if idx >= tv.len { return Err(EvalError::IndexOutOfBounds { index: idx as i64, len: tv.len }); }
                tv.columns[*col_index][idx] = val;
                Ok(Flow::Next)
            }
            HirStmt::TableRowSet { table, struct_name, index, value, .. } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                let val = self.eval_expr(value, frame)?;
                let layout = self.module.soa_layout(struct_name).ok_or_else(|| EvalError::TypeError("missing SoA layout".into()))?;
                let flat = flatten_value_for_soa(&val, layout)?;
                let Some(Value::Table(tv)) = frame.get_mut(table) else { return Err(EvalError::TypeError("expected Table".into())); };
                if idx >= tv.len { return Err(EvalError::IndexOutOfBounds { index: idx as i64, len: tv.len }); }
                for (ci, fv) in flat.into_iter().enumerate() { tv.columns[ci][idx] = fv; }
                Ok(Flow::Next)
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let br = if self.eval_expr(cond, frame)? == Value::Bool(true) { then_body } else { else_body };
                frame.push(); let res = self.eval_stmts(br, frame, fn_name); frame.pop(); res
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let (mut cur, e) = (val_to_i128(&self.eval_expr(start, frame)?)?, val_to_i128(&self.eval_expr(end, frame)?)?);
                while if *inclusive { cur <= e } else { cur < e } {
                    self.tick()?;
                    frame.push(); frame.def(var.clone(), i128_to_prim_val(cur, *var_ty));
                    let flow = self.eval_stmts(body, frame, fn_name)?; frame.pop();
                    if let Flow::Return(v) = flow { return Ok(Flow::Return(v)); }
                    cur += 1;
                }
                Ok(Flow::Next)
            }
            HirStmt::While { cond, body, .. } => {
                while self.eval_expr(cond, frame)? == Value::Bool(true) {
                    self.tick()?;
                    frame.push(); let flow = self.eval_stmts(body, frame, fn_name)?; frame.pop();
                    if let Flow::Return(v) = flow { return Ok(Flow::Return(v)); }
                }
                Ok(Flow::Next)
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                let sv = self.eval_expr(scrutinee, frame)?;
                for arm in arms {
                    let mut binds = Vec::new();
                    if match_pattern(&arm.pattern, &sv, &mut binds) {
                        frame.push();
                        for (k, v) in binds { frame.def(k, v); }
                        let flow = if !arm.body.is_empty() { self.eval_stmts(&arm.body, frame, fn_name)? }
                        else { if let Some(ve) = &arm.value { let _ = self.eval_expr(ve, frame)?; } Flow::Next };
                        frame.pop();
                        return Ok(flow);
                    }
                }
                Err(EvalError::TypeError("non-exhaustive runtime match".into()))
            }
            HirStmt::Return { value, .. } => Ok(Flow::Return(match value { Some(e) => self.eval_expr(e, frame)?, None => Value::Void })),
            HirStmt::Lease { targets, body, .. } => {
                let prev = frame.leased.len(); frame.leased.extend(targets.iter().cloned());
                frame.push(); let res = self.eval_stmts(body, frame, fn_name); frame.pop();
                frame.leased.truncate(prev); res
            }
            HirStmt::Pre { cond, .. } => {
                if self.eval_expr(cond, frame)? != Value::Bool(true) {
                    return Err(EvalError::PreconditionFailed { fn_name: fn_name.into(), index: 0 });
                }
                Ok(Flow::Next)
            }
            HirStmt::AwaitSlot { .. } => Err(EvalError::AwaitUnsupportedInV15),
            HirStmt::ExprStmt { expr, .. } => { let _ = self.eval_expr(expr, frame)?; Ok(Flow::Next) }
        }
    }

    fn eval_expr(&mut self, expr: &HirExpr, frame: &mut Frame) -> Result<Value, EvalError> {
        self.tick()?;
        match &expr.kind {
            HirExprKind::IntLit(v) => Ok(match expr.ty {
                HirType::Prim(PrimType::I64) => Value::I64(*v), HirType::Prim(PrimType::U32) => Value::U32(*v as u32),
                HirType::Prim(PrimType::U64) => Value::U64(*v as u64), HirType::Prim(PrimType::U8) => Value::U8(*v as u8),
                _ => Value::I32(*v as i32),
            }),
            HirExprKind::UIntLit(v) => Ok(match expr.ty {
                HirType::Prim(PrimType::U8) => Value::U8(*v as u8), HirType::Prim(PrimType::U64) => Value::U64(*v),
                HirType::Prim(PrimType::I64) => Value::I64(*v as i64), HirType::Prim(PrimType::I32) => Value::I32(*v as i32),
                _ => Value::U32(*v as u32),
            }),
            HirExprKind::FloatLit(v) => Ok(if expr.ty == HirType::Prim(PrimType::F32) { Value::F32(*v as f32) } else { Value::F64(*v) }),
            HirExprKind::BoolLit(b) => Ok(Value::Bool(*b)),
            HirExprKind::VoidLit => Ok(Value::Void),
            HirExprKind::Var(n) => frame.get(n).cloned().ok_or_else(|| EvalError::TypeError(format!("unbound `{}`", n))),
            HirExprKind::Unary { op, expr: inner } => { let v = self.eval_expr(inner, frame)?; eval_unary(*op, v, self.config.int_mode) }
            HirExprKind::Binary { op, lhs, rhs } => {
                if *op == BinOp::And {
                    let lv = self.eval_expr(lhs, frame)?;
                    return if lv == Value::Bool(false) { Ok(Value::Bool(false)) } else { self.eval_expr(rhs, frame) };
                }
                if *op == BinOp::Or {
                    let lv = self.eval_expr(lhs, frame)?;
                    return if lv == Value::Bool(true) { Ok(Value::Bool(true)) } else { self.eval_expr(rhs, frame) };
                }
                let (lv, rv) = (self.eval_expr(lhs, frame)?, self.eval_expr(rhs, frame)?);
                eval_binary(*op, lv, rv, self.config.int_mode)
            }
            HirExprKind::Cast { expr: inner, to } => eval_cast(self.eval_expr(inner, frame)?, *to),
            HirExprKind::Intrinsic { op, args } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args { eval_args.push(self.eval_expr(a, frame)?); }
                eval_intrinsic(*op, &eval_args)
            }
            HirExprKind::Call { callee, args, is_extern } => {
                if *is_extern { return Err(EvalError::UnknownFunction(format!("extern `{}`", callee))); }
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args { eval_args.push(self.eval_expr(a, frame)?); }
                if let Some(res) = crate::utf8_str::eval_str_intrinsic(
                    callee,
                    &eval_args,
                    &self.module.rodata_strings,
                    &mut self.str_arena,
                ) {
                    return res;
                }
                let func = self.module.find_fn(callee).ok_or_else(|| EvalError::UnknownFunction(callee.clone()))?;
                let inout_vars: Vec<Option<String>> = func.params.iter().zip(args.iter())
                    .filter(|(p, _)| p.is_inout)
                    .map(|(_, a)| if let HirExprKind::Var(vn) = &a.kind { Some(vn.clone()) } else { None })
                    .collect();
                let (ret, outs) = self.call_internal(callee, eval_args)?;
                for (mv, (_, uv)) in inout_vars.into_iter().zip(outs.into_iter()) {
                    if let Some(vn) = mv {
                        if let Some(slot) = frame.get_mut(&vn) { *slot = uv; }
                    }
                }
                Ok(ret)
            }
            HirExprKind::StructInit { struct_name, fields } => {
                let mut map = BTreeMap::new();
                for (fnm, fe) in fields { map.insert(fnm.clone(), self.eval_expr(fe, frame)?); }
                Ok(Value::Struct { name: struct_name.clone(), fields: map })
            }
            HirExprKind::FieldGet { base, field } => match self.eval_expr(base, frame)? {
                Value::Struct { fields, .. } => fields.get(field).cloned().ok_or_else(|| EvalError::TypeError(format!("no field `{}`", field))),
                _ => Err(EvalError::TypeError("FieldGet on non-struct".into())),
            },
            HirExprKind::EnumInit { enum_name, variant, tag, payload } => {
                let mut vals = Vec::with_capacity(payload.len());
                for p in payload { vals.push(self.eval_expr(p, frame)?); }
                Ok(Value::Enum { name: enum_name.clone(), variant: variant.clone(), tag: *tag, payload: vals })
            }
            HirExprKind::TableNew { struct_name, capacity } => {
                let cap = self.eval_expr(capacity, frame)?.as_usize_index()?;
                Ok(make_empty_table(struct_name, cap, self.module))
            }
            HirExprKind::TablePush { table, value } => {
                if frame.is_leased(table) { return Err(EvalError::LeaseViolation { var: table.clone(), op: "push".into() }); }
                let val = self.eval_expr(value, frame)?;
                let sname = match frame.get(table) { Some(Value::Table(tv)) => tv.struct_name.clone(), _ => return Err(EvalError::TypeError("expected Table".into())) };
                let layout = self.module.soa_layout(&sname).ok_or_else(|| EvalError::TypeError("missing SoA layout".into()))?;
                let flat = flatten_value_for_soa(&val, layout)?;
                let Some(Value::Table(tv)) = frame.get_mut(table) else { unreachable!() };
                for (ci, fv) in flat.into_iter().enumerate() { tv.columns[ci].push(fv); }
                tv.len += 1; Ok(Value::Void)
            }
            HirExprKind::TableLen { table } => match frame.get(table) {
                Some(Value::Table(tv)) => Ok(Value::U32(tv.len as u32)), _ => Err(EvalError::TypeError("expected Table".into())),
            },
            HirExprKind::TableColGet { table, col_index, index, .. } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                match frame.get(table) {
                    Some(Value::Table(tv)) => if idx >= tv.len { Err(EvalError::IndexOutOfBounds { index: idx as i64, len: tv.len }) } else { Ok(tv.columns[*col_index][idx].clone()) },
                    _ => Err(EvalError::TypeError("expected Table".into())),
                }
            }
            HirExprKind::TableRowGet { table, struct_name, index } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                let layout = self.module.soa_layout(struct_name).ok_or_else(|| EvalError::TypeError("missing SoA layout".into()))?;
                match frame.get(table) {
                    Some(Value::Table(tv)) => {
                        if idx >= tv.len { return Err(EvalError::IndexOutOfBounds { index: idx as i64, len: tv.len }); }
                        let row: Vec<Value> = tv.columns.iter().map(|c| c[idx].clone()).collect();
                        unflatten_value_from_soa(struct_name, layout, &row, self.module)
                    }
                    _ => Err(EvalError::TypeError("expected Table".into())),
                }
            }
            HirExprKind::TableColSlice { table, col_index, .. } => match frame.get(table) {
                Some(Value::Table(tv)) => Ok(Value::Slice(tv.columns[*col_index].clone())),
                _ => Err(EvalError::TypeError("expected Table".into())),
            },
            HirExprKind::PoolNew { capacity, .. } => Ok(Value::Pool(PoolVal::with_capacity(self.eval_expr(capacity, frame)?.as_usize_index()?))),
            HirExprKind::PoolAlloc { pool, value } => {
                let val = self.eval_expr(value, frame)?;
                match frame.get_mut(pool) { Some(Value::Pool(pv)) => Ok(pv.alloc(val)), _ => Err(EvalError::TypeError("expected Pool".into())) }
            }
            HirExprKind::PoolGet { pool, handle } => {
                let Value::Handle { slot, gen } = self.eval_expr(handle, frame)? else { return Err(EvalError::TypeError("expected Handle".into())); };
                match frame.get(pool) { Some(Value::Pool(pv)) => pv.get(slot, gen), _ => Err(EvalError::TypeError("expected Pool".into())) }
            }
            HirExprKind::PoolSet { pool, handle, value } => {
                let Value::Handle { slot, gen } = self.eval_expr(handle, frame)? else { return Err(EvalError::TypeError("expected Handle".into())); };
                let val = self.eval_expr(value, frame)?;
                match frame.get_mut(pool) { Some(Value::Pool(pv)) => { pv.set(slot, gen, val)?; Ok(Value::Void) }, _ => Err(EvalError::TypeError("expected Pool".into())) }
            }
            HirExprKind::PoolFree { pool, handle } => {
                let Value::Handle { slot, gen } = self.eval_expr(handle, frame)? else { return Err(EvalError::TypeError("expected Handle".into())); };
                match frame.get_mut(pool) { Some(Value::Pool(pv)) => { pv.free(slot, gen)?; Ok(Value::Void) }, _ => Err(EvalError::TypeError("expected Pool".into())) }
            }
            HirExprKind::PoolLen { pool } => match frame.get(pool) {
                Some(Value::Pool(pv)) => Ok(Value::U32(pv.alive_count as u32)), _ => Err(EvalError::TypeError("expected Pool".into())),
            },
            HirExprKind::SliceNew { elem_ty, len } => {
                let n = self.eval_expr(len, frame)?.as_usize_index()?;
                Ok(Value::Slice(vec![Value::default_for(elem_ty, self.module); n]))
            }
            HirExprKind::SliceGet { slice, index } => {
                let sv = self.eval_expr(slice, frame)?; let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                match sv { Value::Slice(v) => v.get(idx).cloned().ok_or(EvalError::IndexOutOfBounds { index: idx as i64, len: v.len() }), _ => Err(EvalError::TypeError("expected Slice".into())) }
            }
            HirExprKind::SliceLen { slice } => match self.eval_expr(slice, frame)? {
                Value::Slice(v) => Ok(Value::U32(v.len() as u32)), _ => Err(EvalError::TypeError("expected Slice".into())),
            },
            HirExprKind::BufferNew { capacity } => Ok(Value::Buffer(Vec::with_capacity(self.eval_expr(capacity, frame)?.as_usize_index()?))),
            HirExprKind::BufferPush { buffer, byte } => {
                if frame.is_leased(buffer) { return Err(EvalError::LeaseViolation { var: buffer.clone(), op: "push".into() }); }
                let Value::U8(b) = self.eval_expr(byte, frame)? else { return Err(EvalError::TypeError("BufferPush requires u8".into())); };
                match frame.get_mut(buffer) { Some(Value::Buffer(v)) => { v.push(b); Ok(Value::Void) }, _ => Err(EvalError::TypeError("expected Buffer".into())) }
            }
            HirExprKind::BufferGet { buffer, index } => {
                let bv = self.eval_expr(buffer, frame)?; let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                match bv { Value::Buffer(v) => v.get(idx).copied().map(Value::U8).ok_or(EvalError::IndexOutOfBounds { index: idx as i64, len: v.len() }), _ => Err(EvalError::TypeError("expected Buffer".into())) }
            }
            HirExprKind::BufferLen { buffer } => match self.eval_expr(buffer, frame)? {
                Value::Buffer(v) => Ok(Value::U32(v.len() as u32)), _ => Err(EvalError::TypeError("expected Buffer".into())),
            },
            HirExprKind::SharedSliceNew { elem_ty, len } => {
                let n = self.eval_expr(len, frame)?.as_usize_index()?;
                Ok(Value::SharedSlice(vec![Value::default_for(elem_ty, self.module); n]))
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                let dv = self.eval_expr(value, frame)?; let mode = self.config.int_mode;
                match frame.get_mut(target) {
                    Some(Value::SharedSlice(v)) => {
                        let len = v.len();
                        let slot = v.get_mut(idx).ok_or(EvalError::IndexOutOfBounds { index: idx as i64, len })?;
                        let old = slot.clone(); *slot = eval_binary(BinOp::Add, old.clone(), dv, mode)?; Ok(old)
                    }
                    _ => Err(EvalError::TypeError("expected SharedSlice".into())),
                }
            }
            HirExprKind::SharedAtomicLoad { target, index } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                match frame.get(target) {
                    Some(Value::SharedSlice(v)) => v.get(idx).cloned().ok_or(EvalError::IndexOutOfBounds { index: idx as i64, len: v.len() }),
                    _ => Err(EvalError::TypeError("expected SharedSlice".into())),
                }
            }
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let idx = self.eval_expr(index, frame)?.as_usize_index()?;
                let val = self.eval_expr(value, frame)?;
                match frame.get_mut(target) {
                    Some(Value::SharedSlice(v)) => {
                        let len = v.len(); *v.get_mut(idx).ok_or(EvalError::IndexOutOfBounds { index: idx as i64, len })? = val; Ok(Value::Void)
                    }
                    _ => Err(EvalError::TypeError("expected SharedSlice".into())),
                }
            }
            HirExprKind::SharedLen { target } => match frame.get(target) {
                Some(Value::SharedSlice(v)) => Ok(Value::U32(v.len() as u32)), _ => Err(EvalError::TypeError("expected SharedSlice".into())),
            },
            HirExprKind::Reduce { op, source } => { let sv = self.eval_expr(source, frame)?; eval_reduce(*op, sv, &expr.ty, self.config.int_mode) }
            HirExprKind::HigherOrderMap { source, lifted_fn, captures } => {
                let Value::Slice(elems) = self.eval_expr(source, frame)? else { return Err(EvalError::TypeError("map requires Slice".into())); };
                let caps = self.eval_vec(captures, frame)?;
                let mut out = Vec::with_capacity(elems.len());
                for el in elems { let mut a = caps.clone(); a.push(el); out.push(self.call_internal(lifted_fn, a)?.0); }
                Ok(Value::Slice(out))
            }
            HirExprKind::HigherOrderFilter { source, lifted_fn, captures } => {
                let Value::Slice(elems) = self.eval_expr(source, frame)? else { return Err(EvalError::TypeError("filter requires Slice".into())); };
                let caps = self.eval_vec(captures, frame)?;
                let mut out = Vec::new();
                for el in elems { let mut a = caps.clone(); a.push(el.clone()); if self.call_internal(lifted_fn, a)?.0 == Value::Bool(true) { out.push(el); } }
                Ok(Value::Slice(out))
            }
            HirExprKind::HigherOrderReduce { source, init, lifted_fn, captures } => {
                let Value::Slice(elems) = self.eval_expr(source, frame)? else { return Err(EvalError::TypeError("reduce requires Slice".into())); };
                let mut acc = self.eval_expr(init, frame)?;
                let caps = self.eval_vec(captures, frame)?;
                for el in elems { let mut a = caps.clone(); a.push(acc); a.push(el); acc = self.call_internal(lifted_fn, a)?.0; }
                Ok(acc)
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                if self.eval_expr(cond, frame)? == Value::Bool(true) { self.eval_expr(then_expr, frame) } else { self.eval_expr(else_expr, frame) }
            }
            HirExprKind::MatchExpr { scrutinee, arms } => {
                let sv = self.eval_expr(scrutinee, frame)?;
                for arm in arms {
                    let mut binds = Vec::new();
                    if match_pattern(&arm.pattern, &sv, &mut binds) {
                        frame.push(); for (k, v) in binds { frame.def(k, v); }
                        let res = if let Some(ve) = &arm.value { self.eval_expr(ve, frame) } else { let _ = self.eval_stmts(&arm.body, frame, "<match>")?; Ok(Value::Void) };
                        frame.pop(); return res;
                    }
                }
                Err(EvalError::TypeError("non-exhaustive match expr".into()))
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                frame.push();
                let res = match self.eval_stmts(stmts, frame, "<block>")? {
                    Flow::Return(v) => Ok(v),
                    Flow::Next => match tail { Some(t) => self.eval_expr(t, frame), None => Ok(Value::Void) },
                };
                frame.pop(); res
            }
        }
    }

    fn eval_vec(&mut self, exprs: &[HirExpr], frame: &mut Frame) -> Result<Vec<Value>, EvalError> {
        let mut out = Vec::with_capacity(exprs.len());
        for e in exprs { out.push(self.eval_expr(e, frame)?); }
        Ok(out)
    }
}

fn match_pattern(pat: &HirPattern, val: &Value, binds: &mut Vec<(String, Value)>) -> bool {
    match pat {
        HirPattern::Wildcard => true,
        HirPattern::Binding(n) => { binds.push((n.clone(), val.clone())); true }
        HirPattern::BoolLit(b) => val == &Value::Bool(*b),
        HirPattern::IntLit(i) => matches!(*val, Value::I32(x) if x as i64 == *i)
            || matches!(*val, Value::I64(x) if x == *i) || matches!(*val, Value::U32(x) if x as i64 == *i)
            || matches!(*val, Value::U64(x) if x as i64 == *i) || matches!(*val, Value::U8(x) if x as i64 == *i),
        HirPattern::Variant { tag, bindings, .. } => {
            if let Value::Enum { tag: vtag, payload, .. } = val {
                vtag == tag && bindings.len() == payload.len()
                    && bindings.iter().zip(payload.iter()).all(|(bp, pv)| match_pattern(bp, pv, binds))
            } else { false }
        }
    }
}

fn set_nested_field(target: &mut Value, path: &[String], val: Value) -> Result<(), EvalError> {
    let mut cur = target;
    for (i, seg) in path.iter().enumerate() {
        let Value::Struct { fields, .. } = cur else { return Err(EvalError::TypeError("FieldSet on non-struct".into())); };
        if i + 1 == path.len() { fields.insert(seg.clone(), val); return Ok(()); }
        cur = fields.get_mut(seg).ok_or_else(|| EvalError::TypeError(format!("missing field `{}`", seg)))?;
    }
    Ok(())
}

fn flatten_value_for_soa(val: &Value, layout: &SoaLayout) -> Result<Vec<Value>, EvalError> {
    layout.columns.iter().map(|col| {
        let mut cur = val;
        for seg in &col.segments {
            let Value::Struct { fields, .. } = cur else { return Err(EvalError::TypeError("expected struct for SoA".into())); };
            cur = fields.get(seg).ok_or_else(|| EvalError::TypeError(format!("missing `{}`", col.path)))?;
        }
        Ok(cur.clone())
    }).collect()
}

fn unflatten_value_from_soa(struct_name: &str, layout: &SoaLayout, row: &[Value], module: &HirModule) -> Result<Value, EvalError> {
    if layout.columns.len() == 1 && layout.columns[0].segments.is_empty() { return Ok(row[0].clone()); }
    let mut root = Value::default_for(&HirType::Struct(struct_name.into()), module);
    for (col, val) in layout.columns.iter().zip(row.iter()) { set_nested_field(&mut root, &col.segments, val.clone())?; }
    Ok(root)
}

fn eval_reduce(op: ReduceOp, sv: Value, ret_ty: &HirType, mode: IntMode) -> Result<Value, EvalError> {
    match sv {
        Value::Buffer(b) => Ok(match op { ReduceOp::Sum => Value::U64(b.iter().map(|&x| x as u64).sum()), ReduceOp::Max => Value::U8(b.into_iter().max().unwrap_or(0)) }),
        Value::Slice(elems) => {
            if elems.is_empty() {
                return Ok(match (op, ret_ty) {
                    (ReduceOp::Sum, HirType::Prim(PrimType::I32)) => Value::I32(0), (ReduceOp::Sum, HirType::Prim(PrimType::I64)) => Value::I64(0),
                    (ReduceOp::Sum, HirType::Prim(PrimType::U32)) => Value::U32(0), (ReduceOp::Sum, HirType::Prim(PrimType::U64)) => Value::U64(0),
                    (ReduceOp::Sum, HirType::Prim(PrimType::U8)) => Value::U8(0), (ReduceOp::Sum, HirType::Prim(PrimType::F32)) => Value::F32(0.0),
                    (ReduceOp::Sum, HirType::Prim(PrimType::F64)) => Value::F64(0.0), (ReduceOp::Max, HirType::Prim(PrimType::I32)) => Value::I32(i32::MIN),
                    (ReduceOp::Max, HirType::Prim(PrimType::I64)) => Value::I64(i64::MIN), (ReduceOp::Max, HirType::Prim(PrimType::U32)) => Value::U32(0),
                    (ReduceOp::Max, HirType::Prim(PrimType::U64)) => Value::U64(0), (ReduceOp::Max, HirType::Prim(PrimType::U8)) => Value::U8(0),
                    (ReduceOp::Max, HirType::Prim(PrimType::F32)) => Value::F32(f32::NEG_INFINITY), (ReduceOp::Max, HirType::Prim(PrimType::F64)) => Value::F64(f64::NEG_INFINITY),
                    _ => Value::I32(0),
                });
            }
            let mut acc = elems[0].clone();
            for el in elems.into_iter().skip(1) {
                acc = match op {
                    ReduceOp::Sum => eval_binary(BinOp::Add, acc, el, mode)?,
                    ReduceOp::Max => if eval_binary(BinOp::Gt, el.clone(), acc.clone(), mode)? == Value::Bool(true) { el } else { acc },
                };
            }
            Ok(acc)
        }
        _ => Err(EvalError::TypeError("reduce requires Slice or Buffer".into())),
    }
}

fn eval_unary(op: UnaryOp, v: Value, mode: IntMode) -> Result<Value, EvalError> {
    match (op, v) {
        (UnaryOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
        (UnaryOp::Neg, Value::I32(x)) => if mode == IntMode::Checked { x.checked_neg().map(Value::I32).ok_or(EvalError::IntOverflow) } else { Ok(Value::I32(x.wrapping_neg())) },
        (UnaryOp::Neg, Value::I64(x)) => if mode == IntMode::Checked { x.checked_neg().map(Value::I64).ok_or(EvalError::IntOverflow) } else { Ok(Value::I64(x.wrapping_neg())) },
        (UnaryOp::Neg, Value::F32(x)) => Ok(Value::F32(-x)), (UnaryOp::Neg, Value::F64(x)) => Ok(Value::F64(-x)),
        (UnaryOp::BitNot, Value::I32(x)) => Ok(Value::I32(!x)), (UnaryOp::BitNot, Value::I64(x)) => Ok(Value::I64(!x)),
        (UnaryOp::BitNot, Value::U32(x)) => Ok(Value::U32(!x)), (UnaryOp::BitNot, Value::U64(x)) => Ok(Value::U64(!x)),
        (UnaryOp::BitNot, Value::U8(x)) => Ok(Value::U8(!x)),
        _ => Err(EvalError::TypeError("invalid unary op".into())),
    }
}

macro_rules! int_bin {
    ($op:expr, $a:expr, $b:expr, $var:ident, $m:expr) => {
        match $op {
            BinOp::Add => if $m == IntMode::Checked { $a.checked_add($b).map(Value::$var).ok_or(EvalError::IntOverflow) } else { Ok(Value::$var($a.wrapping_add($b))) },
            BinOp::Sub => if $m == IntMode::Checked { $a.checked_sub($b).map(Value::$var).ok_or(EvalError::IntOverflow) } else { Ok(Value::$var($a.wrapping_sub($b))) },
            BinOp::Mul => if $m == IntMode::Checked { $a.checked_mul($b).map(Value::$var).ok_or(EvalError::IntOverflow) } else { Ok(Value::$var($a.wrapping_mul($b))) },
            BinOp::Div => if $b == 0 { Err(EvalError::DivisionByZero) } else if $m == IntMode::Checked { $a.checked_div($b).map(Value::$var).ok_or(EvalError::IntOverflow) } else { Ok(Value::$var($a.wrapping_div($b))) },
            BinOp::Rem => if $b == 0 { Err(EvalError::DivisionByZero) } else { Ok(Value::$var($a.wrapping_rem($b))) },
            BinOp::BitAnd => Ok(Value::$var($a & $b)), BinOp::BitOr => Ok(Value::$var($a | $b)), BinOp::BitXor => Ok(Value::$var($a ^ $b)),
            BinOp::Shl => Ok(Value::$var($a.wrapping_shl($b as u32))), BinOp::Shr => Ok(Value::$var($a.wrapping_shr($b as u32))),
            BinOp::Eq => Ok(Value::Bool($a == $b)), BinOp::Ne => Ok(Value::Bool($a != $b)),
            BinOp::Lt => Ok(Value::Bool($a < $b)), BinOp::Le => Ok(Value::Bool($a <= $b)),
            BinOp::Gt => Ok(Value::Bool($a > $b)), BinOp::Ge => Ok(Value::Bool($a >= $b)),
            _ => Err(EvalError::TypeError("unsupported int op".into())),
        }
    };
}

macro_rules! float_bin {
    ($op:expr, $a:expr, $b:expr, $var:ident) => {
        match $op {
            BinOp::Add => Ok(Value::$var($a + $b)), BinOp::Sub => Ok(Value::$var($a - $b)),
            BinOp::Mul => Ok(Value::$var($a * $b)), BinOp::Div => Ok(Value::$var($a / $b)), BinOp::Rem => Ok(Value::$var($a % $b)),
            BinOp::Eq => Ok(Value::Bool($a == $b)), BinOp::Ne => Ok(Value::Bool($a != $b)),
            BinOp::Lt => Ok(Value::Bool($a < $b)), BinOp::Le => Ok(Value::Bool($a <= $b)),
            BinOp::Gt => Ok(Value::Bool($a > $b)), BinOp::Ge => Ok(Value::Bool($a >= $b)),
            _ => Err(EvalError::TypeError("unsupported float op".into())),
        }
    };
}

fn eval_binary(op: BinOp, lv: Value, rv: Value, mode: IntMode) -> Result<Value, EvalError> {
    match (lv, rv) {
        (Value::I32(a), Value::I32(b)) => int_bin!(op, a, b, I32, mode),
        (Value::I64(a), Value::I64(b)) => int_bin!(op, a, b, I64, mode),
        (Value::U32(a), Value::U32(b)) => int_bin!(op, a, b, U32, mode),
        (Value::U64(a), Value::U64(b)) => int_bin!(op, a, b, U64, mode),
        (Value::U8(a), Value::U8(b)) => int_bin!(op, a, b, U8, mode),
        (Value::F32(a), Value::F32(b)) => float_bin!(op, a, b, F32),
        (Value::F64(a), Value::F64(b)) => float_bin!(op, a, b, F64),
        (Value::Bool(a), Value::Bool(b)) => match op {
            BinOp::Eq => Ok(Value::Bool(a == b)), BinOp::Ne => Ok(Value::Bool(a != b)),
            BinOp::And => Ok(Value::Bool(a && b)), BinOp::Or => Ok(Value::Bool(a || b)),
            _ => Err(EvalError::TypeError("unsupported bool op".into())),
        },
        _ => Err(EvalError::TypeError("binary op type mismatch".into())),
    }
}

fn eval_cast(v: Value, to: PrimType) -> Result<Value, EvalError> {
    match v {
        Value::F32(x) => return Ok(match to { PrimType::I32 => Value::I32(x as i32), PrimType::I64 => Value::I64(x as i64), PrimType::U32 => Value::U32(x as u32), PrimType::U64 => Value::U64(x as u64), PrimType::U8 => Value::U8(x as u8), PrimType::F32 => Value::F32(x), PrimType::F64 => Value::F64(x as f64), PrimType::Bool => Value::Bool(x != 0.0), PrimType::Void => Value::Void }),
        Value::F64(x) => return Ok(match to { PrimType::I32 => Value::I32(x as i32), PrimType::I64 => Value::I64(x as i64), PrimType::U32 => Value::U32(x as u32), PrimType::U64 => Value::U64(x as u64), PrimType::U8 => Value::U8(x as u8), PrimType::F32 => Value::F32(x as f32), PrimType::F64 => Value::F64(x), PrimType::Bool => Value::Bool(x != 0.0), PrimType::Void => Value::Void }),
        _ => {}
    }
    let (f, i) = match v {
        Value::I32(x) => (x as f64, x as i128), Value::I64(x) => (x as f64, x as i128),
        Value::U32(x) => (x as f64, x as i128), Value::U64(x) => (x as f64, x as i128),
        Value::U8(x) => (x as f64, x as i128), Value::Bool(b) => (if b { 1.0 } else { 0.0 }, if b { 1 } else { 0 }),
        _ => return Err(EvalError::TypeError("invalid cast source".into())),
    };
    Ok(match to {
        PrimType::I32 => Value::I32(i as i32), PrimType::I64 => Value::I64(i as i64),
        PrimType::U32 => Value::U32(i as u32), PrimType::U64 => Value::U64(i as u64),
        PrimType::U8 => Value::U8(i as u8), PrimType::F32 => Value::F32(f as f32),
        PrimType::F64 => Value::F64(f), PrimType::Bool => Value::Bool(i != 0), PrimType::Void => Value::Void,
    })
}

fn fast_sin_f32(x: f32) -> f32 {
    let t = x * 0.15915494_f32; let r = (t - (t + 0.5_f32).floor()) * 6.2831855_f32;
    let y = 1.2732395_f32 * r - 0.40528473_f32 * r * r.abs(); y * (0.775_f32 + 0.225_f32 * y.abs())
}

fn eval_intrinsic(op: MathOp, args: &[Value]) -> Result<Value, EvalError> {
    if let (MathOp::PackRgba8, [Value::F32(r), Value::F32(g), Value::F32(b), Value::F32(a)]) = (op, args) {
        let q = |v: f32| -> u32 { (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32 & 0xFF };
        return Ok(Value::U32(q(*r) | (q(*g) << 8) | (q(*b) << 16) | (q(*a) << 24)));
    }
    match args {
        [Value::F32(x)] => Ok(Value::F32(match op { MathOp::Sqrt => x.sqrt(), MathOp::Abs => x.abs(), MathOp::Floor => x.floor(), MathOp::Ceil => x.ceil(), MathOp::Sin => x.sin(), MathOp::Cos => x.cos(), MathOp::Exp => x.exp(), MathOp::Fract => *x - x.floor(), MathOp::FastSin => fast_sin_f32(*x), MathOp::FastCos => fast_sin_f32(*x + 1.5707964), _ => return Err(EvalError::TypeError("bad f32 intrinsic".into())) })),
        [Value::F64(x)] => Ok(Value::F64(match op { MathOp::Sqrt => x.sqrt(), MathOp::Abs => x.abs(), MathOp::Floor => x.floor(), MathOp::Ceil => x.ceil(), MathOp::Sin => x.sin(), MathOp::Cos => x.cos(), MathOp::Exp => x.exp(), MathOp::Fract => *x - x.floor(), MathOp::FastSin => fast_sin_f32(*x as f32) as f64, MathOp::FastCos => fast_sin_f32(*x as f32 + 1.5707964) as f64, _ => return Err(EvalError::TypeError("bad f64 intrinsic".into())) })),
        [Value::F32(a), Value::F32(b)] => Ok(Value::F32(match op { MathOp::Min => a.min(*b), MathOp::Max => a.max(*b), MathOp::Atan2 => a.atan2(*b), _ => return Err(EvalError::TypeError("bad f32 bin".into())) })),
        [Value::F64(a), Value::F64(b)] => Ok(Value::F64(match op { MathOp::Min => a.min(*b), MathOp::Max => a.max(*b), MathOp::Atan2 => a.atan2(*b), _ => return Err(EvalError::TypeError("bad f64 bin".into())) })),
        [Value::F32(a), Value::F32(b), Value::F32(c)] => Ok(Value::F32(match op { MathOp::Clamp => a.max(*b).min(*c), MathOp::Mix => *a + (*b - *a) * *c, MathOp::Smoothstep => { let t = ((*c - *a) / (*b - *a)).max(0.0).min(1.0); t * t * (3.0 - 2.0 * t) } _ => return Err(EvalError::TypeError("bad f32 ter".into())) })),
        [Value::F64(a), Value::F64(b), Value::F64(c)] => Ok(Value::F64(match op { MathOp::Clamp => a.max(*b).min(*c), MathOp::Mix => *a + (*b - *a) * *c, MathOp::Smoothstep => { let t = ((*c - *a) / (*b - *a)).max(0.0).min(1.0); t * t * (3.0 - 2.0 * t) } _ => return Err(EvalError::TypeError("bad f64 ter".into())) })),
        [Value::I32(x)] if op == MathOp::Abs => Ok(Value::I32(x.wrapping_abs())), [Value::I64(x)] if op == MathOp::Abs => Ok(Value::I64(x.wrapping_abs())),
        [Value::I32(a), Value::I32(b)] => Ok(Value::I32(if op == MathOp::Min { (*a).min(*b) } else { (*a).max(*b) })), [Value::I64(a), Value::I64(b)] => Ok(Value::I64(if op == MathOp::Min { (*a).min(*b) } else { (*a).max(*b) })),
        [Value::U32(a), Value::U32(b)] => Ok(Value::U32(if op == MathOp::Min { (*a).min(*b) } else { (*a).max(*b) })), [Value::U64(a), Value::U64(b)] => Ok(Value::U64(if op == MathOp::Min { (*a).min(*b) } else { (*a).max(*b) })), [Value::U8(a), Value::U8(b)] => Ok(Value::U8(if op == MathOp::Min { (*a).min(*b) } else { (*a).max(*b) })),
        [Value::I32(x), Value::I32(l), Value::I32(h)] if op == MathOp::Clamp => Ok(Value::I32((*x).max(*l).min(*h))), [Value::I64(x), Value::I64(l), Value::I64(h)] if op == MathOp::Clamp => Ok(Value::I64((*x).max(*l).min(*h))),
        [Value::U32(x), Value::U32(l), Value::U32(h)] if op == MathOp::Clamp => Ok(Value::U32((*x).max(*l).min(*h))), [Value::U64(x), Value::U64(l), Value::U64(h)] if op == MathOp::Clamp => Ok(Value::U64((*x).max(*l).min(*h))), [Value::U8(x), Value::U8(l), Value::U8(h)] if op == MathOp::Clamp => Ok(Value::U8((*x).max(*l).min(*h))),
        _ => Err(EvalError::TypeError(format!("unsupported intrinsic `{}`", op.name()))),
    }
}

fn val_to_i128(v: &Value) -> Result<i128, EvalError> {
    match *v {
        Value::I32(x) => Ok(x as i128), Value::I64(x) => Ok(x as i128), Value::U32(x) => Ok(x as i128),
        Value::U64(x) => Ok(x as i128), Value::U8(x) => Ok(x as i128),
        _ => Err(EvalError::TypeError("expected integer bound".into())),
    }
}

fn i128_to_prim_val(v: i128, ty: PrimType) -> Value {
    match ty {
        PrimType::I32 => Value::I32(v as i32), PrimType::I64 => Value::I64(v as i64),
        PrimType::U32 => Value::U32(v as u32), PrimType::U64 => Value::U64(v as u64),
        PrimType::U8 => Value::U8(v as u8), _ => Value::I32(v as i32),
    }
}
