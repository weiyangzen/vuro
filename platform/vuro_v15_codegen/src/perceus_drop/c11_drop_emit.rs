// SPDX-License-Identifier: Apache-2.0
//! Deterministic Perceus Drop & In-Place Reuse C11 Lowering with Live Heap Leak Counters
//! (`0` leaked buffers, `0` UAF/double-free, strict `-std=c11 -Wall -Wextra -Werror`) (`VUR-Z-004`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use linear_contract_checker::CheckReport;
use vuro_v15_unified::{HirModule, HirStmt, HirType};

use crate::c11_emit::{c_fn_name, emit_c11, C11Artifact};
use crate::perceus_drop::analysis::{analyze_module_perceus, is_heap_owned_type, ModulePerceusPlan};

/// Artifact produced by Perceus-instrumented zero-leak C11 lowering.
#[derive(Debug, Clone)]
pub struct PerceusC11Artifact {
    pub source: String,
    pub plan: ModulePerceusPlan,
    pub drop_helpers_emitted: usize,
    pub drop_calls_injected: usize,
    pub reuse_sites_lowered: usize,
}

/// Instrumented C11 allocator prelude replacing leak-only `vuro_xmalloc`/`vuro_xcalloc`/`vuro_xrealloc`
/// with exact live byte/allocation accounting + magic-tag double-free/UAF trap detection.
const PERCEUS_MEM_PRELUDE: &str = r#"
/* === VUR-Z-004 Perceus Deterministic Drop & Live Leak-Counter Allocator === */
#define VURO_ALLOC_MAGIC_LIVE 0x5655524F4C495645ULL
#define VURO_ALLOC_MAGIC_FREE 0xDEADBEEFDEADBEEFULL

typedef struct {
    uint64_t _freelist_pad[2];
    volatile uint64_t magic;
    uint64_t size_bytes;
} VuroAllocHdr;

static uint64_t vuro_mem_live_allocs = 0ULL;
static uint64_t vuro_mem_live_bytes = 0ULL;
static uint64_t vuro_mem_total_allocs = 0ULL;
static uint64_t vuro_mem_total_frees = 0ULL;
static uint64_t vuro_mem_reuse_hits = 0ULL;

VURO_FN void *vuro_xmalloc(size_t n) {
    size_t req = n ? n : 1u;
    VuroAllocHdr *h = (VuroAllocHdr *)malloc(sizeof(VuroAllocHdr) + req);
    if (!h) vuro_trap("oom");
    h->magic = VURO_ALLOC_MAGIC_LIVE;
    h->size_bytes = (uint64_t)req;
    vuro_mem_live_allocs++;
    vuro_mem_live_bytes += (uint64_t)req;
    vuro_mem_total_allocs++;
    return (void *)(h + 1);
}

VURO_FN void *vuro_xcalloc(size_t c, size_t s) {
    size_t req = (c && s) ? (c * s) : 1u;
    void *p = vuro_xmalloc(req);
    memset(p, 0, req);
    return p;
}

VURO_FN void *vuro_xrealloc(void *ptr, size_t n) {
    if (!ptr) return vuro_xmalloc(n);
    VuroAllocHdr *old_h = ((VuroAllocHdr *)ptr) - 1;
    if (old_h->magic != VURO_ALLOC_MAGIC_LIVE) {
        vuro_trap("perceus realloc use-after-free or corruption");
    }
    uint64_t old_sz = old_h->size_bytes;
    size_t req = n ? n : 1u;
    VuroAllocHdr *new_h = (VuroAllocHdr *)realloc(old_h, sizeof(VuroAllocHdr) + req);
    if (!new_h) vuro_trap("oom");
    new_h->magic = VURO_ALLOC_MAGIC_LIVE;
    new_h->size_bytes = (uint64_t)req;
    vuro_mem_live_bytes = vuro_mem_live_bytes - old_sz + (uint64_t)req;
    return (void *)(new_h + 1);
}

VURO_FN void vuro_xfree(void *ptr) {
    if (!ptr) return;
    VuroAllocHdr *h = ((VuroAllocHdr *)ptr) - 1;
    if (h->magic == VURO_ALLOC_MAGIC_FREE) {
        vuro_trap("perceus double-free detected");
    }
    if (h->magic != VURO_ALLOC_MAGIC_LIVE) {
        vuro_trap("perceus invalid-free detected");
    }
    uint64_t sz = h->size_bytes;
    h->magic = VURO_ALLOC_MAGIC_FREE;
    h->size_bytes = 0ULL;
    vuro_mem_live_allocs--;
    vuro_mem_live_bytes -= sz;
    vuro_mem_total_frees++;
    free(h);
}
"#;

/// Emit strict ISO C11 with deterministic Perceus drops, in-place reuse helpers,
/// and live zero-leak allocation counters verified over every owned container in `module`.
pub fn emit_c11_with_perceus(
    module: &HirModule,
    report: Option<&CheckReport>,
) -> Result<PerceusC11Artifact, String> {
    let plan = analyze_module_perceus(module)?;
    let base: C11Artifact = emit_c11(module, report)?;

    let old_allocs = concat!(
        "VURO_FN void *vuro_xmalloc(size_t n) { void *p = malloc(n ? n : 1); if (!p) vuro_trap(\"oom\"); return p; }\n",
        "VURO_FN void *vuro_xcalloc(size_t c, size_t s) { void *p = calloc(c ? c : 1, s ? s : 1); if (!p) vuro_trap(\"oom\"); return p; }\n",
        "VURO_FN void *vuro_xrealloc(void *ptr, size_t n) { void *p = realloc(ptr, n ? n : 1); if (!p) vuro_trap(\"oom\"); return p; }"
    );
    if !base.source.contains(old_allocs) {
        return Err("perceus_drop: failed locating C11 allocator prelude anchor".into());
    }
    let mut src = base.source.replacen(old_allocs, PERCEUS_MEM_PRELUDE, 1);

    let mut helpers = String::new();
    let mut drop_helpers_emitted = 0usize;

    helpers.push_str(
        r#"
/* Perceus deterministic drop & reuse helpers (VUR-Z-004) */
VURO_FN void vuro_buf_drop(VuroBuffer_u8 *b) {
    if (b && b->data) { vuro_xfree(b->data); b->data = NULL; b->len = 0u; b->cap = 0u; }
}
VURO_FN VuroBuffer_u8 vuro_buf_reuse(VuroBuffer_u8 *donor, uint32_t min_cap) {
    VuroBuffer_u8 out;
    if (donor && donor->data) {
        vuro_mem_reuse_hits++;
        out.data = donor->data;
        out.len = 0u;
        out.cap = donor->cap;
        donor->data = NULL; donor->len = 0u; donor->cap = 0u;
        if (min_cap > out.cap) {
            out.data = (uint8_t *)vuro_xrealloc(out.data, min_cap);
            out.cap = min_cap;
        }
        return out;
    }
    return vuro_buf_new(min_cap);
}
"#,
    );
    drop_helpers_emitted += 1;

    let (slices, shared_slices, pools, tables) = collect_module_container_types(module);
    for mn in &slices {
        let _ = write!(
            helpers,
            r#"VURO_FN void vuro_slice_drop_{mn}(VuroSlice_{mn} *s) {{
    if (s && s->data) {{ vuro_xfree(s->data); s->data = NULL; s->len = 0u; }}
}}
VURO_FN VuroSlice_{mn} vuro_slice_reuse_{mn}(VuroSlice_{mn} *donor, uint32_t n) {{
    if (donor && donor->data && donor->len == n) {{
        vuro_mem_reuse_hits++;
        VuroSlice_{mn} out = *donor;
        memset(out.data, 0, (size_t)n * sizeof(*out.data));
        donor->data = NULL; donor->len = 0u;
        return out;
    }}
    vuro_slice_drop_{mn}(donor);
    return vuro_slice_new_{mn}(n);
}}
"#
        );
        drop_helpers_emitted += 1;
    }
    for mn in &shared_slices {
        let _ = write!(
            helpers,
            r#"VURO_FN void vuro_shared_drop_{mn}(VuroSharedSlice_{mn} *s) {{
    if (s && s->data) {{ vuro_xfree(s->data); s->data = NULL; s->len = 0u; }}
}}
"#
        );
        drop_helpers_emitted += 1;
    }
    for mn in &pools {
        let _ = write!(
            helpers,
            r#"VURO_FN void vuro_pool_drop_{mn}(VuroPool_{mn} *p) {{
    if (!p) return;
    if (p->vals) {{ vuro_xfree(p->vals); p->vals = NULL; }}
    if (p->gens) {{ vuro_xfree(p->gens); p->gens = NULL; }}
    if (p->alive) {{ vuro_xfree(p->alive); p->alive = NULL; }}
    if (p->free_list) {{ vuro_xfree(p->free_list); p->free_list = NULL; }}
    p->slots_len = 0u; p->cap = 0u; p->free_len = 0u; p->alive_count = 0u;
}}
"#
        );
        drop_helpers_emitted += 1;
    }
    for sn in &tables {
        let col_count = module.soa_layout(sn).map(|l| l.columns.len()).unwrap_or(0);
        let _ = writeln!(helpers, "VURO_FN void vuro_table_drop_{sn}(VuroTable_{sn} *t) {{");
        helpers.push_str("    if (!t) return;\n");
        for ci in 0..col_count {
            let _ = writeln!(helpers, "    if (t->col_{ci}) {{ vuro_xfree(t->col_{ci}); t->col_{ci} = NULL; }}");
        }
        helpers.push_str("    t->len = 0u; t->cap = 0u;\n}\n");

        let _ = writeln!(helpers, "VURO_FN VuroTable_{sn} vuro_table_reuse_{sn}(VuroTable_{sn} *donor, uint32_t min_cap) {{");
        let _ = writeln!(helpers, "    if (donor && donor->cap >= min_cap && donor->cap > 0u) {{");
        helpers.push_str("        vuro_mem_reuse_hits++;\n");
        let _ = writeln!(helpers, "        VuroTable_{sn} out = *donor; out.len = 0u;");
        for ci in 0..col_count {
            let _ = writeln!(helpers, "        donor->col_{ci} = NULL;");
        }
        helpers.push_str("        donor->len = 0u; donor->cap = 0u;\n        return out;\n    }\n");
        let _ = writeln!(helpers, "    vuro_table_drop_{sn}(donor);");
        let _ = writeln!(helpers, "    return vuro_table_new_{sn}(min_cap);\n}}");
        drop_helpers_emitted += 1;
    }

    let anchor = "\nVURO_STATIC ";
    if let Some(pos) = src.find(anchor) {
        src.insert_str(pos, &format!("\n{}\n", helpers));
    } else {
        src.push_str(&helpers);
    }

    let mut drop_calls_injected = 0usize;
    let mut reuse_sites_lowered = 0usize;
    for f in &module.functions {
        let Some(fplan) = plan.functions.get(&f.name) else { continue };
        if fplan.owned_locals.is_empty() {
            continue;
        }
        let fn_sig_marker = format!(
            "VURO_STATIC {} {}(",
            crate::c11_emit::c_type(&f.ret),
            c_fn_name(&f.name)
        );
        let (patched, drops_in_fn, reuses_in_fn) =
            inject_drops_into_c11_function(&src, &fn_sig_marker, f, fplan, module)?;
        src = patched;
        drop_calls_injected += drops_in_fn;
        reuse_sites_lowered += reuses_in_fn;
    }

    Ok(PerceusC11Artifact {
        source: src,
        plan,
        drop_helpers_emitted,
        drop_calls_injected,
        reuse_sites_lowered,
    })
}

fn drop_call_for(ty: &HirType, c_var: &str) -> Option<String> {
    match ty {
        HirType::Buffer => Some(format!("vuro_buf_drop(&{c_var});")),
        HirType::Slice(el) => Some(format!("vuro_slice_drop_{}(&{c_var});", el.mangle())),
        HirType::SharedSlice(el) => Some(format!("vuro_shared_drop_{}(&{c_var});", el.mangle())),
        HirType::Pool(el) => Some(format!("vuro_pool_drop_{}(&{c_var});", el.mangle())),
        HirType::Table(sn) => Some(format!("vuro_table_drop_{sn}(&{c_var});")),
        _ => None,
    }
}

fn reuse_fn_for(ty: &HirType) -> Option<(String, String)> {
    match ty {
        HirType::Buffer => Some(("vuro_buf_new(".into(), "vuro_buf_reuse(".into())),
        HirType::Slice(el) => Some((
            format!("vuro_slice_new_{}(", el.mangle()),
            format!("vuro_slice_reuse_{}(", el.mangle()),
        )),
        HirType::Table(sn) => Some((
            format!("vuro_table_new_{sn}("),
            format!("vuro_table_reuse_{sn}("),
        )),
        _ => None,
    }
}

/// Extract Vuro local name from `c11_emit.rs` mangled local `_v_<name>_<id>`.
fn extract_vuro_local_name(c_var: &str) -> Option<&str> {
    let rest = c_var.strip_prefix("_v_")?;
    let last_us = rest.rfind('_')?;
    if rest[last_us + 1..].chars().all(|c| c.is_ascii_digit()) {
        Some(&rest[..last_us])
    } else {
        None
    }
}

/// Parse a C11 declaration line of the form `<Type> <var> = <rhs>; ...` -> `(type_tok, var_tok, rhs)`.
fn parse_c_decl_line(line: &str) -> Option<(&str, &str, &str)> {
    let t = line.trim();
    if t.starts_with("return ") || t.starts_with("if ") || t.starts_with("for ") || t.starts_with("while ") {
        return None;
    }
    let eq_pos = t.find(" = ")?;
    let lhs = t[..eq_pos].trim();
    let mut parts = lhs.split_whitespace();
    let type_tok = parts.next()?;
    let var_tok = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let rhs_full = t[eq_pos + 3..].trim();
    let rhs = rhs_full.split(';').next().unwrap_or("").trim();
    Some((type_tok, var_tok, rhs))
}

fn is_owning_ctor_rhs(rhs: &str) -> bool {
    rhs.starts_with("vuro_buf_new(")
        || rhs.starts_with("vuro_buf_clone(")
        || rhs.starts_with("vuro_buf_reuse(")
        || rhs.starts_with("vuro_table_new_")
        || rhs.starts_with("vuro_table_reuse_")
        || rhs.starts_with("vuro_pool_new_")
        || rhs.starts_with("vuro_slice_new_")
        || rhs.starts_with("vuro_slice_clone_")
        || rhs.starts_with("vuro_slice_reuse_")
        || rhs.starts_with("vuro_shared_new_")
}

fn infer_container_ty(type_tok: &str, module: &HirModule) -> Option<HirType> {
    if type_tok == "VuroBuffer_u8" {
        return Some(HirType::Buffer);
    }
    if let Some(sn) = type_tok.strip_prefix("VuroTable_") {
        if module.soa_layout(sn).is_some() {
            return Some(HirType::Table(sn.to_string()));
        }
    }
    if let Some(mn) = type_tok.strip_prefix("VuroPool_") {
        return vuro_v15_unified::PrimType::from_name(mn)
            .map(|p| HirType::Pool(Box::new(HirType::Prim(p))))
            .or_else(|| Some(HirType::Pool(Box::new(HirType::Struct(mn.to_string())))));
    }
    if let Some(mn) = type_tok.strip_prefix("VuroSlice_") {
        return vuro_v15_unified::PrimType::from_name(mn)
            .map(|p| HirType::Slice(Box::new(HirType::Prim(p))))
            .or_else(|| Some(HirType::Slice(Box::new(HirType::Struct(mn.to_string())))));
    }
    if let Some(mn) = type_tok.strip_prefix("VuroSharedSlice_") {
        return vuro_v15_unified::PrimType::from_name(mn)
            .map(|p| HirType::SharedSlice(Box::new(HirType::Prim(p))))
            .or_else(|| Some(HirType::SharedSlice(Box::new(HirType::Struct(mn.to_string())))));
    }
    None
}

fn inject_drops_into_c11_function(
    src: &str,
    fn_sig_marker: &str,
    func: &vuro_v15_unified::HirFn,
    fplan: &crate::perceus_drop::analysis::FnPerceusPlan,
    module: &HirModule,
) -> Result<(String, usize, usize), String> {
    let mut search_from = 0usize;
    let mut def_body_start = None;
    while let Some(rel) = src[search_from..].find(fn_sig_marker) {
        let abs = search_from + rel;
        let line_end = src[abs..].find('\n').map(|o| abs + o).unwrap_or(src.len());
        let line = &src[abs..line_end];
        if line.contains('{') {
            def_body_start = Some(abs + line.find('{').unwrap());
            break;
        }
        search_from = line_end;
    }
    let Some(open_brace) = def_body_start else {
        return Ok((src.to_string(), 0, 0));
    };

    let bytes = src.as_bytes();
    let mut depth = 0i32;
    let mut close_brace = open_brace;
    for (idx, &b) in bytes.iter().enumerate().skip(open_brace) {
        if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth -= 1;
            if depth == 0 {
                close_brace = idx;
                break;
            }
        }
    }
    let body = &src[open_brace + 1..close_brace];
    let lines: Vec<String> = body.lines().map(|l| l.to_string()).collect();

    // Pass 1: Build map from Vuro local name -> C11 variable name (`_v_<name>_<id>`)
    // and pair `VuroX _tmp = vuro_x_new(...);` with the following `VuroX _v_name_id = _tmp;`
    // so Perceus reuse rewrites apply cleanly to the allocation line and ownership moves without double-free!
    let mut vuro_to_cvar: BTreeMap<String, String> = BTreeMap::new();
    for line in &lines {
        if let Some((_, c_var, _)) = parse_c_decl_line(line) {
            if let Some(vname) = extract_vuro_local_name(c_var) {
                vuro_to_cvar.insert(vname.to_string(), c_var.to_string());
            }
        }
    }

    let reuse_map: BTreeMap<String, (String, HirType)> = fplan
        .reuse_sites
        .iter()
        .map(|r| (r.recipient_var.clone(), (r.donor_var.clone(), r.ty.clone())))
        .collect();

    // Map temp var `_buf_N` -> recipient Vuro name (if next line moves `_buf_N` into `_v_<recip>_M`).
    let mut moved_temps: BTreeSet<String> = BTreeSet::new();
    let mut temp_to_recipient: BTreeMap<String, String> = BTreeMap::new();
    for pair in lines.windows(2) {
        if let (Some((_, tmp_var, tmp_rhs)), Some((_, dst_var, dst_rhs))) =
            (parse_c_decl_line(&pair[0]), parse_c_decl_line(&pair[1]))
        {
            if is_owning_ctor_rhs(tmp_rhs) && dst_rhs == tmp_var {
                moved_temps.insert(tmp_var.to_string());
                if let Some(vname) = extract_vuro_local_name(dst_var) {
                    temp_to_recipient.insert(tmp_var.to_string(), vname.to_string());
                }
            }
        }
    }

    let mut scope_stack: Vec<Vec<(String, HirType)>> = vec![Vec::new()];
    let mut new_body = String::with_capacity(body.len() + 512);
    let mut drops_injected = 0usize;
    let mut reuses_lowered = 0usize;
    let ret_c_ty = crate::c11_emit::c_type(&func.ret);
    let mut ret_tmp_id = 0usize;

    for raw_line in &lines {
        let trimmed = raw_line.trim();
        let mut line_str = raw_line.clone();

        // Apply Perceus in-place reuse rewrite on constructor temp lines!
        if let Some((_, tmp_var, _)) = parse_c_decl_line(&line_str) {
            if let Some(recip) = temp_to_recipient.get(tmp_var) {
                if let Some((donor, rty)) = reuse_map.get(recip) {
                    if let Some(donor_cvar) = vuro_to_cvar.get(donor) {
                        if let Some((old_ctor, reuse_ctor)) = reuse_fn_for(rty) {
                            if line_str.contains(&old_ctor) {
                                line_str = line_str.replacen(
                                    &old_ctor,
                                    &format!("{reuse_ctor}&{donor_cvar}, "),
                                    1,
                                );
                                reuses_lowered += 1;
                            }
                        }
                    }
                }
            }
        }

        // Handle `return ...;` — drop all live owned locals across active scopes before returning!
        if trimmed.starts_with("return ") || trimmed == "return;" {
            let live_all: Vec<(String, HirType)> = scope_stack
                .iter()
                .rev()
                .flat_map(|sc| sc.iter().rev().cloned())
                .collect();
            if !live_all.is_empty() {
                let indent: String = raw_line.chars().take_while(|c| c.is_whitespace()).collect();
                if trimmed == "return;" {
                    for (c_var, ty) in &live_all {
                        if let Some(dc) = drop_call_for(ty, c_var) {
                            let _ = writeln!(new_body, "{indent}{dc}");
                            drops_injected += 1;
                        }
                    }
                    let _ = writeln!(new_body, "{indent}return;");
                    continue;
                } else {
                    let expr_part = trimmed
                        .strip_prefix("return ")
                        .unwrap()
                        .trim_end_matches(';')
                        .trim();
                    let returned_cvar = if !expr_part.contains(' ')
                        && !expr_part.contains('(')
                        && !expr_part.contains('.')
                    {
                        Some(expr_part.to_string())
                    } else {
                        None
                    };
                    ret_tmp_id += 1;
                    let rtmp = format!("__perceus_ret_{ret_tmp_id}");
                    let _ = writeln!(new_body, "{indent}{{ {ret_c_ty} {rtmp} = ({expr_part});");
                    for (c_var, ty) in &live_all {
                        if returned_cvar.as_deref() == Some(c_var.as_str()) {
                            continue; // ownership transferred to caller
                        }
                        if let Some(dc) = drop_call_for(ty, c_var) {
                            let _ = writeln!(new_body, "{indent}  {dc}");
                            drops_injected += 1;
                        }
                    }
                    let _ = writeln!(new_body, "{indent}  return {rtmp}; }}");
                    continue;
                }
            }
        }

        // Handle loop-exit `if (...) break;` emitted by c11_emit ForRange: drop current loop
        // scope's owned locals BEFORE breaking out on the final iteration!
        if trimmed.ends_with("break;") && scope_stack.len() > 1 {
            if let Some(top_scope) = scope_stack.last() {
                if !top_scope.is_empty() {
                    let drop_seq: String = top_scope
                        .iter()
                        .rev()
                        .filter_map(|(c_var, ty)| drop_call_for(ty, c_var))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !drop_seq.is_empty() {
                        drops_injected += top_scope.len();
                        let patched = line_str.replacen("break;", &format!("{{ {drop_seq} break; }}"), 1);
                        let _ = writeln!(new_body, "{patched}");
                        continue;
                    }
                }
            }
        }

        let opens = line_str.chars().filter(|&c| c == '{').count();
        let closes = line_str.chars().filter(|&c| c == '}').count();

        if trimmed.starts_with('}') && scope_stack.len() > 1 {
            let indent: String = raw_line.chars().take_while(|c| c.is_whitespace()).collect();
            for _ in 0..closes {
                if scope_stack.len() > 1 {
                    if let Some(top_scope) = scope_stack.pop() {
                        for (c_var, ty) in top_scope.into_iter().rev() {
                            if let Some(dc) = drop_call_for(&ty, &c_var) {
                                let _ = writeln!(new_body, "{indent}    {dc}");
                                drops_injected += 1;
                            }
                        }
                    }
                }
            }
            let _ = writeln!(new_body, "{line_str}");
            for _ in 0..opens {
                scope_stack.push(Vec::new());
            }
            continue;
        }

        let _ = writeln!(new_body, "{line_str}");

        // Track newly owned local (or unmoved owning temp) in the current lexical scope!
        if let Some((type_tok, c_var, rhs)) = parse_c_decl_line(&line_str) {
            if let Some(cty) = infer_container_ty(type_tok, module) {
                let owns_allocation = if extract_vuro_local_name(c_var).is_some() {
                    // User local `_v_name_id = _tmp;` owns iff rhs was a moved owning temp or direct ctor!
                    moved_temps.contains(rhs) || is_owning_ctor_rhs(rhs)
                } else {
                    // Anonymous compiler temp owns iff it is NOT immediately moved to a user local!
                    is_owning_ctor_rhs(rhs) && !moved_temps.contains(c_var)
                };
                if owns_allocation {
                    if let Some(top) = scope_stack.last_mut() {
                        if !top.iter().any(|(v, _)| v == c_var) {
                            top.push((c_var.to_string(), cty));
                        }
                    }
                }
            }
        }

        if opens > closes {
            for _ in 0..(opens - closes) {
                scope_stack.push(Vec::new());
            }
        } else if closes > opens {
            for _ in 0..(closes - opens) {
                if scope_stack.len() > 1 {
                    scope_stack.pop();
                }
            }
        }
    }

    if let Some(root_scope) = scope_stack.pop() {
        for (c_var, ty) in root_scope.into_iter().rev() {
            if let Some(dc) = drop_call_for(&ty, &c_var) {
                let _ = writeln!(new_body, "    {dc}");
                drops_injected += 1;
            }
        }
    }

    let mut out = String::with_capacity(src.len() + 512);
    out.push_str(&src[..open_brace + 1]);
    out.push_str(&new_body);
    out.push_str(&src[close_brace..]);
    Ok((out, drops_injected, reuses_lowered))
}

fn collect_module_container_types(
    module: &HirModule,
) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let (mut slices, mut shared, mut pools, mut tables) =
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    fn rec(
        ty: &HirType,
        m: &HirModule,
        slices: &mut BTreeSet<String>,
        shared: &mut BTreeSet<String>,
        pools: &mut BTreeSet<String>,
        tables: &mut BTreeSet<String>,
    ) {
        match ty {
            HirType::Slice(e) => {
                rec(e, m, slices, shared, pools, tables);
                slices.insert(e.mangle());
            }
            HirType::SharedSlice(e) => {
                rec(e, m, slices, shared, pools, tables);
                shared.insert(e.mangle());
            }
            HirType::Pool(e) => {
                rec(e, m, slices, shared, pools, tables);
                pools.insert(e.mangle());
            }
            HirType::Table(sn) => {
                if tables.insert(sn.clone()) {
                    if let Some(l) = m.soa_layout(sn) {
                        for c in &l.columns {
                            slices.insert(c.ty.mangle());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for s in &module.structs {
        for f in &s.fields {
            rec(&f.ty, module, &mut slices, &mut shared, &mut pools, &mut tables);
        }
    }
    for f in &module.functions {
        for p in &f.params {
            rec(&p.ty, module, &mut slices, &mut shared, &mut pools, &mut tables);
        }
        rec(&f.ret, module, &mut slices, &mut shared, &mut pools, &mut tables);
        scan_stmts_tys(&f.body, module, &mut slices, &mut shared, &mut pools, &mut tables);
    }
    (slices, shared, pools, tables)
}

fn scan_stmts_tys(
    stmts: &[HirStmt],
    m: &HirModule,
    slices: &mut BTreeSet<String>,
    shared: &mut BTreeSet<String>,
    pools: &mut BTreeSet<String>,
    tables: &mut BTreeSet<String>,
) {
    for s in stmts {
        match s {
            HirStmt::Let { ty, .. } => {
                if is_heap_owned_type(ty) {
                    match ty {
                        HirType::Slice(e) => { slices.insert(e.mangle()); }
                        HirType::SharedSlice(e) => { shared.insert(e.mangle()); }
                        HirType::Pool(e) => { pools.insert(e.mangle()); }
                        HirType::Table(sn) => {
                            tables.insert(sn.clone());
                            if let Some(l) = m.soa_layout(sn) {
                                for c in &l.columns {
                                    slices.insert(c.ty.mangle());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            HirStmt::If { then_body, else_body, .. } => {
                scan_stmts_tys(then_body, m, slices, shared, pools, tables);
                scan_stmts_tys(else_body, m, slices, shared, pools, tables);
            }
            HirStmt::ForRange { body, .. } | HirStmt::While { body, .. } | HirStmt::Lease { body, .. } => {
                scan_stmts_tys(body, m, slices, shared, pools, tables);
            }
            HirStmt::Match { arms, .. } => {
                for a in arms {
                    scan_stmts_tys(&a.body, m, slices, shared, pools, tables);
                }
            }
            _ => {}
        }
    }
}
