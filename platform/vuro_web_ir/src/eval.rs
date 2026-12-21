// SPDX-License-Identifier: Apache-2.0
use super::*;
use Value::*;

impl Math {
    /// IEEE minimum/maximum follow WebAssembly for NaNs and signed zero.
    pub fn eval(self, args: &[f32]) -> Result<f32> {
        if args.len() != self.arity() {
            return Err(format!("wrong arity for {}", self.name()));
        }
        fn min(a: f32, b: f32) -> f32 {
            if a.is_nan() || b.is_nan() {
                f32::NAN
            } else if a == b {
                f32::from_bits(a.to_bits() | b.to_bits())
            } else {
                a.min(b)
            }
        }
        let max = |a: f32, b: f32| -min(-a, -b);
        let x = args[0];
        Ok(match self {
            Self::Sqrt => x.sqrt(),
            Self::Abs => x.abs(),
            Self::Floor => x.floor(),
            Self::Ceil => x.ceil(),
            Self::Min => min(x, args[1]),
            Self::Max => max(x, args[1]),
            Self::Clamp => min(max(x, args[1]), args[2]),
            Self::Sin => x.sin(),
            Self::Cos => x.cos(),
            Self::Atan2 => x.atan2(args[1]),
            Self::Exp => x.exp(),
        })
    }
}

fn cast(v: Value, t: Ty) -> Value {
    match (v, t) {
        (F32(x), Ty::I32) => I32(x as i32),
        (F32(x), Ty::U32) => U32(x as u32),
        (F32(x), Ty::Bool) => Bool(x != 0.0),
        (F32(x), Ty::F32) => F32(x),
        (_, Ty::I32) => I32(v.bits() as i32),
        (_, Ty::U32) => U32(v.bits()),
        (_, Ty::Bool) => Bool(v.bits() != 0),
        (I32(x), Ty::F32) => F32(x as f32),
        (_, Ty::F32) => F32(v.bits() as f32),
    }
}

fn binary(op: BinOp, a: Value, b: Value) -> Value {
    use BinOp::*;
    macro_rules! calc {
        ($x:expr,$y:expr,$wrap:ident,$($pattern:pat => $expr:expr),*) => {{
            let (x,y)=($x,$y);
            match op {
                Eq=>Bool(x==y),Ne=>Bool(x!=y),Lt=>Bool(x<y),Le=>Bool(x<=y),
                Gt=>Bool(x>y),Ge=>Bool(x>=y),
                $($pattern=>$wrap($expr),)*
                _=>unreachable!("verified binary expression"),
            }
        }};
    }
    macro_rules! int {
        ($x:ident,$y:ident,$wrap:ident)=>{ calc!($x,$y,$wrap,
            Add=>$x.wrapping_add($y),Sub=>$x.wrapping_sub($y),Mul=>$x.wrapping_mul($y),
            BitAnd=>$x & $y,BitOr=>$x | $y,BitXor=>$x ^ $y,
            Shl=>$x.wrapping_shl($y as u32),Shr=>$x.wrapping_shr($y as u32)) };
    }
    match (a, b) {
        (I32(x), I32(y)) => int!(x, y, I32),
        (U32(x), U32(y)) => int!(x, y, U32),
        (F32(x), F32(y)) => calc!(x,y,F32,Add=>x+y,Sub=>x-y,Mul=>x*y,Div=>x/y),
        (Bool(x), Bool(y)) => calc!(x,y,Bool,And=>x&&y,Or=>x||y),
        _ => unreachable!("verified types"),
    }
}

/// Independent scalar Web semantics. Accepts one value per flattened input,
/// in declaration order. Only caller-provided texture sampling is permitted.
pub struct RefEval<'a> {
    kernel: &'a Kernel,
    values: Vec<Value>,
}
impl<'a> RefEval<'a> {
    pub fn new(kernel: &'a Kernel) -> Result<Self> {
        kernel.validate()?;
        Ok(Self {
            kernel,
            values: Vec::with_capacity(kernel.nodes.len()),
        })
    }

    pub fn row(&mut self, index: u32, inputs: &[Value]) -> Result<Vec<Value>> {
        self.row_with(index, inputs, |_, _, _| {
            Err("texture sample requires a sampler".into())
        })
    }

    pub fn row_with(
        &mut self,
        index: u32,
        inputs: &[Value],
        mut sample: impl FnMut(u32, f32, f32) -> Result<[f32; 4]>,
    ) -> Result<Vec<Value>> {
        let k = self.kernel;
        if k.inputs.len() != inputs.len()
            || k.inputs.iter().zip(inputs).any(|(p, x)| p.ty != x.ty())
        {
            return Err("wrong Web input arity or type".into());
        }
        let vs = &mut self.values;
        vs.clear();
        for n in &k.nodes {
            let x = match &n.op {
                Op::Input(i) => inputs[*i],
                Op::Index => U32(index),
                Op::Const(v) => *v,
                Op::Select(c, a, b) => {
                    if vs[*c] == Bool(true) {
                        vs[*a]
                    } else {
                        vs[*b]
                    }
                }
                Op::Cast(i) => cast(vs[*i], n.ty),
                Op::Unary(op, i) => match (op, vs[*i]) {
                    (UnaryOp::Neg, F32(x)) => F32(-x),
                    (UnaryOp::Neg, I32(x)) => I32(x.wrapping_neg()),
                    (UnaryOp::Not, Bool(x)) => Bool(!x),
                    (UnaryOp::BitNot, I32(x)) => I32(!x),
                    (UnaryOp::BitNot, U32(x)) => U32(!x),
                    _ => unreachable!("verified unary expression"),
                },
                Op::Binary(op, a, b) => binary(*op, vs[*a], vs[*b]),
                Op::Math(m, ids) => {
                    let mut args = [0.; 3];
                    for (i, j) in ids.iter().enumerate() {
                        args[i] = f32::from_bits(vs[*j].bits());
                    }
                    F32(m.eval(&args[..ids.len()])?)
                }
                Op::Sample {
                    sampler,
                    u,
                    v,
                    channel,
                } => {
                    let rgba = sample(
                        inputs[*sampler].bits(),
                        f32::from_bits(vs[*u].bits()),
                        f32::from_bits(vs[*v].bits()),
                    )?;
                    F32(rgba[*channel])
                }
            };
            vs.push(x);
        }
        Ok(k.outputs.iter().map(|o| vs[o.value]).collect())
    }
}
