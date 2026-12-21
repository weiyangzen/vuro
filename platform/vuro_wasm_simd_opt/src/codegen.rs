// SPDX-License-Identifier: Apache-2.0
use super::{binary::*, scalar};
use std::collections::BTreeMap;
use vuro_web_ir::{BinOp, Binding, Kernel, Math, Node, Op, Result, Ty, UnaryOp, Value};

struct Pass<'a> {
    k: &'a Kernel,
    helpers: &'a BTreeMap<Math, usize>,
    ptrs: &'a [usize],
    row: usize,
    vector: bool,
    locals: Vec<usize>,
    scalar_locals: &'a [usize],
    invariant: &'a [bool],
}

pub fn loops(
    f: &mut Func,
    k: &Kernel,
    simd: bool,
    ptrs: &[usize],
    outputs: &[usize],
    len: usize,
    helpers: &BTreeMap<Math, usize>,
) -> Result<usize> {
    let live = k.live();
    let row = f.local(I32);
    let mut invariant = vec![false; k.nodes.len()];
    let mut scalar_locals = vec![0; k.nodes.len()];
    // Compute loop invariants once, shared by the vector loop and tail.
    for (i, n) in k.nodes.iter().enumerate() {
        if !live[i] {
            continue;
        }
        invariant[i] = match n.op {
            Op::Input(j) => k.inputs[j].binding == Binding::Uniform,
            Op::Index => false,
            _ => n.op.args().iter().all(|&j| invariant[j]),
        };
        scalar_locals[i] = f.local(scalar(n.ty));
    }
    {
        let pass = Pass {
            k,
            helpers,
            ptrs,
            row,
            vector: false,
            locals: scalar_locals.clone(),
            scalar_locals: &scalar_locals,
            invariant: &invariant,
        };
        for (i, n) in k.nodes.iter().enumerate() {
            if live[i] && invariant[i] {
                pass.emit(f, n)?;
                f.set(scalar_locals[i]);
            }
        }
    }
    let mut pass = Pass {
        k,
        helpers,
        ptrs,
        row,
        vector: false,
        locals: scalar_locals.clone(),
        scalar_locals: &scalar_locals,
        invariant: &invariant,
    };
    for vector in [true, false] {
        if vector && !simd {
            continue;
        }
        pass.vector = vector;
        if vector {
            for (i, n) in k.nodes.iter().enumerate() {
                if !live[i] {
                    continue;
                }
                pass.locals[i] = f.local(V128);
                if invariant[i] {
                    if n.ty == Ty::Bool {
                        f.int(0);
                    }
                    f.get(scalar_locals[i]);
                    if n.ty == Ty::Bool {
                        f.op(0x6b);
                    }
                    f.simd(if n.ty == Ty::F32 { 0x13 } else { 0x11 });
                    f.set(pass.locals[i]);
                }
            }
        } else {
            pass.locals.clone_from(&scalar_locals);
        }
        let width = if vector { 4 } else { 1 };
        f.block();
        f.start_loop();
        f.get(len);
        f.get(row);
        f.op(0x6b);
        f.int(width);
        f.op(0x49);
        f.br_if(1);
        for (i, n) in k.nodes.iter().enumerate() {
            if live[i] && !invariant[i] {
                pass.emit(f, n)?;
                f.set(pass.locals[i]);
            }
        }
        for (o, ptr) in k.outputs.iter().zip(outputs) {
            f.addr(*ptr, row);
            f.get(pass.locals[o.value]);
            if vector {
                if k.ty(o.value) == Ty::Bool {
                    f.simd(0xa1);
                }
                f.simd(11);
                f.raw(&[2, 0]);
            } else {
                f.mem(if k.ty(o.value) == Ty::F32 { 0x38 } else { 0x36 }, 0);
            }
        }
        f.inc(row, width);
        f.br(0);
        f.end();
        f.end();
    }
    Ok(invariant.iter().filter(|x| **x).count())
}

impl Pass<'_> {
    fn emit(&self, f: &mut Func, n: &Node) -> Result<()> {
        let l = &self.locals;
        let v = self.vector;
        let t = n.ty;
        match &n.op {
            Op::Input(i) => {
                if self.k.inputs[*i].binding == Binding::Uniform {
                    f.get(self.ptrs[*i]);
                    if t == Ty::Bool {
                        f.raw(&[0x45, 0x45]);
                    }
                } else {
                    f.addr(self.ptrs[*i], self.row);
                    if v {
                        f.simd(0);
                        f.raw(&[2, 0]);
                    } else {
                        f.mem(if t == Ty::F32 { 0x2a } else { 0x28 }, 0);
                    }
                }
            }
            Op::Index => {
                f.get(self.row);
                if v {
                    f.simd(0x11);
                    f.simd(12);
                    for i in 0..4u32 {
                        f.raw(&i.to_le_bytes());
                    }
                    f.simd(0xae);
                }
            }
            Op::Const(Value::F32(x)) => f.float(*x),
            Op::Const(x) => f.int(x.bits() as i32),
            Op::Unary(op, a) => {
                if !v && *op == UnaryOp::Neg && t == Ty::I32 {
                    f.int(0);
                }
                f.get(l[*a]);
                match (op, v, t) {
                    (UnaryOp::Neg, true, Ty::F32) => f.simd(0xe1),
                    (UnaryOp::Neg, true, _) => f.simd(0xa1),
                    (UnaryOp::Neg, false, Ty::F32) => f.op(0x8c),
                    (UnaryOp::Neg, false, _) => f.op(0x6b),
                    (_, true, _) => f.simd(0x4d),
                    (UnaryOp::Not, false, _) => f.op(0x45),
                    (UnaryOp::BitNot, false, _) => {
                        f.int(-1);
                        f.op(0x73);
                    }
                }
            }
            Op::Binary(op, a, b) => {
                let ty = self.k.ty(*a);
                let (s, wide) = binary(*op, ty)?;
                if v && matches!(op, BinOp::Shl | BinOp::Shr) {
                    if self.invariant[*b] {
                        // Direct single-instruction SIMD128 vector shift for invariant shift counts.
                        f.get(l[*a]);
                        f.get(self.scalar_locals[*b]);
                        f.simd(wide);
                    } else {
                        // Independent per-lane shift counts use lane extraction.
                        f.get(l[*a]);
                        for lane in 0..4 {
                            for i in [a, b] {
                                f.get(l[*i]);
                                f.simd(0x1b);
                                f.op(lane);
                            }
                            f.op(s);
                            f.simd(0x1c);
                            f.op(lane);
                        }
                    }
                } else {
                    f.get(l[*a]);
                    f.get(l[*b]);
                    if v {
                        f.simd(wide);
                    } else {
                        f.op(s);
                    }
                }
            }
            Op::Cast(a) => {
                let from = self.k.ty(*a);
                f.get(l[*a]);
                if from == Ty::Bool && t != Ty::Bool && v {
                    f.simd(0xa1);
                }
                if t == Ty::F32 && from != Ty::F32 {
                    if v {
                        f.simd(if from == Ty::I32 { 0xfa } else { 0xfb });
                    } else {
                        f.op(if from == Ty::I32 { 0xb2 } else { 0xb3 });
                    }
                } else if from == Ty::F32 && (t == Ty::I32 || t == Ty::U32) {
                    // Non-trapping saturating f32 -> i32/u32 in both SIMD128 and Scalar.
                    if v {
                        f.simd(if t == Ty::I32 { 0xf8 } else { 0xf9 });
                    } else {
                        f.raw(&[0xfc, if t == Ty::I32 { 0x00 } else { 0x01 }]);
                    }
                } else if t == Ty::Bool && from != Ty::Bool {
                    if v {
                        f.int(0);
                        f.simd(0x11);
                        f.simd(0x38);
                    } else {
                        f.raw(&[0x45, 0x45]);
                    }
                }
            }
            Op::Select(c, a, b) => {
                f.get(l[*a]);
                f.get(l[*b]);
                f.get(l[*c]);
                if v {
                    f.simd(0x52);
                } else {
                    f.op(0x1b);
                }
            }
            Op::Math(m, args) => {
                if let Some(&helper) = self.helpers.get(m) {
                    if v {
                        f.get(l[args[0]]);
                        for lane in 0..4 {
                            for a in args {
                                f.get(l[*a]);
                                f.simd(0x1f);
                                f.op(lane);
                            }
                            f.call(helper);
                            f.simd(0x20);
                            f.op(lane);
                        }
                    } else {
                        for a in args {
                            f.get(l[*a]);
                        }
                        f.call(helper);
                    }
                } else {
                    let (op, wide) = match m {
                        Math::Sqrt => (0x91, 0xe3),
                        Math::Abs => (0x8b, 0xe0),
                        Math::Floor => (0x8e, 0x68),
                        Math::Ceil => (0x8d, 0x67),
                        Math::Min => (0x96, 0xe8),
                        Math::Max | Math::Clamp => (0x97, 0xe9),
                        _ => return Err("missing math helper".into()),
                    };
                    for a in args.iter().take(2) {
                        f.get(l[*a]);
                    }
                    if v {
                        f.simd(wide);
                    } else {
                        f.op(op);
                    }
                    if *m == Math::Clamp {
                        f.get(l[args[2]]);
                        if v {
                            f.simd(0xe8);
                        } else {
                            f.op(0x96);
                        }
                    }
                }
            }
            Op::Sample { .. } => return Err("graphics operation in Wasm".into()),
        }
        Ok(())
    }
}

fn binary(op: BinOp, t: Ty) -> Result<(u8, usize)> {
    use BinOp::*;
    Ok(if t == Ty::F32 {
        match op {
            Add => (0x92, 0xe4),
            Sub => (0x93, 0xe5),
            Mul => (0x94, 0xe6),
            Div => (0x95, 0xe7),
            Eq => (0x5b, 0x41),
            Ne => (0x5c, 0x42),
            Lt => (0x5d, 0x43),
            Gt => (0x5e, 0x44),
            Le => (0x5f, 0x45),
            Ge => (0x60, 0x46),
            _ => return Err("unsupported f32 opcode".into()),
        }
    } else {
        let u = (t == Ty::U32) as u8;
        match op {
            Add => (0x6a, 0xae),
            Sub => (0x6b, 0xb1),
            Mul => (0x6c, 0xb5),
            BitAnd | And => (0x71, 0x4e),
            BitOr | Or => (0x72, 0x50),
            BitXor => (0x73, 0x51),
            Shl => (0x74, 0xab),
            Shr => (0x75 + u, 0xac + u as usize),
            Eq => (0x46, 0x37),
            Ne => (0x47, 0x38),
            Lt => (0x48 + u, 0x39 + u as usize),
            Gt => (0x4a + u, 0x3b + u as usize),
            Le => (0x4c + u, 0x3d + u as usize),
            Ge => (0x4e + u, 0x3f + u as usize),
            _ => return Err("unsupported integer opcode".into()),
        }
    })
}
