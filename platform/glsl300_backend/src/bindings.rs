// SPDX-License-Identifier: Apache-2.0
use super::gl_type;
use vuro_web_ir::{Binding, Kernel, Result, Stage, TfMode, Ty};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub location: usize,
    pub fields: Vec<String>,
    pub ty: Ty,
    pub divisor: u8,
}
impl Attribute {
    pub fn pointer(&self) -> &'static str {
        if self.ty.integer() {
            "vertexAttribIPointer"
        } else {
            "vertexAttribPointer"
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uniform {
    pub name: String,
    pub ty: Ty,
    pub fields: Vec<String>,
    pub offset: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Varying {
    pub name: String,
    pub ty: Ty,
}
impl Varying {
    pub fn symbol(&self) -> String {
        // Length-independent, collision-free identifiers, including nested paths.
        let mut s = String::from("v");
        for b in self.name.bytes() {
            s.push_str(&format!("{b:02x}"));
        }
        s
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    pub ty: Ty,
    pub fields: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bindings {
    pub attributes: Vec<Attribute>,
    pub uniforms: Vec<Uniform>,
    pub samplers: Vec<String>,
    pub varyings: Vec<Varying>,
    pub tf: Vec<Pack>,
    pub interleaved: bool,
}
pub(crate) fn align(n: usize, a: usize) -> usize {
    n.div_ceil(a) * a
}

fn strings(xs: &[String]) -> String {
    xs.iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(",")
}

impl Bindings {
    fn end(&self) -> usize {
        self.uniforms
            .last()
            .map_or(0, |u| u.offset + 4 * u.fields.len())
    }
    pub fn block_size(&self) -> usize {
        align(self.end(), 16)
    }

    pub(crate) fn vertex_outputs(&mut self, k: &Kernel) -> Result<()> {
        for o in &k.outputs {
            if !o.name.starts_with("position.") {
                let ty = k.ty(o.value);
                if ty == Ty::Bool {
                    return Err("bool varying is not supported".into());
                }
                self.varyings.push(Varying {
                    name: o.name.clone(),
                    ty,
                });
            }
        }
        if self.varyings.len() > 60 {
            return Err("varying limit exceeded".into());
        }
        Ok(())
    }

    pub(crate) fn add_inputs(&mut self, k: &Kernel, standalone: bool) -> Result<()> {
        let mut used = vec![false; k.inputs.len()];
        for (n, live) in k.nodes.iter().zip(k.live()) {
            if let vuro_web_ir::Op::Input(i) = n.op {
                used[i] |= live;
            }
        }
        for (i, x) in k.inputs.iter().enumerate() {
            let varying = x.binding == Binding::Varying;
            if !varying && x.component != 0 {
                continue;
            }
            let width = if varying { 1 } else { x.width };
            let group = k.inputs.get(i..i + width).ok_or("truncated input vector")?;
            if !varying
                && group.iter().enumerate().any(|(j, g)| {
                    g.ty != x.ty || g.component != j || g.width != width || g.binding != x.binding
                })
            {
                return Err("invalid input vector".into());
            }
            let fields: Vec<_> = group.iter().map(|g| g.name.clone()).collect();
            match x.binding {
                Binding::VertexId | Binding::InstanceId => {}
                Binding::Sampler => {
                    if self.samplers.len() >= 16 {
                        return Err("sampler limit".into());
                    }
                    self.samplers.push(x.name.clone());
                }
                Binding::Uniform => {
                    let name = if width == 1 {
                        x.name.clone()
                    } else {
                        x.name.split('.').next().unwrap().into()
                    };
                    if let Some(prev) = self.uniforms.iter().find(|u| u.name == name) {
                        if prev.ty != x.ty || prev.fields != fields {
                            return Err(format!("uniform mismatch {name}"));
                        }
                    } else {
                        let offset = align(self.end(), 4 * width.min(4).next_power_of_two());
                        self.uniforms.push(Uniform {
                            name,
                            ty: x.ty,
                            fields,
                            offset,
                        });
                    }
                }
                Binding::Varying => {
                    let v = Varying {
                        name: x.name.clone(),
                        ty: x.ty,
                    };
                    if standalone && k.stage() == Stage::Fragment && self.attributes.is_empty() {
                        self.varyings.push(v);
                    } else if !self.varyings.contains(&v) {
                        return Err(format!("missing or mismatched varying {}", x.name));
                    }
                }
                Binding::Attribute | Binding::Instance | Binding::Column { .. } => {
                    if !used[i..i + width].contains(&true) {
                        continue;
                    }
                    self.attributes.push(Attribute {
                        location: self.attributes.len(),
                        fields,
                        ty: x.ty,
                        divisor: u8::from(x.binding == Binding::Instance),
                    });
                }
            }
        }
        // Preserve direct SoA inputs when possible. Above the portable
        // attribute limit, combine same-type, same-divisor components.
        if self.attributes.len() > 16 {
            let old = std::mem::take(&mut self.attributes);
            for a in old {
                for name in a.fields {
                    if let Some(slot) = self
                        .attributes
                        .iter_mut()
                        .find(|s| s.fields.len() < 4 && s.ty == a.ty && s.divisor == a.divisor)
                    {
                        slot.fields.push(name);
                    } else {
                        self.attributes.push(Attribute {
                            location: self.attributes.len(),
                            fields: vec![name],
                            ty: a.ty,
                            divisor: a.divisor,
                        });
                    }
                }
            }
        }
        if self.attributes.len() > 16 || self.block_size() > 16384 {
            return Err("portable WebGL2 binding limit exceeded".into());
        }
        Ok(())
    }

    pub(crate) fn pack(&mut self, k: &Kernel) -> Result<()> {
        for o in &k.outputs {
            let mut ty = k.ty(o.value);
            if ty == Ty::Bool {
                ty = Ty::U32;
            }
            if let Some(p) = self
                .tf
                .iter_mut()
                .find(|p| p.ty == ty && p.fields.len() < 4)
            {
                p.fields.push(o.name.clone());
            } else {
                self.tf.push(Pack {
                    ty,
                    fields: vec![o.name.clone()],
                });
            }
        }
        self.interleaved = match k.interface.tf_mode {
            TfMode::Auto => self.tf.len() > 4,
            TfMode::Separate => false,
            TfMode::Interleaved => true,
        };
        if self.tf.len() > if self.interleaved { 16 } else { 4 } {
            return Err("transform feedback exceeds the WebGL2 component limit".into());
        }
        Ok(())
    }

    pub fn json(&self) -> String {
        let mut attrs = vec![];
        for a in &self.attributes {
            let i = a.location;
            let ty = match a.ty {
                Ty::F32 => "FLOAT",
                Ty::I32 => "INT",
                _ => "UNSIGNED_INT",
            };
            let size = a.fields.len();
            attrs.push(format!(r#"{{"location":{i},"symbol":"a{i}","vbo":{i},"fields":[{}],"type":"{ty}","size":{size},"normalized":false,"stride":{},"offset":0,"divisor":{},"pointer":"{}"}}"#,
                strings(&a.fields),size*4,a.divisor,a.pointer()));
        }
        let mut uniforms = vec![];
        for (i, u) in self.uniforms.iter().enumerate() {
            uniforms.push(format!(r#"{{"name":"{}","symbol":"u{i}","type":"{}","fields":[{}],"offset":{},"matrixStride":{}}}"#,
                u.name,gl_type(u.ty,u.fields.len()),strings(&u.fields),u.offset,if u.fields.len()==16 {16}else{0}));
        }
        let vars = self
            .varyings
            .iter()
            .map(|v| {
                format!(
                    r#"{{"name":"{}","symbol":"{}","type":"{}","flat":{}}}"#,
                    v.name,
                    v.symbol(),
                    gl_type(v.ty, 1),
                    v.ty.integer()
                )
            })
            .collect::<Vec<_>>();
        let samplers = self
            .samplers
            .iter()
            .enumerate()
            .map(|(i, name)| {
                format!(r#"{{"name":"{name}","symbol":"s{i}","type":"sampler2D","unit":{i}}}"#)
            })
            .collect::<Vec<_>>();
        let mode = if self.interleaved {
            "INTERLEAVED_ATTRIBS"
        } else {
            "SEPARATE_ATTRIBS"
        };
        let mut tf = vec![];
        for (i, p) in self.tf.iter().enumerate() {
            let (buf, offset, stride) = if self.interleaved {
                (0, i * 16, self.tf.len() * 16)
            } else {
                (i, 0, 16)
            };
            tf.push(format!(r#"{{"symbol":"tf{i}","type":"{}","fields":[{}],"buffer":{buf},"offset":{offset},"stride":{stride}}}"#,
                gl_type(p.ty,4),strings(&p.fields)));
        }
        format!(
            r#"{{"version":1,"vao":{{"attributes":[{}]}},"vboCount":{},"ubo":{{"block":"VuroParams","binding":0,"size":{},"fields":[{}]}},"samplers":[{}],"varyings":[{}],"tf":{{"mode":"{mode}","varyings":[{}]}}}}"#,
            attrs.join(","),
            attrs.len(),
            self.block_size(),
            uniforms.join(","),
            samplers.join(","),
            vars.join(","),
            tf.join(",")
        )
    }
}
