// SPDX-License-Identifier: Apache-2.0
use glsl300_backend::*;
use vuro_web_ir::{compile, Stage, TfMode};

const MAP: &str = r#"{"entry":"map","stage":"tf-map"}"#;
const PAIR: &str = r#"{"stages":[{"entry":"vert","stage":"vertex","uniforms":["bias","offset","tint","zoom","world"],"instances":["id"]},{"entry":"frag","stage":"fragment","uniforms":["opacity"],"samplers":["image"]}]}"#;
const SRC: &str = r#"
struct Vec2 {x:f32,y:f32}
struct Vec3 {x:f32,y:f32,z:f32}
struct Vec4 {x:f32,y:f32,z:f32,w:f32}
struct Mat4 {a:Vec4,b:Vec4,c:Vec4,d:Vec4}
struct Vertex {position:Vec4, uv:Vec2, id:i32}
fn vert(p:Vec2,id:i32,bias:f32,offset:Vec2,tint:Vec3,zoom:f32,world:Mat4)->Vertex {
    let x = p.x * zoom + offset.x + bias;
    return Vertex {position:Vec4{x:x*world.a.x,y:p.y+offset.y,z:tint.z,w:1.0},uv:p,id:id};
}
fn frag(uv:Vec2,id:i32,image:u32,opacity:f32)->Vec4 {
    let r=sample_r(image,uv.x,uv.y);
    return Vec4{x:r,y:f32(id),z:uv.y,w:opacity};
}
"#;

#[test]
fn stages_std140_vectors_and_link() {
    let k = compile(SRC, PAIR).unwrap();
    let p = emit_graphics(&k[0], &k[1]).unwrap();
    let b = &p.bindings;
    let offsets: Vec<_> = b.uniforms.iter().map(|u| u.offset).collect();
    assert_eq!(offsets, [0, 8, 16, 28, 32, 96]);
    assert_eq!(b.block_size(), 112);
    assert!(p.vertex.contains("u4[0].x"));
    assert!(p.vertex.contains("flat out int"));
    assert!(p.fragment.contains("flat in int"));
    assert!(p.fragment.contains("texture(s0, vec2("));
    assert_eq!(b.attributes[0].fields, ["p.x", "p.y"]);
    assert_eq!(b.attributes[1].divisor, 1);
    assert_eq!(b.attributes[1].pointer(), "vertexAttribIPointer");
    for k in &k {
        emit_stage(k).unwrap();
    }
    let bad = SRC.replace("uv:Vec2,id:i32,image", "uv:Vec2,id:u32,image");
    let broken = compile(&bad, PAIR).unwrap();
    assert!(emit_graphics(&broken[0], &broken[1]).is_err());
    assert!(validate_link(&p.vertex, &p.fragment.replace("flat in int", "in int")).is_err());
    let mut broken = p.clone();
    broken.bindings.uniforms[1].offset = 4;
    assert!(validate(&broken).is_err());
    let json = b.json();
    assert_eq!(json, emit_graphics(&k[0], &k[1]).unwrap().bindings.json());
    assert!(json.contains("\"matrixStride\":16"));
}

#[test]
fn vertex_instance_tables() {
    let src = r#"
    struct Point{x:f32,y:f32}
    struct Vec4{x:f32,y:f32,z:f32,w:f32}
    fn vert(a:Table<Point>,b:Table<Point>,vertex_id:u32,instance_id:u32)->Vec4 {
        return Vec4{x:a.x[vertex_id]+b.x[instance_id],y:a.y[vertex_id],z:0.0,w:1.0};
    }"#;
    let spec = r#"{"entry":"vert","stage":"vertex","instances":["b"]}"#;
    let k = compile(src, spec).unwrap();
    let (_, b) = emit_stage(&k[0]).unwrap();
    assert_eq!(
        b.attributes.iter().map(|a| a.divisor).collect::<Vec<_>>(),
        [0, 0, 1]
    );
}

fn wide(n: usize) -> String {
    let fields = (0..n)
        .map(|i| format!("a{i}:f32"))
        .collect::<Vec<_>>()
        .join(",");
    let set = (0..n)
        .map(|i| format!("rows.a{i}[i] += {i}.0f32;"))
        .collect::<String>();
    format!(
        "struct Row{{{fields}}} fn map(inout rows:Table<Row>){{for i in 0..rows.len(){{{set}}}}}"
    )
}
#[test]
fn packing_capacity_and_explicit_modes() {
    for n in [1, 4, 5, 15, 16, 17, 31, 64, 65] {
        let mut k = compile(&wide(n), MAP).unwrap().remove(0);
        if n > 64 {
            assert!(emit_tf(&k).is_err());
            continue;
        }
        let p = emit_tf(&k).unwrap();
        assert_eq!(p.bindings.interleaved, n > 16);
        assert_eq!(p.bindings.tf.len(), n.div_ceil(4));
        assert_eq!(
            p.bindings.tf.iter().map(|p| p.fields.len()).sum::<usize>(),
            n
        );
        assert!(p.bindings.attributes.len() <= 16);
        k.interface.tf_mode = TfMode::Separate;
        assert_eq!(emit_tf(&k).is_ok(), n <= 16);
        k.interface.tf_mode = TfMode::Interleaved;
        assert!(emit_tf(&k).unwrap().bindings.interleaved);
    }
}

fn case(i: usize) -> Program {
    let expr = match i % 16 {
        0 => "sqrt(abs(x))",
        1 => "clamp(x,-1.0,1.0)",
        2 => "floor(x)+ceil(y)",
        3 => "sin(x)-cos(y)",
        4 => "exp(x)",
        5 => "atan2(x,y)",
        6 => "max(x,min(y,x))",
        7 => "if x>y { x } else { y }",
        8 => "x*y",
        9 => "x/(abs(y)+1.0)",
        10 => "f32(flags & 63u32)",
        11 => "f32(flags << 2u32)",
        12 => "f32(flags ^ 123u32)",
        13 => "f32(flags >> 31u32)",
        14 => "abs(x+y)",
        _ => "y*0.003",
    };
    let src = format!(
        "struct O {{z:f32,id:u32}} fn map(x:f32,y:f32,flags:u32,dt:f32)->O {{
        return O{{z:({expr})*dt+{i}.125f32,id:flags+{i}u32}};}}"
    );
    let mut k = compile(
        &src,
        r#"{"entry":"map","stage":"tf-map","uniforms":["dt"]}"#,
    )
    .unwrap()
    .remove(0);
    if i % 3 == 2 {
        k.interface.tf_mode = TfMode::Interleaved;
    }
    emit_tf(&k).unwrap()
}
fn positive(i: usize) {
    let p = case(i);
    validate(&p).unwrap();
    validate_link(&p.vertex, &p.fragment).unwrap();
    validate_shader(&p.vertex, Stage::TfMap).unwrap();
    assert_eq!(p.bindings.tf.len(), 2);
    assert_eq!(p.bindings.tf[0].fields, ["z"]);
    assert_eq!(p.bindings.tf[1].fields, ["id"]);
    assert_eq!(p.bindings.json(), case(i).bindings.json());
}
fn negative(i: usize) {
    let mut p = case(i);
    let v = &mut p.vertex;
    let (a, b) = match (i / 8 + i) % 16 {
        0 => ("#version 300 es", "#version 310 es"),
        1 => ("highp float;", "highp float"),
        2 => ("layout(std140)", "layout(std430)"),
        3 => ("gl_Position =", "gl_Pos ="),
        4 => ("tf0 = vec4(", "tf0 = vec3("),
        5 => ("tf0 = vec4(", "tf0 = vec4(unknown, "),
        6 => ("void main()", "float main()"),
        7 => ("flat out uvec4", "out uvec4"),
        8 => ("location = 0", "location = 99"),
        9 => ("tf1 =", "tf0 ="),
        10 => ("float u0;", "vec3 u0;"),
        11 => ("n0 =", "n0 !"),
        12 => ("gl_PointSize = 1.0;", "gl_PointSize = 1u;"),
        13 => ("tf1 = uvec4", "tf1 = ivec4"),
        14 => ("out vec4 tf0;", "out vec4 tf1;"),
        _ => ("void main() {", "void main() { return;"),
    };
    // A dead first attribute can leave n0 absent.
    let (a, b) = if !v.contains(a) {
        ("tf0 =", "tf0 !")
    } else {
        (a, b)
    };
    let bad = v.replacen(a, b, 1);
    assert_ne!(bad, *v);
    *v = bad;
    assert!(validate(&p).is_err(), "mutation {i}: {v}", v = p.vertex);
}

macro_rules! cases {
    ($($name:ident:$i:literal),*) => {$(
        mod $name {
            #[test] fn valid(){super::positive($i);}
            #[test] fn rejected(){super::negative($i);}
        }
    )*}
}
cases! {
c000:0, c001:1, c002:2, c003:3, c004:4, c005:5, c006:6, c007:7,
c008:8, c009:9, c010:10, c011:11, c012:12, c013:13, c014:14, c015:15,
c016:16, c017:17, c018:18, c019:19, c020:20, c021:21, c022:22, c023:23,
c024:24, c025:25, c026:26, c027:27, c028:28, c029:29, c030:30, c031:31,
c032:32, c033:33, c034:34, c035:35, c036:36, c037:37, c038:38, c039:39,
c040:40, c041:41, c042:42, c043:43, c044:44, c045:45, c046:46, c047:47,
c048:48, c049:49, c050:50, c051:51, c052:52, c053:53, c054:54, c055:55,
c056:56, c057:57, c058:58, c059:59, c060:60, c061:61, c062:62, c063:63,
c064:64, c065:65, c066:66, c067:67, c068:68, c069:69, c070:70, c071:71,
c072:72, c073:73, c074:74, c075:75, c076:76, c077:77, c078:78, c079:79,
c080:80, c081:81, c082:82, c083:83, c084:84, c085:85, c086:86, c087:87,
c088:88, c089:89, c090:90, c091:91, c092:92, c093:93, c094:94, c095:95,
c096:96, c097:97, c098:98, c099:99, c100:100, c101:101, c102:102, c103:103,
c104:104, c105:105, c106:106, c107:107, c108:108, c109:109, c110:110, c111:111,
c112:112, c113:113, c114:114, c115:115, c116:116, c117:117, c118:118, c119:119,
c120:120, c121:121, c122:122, c123:123, c124:124, c125:125, c126:126, c127:127
}
