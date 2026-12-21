// SPDX-License-Identifier: Apache-2.0
use vuro_v15_unified as v;
use vuro_web_ir::*;
use Value::*;

const MAP: &str = r#"{"entry":"step","stage":"tf-map"}"#;
const EXAMPLE: &str = r#"
module test::rows;
struct Vec2 { x:f32, y:f32 }
struct Pt { p:Vec2, tag:i32 }
fn move_x(x:f32, dt:f32) -> f32 { return x + dt; }
@shader(workgroup=64)
fn step(inout pts:Table<Pt>, dt:f32) -> void effect(pure) {
    for i in 0..pts.len() {
        pts.p.x[i] = move_x(pts[i].p.x,dt);
        let mut d = pts.p.x[i];
        if pts.tag[i] < 0i32 { d = -d; }
        pts.p.y[i] += d;
    }
}
"#;

#[test]
fn frozen_hir_and_reference_parity() {
    let h = v::compile_source(EXAMPLE).unwrap();
    let r = linear_contract_checker::check_module(&h);
    let k = lower(&h, &r, &parse_manifest(MAP).unwrap()[0]).unwrap();
    assert_eq!(k.proven_accesses, 6);
    assert_eq!(k.guarded_accesses, 0);
    assert_eq!(k.inlined_calls, 1);
    let mut eval = RefEval::new(&k).unwrap();
    let mut table = v::TableVal {
        struct_name: "Pt".into(),
        col_paths: vec!["p.x".into(), "p.y".into(), "tag".into()],
        columns: vec![vec![], vec![], vec![]],
        len: 71,
    };
    let mut expected = vec![];
    for i in 0..71 {
        let (x, y, t) = (i as f32 * 0.375, -3.25, i as i32 - 37);
        table.columns[0].push(v::Value::F32(x));
        table.columns[1].push(v::Value::F32(y));
        table.columns[2].push(v::Value::I32(t));
        expected.push(eval.row(i, &[F32(x), F32(y), I32(t), F32(0.1)]).unwrap());
    }
    let result = v::RefEval::new(&h, v::EvalConfig::default())
        .call("step", vec![v::Value::Table(table), v::Value::F32(0.1)])
        .unwrap();
    let v::Value::Table(t) = &result.inout_outs[0].1 else {
        panic!()
    };
    for (i, row) in expected.iter().enumerate() {
        for (c, got) in row.iter().enumerate() {
            let v::Value::F32(x) = t.columns[c][i] else {
                panic!()
            };
            assert_eq!(got.bits(), x.to_bits());
        }
    }
    let mut forged = r;
    forged.sites.clear();
    assert!(lower(&h, &forged, &k.interface).is_err());
}

#[test]
fn guards_and_proofs() {
    let s = "fn step(x:Slice<f32>, inout y:Slice<f32>){for i in 0..x.len(){y[i]=x[i];}}";
    let k = compile(s, MAP).unwrap().remove(0);
    assert_eq!(k.domain, Some(0));
    assert_eq!((k.proven_accesses, k.guarded_accesses), (1, 1));
    assert!(!k.buffers[0].guard && k.buffers[1].guard);
    let eq = s.replace("{for", " pre(x.len()==y.len()) {for");
    let k = compile(&eq, MAP).unwrap().remove(0);
    assert!(k.buffers[1].guard);
    let mut bad = k.clone();
    bad.outputs[0].value = usize::MAX;
    assert!(RefEval::new(&bad).is_err());
}

#[test]
fn all_intrinsics_from_source() {
    let cases = [
        ("sqrt(x)", 1.5f32),
        ("abs(-x)", 2.25),
        ("min(x,1.0)", 1.),
        ("max(x,1.0)", 2.25),
        ("floor(x)", 2.),
        ("ceil(x)", 3.),
        ("clamp(x,1.0,2.0)", 2.),
        ("sin(x)", 2.25f32.sin()),
        ("cos(x)", 2.25f32.cos()),
        ("atan2(x,-x)", 2.25f32.atan2(-2.25)),
        ("exp(x)", 2.25f32.exp()),
    ];
    for (expr, want) in cases {
        let k = compile(&format!("fn step(x:f32)->f32 {{return {expr};}}"), MAP)
            .unwrap()
            .remove(0);
        let mut ev = RefEval::new(&k).unwrap();
        assert_eq!(ev.row(0, &[F32(2.25)]).unwrap(), vec![F32(want)]);
        assert!(ev.row(0, &[I32(3)]).is_err());
    }
    assert_eq!(
        Math::Min.eval(&[0., -0.]).unwrap().to_bits(),
        (-0f32).to_bits()
    );
    assert!(Math::Max.eval(&[1., f32::NAN]).unwrap().is_nan());
    assert!(Math::Clamp.eval(&[0.]).is_err());
}

#[test]
fn graphics_and_samplers() {
    let s = r#"
    struct Vec4 {x:f32,y:f32,z:f32,w:f32}
    struct Out {position:Vec4,tag:u32}
    fn vert(x:f32,tag:u32)->Out {
        return Out {position:Vec4{x:x,y:0.0,z:0.0,w:1.0},tag:tag};
    }
    fn frag(tag:u32,tex:u32)->Vec4 {
        return Vec4{x:sample_r(tex,0.5,0.5),y:f32(tag),z:0.0,w:1.0};
    }"#;
    let m = r#"{"stages":[{"stage":"vertex","entry":"vert","instances":["tag"]},
        {"entry":"frag","stage":"fragment","samplers":["tex"]}]}"#;
    let k = compile(s, m).unwrap();
    assert_eq!(k[0].inputs[1].binding, Binding::Instance);
    assert_eq!(k[0].outputs.len(), 5);
    let mut ev = RefEval::new(&k[1]).unwrap();
    assert_eq!(
        ev.row_with(0, &[U32(1), U32(4)], |s, x, y| {
            assert_eq!((s, x, y), (4, 0.5, 0.5));
            Ok([0.375; 4])
        })
        .unwrap(),
        vec![F32(0.375), F32(1.), F32(0.), F32(1.)]
    );
}

#[test]
fn reject_illegal_map_or_helper() {
    for src in [
        "fn step(x:f64)->f64{return x;}",
        "fn step(x:f32)->f32 effect(io){return x;}",
        "fn step(x:f32)->f32{return sqrt(x,x);}",
        "fn step(x:i32)->i32{return sqrt(x);}",
        "fn step(x:f32)->f32{return step(x);}",
        "fn step(inout x:Slice<f32>){for i in 0..x.len(){x[i]=x[0];}}",
        "fn step(inout x:Slice<f32>){for i in 0..x.len(){x[i]=x[i+1];}}",
        "fn step(inout x:Slice<f32>){for i in 0..=x.len(){x[i]=1.0;}}",
        "fn step(inout x:Slice<f32>){while true {x[0]=1.0;}}",
        "fn step(inout x:Slice<f32>){for i in 0..x.len(){let a=x[i];}}",
        "fn step(x:i32)->i32{return x / 0i32;}",
        "extern \"c\" fn api(x:f32)->f32 effect(pure);fn step(x:f32)->f32{return api(x);}",
        "fn step(x:f32)->f32 pre(x>0.0){return x;}",
    ] {
        assert!(compile(src, MAP).is_err(), "accepted {src}");
    }
}

#[test]
fn reject_invalid_interface() {
    for s in [
        "",
        "[]",
        "{}",
        "{\"stages\":[]}",
        r#"{"entry":"f","stage":"hlsl"}"#,
        r#"{"entry":"f","stage":"vertex","extra":"a"}"#,
        r#"{"entry":"f","stage":"vertex",}"#,
        r#"{"stage":"tf-map","entry":"a","entry":"b"}"#,
        r#"{"stage":"tf-map","entry":"../escape"}"#,
        r#"{"stage":"vertex","entry":"a","instances":["x"],"uniforms":["x"]}"#,
        r#"{"entry":"x","stage":"vertex","tfMode":"interleaved"}"#,
        r#"{"entry":"x","stage":"vertex","instances":["y","y"]}"#,
        r#"{"entry":"x","stage":"vertex"}x"#,
    ] {
        assert!(parse_manifest(s).is_err(), "{s}");
    }
}

#[test]
fn reserve_only_runtime_exports() {
    for name in [
        "memory",
        "vuro_alloc",
        "vuro_heap_mark",
        "vuro_heap_rewind",
        "vuro_compact",
    ] {
        assert!(parse_manifest(&MAP.replace("step", name)).is_err());
    }
    assert!(compile(
        "fn vuro_batch(x:f32)->f32{return x;}",
        &MAP.replace("step", "vuro_batch")
    )
    .is_ok());
}
