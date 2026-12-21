// SPDX-License-Identifier: Apache-2.0
//! GLSL ES 3.00 from the same typed values used by the WebAssembly backend.
mod bindings;
mod emit;
mod validate;

pub use bindings::{Attribute, Bindings, Pack, Uniform, Varying};
pub use validate::{validate, validate_link, validate_shader};
use vuro_web_ir::{Kernel, Result, Stage, Ty};

#[derive(Clone, Debug)]
pub struct Program {
    pub vertex: String,
    pub fragment: String,
    pub bindings: Bindings,
}

/// Transform feedback captures the final values of written columns only.
/// The interleaved fallback packs up to the WebGL2 minimum of 64 components.
pub fn emit_tf(k: &Kernel) -> Result<Program> {
    k.validate()?;
    if k.stage() != Stage::TfMap {
        return Err("expected tf-map stage".into());
    }
    let mut bindings = Bindings::default();
    bindings.add_inputs(k, false)?;
    bindings.pack(k)?;
    let vertex = emit::shader(k, &bindings)?;
    let fragment = format!(
        "{}layout(location = 0) out vec4 color;\nvoid main() {{\n    color = vec4(0.0);\n}}\n",
        emit::HEADER
    );
    let program = Program {
        vertex,
        fragment,
        bindings,
    };
    validate(&program)?;
    Ok(program)
}

/// Link by Vuro field name before assigning GLSL identifiers. Both stages
/// use the same uniform block layout, including stage-private parameters.
pub fn emit_graphics(v: &Kernel, f: &Kernel) -> Result<Program> {
    v.validate()?;
    f.validate()?;
    if (v.stage(), f.stage()) != (Stage::Vertex, Stage::Fragment) {
        return Err("expected vertex and fragment entries".into());
    }
    let mut bindings = Bindings::default();
    bindings.add_inputs(v, false)?;
    bindings.vertex_outputs(v)?;
    bindings.add_inputs(f, false)?;
    let program = Program {
        vertex: emit::shader(v, &bindings)?,
        fragment: emit::shader(f, &bindings)?,
        bindings,
    };
    validate(&program)?;
    Ok(program)
}

/// For standalone compilation. Use emit_graphics for paired stages so that
/// the shared std140 block is sized and ordered identically.
pub fn emit_stage(k: &Kernel) -> Result<(String, Bindings)> {
    k.validate()?;
    let mut b = Bindings::default();
    b.add_inputs(k, true)?;
    match k.stage() {
        Stage::Vertex => b.vertex_outputs(k)?,
        Stage::Fragment => {}
        _ => return Err("standalone stage must be vertex or fragment".into()),
    }
    let s = emit::shader(k, &b)?;
    validate_shader(&s, k.stage())?;
    Ok((s, b))
}

fn gl_type(ty: Ty, width: usize) -> &'static str {
    match (ty, width) {
        (Ty::F32, 1) => "float",
        (Ty::I32, 1) => "int",
        (Ty::U32, 1) => "uint",
        (Ty::Bool, 1) => "bool",
        (Ty::F32, 2) => "vec2",
        (Ty::F32, 3) => "vec3",
        (Ty::F32, 4) => "vec4",
        (Ty::F32, 16) => "mat4",
        (Ty::I32, 2) => "ivec2",
        (Ty::I32, 3) => "ivec3",
        (Ty::I32, 4) => "ivec4",
        (Ty::U32, 2) => "uvec2",
        (Ty::U32, 3) => "uvec3",
        (Ty::U32, 4) => "uvec4",
        _ => "invalid",
    }
}
