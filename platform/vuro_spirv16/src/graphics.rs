// SPDX-License-Identifier: Apache-2.0
//! Direct Vulkan SPIR-V 1.6 Graphics (`Vertex`, `Fragment`) and `VUROSOA2` / Subgroup `GLCompute`
//! binary shader emitters (zero templates, zero external tools).

use std::time::Instant;

use vuro_v15_unified::ReduceOp;

use crate::hir_lower::{PushConstantField, SpirvArtifact, SpirvBindingDesc, SpirvScalarTy};
use crate::spv::{
    BuiltIn, Capability, Decoration, ExecutionMode, ExecutionModel, FunctionBuilder, GlslStd450,
    GroupOperation, Op, Scope, SpvModuleBuilder, StorageClass, MEM_SEM_ACQUIRE_RELEASE_WORKGROUP,
    MEM_SEM_RELAXED,
};

/// Exact 64-byte `std430` GPU node layout derived from 16-column `VUROSOA2` scene buffers.
pub const VUROSOA2_GPU_NODE_STRIDE: u32 = 64;

fn define_vurosoa2_gpu_node_struct(m: &mut SpvModuleBuilder) -> u32 {
    let vec4 = m.ty_vec4_f32();
    let u32_ty = m.ty_u32();
    let f32_ty = m.ty_f32();
    let st = m.ty_struct(&[vec4, vec4, vec4, u32_ty, u32_ty, f32_ty, f32_ty]);
    m.name(st, "VuroSoa2GpuNode");
    let fields: [(&str, u32); 7] = [
        ("rect_xywh", 0),
        ("style_rboz", 16),
        ("fill_rgba", 32),
        ("tex_handle", 48),
        ("flags", 52),
        ("uv_scale_x", 56),
        ("uv_scale_y", 60),
    ];
    for (idx, (fname, off)) in fields.iter().enumerate() {
        m.member_name(st, idx as u32, fname);
        m.member_decorate(st, idx as u32, Decoration::Offset, &[*off]);
    }
    st
}

/// Emit SPIR-V 1.6 `Vertex` shader consuming 64B-aligned `std430` `VUROSOA2` node buffers
/// and `PushConstant` viewport + OLED cutout/AOD shift, outputting `gl_Position` and UI SDF varyings.
pub fn emit_vurosoa2_instanced_vertex() -> SpirvArtifact {
    let started = Instant::now();
    let mut m = SpvModuleBuilder::new();

    let f32_ty = m.ty_f32();
    let i32_ty = m.ty_i32();
    let u32_ty = m.ty_u32();
    let bool_ty = m.ty_bool();
    let vec2_ty = m.ty_vec2_f32();
    let vec4_ty = m.ty_vec4_f32();

    let node_st = define_vurosoa2_gpu_node_struct(&mut m);
    let (nodes_var, _) = m.add_storage_buffer_runtime_array(
        0,
        0,
        node_st,
        VUROSOA2_GPU_NODE_STRIDE,
        true,
        "vurosoa2_nodes",
    );

    let (push_var, _) = m.add_push_constant_block(
        "VuroViewportPush",
        &[
            ("inv_vp_w", f32_ty, 0),
            ("inv_vp_h", f32_ty, 4),
            ("aod_shift_x", f32_ty, 8),
            ("aod_shift_y", f32_ty, 12),
            ("cutout_top", f32_ty, 16),
            ("cutout_bottom", f32_ty, 20),
            ("dpi_scale", f32_ty, 24),
            ("node_count", u32_ty, 28),
        ],
    );

    let vid_var = m.add_builtin_input(i32_ty, BuiltIn::VertexIndex, "gl_VertexIndex");
    let iid_var = m.add_builtin_input(i32_ty, BuiltIn::InstanceIndex, "gl_InstanceIndex");

    // Standard Vulkan gl_PerVertex output block with BuiltIn Position
    let per_vert_st = m.ty_struct(&[vec4_ty]);
    m.name(per_vert_st, "gl_PerVertex");
    m.decorate(per_vert_st, Decoration::Block, &[]);
    m.member_name(per_vert_st, 0, "gl_Position");
    m.member_decorate(per_vert_st, 0, Decoration::BuiltIn, &[BuiltIn::Position as u32]);
    let per_vert_var = m.add_global_var(StorageClass::Output, per_vert_st, "gl_out");

    let out_uv = m.add_location_output(vec2_ty, 0, false, "v_uv");
    let out_local_px = m.add_location_output(vec2_ty, 1, false, "v_local_px");
    let out_geom = m.add_location_output(vec4_ty, 2, false, "v_geom");
    let out_color = m.add_location_output(vec4_ty, 3, false, "v_color");
    let out_opacity = m.add_location_output(f32_ty, 4, false, "v_opacity");
    let out_tex = m.add_location_output(u32_ty, 5, true, "v_tex_handle");

    let void_ty = m.ty_void();
    let mut fb = FunctionBuilder::new(&mut m, void_ty, &[], "vs_vurosoa2_ui");

    let c0_u = m.const_u32(0);
    let c1_u = m.const_u32(1);
    let c2_u = m.const_u32(2);
    let c3_u = m.const_u32(3);
    let c4_u = m.const_u32(4);
    let c0_f = m.const_f32(0.0);
    let c05_f = m.const_f32(0.5);
    let c1_f = m.const_f32(1.0);
    let c2_f = m.const_f32(2.0);
    let c1_i = m.const_i32(1);
    let c2_i = m.const_i32(2);
    let c3_i = m.const_i32(3);
    let c4_i = m.const_i32(4);
    let c5_i = m.const_i32(5);

    let vid = fb.load(&mut m, i32_ty, vid_var);
    let iid = fb.load(&mut m, i32_ty, iid_var);

    // Branchless quad corner UV for 6-vertex triangle list: (0,0),(1,0),(0,1),(1,0),(1,1),(0,1)
    let is_v1 = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[vid, c1_i]);
    let is_v2 = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[vid, c2_i]);
    let is_v3 = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[vid, c3_i]);
    let is_v4 = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[vid, c4_i]);
    let is_v5 = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[vid, c5_i]);
    let u13 = fb.emit_res(&mut m, Op::LogicalOr, bool_ty, &[is_v1, is_v3]);
    let u_hi = fb.emit_res(&mut m, Op::LogicalOr, bool_ty, &[u13, is_v4]);
    let v24 = fb.emit_res(&mut m, Op::LogicalOr, bool_ty, &[is_v2, is_v4]);
    let v_hi = fb.emit_res(&mut m, Op::LogicalOr, bool_ty, &[v24, is_v5]);
    let uf = fb.emit_res(&mut m, Op::Select, f32_ty, &[u_hi, c1_f, c0_f]);
    let vf = fb.emit_res(&mut m, Op::Select, f32_ty, &[v_hi, c1_f, c0_f]);

    // Load VUROSOA2 64B node fields
    let rect_ptr = fb.access_chain(&mut m, StorageClass::StorageBuffer, vec4_ty, nodes_var, &[c0_u, iid, c0_u]);
    let style_ptr = fb.access_chain(&mut m, StorageClass::StorageBuffer, vec4_ty, nodes_var, &[c0_u, iid, c1_u]);
    let color_ptr = fb.access_chain(&mut m, StorageClass::StorageBuffer, vec4_ty, nodes_var, &[c0_u, iid, c2_u]);
    let tex_ptr = fb.access_chain(&mut m, StorageClass::StorageBuffer, u32_ty, nodes_var, &[c0_u, iid, c3_u]);
    let rect = fb.load(&mut m, vec4_ty, rect_ptr);
    let style = fb.load(&mut m, vec4_ty, style_ptr);
    let color = fb.load(&mut m, vec4_ty, color_ptr);
    let tex_handle = fb.load(&mut m, u32_ty, tex_ptr);

    let rx = fb.composite_extract(&mut m, f32_ty, rect, 0);
    let ry = fb.composite_extract(&mut m, f32_ty, rect, 1);
    let rw = fb.composite_extract(&mut m, f32_ty, rect, 2);
    let rh = fb.composite_extract(&mut m, f32_ty, rect, 3);

    let radius = fb.composite_extract(&mut m, f32_ty, style, 0);
    let border_w = fb.composite_extract(&mut m, f32_ty, style, 1);
    let opacity = fb.composite_extract(&mut m, f32_ty, style, 2);
    let z_depth = fb.composite_extract(&mut m, f32_ty, style, 3);

    // Load PushConstant viewport & OLED AOD/cutout parameters
    let p_iw = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c0_u]);
    let p_ih = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c1_u]);
    let p_ax = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c2_u]);
    let p_ay = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c3_u]);
    let p_ct = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c4_u]);
    let inv_w = fb.load(&mut m, f32_ty, p_iw);
    let inv_h = fb.load(&mut m, f32_ty, p_ih);
    let aod_x = fb.load(&mut m, f32_ty, p_ax);
    let aod_y = fb.load(&mut m, f32_ty, p_ay);
    let cutout_top = fb.load(&mut m, f32_ty, p_ct);

    let uw = fb.emit_res(&mut m, Op::FMul, f32_ty, &[uf, rw]);
    let vh = fb.emit_res(&mut m, Op::FMul, f32_ty, &[vf, rh]);
    let px0 = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[rx, uw]);
    let px = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[px0, aod_x]);
    let py0 = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[ry, vh]);
    let py1 = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[py0, cutout_top]);
    let py = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[py1, aod_y]);

    let nx0 = fb.emit_res(&mut m, Op::FMul, f32_ty, &[px, inv_w]);
    let nx1 = fb.emit_res(&mut m, Op::FMul, f32_ty, &[nx0, c2_f]);
    let ndc_x = fb.emit_res(&mut m, Op::FSub, f32_ty, &[nx1, c1_f]);

    let ny0 = fb.emit_res(&mut m, Op::FMul, f32_ty, &[py, inv_h]);
    let ny1 = fb.emit_res(&mut m, Op::FMul, f32_ty, &[ny0, c2_f]);
    let ndc_y = fb.emit_res(&mut m, Op::FSub, f32_ty, &[ny1, c1_f]);

    let pos_v4 = fb.composite_construct(&mut m, vec4_ty, &[ndc_x, ndc_y, z_depth, c1_f]);
    let pos_ptr = fb.access_chain(&mut m, StorageClass::Output, vec4_ty, per_vert_var, &[c0_u]);
    fb.store(pos_ptr, pos_v4);

    let half_w = fb.emit_res(&mut m, Op::FMul, f32_ty, &[rw, c05_f]);
    let half_h = fb.emit_res(&mut m, Op::FMul, f32_ty, &[rh, c05_f]);
    let lx = fb.emit_res(&mut m, Op::FSub, f32_ty, &[uw, half_w]);
    let ly = fb.emit_res(&mut m, Op::FSub, f32_ty, &[vh, half_h]);

    let uv_v2 = fb.composite_construct(&mut m, vec2_ty, &[uf, vf]);
    let local_v2 = fb.composite_construct(&mut m, vec2_ty, &[lx, ly]);
    let geom_v4 = fb.composite_construct(&mut m, vec4_ty, &[half_w, half_h, radius, border_w]);

    fb.store(out_uv, uv_v2);
    fb.store(out_local_px, local_v2);
    fb.store(out_geom, geom_v4);
    fb.store(out_color, color);
    fb.store(out_opacity, opacity);
    fb.store(out_tex, tex_handle);
    fb.ret_void();

    let ep = m.push_function(fb);
    let iface = m.global_vars().to_vec();
    m.entry_point(ExecutionModel::Vertex, ep, "vs_vurosoa2_ui", iface);

    SpirvArtifact::from_builder(
        "vs_vurosoa2_ui",
        ExecutionModel::Vertex,
        "vs_vurosoa2_ui",
        [0, 0, 0],
        false,
        false,
        vec![
            PushConstantField { name: "inv_vp_w".into(), ty: SpirvScalarTy::F32, offset: 0 },
            PushConstantField { name: "inv_vp_h".into(), ty: SpirvScalarTy::F32, offset: 4 },
            PushConstantField { name: "aod_shift_x".into(), ty: SpirvScalarTy::F32, offset: 8 },
            PushConstantField { name: "aod_shift_y".into(), ty: SpirvScalarTy::F32, offset: 12 },
            PushConstantField { name: "cutout_top".into(), ty: SpirvScalarTy::F32, offset: 16 },
            PushConstantField { name: "cutout_bottom".into(), ty: SpirvScalarTy::F32, offset: 20 },
            PushConstantField { name: "dpi_scale".into(), ty: SpirvScalarTy::F32, offset: 24 },
            PushConstantField { name: "node_count".into(), ty: SpirvScalarTy::U32, offset: 28 },
        ],
        32,
        vec![SpirvBindingDesc {
            set: 0,
            binding: 0,
            name: "vurosoa2_nodes".into(),
            kind: "storage_buffer:VuroSoa2GpuNode".into(),
            read_only: true,
            array_stride: VUROSOA2_GPU_NODE_STRIDE,
        }],
        &m,
        started,
    )
}

/// Emit SPIR-V 1.6 `Fragment` shader with 2D `OpTypeSampledImage`, `PushConstant` opacity,
/// and premultiplied alpha output.
pub fn emit_textured_alpha_fragment() -> SpirvArtifact {
    let started = Instant::now();
    let mut m = SpvModuleBuilder::new();

    let f32_ty = m.ty_f32();
    let u32_ty = m.ty_u32();
    let vec2_ty = m.ty_vec2_f32();
    let vec3_ty = m.ty_vec3_f32();
    let vec4_ty = m.ty_vec4_f32();

    let in_uv = m.add_location_input(vec2_ty, 0, false, "in_uv");
    let in_tint = m.add_location_input(vec4_ty, 1, false, "in_tint");
    let out_rgba = m.add_location_output(vec4_ty, 0, false, "out_rgba");

    let (tex_var, si_ty) = m.add_sampled_image_2d(0, 0, "u_tex_sampler");
    let (push_var, _) = m.add_push_constant_block(
        "AlphaBlendPush",
        &[
            ("opacity", f32_ty, 0),
            ("gamma", f32_ty, 4),
            ("flags", u32_ty, 8),
            ("pad", u32_ty, 12),
        ],
    );

    let void_ty = m.ty_void();
    let mut fb = FunctionBuilder::new(&mut m, void_ty, &[], "fs_textured_alpha");

    let c0_u = m.const_u32(0);
    let uv = fb.load(&mut m, vec2_ty, in_uv);
    let tint = fb.load(&mut m, vec4_ty, in_tint);
    let si = fb.load(&mut m, si_ty, tex_var);
    let texel = fb.emit_res(&mut m, Op::ImageSampleImplicitLod, vec4_ty, &[si, uv]);

    let op_ptr = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c0_u]);
    let opacity = fb.load(&mut m, f32_ty, op_ptr);

    let mod_rgba = fb.emit_res(&mut m, Op::FMul, vec4_ty, &[texel, tint]);
    let r = fb.composite_extract(&mut m, f32_ty, mod_rgba, 0);
    let g = fb.composite_extract(&mut m, f32_ty, mod_rgba, 1);
    let b = fb.composite_extract(&mut m, f32_ty, mod_rgba, 2);
    let a0 = fb.composite_extract(&mut m, f32_ty, mod_rgba, 3);
    let alpha = fb.emit_res(&mut m, Op::FMul, f32_ty, &[a0, opacity]);
    let rgb = fb.composite_construct(&mut m, vec3_ty, &[r, g, b]);
    let premul = fb.emit_res(&mut m, Op::VectorTimesScalar, vec3_ty, &[rgb, alpha]);
    let pr = fb.composite_extract(&mut m, f32_ty, premul, 0);
    let pg = fb.composite_extract(&mut m, f32_ty, premul, 1);
    let pb = fb.composite_extract(&mut m, f32_ty, premul, 2);
    let final_c = fb.composite_construct(&mut m, vec4_ty, &[pr, pg, pb, alpha]);

    fb.store(out_rgba, final_c);
    fb.ret_void();

    let ep = m.push_function(fb);
    let iface = m.global_vars().to_vec();
    m.entry_point(ExecutionModel::Fragment, ep, "fs_textured_alpha", iface);
    m.execution_mode(ep, ExecutionMode::OriginUpperLeft, &[]);

    SpirvArtifact::from_builder(
        "fs_textured_alpha",
        ExecutionModel::Fragment,
        "fs_textured_alpha",
        [0, 0, 0],
        false,
        true,
        vec![
            PushConstantField { name: "opacity".into(), ty: SpirvScalarTy::F32, offset: 0 },
            PushConstantField { name: "gamma".into(), ty: SpirvScalarTy::F32, offset: 4 },
            PushConstantField { name: "flags".into(), ty: SpirvScalarTy::U32, offset: 8 },
            PushConstantField { name: "pad".into(), ty: SpirvScalarTy::U32, offset: 12 },
        ],
        16,
        vec![SpirvBindingDesc {
            set: 0,
            binding: 0,
            name: "u_tex_sampler".into(),
            kind: "sampled_image_2d".into(),
            read_only: true,
            array_stride: 0,
        }],
        &m,
        started,
    )
}

/// Emit SPIR-V 1.6 `Fragment` shader implementing analytical alpha-blended Rounded-Rect UI SDF
/// with anti-aliased corner radius, inner border stroke, and sampled 2D atlas texture modulation.
pub fn emit_rounded_rect_sdf_fragment() -> SpirvArtifact {
    let started = Instant::now();
    let mut m = SpvModuleBuilder::new();

    let f32_ty = m.ty_f32();
    let u32_ty = m.ty_u32();
    let bool_ty = m.ty_bool();
    let vec2_ty = m.ty_vec2_f32();
    let vec3_ty = m.ty_vec3_f32();
    let vec4_ty = m.ty_vec4_f32();

    let in_uv = m.add_location_input(vec2_ty, 0, false, "v_uv");
    let in_local_px = m.add_location_input(vec2_ty, 1, false, "v_local_px");
    let in_geom = m.add_location_input(vec4_ty, 2, false, "v_geom");
    let in_color = m.add_location_input(vec4_ty, 3, false, "v_color");
    let in_opacity = m.add_location_input(f32_ty, 4, false, "v_opacity");
    let in_tex = m.add_location_input(u32_ty, 5, true, "v_tex_handle");
    let out_rgba = m.add_location_output(vec4_ty, 0, false, "out_rgba");

    let (atlas_var, si_ty) = m.add_sampled_image_2d(0, 1, "u_ui_atlas");
    let (push_var, _) = m.add_push_constant_block(
        "SdfStylePush",
        &[
            ("aa_width", f32_ty, 0),
            ("border_r", f32_ty, 4),
            ("border_g", f32_ty, 8),
            ("border_b", f32_ty, 12),
        ],
    );

    let void_ty = m.ty_void();
    let mut fb = FunctionBuilder::new(&mut m, void_ty, &[], "fs_rounded_rect_sdf");

    let c0_u = m.const_u32(0);
    let c1_u = m.const_u32(1);
    let c2_u = m.const_u32(2);
    let c3_u = m.const_u32(3);
    let c0_f = m.const_f32(0.0);
    let c1_f = m.const_f32(1.0);
    let zero_v2 = m.const_composite(vec2_ty, &[c0_f, c0_f]);
    let white_v4 = m.const_composite(vec4_ty, &[c1_f, c1_f, c1_f, c1_f]);

    let uv = fb.load(&mut m, vec2_ty, in_uv);
    let local_p = fb.load(&mut m, vec2_ty, in_local_px);
    let geom = fb.load(&mut m, vec4_ty, in_geom);
    let color = fb.load(&mut m, vec4_ty, in_color);
    let opacity = fb.load(&mut m, f32_ty, in_opacity);
    let tex_handle = fb.load(&mut m, u32_ty, in_tex);

    let half_w = fb.composite_extract(&mut m, f32_ty, geom, 0);
    let half_h = fb.composite_extract(&mut m, f32_ty, geom, 1);
    let rad_raw = fb.composite_extract(&mut m, f32_ty, geom, 2);
    let border_w = fb.composite_extract(&mut m, f32_ty, geom, 3);

    // Sample atlas uniformly (outside divergent branch), then select white when tex_handle == 0
    let si = fb.load(&mut m, si_ty, atlas_var);
    let texel = fb.emit_res(&mut m, Op::ImageSampleImplicitLod, vec4_ty, &[si, uv]);
    let has_tex = fb.emit_res(&mut m, Op::INotEqual, bool_ty, &[tex_handle, c0_u]);
    let bvec4_ty = m.ty_vec(bool_ty, 4);
    let has_tex_v4 = fb.composite_construct(&mut m, bvec4_ty, &[has_tex, has_tex, has_tex, has_tex]);
    let sampled_mod = fb.emit_res(&mut m, Op::Select, vec4_ty, &[has_tex_v4, texel, white_v4]);
    let fill_rgba = fb.emit_res(&mut m, Op::FMul, vec4_ty, &[color, sampled_mod]);

    // Rounded-rect SDF:
    // r = min(rad_raw, min(half_w, half_h))
    // q = abs(local_p) - vec2(half_w - r, half_h - r)
    // d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r
    let min_hh = fb.glsl_ext(&mut m, f32_ty, GlslStd450::FMin, &[half_w, half_h]);
    let r = fb.glsl_ext(&mut m, f32_ty, GlslStd450::FMin, &[rad_raw, min_hh]);
    let bx = fb.emit_res(&mut m, Op::FSub, f32_ty, &[half_w, r]);
    let by = fb.emit_res(&mut m, Op::FSub, f32_ty, &[half_h, r]);
    let box_inner = fb.composite_construct(&mut m, vec2_ty, &[bx, by]);
    let abs_p = fb.glsl_ext(&mut m, vec2_ty, GlslStd450::FAbs, &[local_p]);
    let q = fb.emit_res(&mut m, Op::FSub, vec2_ty, &[abs_p, box_inner]);
    let q_pos = fb.glsl_ext(&mut m, vec2_ty, GlslStd450::FMax, &[q, zero_v2]);
    let outside = fb.glsl_ext(&mut m, f32_ty, GlslStd450::Length, &[q_pos]);
    let qx = fb.composite_extract(&mut m, f32_ty, q, 0);
    let qy = fb.composite_extract(&mut m, f32_ty, q, 1);
    let qmax = fb.glsl_ext(&mut m, f32_ty, GlslStd450::FMax, &[qx, qy]);
    let inside = fb.glsl_ext(&mut m, f32_ty, GlslStd450::FMin, &[qmax, c0_f]);
    let d0 = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[outside, inside]);
    let dist = fb.emit_res(&mut m, Op::FSub, f32_ty, &[d0, r]);

    // Anti-aliased coverage & border blend
    let aa_ptr = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c0_u]);
    let br_ptr = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c1_u]);
    let bg_ptr = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c2_u]);
    let bb_ptr = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c3_u]);
    let aa = fb.load(&mut m, f32_ty, aa_ptr);
    let br = fb.load(&mut m, f32_ty, br_ptr);
    let bg = fb.load(&mut m, f32_ty, bg_ptr);
    let bb = fb.load(&mut m, f32_ty, bb_ptr);

    let neg_aa = fb.emit_res(&mut m, Op::FNegate, f32_ty, &[aa]);
    let edge = fb.glsl_ext(&mut m, f32_ty, GlslStd450::SmoothStep, &[neg_aa, aa, dist]);
    let cov = fb.emit_res(&mut m, Op::FSub, f32_ty, &[c1_f, edge]);

    let neg_bw = fb.emit_res(&mut m, Op::FNegate, f32_ty, &[border_w]);
    let b_lo = fb.emit_res(&mut m, Op::FSub, f32_ty, &[neg_bw, aa]);
    let b_hi = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[neg_bw, aa]);
    let border_t = fb.glsl_ext(&mut m, f32_ty, GlslStd450::SmoothStep, &[b_lo, b_hi, dist]);

    let fr = fb.composite_extract(&mut m, f32_ty, fill_rgba, 0);
    let fg = fb.composite_extract(&mut m, f32_ty, fill_rgba, 1);
    let fb_c = fb.composite_extract(&mut m, f32_ty, fill_rgba, 2);
    let fa = fb.composite_extract(&mut m, f32_ty, fill_rgba, 3);

    let fill_rgb = fb.composite_construct(&mut m, vec3_ty, &[fr, fg, fb_c]);
    let border_rgb = fb.composite_construct(&mut m, vec3_ty, &[br, bg, bb]);
    let bt_v3 = fb.composite_construct(&mut m, vec3_ty, &[border_t, border_t, border_t]);
    let mixed_rgb = fb.glsl_ext(&mut m, vec3_ty, GlslStd450::FMix, &[fill_rgb, border_rgb, bt_v3]);

    let a_op = fb.emit_res(&mut m, Op::FMul, f32_ty, &[fa, opacity]);
    let a_cov = fb.emit_res(&mut m, Op::FMul, f32_ty, &[a_op, cov]);
    let alpha = fb.glsl_ext(&mut m, f32_ty, GlslStd450::FClamp, &[a_cov, c0_f, c1_f]);
    let premul = fb.emit_res(&mut m, Op::VectorTimesScalar, vec3_ty, &[mixed_rgb, alpha]);
    let out_r = fb.composite_extract(&mut m, f32_ty, premul, 0);
    let out_g = fb.composite_extract(&mut m, f32_ty, premul, 1);
    let out_b = fb.composite_extract(&mut m, f32_ty, premul, 2);
    let out_v4 = fb.composite_construct(&mut m, vec4_ty, &[out_r, out_g, out_b, alpha]);

    fb.store(out_rgba, out_v4);
    fb.ret_void();

    let ep = m.push_function(fb);
    let iface = m.global_vars().to_vec();
    m.entry_point(ExecutionModel::Fragment, ep, "fs_rounded_rect_sdf", iface);
    m.execution_mode(ep, ExecutionMode::OriginUpperLeft, &[]);

    SpirvArtifact::from_builder(
        "fs_rounded_rect_sdf",
        ExecutionModel::Fragment,
        "fs_rounded_rect_sdf",
        [0, 0, 0],
        false,
        true,
        vec![
            PushConstantField { name: "aa_width".into(), ty: SpirvScalarTy::F32, offset: 0 },
            PushConstantField { name: "border_r".into(), ty: SpirvScalarTy::F32, offset: 4 },
            PushConstantField { name: "border_g".into(), ty: SpirvScalarTy::F32, offset: 8 },
            PushConstantField { name: "border_b".into(), ty: SpirvScalarTy::F32, offset: 12 },
        ],
        16,
        vec![SpirvBindingDesc {
            set: 0,
            binding: 1,
            name: "u_ui_atlas".into(),
            kind: "sampled_image_2d".into(),
            read_only: true,
            array_stride: 0,
        }],
        &m,
        started,
    )
}

/// Emit SPIR-V 1.6 `GLCompute` shader performing 64B-aligned `std430` `VUROSOA2` frustum culling,
/// scroll translation, and atomic visible-node stream compaction.
pub fn emit_vurosoa2_std430_compute(wg_size: u32) -> SpirvArtifact {
    let started = Instant::now();
    let mut m = SpvModuleBuilder::new();

    let f32_ty = m.ty_f32();
    let u32_ty = m.ty_u32();
    let bool_ty = m.ty_bool();
    let vec4_ty = m.ty_vec4_f32();
    let uvec3_ty = m.ty_uvec3();

    let node_st = define_vurosoa2_gpu_node_struct(&mut m);
    let (in_nodes, _) = m.add_storage_buffer_runtime_array(0, 0, node_st, VUROSOA2_GPU_NODE_STRIDE, true, "in_nodes");
    let (out_nodes, _) = m.add_storage_buffer_runtime_array(0, 1, node_st, VUROSOA2_GPU_NODE_STRIDE, false, "out_nodes");
    let (vis_counter, _) = m.add_storage_buffer_runtime_array(0, 2, u32_ty, 4, false, "visible_count");

    let (push_var, _) = m.add_push_constant_block(
        "VuroCullPush",
        &[
            ("node_count", u32_ty, 0),
            ("scroll_x", f32_ty, 4),
            ("scroll_y", f32_ty, 8),
            ("vp_w", f32_ty, 12),
            ("vp_h", f32_ty, 16),
            ("cutout_top", f32_ty, 20),
            ("cutout_bottom", f32_ty, 24),
            ("pad", u32_ty, 28),
        ],
    );

    let gid_var = m.add_builtin_input(uvec3_ty, BuiltIn::GlobalInvocationId, "gl_GlobalInvocationID");

    let void_ty = m.ty_void();
    let mut fb = FunctionBuilder::new(&mut m, void_ty, &[], "cs_vurosoa2_cull");

    let c0_u = m.const_u32(0);
    let c1_u = m.const_u32(1);
    let c2_u = m.const_u32(2);
    let c3_u = m.const_u32(3);
    let c4_u = m.const_u32(4);
    let c5_u = m.const_u32(5);
    let c6_u = m.const_u32(6);
    let c0_f = m.const_f32(0.0);

    let gid_vec = fb.load(&mut m, uvec3_ty, gid_var);
    let gid = fb.composite_extract(&mut m, u32_ty, gid_vec, 0);
    let cnt_ptr = fb.access_chain(&mut m, StorageClass::PushConstant, u32_ty, push_var, &[c0_u]);
    let node_count = fb.load(&mut m, u32_ty, cnt_ptr);

    let oob = fb.emit_res(&mut m, Op::UGreaterThanEqual, bool_ty, &[gid, node_count]);
    let ret_lbl = m.alloc_id();
    let body_lbl = m.alloc_id();
    fb.selection_merge(body_lbl);
    fb.branch_cond(oob, ret_lbl, body_lbl);
    fb.begin_block(ret_lbl);
    fb.ret_void();
    fb.begin_block(body_lbl);

    let p_sx = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c1_u]);
    let p_sy = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c2_u]);
    let p_vpw = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c3_u]);
    let p_vph = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c4_u]);
    let p_ctop = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c5_u]);
    let p_cbot = fb.access_chain(&mut m, StorageClass::PushConstant, f32_ty, push_var, &[c6_u]);
    let sx = fb.load(&mut m, f32_ty, p_sx);
    let sy = fb.load(&mut m, f32_ty, p_sy);
    let vpw = fb.load(&mut m, f32_ty, p_vpw);
    let vph = fb.load(&mut m, f32_ty, p_vph);
    let ctop = fb.load(&mut m, f32_ty, p_ctop);
    let cbot = fb.load(&mut m, f32_ty, p_cbot);

    let in_ptr = fb.access_chain(&mut m, StorageClass::StorageBuffer, node_st, in_nodes, &[c0_u, gid]);
    let node_val = fb.load(&mut m, node_st, in_ptr);
    let rect = fb.composite_extract(&mut m, vec4_ty, node_val, 0);
    let rx = fb.composite_extract(&mut m, f32_ty, rect, 0);
    let ry = fb.composite_extract(&mut m, f32_ty, rect, 1);
    let rw = fb.composite_extract(&mut m, f32_ty, rect, 2);
    let rh = fb.composite_extract(&mut m, f32_ty, rect, 3);

    let tx = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[rx, sx]);
    let ty = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[ry, sy]);
    let max_x = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[tx, rw]);
    let max_y = fb.emit_res(&mut m, Op::FAdd, f32_ty, &[ty, rh]);
    let usable_h = fb.emit_res(&mut m, Op::FSub, f32_ty, &[vph, cbot]);

    let vis_l = fb.emit_res(&mut m, Op::FOrdGreaterThan, bool_ty, &[max_x, c0_f]);
    let vis_r = fb.emit_res(&mut m, Op::FOrdLessThan, bool_ty, &[tx, vpw]);
    let vis_t = fb.emit_res(&mut m, Op::FOrdGreaterThan, bool_ty, &[max_y, ctop]);
    let vis_b = fb.emit_res(&mut m, Op::FOrdLessThan, bool_ty, &[ty, usable_h]);
    let vis_x = fb.emit_res(&mut m, Op::LogicalAnd, bool_ty, &[vis_l, vis_r]);
    let vis_y = fb.emit_res(&mut m, Op::LogicalAnd, bool_ty, &[vis_t, vis_b]);
    let visible = fb.emit_res(&mut m, Op::LogicalAnd, bool_ty, &[vis_x, vis_y]);

    let emit_lbl = m.alloc_id();
    let done_lbl = m.alloc_id();
    fb.selection_merge(done_lbl);
    fb.branch_cond(visible, emit_lbl, done_lbl);
    fb.begin_block(emit_lbl);

    let ctr_ptr = fb.access_chain(&mut m, StorageClass::StorageBuffer, u32_ty, vis_counter, &[c0_u, c0_u]);
    let dev_scope = m.const_u32(Scope::Device as u32);
    let relaxed = m.const_u32(MEM_SEM_RELAXED);
    let out_idx = fb.emit_res(&mut m, Op::AtomicIAdd, u32_ty, &[ctr_ptr, dev_scope, relaxed, c1_u]);

    let new_rect = fb.composite_construct(&mut m, vec4_ty, &[tx, ty, rw, rh]);
    let style = fb.composite_extract(&mut m, vec4_ty, node_val, 1);
    let color = fb.composite_extract(&mut m, vec4_ty, node_val, 2);
    let tex_h = fb.composite_extract(&mut m, u32_ty, node_val, 3);
    let flags = fb.composite_extract(&mut m, u32_ty, node_val, 4);
    let uvsx = fb.composite_extract(&mut m, f32_ty, node_val, 5);
    let uvsy = fb.composite_extract(&mut m, f32_ty, node_val, 6);
    let out_node = fb.composite_construct(&mut m, node_st, &[new_rect, style, color, tex_h, flags, uvsx, uvsy]);

    let out_ptr = fb.access_chain(&mut m, StorageClass::StorageBuffer, node_st, out_nodes, &[c0_u, out_idx]);
    fb.store(out_ptr, out_node);
    fb.branch(done_lbl);

    fb.begin_block(done_lbl);
    fb.ret_void();

    let ep = m.push_function(fb);
    let iface = m.global_vars().to_vec();
    m.entry_point(ExecutionModel::GLCompute, ep, "cs_vurosoa2_cull", iface);
    m.execution_mode(ep, ExecutionMode::LocalSize, &[wg_size, 1, 1]);

    SpirvArtifact::from_builder(
        "cs_vurosoa2_cull",
        ExecutionModel::GLCompute,
        "cs_vurosoa2_cull",
        [wg_size, 1, 1],
        false,
        false,
        vec![
            PushConstantField { name: "node_count".into(), ty: SpirvScalarTy::U32, offset: 0 },
            PushConstantField { name: "scroll_x".into(), ty: SpirvScalarTy::F32, offset: 4 },
            PushConstantField { name: "scroll_y".into(), ty: SpirvScalarTy::F32, offset: 8 },
            PushConstantField { name: "vp_w".into(), ty: SpirvScalarTy::F32, offset: 12 },
            PushConstantField { name: "vp_h".into(), ty: SpirvScalarTy::F32, offset: 16 },
            PushConstantField { name: "cutout_top".into(), ty: SpirvScalarTy::F32, offset: 20 },
            PushConstantField { name: "cutout_bottom".into(), ty: SpirvScalarTy::F32, offset: 24 },
            PushConstantField { name: "pad".into(), ty: SpirvScalarTy::U32, offset: 28 },
        ],
        32,
        vec![
            SpirvBindingDesc {
                set: 0,
                binding: 0,
                name: "in_nodes".into(),
                kind: "storage_buffer:VuroSoa2GpuNode".into(),
                read_only: true,
                array_stride: VUROSOA2_GPU_NODE_STRIDE,
            },
            SpirvBindingDesc {
                set: 0,
                binding: 1,
                name: "out_nodes".into(),
                kind: "storage_buffer:VuroSoa2GpuNode".into(),
                read_only: false,
                array_stride: VUROSOA2_GPU_NODE_STRIDE,
            },
            SpirvBindingDesc {
                set: 0,
                binding: 2,
                name: "visible_count".into(),
                kind: "storage_buffer:atomic_u32".into(),
                read_only: false,
                array_stride: 4,
            },
        ],
        &m,
        started,
    )
}

/// Emit standalone SPIR-V 1.6 `GLCompute` subgroup reduction shader (`GroupNonUniform` + `Workgroup`).
pub fn emit_subgroup_reduce_compute(op: ReduceOp, scalar_ty: SpirvScalarTy, wg_size: u32) -> SpirvArtifact {
    let started = Instant::now();
    let mut m = SpvModuleBuilder::new();
    m.capability(Capability::GroupNonUniform);
    m.capability(Capability::GroupNonUniformArithmetic);

    let elem_ty = scalar_ty.spv_storage_type(&mut m);
    let stride = scalar_ty.byte_size();
    let u32_ty = m.ty_u32();
    let bool_ty = m.ty_bool();
    let uvec3_ty = m.ty_uvec3();

    let (in_var, _) = m.add_storage_buffer_runtime_array(0, 0, elem_ty, stride, true, "in_values");
    let (out_var, _) = m.add_storage_buffer_runtime_array(0, 1, elem_ty, stride, false, "out_partials");
    let (push_var, _) = m.add_push_constant_block("ReducePush", &[("len", u32_ty, 0)]);

    let arr_len = m.const_u32(64);
    let wg_arr_ty = m.ty_array(elem_ty, arr_len);
    let wg_var = m.add_global_var(StorageClass::Workgroup, wg_arr_ty, "sg_partials");

    let gid_var = m.add_builtin_input(uvec3_ty, BuiltIn::GlobalInvocationId, "gl_GlobalInvocationID");
    let wid_var = m.add_builtin_input(uvec3_ty, BuiltIn::WorkgroupId, "gl_WorkGroupID");
    let lid_var = m.add_builtin_input(u32_ty, BuiltIn::LocalInvocationIndex, "gl_LocalInvocationIndex");
    let sgs_var = m.add_builtin_input(u32_ty, BuiltIn::SubgroupSize, "gl_SubgroupSize");
    let sgl_var = m.add_builtin_input(u32_ty, BuiltIn::SubgroupLocalInvocationId, "gl_SubgroupInvocationID");

    let ep_name = format!(
        "cs_subgroup_reduce_{}_{}",
        match op { ReduceOp::Sum => "sum", ReduceOp::Max => "max" },
        scalar_ty.name()
    );
    let void_ty = m.ty_void();
    let mut fb = FunctionBuilder::new(&mut m, void_ty, &[], &ep_name);

    let c0_u = m.const_u32(0);
    let c1_u = m.const_u32(1);
    let identity = match (op, scalar_ty) {
        (ReduceOp::Sum, SpirvScalarTy::F32) => m.const_f32(0.0),
        (ReduceOp::Max, SpirvScalarTy::F32) => m.const_f32(-3.402_823_5e38),
        (ReduceOp::Sum, SpirvScalarTy::I32) => m.const_i32(0),
        (ReduceOp::Max, SpirvScalarTy::I32) => m.const_i32(i32::MIN),
        _ => m.const_u32(0),
    };

    let gid_v = fb.load(&mut m, uvec3_ty, gid_var);
    let gid_x = fb.composite_extract(&mut m, u32_ty, gid_v, 0);
    let len_p = fb.access_chain(&mut m, StorageClass::PushConstant, u32_ty, push_var, &[c0_u]);
    let len = fb.load(&mut m, u32_ty, len_p);

    let lane_slot = fb.local_var(&mut m, elem_ty, "lane_val");
    fb.store(lane_slot, identity);
    let in_b = fb.emit_res(&mut m, Op::ULessThan, bool_ty, &[gid_x, len]);
    let ld_lbl = m.alloc_id();
    let mg_lbl = m.alloc_id();
    fb.selection_merge(mg_lbl);
    fb.branch_cond(in_b, ld_lbl, mg_lbl);
    fb.begin_block(ld_lbl);
    let in_p = fb.access_chain(&mut m, StorageClass::StorageBuffer, elem_ty, in_var, &[c0_u, gid_x]);
    let v = fb.load(&mut m, elem_ty, in_p);
    fb.store(lane_slot, v);
    fb.branch(mg_lbl);
    fb.begin_block(mg_lbl);

    let lane_v = fb.load(&mut m, elem_ty, lane_slot);
    let sg_scope = m.const_u32(Scope::Subgroup as u32);
    let g_op = match (op, scalar_ty) {
        (ReduceOp::Sum, SpirvScalarTy::F32) => Op::GroupNonUniformFAdd,
        (ReduceOp::Max, SpirvScalarTy::F32) => Op::GroupNonUniformFMax,
        (ReduceOp::Sum, SpirvScalarTy::I32 | SpirvScalarTy::U32) => Op::GroupNonUniformIAdd,
        (ReduceOp::Max, SpirvScalarTy::I32) => Op::GroupNonUniformSMax,
        _ => Op::GroupNonUniformUMax,
    };
    let sg_v = fb.emit_res(&mut m, g_op, elem_ty, &[sg_scope, GroupOperation::Reduce as u32, lane_v]);

    let lid = fb.load(&mut m, u32_ty, lid_var);
    let sg_sz = fb.load(&mut m, u32_ty, sgs_var);
    let sg_lid = fb.load(&mut m, u32_ty, sgl_var);
    let sg_id = fb.emit_res(&mut m, Op::UDiv, u32_ty, &[lid, sg_sz]);

    let is_sgl = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[sg_lid, c0_u]);
    let st_lbl = m.alloc_id();
    let sm_lbl = m.alloc_id();
    fb.selection_merge(sm_lbl);
    fb.branch_cond(is_sgl, st_lbl, sm_lbl);
    fb.begin_block(st_lbl);
    let wp = fb.access_chain(&mut m, StorageClass::Workgroup, elem_ty, wg_var, &[sg_id]);
    fb.store(wp, sg_v);
    fb.branch(sm_lbl);
    fb.begin_block(sm_lbl);

    fb.control_barrier(&mut m, Scope::Workgroup, Scope::Workgroup, MEM_SEM_ACQUIRE_RELEASE_WORKGROUP);

    let is_wgl = fb.emit_res(&mut m, Op::IEqual, bool_ty, &[lid, c0_u]);
    let wt_lbl = m.alloc_id();
    let wm_lbl = m.alloc_id();
    fb.selection_merge(wm_lbl);
    fb.branch_cond(is_wgl, wt_lbl, wm_lbl);
    fb.begin_block(wt_lbl);

    let wg_c = m.const_u32(wg_size);
    let n_num = fb.emit_res(&mut m, Op::IAdd, u32_ty, &[wg_c, sg_sz]);
    let n_sub = fb.emit_res(&mut m, Op::ISub, u32_ty, &[n_num, c1_u]);
    let n_sg = fb.emit_res(&mut m, Op::UDiv, u32_ty, &[n_sub, sg_sz]);

    let acc_slot = fb.local_var(&mut m, elem_ty, "acc");
    let i_slot = fb.local_var(&mut m, u32_ty, "i");
    fb.store(acc_slot, identity);
    fb.store(i_slot, c0_u);

    let hdr = m.alloc_id();
    let cnd = m.alloc_id();
    let bdy = m.alloc_id();
    let cnt = m.alloc_id();
    let ext = m.alloc_id();
    fb.branch(hdr);
    fb.begin_block(hdr);
    fb.loop_merge(ext, cnt);
    fb.branch(cnd);
    fb.begin_block(cnd);
    let ci = fb.load(&mut m, u32_ty, i_slot);
    let lc = fb.emit_res(&mut m, Op::ULessThan, bool_ty, &[ci, n_sg]);
    fb.branch_cond(lc, bdy, ext);
    fb.begin_block(bdy);
    let pp = fb.access_chain(&mut m, StorageClass::Workgroup, elem_ty, wg_var, &[ci]);
    let pv = fb.load(&mut m, elem_ty, pp);
    let av = fb.load(&mut m, elem_ty, acc_slot);
    let comb = match (op, scalar_ty) {
        (ReduceOp::Sum, SpirvScalarTy::F32) => fb.emit_res(&mut m, Op::FAdd, elem_ty, &[av, pv]),
        (ReduceOp::Max, SpirvScalarTy::F32) => fb.glsl_ext(&mut m, elem_ty, GlslStd450::FMax, &[av, pv]),
        (ReduceOp::Sum, _) => fb.emit_res(&mut m, Op::IAdd, elem_ty, &[av, pv]),
        (ReduceOp::Max, SpirvScalarTy::I32) => fb.glsl_ext(&mut m, elem_ty, GlslStd450::SMax, &[av, pv]),
        (ReduceOp::Max, _) => fb.glsl_ext(&mut m, elem_ty, GlslStd450::UMax, &[av, pv]),
    };
    fb.store(acc_slot, comb);
    fb.branch(cnt);
    fb.begin_block(cnt);
    let ni = fb.emit_res(&mut m, Op::IAdd, u32_ty, &[ci, c1_u]);
    fb.store(i_slot, ni);
    fb.branch(hdr);
    fb.begin_block(ext);

    let wid_v = fb.load(&mut m, uvec3_ty, wid_var);
    let wid_x = fb.composite_extract(&mut m, u32_ty, wid_v, 0);
    let out_p = fb.access_chain(&mut m, StorageClass::StorageBuffer, elem_ty, out_var, &[c0_u, wid_x]);
    let res = fb.load(&mut m, elem_ty, acc_slot);
    fb.store(out_p, res);
    fb.branch(wm_lbl);

    fb.begin_block(wm_lbl);
    fb.ret_void();

    let ep = m.push_function(fb);
    let iface = m.global_vars().to_vec();
    m.entry_point(ExecutionModel::GLCompute, ep, &ep_name, iface);
    m.execution_mode(ep, ExecutionMode::LocalSize, &[wg_size, 1, 1]);

    SpirvArtifact::from_builder(
        ep_name.clone(),
        ExecutionModel::GLCompute,
        ep_name,
        [wg_size, 1, 1],
        true,
        false,
        vec![PushConstantField { name: "len".into(), ty: SpirvScalarTy::U32, offset: 0 }],
        4,
        vec![
            SpirvBindingDesc {
                set: 0,
                binding: 0,
                name: "in_values".into(),
                kind: format!("storage_buffer:{}", scalar_ty.name()),
                read_only: true,
                array_stride: stride,
            },
            SpirvBindingDesc {
                set: 0,
                binding: 1,
                name: "out_partials".into(),
                kind: format!("storage_buffer:{}", scalar_ty.name()),
                read_only: false,
                array_stride: stride,
            },
        ],
        &m,
        started,
    )
}
