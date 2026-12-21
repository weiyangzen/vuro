// SPDX-License-Identifier: Apache-2.0
//! Direct zero-dependency SPIR-V 1.6 binary module encoder, type/constant interner,
//! structured CFG builder, and Vulkan 1.3 section serializer.

use std::collections::{BTreeMap, BTreeSet};

pub const SPIRV_MAGIC: u32 = 0x0723_0203;
pub const SPIRV_VERSION_1_6: u32 = 0x0001_0600;
pub const SPIRV_GENERATOR_VURO: u32 = 0x0000_0000;
pub const SPIRV_SCHEMA: u32 = 0;

/// Core SPIR-V 1.6 instruction opcodes.
#[allow(dead_code)]
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Nop = 0,
    Undef = 1,
    Source = 3,
    Name = 5,
    MemberName = 6,
    String = 7,
    Extension = 10,
    ExtInstImport = 11,
    ExtInst = 12,
    MemoryModel = 14,
    EntryPoint = 15,
    ExecutionMode = 16,
    Capability = 17,
    TypeVoid = 19,
    TypeBool = 20,
    TypeInt = 21,
    TypeFloat = 22,
    TypeVector = 23,
    TypeMatrix = 24,
    TypeImage = 25,
    TypeSampler = 26,
    TypeSampledImage = 27,
    TypeArray = 28,
    TypeRuntimeArray = 29,
    TypeStruct = 30,
    TypePointer = 32,
    TypeFunction = 33,
    ConstantTrue = 41,
    ConstantFalse = 42,
    Constant = 43,
    ConstantComposite = 44,
    ConstantNull = 46,
    Function = 54,
    FunctionParameter = 55,
    FunctionEnd = 56,
    FunctionCall = 57,
    Variable = 59,
    Load = 61,
    Store = 62,
    AccessChain = 65,
    Decorate = 71,
    MemberDecorate = 72,
    VectorShuffle = 79,
    CompositeConstruct = 80,
    CompositeExtract = 81,
    ImageSampleImplicitLod = 87,
    ImageSampleExplicitLod = 88,
    ConvertFToU = 109,
    ConvertFToS = 110,
    ConvertSToF = 111,
    ConvertUToF = 112,
    UConvert = 113,
    SConvert = 114,
    FConvert = 115,
    Bitcast = 124,
    SNegate = 126,
    FNegate = 127,
    IAdd = 128,
    FAdd = 129,
    ISub = 130,
    FSub = 131,
    IMul = 132,
    FMul = 133,
    UDiv = 134,
    SDiv = 135,
    FDiv = 136,
    UMod = 137,
    SRem = 138,
    FRem = 140,
    VectorTimesScalar = 142,
    Dot = 148,
    LogicalEqual = 164,
    LogicalNotEqual = 165,
    LogicalOr = 166,
    LogicalAnd = 167,
    LogicalNot = 168,
    Select = 169,
    IEqual = 170,
    INotEqual = 171,
    UGreaterThan = 172,
    SGreaterThan = 173,
    UGreaterThanEqual = 174,
    SGreaterThanEqual = 175,
    ULessThan = 176,
    SLessThan = 177,
    ULessThanEqual = 178,
    SLessThanEqual = 179,
    FOrdEqual = 180,
    FOrdNotEqual = 182,
    FOrdLessThan = 184,
    FOrdGreaterThan = 186,
    FOrdLessThanEqual = 188,
    FOrdGreaterThanEqual = 190,
    ShiftRightLogical = 194,
    ShiftRightArithmetic = 195,
    ShiftLeftLogical = 196,
    BitwiseOr = 197,
    BitwiseXor = 198,
    BitwiseAnd = 199,
    Not = 200,
    ControlBarrier = 224,
    AtomicLoad = 227,
    AtomicStore = 228,
    AtomicIAdd = 234,
    Phi = 245,
    LoopMerge = 246,
    SelectionMerge = 247,
    Label = 248,
    Branch = 249,
    BranchConditional = 250,
    Return = 253,
    ReturnValue = 254,
    Unreachable = 255,
    GroupNonUniformIAdd = 349,
    GroupNonUniformFAdd = 350,
    GroupNonUniformSMin = 353,
    GroupNonUniformUMin = 354,
    GroupNonUniformFMin = 355,
    GroupNonUniformSMax = 356,
    GroupNonUniformUMax = 357,
    GroupNonUniformFMax = 358,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    Shader = 1,
    Float64 = 10,
    Int64 = 11,
    GroupNonUniform = 61,
    GroupNonUniformVote = 62,
    GroupNonUniformArithmetic = 63,
    GroupNonUniformBallot = 64,
    GroupNonUniformShuffle = 65,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExecutionModel {
    Vertex = 0,
    Fragment = 4,
    GLCompute = 5,
}

impl ExecutionModel {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Vertex => "Vertex",
            Self::Fragment => "Fragment",
            Self::GLCompute => "GLCompute",
        }
    }
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExecutionMode {
    OriginUpperLeft = 7,
    LocalSize = 17,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StorageClass {
    UniformConstant = 0,
    Input = 1,
    Uniform = 2,
    Output = 3,
    Workgroup = 4,
    Private = 6,
    Function = 7,
    PushConstant = 9,
    StorageBuffer = 12,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Decoration {
    Block = 2,
    ArrayStride = 6,
    BuiltIn = 11,
    NoPerspective = 13,
    Flat = 14,
    NonWritable = 24,
    Coherent = 25,
    Location = 30,
    Binding = 33,
    DescriptorSet = 34,
    Offset = 35,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltIn {
    Position = 0,
    WorkgroupId = 26,
    LocalInvocationId = 27,
    GlobalInvocationId = 28,
    LocalInvocationIndex = 29,
    SubgroupSize = 36,
    SubgroupLocalInvocationId = 41,
    VertexIndex = 42,
    InstanceIndex = 43,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Dim {
    Dim2D = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ImageFormat {
    Unknown = 0,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Device = 1,
    Workgroup = 2,
    Subgroup = 3,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupOperation {
    Reduce = 0,
    InclusiveScan = 1,
    ExclusiveScan = 2,
}

#[allow(dead_code)]
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlslStd450 {
    Round = 1,
    FAbs = 4,
    SAbs = 5,
    Floor = 8,
    Ceil = 9,
    Fract = 10,
    Sin = 13,
    Cos = 14,
    Atan2 = 25,
    Exp = 27,
    Sqrt = 31,
    FMin = 37,
    UMin = 38,
    SMin = 39,
    FMax = 40,
    UMax = 41,
    SMax = 42,
    FClamp = 43,
    UClamp = 44,
    SClamp = 45,
    FMix = 46,
    Step = 48,
    SmoothStep = 49,
    PackUnorm4x8 = 55,
    Length = 66,
    Distance = 67,
}

pub const MEM_SEM_RELAXED: u32 = 0x0000;
pub const MEM_SEM_ACQUIRE_RELEASE_WORKGROUP: u32 = 0x0008 | 0x0100;

/// Encode a single SPIR-V instruction word stream: `(word_count << 16) | opcode`, followed by operands.
pub fn encode_inst(op: Op, operands: &[u32]) -> Vec<u32> {
    let wc = (1 + operands.len()) as u32;
    let mut out = Vec::with_capacity(wc as usize);
    out.push((wc << 16) | (op as u32));
    out.extend_from_slice(operands);
    out
}

/// Encode a UTF-8 string as NUL-terminated little-endian SPIR-V literal words.
pub fn encode_literal_str(s: &str) -> Vec<u32> {
    let bytes = s.as_bytes();
    let total = bytes.len() + 1;
    let words = total.div_ceil(4);
    let mut out = vec![0u32; words];
    for (i, &b) in bytes.iter().enumerate() {
        out[i / 4] |= (b as u32) << ((i % 4) * 8);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum TypeKey {
    Void,
    Bool,
    Int(u32, u32),
    Float(u32),
    Vector(u32, u32),
    Image(u32, Dim, u32, u32, u32, u32, ImageFormat),
    SampledImage(u32),
    Array(u32, u32),
    Pointer(StorageClass, u32),
    Function(u32, Vec<u32>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum ConstKey {
    Bool(bool),
    Scalar32(u32, u32),
    Scalar64(u32, u32, u32),
    Composite(u32, Vec<u32>),
    Null(u32),
}

#[derive(Debug, Clone)]
pub struct EntryPointDecl {
    pub model: ExecutionModel,
    pub fn_id: u32,
    pub name: String,
    pub interface: Vec<u32>,
}

/// Pure-Rust SPIR-V 1.6 module builder guaranteeing exact section order and deduplicated types/constants.
#[derive(Debug, Clone)]
pub struct SpvModuleBuilder {
    next_id: u32,
    capabilities: BTreeSet<Capability>,
    extensions: Vec<String>,
    glsl_ext_id: Option<u32>,
    entry_points: Vec<EntryPointDecl>,
    exec_modes: Vec<Vec<u32>>,
    debug_insts: Vec<Vec<u32>>,
    annotations: Vec<Vec<u32>>,
    types_consts_globals: Vec<Vec<u32>>,
    functions: Vec<Vec<u32>>,
    type_cache: BTreeMap<TypeKey, u32>,
    const_cache: BTreeMap<ConstKey, u32>,
    /// Tracks all non-Function global variables for automatic SPIR-V 1.4+ entry-point interface lists.
    global_vars: Vec<u32>,
}

impl Default for SpvModuleBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl SpvModuleBuilder {
    pub fn new() -> Self {
        let mut b = Self {
            next_id: 1,
            capabilities: BTreeSet::new(),
            extensions: Vec::new(),
            glsl_ext_id: None,
            entry_points: Vec::new(),
            exec_modes: Vec::new(),
            debug_insts: Vec::new(),
            annotations: Vec::new(),
            types_consts_globals: Vec::new(),
            functions: Vec::new(),
            type_cache: BTreeMap::new(),
            const_cache: BTreeMap::new(),
            global_vars: Vec::new(),
        };
        b.capabilities.insert(Capability::Shader);
        b
    }

    pub fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn bound(&self) -> u32 {
        self.next_id
    }

    pub fn capability(&mut self, cap: Capability) {
        self.capabilities.insert(cap);
    }

    pub fn extension(&mut self, ext: &str) {
        if !self.extensions.iter().any(|e| e == ext) {
            self.extensions.push(ext.to_string());
        }
    }

    pub fn glsl_std_450(&mut self) -> u32 {
        if let Some(id) = self.glsl_ext_id {
            return id;
        }
        let id = self.alloc_id();
        self.glsl_ext_id = Some(id);
        id
    }

    pub fn name(&mut self, target: u32, label: &str) {
        let mut ops = vec![target];
        ops.extend(encode_literal_str(label));
        self.debug_insts.push(encode_inst(Op::Name, &ops));
    }

    pub fn member_name(&mut self, struct_ty: u32, member: u32, label: &str) {
        let mut ops = vec![struct_ty, member];
        ops.extend(encode_literal_str(label));
        self.debug_insts.push(encode_inst(Op::MemberName, &ops));
    }

    pub fn decorate(&mut self, target: u32, dec: Decoration, extra: &[u32]) {
        let mut ops = vec![target, dec as u32];
        ops.extend_from_slice(extra);
        self.annotations.push(encode_inst(Op::Decorate, &ops));
    }

    pub fn member_decorate(&mut self, struct_ty: u32, member: u32, dec: Decoration, extra: &[u32]) {
        let mut ops = vec![struct_ty, member, dec as u32];
        ops.extend_from_slice(extra);
        self.annotations.push(encode_inst(Op::MemberDecorate, &ops));
    }

    pub fn entry_point(&mut self, model: ExecutionModel, fn_id: u32, name: &str, interface: Vec<u32>) {
        let mut dedup = Vec::with_capacity(interface.len());
        for id in interface {
            if !dedup.contains(&id) {
                dedup.push(id);
            }
        }
        self.entry_points.push(EntryPointDecl {
            model,
            fn_id,
            name: name.to_string(),
            interface: dedup,
        });
    }

    pub fn execution_mode(&mut self, fn_id: u32, mode: ExecutionMode, extra: &[u32]) {
        let mut ops = vec![fn_id, mode as u32];
        ops.extend_from_slice(extra);
        self.exec_modes.push(encode_inst(Op::ExecutionMode, &ops));
    }

    pub fn global_vars(&self) -> &[u32] {
        &self.global_vars
    }

    // ---- Types (interned & deduplicated) ----

    pub fn ty_void(&mut self) -> u32 {
        if let Some(&id) = self.type_cache.get(&TypeKey::Void) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals.push(encode_inst(Op::TypeVoid, &[id]));
        self.type_cache.insert(TypeKey::Void, id);
        id
    }

    pub fn ty_bool(&mut self) -> u32 {
        if let Some(&id) = self.type_cache.get(&TypeKey::Bool) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals.push(encode_inst(Op::TypeBool, &[id]));
        self.type_cache.insert(TypeKey::Bool, id);
        id
    }

    pub fn ty_int(&mut self, width: u32, signed: bool) -> u32 {
        if width == 64 {
            self.capability(Capability::Int64);
        }
        let sign_w = if signed { 1 } else { 0 };
        let key = TypeKey::Int(width, sign_w);
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::TypeInt, &[id, width, sign_w]));
        self.type_cache.insert(key, id);
        id
    }

    pub fn ty_u32(&mut self) -> u32 {
        self.ty_int(32, false)
    }

    pub fn ty_i32(&mut self) -> u32 {
        self.ty_int(32, true)
    }

    pub fn ty_u64(&mut self) -> u32 {
        self.ty_int(64, false)
    }

    pub fn ty_i64(&mut self) -> u32 {
        self.ty_int(64, true)
    }

    pub fn ty_float(&mut self, width: u32) -> u32 {
        if width == 64 {
            self.capability(Capability::Float64);
        }
        let key = TypeKey::Float(width);
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::TypeFloat, &[id, width]));
        self.type_cache.insert(key, id);
        id
    }

    pub fn ty_f32(&mut self) -> u32 {
        self.ty_float(32)
    }

    pub fn ty_f64(&mut self) -> u32 {
        self.ty_float(64)
    }

    pub fn ty_vec(&mut self, elem_ty: u32, count: u32) -> u32 {
        let key = TypeKey::Vector(elem_ty, count);
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::TypeVector, &[id, elem_ty, count]));
        self.type_cache.insert(key, id);
        id
    }

    pub fn ty_vec2_f32(&mut self) -> u32 {
        let f = self.ty_f32();
        self.ty_vec(f, 2)
    }

    pub fn ty_vec3_f32(&mut self) -> u32 {
        let f = self.ty_f32();
        self.ty_vec(f, 3)
    }

    pub fn ty_vec4_f32(&mut self) -> u32 {
        let f = self.ty_f32();
        self.ty_vec(f, 4)
    }

    pub fn ty_uvec3(&mut self) -> u32 {
        let u = self.ty_u32();
        self.ty_vec(u, 3)
    }

    pub fn ty_image_2d_sampled(&mut self, sampled_ty: u32) -> u32 {
        let key = TypeKey::Image(sampled_ty, Dim::Dim2D, 0, 0, 0, 1, ImageFormat::Unknown);
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals.push(encode_inst(
            Op::TypeImage,
            &[id, sampled_ty, Dim::Dim2D as u32, 0, 0, 0, 1, ImageFormat::Unknown as u32],
        ));
        self.type_cache.insert(key, id);
        id
    }

    pub fn ty_sampled_image(&mut self, image_ty: u32) -> u32 {
        let key = TypeKey::SampledImage(image_ty);
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::TypeSampledImage, &[id, image_ty]));
        self.type_cache.insert(key, id);
        id
    }

    pub fn ty_array(&mut self, elem_ty: u32, len_const_id: u32) -> u32 {
        let key = TypeKey::Array(elem_ty, len_const_id);
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::TypeArray, &[id, elem_ty, len_const_id]));
        self.type_cache.insert(key, id);
        id
    }

    /// Creates a fresh (un-interned) runtime array so distinct `ArrayStride` decorations never collide.
    pub fn ty_runtime_array_fresh(&mut self, elem_ty: u32, array_stride: u32) -> u32 {
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::TypeRuntimeArray, &[id, elem_ty]));
        self.decorate(id, Decoration::ArrayStride, &[array_stride]);
        id
    }

    /// Creates a fresh (un-interned) struct type so each Block/Offset layout has its own decorations.
    pub fn ty_struct(&mut self, member_tys: &[u32]) -> u32 {
        let id = self.alloc_id();
        let mut ops = Vec::with_capacity(1 + member_tys.len());
        ops.push(id);
        ops.extend_from_slice(member_tys);
        self.types_consts_globals.push(encode_inst(Op::TypeStruct, &ops));
        id
    }

    /// Helper: create a `Block`-decorated struct with explicit `Offset` decorations on every member.
    pub fn ty_block_struct(&mut self, name: &str, members: &[(&str, u32, u32)]) -> u32 {
        let tys: Vec<u32> = members.iter().map(|(_, ty, _)| *ty).collect();
        let st = self.ty_struct(&tys);
        self.name(st, name);
        self.decorate(st, Decoration::Block, &[]);
        for (idx, (mname, _, offset)) in members.iter().enumerate() {
            self.member_name(st, idx as u32, mname);
            self.member_decorate(st, idx as u32, Decoration::Offset, &[*offset]);
        }
        st
    }

    pub fn ty_ptr(&mut self, sc: StorageClass, pointee: u32) -> u32 {
        let key = TypeKey::Pointer(sc, pointee);
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::TypePointer, &[id, sc as u32, pointee]));
        self.type_cache.insert(key, id);
        id
    }

    pub fn ty_fn(&mut self, ret_ty: u32, param_tys: &[u32]) -> u32 {
        let key = TypeKey::Function(ret_ty, param_tys.to_vec());
        if let Some(&id) = self.type_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        let mut ops = Vec::with_capacity(2 + param_tys.len());
        ops.push(id);
        ops.push(ret_ty);
        ops.extend_from_slice(param_tys);
        self.types_consts_globals
            .push(encode_inst(Op::TypeFunction, &ops));
        self.type_cache.insert(key, id);
        id
    }

    // ---- Constants (interned & deduplicated) ----

    pub fn const_bool(&mut self, v: bool) -> u32 {
        let key = ConstKey::Bool(v);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let bty = self.ty_bool();
        let id = self.alloc_id();
        let op = if v { Op::ConstantTrue } else { Op::ConstantFalse };
        self.types_consts_globals.push(encode_inst(op, &[bty, id]));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_u32(&mut self, v: u32) -> u32 {
        let ty = self.ty_u32();
        let key = ConstKey::Scalar32(ty, v);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::Constant, &[ty, id, v]));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_i32(&mut self, v: i32) -> u32 {
        let ty = self.ty_i32();
        let raw = v as u32;
        let key = ConstKey::Scalar32(ty, raw);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::Constant, &[ty, id, raw]));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_f32(&mut self, v: f32) -> u32 {
        let ty = self.ty_f32();
        let raw = v.to_bits();
        let key = ConstKey::Scalar32(ty, raw);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::Constant, &[ty, id, raw]));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_u64(&mut self, v: u64) -> u32 {
        let ty = self.ty_u64();
        let lo = v as u32;
        let hi = (v >> 32) as u32;
        let key = ConstKey::Scalar64(ty, lo, hi);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::Constant, &[ty, id, lo, hi]));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_i64(&mut self, v: i64) -> u32 {
        let ty = self.ty_i64();
        let bits = v as u64;
        let lo = bits as u32;
        let hi = (bits >> 32) as u32;
        let key = ConstKey::Scalar64(ty, lo, hi);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::Constant, &[ty, id, lo, hi]));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_f64(&mut self, v: f64) -> u32 {
        let ty = self.ty_f64();
        let bits = v.to_bits();
        let lo = bits as u32;
        let hi = (bits >> 32) as u32;
        let key = ConstKey::Scalar64(ty, lo, hi);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::Constant, &[ty, id, lo, hi]));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_composite(&mut self, ty: u32, elems: &[u32]) -> u32 {
        let key = ConstKey::Composite(ty, elems.to_vec());
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        let mut ops = Vec::with_capacity(2 + elems.len());
        ops.push(ty);
        ops.push(id);
        ops.extend_from_slice(elems);
        self.types_consts_globals
            .push(encode_inst(Op::ConstantComposite, &ops));
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_null(&mut self, ty: u32) -> u32 {
        let key = ConstKey::Null(ty);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::ConstantNull, &[ty, id]));
        self.const_cache.insert(key, id);
        id
    }

    // ---- Global Variables ----

    pub fn add_global_var(&mut self, sc: StorageClass, pointee_ty: u32, label: &str) -> u32 {
        let ptr_ty = self.ty_ptr(sc, pointee_ty);
        let id = self.alloc_id();
        self.types_consts_globals
            .push(encode_inst(Op::Variable, &[ptr_ty, id, sc as u32]));
        if !label.is_empty() {
            self.name(id, label);
        }
        if sc != StorageClass::Function {
            self.global_vars.push(id);
        }
        id
    }

    pub fn add_builtin_input(&mut self, ty: u32, builtin: BuiltIn, label: &str) -> u32 {
        let var = self.add_global_var(StorageClass::Input, ty, label);
        self.decorate(var, Decoration::BuiltIn, &[builtin as u32]);
        var
    }

    pub fn add_location_input(&mut self, ty: u32, loc: u32, flat: bool, label: &str) -> u32 {
        let var = self.add_global_var(StorageClass::Input, ty, label);
        self.decorate(var, Decoration::Location, &[loc]);
        if flat {
            self.decorate(var, Decoration::Flat, &[]);
        }
        var
    }

    pub fn add_location_output(&mut self, ty: u32, loc: u32, flat: bool, label: &str) -> u32 {
        let var = self.add_global_var(StorageClass::Output, ty, label);
        self.decorate(var, Decoration::Location, &[loc]);
        if flat {
            self.decorate(var, Decoration::Flat, &[]);
        }
        var
    }

    pub fn add_storage_buffer_runtime_array(
        &mut self,
        set: u32,
        binding: u32,
        elem_ty: u32,
        array_stride: u32,
        read_only: bool,
        label: &str,
    ) -> (u32, u32) {
        let rarr = self.ty_runtime_array_fresh(elem_ty, array_stride);
        let block_st = self.ty_block_struct(&format!("{label}_Block"), &[("data", rarr, 0)]);
        let var = self.add_global_var(StorageClass::StorageBuffer, block_st, label);
        self.decorate(var, Decoration::DescriptorSet, &[set]);
        self.decorate(var, Decoration::Binding, &[binding]);
        if read_only {
            self.decorate(var, Decoration::NonWritable, &[]);
        }
        (var, block_st)
    }

    pub fn add_push_constant_block(&mut self, name: &str, members: &[(&str, u32, u32)]) -> (u32, u32) {
        let block_st = self.ty_block_struct(name, members);
        let var = self.add_global_var(StorageClass::PushConstant, block_st, name);
        (var, block_st)
    }

    pub fn add_sampled_image_2d(&mut self, set: u32, binding: u32, label: &str) -> (u32, u32) {
        let f32_ty = self.ty_f32();
        let img_ty = self.ty_image_2d_sampled(f32_ty);
        let si_ty = self.ty_sampled_image(img_ty);
        let var = self.add_global_var(StorageClass::UniformConstant, si_ty, label);
        self.decorate(var, Decoration::DescriptorSet, &[set]);
        self.decorate(var, Decoration::Binding, &[binding]);
        (var, si_ty)
    }

    /// Push a completed function instruction stream into the module.
    pub fn push_function(&mut self, func: FunctionBuilder) -> u32 {
        let fn_id = func.fn_id;
        let insts = func.finish(self);
        self.functions.extend(insts);
        fn_id
    }

    /// Serialize the complete SPIR-V 1.6 module into a valid little-endian word stream.
    pub fn to_words(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(512);
        // 5-word SPIR-V 1.6 header
        out.push(SPIRV_MAGIC);
        out.push(SPIRV_VERSION_1_6);
        out.push(SPIRV_GENERATOR_VURO);
        out.push(self.next_id);
        out.push(SPIRV_SCHEMA);

        // 1. Capabilities
        for &cap in &self.capabilities {
            out.extend(encode_inst(Op::Capability, &[cap as u32]));
        }
        // 2. Extensions
        for ext in &self.extensions {
            let ops = encode_literal_str(ext);
            out.extend(encode_inst(Op::Extension, &ops));
        }
        // 3. ExtInstImport
        if let Some(ext_id) = self.glsl_ext_id {
            let mut ops = vec![ext_id];
            ops.extend(encode_literal_str("GLSL.std.450"));
            out.extend(encode_inst(Op::ExtInstImport, &ops));
        }
        // 4. MemoryModel: Logical (0), GLSL450 (1)
        out.extend(encode_inst(Op::MemoryModel, &[0, 1]));
        // 5. EntryPoints
        for ep in &self.entry_points {
            let mut ops = vec![ep.model as u32, ep.fn_id];
            ops.extend(encode_literal_str(&ep.name));
            ops.extend_from_slice(&ep.interface);
            out.extend(encode_inst(Op::EntryPoint, &ops));
        }
        // 6. ExecutionModes
        for em in &self.exec_modes {
            out.extend_from_slice(em);
        }
        // 7. Debug instructions
        for dbg in &self.debug_insts {
            out.extend_from_slice(dbg);
        }
        // 8. Annotations
        for ann in &self.annotations {
            out.extend_from_slice(ann);
        }
        // 9. Types, Constants, Global Variables
        for tc in &self.types_consts_globals {
            out.extend_from_slice(tc);
        }
        // 10. Functions
        for fi in &self.functions {
            out.extend_from_slice(fi);
        }
        out
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let words = self.to_words();
        let mut bytes = Vec::with_capacity(words.len() * 4);
        for w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        bytes
    }
}

/// Structured function body builder that hoists `Function`-storage local variables
/// to the entry block and tracks block termination cleanly.
#[derive(Debug, Clone)]
pub struct FunctionBuilder {
    pub fn_id: u32,
    ret_ty: u32,
    fn_ty: u32,
    params: Vec<(u32, u32)>,
    entry_label: u32,
    local_vars: Vec<Vec<u32>>,
    body_insts: Vec<Vec<u32>>,
    terminated: bool,
}

impl FunctionBuilder {
    pub fn new(m: &mut SpvModuleBuilder, ret_ty: u32, param_tys: &[u32], name: &str) -> Self {
        let fn_ty = m.ty_fn(ret_ty, param_tys);
        let fn_id = m.alloc_id();
        if !name.is_empty() {
            m.name(fn_id, name);
        }
        let mut params = Vec::with_capacity(param_tys.len());
        for &pty in param_tys {
            let pid = m.alloc_id();
            params.push((pty, pid));
        }
        let entry_label = m.alloc_id();
        Self {
            fn_id,
            ret_ty,
            fn_ty,
            params,
            entry_label,
            local_vars: Vec::new(),
            body_insts: Vec::new(),
            terminated: false,
        }
    }

    pub fn param_id(&self, idx: usize) -> u32 {
        self.params[idx].1
    }

    pub fn is_terminated(&self) -> bool {
        self.terminated
    }

    /// Declare a `Function`-storage local variable (automatically hoisted to entry block).
    pub fn local_var(&mut self, m: &mut SpvModuleBuilder, pointee_ty: u32, label: &str) -> u32 {
        let ptr_ty = m.ty_ptr(StorageClass::Function, pointee_ty);
        let id = m.alloc_id();
        self.local_vars
            .push(encode_inst(Op::Variable, &[ptr_ty, id, StorageClass::Function as u32]));
        if !label.is_empty() {
            m.name(id, label);
        }
        id
    }

    pub fn emit(&mut self, op: Op, operands: &[u32]) {
        if self.terminated {
            return;
        }
        self.body_insts.push(encode_inst(op, operands));
        if matches!(op, Op::Branch | Op::BranchConditional | Op::Return | Op::ReturnValue | Op::Unreachable) {
            self.terminated = true;
        }
    }

    pub fn emit_res(&mut self, m: &mut SpvModuleBuilder, op: Op, res_ty: u32, operands: &[u32]) -> u32 {
        let id = m.alloc_id();
        if !self.terminated {
            let mut ops = Vec::with_capacity(2 + operands.len());
            ops.push(res_ty);
            ops.push(id);
            ops.extend_from_slice(operands);
            self.body_insts.push(encode_inst(op, &ops));
        }
        id
    }

    pub fn begin_block(&mut self, label: u32) {
        self.body_insts.push(encode_inst(Op::Label, &[label]));
        self.terminated = false;
    }

    pub fn branch(&mut self, target: u32) {
        self.emit(Op::Branch, &[target]);
    }

    pub fn branch_if_unterminated(&mut self, target: u32) {
        if !self.terminated {
            self.branch(target);
        }
    }

    pub fn branch_cond(&mut self, cond: u32, true_lbl: u32, false_lbl: u32) {
        self.emit(Op::BranchConditional, &[cond, true_lbl, false_lbl]);
    }

    pub fn selection_merge(&mut self, merge_lbl: u32) {
        self.emit(Op::SelectionMerge, &[merge_lbl, 0]);
    }

    pub fn loop_merge(&mut self, merge_lbl: u32, continue_lbl: u32) {
        self.emit(Op::LoopMerge, &[merge_lbl, continue_lbl, 0]);
    }

    pub fn ret_void(&mut self) {
        self.emit(Op::Return, &[]);
    }

    pub fn ret_val(&mut self, val: u32) {
        self.emit(Op::ReturnValue, &[val]);
    }

    pub fn load(&mut self, m: &mut SpvModuleBuilder, ty: u32, ptr: u32) -> u32 {
        self.emit_res(m, Op::Load, ty, &[ptr])
    }

    pub fn store(&mut self, ptr: u32, val: u32) {
        self.emit(Op::Store, &[ptr, val]);
    }

    pub fn access_chain(&mut self, m: &mut SpvModuleBuilder, sc: StorageClass, elem_ty: u32, base: u32, indices: &[u32]) -> u32 {
        let ptr_ty = m.ty_ptr(sc, elem_ty);
        let mut ops = Vec::with_capacity(1 + indices.len());
        ops.push(base);
        ops.extend_from_slice(indices);
        self.emit_res(m, Op::AccessChain, ptr_ty, &ops)
    }

    pub fn composite_construct(&mut self, m: &mut SpvModuleBuilder, ty: u32, elems: &[u32]) -> u32 {
        self.emit_res(m, Op::CompositeConstruct, ty, elems)
    }

    pub fn composite_extract(&mut self, m: &mut SpvModuleBuilder, elem_ty: u32, comp: u32, idx: u32) -> u32 {
        self.emit_res(m, Op::CompositeExtract, elem_ty, &[comp, idx])
    }

    pub fn glsl_ext(&mut self, m: &mut SpvModuleBuilder, res_ty: u32, inst: GlslStd450, args: &[u32]) -> u32 {
        let ext = m.glsl_std_450();
        let mut ops = Vec::with_capacity(2 + args.len());
        ops.push(ext);
        ops.push(inst as u32);
        ops.extend_from_slice(args);
        self.emit_res(m, Op::ExtInst, res_ty, &ops)
    }

    pub fn control_barrier(&mut self, m: &mut SpvModuleBuilder, exec: Scope, mem: Scope, sem: u32) {
        let e = m.const_u32(exec as u32);
        let ms = m.const_u32(mem as u32);
        let sm = m.const_u32(sem);
        self.emit(Op::ControlBarrier, &[e, ms, sm]);
    }

    fn finish(mut self, _m: &mut SpvModuleBuilder) -> Vec<Vec<u32>> {
        if !self.terminated {
            self.ret_void();
        }
        let mut out = Vec::with_capacity(4 + self.params.len() + self.local_vars.len() + self.body_insts.len());
        out.push(encode_inst(Op::Function, &[self.ret_ty, self.fn_id, 0, self.fn_ty]));
        for (pty, pid) in self.params {
            out.push(encode_inst(Op::FunctionParameter, &[pty, pid]));
        }
        out.push(encode_inst(Op::Label, &[self.entry_label]));
        out.extend(self.local_vars);
        out.extend(self.body_insts);
        out.push(encode_inst(Op::FunctionEnd, &[]));
        out
    }
}
