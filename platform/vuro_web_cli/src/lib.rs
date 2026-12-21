// SPDX-License-Identifier: Apache-2.0
//! Reproducible in-memory compiler. No file names, timings or host metadata
//! enter the output. The executable publishes the manifest last.
use glsl300_backend::{emit_graphics, emit_stage, emit_tf, Program};
use std::collections::{BTreeMap, BTreeSet};
use vuro_v15_codegen::{sha256, to_hex};
use vuro_wasm_simd_opt::{emit, Target};
use vuro_web_ir::{compile, Binding, Kernel, Result, Stage};

pub const EXECUTOR: &str = include_str!("../../vuro_webgl2_rt/vuro_webgl2_executor.mjs");
pub type Files = BTreeMap<String, Vec<u8>>;
fn digest(b: &[u8]) -> String {
    to_hex(&sha256(b))
}

fn add(files: &mut Files, name: String, bytes: impl Into<Vec<u8>>) -> Result<()> {
    if files.keys().any(|s| s.eq_ignore_ascii_case(&name)) {
        return Err(format!("ambiguous output name {name}"));
    }
    files.insert(name, bytes.into());
    Ok(())
}

fn program(files: &mut Files, stem: &str, p: Program) -> Result<()> {
    add(files, format!("{stem}.vert.glsl"), p.vertex)?;
    add(files, format!("{stem}.frag.glsl"), p.fragment)?;
    add(files, format!("{stem}.bindings.json"), p.bindings.json())
}

fn descriptor(k: &Kernel) -> String {
    let mut buffers = vec![];
    for (i, b) in k.buffers.iter().enumerate() {
        let columns = k
            .inputs
            .iter()
            .filter(|x| matches!(x.binding,Binding::Column{buffer,..} if buffer==i))
            .map(|x| format!(r#"{{"name":"{}","type":"{}"}}"#, x.name, x.ty.name()))
            .collect::<Vec<_>>();
        buffers.push(format!(
            r#"{{"name":"{}","layout":"{}","inout":{},"columns":[{}]}}"#,
            b.name,
            if b.table { "table" } else { "slice" },
            b.writable,
            columns.join(",")
        ));
    }
    let outputs = k
        .outputs
        .iter()
        .map(|o| {
            format!(
                r#"{{"name":"{}","type":"{}"}}"#,
                o.name,
                k.ty(o.value).name()
            )
        })
        .collect::<Vec<_>>();
    format!(
        r#"{{"entry":"{}","stage":"{}","buffers":[{}],"outputs":[{}],"proven":{},"guarded":{}}}"#,
        k.entry(),
        k.stage().name(),
        buffers.join(","),
        outputs.join(","),
        k.proven_accesses,
        k.guarded_accesses
    )
}

pub fn build(src: &str, interface: &str, target: &str) -> Result<Files> {
    let mut requests = BTreeSet::new();
    for t in target.split(',') {
        if !matches!(t, "glsl300" | "wasm32-simd128" | "wasm32-scalar") || !requests.insert(t) {
            return Err(format!("unknown or duplicate target '{t}'"));
        }
    }
    let mut kernels = compile(src, interface)?;
    kernels.sort_by(|a, b| (a.entry(), a.stage()).cmp(&(b.entry(), b.stage())));
    let mut files = Files::new();
    let mut abi = vec![];
    let mut programs = vec![];
    let mut maps = BTreeMap::new();
    for k in &kernels {
        if !k.stage().is_map() {
            continue;
        }
        if let Some(prev) = maps.insert(k.entry(), k) {
            if prev.inputs != k.inputs || prev.outputs != k.outputs {
                return Err(format!("inconsistent map interface for {}", k.entry()));
            }
        }
    }
    for t in [Target::Simd128, Target::Scalar] {
        if !requests.contains(t.name()) {
            continue;
        }
        if maps.is_empty() {
            return Err(format!("{} needs a map entry", t.name()));
        }
        for (&entry, k) in &maps {
            let artifact = emit(k, t)?;
            let name = format!("{entry}.{}.wasm", t.name());
            abi.push(format!(
                r#"{{"entry":"{entry}","target":"{}","file":"{name}","abi":{}}}"#,
                t.name(),
                artifact.abi_json()
            ));
            add(&mut files, name, artifact.wasm)?;
        }
    }
    if requests.contains("glsl300") {
        for k in maps.values() {
            let mut map = (*k).clone();
            map.interface.stage = Stage::TfMap;
            let stem = k.entry();
            program(&mut files, stem, emit_tf(&map)?)?;
            programs.push(format!(
                r#"{{"kind":"tf-map","entry":"{stem}","stem":"{stem}"}}"#
            ));
        }
        let graphics = |stage| {
            kernels
                .iter()
                .filter(|k| k.stage() == stage)
                .collect::<Vec<_>>()
        };
        let (v, f) = (graphics(Stage::Vertex), graphics(Stage::Fragment));
        match (v.as_slice(), f.as_slice()) {
            ([], []) => {}
            ([v], [f]) => {
                let stem = format!("{}.{}", v.entry(), f.entry());
                program(&mut files, &stem, emit_graphics(v, f)?)?;
                programs.push(format!(
                    r#"{{"kind":"graphics","vertex":"{}","fragment":"{}","stem":"{stem}"}}"#,
                    v.entry(),
                    f.entry()
                ));
            }
            ([k], []) | ([], [k]) => {
                let (shader, bindings) = emit_stage(k)?;
                let suffix = if k.stage() == Stage::Vertex {
                    "vert"
                } else {
                    "frag"
                };
                let stem = k.entry();
                add(&mut files, format!("{stem}.{suffix}.glsl"), shader)?;
                add(&mut files, format!("{stem}.bindings.json"), bindings.json())?;
                programs.push(format!(
                    r#"{{"kind":"{}","entry":"{stem}","stem":"{stem}"}}"#,
                    k.stage().name()
                ));
            }
            _ => return Err("use at most one vertex/fragment pair per interface".into()),
        }
        add(&mut files, "vuro_webgl2_executor.mjs".into(), EXECUTOR)?;
    }
    let inventory = files
        .iter()
        .map(|(name, b)| {
            format!(
                r#"{{"path":"{name}","bytes":{},"sha256":"{}"}}"#,
                b.len(),
                digest(b)
            )
        })
        .collect::<Vec<_>>();
    let entries = kernels.iter().map(descriptor).collect::<Vec<_>>();
    let manifest = format!(
        r#"{{"schema":"vuro.web.v1","compiler":"{}","commandVersion":{},"sourceSha256":"{}","interfaceSha256":"{}","entries":[{}],"wasm":[{}],"glsl300":[{}],"artifacts":[{}]}}
"#,
        env!("CARGO_PKG_VERSION"),
        vuro_webgl2_rt::VERSION,
        digest(src.as_bytes()),
        digest(interface.as_bytes()),
        entries.join(","),
        abi.join(","),
        programs.join(","),
        inventory.join(",")
    );
    add(&mut files, "manifest.json".into(), manifest)?;
    Ok(files)
}
