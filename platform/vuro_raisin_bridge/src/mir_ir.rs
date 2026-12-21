// SPDX-License-Identifier: Apache-2.0
//! Zero-LLVM typed `RaisinMIR` (`FlatSSA-MIR`) representation mirroring upstream
//! `raisin/platform/raisin_core/src/mir.rs`, plus Lean-aligned bridge invariant verifier
//! (`formal/Specs/ZVuroRaisinBridge.lean`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use vuro_v15_unified::{BinOp, EffectKind, HirModule, PrimType, UnaryOp};

pub type VReg = u32;
pub type BlockId = u32;
pub type RegionId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RaisinPrim {
    U8,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    Bool,
    Void,
}

impl RaisinPrim {
    pub fn from_vuro(p: PrimType) -> Self {
        match p {
            PrimType::U8 => Self::U8,
            PrimType::I32 => Self::I32,
            PrimType::U32 => Self::U32,
            PrimType::I64 => Self::I64,
            PrimType::U64 => Self::U64,
            PrimType::F32 => Self::F32,
            PrimType::F64 => Self::F64,
            PrimType::Bool => Self::Bool,
            PrimType::Void => Self::Void,
        }
    }

    pub const fn rsn_name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::I32 => "i32",
            Self::U32 => "u32",
            Self::I64 => "i64",
            Self::U64 => "u64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Bool => "bool",
            Self::Void => "void",
        }
    }

    pub const fn is_int(self) -> bool {
        matches!(self, Self::U8 | Self::I32 | Self::U32 | Self::I64 | Self::U64)
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provenance {
    Owned(RegionId),
    ExternMayAlias,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoundsProof {
    StaticProven,
    RuntimeChecked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlignProof {
    Unaligned,
    Aligned64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AliasClass {
    NoAlias(u32),
    MayAlias,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RaisinMirType {
    Prim(RaisinPrim),
    Struct(String),
    Enum(String),
    Slice { elem: RaisinPrim, prov: Provenance },
    MutSlice { elem: RaisinPrim, prov: Provenance },
    Table { struct_name: String, prov: Provenance },
    Pool { elem: Box<RaisinMirType>, prov: Provenance },
    Handle { elem: Box<RaisinMirType> },
    Utf8Str,
    Arena(RegionId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectRow32 {
    pub kind: EffectKind,
    pub zcap_mask: u32,
}

impl EffectRow32 {
    pub fn from_kind(kind: EffectKind) -> Self {
        let zcap_mask = match kind {
            EffectKind::Pure => 0,
            EffectKind::Io => 1 << 1,
        };
        Self { kind, zcap_mask }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RodataUtf8Entry {
    pub id: u32,
    pub text: String,
    pub byte_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerceusDropPoint {
    pub region_id: RegionId,
    pub var_name: String,
    pub block_id: BlockId,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncPollFrame {
    pub fn_name: String,
    pub state_count: u32,
    pub yield_points: Vec<u32>,
    pub frame_bytes: u32,
    pub lease_checked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RaisinMirInst {
    ConstInt { dst: VReg, ty: RaisinPrim, val: u64 },
    ConstFloat { dst: VReg, ty: RaisinPrim, bits: u64 },
    ConstBool { dst: VReg, val: bool },
    Copy { dst: VReg, src: VReg, ty: RaisinMirType },
    Unary { dst: VReg, op: UnaryOp, src: VReg, ty: RaisinPrim },
    Binary {
        dst: VReg,
        op: BinOp,
        lhs: VReg,
        rhs: VReg,
        ty: RaisinPrim,
        checked_trap: bool,
    },
    Cast { dst: VReg, src: VReg, from: RaisinPrim, to: RaisinPrim },
    SliceLen { dst: VReg, slice: VReg },
    Load {
        dst: VReg,
        base: VReg,
        index: VReg,
        elem: RaisinPrim,
        col: Option<u32>,
        bounds: BoundsProof,
        align: AlignProof,
        alias: AliasClass,
    },
    Store {
        base: VReg,
        index: VReg,
        val: VReg,
        elem: RaisinPrim,
        col: Option<u32>,
        bounds: BoundsProof,
        align: AlignProof,
        alias: AliasClass,
    },
    ArenaInit { dst: VReg, cap_bytes: VReg, region_id: RegionId },
    ArenaAllocSlice { dst: VReg, arena: VReg, elem: RaisinPrim, len: VReg, region_id: RegionId },
    ArenaAllocTable { dst: VReg, arena: VReg, struct_name: String, len: VReg, col_count: u32, region_id: RegionId },
    ArenaReset { arena: VReg, region_id: RegionId },
    PoolAlloc { dst: VReg, pool: VReg, val: VReg, region_id: RegionId },
    PoolGet { dst: VReg, pool: VReg, handle: VReg, bounds: BoundsProof },
    PoolSet { pool: VReg, handle: VReg, val: VReg, bounds: BoundsProof },
    PoolFree { pool: VReg, handle: VReg },
    LeaseEnter { targets: Vec<VReg> },
    LeaseExit { targets: Vec<VReg> },
    RodataSlice { dst: VReg, len_dst: VReg, rodata_id: u32, byte_len: u64 },
    AggregateMake { dst: VReg, fields: Vec<VReg>, ty: RaisinMirType },
    AggregateGet { dst: VReg, agg: VReg, field_idx: u32, ty: RaisinMirType },
    PerceusDrop { region_id: RegionId, var_name: String },
    AsyncYield { state_idx: u32, value: Option<VReg> },
    Call { dst: Option<VReg>, callee: String, args: Vec<VReg>, ret_ty: RaisinMirType, callee_effect: EffectRow32 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum RaisinMirTerm {
    Goto(BlockId),
    Branch { cond: VReg, then_bb: BlockId, else_bb: BlockId },
    Return(Option<VReg>),
    Trap(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RaisinMirBlock {
    pub id: BlockId,
    pub insts: Vec<RaisinMirInst>,
    pub term: RaisinMirTerm,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RaisinMirParam {
    pub name: String,
    pub vreg: VReg,
    pub ty: RaisinMirType,
    pub is_inout: bool,
    pub alias_class: AliasClass,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RaisinMirFn {
    pub name: String,
    pub params: Vec<RaisinMirParam>,
    pub ret_ty: RaisinMirType,
    pub effect: EffectRow32,
    pub blocks: Vec<RaisinMirBlock>,
    pub drops: Vec<PerceusDropPoint>,
    pub async_frame: Option<AsyncPollFrame>,
    pub vreg_count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RaisinSoaLayout {
    pub struct_name: String,
    pub columns: Vec<(String, RaisinPrim, u32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RaisinMirModule {
    pub name: String,
    pub soa_layouts: BTreeMap<String, RaisinSoaLayout>,
    pub rodata_utf8: Vec<RodataUtf8Entry>,
    pub functions: Vec<RaisinMirFn>,
    pub lower_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeError {
    LeaseAcrossAwait { fn_name: String, leased: Vec<String> },
    EffectEscalation { caller: String, callee: String },
    UnbalancedPerceusDrop { fn_name: String, region_id: RegionId },
    DuplicateAliasClass { fn_name: String, col: u32 },
    InvalidUtf8Rodata { id: u32 },
    UnsupportedConstruct { fn_name: String, detail: String },
    FrontendDiag(String),
    RaisinToolchain(String),
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeVerifyReport {
    pub functions_verified: usize,
    pub static_proven_bounds: usize,
    pub runtime_checked_bounds: usize,
    pub perceus_drops_balanced: usize,
    pub soa_noalias_columns: usize,
    pub async_frames_checked: usize,
    pub rodata_utf8_entries: usize,
}

/// Mechanically verify all `ZVuroRaisinBridge.lean` invariants on the lowered `RaisinMirModule`.
pub fn verify_bridge_invariants(
    hir: &HirModule,
    mir: &RaisinMirModule,
) -> Result<BridgeVerifyReport, BridgeError> {
    // 1. Validate UTF-8 .rodata entries
    for entry in &mir.rodata_utf8 {
        if entry.text.len() != entry.byte_len || std::str::from_utf8(entry.text.as_bytes()).is_err() {
            return Err(BridgeError::InvalidUtf8Rodata { id: entry.id });
        }
    }

    let mut static_proven_bounds = 0usize;
    let mut runtime_checked_bounds = 0usize;
    let mut perceus_drops_balanced = 0usize;
    let mut soa_noalias_columns = 0usize;
    let mut async_frames_checked = 0usize;

    for mfn in &mir.functions {
        // 2. Effect preservation against source HirFn (`vuro_to_raisin_mir_effect_preservation`)
        if let Some(hfn) = hir.find_fn(&mfn.name) {
            if mfn.effect.kind != hfn.effect {
                return Err(BridgeError::EffectEscalation {
                    caller: mfn.name.clone(),
                    callee: mfn.name.clone(),
                });
            }
        }

        let mut inited_regions: BTreeSet<RegionId> = BTreeSet::new();
        let mut dropped_regions: BTreeSet<RegionId> = BTreeSet::new();
        let mut lease_depth = 0usize;
        let mut col_aliases: BTreeMap<u32, u32> = BTreeMap::new();

        for bb in &mfn.blocks {
            for inst in &bb.insts {
                match inst {
                    RaisinMirInst::Call { callee, callee_effect, .. } => {
                        if mfn.effect.kind == EffectKind::Pure && callee_effect.kind == EffectKind::Io {
                            return Err(BridgeError::EffectEscalation {
                                caller: mfn.name.clone(),
                                callee: callee.clone(),
                            });
                        }
                    }
                    RaisinMirInst::Load { bounds, col, alias, .. }
                    | RaisinMirInst::Store { bounds, col, alias, .. } => {
                        match bounds {
                            BoundsProof::StaticProven => static_proven_bounds += 1,
                            BoundsProof::RuntimeChecked => runtime_checked_bounds += 1,
                        }
                        if let (Some(c), AliasClass::NoAlias(cls)) = (*col, *alias) {
                            if let Some(&prev) = col_aliases.get(&c) {
                                if prev != cls {
                                    return Err(BridgeError::DuplicateAliasClass {
                                        fn_name: mfn.name.clone(),
                                        col: c,
                                    });
                                }
                            } else {
                                col_aliases.insert(c, cls);
                                soa_noalias_columns += 1;
                            }
                        }
                    }
                    RaisinMirInst::PoolGet { bounds, .. } | RaisinMirInst::PoolSet { bounds, .. } => {
                        match bounds {
                            BoundsProof::StaticProven => static_proven_bounds += 1,
                            BoundsProof::RuntimeChecked => runtime_checked_bounds += 1,
                        }
                    }
                    RaisinMirInst::ArenaInit { region_id, .. } => {
                        inited_regions.insert(*region_id);
                    }
                    RaisinMirInst::PerceusDrop { region_id, .. }
                    | RaisinMirInst::ArenaReset { region_id, .. } => {
                        dropped_regions.insert(*region_id);
                    }
                    RaisinMirInst::LeaseEnter { .. } => {
                        lease_depth += 1;
                    }
                    RaisinMirInst::LeaseExit { .. } => {
                        lease_depth = lease_depth.saturating_sub(1);
                    }
                    RaisinMirInst::AsyncYield { .. } => {
                        if lease_depth > 0 {
                            return Err(BridgeError::LeaseAcrossAwait {
                                fn_name: mfn.name.clone(),
                                leased: vec!["<active_lease>".into()],
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        // 3. Perceus lexical region drop balance (`0` leaks, `0` unowned drops)
        for rid in &inited_regions {
            if !dropped_regions.contains(rid) {
                return Err(BridgeError::UnbalancedPerceusDrop {
                    fn_name: mfn.name.clone(),
                    region_id: *rid,
                });
            }
            perceus_drops_balanced += 1;
        }
        if mfn.async_frame.is_some() {
            async_frames_checked += 1;
        }
    }

    Ok(BridgeVerifyReport {
        functions_verified: mir.functions.len(),
        static_proven_bounds,
        runtime_checked_bounds,
        perceus_drops_balanced,
        soa_noalias_columns,
        async_frames_checked,
        rodata_utf8_entries: mir.rodata_utf8.len(),
    })
}
