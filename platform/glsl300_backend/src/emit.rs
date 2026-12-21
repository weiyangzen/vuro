// SPDX-License-Identifier: Apache-2.0
use super::{gl_type, Bindings};
use std::fmt::Write;
use vuro_web_ir::{BinOp, Binding, Kernel, Math, Op, Result, Stage, Ty, UnaryOp, Value};

pub const HEADER: &str = "#version 300 es\nprecision highp float;\nprecision highp int;\n";
const SWIZZLE: [&str; 4] = ["x", "y", "z", "w"];

fn component(symbol: String, fields: &[String], name: &str) -> Option<String> {
    let i = fields.iter().position(|s| s == name)?;
    Some(match fields.len() {
        1 => symbol,
        16 => format!("{symbol}[{}].{}", i / 4, SWIZZLE[i % 4]),
        _ => format!("{symbol}.{}", SWIZZLE[i]),
    })
}
fn input(k: &Kernel, b: &Bindings, i: usize) -> Result<String> {
    let x = &k.inputs[i];
    let name = &x.name;
    let r = match x.binding {
        Binding::VertexId => Some("uint(gl_VertexID)".into()),
        Binding::InstanceId => Some("uint(gl_InstanceID)".into()),
        Binding::Varying => b
            .varyings
            .iter()
            .find(|v| v.name == *name)
            .map(|v| v.symbol()),
        Binding::Uniform => b
            .uniforms
            .iter()
            .enumerate()
            .find_map(|(j, u)| component(format!("u{j}"), &u.fields, name)),
        Binding::Sampler => None,
        _ => b
            .attributes
            .iter()
            .find_map(|a| component(format!("a{}", a.location), &a.fields, name)),
    };
    r.ok_or_else(|| format!("unbound value {name}"))
}
fn operator(op: BinOp) -> Result<&'static str> {
    use BinOp::*;
    Ok(match op {
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Eq => "==",
        Ne => "!=",
        Lt => "<",
        Le => "<=",
        Gt => ">",
        Ge => ">=",
        And => "&&",
        Or => "||",
        BitAnd => "&",
        BitOr => "|",
        BitXor => "^",
        Shl => "<<",
        Shr => ">>",
        Rem => return Err("remainder is outside GLSL map subset".into()),
    })
}
fn expr(k: &Kernel, b: &Bindings, i: usize) -> Result<String> {
    let node = &k.nodes[i];
    Ok(match &node.op {
        Op::Input(j) => input(k, b, *j)?,
        Op::Index => "uint(gl_VertexID)".into(),
        Op::Const(Value::F32(x)) => format!("{x:?}"),
        Op::Const(Value::I32(x)) if *x == i32::MIN => "int(2147483648u)".into(),
        Op::Const(Value::I32(x)) => x.to_string(),
        Op::Const(Value::U32(x)) => format!("{x}u"),
        Op::Const(Value::Bool(x)) => x.to_string(),
        Op::Unary(op, a) => format!(
            "{}n{a}",
            match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
                UnaryOp::BitNot => "~",
            }
        ),
        Op::Binary(op, a, c) => {
            let rhs = if matches!(op, BinOp::Shl | BinOp::Shr) {
                format!("(n{c} & 31{})", if k.ty(*a) == Ty::U32 { "u" } else { "" })
            } else {
                format!("n{c}")
            };
            format!("(n{a} {} {rhs})", operator(*op)?)
        }
        Op::Cast(a) => match (k.ty(*a), node.ty) {
            (Ty::F32, Ty::I32) => format!("int(clamp(n{a}, -2147483648.0, 2147483520.0))"),
            (Ty::F32, Ty::U32) => format!("uint(clamp(n{a}, 0.0, 4294967040.0))"),
            _ => format!("{}(n{a})", gl_type(node.ty, 1)),
        },
        Op::Select(c, t, f) => format!("(n{c} ? n{t} : n{f})"),
        Op::Math(m, args) => {
            let name = if *m == Math::Atan2 { "atan" } else { m.name() };
            let args = args
                .iter()
                .map(|a| format!("n{a}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{name}({args})")
        }
        Op::Sample {
            sampler,
            u,
            v,
            channel,
        } => {
            let j = b
                .samplers
                .iter()
                .position(|s| s == &k.inputs[*sampler].name)
                .ok_or("unknown sampler")?;
            format!("texture(s{j}, vec2(n{u}, n{v})).{}", SWIZZLE[*channel])
        }
    })
}

pub fn shader(k: &Kernel, b: &Bindings) -> Result<String> {
    let mut s = HEADER.to_owned();
    let frag = k.stage() == Stage::Fragment;
    if !frag {
        for a in &b.attributes {
            writeln!(
                s,
                "layout(location = {0}) in {1} a{0};",
                a.location,
                gl_type(a.ty, a.fields.len())
            )
            .unwrap();
        }
    }
    if !b.uniforms.is_empty() {
        s.push_str("layout(std140) uniform VuroParams {\n");
        for (i, u) in b.uniforms.iter().enumerate() {
            writeln!(s, "    {} u{i};", gl_type(u.ty, u.fields.len())).unwrap();
        }
        s.push_str("};\n");
    }
    if frag {
        for i in 0..b.samplers.len() {
            writeln!(s, "uniform highp sampler2D s{i};").unwrap();
        }
        s.push_str("layout(location = 0) out vec4 color;\n");
    }
    for v in &b.varyings {
        let flat = if v.ty.integer() { "flat " } else { "" };
        let qualifier = if frag { "in" } else { "out" };
        writeln!(s, "{flat}{qualifier} {} {};", gl_type(v.ty, 1), v.symbol()).unwrap();
    }
    for (i, p) in b.tf.iter().enumerate() {
        let flat = if p.ty.integer() { "flat " } else { "" };
        writeln!(s, "{flat}out {} tf{i};", gl_type(p.ty, 4)).unwrap();
    }
    s.push_str("void main() {\n");
    for (i, live) in k.live().into_iter().enumerate() {
        if live {
            writeln!(s, "    {} n{i} = {};", gl_type(k.ty(i), 1), expr(k, b, i)?).unwrap();
        }
    }
    match k.stage() {
        Stage::TfMap => {
            for (i, p) in b.tf.iter().enumerate() {
                let mut fields = vec![];
                for field in &p.fields {
                    let id = k
                        .outputs
                        .iter()
                        .find(|o| o.name == *field)
                        .ok_or("unknown TF output")?
                        .value;
                    fields.push(if k.ty(id) == Ty::Bool {
                        format!("uint(n{id})")
                    } else {
                        format!("n{id}")
                    });
                }
                fields.resize(
                    4,
                    match p.ty {
                        Ty::I32 => "0",
                        Ty::U32 => "0u",
                        _ => "0.0",
                    }
                    .into(),
                );
                writeln!(
                    s,
                    "    tf{i} = {}({});",
                    gl_type(p.ty, 4),
                    fields.join(", ")
                )
                .unwrap();
            }
            s.push_str("    gl_Position = vec4(0.0, 0.0, 0.0, 1.0);\n    gl_PointSize = 1.0;\n");
        }
        Stage::Vertex | Stage::Fragment => {
            let mut rgba = vec![];
            for o in &k.outputs {
                if frag || o.name.starts_with("position.") {
                    rgba.push(format!("n{}", o.value));
                } else {
                    let v = b
                        .varyings
                        .iter()
                        .find(|v| v.name == o.name)
                        .ok_or("missing vertex output")?;
                    writeln!(s, "    {} = n{};", v.symbol(), o.value).unwrap();
                }
            }
            writeln!(
                s,
                "    {} = vec4({});",
                if frag { "color" } else { "gl_Position" },
                rgba.join(", ")
            )
            .unwrap();
            if !frag {
                s.push_str("    gl_PointSize = 1.0;\n");
            }
        }
        _ => return Err("expected GLSL stage".into()),
    }
    s.push_str("}\n");
    Ok(s)
}
