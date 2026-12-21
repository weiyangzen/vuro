// SPDX-License-Identifier: Apache-2.0
//! Comprehensive unit, integration, and adversarial tests for `VUR-Z-002`
//! (DAG multi-module `import`/`.vpkg`, `trait`/`const` generics, 32-bit mobile `effect(...)` rows).

use crate::diag::diagnostics_to_json;
use crate::mod_effect::*;
use crate::{compile_source, EvalConfig, RefEval, Value};

#[test]
fn test_32bit_mobile_effect_rows_and_escalation_json_fix_hint() {
    // Lattice invariants matching formal/Specs/ZCapIsolation.lean
    assert_eq!(CAP_CORE_VEAT_MASK, 0x01FF);
    let parent = ZCapRow(CAP_IO | CAP_NET | CAP_CAMERA);
    let req = ZCapRow(CAP_NET | CAP_GPU);
    let att = parent.attenuate(req);
    assert_eq!(att, ZCapRow(CAP_NET));
    assert!(att.is_subset_of(parent));
    assert!(att.is_subset_of(req));
    assert!(ZCapRow(CAP_CAMERA).requires_hitl());
    assert!(!ZCapRow(CAP_IPC | CAP_GPU).requires_hitl());

    // Positive: full multi-capability mobile pipeline compiles cleanly
    let ok_src = r#"
module zroid::cam_net;
extern "zbus" fn cam_grab(id: i32) -> i32 effect(camera, gpu);
extern "zbus" fn net_upload(frame: i32) -> i32 effect(net, ipc);
extern "zbus" fn fs_save(frame: i32) -> void effect(fs);

fn capture_and_send(id: i32) -> i32 effect(camera, gpu, net, ipc, fs_read, fs_write) {
    let f = cam_grab(id);
    fs_save(f);
    return net_upload(f);
}
"#;
    let hir = compile_source(ok_src).expect("32-bit mobile capability program should compile");
    let mask = *hir.fn_effect_masks.get("capture_and_send").unwrap();
    assert_eq!(mask, CAP_CAMERA | CAP_GPU | CAP_NET | CAP_IPC | CAP_FS_READ | CAP_FS_WRITE);

    // Negative: undeclared effect escalation (io+ipc calling camera+net) MUST fail with JSON fix_hint!
    let esc_src = r#"
module zroid::bad_esc;
extern "zbus" fn snap_and_tx(x: i32) -> i32 effect(camera, net);
fn worker(x: i32) -> i32 effect(io, ipc) {
    return snap_and_tx(x);
}
"#;
    let err = compile_source(esc_src).unwrap_err();
    assert!(err.iter().any(|d| d.code == "E_EFFECT_VIOLATION"));
    let json = diagnostics_to_json(&err);
    assert!(json.contains("\"code\":\"E_EFFECT_VIOLATION\""), "json={}", json);
    assert!(json.contains("\"fix_hint\":"), "json={}", json);
    assert!(json.contains("camera") && json.contains("net"), "json={}", json);
    assert!(json.contains("effect(io, net, camera, ipc)"), "json={}", json);

    // Negative: combining `pure` with non-pure capability rejected
    let pure_conflict = compile_source(
        "module bad::pc; fn f() -> void effect(pure, bt) {}",
    )
    .unwrap_err();
    assert!(pure_conflict.iter().any(|d| d.code == "E_EFFECT_PURE_CONFLICT"));

    // Negative: unknown capability rejected
    let unk = compile_source(
        "module bad::unk; fn f() -> void effect(warp_drive) {}",
    )
    .unwrap_err();
    assert!(unk.iter().any(|d| d.code == "E_EFFECT_UNKNOWN"));
}

#[test]
fn test_acyclic_module_dag_import_and_cycle_rejection() {
    let mut sources = ModuleSourceMap::new();
    sources.insert(
        "core::math",
        r#"
module core::math;
const SCALE: i32 = 10;
fn mul_scale(x: i32) -> i32 effect(pure) { return x * SCALE; }
"#,
    );
    sources.insert(
        "net::proto",
        r#"
module net::proto;
import core::math::{mul_scale};
fn encode_len(n: i32) -> i32 effect(pure) { return mul_scale(n) + 4; }
"#,
    );
    sources.insert(
        "app::main",
        r#"
module app::main;
import net::proto::{encode_len};
import core::math;
fn run() -> i32 effect(pure) { return encode_len(3) + mul_scale(2); }
"#,
    );

    let prog = resolve_and_compile_dag("app::main", &sources).expect("DAG compile failed");
    assert_eq!(prog.topo_order, vec!["core::math", "net::proto", "app::main"]);
    let mut ev = RefEval::new(&prog.hir, EvalConfig::default());
    // encode_len(3) = 34, mul_scale(2) = 20 -> 54
    assert_eq!(ev.call("run", vec![]).unwrap().value, Value::I32(54));

    // Negative: cyclic import a -> b -> a MUST be rejected with E_IMPORT_CYCLE + cycle path!
    let mut cyc = ModuleSourceMap::new();
    cyc.insert("mod_a", "module mod_a; import mod_b; fn a() -> i32 effect(pure) { return 1; }");
    cyc.insert("mod_b", "module mod_b; import mod_a; fn b() -> i32 effect(pure) { return 2; }");
    let errs = resolve_and_compile_dag("mod_a", &cyc).unwrap_err();
    assert!(errs.iter().any(|d| d.code == "E_IMPORT_CYCLE"));
    assert!(errs[0].message.contains("mod_a -> mod_b -> mod_a"));

    // Negative: unknown imported symbol rejected
    let mut bad_sym = ModuleSourceMap::new();
    bad_sym.insert("lib::leaf", "module lib::leaf; fn ok_fn() -> i32 effect(pure) { return 1; }");
    bad_sym.insert("app::top", "module app::top; import lib::leaf::{nonexistent}; fn main() -> i32 effect(pure) { return 0; }");
    let errs2 = resolve_and_compile_dag("app::top", &bad_sym).unwrap_err();
    assert!(errs2.iter().any(|d| d.code == "E_IMPORT_SYMBOL_NOT_FOUND"));
}

#[test]
fn test_vpkg_manifest_and_capability_envelope_enforcement() {
    let manifest_txt = r#"
# Zroid sensor package manifest
name = "sensor_kit"
version = "1.6.0"
entry = "sensor_kit::main"
capabilities = ["io", "sensors", "ipc"]
modules = ["sensor_kit::imu", "sensor_kit::main"]
dep core_math = "../core_math"
"#;
    let manifest = VpkgManifest::parse(manifest_txt).expect("valid .vpkg failed to parse");
    assert_eq!(manifest.name, "sensor_kit");
    assert_eq!(manifest.allowed_caps, ZCapRow(CAP_IO | CAP_SENSORS | CAP_IPC));
    assert_eq!(manifest.deps.get("core_math").map(|s| s.as_str()), Some("../core_math"));

    // Allowed within envelope
    let mut ok_map = ModuleSourceMap::new().with_manifest(manifest.clone());
    ok_map.insert(
        "sensor_kit::main",
        r#"
module sensor_kit::main;
extern "zbus" fn read_imu() -> i32 effect(sensors, ipc);
fn sample() -> i32 effect(sensors, ipc) { return read_imu(); }
"#,
    );
    resolve_and_compile_dag("sensor_kit::main", &ok_map).expect("within .vpkg cap envelope should pass");

    // Exceeds .vpkg envelope (`telephony` not in package capabilities!)
    let mut bad_map = ModuleSourceMap::new().with_manifest(manifest);
    bad_map.insert(
        "sensor_kit::main",
        r#"
module sensor_kit::main;
extern "zbus" fn dial_modem() -> i32 effect(telephony);
fn sneak() -> i32 effect(telephony) { return dial_modem(); }
"#,
    );
    let errs = resolve_and_compile_dag("sensor_kit::main", &bad_map).unwrap_err();
    assert!(errs.iter().any(|d| d.code == "E_VPKG_CAP_EXCEEDED"));
    assert!(diagnostics_to_json(&errs).contains("telephony"));
}

#[test]
fn test_traits_impls_const_generics_and_trait_effect_subsumption() {
    let src = r#"
module test::traits_consts;
const BASE_SEED: u64 = 100u64;
const SHIFT: u64 = BASE_SEED + 23u64;

struct SensorId { raw: u64 }

trait Hashable {
    fn hash_val(x: Self) -> u64 effect(pure);
}

impl Hashable for SensorId {
    fn hash_val(x: SensorId) -> u64 effect(pure) {
        return x.raw * 31u64 + SHIFT;
    }
}

fn hash_plus_const<T: Hashable, const BONUS: u64>(item: T) -> u64 effect(pure) {
    return T::hash_val(item) + BONUS;
}

fn run_all() -> u64 effect(pure) {
    let s = SensorId { raw: 2u64 };
    // 2*31 + 123 + 15 = 62 + 123 + 15 = 200
    return hash_plus_const::<SensorId, 15>(s);
}
"#;
    let hir = compile_source(src).expect("trait + const generic program failed");
    assert_eq!(hir.const_values.get("SHIFT"), Some(&123));
    let mut ev = RefEval::new(&hir, EvalConfig::default());
    assert_eq!(ev.call("run_all", vec![]).unwrap().value, Value::U64(200));

    // Negative 1: impl escalating effect beyond trait contract MUST fail!
    let bad_eff = compile_source(
        r#"
module bad::trait_eff;
struct Device { id: i32 }
trait Reader { fn read(d: Self) -> i32 effect(pure); }
impl Reader for Device {
    fn read(d: Device) -> i32 effect(net) { return d.id; }
}
"#,
    )
    .unwrap_err();
    assert!(bad_eff.iter().any(|d| d.code == "E_TRAIT_EFFECT_ESCALATION"));

    // Negative 2: missing trait method MUST fail!
    let bad_miss = compile_source(
        r#"
module bad::trait_miss;
struct Device { id: i32 }
trait Codec { fn encode(d: Self) -> i32 effect(pure); fn decode(x: i32) -> i32 effect(pure); }
impl Codec for Device {
    fn encode(d: Device) -> i32 effect(pure) { return d.id; }
}
"#,
    )
    .unwrap_err();
    assert!(bad_miss.iter().any(|d| d.code == "E_TRAIT_MISSING_METHOD"));

    // Negative 3: unsatisfied trait bound at call site MUST fail!
    let bad_bound = compile_source(
        r#"
module bad::trait_bound;
struct Unimpl { v: i32 }
trait Hashable { fn hash_val(x: Self) -> i32 effect(pure); }
fn use_it<T: Hashable>(x: T) -> i32 effect(pure) { return T::hash_val(x); }
fn main() -> i32 effect(pure) { return use_it::<Unimpl>(Unimpl { v: 1 }); }
"#,
    )
    .unwrap_err();
    assert!(bad_bound.iter().any(|d| d.code == "E_TRAIT_BOUND_UNSATISFIED"));

    // Negative 4: const division by zero MUST fail!
    let bad_const = compile_source(
        "module bad::cdiv; const X: i32 = 10 / 0; fn f() -> i32 effect(pure) { return X; }",
    )
    .unwrap_err();
    assert!(bad_const.iter().any(|d| d.code == "E_CONST_DIV_ZERO"));
}

#[test]
fn test_incremental_frontend_under_15ms() {
    let mut sources = ModuleSourceMap::new();
    for i in 0..20 {
        let mut s = format!("module inc::m{};\n", i);
        if i > 0 {
            s.push_str(&format!("import inc::m{};\n", i - 1));
        }
        s.push_str(&format!(
            "const C{0}: u32 = {1}u32;\nfn f{0}(x: u32) -> u32 effect(pure) {{ let s = \"m{0}\"; return x + C{0} + s.len(); }}\n",
            i,
            i + 1
        ));
        sources.insert(format!("inc::m{}", i), s);
    }
    sources.insert(
        "inc::entry",
        "module inc::entry; import inc::m19; fn top(x: u32) -> u32 effect(pure) { return f19(x); }",
    );

    let mut inc = IncrementalFrontend::new(sources);
    let cold = inc.check_incremental("inc::entry").expect("cold check failed");
    assert_eq!(cold.reparsed_modules, 21);
    assert_eq!(cold.cache_hits, 0);

    inc.update_module(
        "inc::entry",
        "module inc::entry; import inc::m19; fn top(x: u32) -> u32 effect(pure) { return f19(x) + 1u32; }",
    );
    let warm = inc.check_incremental("inc::entry").expect("warm check failed");
    assert_eq!(warm.reparsed_modules, 1);
    assert_eq!(warm.cache_hits, 20);
    assert!(
        warm.elapsed_us < 15_000,
        "incremental check exceeded 15ms budget: {} us",
        warm.elapsed_us
    );
}
