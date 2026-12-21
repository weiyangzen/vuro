// SPDX-License-Identifier: Apache-2.0
//! Recursive descent for the emitted GLSL ES subset. This deliberately rejects
//! general GLSL constructs outside the generator's grammar.
use super::{gl_type, Program};
use std::collections::{BTreeMap, BTreeSet};
use vuro_web_ir::{Result, Stage};

#[derive(Default)]
struct Reflection {
    inputs: BTreeMap<String, (String, bool)>,
    outputs: BTreeMap<String, (String, bool)>,
    locations: BTreeMap<usize, (String, String)>,
    block: Vec<(String, String)>,
    samplers: Vec<String>,
}

fn lex(mut s: &str) -> Result<Vec<&str>> {
    let mut out = vec![];
    s = s
        .strip_prefix("#version 300 es\n")
        .ok_or("expected GLSL ES 300 header")?;
    while !s.is_empty() {
        let b = s.as_bytes();
        let mut n = 1;
        match b[0] {
            b' ' | b'\t' | b'\r' | b'\n' => {
                s = &s[1..];
                continue;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while n < b.len() && (b[n].is_ascii_alphanumeric() || b[n] == b'_') {
                    n += 1;
                }
            }
            b'0'..=b'9' => {
                while n < b.len() && b[n].is_ascii_digit() {
                    n += 1;
                }
                if b.get(n) == Some(&b'.') {
                    n += 1;
                    while n < b.len() && b[n].is_ascii_digit() {
                        n += 1;
                    }
                }
                if matches!(b.get(n), Some(b'e' | b'E')) {
                    n += 1;
                    if matches!(b.get(n), Some(b'+' | b'-')) {
                        n += 1;
                    }
                    while n < b.len() && b[n].is_ascii_digit() {
                        n += 1;
                    }
                }
                if b.get(n) == Some(&b'u') {
                    n += 1;
                }
            }
            b'(' | b')' | b'{' | b'}' | b'[' | b']' | b';' | b',' | b'.' | b'?' | b':' | b'~'
            | b'+' | b'-' | b'*' | b'/' | b'^' => {}
            b'=' | b'!' | b'>' | b'<' | b'&' | b'|' => {
                if b.len() > 1
                    && matches!(
                        &b[..2],
                        b"==" | b"!=" | b">=" | b"<=" | b"<<" | b">>" | b"&&" | b"||"
                    )
                {
                    n = 2;
                }
            }
            _ => return Err("unexpected GLSL character".into()),
        }
        out.push(&s[..n]);
        s = &s[n..];
    }
    Ok(out)
}

fn scalar(t: &str) -> bool {
    matches!(t, "int" | "uint" | "float" | "bool")
}
fn int(t: &str) -> bool {
    matches!(t, "int" | "uint") || t.starts_with("ivec") || t.starts_with("uvec")
}
fn vector(t: &str) -> Option<(&'static str, usize)> {
    let s = match t.get(..t.len().checked_sub(1)?)? {
        "vec" => "float",
        "ivec" => "int",
        "uvec" => "uint",
        _ => return None,
    };
    let w = (t.as_bytes().last()? as &u8).checked_sub(b'0')? as usize;
    (2..=4).contains(&w).then_some((s, w))
}

struct Parser<'a> {
    tokens: std::vec::IntoIter<&'a str>,
    vars: BTreeMap<&'a str, &'a str>,
    reflection: Reflection,
    frag: bool,
}
impl<'a> Parser<'a> {
    fn next(&mut self) -> Result<&'a str> {
        self.tokens
            .next()
            .ok_or_else(|| "unexpected end of shader".into())
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.tokens.as_slice().first() == Some(&s) {
            self.tokens.next();
            true
        } else {
            false
        }
    }
    fn require(&mut self, s: &str) -> Result<()> {
        let token = self.next()?;
        if s != token {
            return Err(format!("expected {s}, got {token}"));
        }
        Ok(())
    }
    fn integer(&mut self) -> Result<usize> {
        self.next()?
            .parse()
            .map_err(|_| "expected unsigned integer".into())
    }
    fn decl(&mut self, ty: &'a str) -> Result<&'a str> {
        let name = self.next()?;
        if !name.as_bytes()[0].is_ascii_alphabetic()
            || name.starts_with("gl_")
            || name.contains("__")
            || matches!(
                name,
                "void"
                    | "main"
                    | "uniform"
                    | "in"
                    | "out"
                    | "flat"
                    | "true"
                    | "false"
                    | "return"
                    | "if"
                    | "else"
                    | "for"
                    | "while"
                    | "layout"
            )
            || scalar(name)
            || vector(name).is_some()
            || self.vars.insert(name, ty).is_some()
        {
            return Err(format!("invalid or duplicate identifier {name}"));
        }
        Ok(name)
    }
    fn declaration(&mut self) -> Result<()> {
        let mut location = None;
        if self.eat("layout") {
            self.require("(")?;
            if self.eat("std140") {
                if !self.reflection.block.is_empty() {
                    return Err("duplicate UBO".into());
                }
                for s in [")", "uniform", "VuroParams", "{"] {
                    self.require(s)?;
                }
                while !self.eat("}") {
                    let t = self.next()?;
                    if !(scalar(t) || vector(t).is_some() || t == "mat4") {
                        return Err("invalid std140 type".into());
                    }
                    let name = self.decl(t)?;
                    self.require(";")?;
                    self.reflection.block.push((name.into(), t.into()));
                }
                if self.reflection.block.is_empty() {
                    return Err("empty block".into());
                }
                return self.require(";");
            }
            self.require("location")?;
            self.require("=")?;
            location = Some(self.integer()?);
            self.require(")")?;
        }
        if self.eat("uniform") {
            if !self.frag || location.is_some() {
                return Err("invalid sampler stage".into());
            }
            self.require("highp")?;
            self.require("sampler2D")?;
            let name = self.decl("sampler2D")?;
            self.reflection.samplers.push(name.into());
            return self.require(";");
        }
        let flat = self.eat("flat");
        let input = self.eat("in");
        if !input {
            self.require("out")?;
        }
        let t = self.next()?;
        if t == "bool" || (!scalar(t) && vector(t).is_none()) {
            return Err("invalid interface type".into());
        }
        let varying = input == self.frag;
        if varying == location.is_some() || flat != (varying && int(t)) {
            return Err("invalid interpolation or location".into());
        }
        let name = self.decl(t)?;
        if let Some(loc) = location {
            if loc >= 16
                || (self.frag && (loc != 0 || t != "vec4" || name != "color"))
                || self
                    .reflection
                    .locations
                    .insert(loc, (name.into(), t.into()))
                    .is_some()
            {
                return Err(format!("bad or duplicate location {loc}"));
            }
        }
        let vars = if input {
            &mut self.reflection.inputs
        } else {
            &mut self.reflection.outputs
        };
        vars.insert(name.into(), (t.into(), flat));
        self.require(";")
    }
    fn call(&mut self, name: &'a str, depth: usize) -> Result<&'a str> {
        let mut args = vec![self.expr(depth)?];
        while self.eat(",") {
            args.push(self.expr(depth)?);
        }
        self.require(")")?;
        if scalar(name) && args.len() == 1 && scalar(args[0]) {
            return Ok(name);
        }
        if let Some((base, n)) = vector(name) {
            if (args.len() == n || args.len() == 1) && args.iter().all(|t| *t == base) {
                return Ok(name);
            }
        }
        if name == "texture" && args == ["sampler2D", "vec2"] {
            return Ok("vec4");
        }
        let arity = match name {
            "abs" | "sqrt" | "floor" | "ceil" | "cos" | "sin" | "exp" => 1,
            "min" | "max" | "atan" => 2,
            "clamp" => 3,
            _ => return Err(format!("illegal call or constructor {name}")),
        };
        if args.len() != arity || args.iter().any(|t| *t != "float") {
            return Err(format!("wrong signature for {name}"));
        }
        Ok("float")
    }
    fn expr(&mut self, depth: usize) -> Result<&'a str> {
        if depth > 32 {
            return Err("expression nesting".into());
        }
        let d = depth + 1;
        let token = self.next()?;
        let mut ty = match token {
            "(" => {
                let a = self.expr(d)?;
                let op = self.next()?;
                let b = self.expr(d)?;
                let r = if op == "?" && a == "bool" {
                    self.require(":")?;
                    if self.expr(d)? != b {
                        return Err("inconsistent select".into());
                    }
                    b
                } else if a != b || !scalar(a) {
                    return Err("binary type mismatch".into());
                } else {
                    match op {
                        "+" | "-" | "*" | "/" if a != "bool" => a,
                        "&" | "|" | "^" | "<<" | ">>" if int(a) => a,
                        "==" | "!=" => "bool",
                        "<" | "<=" | ">" | ">=" if a != "bool" => "bool",
                        "&&" | "||" if a == "bool" => "bool",
                        _ => return Err("bad binary operator".into()),
                    }
                };
                self.require(")")?;
                r
            }
            "-" | "~" | "!" => {
                let t = self.expr(d)?;
                if !matches!(
                    (token, t),
                    ("-", "int" | "float") | ("~", "int" | "uint") | ("!", "bool")
                ) {
                    return Err("bad unary operator".into());
                }
                t
            }
            "true" | "false" => "bool",
            "gl_VertexID" | "gl_InstanceID" if !self.frag => "int",
            s if s.as_bytes()[0].is_ascii_digit() => {
                if let Some(s) = s.strip_suffix('u') {
                    s.parse::<u32>().map_err(|_| "invalid uint")?;
                    "uint"
                } else if s.contains(['.', 'e', 'E']) {
                    if !s.parse::<f32>().is_ok_and(|x| x.is_finite()) {
                        return Err("invalid float".into());
                    }
                    "float"
                } else {
                    s.parse::<i32>().map_err(|_| "invalid int")?;
                    "int"
                }
            }
            s if self.eat("(") => self.call(s, d)?,
            s => *self
                .vars
                .get(s)
                .ok_or_else(|| format!("unknown value {s}"))?,
        };
        if self.eat("[") {
            if ty != "mat4" || self.integer()? > 3 {
                return Err("invalid matrix index".into());
            }
            self.require("]")?;
            ty = "vec4";
        }
        if self.eat(".") {
            let (base, n) = vector(ty).ok_or("expected vector")?;
            let field = self.next()?;
            if field.len() != 1 || !"xyzw"[..n].contains(field) {
                return Err("invalid component".into());
            }
            ty = base;
        }
        Ok(ty)
    }
    fn parse(mut self) -> Result<Reflection> {
        for t in ["float", "int"] {
            for s in ["precision", "highp", t, ";"] {
                self.require(s)?;
            }
        }
        while !self.eat("void") {
            self.declaration()?;
        }
        for s in ["main", "(", ")", "{"] {
            self.require(s)?;
        }
        let mut assigned = BTreeSet::new();
        while !self.eat("}") {
            let tok = self.next()?;
            let (name, ty) = if scalar(tok) {
                (self.decl(tok)?, tok)
            } else {
                let ty = match tok {
                    "gl_Position" if !self.frag => "vec4",
                    "gl_PointSize" if !self.frag => "float",
                    _ if self.reflection.outputs.contains_key(tok) => self.vars[tok],
                    _ => return Err(format!("non-writable output {tok}")),
                };
                (tok, ty)
            };
            if !assigned.insert(name) {
                return Err(format!("duplicate write {name}"));
            }
            self.require("=")?;
            let local = scalar(tok);
            if local {
                self.vars.remove(name);
            }
            let rhs = self.expr(0)?;
            if rhs != ty {
                return Err(format!("assignment to {name} expects {ty}, found {rhs}"));
            }
            if local {
                self.vars.insert(name, ty);
            }
            self.require(";")?;
        }
        if self.tokens.next().is_some()
            || !assigned.contains(if self.frag { "color" } else { "gl_Position" })
            || self
                .reflection
                .outputs
                .keys()
                .any(|k| !assigned.contains(k.as_str()))
        {
            return Err("missing output or trailing code".into());
        }
        Ok(self.reflection)
    }
}

fn reflect(src: &str, frag: bool) -> Result<Reflection> {
    Parser {
        tokens: lex(src)?.into_iter(),
        vars: BTreeMap::new(),
        frag,
        reflection: Reflection::default(),
    }
    .parse()
}
pub fn validate_shader(s: &str, stage: Stage) -> Result<()> {
    if stage == Stage::WasmKernel {
        return Err("invalid shader stage".into());
    }
    reflect(s, stage == Stage::Fragment).map(|_| ())
}
fn link(vertex: &str, fragment: &str) -> Result<(Reflection, Reflection)> {
    let v = reflect(vertex, false)?;
    let f = reflect(fragment, true)?;
    for (name, t) in &f.inputs {
        if v.outputs.get(name) != Some(t) {
            return Err(format!("unlinked varying {name}"));
        }
    }
    if !v.block.is_empty() && !f.block.is_empty() && v.block != f.block {
        return Err("std140 linkage mismatch".into());
    }
    Ok((v, f))
}
pub fn validate_link(vertex: &str, fragment: &str) -> Result<()> {
    link(vertex, fragment).map(|_| ())
}
pub fn validate(program: &Program) -> Result<()> {
    let (v, f) = link(&program.vertex, &program.fragment)?;
    let b = &program.bindings;
    if v.locations.len() != b.attributes.len()
        || f.samplers.len() != b.samplers.len()
        || v.outputs.len() != b.tf.len() + b.varyings.len()
        || f.inputs.len() != b.varyings.len()
    {
        return Err("reflected binding count mismatch".into());
    }
    for (i, a) in b.attributes.iter().enumerate() {
        if a.location != i
            || a.divisor > 1
            || !(1..=4).contains(&a.fields.len())
            || v.locations.get(&i) != Some(&(format!("a{i}"), gl_type(a.ty, a.fields.len()).into()))
        {
            return Err("VAO layout mismatch".into());
        }
    }
    for (i, s) in f.samplers.iter().enumerate() {
        if *s != format!("s{i}") {
            return Err("sampler mismatch".into());
        }
    }
    let mut offset = 0;
    let mut block = vec![];
    for (i, u) in b.uniforms.iter().enumerate() {
        let len = u.fields.len();
        let alignment = match len {
            1 => 4,
            2 => 8,
            3 | 4 | 16 => 16,
            _ => return Err("std140 width".into()),
        };
        offset = (offset + alignment - 1) & !(alignment - 1);
        if u.offset != offset {
            return Err("std140 offset".into());
        }
        offset += len * 4;
        block.push((format!("u{i}"), gl_type(u.ty, len).into()));
    }
    if v.block != block
        || (b.tf.is_empty() && f.block != block)
        || (!b.tf.is_empty() && !f.block.is_empty())
        || b.block_size() > 16384
        || b.block_size() != (offset + 15) & !15
    {
        return Err("UBO layout mismatch".into());
    }
    for var in &b.varyings {
        if f.inputs.get(&var.symbol()) != Some(&(gl_type(var.ty, 1).into(), var.ty.integer())) {
            return Err("varying manifest mismatch".into());
        }
    }
    if b.tf.len() > if b.interleaved { 16 } else { 4 } {
        return Err("TF capacity".into());
    }
    let mut seen = BTreeSet::new();
    for (i, p) in b.tf.iter().enumerate() {
        if !(1..=4).contains(&p.fields.len())
            || p.fields.iter().any(|s| !seen.insert(s))
            || v.outputs.get(&format!("tf{i}")) != Some(&(gl_type(p.ty, 4).into(), p.ty.integer()))
        {
            return Err("TF layout mismatch".into());
        }
    }
    Ok(())
}
