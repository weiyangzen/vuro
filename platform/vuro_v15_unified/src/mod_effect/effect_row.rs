// SPDX-License-Identifier: Apache-2.0
//! 32-Bit Mobile `effect(...)` Capability Row Lattice aligned with Zroid `ZCap32`
//! (`formal/Specs/ZCapIsolation.lean`), with fail-closed escalation checking and JSON `fix_hint`.

use std::collections::BTreeMap;

use crate::ast::EffectKind;
use crate::diag::{Diagnostic, Span};
use crate::hir::{HirExpr, HirExprKind, HirModule, HirStmt};

// Core 9 VEAT capability channels (bits 0..=8, mask 0x01FF) matching ZCapIsolation.lean::CapMask.
pub const CAP_ALLOC: u32 = 1 << 0;
pub const CAP_IO: u32 = 1 << 1;
pub const CAP_NET: u32 = 1 << 2;
pub const CAP_FS_READ: u32 = 1 << 3;
pub const CAP_ASYNC_IO: u32 = 1 << 4;
pub const CAP_FFI: u32 = 1 << 5;
pub const CAP_FS_WRITE: u32 = 1 << 6;
pub const CAP_CLOCK: u32 = 1 << 7;
pub const CAP_ENV: u32 = 1 << 8;

// Extended mobile hardware & OS capability channels (bits 9..=31) matching ZCapIsolation.lean::MobileCapExt+.
pub const CAP_CAMERA: u32 = 1 << 9;
pub const CAP_MICROPHONE: u32 = 1 << 10;
pub const CAP_GNSS: u32 = 1 << 11;
pub const CAP_BT: u32 = 1 << 12;
pub const CAP_WIFI: u32 = 1 << 13;
pub const CAP_TELEPHONY: u32 = 1 << 14;
pub const CAP_BIOMETRICS: u32 = 1 << 15;
pub const CAP_GPU: u32 = 1 << 16;
pub const CAP_AUDIO: u32 = 1 << 17;
pub const CAP_KEYMINT: u32 = 1 << 18;
pub const CAP_IPC: u32 = 1 << 19;
pub const CAP_DISPLAY: u32 = 1 << 20;
pub const CAP_SENSORS: u32 = 1 << 21;
pub const CAP_NFC: u32 = 1 << 22;
pub const CAP_USB: u32 = 1 << 23;
pub const CAP_POWER: u32 = 1 << 24;
pub const CAP_VIBRATOR: u32 = 1 << 25;
pub const CAP_MEDIA: u32 = 1 << 26;
pub const CAP_STORAGE: u32 = 1 << 27;
pub const CAP_SECCOMP: u32 = 1 << 28;
pub const CAP_KMOD: u32 = 1 << 29;
pub const CAP_REBOOT: u32 = 1 << 30;
pub const CAP_HITL: u32 = 1 << 31;

/// Composite masks.
pub const CAP_PURE: u32 = 0;
pub const CAP_CORE_VEAT_MASK: u32 = 0x01FF;
pub const CAP_FS: u32 = CAP_FS_READ | CAP_FS_WRITE;
pub const CAP_SENSITIVE_HITL_MASK: u32 =
    CAP_CAMERA | CAP_MICROPHONE | CAP_GNSS | CAP_BIOMETRICS | CAP_TELEPHONY;

/// Canonical `(bit_index, canonical_name)` table covering all 32 capability channels.
pub const CAP_NAMES: [(u32, &str); 32] = [
    (0, "alloc"),
    (1, "io"),
    (2, "net"),
    (3, "fs_read"),
    (4, "async_io"),
    (5, "ffi"),
    (6, "fs_write"),
    (7, "clock"),
    (8, "env"),
    (9, "camera"),
    (10, "microphone"),
    (11, "gnss"),
    (12, "bt"),
    (13, "wifi"),
    (14, "telephony"),
    (15, "biometrics"),
    (16, "gpu"),
    (17, "audio"),
    (18, "keymint"),
    (19, "ipc"),
    (20, "display"),
    (21, "sensors"),
    (22, "nfc"),
    (23, "usb"),
    (24, "power"),
    (25, "vibrator"),
    (26, "media"),
    (27, "storage"),
    (28, "seccomp"),
    (29, "kmod"),
    (30, "reboot"),
    (31, "hitl"),
];

/// 32-bit static capability effect row (`ZCapRow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct ZCapRow(pub u32);

impl ZCapRow {
    pub const PURE: Self = Self(CAP_PURE);

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn is_pure(self) -> bool {
        self.0 == 0
    }

    /// Lattice join (union of required effects).
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Monotonic capability attenuation (lattice meet: `parent & requested`).
    pub const fn attenuate(self, requested: Self) -> Self {
        Self(self.0 & requested.0)
    }

    /// True iff `self` requires no capability absent from `allowed`.
    pub const fn is_subset_of(self, allowed: Self) -> bool {
        (self.0 & !allowed.0) == 0
    }

    /// Return capabilities present in `self` but missing from `allowed`.
    pub const fn missing_from(self, allowed: Self) -> Self {
        Self(self.0 & !allowed.0)
    }

    /// True if any sensitive hardware capability requiring `HitlSignedReceipt@0.3.0` is set.
    pub const fn requires_hitl(self) -> bool {
        (self.0 & CAP_SENSITIVE_HITL_MASK) != 0
    }

    /// Backward-compatible coarse `EffectKind` summary for v1.5 backends.
    pub const fn to_effect_kind(self) -> EffectKind {
        if self.0 == 0 {
            EffectKind::Pure
        } else {
            EffectKind::Io
        }
    }

    /// Construct from coarse v1.5 `EffectKind`.
    pub const fn from_effect_kind(kind: EffectKind) -> Self {
        match kind {
            EffectKind::Pure => Self::PURE,
            EffectKind::Io => Self(CAP_IO),
        }
    }

    /// Return ordered canonical names of all set bits.
    pub fn cap_names(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for &(bit, name) in &CAP_NAMES {
            if (self.0 & (1u32 << bit)) != 0 {
                out.push(name);
            }
        }
        out
    }

    /// Format as Vuro `effect(...)` payload (`"pure"` or comma-separated capability list).
    pub fn format_clause(self) -> String {
        if self.0 == 0 {
            "pure".into()
        } else {
            self.cap_names().join(", ")
        }
    }
}

/// Resolve a single capability identifier (including mobile aliases) to its 32-bit mask.
pub fn effect_bit_from_name(name: &str) -> Option<u32> {
    match name {
        "pure" => Some(CAP_PURE),
        "alloc" => Some(CAP_ALLOC),
        "io" => Some(CAP_IO),
        "net" => Some(CAP_NET),
        "fs" => Some(CAP_FS),
        "fs_read" => Some(CAP_FS_READ),
        "fs_write" => Some(CAP_FS_WRITE),
        "async_io" | "async" => Some(CAP_ASYNC_IO),
        "ffi" => Some(CAP_FFI),
        "clock" => Some(CAP_CLOCK),
        "env" => Some(CAP_ENV),
        "camera" => Some(CAP_CAMERA),
        "microphone" | "mic" => Some(CAP_MICROPHONE),
        "gnss" | "location" => Some(CAP_GNSS),
        "bt" | "bluetooth" => Some(CAP_BT),
        "wifi" => Some(CAP_WIFI),
        "telephony" | "ril" => Some(CAP_TELEPHONY),
        "biometrics" => Some(CAP_BIOMETRICS),
        "gpu" => Some(CAP_GPU),
        "audio" | "audio_rt" => Some(CAP_AUDIO),
        "keymint" | "keystore" => Some(CAP_KEYMINT),
        "ipc" | "zbus" => Some(CAP_IPC),
        "display" | "drm" => Some(CAP_DISPLAY),
        "sensors" => Some(CAP_SENSORS),
        "nfc" => Some(CAP_NFC),
        "usb" => Some(CAP_USB),
        "power" => Some(CAP_POWER),
        "vibrator" => Some(CAP_VIBRATOR),
        "media" | "codec" => Some(CAP_MEDIA),
        "storage" => Some(CAP_STORAGE),
        "seccomp" => Some(CAP_SECCOMP),
        "kmod" => Some(CAP_KMOD),
        "reboot" => Some(CAP_REBOOT),
        "hitl" => Some(CAP_HITL),
        _ => None,
    }
}

/// Parse a list of capability names inside `effect(a, b, ...)` into a validated `ZCapRow`.
pub fn parse_effect_row(names: &[String], span: Span) -> Result<ZCapRow, Diagnostic> {
    if names.is_empty() {
        return Err(Diagnostic::new(
            "E_EFFECT_EMPTY",
            "empty `effect()` clause is forbidden",
            span,
            Some("Specify `effect(pure)` or one or more capabilities like `effect(io, net)`.".into()),
        ));
    }
    let mut saw_pure = false;
    let mut mask = 0u32;
    for raw in names {
        match effect_bit_from_name(raw) {
            Some(0) => saw_pure = true,
            Some(bits) => mask |= bits,
            None => {
                return Err(Diagnostic::new(
                    "E_EFFECT_UNKNOWN",
                    format!("unknown mobile capability effect `{}`", raw),
                    span,
                    Some(
                        "Use `pure` or valid ZCap32 channels: alloc, io, net, fs, fs_read, fs_write, async_io, ffi, clock, env, camera, microphone, gnss, bt, wifi, telephony, biometrics, gpu, audio, keymint, ipc, display, sensors, nfc, usb, power, vibrator, media, storage, seccomp, kmod, reboot, hitl."
                            .into(),
                    ),
                ));
            }
        }
    }
    if saw_pure && mask != 0 {
        let row = ZCapRow(mask);
        return Err(Diagnostic::new(
            "E_EFFECT_PURE_CONFLICT",
            format!("`pure` cannot be combined with non-pure capabilities [{}]", row.format_clause()),
            span,
            Some(format!("Remove `pure` and declare `effect({})`.", row.format_clause())),
        ));
    }
    Ok(ZCapRow(mask))
}

/// Verify all 32-bit mobile capability effect rows across a lowered `HirModule`.
/// Rejects ANY undeclared capability escalation (e.g., `effect(io)` calling `effect(camera, net)`)
/// with a structured `Diagnostic` containing exact missing capability names and an actionable `fix_hint`.
pub fn verify_effect_rows(module: &HirModule) -> Result<(), Vec<Diagnostic>> {
    let mut fn_masks: BTreeMap<String, ZCapRow> = BTreeMap::new();
    for ex in &module.externs {
        let mask = module
            .extern_effect_masks
            .get(&ex.name)
            .copied()
            .unwrap_or_else(|| ZCapRow::from_effect_kind(ex.effect).bits());
        fn_masks.insert(ex.name.clone(), ZCapRow(mask));
    }
    for f in &module.functions {
        let mask = module
            .fn_effect_masks
            .get(&f.name)
            .copied()
            .unwrap_or_else(|| ZCapRow::from_effect_kind(f.effect).bits());
        fn_masks.insert(f.name.clone(), ZCapRow(mask));
    }

    let mut diags = Vec::new();
    for f in &module.functions {
        let caller_row = fn_masks
            .get(&f.name)
            .copied()
            .unwrap_or_else(|| ZCapRow::from_effect_kind(f.effect));
        let is_shader = f.attrs.shader_workgroup.is_some();
        if is_shader && !caller_row.is_pure() {
            diags.push(Diagnostic::new(
                "E_SHADER_FORBIDDEN_EFFECT",
                format!(
                    "@shader kernel `{}` declares forbidden non-pure capabilities [{}] (Anti-Cartesian Law 3)",
                    f.name,
                    caller_row.format_clause()
                ),
                f.span,
                Some("Change `@shader` signature to `effect(pure)`.".into()),
            ));
        }
        check_stmts_effects(&f.body, &f.name, caller_row, is_shader, &fn_masks, &mut diags);
    }

    if diags.is_empty() {
        Ok(())
    } else {
        Err(diags)
    }
}

fn check_stmts_effects(
    stmts: &[HirStmt],
    caller_name: &str,
    caller_row: ZCapRow,
    is_shader: bool,
    fn_masks: &BTreeMap<String, ZCapRow>,
    diags: &mut Vec<Diagnostic>,
) {
    for stmt in stmts {
        match stmt {
            HirStmt::Let { value, .. }
            | HirStmt::Assign { value, .. }
            | HirStmt::FieldSet { value, .. }
            | HirStmt::Pre { cond: value, .. }
            | HirStmt::ExprStmt { expr: value, .. } => {
                check_expr_effects(value, caller_name, caller_row, is_shader, fn_masks, diags);
            }
            HirStmt::Return { value: Some(v), .. } | HirStmt::AwaitSlot { expr: Some(v), .. } => {
                check_expr_effects(v, caller_name, caller_row, is_shader, fn_masks, diags);
            }
            HirStmt::Return { value: None, .. } | HirStmt::AwaitSlot { expr: None, .. } => {}
            HirStmt::IndexSet { index, value, .. }
            | HirStmt::TableColSet { index, value, .. }
            | HirStmt::TableRowSet { index, value, .. } => {
                check_expr_effects(index, caller_name, caller_row, is_shader, fn_masks, diags);
                check_expr_effects(value, caller_name, caller_row, is_shader, fn_masks, diags);
            }
            HirStmt::If { cond, then_body, else_body, .. } => {
                check_expr_effects(cond, caller_name, caller_row, is_shader, fn_masks, diags);
                check_stmts_effects(then_body, caller_name, caller_row, is_shader, fn_masks, diags);
                check_stmts_effects(else_body, caller_name, caller_row, is_shader, fn_masks, diags);
            }
            HirStmt::ForRange { start, end, body, .. } => {
                check_expr_effects(start, caller_name, caller_row, is_shader, fn_masks, diags);
                check_expr_effects(end, caller_name, caller_row, is_shader, fn_masks, diags);
                check_stmts_effects(body, caller_name, caller_row, is_shader, fn_masks, diags);
            }
            HirStmt::While { cond, body, .. } => {
                check_expr_effects(cond, caller_name, caller_row, is_shader, fn_masks, diags);
                check_stmts_effects(body, caller_name, caller_row, is_shader, fn_masks, diags);
            }
            HirStmt::Match { scrutinee, arms, .. } => {
                check_expr_effects(scrutinee, caller_name, caller_row, is_shader, fn_masks, diags);
                for arm in arms {
                    check_stmts_effects(&arm.body, caller_name, caller_row, is_shader, fn_masks, diags);
                    if let Some(v) = &arm.value {
                        check_expr_effects(v, caller_name, caller_row, is_shader, fn_masks, diags);
                    }
                }
            }
            HirStmt::Lease { body, .. } => {
                check_stmts_effects(body, caller_name, caller_row, is_shader, fn_masks, diags);
            }
        }
    }
}

fn check_expr_effects(
    expr: &HirExpr,
    caller_name: &str,
    caller_row: ZCapRow,
    is_shader: bool,
    fn_masks: &BTreeMap<String, ZCapRow>,
    diags: &mut Vec<Diagnostic>,
) {
    match &expr.kind {
        HirExprKind::Call { callee, .. } => {
            if let Some(&callee_row) = fn_masks.get(callee.as_str()) {
                let missing = callee_row.missing_from(caller_row);
                if !missing.is_pure() {
                    let combined = caller_row.union(callee_row);
                    if is_shader {
                        diags.push(Diagnostic::new(
                            "E_SHADER_FORBIDDEN_EFFECT",
                            format!(
                                "@shader kernel `{}` cannot call `{}` requiring capabilities [{}] (Law 3)",
                                caller_name,
                                callee,
                                callee_row.format_clause()
                            ),
                            expr.span,
                            Some("Call only `effect(pure)` helpers from `@shader` kernels.".into()),
                        ));
                    } else {
                        let hitl_note = if missing.requires_hitl() {
                            " (requires HitlSignedReceipt@0.3.0)"
                        } else {
                            ""
                        };
                        diags.push(Diagnostic::new(
                            "E_EFFECT_VIOLATION",
                            format!(
                                "undeclared capability escalation in `{}` (effect({})): call to `{}` requires [{}], missing [{}]{}",
                                caller_name,
                                caller_row.format_clause(),
                                callee,
                                callee_row.format_clause(),
                                missing.format_clause(),
                                hitl_note,
                            ),
                            expr.span,
                            Some(format!(
                                "Add missing capability effect(s) [{}] to `{}`: change signature to `effect({})`.",
                                missing.format_clause(),
                                caller_name,
                                combined.format_clause()
                            )),
                        ));
                    }
                }
            }
        }
        HirExprKind::MatchExpr { arms, .. } => {
            for a in arms {
                check_stmts_effects(&a.body, caller_name, caller_row, is_shader, fn_masks, diags);
            }
        }
        HirExprKind::BlockExpr { stmts, .. } => {
            check_stmts_effects(stmts, caller_name, caller_row, is_shader, fn_masks, diags);
        }
        _ => {}
    }
    expr.for_each_child(&mut |child| {
        check_expr_effects(child, caller_name, caller_row, is_shader, fn_masks, diags);
    });
}
