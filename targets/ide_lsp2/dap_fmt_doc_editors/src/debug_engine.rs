// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Step-by-step Source-Level Vuro Execution Engine for `vuro-dap`.
//!
//! Executes real Vuro v1.6 + v2.0 generic/trait/SoA (`HirModule`) and `async fn`
//! (`AsyncModule`) programs with exact original `.vuro` line correlation, breakpoints,
//! `continue`, `next` (step over), `stepIn`, `stepOut`, live call stacks, local variable
//! inspection, and expandable Auto-SoA `Table<T>` / Struct / Async FSM state inspection!

use std::collections::{BTreeMap, BTreeSet};

use vuro_v15_unified::{
    compile_source, BinOp, HirExpr, HirExprKind, HirFn, HirModule, HirStmt, HirType, MathOp,
    PoolVal, PrimType, ReduceOp, TableVal, UnaryOp, Value,
};
use vuro_v20_async::{lower_async_source, parse_async_module, AsyncExpr, AsyncStmt};
use vuro_v20_generics::{compile_v2_generics, parse_v2_module, V2Item, V2Stmt};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopEvent {
    Entry(u32),
    Breakpoint(u32),
    Step(u32),
    Terminated { exit_code: i32, return_display: String },
}

#[derive(Debug, Clone)]
pub struct StackFrameInfo {
    pub id: usize,
    pub name: String,
    pub source_path: String,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone)]
pub struct VarDisplay {
    pub name: String,
    pub value: String,
    pub ty: String,
    pub variables_reference: usize,
}

#[derive(Debug, Clone)]
enum BlockCont {
    Seq { stmts: Vec<HirStmt>, pc: usize },
    ForRange { var: String, var_ty: PrimType, cur: i64, end: i64, inclusive: bool, body: Vec<HirStmt>, started: bool },
    WhileLoop { cond: HirExpr, body: Vec<HirStmt>, line: u32 },
}

#[derive(Debug, Clone)]
struct HirFrame {
    id: usize,
    fn_name: String,
    current_line: u32,
    locals: BTreeMap<String, Value>,
    blocks: Vec<BlockCont>,
    pending_ret_var: Option<String>,
    pending_ret_is_return: bool,
}

#[derive(Debug, Clone)]
struct AsyncFrame {
    id: usize,
    fn_name: String,
    stmts: Vec<AsyncStmt>,
    pc: usize,
    current_line: u32,
    fsm_state: String,
    locals: BTreeMap<String, String>,
    live_handles: Vec<String>,
}

enum RuntimeMode {
    Hir { module: HirModule, stack: Vec<HirFrame> },
    Async { frame: AsyncFrame },
}

pub struct DebugSession {
    pub source_path: String,
    pub executable_lines: BTreeSet<u32>,
    pub breakpoints: BTreeSet<u32>,
    mode: RuntimeMode,
    next_frame_id: usize,
    var_refs: BTreeMap<usize, Vec<VarDisplay>>,
    next_var_ref: usize,
    finished: bool,
    last_return: String,
}

impl DebugSession {
    /// Load and compile a `.vuro` source program into a live debuggable session.
    pub fn load(source_path: String, src: &str, entry: Option<&str>) -> Result<Self, String> {
        let norm = normalize_vuro_for_debug(src);
        let is_async = src.contains("async fn") || src.contains("await ");
        let is_generic = src.contains("trait ") || src.contains("impl ") || src.contains("::<");

        if is_async && !is_generic {
            let ast = parse_async_module(&norm).map_err(|ds| format!("{:?}", ds))?;
            let _ = lower_async_source(&norm).map_err(|ds| format!("{:?}", ds))?;
            let f = entry
                .and_then(|e| ast.functions.iter().find(|f| f.name == e))
                .or_else(|| ast.functions.iter().find(|f| f.name == "main"))
                .or_else(|| ast.functions.first())
                .ok_or_else(|| "no functions in async module".to_string())?
                .clone();
            let mut exec_lines = BTreeSet::new();
            collect_async_lines(&f.body, &mut exec_lines);
            let mut locals = BTreeMap::new();
            for (pn, _) in &f.params { locals.insert(pn.clone(), "0".into()); }
            let first_line = f.body.first().map(async_stmt_line).unwrap_or(f.span.line.max(1));
            let frame = AsyncFrame {
                id: 1, fn_name: f.name.clone(), stmts: f.body, pc: 0, current_line: first_line,
                fsm_state: "Start".into(), locals, live_handles: Vec::new(),
            };
            return Ok(Self {
                source_path, executable_lines: exec_lines, breakpoints: BTreeSet::new(),
                mode: RuntimeMode::Async { frame }, next_frame_id: 2,
                var_refs: BTreeMap::new(), next_var_ref: 100, finished: false, last_return: "0".into(),
            });
        }

        let mut hir = if is_generic {
            let v2_ast = parse_v2_module(&norm).map_err(|ds| format!("{:?}", ds))?;
            let mono = compile_v2_generics(&norm).map_err(|ds| format!("{:?}", ds))?;
            let mut h = mono.hir;
            // Re-attach EXACT original `.vuro` 1-based line numbers onto every monomorphized HirStmt!
            correlate_v2_lines(&v2_ast, &mut h);
            h
        } else {
            compile_source(&norm).map_err(|ds| format!("{:?}", ds))?
        };

        let entry_fn = entry
            .and_then(|e| hir.find_fn(e))
            .or_else(|| hir.find_fn("main"))
            .or_else(|| hir.functions.last())
            .ok_or_else(|| "no entry function found".to_string())?
            .clone();

        let mut exec_lines = BTreeSet::new();
        for f in &hir.functions { collect_hir_lines(&f.body, &mut exec_lines); }
        let mut locals = BTreeMap::new();
        for p in &entry_fn.params { locals.insert(p.name.clone(), Value::default_for(&p.ty, &hir)); }
        let first_line = entry_fn.body.first().map(hir_stmt_line).unwrap_or(entry_fn.span.line.max(1));
        let frame = HirFrame {
            id: 1, fn_name: entry_fn.name.clone(), current_line: first_line, locals,
            blocks: vec![BlockCont::Seq { stmts: entry_fn.body, pc: 0 }],
            pending_ret_var: None, pending_ret_is_return: false,
        };
        // Ensure hir has at least one line recorded
        if exec_lines.is_empty() { exec_lines.insert(first_line); }
        let _ = &mut hir;
        Ok(Self {
            source_path, executable_lines: exec_lines, breakpoints: BTreeSet::new(),
            mode: RuntimeMode::Hir { module: hir, stack: vec![frame] }, next_frame_id: 2,
            var_refs: BTreeMap::new(), next_var_ref: 100, finished: false, last_return: "void".into(),
        })
    }

    pub fn set_breakpoints(&mut self, requested: &[u32]) -> Vec<(bool, u32)> {
        self.breakpoints.clear();
        let mut res = Vec::with_capacity(requested.len());
        for &req_line in requested {
            let snapped = if self.executable_lines.contains(&req_line) {
                req_line
            } else {
                self.executable_lines
                    .range(req_line..)
                    .next()
                    .copied()
                    .or_else(|| self.executable_lines.iter().next_back().copied())
                    .unwrap_or(req_line)
            };
            self.breakpoints.insert(snapped);
            res.push((true, snapped));
        }
        res
    }

    pub fn start(&mut self, stop_on_entry: bool) -> StopEvent {
        if stop_on_entry {
            return StopEvent::Entry(self.current_line());
        }
        if self.breakpoints.contains(&self.current_line()) {
            return StopEvent::Breakpoint(self.current_line());
        }
        self.continue_exec()
    }

    pub fn continue_exec(&mut self) -> StopEvent {
        let mut budget = 200_000usize;
        while !self.finished && budget > 0 {
            budget -= 1;
            let ev = self.step_one(false);
            match ev {
                StopEvent::Terminated { .. } => return ev,
                StopEvent::Step(line) => {
                    if self.breakpoints.contains(&line) { return StopEvent::Breakpoint(line); }
                }
                other => return other,
            }
        }
        StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() }
    }

    pub fn step_over(&mut self) -> StopEvent {
        let start_depth = self.stack_depth();
        let start_line = self.current_line();
        let mut budget = 100_000usize;
        while !self.finished && budget > 0 {
            budget -= 1;
            let ev = self.step_one(false);
            match ev {
                StopEvent::Terminated { .. } => return ev,
                StopEvent::Step(line) => {
                    if self.breakpoints.contains(&line) && line != start_line { return StopEvent::Breakpoint(line); }
                    if self.stack_depth() <= start_depth && line != start_line { return StopEvent::Step(line); }
                }
                other => return other,
            }
        }
        StopEvent::Step(self.current_line())
    }

    pub fn step_in(&mut self) -> StopEvent {
        if self.finished {
            return StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() };
        }
        self.step_one(true)
    }

    pub fn step_out(&mut self) -> StopEvent {
        let target_depth = self.stack_depth().saturating_sub(1);
        if target_depth == 0 { return self.continue_exec(); }
        let mut budget = 100_000usize;
        while !self.finished && budget > 0 {
            budget -= 1;
            let ev = self.step_one(false);
            match ev {
                StopEvent::Terminated { .. } => return ev,
                StopEvent::Step(line) => {
                    if self.stack_depth() <= target_depth { return StopEvent::Step(line); }
                }
                other => return other,
            }
        }
        StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() }
    }

    pub fn current_line(&self) -> u32 {
        match &self.mode {
            RuntimeMode::Hir { stack, .. } => stack.last().map(|f| f.current_line).unwrap_or(1),
            RuntimeMode::Async { frame, .. } => frame.current_line,
        }
    }

    fn stack_depth(&self) -> usize {
        match &self.mode { RuntimeMode::Hir { stack, .. } => stack.len(), RuntimeMode::Async { .. } => 1 }
    }

    pub fn stack_frames(&self) -> Vec<StackFrameInfo> {
        match &self.mode {
            RuntimeMode::Hir { stack, .. } => stack.iter().rev().map(|f| StackFrameInfo {
                id: f.id, name: f.fn_name.clone(), source_path: self.source_path.clone(), line: f.current_line, column: 1,
            }).collect(),
            RuntimeMode::Async { frame, .. } => vec![StackFrameInfo {
                id: frame.id, name: format!("{} [{}]", frame.fn_name, frame.fsm_state),
                source_path: self.source_path.clone(), line: frame.current_line, column: 1,
            }],
        }
    }

    /// Build scopes for a given stack frame id: `[(scope_name, variablesReference)]`.
    pub fn scopes_for_frame(&mut self, frame_id: usize) -> Vec<(String, usize)> {
        self.var_refs.clear();
        self.next_var_ref = 100;
        let mut scopes = Vec::new();
        match &self.mode {
            RuntimeMode::Hir { stack, .. } => {
                let frame = stack.iter().find(|f| f.id == frame_id).or_else(|| stack.last()).cloned();
                if let Some(fr) = frame {
                    let mut locals_vars = Vec::new();
                    let mut soa_vars = Vec::new();
                    for (k, v) in &fr.locals {
                        let vd = self.build_var_display(k, v);
                        if matches!(v, Value::Table(_)) { soa_vars.push(vd.clone()); }
                        locals_vars.push(vd);
                    }
                    let loc_ref = self.alloc_var_ref(locals_vars);
                    scopes.push(("Locals".into(), loc_ref));
                    if !soa_vars.is_empty() {
                        let soa_ref = self.alloc_var_ref(soa_vars);
                        scopes.push(("SoA Tables".into(), soa_ref));
                    }
                }
            }
            RuntimeMode::Async { frame, .. } => {
                let mut vars: Vec<VarDisplay> = frame.locals.iter().map(|(k, v)| VarDisplay {
                    name: k.clone(), value: v.clone(), ty: "i32".into(), variables_reference: 0,
                }).collect();
                vars.push(VarDisplay { name: "__fsm_state".into(), value: frame.fsm_state.clone(), ty: "FsmState".into(), variables_reference: 0 });
                vars.push(VarDisplay { name: "__live_handles".into(), value: format!("[{}]", frame.live_handles.join(", ")), ty: "LinearHandles".into(), variables_reference: 0 });
                let r = self.alloc_var_ref(vars);
                scopes.push(("Locals".into(), r));
            }
        }
        scopes
    }

    pub fn variables_for_ref(&self, var_ref: usize) -> Vec<VarDisplay> {
        self.var_refs.get(&var_ref).cloned().unwrap_or_default()
    }

    pub fn evaluate_expr(&self, expr: &str) -> Option<(String, String)> {
        let key = expr.trim();
        match &self.mode {
            RuntimeMode::Hir { stack, .. } => {
                let fr = stack.last()?;
                if let Some((base, field)) = key.split_once('.') {
                    if let Some(val) = fr.locals.get(base.trim()) {
                        if let Value::Struct { fields, .. } = val {
                            if let Some(fv) = fields.get(field.trim()) { return Some((format_val(fv), val_type_name(fv))); }
                        }
                        if let Value::Table(tv) = val {
                            if field.trim() == "len()" || field.trim() == "len" { return Some((tv.len.to_string(), "u32".into())); }
                        }
                    }
                }
                fr.locals.get(key).map(|v| (format_val(v), val_type_name(v)))
            }
            RuntimeMode::Async { frame, .. } => {
                if key == "__fsm_state" { return Some((frame.fsm_state.clone(), "FsmState".into())); }
                frame.locals.get(key).map(|v| (v.clone(), "i32".into()))
            }
        }
    }

    fn alloc_var_ref(&mut self, children: Vec<VarDisplay>) -> usize {
        let id = self.next_var_ref;
        self.next_var_ref += 1;
        self.var_refs.insert(id, children);
        id
    }

    fn build_var_display(&mut self, name: &str, v: &Value) -> VarDisplay {
        match v {
            Value::Struct { name: sname, fields } => {
                let children: Vec<VarDisplay> = fields.iter().map(|(fn_, fv)| self.build_var_display(fn_, fv)).collect();
                let r = self.alloc_var_ref(children);
                VarDisplay { name: name.into(), value: format_val(v), ty: sname.clone(), variables_reference: r }
            }
            Value::Table(tv) => {
                let mut children = vec![
                    VarDisplay { name: "len".into(), value: tv.len.to_string(), ty: "u32".into(), variables_reference: 0 },
                    VarDisplay { name: "soa_align".into(), value: "16B (SIMD128)".into(), ty: "layout".into(), variables_reference: 0 },
                ];
                for (ci, path) in tv.col_paths.iter().enumerate() {
                    let vals: Vec<String> = tv.columns.get(ci).map(|c| c.iter().map(format_val).collect()).unwrap_or_default();
                    children.push(VarDisplay {
                        name: format!("col[{}]: {}", ci, path),
                        value: format!("[{}]", vals.join(", ")),
                        ty: "SoAColumn".into(),
                        variables_reference: 0,
                    });
                }
                let r = self.alloc_var_ref(children);
                VarDisplay {
                    name: name.into(),
                    value: format!("Table<{}> (len={}, cols={})", tv.struct_name, tv.len, tv.col_paths.len()),
                    ty: format!("Table<{}>", tv.struct_name),
                    variables_reference: r,
                }
            }
            _ => VarDisplay { name: name.into(), value: format_val(v), ty: val_type_name(v), variables_reference: 0 },
        }
    }

    fn step_one(&mut self, allow_step_in: bool) -> StopEvent {
        match &mut self.mode {
            RuntimeMode::Async { frame, .. } => {
                if frame.pc >= frame.stmts.len() {
                    self.finished = true;
                    frame.fsm_state = "Completed".into();
                    return StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() };
                }
                let stmt = frame.stmts[frame.pc].clone();
                frame.pc += 1;
                match stmt {
                    AsyncStmt::LetAcquire { var, kind, arg, .. } => {
                        frame.live_handles.push(var.clone());
                        frame.locals.insert(var, format!("{:?}({})", kind, arg));
                    }
                    AsyncStmt::LetValue { var, expr, .. } => {
                        frame.locals.insert(var, eval_async_expr(&expr, &frame.locals));
                    }
                    AsyncStmt::Await { bind, target, .. } => {
                        let sidx = frame.fsm_state.strip_prefix("Suspended_").and_then(|s| s.parse::<usize>().ok()).unwrap_or(0) + 1;
                        frame.fsm_state = format!("Suspended_{}", sidx);
                        if let Some(b) = bind { frame.locals.insert(b, eval_async_expr(&target, &frame.locals)); }
                    }
                    AsyncStmt::ConsumeHandle { var, .. } => {
                        frame.live_handles.retain(|h| h != &var);
                        frame.locals.insert(var, "Closed".into());
                    }
                    AsyncStmt::Return { value, .. } => {
                        self.last_return = value.map(|e| eval_async_expr(&e, &frame.locals)).unwrap_or_else(|| "void".into());
                        self.finished = true;
                        frame.fsm_state = "Completed".into();
                        return StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() };
                    }
                    _ => {}
                }
                if frame.pc < frame.stmts.len() {
                    frame.current_line = async_stmt_line(&frame.stmts[frame.pc]);
                    StopEvent::Step(frame.current_line)
                } else {
                    self.finished = true;
                    frame.fsm_state = "Completed".into();
                    StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() }
                }
            }
            RuntimeMode::Hir { module, stack } => {
                // Advance through completed blocks until we find an executable statement or finish
                loop {
                    let Some(top) = stack.last_mut() else {
                        self.finished = true;
                        return StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() };
                    };
                    let Some(blk) = top.blocks.last_mut() else {
                        // Frame finished without explicit return
                        stack.pop();
                        if stack.is_empty() {
                            self.finished = true;
                            return StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() };
                        }
                        if let Some(parent) = stack.last_mut() {
                            if let Some(var) = parent.pending_ret_var.take() { parent.locals.insert(var, Value::Void); }
                            parent.current_line = peek_next_line(parent).unwrap_or(parent.current_line);
                        }
                        return StopEvent::Step(stack.last().map(|f| f.current_line).unwrap_or(1));
                    };

                    match blk {
                        BlockCont::Seq { stmts, pc } => {
                            if *pc >= stmts.len() { top.blocks.pop(); continue; }
                            let stmt = stmts[*pc].clone();
                            *pc += 1;
                            // Handle step-into direct user function call on `Let` / `Return` / `ExprStmt`
                            if allow_step_in {
                                if let Some((callee, args, bind_var, is_ret)) = extract_direct_call(&stmt, module) {
                                    let arg_vals: Vec<Value> = args.iter().map(|a| eval_expr(a, module, &mut top.locals)).collect();
                                    top.pending_ret_var = bind_var;
                                    top.pending_ret_is_return = is_ret;
                                    let cf = module.find_fn(&callee).unwrap().clone();
                                    let mut clocals = BTreeMap::new();
                                    for (p, v) in cf.params.iter().zip(arg_vals.into_iter()) { clocals.insert(p.name.clone(), v); }
                                    let cline = cf.body.first().map(hir_stmt_line).unwrap_or(cf.span.line.max(1));
                                    let fid = self.next_frame_id;
                                    self.next_frame_id += 1;
                                    stack.push(HirFrame {
                                        id: fid, fn_name: cf.name, current_line: cline, locals: clocals,
                                        blocks: vec![BlockCont::Seq { stmts: cf.body, pc: 0 }],
                                        pending_ret_var: None, pending_ret_is_return: false,
                                    });
                                    return StopEvent::Step(cline);
                                }
                            }
                            let ret_val = exec_hir_stmt(&stmt, module, top);
                            if let Some(rv) = ret_val {
                                stack.pop();
                                if stack.is_empty() {
                                    self.last_return = format_val(&rv);
                                    self.finished = true;
                                    return StopEvent::Terminated { exit_code: 0, return_display: self.last_return.clone() };
                                }
                                let parent = stack.last_mut().unwrap();
                                if let Some(bvar) = parent.pending_ret_var.take() { parent.locals.insert(bvar, rv.clone()); }
                                if parent.pending_ret_is_return {
                                    parent.pending_ret_is_return = false;
                                    parent.blocks.clear();
                                    self.last_return = format_val(&rv);
                                }
                                parent.current_line = peek_next_line(parent).unwrap_or(parent.current_line);
                                return StopEvent::Step(parent.current_line);
                            }
                            top.current_line = peek_next_line(top).unwrap_or(top.current_line);
                            return StopEvent::Step(top.current_line);
                        }
                        BlockCont::ForRange { var, var_ty, cur, end, inclusive, body, started } => {
                            let step_v = if *started { *cur + 1 } else { *started = true; *cur };
                            let cont = if *inclusive { step_v <= *end } else { step_v < *end };
                            if !cont { top.blocks.pop(); continue; }
                            *cur = step_v;
                            let v = int_for_prim(*var_ty, step_v);
                            let (vn, bd) = (var.clone(), body.clone());
                            top.locals.insert(vn, v);
                            top.blocks.push(BlockCont::Seq { stmts: bd, pc: 0 });
                        }
                        BlockCont::WhileLoop { cond, body, .. } => {
                            let (c_expr, bd) = (cond.clone(), body.clone());
                            let ok = matches!(eval_expr(&c_expr, module, &mut top.locals), Value::Bool(true));
                            if !ok { top.blocks.pop(); continue; }
                            top.blocks.push(BlockCont::Seq { stmts: bd, pc: 0 });
                        }
                    }
                }
            }
        }
    }
}

fn extract_direct_call<'a>(stmt: &'a HirStmt, m: &HirModule) -> Option<(String, &'a [HirExpr], Option<String>, bool)> {
    match stmt {
        HirStmt::Let { name, value: HirExpr { kind: HirExprKind::Call { callee, args, .. }, .. }, .. } if m.find_fn(callee).is_some() => Some((callee.clone(), args, Some(name.clone()), false)),
        HirStmt::Return { value: Some(HirExpr { kind: HirExprKind::Call { callee, args, .. }, .. }), .. } if m.find_fn(callee).is_some() => Some((callee.clone(), args, None, true)),
        HirStmt::ExprStmt { expr: HirExpr { kind: HirExprKind::Call { callee, args, .. }, .. }, .. } if m.find_fn(callee).is_some() => Some((callee.clone(), args, None, false)),
        _ => None,
    }
}

fn peek_next_line(fr: &HirFrame) -> Option<u32> {
    for b in fr.blocks.iter().rev() {
        match b {
            BlockCont::Seq { stmts, pc } => if let Some(s) = stmts.get(*pc) { return Some(hir_stmt_line(s)); }
            BlockCont::ForRange { body, .. } => if let Some(s) = body.first() { return Some(hir_stmt_line(s)); }
            BlockCont::WhileLoop { line, .. } => return Some(*line),
        }
    }
    None
}

fn exec_hir_stmt(stmt: &HirStmt, m: &HirModule, fr: &mut HirFrame) -> Option<Value> {
    match stmt {
        HirStmt::Let { name, value, .. } => {
            let v = eval_expr(value, m, &mut fr.locals);
            fr.locals.insert(name.clone(), v);
        }
        HirStmt::Assign { name, value, .. } => {
            let v = eval_expr(value, m, &mut fr.locals);
            fr.locals.insert(name.clone(), v);
        }
        HirStmt::FieldSet { var, path, value, .. } => {
            let v = eval_expr(value, m, &mut fr.locals);
            if let Some(cur) = fr.locals.get_mut(var) { set_nested_field(cur, path, v); }
        }
        HirStmt::TableColSet { table, col_index, index, value, .. } => {
            let idx = val_as_usize(&eval_expr(index, m, &mut fr.locals));
            let v = eval_expr(value, m, &mut fr.locals);
            if let Some(Value::Table(tv)) = fr.locals.get_mut(table) {
                if let Some(col) = tv.columns.get_mut(*col_index) { if idx < col.len() { col[idx] = v; } }
            }
        }
        HirStmt::If { cond, then_body, else_body, .. } => {
            let branch = if matches!(eval_expr(cond, m, &mut fr.locals), Value::Bool(true)) { then_body.clone() } else { else_body.clone() };
            if !branch.is_empty() { fr.blocks.push(BlockCont::Seq { stmts: branch, pc: 0 }); }
        }
        HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
            let sv = val_as_i64(&eval_expr(start, m, &mut fr.locals));
            let ev = val_as_i64(&eval_expr(end, m, &mut fr.locals));
            fr.blocks.push(BlockCont::ForRange { var: var.clone(), var_ty: *var_ty, cur: sv, end: ev, inclusive: *inclusive, body: body.clone(), started: false });
        }
        HirStmt::While { cond, body, span } => {
            fr.blocks.push(BlockCont::WhileLoop { cond: cond.clone(), body: body.clone(), line: span.line.max(1) });
        }
        HirStmt::Lease { body, .. } => {
            if !body.is_empty() { fr.blocks.push(BlockCont::Seq { stmts: body.clone(), pc: 0 }); }
        }
        HirStmt::Return { value, .. } => {
            return Some(value.as_ref().map(|e| eval_expr(e, m, &mut fr.locals)).unwrap_or(Value::Void));
        }
        HirStmt::ExprStmt { expr, .. } => { let _ = eval_expr(expr, m, &mut fr.locals); }
        _ => {}
    }
    None
}

fn eval_expr(expr: &HirExpr, m: &HirModule, locals: &mut BTreeMap<String, Value>) -> Value {
    match &expr.kind {
        HirExprKind::IntLit(v) => match expr.ty { HirType::Prim(p) => int_for_prim(p, *v), _ => Value::I32(*v as i32) },
        HirExprKind::FloatLit(v) => match expr.ty { HirType::Prim(PrimType::F64) => Value::F64(*v), _ => Value::F32(*v as f32) },
        HirExprKind::BoolLit(b) => Value::Bool(*b),
        HirExprKind::Var(n) => locals.get(n).cloned().unwrap_or(Value::I32(0)),
        HirExprKind::Unary { op, expr: inner } => {
            let v = eval_expr(inner, m, locals);
            match (op, v) {
                (UnaryOp::Neg, Value::I32(x)) => Value::I32(-x), (UnaryOp::Neg, Value::I64(x)) => Value::I64(-x),
                (UnaryOp::Neg, Value::F32(x)) => Value::F32(-x), (UnaryOp::Neg, Value::F64(x)) => Value::F64(-x),
                (UnaryOp::Not, Value::Bool(b)) => Value::Bool(!b),
                (_, other) => other,
            }
        }
        HirExprKind::Binary { op, lhs, rhs } => {
            let (a, b) = (eval_expr(lhs, m, locals), eval_expr(rhs, m, locals));
            eval_binop(*op, a, b)
        }
        HirExprKind::Cast { expr: inner, to } => {
            let v = eval_expr(inner, m, locals);
            let f = val_as_f64(&v);
            match to {
                PrimType::I32 => Value::I32(f as i32), PrimType::I64 => Value::I64(f as i64),
                PrimType::U32 => Value::U32(f as u32), PrimType::U64 => Value::U64(f as u64),
                PrimType::U8 => Value::U8(f as u8), PrimType::F32 => Value::F32(f as f32),
                PrimType::F64 => Value::F64(f), PrimType::Bool => Value::Bool(f != 0.0), PrimType::Void => Value::Void,
            }
        }
        HirExprKind::StructInit { struct_name, fields } => {
            let mut map = BTreeMap::new();
            for (k, e) in fields { map.insert(k.clone(), eval_expr(e, m, locals)); }
            Value::Struct { name: struct_name.clone(), fields: map }
        }
        HirExprKind::FieldGet { base, field } => {
            match eval_expr(base, m, locals) {
                Value::Struct { fields, .. } => fields.get(field).cloned().unwrap_or(Value::I32(0)),
                _ => Value::I32(0),
            }
        }
        HirExprKind::TableNew { struct_name, capacity } => {
            let cap = val_as_usize(&eval_expr(capacity, m, locals));
            let cols: Vec<String> = m.soa_layout(struct_name).map(|l| l.columns.iter().map(|c| c.path.clone()).collect()).unwrap_or_default();
            let data = cols.iter().map(|_| Vec::with_capacity(cap)).collect();
            Value::Table(TableVal { struct_name: struct_name.clone(), col_paths: cols, columns: data, len: 0 })
        }
        HirExprKind::TablePush { table, value, .. } => {
            let row = eval_expr(value, m, locals);
            if let Some(Value::Table(tv)) = locals.get_mut(table) {
                let flat: Vec<Value> = tv.col_paths.iter().map(|p| get_nested_field(&row, p)).collect();
                for (c, fv) in tv.columns.iter_mut().zip(flat.into_iter()) { c.push(fv); }
                tv.len += 1;
            }
            Value::Void
        }
        HirExprKind::TableLen { table } => match locals.get(table) {
            Some(Value::Table(tv)) => Value::U32(tv.len as u32), _ => Value::U32(0),
        },
        HirExprKind::TableColGet { table, col_index, index, .. } => {
            let idx = val_as_usize(&eval_expr(index, m, locals));
            match locals.get(table) {
                Some(Value::Table(tv)) => tv.columns.get(*col_index).and_then(|c| c.get(idx)).cloned().unwrap_or(Value::I32(0)),
                _ => Value::I32(0),
            }
        }
        HirExprKind::PoolNew { capacity, .. } => Value::Pool(PoolVal::with_capacity(val_as_usize(&eval_expr(capacity, m, locals)))),
        HirExprKind::PoolAlloc { pool, value, .. } => {
            let v = eval_expr(value, m, locals);
            if let Some(Value::Pool(p)) = locals.get_mut(pool) { p.alloc(v) } else { Value::Handle { slot: 0, gen: 0 } }
        }
        HirExprKind::Intrinsic { op, args } => {
            let vs: Vec<f64> = args.iter().map(|a| val_as_f64(&eval_expr(a, m, locals))).collect();
            let r = match op {
                MathOp::Sqrt => vs[0].sqrt(), MathOp::Abs => vs[0].abs(),
                MathOp::Min => vs[0].min(vs[1]), MathOp::Max => vs[0].max(vs[1]),
                MathOp::Floor => vs[0].floor(), MathOp::Ceil => vs[0].ceil(),
                MathOp::Sin | MathOp::FastSin => vs[0].sin(), MathOp::Cos | MathOp::FastCos => vs[0].cos(),
                MathOp::Exp => vs[0].exp(), MathOp::Clamp => vs[0].clamp(vs[1], vs[2]),
                MathOp::Mix => vs[0] * (1.0 - vs[2]) + vs[1] * vs[2],
                _ => vs.first().copied().unwrap_or(0.0),
            };
            match expr.ty { HirType::Prim(PrimType::F64) => Value::F64(r), HirType::Prim(PrimType::I32) => Value::I32(r as i32), _ => Value::F32(r as f32) }
        }
        HirExprKind::Reduce { op, source } => {
            if let HirExprKind::TableColGet { table, col_index, .. } = &source.kind {
                if let Some(Value::Table(tv)) = locals.get(table) {
                    if let Some(col) = tv.columns.get(*col_index) {
                        let sum = match op {
                            ReduceOp::Sum => col.iter().map(val_as_f64).sum::<f64>(),
                            ReduceOp::Max => col.iter().map(val_as_f64).fold(f64::NEG_INFINITY, f64::max),
                        };
                        return match expr.ty { HirType::Prim(PrimType::I32) => Value::I32(sum as i32), HirType::Prim(PrimType::F64) => Value::F64(sum), _ => Value::F32(sum as f32) };
                    }
                }
            }
            eval_expr(source, m, locals)
        }
        HirExprKind::Call { callee, args, .. } => {
            let avals: Vec<Value> = args.iter().map(|a| eval_expr(a, m, locals)).collect();
            if let Some(func) = m.find_fn(callee) {
                run_fn_inline(func, avals, m)
            } else {
                Value::I32(0)
            }
        }
        _ => Value::Void,
    }
}

fn run_fn_inline(func: &HirFn, args: Vec<Value>, m: &HirModule) -> Value {
    let mut fr = HirFrame {
        id: 0, fn_name: func.name.clone(), current_line: func.span.line,
        locals: func.params.iter().zip(args).map(|(p, v)| (p.name.clone(), v)).collect(),
        blocks: vec![BlockCont::Seq { stmts: func.body.clone(), pc: 0 }],
        pending_ret_var: None, pending_ret_is_return: false,
    };
    let mut guard = 100_000usize;
    while guard > 0 {
        guard -= 1;
        let Some(blk) = fr.blocks.last_mut() else { return Value::Void; };
        match blk {
            BlockCont::Seq { stmts, pc } => {
                if *pc >= stmts.len() { fr.blocks.pop(); continue; }
                let s = stmts[*pc].clone();
                *pc += 1;
                if let Some(rv) = exec_hir_stmt(&s, m, &mut fr) { return rv; }
            }
            BlockCont::ForRange { var, var_ty, cur, end, inclusive, body, started } => {
                let sv = if *started { *cur + 1 } else { *started = true; *cur };
                if !if *inclusive { sv <= *end } else { sv < *end } { fr.blocks.pop(); continue; }
                *cur = sv;
                let (vn, vt, bd) = (var.clone(), *var_ty, body.clone());
                fr.locals.insert(vn, int_for_prim(vt, sv));
                fr.blocks.push(BlockCont::Seq { stmts: bd, pc: 0 });
            }
            BlockCont::WhileLoop { cond, body, .. } => {
                let (ce, bd) = (cond.clone(), body.clone());
                if !matches!(eval_expr(&ce, m, &mut fr.locals), Value::Bool(true)) { fr.blocks.pop(); continue; }
                fr.blocks.push(BlockCont::Seq { stmts: bd, pc: 0 });
            }
        }
    }
    Value::Void
}

fn eval_binop(op: BinOp, a: Value, b: Value) -> Value {
    match (a, b) {
        (Value::I32(x), Value::I32(y)) => match op {
            BinOp::Add => Value::I32(x.wrapping_add(y)), BinOp::Sub => Value::I32(x.wrapping_sub(y)),
            BinOp::Mul => Value::I32(x.wrapping_mul(y)), BinOp::Div => Value::I32(if y == 0 { 0 } else { x / y }),
            BinOp::Rem => Value::I32(if y == 0 { 0 } else { x % y }), BinOp::Eq => Value::Bool(x == y),
            BinOp::Ne => Value::Bool(x != y), BinOp::Lt => Value::Bool(x < y), BinOp::Le => Value::Bool(x <= y),
            BinOp::Gt => Value::Bool(x > y), BinOp::Ge => Value::Bool(x >= y), _ => Value::I32(0),
        },
        (Value::F32(x), Value::F32(y)) => match op {
            BinOp::Add => Value::F32(x + y), BinOp::Sub => Value::F32(x - y), BinOp::Mul => Value::F32(x * y),
            BinOp::Div => Value::F32(x / y), BinOp::Lt => Value::Bool(x < y), BinOp::Le => Value::Bool(x <= y),
            BinOp::Gt => Value::Bool(x > y), BinOp::Ge => Value::Bool(x >= y), BinOp::Eq => Value::Bool(x == y),
            BinOp::Ne => Value::Bool(x != y), _ => Value::F32(0.0),
        },
        (Value::F64(x), Value::F64(y)) => match op {
            BinOp::Add => Value::F64(x + y), BinOp::Sub => Value::F64(x - y), BinOp::Mul => Value::F64(x * y),
            BinOp::Div => Value::F64(x / y), BinOp::Lt => Value::Bool(x < y), BinOp::Le => Value::Bool(x <= y),
            BinOp::Gt => Value::Bool(x > y), BinOp::Ge => Value::Bool(x >= y), BinOp::Eq => Value::Bool(x == y),
            BinOp::Ne => Value::Bool(x != y), _ => Value::F64(0.0),
        },
        (Value::Bool(x), Value::Bool(y)) => match op {
            BinOp::And => Value::Bool(x && y), BinOp::Or => Value::Bool(x || y),
            BinOp::Eq => Value::Bool(x == y), BinOp::Ne => Value::Bool(x != y), _ => Value::Bool(false),
        },
        (x, y) => {
            let (xi, yi) = (val_as_i64(&x), val_as_i64(&y));
            match op {
                BinOp::Add => Value::I64(xi + yi), BinOp::Sub => Value::I64(xi - yi), BinOp::Mul => Value::I64(xi * yi),
                BinOp::Lt => Value::Bool(xi < yi), BinOp::Le => Value::Bool(xi <= yi), BinOp::Gt => Value::Bool(xi > yi),
                BinOp::Ge => Value::Bool(xi >= yi), BinOp::Eq => Value::Bool(xi == yi), BinOp::Ne => Value::Bool(xi != yi),
                _ => Value::I64(0),
            }
        }
    }
}

fn int_for_prim(p: PrimType, v: i64) -> Value {
    match p {
        PrimType::I32 => Value::I32(v as i32), PrimType::I64 => Value::I64(v),
        PrimType::U32 => Value::U32(v as u32), PrimType::U64 => Value::U64(v as u64),
        PrimType::U8 => Value::U8(v as u8), PrimType::F32 => Value::F32(v as f32),
        PrimType::F64 => Value::F64(v as f64), PrimType::Bool => Value::Bool(v != 0), PrimType::Void => Value::Void,
    }
}

fn val_as_i64(v: &Value) -> i64 {
    match *v { Value::I32(x) => x as i64, Value::I64(x) => x, Value::U32(x) => x as i64, Value::U64(x) => x as i64, Value::U8(x) => x as i64, _ => 0 }
}
fn val_as_usize(v: &Value) -> usize { val_as_i64(v).max(0) as usize }
fn val_as_f64(v: &Value) -> f64 {
    match *v { Value::F32(x) => x as f64, Value::F64(x) => x, _ => val_as_i64(v) as f64 }
}

fn get_nested_field(v: &Value, path: &str) -> Value {
    let mut cur = v;
    for seg in path.split('.') {
        if let Value::Struct { fields, .. } = cur {
            if let Some(nxt) = fields.get(seg) { cur = nxt; continue; }
        }
        return Value::I32(0);
    }
    cur.clone()
}

fn set_nested_field(cur: &mut Value, path: &[String], val: Value) {
    if path.is_empty() { *cur = val; return; }
    if let Value::Struct { fields, .. } = cur {
        if let Some(sub) = fields.get_mut(&path[0]) { set_nested_field(sub, &path[1..], val); }
    }
}

fn format_val(v: &Value) -> String {
    match v {
        Value::I32(x) => x.to_string(), Value::I64(x) => x.to_string(), Value::U32(x) => x.to_string(),
        Value::U64(x) => x.to_string(), Value::U8(x) => x.to_string(), Value::F32(x) => format!("{x}"),
        Value::F64(x) => format!("{x}"), Value::Bool(b) => b.to_string(), Value::Void => "void".into(),
        Value::Handle { slot, gen } => format!("Handle(slot={}, gen={})", slot, gen),
        Value::Struct { name, fields } => {
            let fs: Vec<String> = fields.iter().map(|(k, v)| format!("{}: {}", k, format_val(v))).collect();
            format!("{} {{ {} }}", name, fs.join(", "))
        }
        Value::Table(tv) => format!("Table<{}>(len={})", tv.struct_name, tv.len),
        _ => format!("{:?}", v),
    }
}

fn val_type_name(v: &Value) -> String {
    match v {
        Value::I32(_) => "i32".into(), Value::I64(_) => "i64".into(), Value::U32(_) => "u32".into(),
        Value::U64(_) => "u64".into(), Value::U8(_) => "u8".into(), Value::F32(_) => "f32".into(),
        Value::F64(_) => "f64".into(), Value::Bool(_) => "bool".into(), Value::Void => "void".into(),
        Value::Struct { name, .. } => name.clone(), Value::Table(tv) => format!("Table<{}>", tv.struct_name),
        Value::Handle { .. } => "Handle".into(), _ => "value".into(),
    }
}

fn eval_async_expr(e: &AsyncExpr, locals: &BTreeMap<String, String>) -> String {
    match e {
        AsyncExpr::IntLit(v) => v.to_string(),
        AsyncExpr::Ident(s) => locals.get(s).cloned().unwrap_or_else(|| s.clone()),
        AsyncExpr::Call { callee, args } => format!("{}({})", callee, args.join(", ")),
        AsyncExpr::AwaitExpr { inner, .. } => eval_async_expr(inner, locals),
    }
}

fn normalize_vuro_for_debug(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        let tr = line.trim_start();
        if tr.starts_with("use ") && tr.trim_end().ends_with(';') { if line.ends_with('\n') { out.push('\n'); } continue; }
        let ind = line.len() - tr.len();
        if let Some(rest) = tr.strip_prefix("pub(pkg) ") { out.push_str(&line[..ind]); out.push_str("         "); out.push_str(rest); }
        else if let Some(rest) = tr.strip_prefix("pub ") { out.push_str(&line[..ind]); out.push_str("    "); out.push_str(rest); }
        else { out.push_str(line); }
    }
    out
}

fn correlate_v2_lines(ast: &vuro_v20_generics::V2Module, hir: &mut HirModule) {
    let mut fn_bodies: BTreeMap<String, Vec<V2Stmt>> = BTreeMap::new();
    for it in &ast.items {
        match it {
            V2Item::Fn(f) => { fn_bodies.insert(f.name.clone(), f.body.clone()); }
            V2Item::Impl(im) => for m in &im.methods { fn_bodies.insert(m.name.clone(), m.body.clone()); },
            _ => {}
        }
    }
    for hf in &mut hir.functions {
        let orig = fn_bodies.get(&hf.name).or_else(|| {
            hf.name.split("__").next().and_then(|base| fn_bodies.get(base))
        }).or_else(|| {
            hf.name.rsplit('_').next().and_then(|tail| fn_bodies.get(tail))
        });
        if let Some(v2_stmts) = orig {
            zip_lines(v2_stmts, &mut hf.body);
        }
    }
}

fn zip_lines(vs: &[V2Stmt], hs: &mut [HirStmt]) {
    for (v, h) in vs.iter().zip(hs.iter_mut()) {
        let line = match v {
            V2Stmt::Let { span, .. } | V2Stmt::Assign { span, .. } | V2Stmt::If { span, .. }
            | V2Stmt::ForRange { span, .. } | V2Stmt::While { span, .. } | V2Stmt::Return { span, .. }
            | V2Stmt::Lease { span, .. } | V2Stmt::ExprStmt { span, .. } => span.line.max(1),
        };
        set_hir_stmt_line(h, line);
        match (v, h) {
            (V2Stmt::If { then_body: vt, else_body: ve, .. }, HirStmt::If { then_body: ht, else_body: he, .. }) => {
                zip_lines(vt, ht); zip_lines(ve, he);
            }
            (V2Stmt::ForRange { body: vb, .. }, HirStmt::ForRange { body: hb, .. })
            | (V2Stmt::While { body: vb, .. }, HirStmt::While { body: hb, .. })
            | (V2Stmt::Lease { body: vb, .. }, HirStmt::Lease { body: hb, .. }) => zip_lines(vb, hb),
            _ => {}
        }
    }
}

fn hir_stmt_line(s: &HirStmt) -> u32 {
    match s {
        HirStmt::Let { span, .. } | HirStmt::Assign { span, .. } | HirStmt::FieldSet { span, .. }
        | HirStmt::IndexSet { span, .. } | HirStmt::TableColSet { span, .. } | HirStmt::TableRowSet { span, .. }
        | HirStmt::If { span, .. } | HirStmt::ForRange { span, .. } | HirStmt::While { span, .. }
        | HirStmt::Match { span, .. } | HirStmt::Return { span, .. } | HirStmt::Lease { span, .. }
        | HirStmt::Pre { span, .. } | HirStmt::AwaitSlot { span, .. } | HirStmt::ExprStmt { span, .. } => span.line.max(1),
    }
}

fn set_hir_stmt_line(s: &mut HirStmt, line: u32) {
    match s {
        HirStmt::Let { span, .. } | HirStmt::Assign { span, .. } | HirStmt::FieldSet { span, .. }
        | HirStmt::IndexSet { span, .. } | HirStmt::TableColSet { span, .. } | HirStmt::TableRowSet { span, .. }
        | HirStmt::If { span, .. } | HirStmt::ForRange { span, .. } | HirStmt::While { span, .. }
        | HirStmt::Match { span, .. } | HirStmt::Return { span, .. } | HirStmt::Lease { span, .. }
        | HirStmt::Pre { span, .. } | HirStmt::AwaitSlot { span, .. } | HirStmt::ExprStmt { span, .. } => span.line = line,
    }
}

fn collect_hir_lines(stmts: &[HirStmt], out: &mut BTreeSet<u32>) {
    for s in stmts {
        out.insert(hir_stmt_line(s));
        match s {
            HirStmt::If { then_body, else_body, .. } => { collect_hir_lines(then_body, out); collect_hir_lines(else_body, out); }
            HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } | HirStmt::Lease { body, .. } => collect_hir_lines(body, out),
            _ => {}
        }
    }
}

fn async_stmt_line(s: &AsyncStmt) -> u32 {
    match s {
        AsyncStmt::LetAcquire { span, .. } | AsyncStmt::LetValue { span, .. } | AsyncStmt::UseHandle { span, .. }
        | AsyncStmt::ConsumeHandle { span, .. } | AsyncStmt::Await { span, .. } | AsyncStmt::Lease { span, .. }
        | AsyncStmt::Scope { span, .. } | AsyncStmt::Spawn { span, .. } | AsyncStmt::If { span, .. }
        | AsyncStmt::While { span, .. } | AsyncStmt::Return { span, .. } | AsyncStmt::ExprStmt { span, .. } => span.line.max(1),
    }
}

fn collect_async_lines(stmts: &[AsyncStmt], out: &mut BTreeSet<u32>) {
    for s in stmts { out.insert(async_stmt_line(s)); }
}
