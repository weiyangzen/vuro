// SPDX-License-Identifier: Apache-2.0
//! Zero-import WebAssembly compiler for checked row maps.
//! See README.md for the descriptor and lifted row ABIs.
mod binary;
mod codegen;
pub mod decode;
mod math;
mod runtime;

use binary::*;
use std::collections::BTreeMap;
use vuro_web_ir::{Binding, Kernel, Op, Result, Ty};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Simd128,
    Scalar,
}
impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Self::Simd128 => "wasm32-simd128",
            Self::Scalar => "wasm32-scalar",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub kind: &'static str,
    pub ty: Ty,
}
#[derive(Clone, Debug)]
pub struct Artifact {
    pub wasm: Vec<u8>,
    pub params: Vec<Param>,
    pub invariant_nodes: usize,
    pub hoisted_pointers: usize,
    pub length_loads: usize,
    pub inlined_calls: usize,
}
impl Artifact {
    pub fn abi_json(&self) -> String {
        let args = self
            .params
            .iter()
            .map(|p| {
                format!(
                    r#"{{"name":"{}","kind":"{}","type":"{}"}}"#,
                    p.name,
                    p.kind,
                    p.ty.name()
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            r#"{{"params":[{args}],"invariants":{},"hoistedPointers":{},"lengthLoads":{},"inlinedCalls":{},"heapBase":{HEAP_BASE},"alignment":16}}"#,
            self.invariant_nodes, self.hoisted_pointers, self.length_loads, self.inlined_calls
        )
    }
}

fn scalar(ty: Ty) -> u8 {
    if ty == Ty::F32 {
        F32
    } else {
        I32
    }
}

/// Descriptor arguments retain Vuro source order. A scalar-return or
/// flat-struct-return row function is lifted to a batch of flat arrays.
pub fn emit(k: &Kernel, target: Target) -> Result<Artifact> {
    k.validate()?;
    if !k.stage().is_map() {
        return Err("Wasm requires wasm-kernel or tf-map".into());
    }
    if k.inputs.len() + k.outputs.len() > 256 {
        return Err("too many Web ABI slots".into());
    }
    let simd = target == Target::Simd128;
    let mut m = Module::default();
    runtime::install(&mut m, simd);
    let mut helpers = BTreeMap::new();
    let live = k.live();
    for (n, used) in k.nodes.iter().zip(&live) {
        if let Op::Math(op, _) = n.op {
            if *used && !helpers.contains_key(&op) {
                if let Some(f) = math::helper(op) {
                    helpers.insert(op, m.add(f));
                }
            }
        }
    }
    let mut params = vec![];
    let mut bindings = vec![];
    let mut headers = vec![usize::MAX; k.buffers.len()];
    let mut signature = vec![];
    let mut param = |name: &str, kind: &'static str, ty: Ty| {
        let id = params.len();
        params.push(Param {
            name: name.into(),
            kind,
            ty,
        });
        signature.push(if kind == "uniform" { scalar(ty) } else { I32 });
        id
    };
    if k.domain.is_none() {
        param("count", "count", Ty::U32);
    }
    for x in &k.inputs {
        bindings.push(match x.binding {
            Binding::Column { buffer, .. } => {
                if headers[buffer] == usize::MAX {
                    let b = &k.buffers[buffer];
                    headers[buffer] =
                        param(&b.name, if b.table { "table" } else { "slice" }, Ty::U32);
                }
                headers[buffer]
            }
            Binding::Attribute => param(&x.name, "input", x.ty),
            Binding::Uniform => param(&x.name, "uniform", x.ty),
            _ => return Err("invalid Wasm binding".into()),
        });
    }
    let mut outputs = vec![];
    if k.domain.is_none() {
        for o in &k.outputs {
            outputs.push(param(&o.name, "output", k.ty(o.value)));
        }
    }
    let mut f = Func::new(k.entry(), &signature, &[]);
    let mut length_loads = 0;
    let mut hoisted_pointers = 0;
    let len = if let Some(d) = k.domain {
        let l = f.local(I32);
        for (b, &ptr) in k.buffers.iter().zip(&headers) {
            let size = f.local(I32);
            f.int(if b.table { 8 + 4 * b.columns as i32 } else { 8 });
            f.set(size);
            f.range(ptr, size);
        }
        f.get(headers[d]);
        f.mem(0x28, if k.buffers[d].table { 0 } else { 4 });
        f.set(l);
        length_loads += 1;
        for (i, b) in k.buffers.iter().enumerate() {
            if b.guard && i != d {
                f.get(headers[i]);
                f.mem(0x28, if b.table { 0 } else { 4 });
                f.get(l);
                f.op(0x47);
                f.trap_if();
                length_loads += 1;
            }
        }
        l
    } else {
        0
    };
    f.get(len);
    f.op(0x45);
    f.when();
    f.op(0x0f);
    f.end();
    let bytes = f.byte_count(len);
    let mut ranges = vec![];
    for (i, x) in k.inputs.iter().enumerate() {
        match x.binding {
            Binding::Column { buffer, column } => {
                let p = f.local(I32);
                f.get(headers[buffer]);
                f.mem(
                    0x28,
                    if k.buffers[buffer].table {
                        8 + 4 * column
                    } else {
                        0
                    },
                );
                f.set(p);
                bindings[i] = p;
                hoisted_pointers += 1;
                ranges.push((p, k.outputs.iter().any(|o| o.column == Some(i))));
            }
            Binding::Attribute => ranges.push((bindings[i], false)),
            _ => {}
        }
    }
    if k.domain.is_some() {
        for o in &k.outputs {
            outputs.push(bindings[o.column.ok_or("missing store")?]);
        }
    } else {
        ranges.extend(outputs.iter().map(|p| (*p, true)));
    }
    // Forbid loop-carried aliases. Comparing unsigned, prevalidated
    // byte ranges also catches partially overlapping tails.
    for &(p, _) in &ranges {
        f.range(p, bytes);
    }
    for (i, &(p, w)) in ranges.iter().enumerate() {
        for &(q, v) in &ranges[..i] {
            if w || v {
                f.get(p);
                f.get(q);
                f.get(bytes);
                f.op(0x6a);
                f.op(0x49);
                f.get(q);
                f.get(p);
                f.get(bytes);
                f.op(0x6a);
                f.op(0x49);
                f.op(0x71);
                f.trap_if();
            }
        }
    }
    let invariant_nodes = codegen::loops(&mut f, k, simd, &bindings, &outputs, len, &helpers)?;
    m.add(f);
    Ok(Artifact {
        wasm: m.finish(),
        params,
        invariant_nodes,
        hoisted_pointers,
        length_loads,
        inlined_calls: k.inlined_calls,
    })
}
