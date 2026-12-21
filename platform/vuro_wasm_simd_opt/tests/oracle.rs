// SPDX-License-Identifier: Apache-2.0
use std::io::{BufWriter, Write};
use std::process::{Command, Stdio};
use vuro_wasm_simd_opt::{
    decode::{exports, Instruction::*},
    emit, Target,
};
use vuro_web_ir::{compile, Kernel, RefEval, Value::*};

const SPEC: &str = r#"{"entry":"run","stage":"wasm-kernel"}"#;
fn kernel(src: &str) -> Kernel {
    compile(src, SPEC)
        .unwrap_or_else(|s| panic!("{src}\n{s}"))
        .remove(0)
}
fn pair(k: &Kernel) -> [Vec<u8>; 2] {
    [Target::Simd128, Target::Scalar].map(|t| emit(k, t).unwrap().wasm)
}
const TABLE: &str = r#"
struct Row {x:f32, y:f32, id:u32}
fn integrate(a:f32,b:f32,dt:f32)->f32 {return a + b * dt;}
fn run(inout p: Table<Row>, dt:f32) {
  let d = dt * dt;
  for i in 0..p.len() {
    p.x[i] = integrate(p.x[i],p.y[i],d);
    p.y[i] = if p.x[i] < 0.0 { -p.y[i] } else { p.y[i] };
    p.id[i] = (p.id[i] ^ i) << (i & 7u32);
  }
}
"#;
const LIFT: &str = r#"
struct Pair { a:f32, b:i32 }
fn run(x:f32,i:i32)->Pair {
    return Pair {a:f32(i) + x, b:if i < 0i32 { -i } else { i }};
}
"#;
const MATH: &str = r#"
struct Res { sn:f32,cs:f32,at:f32,ex:f32 }
fn run(x:f32,y:f32)->Res {
    return Res {sn:sin(x),cs:cos(x),at:atan2(y,x),ex:exp(y)};
}
"#;

#[test]
fn decode_real_code_and_proof_licm() {
    let k = kernel(TABLE);
    let a = emit(&k, Target::Simd128).unwrap();
    assert_eq!(a.inlined_calls, 1);
    assert_eq!((a.length_loads, a.hoisted_pointers), (1, 3));
    assert!(a.invariant_nodes >= 2);
    let decoded = exports(&a.wasm).unwrap();
    for op in [
        Simd(0),
        Simd(11),
        Simd(0xe6),
        Simd(0xe4),
        Simd(0x52),
        Core(0x74),
    ] {
        assert!(
            decoded["run"]
                .iter()
                .any(|d| d.instruction == op && d.loop_depth == 1),
            "{op:?}"
        );
    }
    assert!(decoded["run"]
        .iter()
        .any(|d| d.instruction == Core(0x94) && d.loop_depth == 0));
    assert!(decoded["run"].iter().all(|d| d.instruction != Core(0x10)));
    assert_eq!(
        decoded["run"]
            .iter()
            .filter(|d| d.instruction == Core(0x28) && d.loop_depth == 0)
            .count(),
        4
    );
    assert!(decoded["vuro_compact"]
        .iter()
        .any(|d| d.instruction == Simd(0xa4) && d.loop_depth > 0));
    for (name, n) in [("vuro_memory_fill", 11), ("vuro_memory_copy", 10)] {
        assert!(decoded[name].iter().any(|d| d.instruction == Bulk(n)));
    }
    let mut scalar = emit(&k, Target::Scalar).unwrap().wasm;
    // Embed a SIMD-looking byte pattern outside code. A byte search would fail.
    scalar.extend([0, 4, 0, 0xfd, 0xe6, 1]);
    assert!(exports(&scalar)
        .unwrap()
        .values()
        .flatten()
        .all(|d| !matches!(d.instruction, Simd(_))));
    for n in [0, 4, 13, a.wasm.len() - 1] {
        assert!(exports(&a.wasm[..n]).is_err());
    }
    println!("decoded run: v128.load/store, f32x4.mul/add, bitselect, scalar tail, i32.shl, LICM, no helper calls; compact: i32x4.bitmask; scalar: 0 SIMD");
}

fn send(out: &mut impl Write, bytes: &[u8]) {
    out.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
    out.write_all(bytes).unwrap();
}
fn send_pair(out: &mut impl Write, k: &Kernel) {
    for b in pair(k) {
        send(out, &b);
    }
}
fn next(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    *seed
}

#[test]
fn differential_10000_programs_and_arena() {
    let mut child = Command::new("node")
        .arg("tests/execute.mjs")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufWriter::new(child.stdin.take().unwrap());
    for src in [
        TABLE,
        LIFT,
        "fn run(a:Slice<f32>,inout b:Slice<f32>){for i in 0..a.len(){b[i]=a[i]+1.0;}}",
    ] {
        send_pair(&mut out, &kernel(src));
    }
    let math = kernel(MATH);
    send_pair(&mut out, &math);
    let mut seed = 0x5a17;
    let mut check = RefEval::new(&math).unwrap();
    let edges = [
        0.,
        -0.,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
        f32::MAX,
        -f32::MAX,
        1e-40,
        -1e-40,
        1.,
        -1.,
        89.,
        -104.,
    ];
    let mut vectors = vec![];
    for i in 0..16387 {
        let (x, y) = if i < edges.len() * edges.len() {
            (edges[i / edges.len()], edges[i % edges.len()])
        } else {
            (
                f32::from_bits(next(&mut seed)),
                if i % 2 == 0 {
                    f32::from_bits(next(&mut seed))
                } else {
                    (next(&mut seed) as i32 as f32) * 4.8e-8
                },
            )
        };
        let args = [F32(x), F32(y)];
        for v in args.into_iter().chain(check.row(0, &args).unwrap()) {
            vectors.extend(v.bits().to_le_bytes());
        }
    }
    send(&mut out, &vectors);
    // Distinct source, HIR, Wasm modules and lane data on every iteration.
    for i in 0..10_000 {
        let gain = 0.0001 * (i + 1) as f32;
        let expr = match i % 10 {
            0 => "abs(v) + sqrt(abs(v))",
            1 => "min(v, b[i]) - max(a[i], -v)",
            2 => "floor(v) * 0.25 + ceil(v)",
            3 => "clamp(v, -1.0, 1.0)",
            4 => "if v > b[i] { v } else { b[i] - a[i] }",
            5 => "v / (abs(a[i]) + 0.5)",
            6 => "if (v < 0.0 && a[i]!=b[i]) || v==1.0 { -v } else { v }",
            7 => "f32(i) * v - a[i]",
            8 => "sqrt(max(v,0.0)) + b[i]",
            _ => "abs(-v) + dt * dt",
        };
        let src = format!(
            "fn h(x:f32,y:f32)->f32{{return x * {gain:.6}f32 + y;}}
            fn run(a:Slice<f32>,inout b:Slice<f32>,dt:f32) {{
            for i in 0..a.len() {{ let v = h(a[i],b[i]) * dt; b[i] = {expr}; }} }}"
        );
        let k = kernel(&src);
        let mut ev = RefEval::new(&k).unwrap();
        send_pair(&mut out, &k);
        let n = 4 + next(&mut seed) % 21;
        let mut rand = || ((next(&mut seed) as i32) as f32) * 1.0e-8;
        let dt = rand();
        let mut rows = dt.to_le_bytes().to_vec();
        for j in 0..n {
            let (a, b) = (rand(), rand());
            let r = ev.row(j, &[F32(a), F32(b), F32(dt)]).unwrap();
            rows.extend(a.to_le_bytes());
            rows.extend(b.to_le_bytes());
            rows.extend(r[0].bits().to_le_bytes());
        }
        send(&mut out, &rows);
    }
    out.flush().unwrap();
    drop(out);
    assert!(child.wait().unwrap().success());
}
