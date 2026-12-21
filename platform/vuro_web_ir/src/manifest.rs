// SPDX-License-Identifier: Apache-2.0
//! The interface grammar is intentionally small. Only identifier strings,
//! arrays, and objects are valid values. Unknown and duplicate keys are errors.
use crate::Result;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Stage {
    WasmKernel,
    TfMap,
    Vertex,
    Fragment,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Self::WasmKernel => "wasm-kernel",
            Self::TfMap => "tf-map",
            Self::Vertex => "vertex",
            Self::Fragment => "fragment",
        }
    }

    pub fn is_map(self) -> bool {
        matches!(self, Self::TfMap | Self::WasmKernel)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TfMode {
    Auto,
    Separate,
    Interleaved,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub entry: String,
    pub stage: Stage,
    pub uniforms: BTreeSet<String>,
    pub instances: BTreeSet<String>,
    pub samplers: BTreeSet<String>,
    pub tf_mode: TfMode,
}

pub(crate) fn ident(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
}

enum Json {
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

struct Parser<'a>(&'a [u8]);

impl Parser<'_> {
    fn eat(&mut self, c: u8) -> bool {
        while matches!(self.0.first(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.0 = &self.0[1..];
        }
        if self.0.first() == Some(&c) {
            self.0 = &self.0[1..];
            true
        } else {
            false
        }
    }

    fn string(&mut self) -> Result<String> {
        if !self.eat(b'"') {
            return Err("expected interface string".into());
        }
        let mut s = String::new();
        while let Some((&c, tail)) = self.0.split_first() {
            self.0 = tail;
            match c {
                b'"' => return Ok(s),
                b'\\' if tail.first() == Some(&b'u') && tail.len() >= 5 => {
                    let code = std::str::from_utf8(&tail[1..5])
                        .ok()
                        .filter(|x| x.bytes().all(|b| b.is_ascii_hexdigit()))
                        .and_then(|x| u8::from_str_radix(x, 16).ok())
                        .filter(u8::is_ascii)
                        .ok_or("non-ASCII interface escape")?;
                    self.0 = &tail[5..];
                    s.push(code as char);
                }
                b' '..=b'~' if c != b'\\' => s.push(c as char),
                _ => return Err("expected ASCII interface identifier".into()),
            }
        }
        Err("unterminated interface string".into())
    }

    fn value(&mut self, depth: u8) -> Result<Json> {
        if depth > 4 {
            return Err("interface nesting too deep".into());
        }
        if self.eat(b'{') {
            let mut m = BTreeMap::new();
            if !self.eat(b'}') {
                loop {
                    let key = self.string()?;
                    if !self.eat(b':') {
                        return Err("expected ':'".into());
                    }
                    if m.insert(key.clone(), self.value(depth + 1)?).is_some() {
                        return Err(format!("duplicate key {key}"));
                    }
                    if self.eat(b'}') {
                        break;
                    }
                    if !self.eat(b',') {
                        return Err("expected ',' or '}'".into());
                    }
                }
            }
            Ok(Json::Obj(m))
        } else if self.eat(b'[') {
            let mut a = Vec::new();
            if !self.eat(b']') {
                loop {
                    a.push(self.value(depth + 1)?);
                    if self.eat(b']') {
                        break;
                    }
                    if !self.eat(b',') {
                        return Err("expected ',' or ']'".into());
                    }
                }
            }
            Ok(Json::Arr(a))
        } else {
            Ok(Json::Str(self.string()?))
        }
    }
}

fn names(json: Option<Json>) -> Result<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    if let Some(value) = json {
        let Json::Arr(arr) = value else {
            return Err("expected name list".into());
        };
        for v in arr {
            let Json::Str(s) = v else {
                return Err("expected parameter name".into());
            };
            if !ident(&s) || !set.insert(s.clone()) {
                return Err(format!("invalid or duplicate parameter {s}"));
            }
        }
    }
    Ok(set)
}

impl Interface {
    fn extract(v: Json) -> Result<Self> {
        let Json::Obj(mut props) = v else {
            return Err("expected stage object".into());
        };
        let Some(Json::Str(entry)) = props.remove("entry") else {
            return Err("expected entry".into());
        };
        let Some(Json::Str(stage)) = props.remove("stage") else {
            return Err("expected stage".into());
        };
        let stage = match stage.as_str() {
            "wasm-kernel" => Stage::WasmKernel,
            "tf-map" => Stage::TfMap,
            "vertex" => Stage::Vertex,
            "fragment" => Stage::Fragment,
            _ => return Err(format!("unknown stage {stage}")),
        };
        let tf_mode = match props.remove("tfMode") {
            None => TfMode::Auto,
            Some(Json::Str(s)) if stage == Stage::TfMap => match s.as_str() {
                "auto" => TfMode::Auto,
                "separate" => TfMode::Separate,
                "interleaved" => TfMode::Interleaved,
                _ => return Err(format!("invalid tfMode {s}")),
            },
            _ => return Err("tfMode requires tf-map".into()),
        };
        let x = Interface {
            entry,
            stage,
            tf_mode,
            uniforms: names(props.remove("uniforms"))?,
            instances: names(props.remove("instances"))?,
            samplers: names(props.remove("samplers"))?,
        };
        if let Some(k) = props.keys().next() {
            return Err(format!("unknown stage property {k}"));
        }
        x.validate()?;
        Ok(x)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if !ident(&self.entry)
            || matches!(
                self.entry.as_str(),
                "memory"
                    | "vuro_alloc"
                    | "vuro_alloc_zero"
                    | "vuro_heap_top"
                    | "vuro_heap_mark"
                    | "vuro_heap_rewind"
                    | "vuro_memory_copy"
                    | "vuro_memory_fill"
                    | "vuro_compact"
            )
        {
            return Err(format!("invalid or reserved entry {}", self.entry));
        }
        if (!self.instances.is_empty() && self.stage != Stage::Vertex)
            || (!self.samplers.is_empty() && self.stage != Stage::Fragment)
            || (self.tf_mode != TfMode::Auto && self.stage != Stage::TfMap)
            || !self.uniforms.is_disjoint(&self.instances)
            || !self.uniforms.is_disjoint(&self.samplers)
        {
            return Err("conflicting or stage-incompatible bindings".into());
        }
        Ok(())
    }
}

pub fn parse_manifest(src: &str) -> Result<Vec<Interface>> {
    let mut p = Parser(src.as_bytes());
    let Json::Obj(mut root) = p.value(0)? else {
        return Err("expected interface object".into());
    };
    if !p.0.is_empty() {
        // consume JSON whitespace only
        if p.0
            .iter()
            .any(|c| !matches!(c, b' ' | b'\t' | b'\r' | b'\n'))
        {
            return Err("trailing interface data".into());
        }
    }
    let stages = match root.remove("stages") {
        None => vec![Json::Obj(root)],
        Some(Json::Arr(a)) if root.is_empty() && !a.is_empty() => a,
        _ => return Err("expected nonempty stages array as only property".into()),
    };
    let mut seen = BTreeSet::new();
    stages
        .into_iter()
        .map(|x| {
            let i = Interface::extract(x)?;
            if !seen.insert((i.entry.clone(), i.stage)) {
                return Err("duplicate stage entry".into());
            }
            Ok(i)
        })
        .collect()
}
