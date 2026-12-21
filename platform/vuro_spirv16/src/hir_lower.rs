// SPDX-License-Identifier: Apache-2.0
//! General `VuroHIR v1.5/v1.6 -> Vulkan SPIR-V 1.6 (GLCompute)` binary compiler.
//!
//! Supports Auto-SoA `Table<T>` storage buffers, `Slice<T>`, atomic `SharedSlice<T>`,
//! `PushConstant` scalar uniforms, structured control flow (`if`/`else`, `for`, `while`),
//! `GLSL.std.450` math intrinsics, and `GroupNonUniform` subgroup reductions.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use vuro_v15_unified::{
    BinOp, EffectKind, HirExpr, HirExprKind, HirFn, HirModule, HirStmt, HirType, MathOp, PrimType,
    ReduceOp, UnaryOp,
};

use crate::spv::{
    BuiltIn, Capability, ExecutionMode, ExecutionModel, FunctionBuilder, GlslStd450,
    GroupOperation, Op, Scope, SpvModuleBuilder, StorageClass, MEM_SEM_ACQUIRE_RELEASE_WORKGROUP,
    MEM_SEM_RELAXED,
};

pub const MAX_SPIRV_WORKGROUP_SIZE: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpirvScalarTy {
    F32,
    I32,
    U32,
    Bool,
    F64,
    I64,
    U64,
}

impl SpirvScalarTy {
    pub fn from_prim(p: PrimType) -> Option<Self> {
        match p {
            PrimType::F32 => Some(Self::F32),
            PrimType::I32 => Some(Self::I32),
            PrimType::U32 => Some(Self::U32),
            PrimType::Bool => Some(Self::Bool),
            PrimType::F64 => Some(Self::F64),
            PrimType::I64 => Some(Self::I64),
            PrimType::U64 => Some(Self::U64),
            PrimType::U8 => Some(Self::U32),
            PrimType::Void => None,
        }
    }

    pub fn byte_size(self) -> u32 {
        match self {
            Self::F32 | Self::I32 | Self::U32 | Self::Bool => 4,
            Self::F64 | Self::I64 | Self::U64 => 8,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::I32 => "i32",
            Self::U32 => "u32",
            Self::Bool => "bool",
            Self::F64 => "f64",
            Self::I64 => "i64",
            Self::U64 => "u64",
        }
    }

    pub fn spv_type(self, m: &mut SpvModuleBuilder) -> u32 {
        match self {
            Self::F32 => m.ty_f32(),
            Self::I32 => m.ty_i32(),
            Self::U32 => m.ty_u32(),
            Self::Bool => m.ty_bool(),
            Self::F64 => m.ty_f64(),
            Self::I64 => m.ty_i64(),
            Self::U64 => m.ty_u64(),
        }
    }

    /// Type stored in `std430` storage buffers / push constants (`bool` stored as `u32`).
    pub fn spv_storage_type(self, m: &mut SpvModuleBuilder) -> u32 {
        match self {
            Self::Bool => m.ty_u32(),
            other => other.spv_type(m),
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    pub fn is_signed(self) -> bool {
        matches!(self, Self::I32 | Self::I64)
    }

    pub fn is_unsigned(self) -> bool {
        matches!(self, Self::U32 | Self::U64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpirvError {
    NoShaderEntry { module_name: String },
    ForbiddenEffect { fn_name: String, detail: String },
    UnsupportedConstruct { fn_name: String, detail: String },
    InvalidWorkgroupSize { fn_name: String, size: u32 },
}

impl std::fmt::Display for SpirvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoShaderEntry { module_name } => write!(f, "no @shader function in `{module_name}`"),
            Self::ForbiddenEffect { fn_name, detail } => write!(f, "forbidden effect in @shader `{fn_name}`: {detail}"),
            Self::UnsupportedConstruct { fn_name, detail } => write!(f, "unsupported SPIR-V 1.6 construct in `{fn_name}`: {detail}"),
            Self::InvalidWorkgroupSize { fn_name, size } => write!(f, "invalid workgroup size {size} in `{fn_name}`"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpirvBindingDesc {
    pub set: u32,
    pub binding: u32,
    pub name: String,
    pub kind: String,
    pub read_only: bool,
    pub array_stride: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushConstantField {
    pub name: String,
    pub ty: SpirvScalarTy,
    pub offset: u32,
}

#[derive(Debug, Clone)]
pub struct SpirvArtifact {
    pub name: String,
    pub execution_model: ExecutionModel,
    pub entry_point: String,
    pub local_size: [u32; 3],
    pub uses_subgroups: bool,
    pub uses_sampled_image: bool,
    pub uses_push_constants: bool,
    pub push_constant_bytes: u32,
    pub push_fields: Vec<PushConstantField>,
    pub bindings: Vec<SpirvBindingDesc>,
    pub words: Vec<u32>,
    pub bytes: Vec<u8>,
    pub emit_us: u64,
}

impl SpirvArtifact {
    #[allow(clippy::too_many_arguments)]
    pub fn from_builder(
        name: impl Into<String>,
        execution_model: ExecutionModel,
        entry_point: impl Into<String>,
        local_size: [u32; 3],
        uses_subgroups: bool,
        uses_sampled_image: bool,
        push_fields: Vec<PushConstantField>,
        push_constant_bytes: u32,
        bindings: Vec<SpirvBindingDesc>,
        builder: &SpvModuleBuilder,
        started: Instant,
    ) -> Self {
        let words = builder.to_words();
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for &w in &words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        Self {
            name: name.into(),
            execution_model,
            entry_point: entry_point.into(),
            local_size,
            uses_subgroups,
            uses_sampled_image,
            uses_push_constants: push_constant_bytes > 0,
            push_constant_bytes,
            push_fields,
            bindings,
            words,
            bytes,
            emit_us: started.elapsed().as_micros() as u64,
        }
    }

    pub fn to_manifest_json(&self) -> String {
        let binds: Vec<String> = self
            .bindings
            .iter()
            .map(|b| {
                format!(
                    "{{\"set\":{},\"binding\":{},\"name\":\"{}\",\"kind\":\"{}\",\"read_only\":{},\"array_stride\":{}}}",
                    b.set, b.binding, b.name, b.kind, b.read_only, b.array_stride
                )
            })
            .collect();
        format!(
            "{{\"name\":\"{}\",\"execution_model\":\"{}\",\"entry_point\":\"{}\",\"spirv_version\":\"1.6\",\"local_size\":[{},{},{}],\"uses_subgroups\":{},\"uses_sampled_image\":{},\"push_constant_bytes\":{},\"word_count\":{},\"byte_len\":{},\"emit_us\":{},\"bindings\":[{}]}}",
            self.name,
            self.execution_model.name(),
            self.entry_point,
            self.local_size[0],
            self.local_size[1],
            self.local_size[2],
            self.uses_subgroups,
            self.uses_sampled_image,
            self.push_constant_bytes,
            self.words.len(),
            self.bytes.len(),
            self.emit_us,
            binds.join(",")
        )
    }
}

/// Emit SPIR-V 1.6 `GLCompute` artifacts for all `@shader` functions in a `HirModule`.
pub fn emit_spirv16_module(hir: &HirModule) -> Result<Vec<SpirvArtifact>, Vec<SpirvError>> {
    let shader_fns: Vec<&HirFn> = hir
        .functions
        .iter()
        .filter(|f| f.attrs.shader_workgroup.is_some())
        .collect();
    if shader_fns.is_empty() {
        return Err(vec![SpirvError::NoShaderEntry {
            module_name: hir.name.clone(),
        }]);
    }
    let mut out = Vec::with_capacity(shader_fns.len());
    for f in shader_fns {
        out.push(emit_spirv16_fn(hir, f).map_err(|e| vec![e])?);
    }
    Ok(out)
}

/// Emit a single `@shader` function from `HirModule` into a validated SPIR-V 1.6 binary module.
pub fn emit_spirv16_for_name(hir: &HirModule, fn_name: &str) -> Result<SpirvArtifact, SpirvError> {
    let f = hir.find_fn(fn_name).ok_or_else(|| SpirvError::UnsupportedConstruct {
        fn_name: fn_name.into(),
        detail: "function not found".into(),
    })?;
    emit_spirv16_fn(hir, f)
}

struct BufferBinding {
    var_id: u32,
    elem_ty: SpirvScalarTy,
    elem_spv_ty: u32,
}

#[derive(Clone, Copy)]
struct LocalSlot {
    ptr_id: u32,
    ty: SpirvScalarTy,
}

struct LowerCtx<'a> {
    m: SpvModuleBuilder,
    fn_name: &'a str,
    slice_bufs: BTreeMap<String, BufferBinding>,
    table_cols: BTreeMap<(String, usize), BufferBinding>,
    push_var: Option<u32>,
    push_members: BTreeMap<String, (u32, SpirvScalarTy)>,
    reduce_out_buf: Option<BufferBinding>,
    wg_shared: Option<(u32, SpirvScalarTy, u32)>,
    gid_var: u32,
    wid_var: Option<u32>,
    lid_idx_var: Option<u32>,
    sg_size_var: Option<u32>,
    sg_lid_var: Option<u32>,
    locals: BTreeMap<String, LocalSlot>,
    parallel_var: Option<(String, SpirvScalarTy, u32)>,
}

fn check_shader_purity(f: &HirFn) -> Result<(), SpirvError> {
    if f.effect != EffectKind::Pure {
        return Err(SpirvError::ForbiddenEffect {
            fn_name: f.name.clone(),
            detail: "shader must be `effect(pure)`".into(),
        });
    }
    check_stmts_purity(&f.name, &f.body)
}

fn check_stmts_purity(fn_name: &str, stmts: &[HirStmt]) -> Result<(), SpirvError> {
    for st in stmts {
        match st {
            HirStmt::AwaitSlot { .. } => {
                return Err(SpirvError::ForbiddenEffect {
                    fn_name: fn_name.into(),
                    detail: "`await` forbidden in @shader".into(),
                });
            }
            HirStmt::Let { value, .. }
            | HirStmt::Assign { value, .. }
            | HirStmt::FieldSet { value, .. }
            | HirStmt::ExprStmt { expr: value, .. }
            | HirStmt::Pre { cond: value, .. } => check_expr_purity(fn_name, value)?,
            HirStmt::Return { value: Some(v), .. } => check_expr_purity(fn_name, v)?,
            HirStmt::Return { value: None, .. } => {}
            HirStmt::IndexSet { target_ty, index, value, .. } => {
                if matches!(target_ty, HirType::SharedSlice(_)) {
                    return Err(SpirvError::ForbiddenEffect {
                        fn_name: fn_name.into(),
                        detail: "non-atomic write to SharedSlice forbidden".into(),
                    });
                }
                check_expr_purity(fn_name, index)?;
                check_expr_purity(fn_name, value)?;
            }
            HirStmt::TableColSet { index, value, .. } | HirStmt::TableRowSet { index, value, .. } => {
                check_expr_purity(fn_name, index)?;
                check_expr_purity(fn_name, value)?;
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                check_expr_purity(fn_name, cond)?;
                check_stmts_purity(fn_name, then_body)?;
                check_stmts_purity(fn_name, else_body)?;
            }
            HirStmt::ForRange { start, end, body, .. } => {
                check_expr_purity(fn_name, start)?;
                check_expr_purity(fn_name, end)?;
                check_stmts_purity(fn_name, body)?;
            }
            HirStmt::While { cond, body, .. } => {
                check_expr_purity(fn_name, cond)?;
                check_stmts_purity(fn_name, body)?;
            }
            HirStmt::Lease { body, .. } => check_stmts_purity(fn_name, body)?,
            HirStmt::Match { scrutinee, arms, .. } => {
                check_expr_purity(fn_name, scrutinee)?;
                for a in arms {
                    check_stmts_purity(fn_name, &a.body)?;
                    if let Some(v) = &a.value {
                        check_expr_purity(fn_name, v)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn check_expr_purity(fn_name: &str, expr: &HirExpr) -> Result<(), SpirvError> {
    match &expr.kind {
        HirExprKind::PoolNew { .. }
        | HirExprKind::PoolAlloc { .. }
        | HirExprKind::PoolFree { .. }
        | HirExprKind::BufferNew { .. }
        | HirExprKind::BufferPush { .. }
        | HirExprKind::TableNew { .. }
        | HirExprKind::TablePush { .. }
        | HirExprKind::SliceNew { .. }
        | HirExprKind::SharedSliceNew { .. } => {
            return Err(SpirvError::ForbiddenEffect {
                fn_name: fn_name.into(),
                detail: "heap/Pool/Buffer allocation forbidden in @shader".into(),
            });
        }
        _ => {}
    }
    let mut err = None;
    expr.for_each_child(&mut |ch| {
        if err.is_none() {
            if let Err(e) = check_expr_purity(fn_name, ch) {
                err = Some(e);
            }
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    Ok(())
}

fn collect_writes(stmts: &[HirStmt], written_slices: &mut BTreeSet<String>, written_cols: &mut BTreeSet<(String, usize)>) {
    for st in stmts {
        match st {
            HirStmt::IndexSet { target, .. } => {
                written_slices.insert(target.clone());
            }
            HirStmt::TableColSet { table, col_index, .. } => {
                written_cols.insert((table.clone(), *col_index));
            }
            HirStmt::If { then_body, else_body, .. } => {
                collect_writes(then_body, written_slices, written_cols);
                collect_writes(else_body, written_slices, written_cols);
            }
            HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } | HirStmt::Lease { body, .. } => {
                collect_writes(body, written_slices, written_cols);
            }
            HirStmt::ExprStmt { expr, .. } | HirStmt::Let { value: expr, .. } | HirStmt::Assign { value: expr, .. } => {
                collect_expr_atomic_writes(expr, written_slices);
            }
            _ => {}
        }
    }
}

fn collect_expr_atomic_writes(expr: &HirExpr, written_slices: &mut BTreeSet<String>) {
    match &expr.kind {
        HirExprKind::SharedAtomicAdd { target, .. } | HirExprKind::SharedAtomicStore { target, .. } => {
            written_slices.insert(target.clone());
        }
        _ => {}
    }
    expr.for_each_child(&mut |ch| collect_expr_atomic_writes(ch, written_slices));
}

fn find_reduce_in_fn(f: &HirFn) -> Option<(ReduceOp, String, SpirvScalarTy)> {
    for st in &f.body {
        let e = match st {
            HirStmt::Return { value: Some(v), .. } => v,
            HirStmt::ExprStmt { expr, .. } => expr,
            HirStmt::Let { value, .. } => value,
            _ => continue,
        };
        if let HirExprKind::Reduce { op, source } = &e.kind {
            let elem_ty = match &e.ty {
                HirType::Prim(p) => SpirvScalarTy::from_prim(*p)?,
                _ => return None,
            };
            let src_name = match &source.kind {
                HirExprKind::Var(name) => name.clone(),
                HirExprKind::TableColSlice { table, col_index, .. } => format!("__col_{table}_{col_index}"),
                _ => return None,
            };
            return Some((*op, src_name, elem_ty));
        }
    }
    None
}

pub fn emit_spirv16_fn(hir: &HirModule, f: &HirFn) -> Result<SpirvArtifact, SpirvError> {
    let started = Instant::now();
    check_shader_purity(f)?;

    let wg = f.attrs.shader_workgroup.unwrap_or(64);
    if wg == 0 || wg > MAX_SPIRV_WORKGROUP_SIZE || !wg.is_power_of_two() {
        return Err(SpirvError::InvalidWorkgroupSize {
            fn_name: f.name.clone(),
            size: wg,
        });
    }

    let mut written_slices = BTreeSet::new();
    let mut written_cols = BTreeSet::new();
    collect_writes(&f.body, &mut written_slices, &mut written_cols);

    let reduce_info = find_reduce_in_fn(f);
    let uses_subgroups = reduce_info.is_some();

    let mut m = SpvModuleBuilder::new();
    if uses_subgroups {
        m.capability(Capability::GroupNonUniform);
        m.capability(Capability::GroupNonUniformArithmetic);
    }

    let mut bindings = Vec::new();
    let mut slice_bufs = BTreeMap::new();
    let mut table_cols = BTreeMap::new();
    let mut push_fields = Vec::new();
    let mut push_members_meta: Vec<(String, SpirvScalarTy, u32)> = Vec::new();
    let mut next_binding = 0u32;

    push_members_meta.push(("len".into(), SpirvScalarTy::U32, 0));
    push_fields.push(PushConstantField {
        name: "len".into(),
        ty: SpirvScalarTy::U32,
        offset: 0,
    });
    let mut push_offset = 4u32;

    for param in &f.params {
        match &param.ty {
            HirType::Table(st_name) => {
                let layout = hir.soa_layout(st_name).ok_or_else(|| SpirvError::UnsupportedConstruct {
                    fn_name: f.name.clone(),
                    detail: format!("missing SoA layout for Table<{st_name}>"),
                })?;
                for col in &layout.columns {
                    let HirType::Prim(p) = col.ty else {
                        return Err(SpirvError::UnsupportedConstruct {
                            fn_name: f.name.clone(),
                            detail: format!("non-primitive Table column `{}`", col.path),
                        });
                    };
                    let sty = SpirvScalarTy::from_prim(p).ok_or_else(|| SpirvError::UnsupportedConstruct {
                        fn_name: f.name.clone(),
                        detail: format!("unsupported column type `{}`", p.name()),
                    })?;
                    let elem_spv_ty = sty.spv_storage_type(&mut m);
                    let stride = sty.byte_size();
                    let read_only = !param.is_inout && !written_cols.contains(&(param.name.clone(), col.col_index));
                    let label = format!("{}_{}", param.name, col.path.replace('.', "_"));
                    let (var_id, _) = m.add_storage_buffer_runtime_array(0, next_binding, elem_spv_ty, stride, read_only, &label);
                    bindings.push(SpirvBindingDesc {
                        set: 0,
                        binding: next_binding,
                        name: label,
                        kind: format!("table_col:{st_name}.{}", col.path),
                        read_only,
                        array_stride: stride,
                    });
                    table_cols.insert(
                        (param.name.clone(), col.col_index),
                        BufferBinding {
                            var_id,
                            elem_ty: sty,
                            elem_spv_ty,
                        },
                    );
                    next_binding += 1;
                }
            }
            HirType::Slice(elem) | HirType::SharedSlice(elem) => {
                let HirType::Prim(p) = elem.as_ref() else {
                    return Err(SpirvError::UnsupportedConstruct {
                        fn_name: f.name.clone(),
                        detail: format!("non-primitive slice element in `{}`", param.name),
                    });
                };
                let sty = SpirvScalarTy::from_prim(*p).ok_or_else(|| SpirvError::UnsupportedConstruct {
                    fn_name: f.name.clone(),
                    detail: format!("unsupported slice element `{}`", p.name()),
                })?;
                let elem_spv_ty = sty.spv_storage_type(&mut m);
                let stride = sty.byte_size();
                let is_shared = matches!(param.ty, HirType::SharedSlice(_));
                let read_only = !is_shared && !param.is_inout && !written_slices.contains(&param.name);
                let (var_id, _) = m.add_storage_buffer_runtime_array(0, next_binding, elem_spv_ty, stride, read_only, &param.name);
                bindings.push(SpirvBindingDesc {
                    set: 0,
                    binding: next_binding,
                    name: param.name.clone(),
                    kind: if is_shared { "shared_atomic_slice".into() } else { "slice".into() },
                    read_only,
                    array_stride: stride,
                });
                slice_bufs.insert(
                    param.name.clone(),
                    BufferBinding {
                        var_id,
                        elem_ty: sty,
                        elem_spv_ty,
                    },
                );
                next_binding += 1;
            }
            HirType::Prim(p) => {
                let sty = SpirvScalarTy::from_prim(*p).ok_or_else(|| SpirvError::UnsupportedConstruct {
                    fn_name: f.name.clone(),
                    detail: format!("unsupported scalar param `{}`", param.name),
                })?;
                let align = sty.byte_size();
                push_offset = (push_offset + align - 1) & !(align - 1);
                push_members_meta.push((param.name.clone(), sty, push_offset));
                push_fields.push(PushConstantField {
                    name: param.name.clone(),
                    ty: sty,
                    offset: push_offset,
                });
                push_offset += sty.byte_size();
            }
            other => {
                return Err(SpirvError::UnsupportedConstruct {
                    fn_name: f.name.clone(),
                    detail: format!("unsupported @shader parameter type `{}`", other.display_name()),
                });
            }
        }
    }

    let push_total_bytes = (push_offset + 15) & !15;
    let mut push_struct_members = Vec::with_capacity(push_members_meta.len());
    let mut push_members = BTreeMap::new();
    for (idx, (pname, sty, off)) in push_members_meta.iter().enumerate() {
        let spv_ty = sty.spv_storage_type(&mut m);
        push_struct_members.push((pname.as_str(), spv_ty, *off));
        push_members.insert(pname.clone(), (idx as u32, *sty));
    }
    let (push_var, _) = m.add_push_constant_block("VuroPushParams", &push_struct_members);

    let mut reduce_out_buf = None;
    let mut wg_shared = None;
    let mut wid_var = None;
    let mut lid_idx_var = None;
    let mut sg_size_var = None;
    let mut sg_lid_var = None;

    if let Some((_rop, _src_name, rty)) = &reduce_info {
        let elem_spv_ty = rty.spv_storage_type(&mut m);
        let stride = rty.byte_size();
        let (var_id, _) = m.add_storage_buffer_runtime_array(0, next_binding, elem_spv_ty, stride, false, "reduce_partials");
        bindings.push(SpirvBindingDesc {
            set: 0,
            binding: next_binding,
            name: "reduce_partials".into(),
            kind: "reduce_partials".into(),
            read_only: false,
            array_stride: stride,
        });
        reduce_out_buf = Some(BufferBinding {
            var_id,
            elem_ty: *rty,
            elem_spv_ty,
        });
        let arr_len = m.const_u32(64);
        let arr_ty = m.ty_array(elem_spv_ty, arr_len);
        let wg_var = m.add_global_var(StorageClass::Workgroup, arr_ty, "sg_partials");
        wg_shared = Some((wg_var, *rty, elem_spv_ty));

        let uvec3_ty = m.ty_uvec3();
        let u32_ty = m.ty_u32();
        wid_var = Some(m.add_builtin_input(uvec3_ty, BuiltIn::WorkgroupId, "gl_WorkGroupID"));
        lid_idx_var = Some(m.add_builtin_input(u32_ty, BuiltIn::LocalInvocationIndex, "gl_LocalInvocationIndex"));
        sg_size_var = Some(m.add_builtin_input(u32_ty, BuiltIn::SubgroupSize, "gl_SubgroupSize"));
        sg_lid_var = Some(m.add_builtin_input(u32_ty, BuiltIn::SubgroupLocalInvocationId, "gl_SubgroupInvocationID"));
    }

    let uvec3_ty = m.ty_uvec3();
    let gid_var = m.add_builtin_input(uvec3_ty, BuiltIn::GlobalInvocationId, "gl_GlobalInvocationID");

    let mut ctx = LowerCtx {
        m,
        fn_name: &f.name,
        slice_bufs,
        table_cols,
        push_var: Some(push_var),
        push_members,
        reduce_out_buf,
        wg_shared,
        gid_var,
        wid_var,
        lid_idx_var,
        sg_size_var,
        sg_lid_var,
        locals: BTreeMap::new(),
        parallel_var: None,
    };

    let void_ty = ctx.m.ty_void();
    let mut fb = FunctionBuilder::new(&mut ctx.m, void_ty, &[], &f.name);

    let uvec3_ty = ctx.m.ty_uvec3();
    let u32_ty = ctx.m.ty_u32();
    let bool_ty = ctx.m.ty_bool();
    let gid_vec = fb.load(&mut ctx.m, uvec3_ty, ctx.gid_var);
    let gid_x = fb.composite_extract(&mut ctx.m, u32_ty, gid_vec, 0);

    let zero_u32 = ctx.m.const_u32(0);
    let len_ptr = fb.access_chain(&mut ctx.m, StorageClass::PushConstant, u32_ty, push_var, &[zero_u32]);
    let len_u32 = fb.load(&mut ctx.m, u32_ty, len_ptr);

    if let Some((rop, src_name, rty)) = reduce_info {
        ctx.emit_subgroup_reduce_body(&mut fb, gid_x, len_u32, wg, rop, &src_name, rty)?;
    } else {
        let oob_cond = fb.emit_res(&mut ctx.m, Op::UGreaterThanEqual, bool_ty, &[gid_x, len_u32]);
        let ret_lbl = ctx.m.alloc_id();
        let cont_lbl = ctx.m.alloc_id();
        fb.selection_merge(cont_lbl);
        fb.branch_cond(oob_cond, ret_lbl, cont_lbl);
        fb.begin_block(ret_lbl);
        fb.ret_void();
        fb.begin_block(cont_lbl);

        if let [HirStmt::ForRange { var, var_ty, start, end, inclusive: false, body, .. }] = f.body.as_slice() {
            let starts_at_zero = matches!(start.kind, HirExprKind::IntLit(0) | HirExprKind::UIntLit(0));
            let ends_at_len = matches!(end.kind, HirExprKind::SliceLen { .. } | HirExprKind::TableLen { .. } | HirExprKind::SharedLen { .. });
            if starts_at_zero && ends_at_len {
                let pty = SpirvScalarTy::from_prim(*var_ty).unwrap_or(SpirvScalarTy::U32);
                let idx_val = ctx.convert_u32_to(&mut fb, gid_x, pty);
                ctx.parallel_var = Some((var.clone(), pty, idx_val));
                ctx.lower_stmts(&mut fb, body)?;
                ctx.parallel_var = None;
            } else {
                ctx.lower_stmts(&mut fb, &f.body)?;
            }
        } else {
            ctx.lower_stmts(&mut fb, &f.body)?;
        }
    }

    let ep_fn_id = ctx.m.push_function(fb);
    let iface = ctx.m.global_vars().to_vec();
    ctx.m.entry_point(ExecutionModel::GLCompute, ep_fn_id, &f.name, iface);
    ctx.m.execution_mode(ep_fn_id, ExecutionMode::LocalSize, &[wg, 1, 1]);

    Ok(SpirvArtifact::from_builder(
        f.name.clone(),
        ExecutionModel::GLCompute,
        f.name.clone(),
        [wg, 1, 1],
        uses_subgroups,
        false,
        push_fields,
        push_total_bytes,
        bindings,
        &ctx.m,
        started,
    ))
}

impl<'a> LowerCtx<'a> {
    #[allow(clippy::too_many_arguments)]
    fn emit_subgroup_reduce_body(
        &mut self,
        fb: &mut FunctionBuilder,
        gid_x: u32,
        len_u32: u32,
        wg_size: u32,
        rop: ReduceOp,
        src_name: &str,
        rty: SpirvScalarTy,
    ) -> Result<(), SpirvError> {
        let src_buf = if let Some(b) = self.slice_bufs.get(src_name) {
            (b.var_id, b.elem_spv_ty)
        } else if let Some(rest) = src_name.strip_prefix("__col_") {
            let parts: Vec<&str> = rest.rsplitn(2, '_').collect();
            let col_idx: usize = parts[0].parse().unwrap_or(0);
            let tbl = parts[1].to_string();
            let b = self.table_cols.get(&(tbl, col_idx)).ok_or_else(|| SpirvError::UnsupportedConstruct {
                fn_name: self.fn_name.into(),
                detail: format!("unknown reduce source column `{src_name}`"),
            })?;
            (b.var_id, b.elem_spv_ty)
        } else {
            return Err(SpirvError::UnsupportedConstruct {
                fn_name: self.fn_name.into(),
                detail: format!("unknown reduce source `{src_name}`"),
            });
        };

        let elem_spv = src_buf.1;
        let u32_ty = self.m.ty_u32();
        let bool_ty = self.m.ty_bool();
        let zero_u32 = self.m.const_u32(0);

        let identity = match (rop, rty) {
            (ReduceOp::Sum, SpirvScalarTy::F32) => self.m.const_f32(0.0),
            (ReduceOp::Max, SpirvScalarTy::F32) => self.m.const_f32(-3.402_823_5e38),
            (ReduceOp::Sum, SpirvScalarTy::I32) => self.m.const_i32(0),
            (ReduceOp::Max, SpirvScalarTy::I32) => self.m.const_i32(i32::MIN),
            (ReduceOp::Sum, SpirvScalarTy::U32) => self.m.const_u32(0),
            (ReduceOp::Max, SpirvScalarTy::U32) => self.m.const_u32(0),
            _ => {
                return Err(SpirvError::UnsupportedConstruct {
                    fn_name: self.fn_name.into(),
                    detail: format!("unsupported subgroup reduce scalar type `{}`", rty.name()),
                });
            }
        };

        let val_slot = fb.local_var(&mut self.m, elem_spv, "lane_val");
        fb.store(val_slot, identity);

        let in_bounds = fb.emit_res(&mut self.m, Op::ULessThan, bool_ty, &[gid_x, len_u32]);
        let then_lbl = self.m.alloc_id();
        let merge_lbl = self.m.alloc_id();
        fb.selection_merge(merge_lbl);
        fb.branch_cond(in_bounds, then_lbl, merge_lbl);
        fb.begin_block(then_lbl);
        let elem_ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv, src_buf.0, &[zero_u32, gid_x]);
        let loaded = fb.load(&mut self.m, elem_spv, elem_ptr);
        fb.store(val_slot, loaded);
        fb.branch(merge_lbl);
        fb.begin_block(merge_lbl);

        let lane_val = fb.load(&mut self.m, elem_spv, val_slot);
        let sg_scope = self.m.const_u32(Scope::Subgroup as u32);
        let group_op = match (rop, rty) {
            (ReduceOp::Sum, SpirvScalarTy::F32) => Op::GroupNonUniformFAdd,
            (ReduceOp::Max, SpirvScalarTy::F32) => Op::GroupNonUniformFMax,
            (ReduceOp::Sum, SpirvScalarTy::I32 | SpirvScalarTy::U32) => Op::GroupNonUniformIAdd,
            (ReduceOp::Max, SpirvScalarTy::I32) => Op::GroupNonUniformSMax,
            (ReduceOp::Max, SpirvScalarTy::U32) => Op::GroupNonUniformUMax,
            _ => unreachable!(),
        };
        let sg_res = fb.emit_res(
            &mut self.m,
            group_op,
            elem_spv,
            &[sg_scope, GroupOperation::Reduce as u32, lane_val],
        );

        let (wg_arr_var, _, _) = self.wg_shared.unwrap();
        let lid_idx = fb.load(&mut self.m, u32_ty, self.lid_idx_var.unwrap());
        let sg_size = fb.load(&mut self.m, u32_ty, self.sg_size_var.unwrap());
        let sg_lid = fb.load(&mut self.m, u32_ty, self.sg_lid_var.unwrap());
        let sg_id = fb.emit_res(&mut self.m, Op::UDiv, u32_ty, &[lid_idx, sg_size]);

        let is_sg_leader = fb.emit_res(&mut self.m, Op::IEqual, bool_ty, &[sg_lid, zero_u32]);
        let sg_then = self.m.alloc_id();
        let sg_merge = self.m.alloc_id();
        fb.selection_merge(sg_merge);
        fb.branch_cond(is_sg_leader, sg_then, sg_merge);
        fb.begin_block(sg_then);
        let wg_ptr = fb.access_chain(&mut self.m, StorageClass::Workgroup, elem_spv, wg_arr_var, &[sg_id]);
        fb.store(wg_ptr, sg_res);
        fb.branch(sg_merge);
        fb.begin_block(sg_merge);

        fb.control_barrier(&mut self.m, Scope::Workgroup, Scope::Workgroup, MEM_SEM_ACQUIRE_RELEASE_WORKGROUP);

        let is_wg_leader = fb.emit_res(&mut self.m, Op::IEqual, bool_ty, &[lid_idx, zero_u32]);
        let wg_then = self.m.alloc_id();
        let wg_merge = self.m.alloc_id();
        fb.selection_merge(wg_merge);
        fb.branch_cond(is_wg_leader, wg_then, wg_merge);
        fb.begin_block(wg_then);

        let one_u32 = self.m.const_u32(1);
        let wg_n = self.m.const_u32(wg_size);
        let acc_slot = fb.local_var(&mut self.m, elem_spv, "wg_acc");
        let idx_slot = fb.local_var(&mut self.m, u32_ty, "sg_i");
        fb.store(acc_slot, identity);
        fb.store(idx_slot, zero_u32);

        let num_sg_num = fb.emit_res(&mut self.m, Op::IAdd, u32_ty, &[wg_n, sg_size]);
        let num_sg_sub = fb.emit_res(&mut self.m, Op::ISub, u32_ty, &[num_sg_num, one_u32]);
        let num_sg = fb.emit_res(&mut self.m, Op::UDiv, u32_ty, &[num_sg_sub, sg_size]);

        let loop_hdr = self.m.alloc_id();
        let loop_cond = self.m.alloc_id();
        let loop_body = self.m.alloc_id();
        let loop_cont = self.m.alloc_id();
        let loop_exit = self.m.alloc_id();
        fb.branch(loop_hdr);
        fb.begin_block(loop_hdr);
        fb.loop_merge(loop_exit, loop_cont);
        fb.branch(loop_cond);
        fb.begin_block(loop_cond);
        let cur_i = fb.load(&mut self.m, u32_ty, idx_slot);
        let lcond = fb.emit_res(&mut self.m, Op::ULessThan, bool_ty, &[cur_i, num_sg]);
        fb.branch_cond(lcond, loop_body, loop_exit);

        fb.begin_block(loop_body);
        let part_ptr = fb.access_chain(&mut self.m, StorageClass::Workgroup, elem_spv, wg_arr_var, &[cur_i]);
        let part_val = fb.load(&mut self.m, elem_spv, part_ptr);
        let acc_val = fb.load(&mut self.m, elem_spv, acc_slot);
        let combined = match (rop, rty) {
            (ReduceOp::Sum, SpirvScalarTy::F32) => fb.emit_res(&mut self.m, Op::FAdd, elem_spv, &[acc_val, part_val]),
            (ReduceOp::Max, SpirvScalarTy::F32) => fb.glsl_ext(&mut self.m, elem_spv, GlslStd450::FMax, &[acc_val, part_val]),
            (ReduceOp::Sum, SpirvScalarTy::I32 | SpirvScalarTy::U32) => {
                fb.emit_res(&mut self.m, Op::IAdd, elem_spv, &[acc_val, part_val])
            }
            (ReduceOp::Max, SpirvScalarTy::I32) => fb.glsl_ext(&mut self.m, elem_spv, GlslStd450::SMax, &[acc_val, part_val]),
            (ReduceOp::Max, SpirvScalarTy::U32) => fb.glsl_ext(&mut self.m, elem_spv, GlslStd450::UMax, &[acc_val, part_val]),
            _ => unreachable!(),
        };
        fb.store(acc_slot, combined);
        fb.branch(loop_cont);

        fb.begin_block(loop_cont);
        let next_i = fb.emit_res(&mut self.m, Op::IAdd, u32_ty, &[cur_i, one_u32]);
        fb.store(idx_slot, next_i);
        fb.branch(loop_hdr);

        fb.begin_block(loop_exit);
        let uvec3_ty = self.m.ty_uvec3();
        let wid_vec = fb.load(&mut self.m, uvec3_ty, self.wid_var.unwrap());
        let wid_x = fb.composite_extract(&mut self.m, u32_ty, wid_vec, 0);
        let out_buf = self.reduce_out_buf.as_ref().unwrap();
        let out_ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv, out_buf.var_id, &[zero_u32, wid_x]);
        let final_acc = fb.load(&mut self.m, elem_spv, acc_slot);
        fb.store(out_ptr, final_acc);
        fb.branch(wg_merge);

        fb.begin_block(wg_merge);
        fb.ret_void();
        Ok(())
    }

    fn convert_u32_to(&mut self, fb: &mut FunctionBuilder, u32_val: u32, dst: SpirvScalarTy) -> u32 {
        match dst {
            SpirvScalarTy::U32 => u32_val,
            SpirvScalarTy::I32 => {
                let ty = self.m.ty_i32();
                fb.emit_res(&mut self.m, Op::Bitcast, ty, &[u32_val])
            }
            SpirvScalarTy::U64 => {
                let ty = self.m.ty_u64();
                fb.emit_res(&mut self.m, Op::UConvert, ty, &[u32_val])
            }
            SpirvScalarTy::I64 => {
                let u64_ty = self.m.ty_u64();
                let i64_ty = self.m.ty_i64();
                let u64_v = fb.emit_res(&mut self.m, Op::UConvert, u64_ty, &[u32_val]);
                fb.emit_res(&mut self.m, Op::Bitcast, i64_ty, &[u64_v])
            }
            SpirvScalarTy::F32 => {
                let ty = self.m.ty_f32();
                fb.emit_res(&mut self.m, Op::ConvertUToF, ty, &[u32_val])
            }
            SpirvScalarTy::F64 => {
                let ty = self.m.ty_f64();
                fb.emit_res(&mut self.m, Op::ConvertUToF, ty, &[u32_val])
            }
            SpirvScalarTy::Bool => {
                let z = self.m.const_u32(0);
                let bty = self.m.ty_bool();
                fb.emit_res(&mut self.m, Op::INotEqual, bty, &[u32_val, z])
            }
        }
    }

    fn cast_val(&mut self, fb: &mut FunctionBuilder, val: u32, src: SpirvScalarTy, dst: SpirvScalarTy) -> u32 {
        if src == dst {
            return val;
        }
        let dst_ty = dst.spv_type(&mut self.m);
        match (src, dst) {
            (SpirvScalarTy::Bool, SpirvScalarTy::U32) => {
                let one = self.m.const_u32(1);
                let zero = self.m.const_u32(0);
                fb.emit_res(&mut self.m, Op::Select, dst_ty, &[val, one, zero])
            }
            (SpirvScalarTy::U32, SpirvScalarTy::Bool) => {
                let zero = self.m.const_u32(0);
                fb.emit_res(&mut self.m, Op::INotEqual, dst_ty, &[val, zero])
            }
            (SpirvScalarTy::I32, SpirvScalarTy::U32) | (SpirvScalarTy::U32, SpirvScalarTy::I32)
            | (SpirvScalarTy::I64, SpirvScalarTy::U64) | (SpirvScalarTy::U64, SpirvScalarTy::I64) => {
                fb.emit_res(&mut self.m, Op::Bitcast, dst_ty, &[val])
            }
            (s, d) if s.is_signed() && d.is_float() => fb.emit_res(&mut self.m, Op::ConvertSToF, dst_ty, &[val]),
            (s, d) if s.is_unsigned() && d.is_float() => fb.emit_res(&mut self.m, Op::ConvertUToF, dst_ty, &[val]),
            (s, d) if s.is_float() && d.is_signed() => fb.emit_res(&mut self.m, Op::ConvertFToS, dst_ty, &[val]),
            (s, d) if s.is_float() && d.is_unsigned() => fb.emit_res(&mut self.m, Op::ConvertFToU, dst_ty, &[val]),
            (s, d) if s.is_float() && d.is_float() => fb.emit_res(&mut self.m, Op::FConvert, dst_ty, &[val]),
            (s, d) if s.is_signed() && d.is_signed() => fb.emit_res(&mut self.m, Op::SConvert, dst_ty, &[val]),
            (s, d) if s.is_unsigned() && d.is_unsigned() => fb.emit_res(&mut self.m, Op::UConvert, dst_ty, &[val]),
            (SpirvScalarTy::I32, SpirvScalarTy::U64) => {
                let u32_ty = self.m.ty_u32();
                let u = fb.emit_res(&mut self.m, Op::Bitcast, u32_ty, &[val]);
                fb.emit_res(&mut self.m, Op::UConvert, dst_ty, &[u])
            }
            (SpirvScalarTy::U32, SpirvScalarTy::I64) => {
                let u64_ty = self.m.ty_u64();
                let u = fb.emit_res(&mut self.m, Op::UConvert, u64_ty, &[val]);
                fb.emit_res(&mut self.m, Op::Bitcast, dst_ty, &[u])
            }
            (SpirvScalarTy::I64, SpirvScalarTy::U32) => {
                let u64_ty = self.m.ty_u64();
                let u = fb.emit_res(&mut self.m, Op::Bitcast, u64_ty, &[val]);
                fb.emit_res(&mut self.m, Op::UConvert, dst_ty, &[u])
            }
            (SpirvScalarTy::U64, SpirvScalarTy::I32) => {
                let u32_ty = self.m.ty_u32();
                let u = fb.emit_res(&mut self.m, Op::UConvert, u32_ty, &[val]);
                fb.emit_res(&mut self.m, Op::Bitcast, dst_ty, &[u])
            }
            _ => val,
        }
    }

    fn lower_stmts(&mut self, fb: &mut FunctionBuilder, stmts: &[HirStmt]) -> Result<(), SpirvError> {
        for st in stmts {
            if fb.is_terminated() {
                break;
            }
            self.lower_stmt(fb, st)?;
        }
        Ok(())
    }

    fn lower_stmt(&mut self, fb: &mut FunctionBuilder, st: &HirStmt) -> Result<(), SpirvError> {
        match st {
            HirStmt::Let { name, ty, value, .. } => {
                let (val_id, val_ty) = self.lower_expr(fb, value)?;
                let target_ty = match ty {
                    HirType::Prim(p) => SpirvScalarTy::from_prim(*p).unwrap_or(val_ty),
                    _ => val_ty,
                };
                let coerced = self.cast_val(fb, val_id, val_ty, target_ty);
                let spv_ty = target_ty.spv_type(&mut self.m);
                let ptr = fb.local_var(&mut self.m, spv_ty, name);
                fb.store(ptr, coerced);
                self.locals.insert(name.clone(), LocalSlot { ptr_id: ptr, ty: target_ty });
                Ok(())
            }
            HirStmt::Assign { name, value, .. } => {
                let slot = *self.locals.get(name).ok_or_else(|| SpirvError::UnsupportedConstruct {
                    fn_name: self.fn_name.into(),
                    detail: format!("assign to unknown local `{name}`"),
                })?;
                let (val_id, val_ty) = self.lower_expr(fb, value)?;
                let coerced = self.cast_val(fb, val_id, val_ty, slot.ty);
                fb.store(slot.ptr_id, coerced);
                Ok(())
            }
            HirStmt::IndexSet { target, index, value, .. } => {
                let (buf_var, elem_ty, elem_spv_ty) = {
                    let b = self.slice_bufs.get(target).ok_or_else(|| SpirvError::UnsupportedConstruct {
                        fn_name: self.fn_name.into(),
                        detail: format!("unknown slice target `{target}`"),
                    })?;
                    (b.var_id, b.elem_ty, b.elem_spv_ty)
                };
                let (idx_id, idx_ty) = self.lower_expr(fb, index)?;
                let idx_u32 = self.cast_val(fb, idx_id, idx_ty, SpirvScalarTy::U32);
                let (val_id, val_ty) = self.lower_expr(fb, value)?;
                let mut coerced = self.cast_val(fb, val_id, val_ty, elem_ty);
                if elem_ty == SpirvScalarTy::Bool {
                    coerced = self.cast_val(fb, coerced, SpirvScalarTy::Bool, SpirvScalarTy::U32);
                }
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv_ty, buf_var, &[zero, idx_u32]);
                fb.store(ptr, coerced);
                Ok(())
            }
            HirStmt::TableColSet { table, col_index, index, value, .. } => {
                let (buf_var, elem_ty, elem_spv_ty) = {
                    let b = self
                        .table_cols
                        .get(&(table.clone(), *col_index))
                        .ok_or_else(|| SpirvError::UnsupportedConstruct {
                            fn_name: self.fn_name.into(),
                            detail: format!("unknown table column `{table}[{col_index}]`"),
                        })?;
                    (b.var_id, b.elem_ty, b.elem_spv_ty)
                };
                let (idx_id, idx_ty) = self.lower_expr(fb, index)?;
                let idx_u32 = self.cast_val(fb, idx_id, idx_ty, SpirvScalarTy::U32);
                let (val_id, val_ty) = self.lower_expr(fb, value)?;
                let mut coerced = self.cast_val(fb, val_id, val_ty, elem_ty);
                if elem_ty == SpirvScalarTy::Bool {
                    coerced = self.cast_val(fb, coerced, SpirvScalarTy::Bool, SpirvScalarTy::U32);
                }
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv_ty, buf_var, &[zero, idx_u32]);
                fb.store(ptr, coerced);
                Ok(())
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                let (cond_id, cond_ty) = self.lower_expr(fb, cond)?;
                let cond_b = self.cast_val(fb, cond_id, cond_ty, SpirvScalarTy::Bool);
                let then_lbl = self.m.alloc_id();
                let merge_lbl = self.m.alloc_id();
                if else_body.is_empty() {
                    fb.selection_merge(merge_lbl);
                    fb.branch_cond(cond_b, then_lbl, merge_lbl);
                    fb.begin_block(then_lbl);
                    self.lower_stmts(fb, then_body)?;
                    fb.branch_if_unterminated(merge_lbl);
                    fb.begin_block(merge_lbl);
                } else {
                    let else_lbl = self.m.alloc_id();
                    fb.selection_merge(merge_lbl);
                    fb.branch_cond(cond_b, then_lbl, else_lbl);
                    fb.begin_block(then_lbl);
                    self.lower_stmts(fb, then_body)?;
                    fb.branch_if_unterminated(merge_lbl);
                    fb.begin_block(else_lbl);
                    self.lower_stmts(fb, else_body)?;
                    fb.branch_if_unterminated(merge_lbl);
                    fb.begin_block(merge_lbl);
                }
                Ok(())
            }
            HirStmt::ForRange { var, var_ty, start, end, inclusive, body, .. } => {
                let ity = SpirvScalarTy::from_prim(*var_ty).unwrap_or(SpirvScalarTy::I32);
                let (s_id, s_ty) = self.lower_expr(fb, start)?;
                let s_val = self.cast_val(fb, s_id, s_ty, ity);
                let (e_id, e_ty) = self.lower_expr(fb, end)?;
                let e_val = self.cast_val(fb, e_id, e_ty, ity);

                let spv_ity = ity.spv_type(&mut self.m);
                let var_ptr = fb.local_var(&mut self.m, spv_ity, var);
                fb.store(var_ptr, s_val);
                let prev = self.locals.insert(var.clone(), LocalSlot { ptr_id: var_ptr, ty: ity });

                let hdr_lbl = self.m.alloc_id();
                let cond_lbl = self.m.alloc_id();
                let body_lbl = self.m.alloc_id();
                let cont_lbl = self.m.alloc_id();
                let exit_lbl = self.m.alloc_id();
                let bool_ty = self.m.ty_bool();

                fb.branch(hdr_lbl);
                fb.begin_block(hdr_lbl);
                fb.loop_merge(exit_lbl, cont_lbl);
                fb.branch(cond_lbl);
                fb.begin_block(cond_lbl);
                let cur = fb.load(&mut self.m, spv_ity, var_ptr);
                let cmp_op = match (ity.is_signed(), *inclusive) {
                    (true, false) => Op::SLessThan,
                    (true, true) => Op::SLessThanEqual,
                    (false, false) => Op::ULessThan,
                    (false, true) => Op::ULessThanEqual,
                };
                let cond = fb.emit_res(&mut self.m, cmp_op, bool_ty, &[cur, e_val]);
                fb.branch_cond(cond, body_lbl, exit_lbl);

                fb.begin_block(body_lbl);
                self.lower_stmts(fb, body)?;
                fb.branch_if_unterminated(cont_lbl);

                fb.begin_block(cont_lbl);
                let cur2 = fb.load(&mut self.m, spv_ity, var_ptr);
                let one = match ity {
                    SpirvScalarTy::I32 => self.m.const_i32(1),
                    SpirvScalarTy::U32 => self.m.const_u32(1),
                    SpirvScalarTy::I64 => self.m.const_i64(1),
                    SpirvScalarTy::U64 => self.m.const_u64(1),
                    _ => self.m.const_i32(1),
                };
                let next = fb.emit_res(&mut self.m, Op::IAdd, spv_ity, &[cur2, one]);
                fb.store(var_ptr, next);
                fb.branch(hdr_lbl);

                fb.begin_block(exit_lbl);
                if let Some(p) = prev {
                    self.locals.insert(var.clone(), p);
                } else {
                    self.locals.remove(var);
                }
                Ok(())
            }
            HirStmt::While { cond, body, .. } => {
                let hdr_lbl = self.m.alloc_id();
                let cond_lbl = self.m.alloc_id();
                let body_lbl = self.m.alloc_id();
                let cont_lbl = self.m.alloc_id();
                let exit_lbl = self.m.alloc_id();

                fb.branch(hdr_lbl);
                fb.begin_block(hdr_lbl);
                fb.loop_merge(exit_lbl, cont_lbl);
                fb.branch(cond_lbl);
                fb.begin_block(cond_lbl);
                let (c_id, c_ty) = self.lower_expr(fb, cond)?;
                let c_b = self.cast_val(fb, c_id, c_ty, SpirvScalarTy::Bool);
                fb.branch_cond(c_b, body_lbl, exit_lbl);

                fb.begin_block(body_lbl);
                self.lower_stmts(fb, body)?;
                fb.branch_if_unterminated(cont_lbl);

                fb.begin_block(cont_lbl);
                fb.branch(hdr_lbl);

                fb.begin_block(exit_lbl);
                Ok(())
            }
            HirStmt::Return { value: None, .. } => {
                fb.ret_void();
                Ok(())
            }
            HirStmt::Return { value: Some(v), .. } => {
                let _ = self.lower_expr(fb, v)?;
                fb.ret_void();
                Ok(())
            }
            HirStmt::ExprStmt { expr, .. } => {
                let _ = self.lower_expr(fb, expr)?;
                Ok(())
            }
            HirStmt::Lease { body, .. } => self.lower_stmts(fb, body),
            HirStmt::Pre { .. } => Ok(()),
            other => Err(SpirvError::UnsupportedConstruct {
                fn_name: self.fn_name.into(),
                detail: format!("unsupported statement in SPIR-V compute lowering: {:?}", other),
            }),
        }
    }

    fn lower_expr(&mut self, fb: &mut FunctionBuilder, expr: &HirExpr) -> Result<(u32, SpirvScalarTy), SpirvError> {
        let expected_ty = match &expr.ty {
            HirType::Prim(p) => SpirvScalarTy::from_prim(*p),
            _ => None,
        };
        match &expr.kind {
            HirExprKind::IntLit(v) => match expected_ty {
                Some(SpirvScalarTy::I64) => Ok((self.m.const_i64(*v), SpirvScalarTy::I64)),
                Some(SpirvScalarTy::U32) => Ok((self.m.const_u32(*v as u32), SpirvScalarTy::U32)),
                Some(SpirvScalarTy::U64) => Ok((self.m.const_u64(*v as u64), SpirvScalarTy::U64)),
                Some(SpirvScalarTy::F32) => Ok((self.m.const_f32(*v as f32), SpirvScalarTy::F32)),
                _ => Ok((self.m.const_i32(*v as i32), SpirvScalarTy::I32)),
            },
            HirExprKind::UIntLit(v) => match expected_ty {
                Some(SpirvScalarTy::U64) => Ok((self.m.const_u64(*v), SpirvScalarTy::U64)),
                Some(SpirvScalarTy::I32) => Ok((self.m.const_i32(*v as i32), SpirvScalarTy::I32)),
                Some(SpirvScalarTy::I64) => Ok((self.m.const_i64(*v as i64), SpirvScalarTy::I64)),
                _ => Ok((self.m.const_u32(*v as u32), SpirvScalarTy::U32)),
            },
            HirExprKind::FloatLit(v) => match expected_ty {
                Some(SpirvScalarTy::F64) => Ok((self.m.const_f64(*v), SpirvScalarTy::F64)),
                _ => Ok((self.m.const_f32(*v as f32), SpirvScalarTy::F32)),
            },
            HirExprKind::BoolLit(v) => Ok((self.m.const_bool(*v), SpirvScalarTy::Bool)),
            HirExprKind::VoidLit => Ok((self.m.const_u32(0), SpirvScalarTy::U32)),
            HirExprKind::Var(name) => {
                if let Some((ref pv, pty, pid)) = self.parallel_var {
                    if pv == name {
                        return Ok((pid, pty));
                    }
                }
                if let Some(&slot) = self.locals.get(name) {
                    let spv_ty = slot.ty.spv_type(&mut self.m);
                    let val = fb.load(&mut self.m, spv_ty, slot.ptr_id);
                    return Ok((val, slot.ty));
                }
                if let Some(&(midx, sty)) = self.push_members.get(name) {
                    let pvar = self.push_var.unwrap();
                    let idx_c = self.m.const_u32(midx);
                    let stor_ty = sty.spv_storage_type(&mut self.m);
                    let ptr = fb.access_chain(&mut self.m, StorageClass::PushConstant, stor_ty, pvar, &[idx_c]);
                    let raw = fb.load(&mut self.m, stor_ty, ptr);
                    let val = if sty == SpirvScalarTy::Bool {
                        self.cast_val(fb, raw, SpirvScalarTy::U32, SpirvScalarTy::Bool)
                    } else {
                        raw
                    };
                    return Ok((val, sty));
                }
                Err(SpirvError::UnsupportedConstruct {
                    fn_name: self.fn_name.into(),
                    detail: format!("unbound variable `{name}`"),
                })
            }
            HirExprKind::Unary { op, expr: inner } => {
                let (v, ty) = self.lower_expr(fb, inner)?;
                let spv_ty = ty.spv_type(&mut self.m);
                let res = match op {
                    UnaryOp::Neg if ty.is_float() => fb.emit_res(&mut self.m, Op::FNegate, spv_ty, &[v]),
                    UnaryOp::Neg => fb.emit_res(&mut self.m, Op::SNegate, spv_ty, &[v]),
                    UnaryOp::Not => {
                        let b = self.cast_val(fb, v, ty, SpirvScalarTy::Bool);
                        let bty = self.m.ty_bool();
                        return Ok((fb.emit_res(&mut self.m, Op::LogicalNot, bty, &[b]), SpirvScalarTy::Bool));
                    }
                    UnaryOp::BitNot => fb.emit_res(&mut self.m, Op::Not, spv_ty, &[v]),
                };
                Ok((res, ty))
            }
            HirExprKind::Binary { op, lhs, rhs } => {
                let (lv, lty) = self.lower_expr(fb, lhs)?;
                let (rv_raw, rty) = self.lower_expr(fb, rhs)?;
                let rv = self.cast_val(fb, rv_raw, rty, lty);
                let spv_ty = lty.spv_type(&mut self.m);
                let bool_ty = self.m.ty_bool();

                let (spv_op, out_ty, out_spv) = match op {
                    BinOp::Add if lty.is_float() => (Op::FAdd, lty, spv_ty),
                    BinOp::Add => (Op::IAdd, lty, spv_ty),
                    BinOp::Sub if lty.is_float() => (Op::FSub, lty, spv_ty),
                    BinOp::Sub => (Op::ISub, lty, spv_ty),
                    BinOp::Mul if lty.is_float() => (Op::FMul, lty, spv_ty),
                    BinOp::Mul => (Op::IMul, lty, spv_ty),
                    BinOp::Div if lty.is_float() => (Op::FDiv, lty, spv_ty),
                    BinOp::Div if lty.is_signed() => (Op::SDiv, lty, spv_ty),
                    BinOp::Div => (Op::UDiv, lty, spv_ty),
                    BinOp::Rem if lty.is_float() => (Op::FRem, lty, spv_ty),
                    BinOp::Rem if lty.is_signed() => (Op::SRem, lty, spv_ty),
                    BinOp::Rem => (Op::UMod, lty, spv_ty),
                    BinOp::BitAnd => (Op::BitwiseAnd, lty, spv_ty),
                    BinOp::BitOr => (Op::BitwiseOr, lty, spv_ty),
                    BinOp::BitXor => (Op::BitwiseXor, lty, spv_ty),
                    BinOp::Shl => (Op::ShiftLeftLogical, lty, spv_ty),
                    BinOp::Shr if lty.is_signed() => (Op::ShiftRightArithmetic, lty, spv_ty),
                    BinOp::Shr => (Op::ShiftRightLogical, lty, spv_ty),
                    BinOp::Eq if lty.is_float() => (Op::FOrdEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Eq if lty == SpirvScalarTy::Bool => (Op::LogicalEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Eq => (Op::IEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Ne if lty.is_float() => (Op::FOrdNotEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Ne if lty == SpirvScalarTy::Bool => (Op::LogicalNotEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Ne => (Op::INotEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Lt if lty.is_float() => (Op::FOrdLessThan, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Lt if lty.is_signed() => (Op::SLessThan, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Lt => (Op::ULessThan, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Le if lty.is_float() => (Op::FOrdLessThanEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Le if lty.is_signed() => (Op::SLessThanEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Le => (Op::ULessThanEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Gt if lty.is_float() => (Op::FOrdGreaterThan, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Gt if lty.is_signed() => (Op::SGreaterThan, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Gt => (Op::UGreaterThan, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Ge if lty.is_float() => (Op::FOrdGreaterThanEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Ge if lty.is_signed() => (Op::SGreaterThanEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::Ge => (Op::UGreaterThanEqual, SpirvScalarTy::Bool, bool_ty),
                    BinOp::And => {
                        let lb = self.cast_val(fb, lv, lty, SpirvScalarTy::Bool);
                        let rb = self.cast_val(fb, rv, lty, SpirvScalarTy::Bool);
                        let res = fb.emit_res(&mut self.m, Op::LogicalAnd, bool_ty, &[lb, rb]);
                        return Ok((res, SpirvScalarTy::Bool));
                    }
                    BinOp::Or => {
                        let lb = self.cast_val(fb, lv, lty, SpirvScalarTy::Bool);
                        let rb = self.cast_val(fb, rv, lty, SpirvScalarTy::Bool);
                        let res = fb.emit_res(&mut self.m, Op::LogicalOr, bool_ty, &[lb, rb]);
                        return Ok((res, SpirvScalarTy::Bool));
                    }
                };
                let res = fb.emit_res(&mut self.m, spv_op, out_spv, &[lv, rv]);
                Ok((res, out_ty))
            }
            HirExprKind::Cast { expr: inner, to } => {
                let (v, src) = self.lower_expr(fb, inner)?;
                let dst = SpirvScalarTy::from_prim(*to).unwrap_or(src);
                let out = self.cast_val(fb, v, src, dst);
                Ok((out, dst))
            }
            HirExprKind::Intrinsic { op, args } => self.lower_intrinsic(fb, *op, args),
            HirExprKind::SliceGet { slice, index } => {
                let HirExprKind::Var(sname) = &slice.kind else {
                    return Err(SpirvError::UnsupportedConstruct {
                        fn_name: self.fn_name.into(),
                        detail: "slice expression must be a parameter identifier".into(),
                    });
                };
                let (var_id, elem_ty, elem_spv_ty) = {
                    let b = self.slice_bufs.get(sname).ok_or_else(|| SpirvError::UnsupportedConstruct {
                        fn_name: self.fn_name.into(),
                        detail: format!("unknown slice `{sname}`"),
                    })?;
                    (b.var_id, b.elem_ty, b.elem_spv_ty)
                };
                let (idx_id, idx_ty) = self.lower_expr(fb, index)?;
                let idx_u32 = self.cast_val(fb, idx_id, idx_ty, SpirvScalarTy::U32);
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv_ty, var_id, &[zero, idx_u32]);
                let raw = fb.load(&mut self.m, elem_spv_ty, ptr);
                let out = if elem_ty == SpirvScalarTy::Bool {
                    self.cast_val(fb, raw, SpirvScalarTy::U32, SpirvScalarTy::Bool)
                } else {
                    raw
                };
                Ok((out, elem_ty))
            }
            HirExprKind::TableColGet { table, col_index, index, .. } => {
                let (var_id, elem_ty, elem_spv_ty) = {
                    let b = self
                        .table_cols
                        .get(&(table.clone(), *col_index))
                        .ok_or_else(|| SpirvError::UnsupportedConstruct {
                            fn_name: self.fn_name.into(),
                            detail: format!("unknown table column `{table}[{col_index}]`"),
                        })?;
                    (b.var_id, b.elem_ty, b.elem_spv_ty)
                };
                let (idx_id, idx_ty) = self.lower_expr(fb, index)?;
                let idx_u32 = self.cast_val(fb, idx_id, idx_ty, SpirvScalarTy::U32);
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv_ty, var_id, &[zero, idx_u32]);
                let raw = fb.load(&mut self.m, elem_spv_ty, ptr);
                let out = if elem_ty == SpirvScalarTy::Bool {
                    self.cast_val(fb, raw, SpirvScalarTy::U32, SpirvScalarTy::Bool)
                } else {
                    raw
                };
                Ok((out, elem_ty))
            }
            HirExprKind::SliceLen { .. } | HirExprKind::TableLen { .. } | HirExprKind::SharedLen { .. } => {
                let pvar = self.push_var.unwrap();
                let u32_ty = self.m.ty_u32();
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::PushConstant, u32_ty, pvar, &[zero]);
                let raw = fb.load(&mut self.m, u32_ty, ptr);
                let dst = expected_ty.unwrap_or(SpirvScalarTy::U32);
                let val = self.cast_val(fb, raw, SpirvScalarTy::U32, dst);
                Ok((val, dst))
            }
            HirExprKind::SharedAtomicLoad { target, index } => {
                let (var_id, elem_ty, elem_spv_ty) = {
                    let b = self.slice_bufs.get(target).ok_or_else(|| SpirvError::UnsupportedConstruct {
                        fn_name: self.fn_name.into(),
                        detail: format!("unknown shared slice `{target}`"),
                    })?;
                    (b.var_id, b.elem_ty, b.elem_spv_ty)
                };
                let (idx_id, idx_ty) = self.lower_expr(fb, index)?;
                let idx_u32 = self.cast_val(fb, idx_id, idx_ty, SpirvScalarTy::U32);
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv_ty, var_id, &[zero, idx_u32]);
                let scope = self.m.const_u32(Scope::Device as u32);
                let sem = self.m.const_u32(MEM_SEM_RELAXED);
                let res = fb.emit_res(&mut self.m, Op::AtomicLoad, elem_spv_ty, &[ptr, scope, sem]);
                Ok((res, elem_ty))
            }
            HirExprKind::SharedAtomicAdd { target, index, value } => {
                let (var_id, elem_ty, elem_spv_ty) = {
                    let b = self.slice_bufs.get(target).ok_or_else(|| SpirvError::UnsupportedConstruct {
                        fn_name: self.fn_name.into(),
                        detail: format!("unknown shared slice `{target}`"),
                    })?;
                    (b.var_id, b.elem_ty, b.elem_spv_ty)
                };
                let (idx_id, idx_ty) = self.lower_expr(fb, index)?;
                let idx_u32 = self.cast_val(fb, idx_id, idx_ty, SpirvScalarTy::U32);
                let (val_id, val_ty) = self.lower_expr(fb, value)?;
                let val = self.cast_val(fb, val_id, val_ty, elem_ty);
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv_ty, var_id, &[zero, idx_u32]);
                let scope = self.m.const_u32(Scope::Device as u32);
                let sem = self.m.const_u32(MEM_SEM_RELAXED);
                let res = fb.emit_res(&mut self.m, Op::AtomicIAdd, elem_spv_ty, &[ptr, scope, sem, val]);
                Ok((res, elem_ty))
            }
            HirExprKind::SharedAtomicStore { target, index, value } => {
                let (var_id, elem_ty, elem_spv_ty) = {
                    let b = self.slice_bufs.get(target).ok_or_else(|| SpirvError::UnsupportedConstruct {
                        fn_name: self.fn_name.into(),
                        detail: format!("unknown shared slice `{target}`"),
                    })?;
                    (b.var_id, b.elem_ty, b.elem_spv_ty)
                };
                let (idx_id, idx_ty) = self.lower_expr(fb, index)?;
                let idx_u32 = self.cast_val(fb, idx_id, idx_ty, SpirvScalarTy::U32);
                let (val_id, val_ty) = self.lower_expr(fb, value)?;
                let val = self.cast_val(fb, val_id, val_ty, elem_ty);
                let zero = self.m.const_u32(0);
                let ptr = fb.access_chain(&mut self.m, StorageClass::StorageBuffer, elem_spv_ty, var_id, &[zero, idx_u32]);
                let scope = self.m.const_u32(Scope::Device as u32);
                let sem = self.m.const_u32(MEM_SEM_RELAXED);
                fb.emit(Op::AtomicStore, &[ptr, scope, sem, val]);
                Ok((self.m.const_u32(0), SpirvScalarTy::U32))
            }
            HirExprKind::IfExpr { cond, then_expr, else_expr } => {
                let (c_id, c_ty) = self.lower_expr(fb, cond)?;
                let c_b = self.cast_val(fb, c_id, c_ty, SpirvScalarTy::Bool);
                let (t_id, t_ty) = self.lower_expr(fb, then_expr)?;
                let (e_id, e_ty) = self.lower_expr(fb, else_expr)?;
                let e_cast = self.cast_val(fb, e_id, e_ty, t_ty);
                let spv_ty = t_ty.spv_type(&mut self.m);
                let res = fb.emit_res(&mut self.m, Op::Select, spv_ty, &[c_b, t_id, e_cast]);
                Ok((res, t_ty))
            }
            HirExprKind::BlockExpr { stmts, tail } => {
                self.lower_stmts(fb, stmts)?;
                if let Some(t) = tail {
                    self.lower_expr(fb, t)
                } else {
                    Ok((self.m.const_u32(0), SpirvScalarTy::U32))
                }
            }
            other => Err(SpirvError::UnsupportedConstruct {
                fn_name: self.fn_name.into(),
                detail: format!("unsupported expression in SPIR-V compute lowering: {:?}", other),
            }),
        }
    }

    fn lower_intrinsic(&mut self, fb: &mut FunctionBuilder, op: MathOp, args: &[HirExpr]) -> Result<(u32, SpirvScalarTy), SpirvError> {
        let mut lowered = Vec::with_capacity(args.len());
        for a in args {
            lowered.push(self.lower_expr(fb, a)?);
        }
        if op == MathOp::PackRgba8 {
            if lowered.len() != 4 {
                return Err(SpirvError::UnsupportedConstruct {
                    fn_name: self.fn_name.into(),
                    detail: "pack_rgba8 requires 4 f32 arguments".into(),
                });
            }
            let mut comps = [0u32; 4];
            for (i, &(v, ty)) in lowered.iter().enumerate() {
                comps[i] = self.cast_val(fb, v, ty, SpirvScalarTy::F32);
            }
            let vec4_ty = self.m.ty_vec4_f32();
            let u32_ty = self.m.ty_u32();
            let v4 = fb.composite_construct(&mut self.m, vec4_ty, &comps);
            let packed = fb.glsl_ext(&mut self.m, u32_ty, GlslStd450::PackUnorm4x8, &[v4]);
            return Ok((packed, SpirvScalarTy::U32));
        }
        let primary_ty = lowered[0].1;
        let spv_ty = primary_ty.spv_type(&mut self.m);
        let mut vals = Vec::with_capacity(lowered.len());
        for &(v, ty) in &lowered {
            vals.push(self.cast_val(fb, v, ty, primary_ty));
        }
        let ext_op = match op {
            MathOp::Sqrt => GlslStd450::Sqrt,
            MathOp::Abs if primary_ty.is_float() => GlslStd450::FAbs,
            MathOp::Abs => GlslStd450::SAbs,
            MathOp::Min if primary_ty.is_float() => GlslStd450::FMin,
            MathOp::Min if primary_ty.is_signed() => GlslStd450::SMin,
            MathOp::Min => GlslStd450::UMin,
            MathOp::Max if primary_ty.is_float() => GlslStd450::FMax,
            MathOp::Max if primary_ty.is_signed() => GlslStd450::SMax,
            MathOp::Max => GlslStd450::UMax,
            MathOp::Floor => GlslStd450::Floor,
            MathOp::Ceil => GlslStd450::Ceil,
            MathOp::Clamp if primary_ty.is_float() => GlslStd450::FClamp,
            MathOp::Clamp if primary_ty.is_signed() => GlslStd450::SClamp,
            MathOp::Clamp => GlslStd450::UClamp,
            MathOp::Sin | MathOp::FastSin => GlslStd450::Sin,
            MathOp::Cos | MathOp::FastCos => GlslStd450::Cos,
            MathOp::Atan2 => GlslStd450::Atan2,
            MathOp::Exp => GlslStd450::Exp,
            MathOp::Fract => GlslStd450::Fract,
            MathOp::Mix => GlslStd450::FMix,
            MathOp::Smoothstep => GlslStd450::SmoothStep,
            MathOp::PackRgba8 => unreachable!(),
        };
        let res = fb.glsl_ext(&mut self.m, spv_ty, ext_op, &vals);
        Ok((res, primary_ty))
    }
}
