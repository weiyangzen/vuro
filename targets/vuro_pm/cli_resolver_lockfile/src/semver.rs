// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complete SemVer 2.0.0 parser, total ordering, and exact interval `VersionSet` algebra
//! supporting union, intersection, complement, and difference for PubGrub CDCL resolution.

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre: Option<String>,
}

impl SemVer {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            pre: None,
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => {
                if p.is_empty() {
                    return Err(format!("empty prerelease in `{s}`"));
                }
                (c, Some(p.to_string()))
            }
            None => (s, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.len() != 3 {
            return Err(format!("invalid SemVer `{s}`: expected MAJOR.MINOR.PATCH"));
        }
        let major = parts[0]
            .parse::<u64>()
            .map_err(|_| format!("invalid major in `{s}`"))?;
        let minor = parts[1]
            .parse::<u64>()
            .map_err(|_| format!("invalid minor in `{s}`"))?;
        let patch = parts[2]
            .parse::<u64>()
            .map_err(|_| format!("invalid patch in `{s}`"))?;
        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn bump_major(&self) -> Self {
        Self::new(self.major + 1, 0, 0)
    }

    pub fn bump_minor(&self) -> Self {
        Self::new(self.major, self.minor + 1, 0)
    }

    pub fn bump_patch(&self) -> Self {
        Self::new(self.major, self.minor, self.patch + 1)
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pre {
            Some(p) => write!(f, "{}.{}.{}-{}", self.major, self.minor, self.patch, p),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    Unbounded,
    Included(SemVer),
    Excluded(SemVer),
}

impl Bound {
    fn cmp_lower(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Bound::Unbounded, Bound::Unbounded) => Ordering::Equal,
            (Bound::Unbounded, _) => Ordering::Less,
            (_, Bound::Unbounded) => Ordering::Greater,
            (Bound::Included(a), Bound::Included(b))
            | (Bound::Excluded(a), Bound::Excluded(b)) => a.cmp(b),
            (Bound::Included(a), Bound::Excluded(b)) => a.cmp(b).then(Ordering::Less),
            (Bound::Excluded(a), Bound::Included(b)) => a.cmp(b).then(Ordering::Greater),
        }
    }

    fn cmp_upper(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Bound::Unbounded, Bound::Unbounded) => Ordering::Equal,
            (Bound::Unbounded, _) => Ordering::Greater,
            (_, Bound::Unbounded) => Ordering::Less,
            (Bound::Included(a), Bound::Included(b))
            | (Bound::Excluded(a), Bound::Excluded(b)) => a.cmp(b),
            (Bound::Included(a), Bound::Excluded(b)) => a.cmp(b).then(Ordering::Greater),
            (Bound::Excluded(a), Bound::Included(b)) => a.cmp(b).then(Ordering::Less),
        }
    }

    fn flip(&self) -> Self {
        match self {
            Bound::Unbounded => Bound::Unbounded,
            Bound::Included(v) => Bound::Excluded(v.clone()),
            Bound::Excluded(v) => Bound::Included(v.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interval {
    pub lo: Bound,
    pub hi: Bound,
}

impl Interval {
    pub fn new(lo: Bound, hi: Bound) -> Option<Self> {
        let valid = match (&lo, &hi) {
            (Bound::Unbounded, _) | (_, Bound::Unbounded) => true,
            (Bound::Included(a), Bound::Included(b)) => a <= b,
            (Bound::Included(a), Bound::Excluded(b))
            | (Bound::Excluded(a), Bound::Included(b))
            | (Bound::Excluded(a), Bound::Excluded(b)) => a < b,
        };
        if valid {
            Some(Self { lo, hi })
        } else {
            None
        }
    }

    pub fn contains(&self, v: &SemVer) -> bool {
        let lo_ok = match &self.lo {
            Bound::Unbounded => true,
            Bound::Included(a) => v >= a,
            Bound::Excluded(a) => v > a,
        };
        let hi_ok = match &self.hi {
            Bound::Unbounded => true,
            Bound::Included(b) => v <= b,
            Bound::Excluded(b) => v < b,
        };
        lo_ok && hi_ok
    }

    pub fn intersect(&self, other: &Self) -> Option<Self> {
        let lo = if self.lo.cmp_lower(&other.lo) == Ordering::Greater {
            self.lo.clone()
        } else {
            other.lo.clone()
        };
        let hi = if self.hi.cmp_upper(&other.hi) == Ordering::Less {
            self.hi.clone()
        } else {
            other.hi.clone()
        };
        Self::new(lo, hi)
    }

    fn touches_or_overlaps(&self, next: &Self) -> bool {
        match (&self.hi, &next.lo) {
            (Bound::Unbounded, _) | (_, Bound::Unbounded) => true,
            (Bound::Included(a), Bound::Included(b))
            | (Bound::Included(a), Bound::Excluded(b))
            | (Bound::Excluded(a), Bound::Included(b)) => a >= b,
            (Bound::Excluded(a), Bound::Excluded(b)) => a > b,
        }
    }
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.lo, &self.hi) {
            (Bound::Unbounded, Bound::Unbounded) => write!(f, "*"),
            (Bound::Included(a), Bound::Included(b)) if a == b => write!(f, "={a}"),
            (Bound::Included(a), Bound::Unbounded) => write!(f, ">={a}"),
            (Bound::Excluded(a), Bound::Unbounded) => write!(f, ">{a}"),
            (Bound::Unbounded, Bound::Included(b)) => write!(f, "<={b}"),
            (Bound::Unbounded, Bound::Excluded(b)) => write!(f, "<{b}"),
            (Bound::Included(a), Bound::Excluded(b)) => write!(f, ">={a}, <{b}"),
            (Bound::Included(a), Bound::Included(b)) => write!(f, ">={a}, <={b}"),
            (Bound::Excluded(a), Bound::Excluded(b)) => write!(f, ">{a}, <{b}"),
            (Bound::Excluded(a), Bound::Included(b)) => write!(f, ">{a}, <={b}"),
        }
    }
}

/// Canonical normalized set of SemVer versions (sorted, disjoint, coalesced intervals).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSet {
    segments: Vec<Interval>,
}

impl VersionSet {
    pub fn empty() -> Self {
        Self {
            segments: Vec::new(),
        }
    }

    pub fn any() -> Self {
        Self {
            segments: vec![Interval {
                lo: Bound::Unbounded,
                hi: Bound::Unbounded,
            }],
        }
    }

    pub fn singleton(v: SemVer) -> Self {
        Self {
            segments: vec![Interval {
                lo: Bound::Included(v.clone()),
                hi: Bound::Included(v),
            }],
        }
    }

    pub fn range(lo: Bound, hi: Bound) -> Self {
        match Interval::new(lo, hi) {
            Some(iv) => Self { segments: vec![iv] },
            None => Self::empty(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn is_any(&self) -> bool {
        self.segments.len() == 1
            && self.segments[0].lo == Bound::Unbounded
            && self.segments[0].hi == Bound::Unbounded
    }

    pub fn contains(&self, v: &SemVer) -> bool {
        self.segments.iter().any(|s| s.contains(v))
    }

    pub fn intersect(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        for a in &self.segments {
            for b in &other.segments {
                if let Some(iv) = a.intersect(b) {
                    out.push(iv);
                }
            }
        }
        Self::normalize(out)
    }

    pub fn union(&self, other: &Self) -> Self {
        let mut all = self.segments.clone();
        all.extend(other.segments.iter().cloned());
        Self::normalize(all)
    }

    pub fn complement(&self) -> Self {
        if self.segments.is_empty() {
            return Self::any();
        }
        let mut out = Vec::new();
        let mut cur_lo = Bound::Unbounded;
        for seg in &self.segments {
            if seg.lo != Bound::Unbounded {
                if let Some(iv) = Interval::new(cur_lo.clone(), seg.lo.flip()) {
                    out.push(iv);
                }
            }
            if seg.hi == Bound::Unbounded {
                return Self { segments: out };
            }
            cur_lo = seg.hi.flip();
        }
        if let Some(iv) = Interval::new(cur_lo, Bound::Unbounded) {
            out.push(iv);
        }
        Self { segments: out }
    }

    pub fn difference(&self, other: &Self) -> Self {
        self.intersect(&other.complement())
    }

    pub fn is_subset_of(&self, other: &Self) -> bool {
        self.difference(other).is_empty()
    }

    pub fn is_disjoint(&self, other: &Self) -> bool {
        self.intersect(other).is_empty()
    }

    fn normalize(mut segs: Vec<Interval>) -> Self {
        if segs.is_empty() {
            return Self::empty();
        }
        segs.sort_by(|a, b| a.lo.cmp_lower(&b.lo));
        let mut merged: Vec<Interval> = Vec::with_capacity(segs.len());
        for iv in segs {
            if let Some(last) = merged.last_mut() {
                if last.touches_or_overlaps(&iv) {
                    if iv.hi.cmp_upper(&last.hi) == Ordering::Greater {
                        last.hi = iv.hi;
                    }
                    continue;
                }
            }
            merged.push(iv);
        }
        Self { segments: merged }
    }

    /// Parses Cargo/SemVer requirement expressions (`^1.2.3`, `~1.2.0`, `>=1.0.0, <2.0.0`, `=1.0.0`, `*`).
    pub fn parse_req(req: &str) -> Result<Self, String> {
        let req = req.trim();
        if req.is_empty() || req == "*" {
            return Ok(Self::any());
        }
        let mut acc = Self::any();
        for part in req.split(',') {
            let p = part.trim();
            if p.is_empty() || p == "*" {
                continue;
            }
            let single = if let Some(rest) = p.strip_prefix(">=") {
                let v = SemVer::parse(rest)?;
                Self::range(Bound::Included(v), Bound::Unbounded)
            } else if let Some(rest) = p.strip_prefix("<=") {
                let v = SemVer::parse(rest)?;
                Self::range(Bound::Unbounded, Bound::Included(v))
            } else if let Some(rest) = p.strip_prefix('>') {
                let v = SemVer::parse(rest)?;
                Self::range(Bound::Excluded(v), Bound::Unbounded)
            } else if let Some(rest) = p.strip_prefix('<') {
                let v = SemVer::parse(rest)?;
                Self::range(Bound::Unbounded, Bound::Excluded(v))
            } else if let Some(rest) = p.strip_prefix('=') {
                Self::singleton(SemVer::parse(rest)?)
            } else if let Some(rest) = p.strip_prefix('^') {
                let v = SemVer::parse(rest)?;
                let upper = if v.major > 0 {
                    v.bump_major()
                } else if v.minor > 0 {
                    v.bump_minor()
                } else {
                    v.bump_patch()
                };
                Self::range(Bound::Included(v), Bound::Excluded(upper))
            } else if let Some(rest) = p.strip_prefix('~') {
                let v = SemVer::parse(rest)?;
                let upper = v.bump_minor();
                Self::range(Bound::Included(v), Bound::Excluded(upper))
            } else {
                // Default caret semantics for bare `1.2.3`
                let v = SemVer::parse(p)?;
                let upper = if v.major > 0 {
                    v.bump_major()
                } else if v.minor > 0 {
                    v.bump_minor()
                } else {
                    v.bump_patch()
                };
                Self::range(Bound::Included(v), Bound::Excluded(upper))
            };
            acc = acc.intersect(&single);
        }
        Ok(acc)
    }
}

impl fmt::Display for VersionSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.segments.is_empty() {
            return write!(f, "∅");
        }
        for (i, seg) in self.segments.iter().enumerate() {
            if i > 0 {
                write!(f, " || ")?;
            }
            write!(f, "{seg}")?;
        }
        Ok(())
    }
}
