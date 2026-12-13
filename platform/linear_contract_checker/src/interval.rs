// SPDX-License-Identifier: Apache-2.0
//! Decidable `O(V*E)` Linear-Interval & Difference-Bound Abstract Domain.
//!
//! Represents integer intervals `[lo, hi]`, symbolic difference constraints `x - y <= c`
//! (with `ZERO = 0`), disequalities `x - y != k` with integer tightening, and loop-attained
//! symbolic endpoints for sound static OOB / div-by-zero proofs.

use std::collections::{BTreeMap, HashMap};

pub type VarId = usize;
pub const ZERO: VarId = 0;
pub const INF: i128 = i128::MAX / 8;
pub const MAX_DBM_VARS: usize = 64;
const MAX_SPARSE_EDGES: usize = 256;

#[inline]
fn sat_add(a: i128, b: i128) -> i128 {
    if a >= INF || b >= INF { return INF; }
    let s = a.saturating_add(b);
    if s >= INF { INF } else if s <= -INF { -INF } else { s }
}

/// Closed integer interval `[lo, hi]` (`None` denotes unbounded `-inf` / `+inf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval { pub lo: Option<i128>, pub hi: Option<i128> }

impl Interval {
    pub const TOP: Self = Self { lo: None, hi: None };
    pub const NON_NEG: Self = Self { lo: Some(0), hi: None };
    pub const fn exact(v: i128) -> Self { Self { lo: Some(v), hi: Some(v) } }
    pub const fn range(lo: i128, hi: i128) -> Self { Self { lo: Some(lo), hi: Some(hi) } }
    pub fn is_empty(self) -> bool { matches!((self.lo, self.hi), (Some(l), Some(h)) if l > h) }
    pub fn excludes_zero(self) -> bool { matches!(self.lo, Some(l) if l > 0) || matches!(self.hi, Some(h) if h < 0) }
    pub fn is_definitely_zero(self) -> bool { self.lo == Some(0) && self.hi == Some(0) }

    pub fn join(self, o: Self) -> Self {
        Self {
            lo: match (self.lo, o.lo) { (Some(a), Some(b)) => Some(a.min(b)), _ => None },
            hi: match (self.hi, o.hi) { (Some(a), Some(b)) => Some(a.max(b)), _ => None },
        }
    }

    pub fn widen(self, next: Self) -> Self {
        Self {
            lo: match (self.lo, next.lo) { (Some(a), Some(b)) if b >= a => Some(a), _ => None },
            hi: match (self.hi, next.hi) { (Some(a), Some(b)) if b <= a => Some(a), _ => None },
        }
    }

    pub fn add(self, o: Self) -> Self {
        Self {
            lo: match (self.lo, o.lo) { (Some(a), Some(b)) => Some(sat_add(a, b)), _ => None },
            hi: match (self.hi, o.hi) { (Some(a), Some(b)) => Some(sat_add(a, b)), _ => None },
        }
    }

    pub fn neg(self) -> Self {
        Self { lo: self.hi.map(i128::saturating_neg), hi: self.lo.map(i128::saturating_neg) }
    }

    pub fn sub(self, o: Self) -> Self { self.add(o.neg()) }

    pub fn mul(self, o: Self) -> Self {
        if self.is_definitely_zero() || o.is_definitely_zero() { return Self::exact(0); }
        match (self.lo, self.hi, o.lo, o.hi) {
            (Some(a), Some(b), Some(c), Some(d)) => {
                let (p1, p2, p3, p4) = (a.saturating_mul(c), a.saturating_mul(d), b.saturating_mul(c), b.saturating_mul(d));
                Self::range(p1.min(p2).min(p3).min(p4), p1.max(p2).max(p3).max(p4))
            }
            (Some(a), _, Some(c), _) if a >= 0 && c >= 0 => Self { lo: Some(a.saturating_mul(c)), hi: None },
            _ => Self::TOP,
        }
    }

    pub fn format_range(self) -> String {
        let l = self.lo.map_or_else(|| "-inf".into(), |v| v.to_string());
        let h = self.hi.map_or_else(|| "+inf".into(), |v| v.to_string());
        format!("[{}, {}]", l, h)
    }
}

/// Intern table mapping variable & container-length symbols to compact `VarId`s.
#[derive(Debug, Clone)]
pub struct VarTable { names: Vec<String>, by_name: HashMap<String, VarId> }

impl Default for VarTable { fn default() -> Self { Self::new() } }

impl VarTable {
    pub fn new() -> Self {
        let mut by_name = HashMap::new();
        by_name.insert("0".to_string(), ZERO);
        Self { names: vec!["0".to_string()], by_name }
    }

    pub fn intern(&mut self, name: &str) -> VarId {
        if let Some(&id) = self.by_name.get(name) { return id; }
        let id = self.names.len();
        self.names.push(name.to_string());
        self.by_name.insert(name.to_string(), id);
        id
    }

    pub fn intern_len(&mut self, container: &str) -> VarId { let s = format!("@len({})", container); self.intern(&s) }
    pub fn lookup(&self, name: &str) -> Option<VarId> { self.by_name.get(name).copied() }
    pub fn name(&self, id: VarId) -> &str { self.names.get(id).map(String::as_str).unwrap_or("?") }
    pub fn len(&self) -> usize { self.names.len() }

    pub fn display_name(&self, id: VarId) -> String {
        let raw = self.name(id);
        raw.strip_prefix("@len(").and_then(|s| s.strip_suffix(')')).map(|c| format!("{}.len()", c)).unwrap_or_else(|| raw.to_string())
    }
}

/// Extracted linear / affine representation of an HIR integer expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinExpr {
    Const(i128),
    Affine { var: VarId, offset: i128 },
    Diff { pos: VarId, neg: VarId, offset: i128 },
    Sum { a: VarId, b: VarId, offset: i128 },
    Scaled { coeff: i128, var: VarId, offset: i128 },
    NonLinear,
}

impl LinExpr {
    pub fn add_const(self, c: i128) -> Self {
        match self {
            Self::Const(v) => Self::Const(sat_add(v, c)),
            Self::Affine { var, offset } => Self::Affine { var, offset: sat_add(offset, c) },
            Self::Diff { pos, neg, offset } => Self::Diff { pos, neg, offset: sat_add(offset, c) },
            Self::Sum { a, b, offset } => Self::Sum { a, b, offset: sat_add(offset, c) },
            Self::Scaled { coeff, var, offset } => Self::Scaled { coeff, var, offset: sat_add(offset, c) },
            Self::NonLinear => Self::NonLinear,
        }
    }

    pub fn negate(self) -> Self {
        match self {
            Self::Const(v) => Self::Const(v.saturating_neg()),
            Self::Affine { var, offset } => Self::Diff { pos: ZERO, neg: var, offset: offset.saturating_neg() },
            Self::Diff { pos: ZERO, neg, offset } => Self::Affine { var: neg, offset: offset.saturating_neg() },
            Self::Diff { pos, neg, offset } => Self::Diff { pos: neg, neg: pos, offset: offset.saturating_neg() },
            Self::Scaled { coeff, var, offset } => Self::Scaled { coeff: coeff.saturating_neg(), var, offset: offset.saturating_neg() },
            _ => Self::NonLinear,
        }
    }

    pub fn add(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::Const(a), b) => b.add_const(a),
            (a, Self::Const(b)) => a.add_const(b),
            (Self::Affine { var: a, offset: oa }, Self::Affine { var: b, offset: ob }) => {
                if a == b { Self::Scaled { coeff: 2, var: a, offset: sat_add(oa, ob) } }
                else { Self::Sum { a, b, offset: sat_add(oa, ob) } }
            }
            (Self::Affine { var: a, offset: oa }, Self::Diff { pos: ZERO, neg: b, offset: ob })
            | (Self::Diff { pos: ZERO, neg: b, offset: ob }, Self::Affine { var: a, offset: oa }) => {
                if a == b { Self::Const(sat_add(oa, ob)) }
                else { Self::Diff { pos: a, neg: b, offset: sat_add(oa, ob) } }
            }
            _ => Self::NonLinear,
        }
    }

    pub fn sub(self, rhs: Self) -> Self {
        match (self, rhs) {
            (a, Self::Const(b)) => a.add_const(b.saturating_neg()),
            (Self::Affine { var: a, offset: oa }, Self::Affine { var: b, offset: ob }) => {
                if a == b { Self::Const(sat_add(oa, ob.saturating_neg())) }
                else { Self::Diff { pos: a, neg: b, offset: sat_add(oa, ob.saturating_neg()) } }
            }
            (a, b) => a.add(b.negate()),
        }
    }

    pub fn mul(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::Const(0), _) | (_, Self::Const(0)) => Self::Const(0),
            (Self::Const(1), o) | (o, Self::Const(1)) => o,
            (Self::Const(-1), o) | (o, Self::Const(-1)) => o.negate(),
            (Self::Const(a), Self::Const(b)) => Self::Const(a.saturating_mul(b)),
            (Self::Const(k), Self::Affine { var, offset }) | (Self::Affine { var, offset }, Self::Const(k)) => {
                Self::Scaled { coeff: k, var, offset: k.saturating_mul(offset) }
            }
            (Self::Const(k), Self::Scaled { coeff, var, offset }) | (Self::Scaled { coeff, var, offset }, Self::Const(k)) => {
                Self::Scaled { coeff: k.saturating_mul(coeff), var, offset: k.saturating_mul(offset) }
            }
            _ => Self::NonLinear,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttainedEndpoint { pub base: VarId, pub offset: i128, pub bound_label: String, pub inclusive_range: bool }

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttainedBounds { pub lower: Option<AttainedEndpoint>, pub upper: Option<AttainedEndpoint> }

/// Difference-logic + interval + disequality abstract state (`dist[u * n + v]` bounds `v - u`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinState {
    pub bottom: bool,
    needs_close: bool,
    n: usize,
    dist: Vec<i128>,
    extra_intervals: BTreeMap<VarId, Interval>,
    sparse_edges: Vec<(VarId, VarId, i128)>,
    neqs: Vec<(VarId, VarId, i128)>,
    pub attained: BTreeMap<VarId, AttainedBounds>,
    pub non_linear_vars: BTreeMap<VarId, String>,
}

impl Default for LinState { fn default() -> Self { Self::top(1) } }

impl LinState {
    pub fn top(initial_vars: usize) -> Self {
        let n = initial_vars.clamp(1, MAX_DBM_VARS);
        let mut dist = vec![INF; n * n];
        for i in 0..n { dist[i * n + i] = 0; }
        Self {
            bottom: false, needs_close: false, n, dist, extra_intervals: BTreeMap::new(),
            sparse_edges: Vec::new(), neqs: Vec::new(), attained: BTreeMap::new(), non_linear_vars: BTreeMap::new(),
        }
    }

    pub fn bottom() -> Self { let mut s = Self::top(1); s.bottom = true; s }

    pub fn ensure_var(&mut self, id: VarId) {
        if id < self.n { return; }
        if id < MAX_DBM_VARS {
            let new_n = (id + 1).next_power_of_two().min(MAX_DBM_VARS);
            let mut next = vec![INF; new_n * new_n];
            for i in 0..new_n { next[i * new_n + i] = 0; }
            for u in 0..self.n {
                next[u * new_n..u * new_n + self.n].copy_from_slice(&self.dist[u * self.n..u * self.n + self.n]);
            }
            self.n = new_n;
            self.dist = next;
        } else {
            self.extra_intervals.entry(id).or_insert(Interval::TOP);
        }
    }

    #[inline]
    fn get_cell(&self, u: VarId, v: VarId) -> i128 {
        if u == v { 0 } else if u < self.n && v < self.n { self.dist[u * self.n + v] } else { INF }
    }

    /// Add `x - y <= c` (edge `y -> x` weight `c`) with zero-alloc incremental closure.
    pub fn add_diff(&mut self, x: VarId, y: VarId, c: i128) {
        if self.bottom { return; }
        if x == y { if c < 0 { self.bottom = true; } return; }
        self.ensure_var(x);
        self.ensure_var(y);
        if x < MAX_DBM_VARS && y < MAX_DBM_VARS {
            if self.relax_dense_edge(y, x, c) { self.tighten_neqs(); }
        } else if y == ZERO {
            let iv = self.extra_intervals.entry(x).or_insert(Interval::TOP);
            iv.hi = Some(iv.hi.map_or(c, |h| h.min(c)));
            if iv.is_empty() { self.bottom = true; }
        } else if x == ZERO {
            let lb = c.saturating_neg();
            let iv = self.extra_intervals.entry(y).or_insert(Interval::TOP);
            iv.lo = Some(iv.lo.map_or(lb, |l| l.max(lb)));
            if iv.is_empty() { self.bottom = true; }
        } else if self.sparse_edges.len() < MAX_SPARSE_EDGES {
            if let Some(e) = self.sparse_edges.iter_mut().find(|e| e.0 == y && e.1 == x) { e.2 = e.2.min(c); }
            else { self.sparse_edges.push((y, x, c)); }
        }
    }

    #[inline]
    fn relax_dense_edge(&mut self, from: VarId, to: VarId, c: i128) -> bool {
        if c >= self.get_cell(from, to) { return false; }
        let rev = self.get_cell(to, from);
        if rev < INF && sat_add(rev, c) < 0 { self.bottom = true; return false; }
        let n = self.n;
        self.dist[from * n + to] = c;
        let (mut preds, mut np) = ([(0usize, 0i128); MAX_DBM_VARS], 0usize);
        for u in 0..n {
            let d = self.dist[u * n + from];
            if d < INF { preds[np] = (u, d); np += 1; }
        }
        let (mut succs, mut ns) = ([(0usize, 0i128); MAX_DBM_VARS], 0usize);
        let to_row = to * n;
        for v in 0..n {
            let d = self.dist[to_row + v];
            if d < INF { succs[ns] = (v, d); ns += 1; }
        }
        for &(u, du) in &preds[..np] {
            let (du_c, u_row) = (sat_add(du, c), u * n);
            for &(v, dv) in &succs[..ns] {
                let cand = sat_add(du_c, dv);
                let cell = &mut self.dist[u_row + v];
                if cand < *cell {
                    *cell = cand;
                    if u == v && cand < 0 { self.bottom = true; return false; }
                }
            }
        }
        true
    }

    pub fn add_le_const(&mut self, x: VarId, hi: i128) { self.add_diff(x, ZERO, hi); }
    pub fn add_ge_const(&mut self, x: VarId, lo: i128) { self.add_diff(ZERO, x, lo.saturating_neg()); }
    pub fn add_eq_const(&mut self, x: VarId, val: i128) { self.add_le_const(x, val); self.add_ge_const(x, val); }
    pub fn add_eq_offset(&mut self, x: VarId, y: VarId, off: i128) { self.add_diff(x, y, off); self.add_diff(y, x, off.saturating_neg()); }

    pub fn add_neq(&mut self, x: VarId, y: VarId, k: i128) {
        if self.bottom { return; }
        if x == y { if k == 0 { self.bottom = true; } return; }
        self.ensure_var(x);
        self.ensure_var(y);
        let entry = if x < y { (x, y, k) } else { (y, x, k.saturating_neg()) };
        if !self.neqs.contains(&entry) { self.neqs.push(entry); }
        self.tighten_neqs();
    }

    fn tighten_neqs(&mut self) {
        if self.bottom || self.neqs.is_empty() { return; }
        for _ in 0..=self.neqs.len().min(8) {
            let mut updates = Vec::new();
            for &(a, b, k) in &self.neqs {
                let ub = self.upper_diff(a, b);
                let lb = self.upper_diff(b, a).map(i128::saturating_neg);
                if ub == Some(k) && lb == Some(k) { self.bottom = true; return; }
                if ub == Some(k) { updates.push((a, b, k.saturating_sub(1))); }
                if lb == Some(k) { updates.push((b, a, k.saturating_neg().saturating_sub(1))); }
            }
            if updates.is_empty() { break; }
            for (x, y, c) in updates {
                self.ensure_var(x);
                self.ensure_var(y);
                if x < MAX_DBM_VARS && y < MAX_DBM_VARS { let _ = self.relax_dense_edge(y, x, c); }
                if self.bottom { return; }
            }
        }
    }

    /// Upper bound on `x - y` (`Some(w)` means `x - y <= w`).
    pub fn upper_diff(&self, x: VarId, y: VarId) -> Option<i128> {
        if self.bottom { return None; }
        if x == y { return Some(0); }
        if x < self.n && y < self.n {
            let w = self.dist[y * self.n + x];
            return (w < INF).then_some(w);
        }
        let mut best = match (self.interval(x).hi, self.interval(y).lo) {
            (Some(hx), Some(ly)) => Some(sat_add(hx, ly.saturating_neg())),
            _ => None,
        };
        if !self.sparse_edges.is_empty() {
            if let Some(d) = self.sparse_shortest_path(y, x) { best = Some(best.map_or(d, |b| b.min(d))); }
        }
        best
    }

    /// Bounded `O(V*E)` Bellman-Ford shortest path over sparse spilled edges.
    fn sparse_shortest_path(&self, src: VarId, dst: VarId) -> Option<i128> {
        let mut dist: HashMap<VarId, i128> = HashMap::from([(src, 0)]);
        for _ in 0..self.sparse_edges.len().min(32) {
            let mut changed = false;
            for &(u, v, w) in &self.sparse_edges {
                if let Some(&du) = dist.get(&u) {
                    let cand = sat_add(du, w);
                    if cand < *dist.get(&v).unwrap_or(&INF) { dist.insert(v, cand); changed = true; }
                }
            }
            if !changed { break; }
        }
        dist.get(&dst).copied().filter(|&d| d < INF)
    }

    pub fn interval(&self, x: VarId) -> Interval {
        if x == ZERO { return Interval::exact(0); }
        if x < self.n {
            let (hi, neg_lo) = (self.dist[x], self.dist[x * self.n]);
            Interval { lo: (neg_lo < INF).then_some(neg_lo.saturating_neg()), hi: (hi < INF).then_some(hi) }
        } else {
            self.extra_intervals.get(&x).copied().unwrap_or(Interval::TOP)
        }
    }

    pub fn proves_neq(&self, x: VarId, y: VarId, k: i128) -> bool {
        if self.bottom { return true; }
        if x == y { return k != 0; }
        if self.upper_diff(x, y).map_or(false, |u| u < k) { return true; }
        if self.upper_diff(y, x).map_or(false, |r| r < k.saturating_neg()) { return true; }
        let entry = if x < y { (x, y, k) } else { (y, x, k.saturating_neg()) };
        self.neqs.contains(&entry)
    }

    pub fn proves_neq_zero(&self, x: VarId) -> bool { self.proves_neq(x, ZERO, 0) }

    pub fn forget(&mut self, v: VarId) {
        if self.bottom || v == ZERO { return; }
        if v < self.n {
            let n = self.n;
            for i in 0..n { if i != v { self.dist[v * n + i] = INF; self.dist[i * n + v] = INF; } }
            self.dist[v * n + v] = 0;
        } else {
            self.extra_intervals.remove(&v);
            self.sparse_edges.retain(|&(u, w, _)| u != v && w != v);
        }
        self.neqs.retain(|&(a, b, _)| a != v && b != v);
        self.attained.remove(&v);
        self.non_linear_vars.remove(&v);
    }

    /// Exact relational shift transfer function for `v := v + delta`.
    pub fn shift(&mut self, v: VarId, delta: i128) {
        if self.bottom || v == ZERO || delta == 0 { return; }
        self.ensure_var(v);
        if v < self.n {
            let n = self.n;
            for u in 0..n {
                if u != v {
                    if self.dist[u * n + v] < INF { self.dist[u * n + v] = sat_add(self.dist[u * n + v], delta); }
                    if self.dist[v * n + u] < INF { self.dist[v * n + u] = sat_add(self.dist[v * n + u], delta.saturating_neg()); }
                }
            }
        } else if let Some(iv) = self.extra_intervals.get_mut(&v) { *iv = iv.add(Interval::exact(delta)); }
        for (a, b, k) in &mut self.neqs {
            if *a == v { *k = sat_add(*k, delta); } else if *b == v { *k = sat_add(*k, delta.saturating_neg()); }
        }
        if let Some(att) = self.attained.get_mut(&v) {
            if let Some(lo) = &mut att.lower { lo.offset = sat_add(lo.offset, delta); }
            if let Some(hi) = &mut att.upper { hi.offset = sat_add(hi.offset, delta); }
        }
    }

    pub fn close(&mut self) {
        if self.bottom || !self.needs_close { return; }
        self.needs_close = false;
        let n = self.n;
        for k in 0..n {
            for i in 0..n {
                let dik = self.dist[i * n + k];
                if dik >= INF { continue; }
                for j in 0..n {
                    let dkj = self.dist[k * n + j];
                    if dkj < INF {
                        let cand = sat_add(dik, dkj);
                        let cell = &mut self.dist[i * n + j];
                        if cand < *cell { *cell = cand; }
                    }
                }
            }
            if self.dist[k * n + k] < 0 { self.bottom = true; return; }
        }
        self.tighten_neqs();
    }

    pub fn join(&self, other: &Self) -> Self {
        if self.bottom { return other.clone(); }
        if other.bottom { return self.clone(); }
        let n = self.n.max(other.n);
        let mut out = Self::top(n);
        out.needs_close = self.needs_close || other.needs_close;
        for u in 0..n {
            for v in 0..n { out.dist[u * n + v] = self.get_cell(u, v).max(other.get_cell(u, v)); }
        }
        for (&id, &iv_a) in &self.extra_intervals {
            if let Some(&iv_b) = other.extra_intervals.get(&id) { out.extra_intervals.insert(id, iv_a.join(iv_b)); }
        }
        for &(a, b, k) in &self.neqs { if other.proves_neq(a, b, k) && !out.neqs.contains(&(a, b, k)) { out.neqs.push((a, b, k)); } }
        for &(a, b, k) in &other.neqs { if self.proves_neq(a, b, k) && !out.neqs.contains(&(a, b, k)) { out.neqs.push((a, b, k)); } }
        for v in 1..n {
            if self.proves_neq_zero(v) && other.proves_neq_zero(v) && !out.proves_neq_zero(v) { out.neqs.push((ZERO, v, 0)); }
        }
        for (&v, ab) in &self.attained {
            if let Some(ob) = other.attained.get(&v) {
                let lower = (ab.lower == ob.lower).then(|| ab.lower.clone()).flatten();
                let upper = (ab.upper == ob.upper).then(|| ab.upper.clone()).flatten();
                if lower.is_some() || upper.is_some() { out.attained.insert(v, AttainedBounds { lower, upper }); }
            }
        }
        out.non_linear_vars = self.non_linear_vars.clone();
        for (&v, msg) in &other.non_linear_vars { out.non_linear_vars.entry(v).or_insert_with(|| msg.clone()); }
        out
    }

    pub fn widen(&self, next: &Self) -> Self {
        if self.bottom { return next.clone(); }
        if next.bottom { return self.clone(); }
        let n = self.n.max(next.n);
        let mut out = Self::top(n);
        out.needs_close = true;
        for u in 0..n {
            for v in 0..n {
                if u == v { continue; }
                let (old_w, new_w) = (self.get_cell(u, v), next.get_cell(u, v));
                out.dist[u * n + v] = if old_w < INF && new_w <= old_w { old_w } else { INF };
            }
        }
        for (&id, &old_iv) in &self.extra_intervals {
            let new_iv = next.extra_intervals.get(&id).copied().unwrap_or(Interval::TOP);
            out.extra_intervals.insert(id, old_iv.widen(new_iv));
        }
        for &(a, b, k) in &self.neqs { if next.proves_neq(a, b, k) { out.neqs.push((a, b, k)); } }
        for (&v, ab) in &self.attained { if next.attained.get(&v) == Some(ab) { out.attained.insert(v, ab.clone()); } }
        out.non_linear_vars = next.non_linear_vars.clone();
        out
    }

    pub fn eval_interval(&self, expr: &LinExpr) -> Interval {
        match expr {
            LinExpr::Const(c) => Interval::exact(*c),
            LinExpr::Affine { var, offset } => self.interval(*var).add(Interval::exact(*offset)),
            LinExpr::Diff { pos, neg, offset } => {
                let mut iv = self.interval(*pos).sub(self.interval(*neg)).add(Interval::exact(*offset));
                if let Some(ub) = self.upper_diff(*pos, *neg) {
                    let h = sat_add(ub, *offset);
                    iv.hi = Some(iv.hi.map_or(h, |cur| cur.min(h)));
                }
                if let Some(rev) = self.upper_diff(*neg, *pos) {
                    let l = sat_add(rev.saturating_neg(), *offset);
                    iv.lo = Some(iv.lo.map_or(l, |cur| cur.max(l)));
                }
                iv
            }
            LinExpr::Sum { a, b, offset } => self.interval(*a).add(self.interval(*b)).add(Interval::exact(*offset)),
            LinExpr::Scaled { coeff, var, offset } => Interval::exact(*coeff).mul(self.interval(*var)).add(Interval::exact(*offset)),
            LinExpr::NonLinear => Interval::TOP,
        }
    }

    pub fn upper_diff_expr(&self, expr: &LinExpr, target: VarId) -> Option<i128> {
        if self.bottom { return None; }
        let direct = match expr {
            LinExpr::Const(c) => self.upper_diff(ZERO, target).map(|w| sat_add(w, *c)),
            LinExpr::Affine { var, offset } => self.upper_diff(*var, target).map(|w| sat_add(w, *offset)),
            LinExpr::Diff { pos, neg, offset } => match (self.upper_diff(*pos, target), self.interval(*neg).lo) {
                (Some(u), Some(l)) => Some(sat_add(sat_add(u, l.saturating_neg()), *offset)),
                _ => None,
            },
            LinExpr::Sum { a, b, offset } => {
                let c1 = match (self.upper_diff(*a, target), self.interval(*b).hi) {
                    (Some(u), Some(h)) => Some(sat_add(sat_add(u, h), *offset)), _ => None,
                };
                let c2 = match (self.upper_diff(*b, target), self.interval(*a).hi) {
                    (Some(u), Some(h)) => Some(sat_add(sat_add(u, h), *offset)), _ => None,
                };
                match (c1, c2) { (Some(x), Some(y)) => Some(x.min(y)), (Some(x), None) | (None, Some(x)) => Some(x), _ => None }
            }
            _ => None,
        };
        let iv_b = match (self.eval_interval(expr).hi, self.interval(target).lo) {
            (Some(he), Some(lt)) => Some(sat_add(he, lt.saturating_neg())), _ => None,
        };
        match (direct, iv_b) { (Some(a), Some(b)) => Some(a.min(b)), (Some(a), None) | (None, Some(a)) => Some(a), _ => None }
    }

    pub fn lower_diff_expr(&self, expr: &LinExpr, target: VarId) -> Option<i128> {
        if self.bottom { return None; }
        let direct = match expr {
            LinExpr::Const(c) => self.upper_diff(target, ZERO).map(|w| sat_add(*c, w.saturating_neg())),
            LinExpr::Affine { var, offset } => self.upper_diff(target, *var).map(|w| sat_add(*offset, w.saturating_neg())),
            LinExpr::Diff { pos, neg, offset } => match (self.upper_diff(target, *pos), self.interval(*neg).hi) {
                (Some(w), Some(nh)) => Some(sat_add(sat_add(w.saturating_neg(), nh.saturating_neg()), *offset)),
                _ => None,
            },
            _ => None,
        };
        let iv_b = match (self.eval_interval(expr).lo, self.interval(target).hi) {
            (Some(le), Some(ht)) => Some(sat_add(le, ht.saturating_neg())), _ => None,
        };
        match (direct, iv_b) { (Some(a), Some(b)) => Some(a.max(b)), (Some(a), None) | (None, Some(a)) => Some(a), _ => None }
    }

    pub fn is_endpoint_feasible(&self, var: VarId, base: VarId, offset: i128, require_pos: Option<VarId>) -> bool {
        if self.bottom { return false; }
        let mut probe = self.clone();
        probe.add_eq_offset(var, base, offset);
        if let Some(lv) = require_pos { probe.add_ge_const(lv, 1); }
        !probe.bottom
    }

    pub fn constraints_eq(&self, other: &Self) -> bool {
        if self.bottom != other.bottom { return false; }
        if self.bottom { return true; }
        let n = self.n.max(other.n);
        for u in 0..n { for v in 0..n { if self.get_cell(u, v) != other.get_cell(u, v) { return false; } } }
        self.extra_intervals == other.extra_intervals && self.neqs == other.neqs
    }
}
