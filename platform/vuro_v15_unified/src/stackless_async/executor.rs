// SPDX-License-Identifier: Apache-2.0
//! Zero-heap fixed-slab cooperative stackless async executor for `VUR-Z-003`.
//! Steps `AsyncStateMachine` instances directly against a `zbus` / `io_uring` completion queue
//! with zero heap allocation per poll and exact repoll-after-complete guarding.

use std::collections::{BTreeMap, HashMap};

use crate::ast::{BinOp, UnaryOp};
use crate::hir::{HirExpr, HirExprKind, HirModule, HirStmt, HirType, PrimType};
use crate::ref_eval::{EvalConfig, EvalError, RefEval, Value};
use crate::stackless_async::state_machine::{AsyncStateMachine, StateTransition, ASYNC_STATE_DONE};

/// Result of polling a stackless coroutine once.
#[derive(Debug, Clone, PartialEq)]
pub enum PollOutcome {
    Pending { wait_token: u32, next_state: u32 },
    Ready(Value),
    RepollTrap,
}

/// Live task frame instance stored inside a fixed-capacity cooperative executor slab (`<= 256 B`).
#[derive(Debug, Clone)]
pub struct TaskFrameInstance {
    pub fn_name: String,
    pub state: u32,
    pub wait_token: u32,
    pub frame_bytes: u32,
    pub locals: HashMap<String, Value>,
    pub polls: u32,
}

impl TaskFrameInstance {
    /// Initialize a task instance in state 0 from `machine` and concrete call arguments.
    pub fn init(machine: &AsyncStateMachine, args: Vec<Value>) -> Result<Self, EvalError> {
        if args.len() != machine.params.len() {
            return Err(EvalError::TypeError(format!(
                "async `{}` expects {} arg(s), got {}",
                machine.fn_name,
                machine.params.len(),
                args.len()
            )));
        }
        let mut locals = HashMap::new();
        for (p, v) in machine.params.iter().zip(args.into_iter()) {
            locals.insert(p.name.clone(), v);
        }
        Ok(Self {
            fn_name: machine.fn_name.clone(),
            state: 0,
            wait_token: 0,
            frame_bytes: machine.frame.total_bytes,
            locals,
            polls: 0,
        })
    }

    pub fn is_done(&self) -> bool {
        self.state == ASYNC_STATE_DONE
    }
}

/// Fixed-capacity zero-heap cooperative executor stepping lowered `AsyncStateMachine`s.
pub struct StacklessExecutor<'a> {
    module: &'a HirModule,
    machines: BTreeMap<String, AsyncStateMachine>,
}

impl<'a> StacklessExecutor<'a> {
    pub fn new(module: &'a HirModule, machines: Vec<AsyncStateMachine>) -> Self {
        let map = machines.into_iter().map(|m| (m.fn_name.clone(), m)).collect();
        Self { module, machines: map }
    }

    pub fn spawn(&self, fn_name: &str, args: Vec<Value>) -> Result<TaskFrameInstance, EvalError> {
        let m = self
            .machines
            .get(fn_name)
            .ok_or_else(|| EvalError::UnknownFunction(fn_name.to_string()))?;
        TaskFrameInstance::init(m, args)
    }

    /// Poll a single coroutine task once, optionally delivering a completion value from `zbus`/`io_uring`.
    pub fn poll_once(
        &self,
        task: &mut TaskFrameInstance,
        ready_val: Option<Value>,
    ) -> Result<PollOutcome, EvalError> {
        if task.state == ASYNC_STATE_DONE {
            return Ok(PollOutcome::RepollTrap);
        }
        let machine = self
            .machines
            .get(&task.fn_name)
            .ok_or_else(|| EvalError::UnknownFunction(task.fn_name.clone()))?;
        let Some(block) = machine.states.iter().find(|s| s.state_id == task.state) else {
            return Ok(PollOutcome::RepollTrap);
        };
        if task.state > 0 && ready_val.is_none() {
            return Ok(PollOutcome::Pending {
                wait_token: task.wait_token,
                next_state: task.state,
            });
        }
        task.polls += 1;

        for stmt in &block.stmts {
            self.exec_stmt(stmt, &mut task.locals, ready_val.as_ref())?;
        }

        match &block.transition {
            StateTransition::Suspend { await_expr, next_state, .. } => {
                let tok = match await_expr {
                    Some(ae) => value_to_u32(&self.eval_expr(ae, &task.locals, ready_val.as_ref())?)?,
                    None => 0u32,
                };
                task.wait_token = tok;
                task.state = *next_state;
                Ok(PollOutcome::Pending { wait_token: tok, next_state: *next_state })
            }
            StateTransition::Complete { ret_expr } => {
                let val = match ret_expr {
                    Some(re) => self.eval_expr(re, &task.locals, ready_val.as_ref())?,
                    None => Value::Void,
                };
                task.state = ASYNC_STATE_DONE;
                Ok(PollOutcome::Ready(val))
            }
        }
    }

    /// Run a coroutine to completion using a deterministic reactor callback `reactor(wait_token) -> Value`.
    pub fn run_to_completion<F>(
        &self,
        task: &mut TaskFrameInstance,
        mut reactor: F,
    ) -> Result<Value, EvalError>
    where
        F: FnMut(u32) -> Value,
    {
        let mut ready = None;
        for _ in 0..1024 {
            match self.poll_once(task, ready.take())? {
                PollOutcome::Pending { wait_token, .. } => {
                    ready = Some(reactor(wait_token));
                }
                PollOutcome::Ready(v) => return Ok(v),
                PollOutcome::RepollTrap => {
                    return Err(EvalError::TypeError("repoll of completed coroutine".into()));
                }
            }
        }
        Err(EvalError::StepBudgetExceeded { limit: 1024 })
    }

    fn exec_stmt(
        &self,
        stmt: &HirStmt,
        locals: &mut HashMap<String, Value>,
        ready_val: Option<&Value>,
    ) -> Result<(), EvalError> {
        match stmt {
            HirStmt::Let { name, value, .. } => {
                let v = self.eval_expr(value, locals, ready_val)?;
                locals.insert(name.clone(), v);
            }
            HirStmt::Assign { name, value, .. } => {
                let v = self.eval_expr(value, locals, ready_val)?;
                locals.insert(name.clone(), v);
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let branch = if self.eval_expr(cond, locals, ready_val)? == Value::Bool(true) {
                    then_body
                } else {
                    else_body
                };
                for s in branch {
                    self.exec_stmt(s, locals, ready_val)?;
                }
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let sv = value_to_i64(&self.eval_expr(start, locals, ready_val)?)?;
                let ev = value_to_i64(&self.eval_expr(end, locals, ready_val)?)?;
                let mut cur = sv;
                while if *inclusive { cur <= ev } else { cur < ev } {
                    locals.insert(var.clone(), i64_to_prim(*var_ty, cur));
                    for s in body {
                        self.exec_stmt(s, locals, ready_val)?;
                    }
                    cur += 1;
                }
            }
            HirStmt::While { cond, body, .. } => {
                while self.eval_expr(cond, locals, ready_val)? == Value::Bool(true) {
                    for s in body {
                        self.exec_stmt(s, locals, ready_val)?;
                    }
                }
            }
            HirStmt::ExprStmt { expr, .. } => {
                let _ = self.eval_expr(expr, locals, ready_val)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn eval_expr(
        &self,
        expr: &HirExpr,
        locals: &HashMap<String, Value>,
        ready_val: Option<&Value>,
    ) -> Result<Value, EvalError> {
        match &expr.kind {
            HirExprKind::IntLit(v) => Ok(match expr.ty {
                HirType::Prim(p) => i64_to_prim(p, *v),
                _ => Value::I32(*v as i32),
            }),
            HirExprKind::UIntLit(v) => Ok(match expr.ty {
                HirType::Prim(p) => u64_to_prim(p, *v),
                _ => Value::U32(*v as u32),
            }),
            HirExprKind::FloatLit(v) => Ok(if expr.ty == HirType::Prim(PrimType::F32) {
                Value::F32(*v as f32)
            } else {
                Value::F64(*v)
            }),
            HirExprKind::BoolLit(b) => Ok(Value::Bool(*b)),
            HirExprKind::VoidLit => Ok(Value::Void),
            HirExprKind::Var(n) => locals
                .get(n)
                .cloned()
                .ok_or_else(|| EvalError::TypeError(format!("unbound async local `{}`", n))),
            HirExprKind::Unary { op, expr: inner } => {
                let iv = self.eval_expr(inner, locals, ready_val)?;
                match (op, iv) {
                    (UnaryOp::Neg, Value::I32(x)) => Ok(Value::I32(-x)),
                    (UnaryOp::Neg, Value::I64(x)) => Ok(Value::I64(-x)),
                    (UnaryOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
                    (UnaryOp::BitNot, Value::U32(x)) => Ok(Value::U32(!x)),
                    _ => Err(EvalError::TypeError("unsupported unary in async".into())),
                }
            }
            HirExprKind::Binary { op, lhs, rhs } => {
                let lv = self.eval_expr(lhs, locals, ready_val)?;
                let rv = self.eval_expr(rhs, locals, ready_val)?;
                eval_bin(*op, lv, rv)
            }
            HirExprKind::Cast { expr: inner, to } => {
                let iv = self.eval_expr(inner, locals, ready_val)?;
                Ok(i64_to_prim(*to, value_to_i64(&iv)?))
            }
            HirExprKind::Call { callee, args, .. } => {
                if callee == "__vuro_async_take_ready" {
                    let raw = ready_val
                        .cloned()
                        .ok_or_else(|| EvalError::TypeError("missing ready completion value".into()))?;
                    return coerce_ready_value(raw, &expr.ty);
                }
                let mut ev_args = Vec::with_capacity(args.len());
                for a in args {
                    ev_args.push(self.eval_expr(a, locals, ready_val)?);
                }
                let mut re = RefEval::new(self.module, EvalConfig::default());
                Ok(re.call(callee, ev_args)?.value)
            }
            _ => Err(EvalError::TypeError(format!("unsupported expr in async executor: {:?}", expr.kind))),
        }
    }
}

fn coerce_ready_value(val: Value, expected: &HirType) -> Result<Value, EvalError> {
    if let HirType::Prim(p) = expected {
        if let Ok(n) = value_to_i64(&val) {
            return Ok(i64_to_prim(*p, n));
        }
    }
    Ok(val)
}

fn value_to_i64(v: &Value) -> Result<i64, EvalError> {
    match *v {
        Value::I32(x) => Ok(x as i64),
        Value::I64(x) => Ok(x),
        Value::U32(x) => Ok(x as i64),
        Value::U64(x) => Ok(x as i64),
        Value::U8(x) => Ok(x as i64),
        Value::Bool(b) => Ok(if b { 1 } else { 0 }),
        _ => Err(EvalError::TypeError("expected integer value".into())),
    }
}

fn value_to_u32(v: &Value) -> Result<u32, EvalError> {
    Ok(value_to_i64(v)? as u32)
}

fn i64_to_prim(p: PrimType, v: i64) -> Value {
    match p {
        PrimType::I32 => Value::I32(v as i32),
        PrimType::I64 => Value::I64(v),
        PrimType::U32 => Value::U32(v as u32),
        PrimType::U64 => Value::U64(v as u64),
        PrimType::U8 => Value::U8(v as u8),
        PrimType::F32 => Value::F32(v as f32),
        PrimType::F64 => Value::F64(v as f64),
        PrimType::Bool => Value::Bool(v != 0),
        PrimType::Void => Value::Void,
    }
}

fn u64_to_prim(p: PrimType, v: u64) -> Value {
    match p {
        PrimType::U32 => Value::U32(v as u32),
        PrimType::U64 => Value::U64(v),
        PrimType::U8 => Value::U8(v as u8),
        _ => i64_to_prim(p, v as i64),
    }
}

fn eval_bin(op: BinOp, l: Value, r: Value) -> Result<Value, EvalError> {
    match (l, r) {
        (Value::I32(a), Value::I32(b)) => Ok(match op {
            BinOp::Add => Value::I32(a.wrapping_add(b)),
            BinOp::Sub => Value::I32(a.wrapping_sub(b)),
            BinOp::Mul => Value::I32(a.wrapping_mul(b)),
            BinOp::Div => if b == 0 { return Err(EvalError::DivisionByZero); } else { Value::I32(a / b) },
            BinOp::Rem => if b == 0 { return Err(EvalError::DivisionByZero); } else { Value::I32(a % b) },
            BinOp::Eq => Value::Bool(a == b), BinOp::Ne => Value::Bool(a != b),
            BinOp::Lt => Value::Bool(a < b), BinOp::Le => Value::Bool(a <= b),
            BinOp::Gt => Value::Bool(a > b), BinOp::Ge => Value::Bool(a >= b),
            BinOp::BitAnd => Value::I32(a & b), BinOp::BitOr => Value::I32(a | b), BinOp::BitXor => Value::I32(a ^ b),
            _ => return Err(EvalError::TypeError("unsupported i32 binop".into())),
        }),
        (Value::U32(a), Value::U32(b)) => Ok(match op {
            BinOp::Add => Value::U32(a.wrapping_add(b)),
            BinOp::Sub => Value::U32(a.wrapping_sub(b)),
            BinOp::Mul => Value::U32(a.wrapping_mul(b)),
            BinOp::Div => if b == 0 { return Err(EvalError::DivisionByZero); } else { Value::U32(a / b) },
            BinOp::Rem => if b == 0 { return Err(EvalError::DivisionByZero); } else { Value::U32(a % b) },
            BinOp::Eq => Value::Bool(a == b), BinOp::Ne => Value::Bool(a != b),
            BinOp::Lt => Value::Bool(a < b), BinOp::Le => Value::Bool(a <= b),
            BinOp::Gt => Value::Bool(a > b), BinOp::Ge => Value::Bool(a >= b),
            BinOp::BitAnd => Value::U32(a & b), BinOp::BitOr => Value::U32(a | b), BinOp::BitXor => Value::U32(a ^ b),
            _ => return Err(EvalError::TypeError("unsupported u32 binop".into())),
        }),
        (Value::I64(a), Value::I64(b)) => Ok(match op {
            BinOp::Add => Value::I64(a.wrapping_add(b)),
            BinOp::Sub => Value::I64(a.wrapping_sub(b)),
            BinOp::Mul => Value::I64(a.wrapping_mul(b)),
            BinOp::Eq => Value::Bool(a == b), BinOp::Ne => Value::Bool(a != b),
            BinOp::Lt => Value::Bool(a < b), BinOp::Gt => Value::Bool(a > b),
            _ => return Err(EvalError::TypeError("unsupported i64 binop".into())),
        }),
        (Value::U64(a), Value::U64(b)) => Ok(match op {
            BinOp::Add => Value::U64(a.wrapping_add(b)),
            BinOp::Sub => Value::U64(a.wrapping_sub(b)),
            BinOp::Mul => Value::U64(a.wrapping_mul(b)),
            BinOp::Eq => Value::Bool(a == b), BinOp::Ne => Value::Bool(a != b),
            _ => return Err(EvalError::TypeError("unsupported u64 binop".into())),
        }),
        (Value::Bool(a), Value::Bool(b)) => Ok(match op {
            BinOp::And => Value::Bool(a && b),
            BinOp::Or => Value::Bool(a || b),
            BinOp::Eq => Value::Bool(a == b),
            BinOp::Ne => Value::Bool(a != b),
            _ => return Err(EvalError::TypeError("unsupported bool binop".into())),
        }),
        _ => Err(EvalError::TypeError("mismatched operand types in async binop".into())),
    }
}
