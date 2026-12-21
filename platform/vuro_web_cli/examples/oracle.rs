// SPDX-License-Identifier: Apache-2.0
//! Independent CPU vectors, genuine Rust command streams and mutation sites
//! located by decoding the binaries produced by the CLI.
use std::{fs, path::PathBuf};
use vuro_wasm_simd_opt::decode::{exports, Instruction::*};
use vuro_web_ir::{compile, Kernel, RefEval, Stage, Value, Value::*};
use vuro_webgl2_rt::{Command::*, Encoder, Limits};

const ROWS: u32 = 257;
const WIDE: u32 = 73;
const W: usize = 32;
const H: usize = 24;
const BASE: u32 = 16384;

fn floats(xs: &[Value]) -> Vec<String> {
    xs.iter()
        .map(|x| match x {
            F32(x) => format!("{x:?}"),
            U32(x) => x.to_string(),
            I32(x) => x.to_string(),
            _ => panic!("unexpected oracle type"),
        })
        .collect()
}
fn maps(k: &Kernel, n: u32, wide: bool) -> String {
    let mut ev = RefEval::new(k).unwrap();
    let mut rows = vec![];
    for i in 0..n {
        let x = (i as f32 - 126.75) * 0.03125;
        let input = if wide {
            vec![F32(x)]
        } else {
            vec![
                F32(x),
                F32(((i * 29) % 193) as f32 * 0.03125 - 2.8125 + 0.015625),
                F32((i as f32 - 100.5) * 0.015625),
                F32((i % 21) as f32 * 0.1 - 1.0),
                F32(0.),
                U32(0x8a45_247d ^ (i * 711)),
                I32(i as i32 - 133),
                F32(0.125),
                F32(1.25),
            ]
        };
        let out = ev.row(i, &input).unwrap();
        rows.push(format!(
            "[[{}],[{}]]",
            floats(&input).join(","),
            floats(&out).join(",")
        ));
    }
    format!("[{}]", rows.join(","))
}

fn pixels(vert: &Kernel, frag: &Kernel) -> Vec<u8> {
    let mut v = RefEval::new(vert).unwrap();
    let mut f = RefEval::new(frag).unwrap();
    let vs = [(-1., -1.), (3., -1.), (-1., 3.)]
        .map(|(x, y)| v.row(0, &[F32(x), F32(y), U32(3), F32(1.)]).unwrap());
    let component = |j: usize, i: usize| match vs[j][i] {
        F32(x) => x,
        _ => panic!("expected float"),
    };
    let mut image = vec![];
    // Equal clip w. Interpolate the actual vertex outputs at pixel centers.
    for y in 0..H {
        for x in 0..W {
            let a = (2. * (x as f32 + 0.5) / W as f32 - 1. - component(0, 0))
                / (component(1, 0) - component(0, 0));
            let b = (2. * (y as f32 + 0.5) / H as f32 - 1. - component(0, 1))
                / (component(2, 1) - component(0, 1));
            let interp =
                |i| F32(component(0, i) * (1. - a - b) + component(1, i) * a + component(2, i) * b);
            let result = f
                .row_with(
                    0,
                    &[interp(4), interp(5), vs[2][6], F32(0.75), U32(0)],
                    |unit, _, _| {
                        assert_eq!(unit, 0);
                        Ok([204. / 255., 0., 0., 1.])
                    },
                )
                .unwrap();
            for v in result {
                let F32(c) = v else { panic!("expected color") };
                image.push((255. * c.clamp(0., 1.)).round() as u8);
            }
        }
    }
    image
}

fn stream(sizes: &[u32], ubo: bool, rows: u32, multi: bool) -> Vec<u32> {
    let mut buf = [0; 1024];
    let mut capacities = sizes.to_vec();
    if ubo {
        capacities.push(16);
    }
    let limits = Limits {
        memory_bytes: 131072,
        buffer_sizes: &capacities,
        pipeline_count: 1,
        feedback_count: 1,
        uniform_bindings: 1,
    };
    let mut e = Encoder::new(&mut buf, limits).unwrap();
    for (i, &bytes) in sizes.iter().enumerate() {
        e.push(UploadSoaRange {
            buffer: i as u32,
            dst: 0,
            src: BASE + 2048 + i as u32 * 4096,
            bytes,
        })
        .unwrap();
    }
    if ubo {
        e.push(UpdateUbo {
            buffer: sizes.len() as u32,
            binding: 0,
            dst: 0,
            src: BASE + 1024,
            bytes: 16,
        })
        .unwrap();
    }
    e.push(BindPipeline { pipeline: 0 }).unwrap();
    if rows != 0 {
        e.push(RunTransformFeedback {
            feedback: 0,
            first: 0,
            count: rows,
        })
        .unwrap();
    } else if multi {
        e.push(MultiDrawElements {
            mode: 4,
            index_type: 0x1403,
            counts: BASE + 512,
            offsets: BASE + 544,
            draws: 2,
        })
        .unwrap();
    } else {
        e.push(DrawInstanced {
            mode: 4,
            first: 0,
            count: 3,
            instances: 1,
        })
        .unwrap();
    }
    e.push(FencePace).unwrap();
    e.finish()
        .unwrap()
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn main() {
    let path = PathBuf::from(std::env::args_os().nth(1).expect("artifact directory"));
    let kernels = compile(include_str!("wave.vuro"), include_str!("wave.web.json")).unwrap();
    let get = |name: &str| {
        kernels
            .iter()
            .find(|k| k.entry() == name && k.stage() != Stage::WasmKernel)
            .unwrap()
    };
    let mut mutations = Vec::new();
    for vector in [false, true] {
        let target = if vector { "simd128" } else { "scalar" };
        let file = format!("advance.wasm32-{target}.wasm");
        let bytes = fs::read(path.join(&file)).unwrap();
        let decoded = exports(&bytes).unwrap();
        for (a, b, c, d) in [
            (0x92, 0x93, 0xe4, 0xe5),
            (0x93, 0x92, 0xe5, 0xe4),
            (0x94, 0x92, 0xe6, 0xe4),
            (0x95, 0x94, 0xe7, 0xe6),
            (0x91, 0x8b, 0xe3, 0xe0),
            (0x8e, 0x8d, 0x68, 0x67),
            (0x97, 0x96, 0xe9, 0xe8),
            (0x5e, 0x5d, 0x44, 0x43),
        ] {
            let op = if vector { Simd(c) } else { Core(a) };
            let at = decoded["advance"]
                .iter()
                .find(|x| x.loop_depth > 0 && x.instruction == op)
                .unwrap()
                .offset
                + usize::from(vector);
            let replacement = if vector { d } else { b };
            assert_eq!(bytes[at], if vector { c as u8 } else { a });
            mutations.push(format!(
                r#"{{"file":"{file}","offset":{at},"from":{},"to":{replacement}}}"#,
                bytes[at]
            ));
        }
    }
    println!(
        r#"{{"advance":{},"expand":{},"pixels":{:?},"width":{W},"height":{H},"base":{BASE},
    "streams":{{"advance":{:?},"expand":{:?},"draw":{:?},"multi":{:?}}},"mutations":[{}]}}"#,
        maps(get("advance"), ROWS, false),
        maps(get("expand"), WIDE, true),
        pixels(get("screen"), get("paint")),
        stream(&[ROWS * 4; 6], true, ROWS, false),
        stream(&[WIDE * 4], false, WIDE, false),
        stream(&[24, 4], true, 0, false),
        stream(&[24, 4], true, 0, true),
        mutations.join(",")
    );
}
