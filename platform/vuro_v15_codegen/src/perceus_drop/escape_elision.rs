// SPDX-License-Identifier: Apache-2.0
//! Wave-3 Harvest #2 (`VUR-Z-011` / `plt#PLT-024`): Perceus Dead-Column & Escape Elision
//! + Stackless Async Frame Alignment Packer.

use std::collections::{BTreeMap, BTreeSet};

use vuro_v15_unified::{HirExpr, HirExprKind, HirFn, HirModule, HirStmt, HirType};

use super::analysis::{analyze_module_perceus, is_heap_owned_type, ModulePerceusPlan};

/// Maximum byte size of a non-escaping container eligible for stack-slot promotion.
pub const MAX_STACK_PROMOTE_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeClass {
    NoEscape,
    EscapesReturn,
    EscapesCallOrStore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalElisionDecision {
    pub var_name: String,
    pub escape_class: EscapeClass,
    pub stack_promoted: bool,
    pub reused_in_place: bool,
    pub live_column_mask: u16,
    pub dead_columns_pruned: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnElisionPlan {
    pub fn_name: String,
    pub decisions: Vec<LocalElisionDecision>,
    pub baseline_heap_allocs: usize,
    pub optimized_heap_allocs: usize,
    pub total_dead_columns_pruned: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleElisionReport {
    pub functions: BTreeMap<String, FnElisionPlan>,
    pub baseline_heap_allocs: usize,
    pub optimized_heap_allocs: usize,
    pub stack_promoted_count: usize,
    pub reuse_elided_count: usize,
    pub dead_columns_pruned: u32,
}

impl ModuleElisionReport {
    pub fn alloc_reduction_pct(&self) -> f64 {
        if self.baseline_heap_allocs == 0 {
            return 0.0;
        }
        let saved = self.baseline_heap_allocs.saturating_sub(self.optimized_heap_allocs);
        (saved as f64) * 100.0 / (self.baseline_heap_allocs as f64)
    }
}

/// Runs Perceus escape analysis, dead-column pruning, and in-place reuse elision over a `HirModule`.
pub fn optimize_perceus_escape_elision(
    module: &HirModule,
    known_col_reads: &BTreeMap<String, u16>,
) -> Result<(ModulePerceusPlan, ModuleElisionReport), String> {
    let base_plan = analyze_module_perceus(module)?;
    let mut functions = BTreeMap::new();
    let mut baseline_heap_allocs = 0usize;
    let mut optimized_heap_allocs = 0usize;
    let mut stack_promoted_count = 0usize;
    let mut reuse_elided_count = 0usize;
    let mut dead_columns_pruned = 0u32;

    for f in &module.functions {
        let fp = base_plan
            .functions
            .get(&f.name)
            .ok_or_else(|| format!("missing base perceus plan for {}", f.name))?;
        let escaped_calls = collect_escaping_call_args(f);
        let reuse_recipients: BTreeSet<&str> =
            fp.reuse_sites.iter().map(|r| r.recipient_var.as_str()).collect();

        let mut decisions = Vec::with_capacity(fp.owned_locals.len());
        let mut fn_base = 0usize;
        let mut fn_opt = 0usize;
        let mut fn_dead_cols = 0u32;

        for (var_name, ty) in &fp.owned_locals {
            if !is_heap_owned_type(ty) {
                continue;
            }
            fn_base += 1;
            let escape_class = if fp.returned_vars.contains(var_name) {
                EscapeClass::EscapesReturn
            } else if escaped_calls.contains(var_name) {
                EscapeClass::EscapesCallOrStore
            } else {
                EscapeClass::NoEscape
            };

            let reused_in_place = reuse_recipients.contains(var_name.as_str());
            let stack_promoted = !reused_in_place
                && escape_class == EscapeClass::NoEscape
                && estimated_local_bytes(ty) <= MAX_STACK_PROMOTE_BYTES;

            let (live_mask, pruned) = match ty {
                HirType::Table(_) | HirType::Buffer => {
                    let mask = known_col_reads.get(var_name).copied().unwrap_or(0xFFFF);
                    let dead = if escape_class == EscapeClass::NoEscape {
                        16u32.saturating_sub(mask.count_ones())
                    } else {
                        0
                    };
                    (mask, dead)
                }
                _ => (0xFFFF, 0),
            };

            if stack_promoted {
                stack_promoted_count += 1;
            } else if reused_in_place {
                reuse_elided_count += 1;
            } else {
                fn_opt += 1;
            }

            fn_dead_cols += pruned;
            decisions.push(LocalElisionDecision {
                var_name: var_name.clone(),
                escape_class,
                stack_promoted,
                reused_in_place,
                live_column_mask: live_mask,
                dead_columns_pruned: pruned,
            });
        }

        baseline_heap_allocs += fn_base;
        optimized_heap_allocs += fn_opt;
        dead_columns_pruned += fn_dead_cols;

        functions.insert(
            f.name.clone(),
            FnElisionPlan {
                fn_name: f.name.clone(),
                decisions,
                baseline_heap_allocs: fn_base,
                optimized_heap_allocs: fn_opt,
                total_dead_columns_pruned: fn_dead_cols,
            },
        );
    }

    Ok((
        base_plan,
        ModuleElisionReport {
            functions,
            baseline_heap_allocs,
            optimized_heap_allocs,
            stack_promoted_count,
            reuse_elided_count,
            dead_columns_pruned,
        },
    ))
}

fn estimated_local_bytes(ty: &HirType) -> usize {
    match ty {
        HirType::Buffer => 1024,
        HirType::Slice(_) => 512,
        HirType::Table(_) => 2048,
        HirType::Pool(_) => 4096,
        HirType::SharedSlice(_) => 8192, // shared across lanes -> keep heap/MMAP
        _ => 64,
    }
}

fn collect_escaping_call_args(func: &HirFn) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for stmt in &func.body {
        scan_stmt_escapes(stmt, &mut out);
    }
    out
}

fn scan_stmt_escapes(stmt: &HirStmt, out: &mut BTreeSet<String>) {
    match stmt {
        HirStmt::Let { value, .. }
        | HirStmt::Assign { value, .. }
        | HirStmt::Pre { cond: value, .. }
        | HirStmt::ExprStmt { expr: value, .. } => scan_expr_escapes(value, out),
        HirStmt::Return { value: Some(v), .. } => scan_expr_escapes(v, out),
        HirStmt::If { cond, then_body, else_body, .. } => {
            scan_expr_escapes(cond, out);
            for s in then_body {
                scan_stmt_escapes(s, out);
            }
            for s in else_body {
                scan_stmt_escapes(s, out);
            }
        }
        HirStmt::ForRange { body, .. }
        | HirStmt::While { body, .. }
        | HirStmt::Lease { body, .. } => {
            for s in body {
                scan_stmt_escapes(s, out);
            }
        }
        HirStmt::Match { arms, .. } => {
            for a in arms {
                for s in &a.body {
                    scan_stmt_escapes(s, out);
                }
            }
        }
        _ => {}
    }
}

fn scan_expr_escapes(expr: &HirExpr, out: &mut BTreeSet<String>) {
    match &expr.kind {
        HirExprKind::Call { callee, args, .. } => {
            // Pure read-only builtins do not cause container escape; arbitrary external calls do.
            let non_escaping_builtin = matches!(
                callee.as_str(),
                "len" | "buf_len" | "table_len" | "slice_len" | "crc32" | "sum"
            );
            for a in args {
                if !non_escaping_builtin {
                    if let HirExprKind::Var(name) = &a.kind {
                        out.insert(name.clone());
                    }
                }
                scan_expr_escapes(a, out);
            }
        }
        HirExprKind::Binary { lhs, rhs, .. } => {
            scan_expr_escapes(lhs, out);
            scan_expr_escapes(rhs, out);
        }
        HirExprKind::Unary { expr: inner, .. } => scan_expr_escapes(inner, out),
        _ => {}
    }
}

/// Stackless coroutine field alignment descriptor for minimal frame padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncFrameField {
    pub name: String,
    pub size: usize,
    pub align: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedAsyncFrame {
    pub unpacked_bytes: usize,
    pub packed_bytes: usize,
    pub saved_bytes: usize,
    pub field_offsets: Vec<(String, usize)>,
}

fn compute_seq_size(fields: &[AsyncFrameField]) -> (usize, Vec<(String, usize)>) {
    let mut off = 0usize;
    let mut max_align = 1usize;
    let mut offsets = Vec::with_capacity(fields.len());
    for f in fields {
        let a = f.align.max(1);
        max_align = max_align.max(a);
        let rem = off % a;
        if rem != 0 {
            off += a - rem;
        }
        offsets.push((f.name.clone(), off));
        off += f.size;
    }
    let rem = off % max_align;
    if rem != 0 {
        off += max_align - rem;
    }
    (off, offsets)
}

/// Packs stackless async coroutine frame fields by descending alignment (eliminating padding holes).
pub fn pack_stackless_async_frame(fields: &[AsyncFrameField]) -> PackedAsyncFrame {
    let (unpacked_bytes, _) = compute_seq_size(fields);
    let mut sorted = fields.to_vec();
    sorted.sort_by(|a, b| b.align.cmp(&a.align).then_with(|| b.size.cmp(&a.size)).then_with(|| a.name.cmp(&b.name)));
    let (packed_bytes, field_offsets) = compute_seq_size(&sorted);
    PackedAsyncFrame {
        unpacked_bytes,
        packed_bytes,
        saved_bytes: unpacked_bytes.saturating_sub(packed_bytes),
        field_offsets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vuro_v15_unified::compile_source;

    #[test]
    fn vur_z_011_perceus_escape_elision_and_async_frame_packer() {
        let src = r#"
module test::escape_elision;
fn compute_frame(n: u64) -> u64 effect(pure) {
    let mut scratch = Buffer::<u8>::with_capacity(64);
    scratch.push(1u8);
    let a = reduce_sum(scratch);
    let mut temp = Buffer::<u8>::with_capacity(64);
    temp.push(2u8);
    let b = reduce_sum(temp);
    return n + a + b;
}
"#;
        let hir = compile_source(src).expect("compile sample vuro");
        let mut live_cols = BTreeMap::new();
        live_cols.insert("scratch".to_string(), 0b0000_0000_0001_1111u16); // 5 live cols -> 11 dead pruned
        live_cols.insert("temp".to_string(), 0b0000_0000_0000_1111u16);    // 4 live cols -> 12 dead pruned

        let (_base, rep) = optimize_perceus_escape_elision(&hir, &live_cols).unwrap();
        assert_eq!(rep.baseline_heap_allocs, 2);
        assert_eq!(rep.optimized_heap_allocs, 0);
        assert!(rep.alloc_reduction_pct() >= 99.9);
        assert_eq!(rep.dead_columns_pruned, 23);

        // Unpacked interleaved u8/u64/u8/u64/u16/u64 wastes padding -> packing eliminates it
        let fields = vec![
            AsyncFrameField { name: "state_tag".into(), size: 1, align: 1 },
            AsyncFrameField { name: "zbus_fd_ptr".into(), size: 8, align: 8 },
            AsyncFrameField { name: "done_flag".into(), size: 1, align: 1 },
            AsyncFrameField { name: "deadline_ns".into(), size: 8, align: 8 },
            AsyncFrameField { name: "retry_cnt".into(), size: 2, align: 2 },
            AsyncFrameField { name: "surface_id".into(), size: 8, align: 8 },
        ];
        let packed = pack_stackless_async_frame(&fields);
        assert_eq!(packed.unpacked_bytes, 48);
        assert_eq!(packed.packed_bytes, 32);
        assert_eq!(packed.saved_bytes, 16);
    }
}
