// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complete deterministic PubGrub CDCL dependency conflict resolver with unit propagation,
//! conflict-driven clause learning + backjumping, MRV decision heuristic, and human-readable
//! incompatibility derivation chain explanations.

use crate::semver::{SemVer, VersionSet};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A PubGrub term asserting that a package's version either falls in (`positive=true`)
/// or outside (`positive=false`) `range`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub positive: bool,
    pub range: VersionSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetRelation {
    Subset,
    Disjoint,
    Overlapping,
}

impl Term {
    pub fn positive(range: VersionSet) -> Self {
        Self {
            positive: true,
            range,
        }
    }

    pub fn negative(range: VersionSet) -> Self {
        Self {
            positive: false,
            range,
        }
    }

    pub fn exact(v: SemVer) -> Self {
        Self::positive(VersionSet::singleton(v))
    }

    pub fn negate(&self) -> Self {
        Self {
            positive: !self.positive,
            range: self.range.clone(),
        }
    }

    pub fn intersect(&self, other: &Self) -> Option<Self> {
        match (self.positive, other.positive) {
            (true, true) => {
                let r = self.range.intersect(&other.range);
                (!r.is_empty()).then_some(Term::positive(r))
            }
            (true, false) => {
                let r = self.range.difference(&other.range);
                (!r.is_empty()).then_some(Term::positive(r))
            }
            (false, true) => {
                let r = other.range.difference(&self.range);
                (!r.is_empty()).then_some(Term::positive(r))
            }
            (false, false) => Some(Term::negative(self.range.union(&other.range))),
        }
    }

    pub fn difference(&self, other: &Self) -> Option<Self> {
        self.intersect(&other.negate())
    }

    /// Evaluates whether `self` (an assignment) satisfies (`Subset`), contradicts (`Disjoint`),
    /// or partially overlaps (`Overlapping`) `other` (an incompatibility term).
    pub fn relation(&self, other: &Self) -> SetRelation {
        match (self.positive, other.positive) {
            (true, true) => {
                if self.range.is_subset_of(&other.range) {
                    SetRelation::Subset
                } else if self.range.is_disjoint(&other.range) {
                    SetRelation::Disjoint
                } else {
                    SetRelation::Overlapping
                }
            }
            (true, false) => {
                if self.range.is_disjoint(&other.range) {
                    SetRelation::Subset
                } else if self.range.is_subset_of(&other.range) {
                    SetRelation::Disjoint
                } else {
                    SetRelation::Overlapping
                }
            }
            (false, true) => {
                if other.range.is_subset_of(&self.range) {
                    SetRelation::Disjoint
                } else {
                    SetRelation::Overlapping
                }
            }
            (false, false) => {
                if other.range.is_subset_of(&self.range) {
                    SetRelation::Subset
                } else {
                    SetRelation::Overlapping
                }
            }
        }
    }
}

impl fmt::Display for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.positive {
            write!(f, "{}", self.range)
        } else {
            write!(f, "not ({})", self.range)
        }
    }
}

#[derive(Debug, Clone)]
pub enum IncompatibilityCause {
    Root,
    Dependency {
        depender: String,
        depender_ver: SemVer,
        dep: String,
        req: VersionSet,
    },
    NoVersions {
        pkg: String,
        needed: VersionSet,
    },
    PolicyRejected {
        pkg: String,
        ver: SemVer,
        reason: String,
    },
    ConflictResolution(usize, usize),
}

#[derive(Debug, Clone)]
pub struct Incompatibility {
    pub terms: BTreeMap<String, Term>,
    pub cause: IncompatibilityCause,
}

impl Incompatibility {
    fn is_root_failure(&self, root: &str) -> bool {
        self.terms.is_empty()
            || (self.terms.len() == 1
                && self
                    .terms
                    .get(root)
                    .map(|t| t.positive)
                    .unwrap_or(false))
    }
}

/// Metadata supplied by a package index / registry provider to the PubGrub solver.
pub trait DependencyProvider {
    /// Returns all available (non-yanked) versions of `package`, sorted ascending.
    fn available_versions(&self, package: &str) -> Result<Vec<SemVer>, String>;

    /// Returns dependencies `(dep_name -> VersionSet)` for `(package, version)`,
    /// or `Err(reason)` if the version is rejected by a static policy (e.g., capability escalation).
    fn dependencies(
        &self,
        package: &str,
        version: &SemVer,
    ) -> Result<BTreeMap<String, VersionSet>, String>;
}

/// Simple in-memory `DependencyProvider` for benchmarks, tests, and cached sparse indexes.
#[derive(Debug, Clone, Default)]
pub struct InMemoryProvider {
    pub packages: BTreeMap<String, BTreeMap<SemVer, BTreeMap<String, VersionSet>>>,
    pub policy_errors: BTreeMap<(String, SemVer), String>,
}

impl InMemoryProvider {
    pub fn add_version(
        &mut self,
        name: impl Into<String>,
        ver: SemVer,
        deps: BTreeMap<String, VersionSet>,
    ) {
        self.packages
            .entry(name.into())
            .or_default()
            .insert(ver, deps);
    }
}

impl DependencyProvider for InMemoryProvider {
    fn available_versions(&self, package: &str) -> Result<Vec<SemVer>, String> {
        Ok(self
            .packages
            .get(package)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default())
    }

    fn dependencies(
        &self,
        package: &str,
        version: &SemVer,
    ) -> Result<BTreeMap<String, VersionSet>, String> {
        if let Some(reason) = self.policy_errors.get(&(package.to_string(), version.clone())) {
            return Err(reason.clone());
        }
        Ok(self
            .packages
            .get(package)
            .and_then(|m| m.get(version))
            .cloned()
            .unwrap_or_default())
    }
}

#[derive(Debug, Clone)]
enum Assignment {
    Decision {
        pkg: String,
        version: SemVer,
        level: usize,
    },
    Derivation {
        pkg: String,
        term: Term,
        cause: usize,
        level: usize,
    },
}

impl Assignment {
    fn pkg(&self) -> &str {
        match self {
            Assignment::Decision { pkg, .. } | Assignment::Derivation { pkg, .. } => pkg,
        }
    }

    fn level(&self) -> usize {
        match self {
            Assignment::Decision { level, .. } | Assignment::Derivation { level, .. } => *level,
        }
    }

    fn term(&self) -> Term {
        match self {
            Assignment::Decision { version, .. } => Term::exact(version.clone()),
            Assignment::Derivation { term, .. } => term.clone(),
        }
    }
}

#[derive(Default)]
struct PartialSolution {
    assignments: Vec<Assignment>,
    decision_level: usize,
    terms: BTreeMap<String, Term>,
    decisions: BTreeMap<String, SemVer>,
}

enum IncompatRelation {
    Satisfied,
    AlmostSatisfied(String),
    Disjoint,
    Inconclusive,
}

impl PartialSolution {
    fn rebuild_cache(&mut self) {
        self.terms.clear();
        self.decisions.clear();
        for a in &self.assignments {
            let pkg = a.pkg().to_string();
            let t = a.term();
            let merged = match self.terms.get(&pkg) {
                Some(prev) => prev.intersect(&t).unwrap_or(t),
                None => t,
            };
            self.terms.insert(pkg.clone(), merged);
            if let Assignment::Decision { version, .. } = a {
                self.decisions.insert(pkg, version.clone());
            }
        }
    }

    fn decide(&mut self, pkg: String, version: SemVer) {
        self.decision_level += 1;
        let t = Term::exact(version.clone());
        let merged = match self.terms.get(&pkg) {
            Some(prev) => prev.intersect(&t).unwrap_or(t),
            None => t,
        };
        self.terms.insert(pkg.clone(), merged);
        self.decisions.insert(pkg.clone(), version.clone());
        self.assignments.push(Assignment::Decision {
            pkg,
            version,
            level: self.decision_level,
        });
    }

    fn derive(&mut self, pkg: String, term: Term, cause: usize) -> bool {
        let merged = match self.terms.get(&pkg) {
            Some(prev) => {
                if prev.relation(&term) == SetRelation::Subset {
                    return false;
                }
                match prev.intersect(&term) {
                    Some(m) => m,
                    None => term.clone(),
                }
            }
            None => term.clone(),
        };
        self.terms.insert(pkg.clone(), merged);
        self.assignments.push(Assignment::Derivation {
            pkg,
            term,
            cause,
            level: self.decision_level,
        });
        true
    }

    fn backtrack(&mut self, target_level: usize) {
        self.assignments.retain(|a| a.level() <= target_level);
        self.decision_level = target_level;
        self.rebuild_cache();
    }

    fn relation(&self, incompat: &Incompatibility) -> IncompatRelation {
        let mut unsatisfied: Option<String> = None;
        for (pkg, term) in &incompat.terms {
            let rel = match self.terms.get(pkg) {
                Some(assigned) => assigned.relation(term),
                None => SetRelation::Overlapping,
            };
            match rel {
                SetRelation::Disjoint => return IncompatRelation::Disjoint,
                SetRelation::Subset => {}
                SetRelation::Overlapping => {
                    if unsatisfied.is_some() {
                        return IncompatRelation::Inconclusive;
                    }
                    unsatisfied = Some(pkg.clone());
                }
            }
        }
        match unsatisfied {
            None => IncompatRelation::Satisfied,
            Some(pkg) => IncompatRelation::AlmostSatisfied(pkg),
        }
    }

    /// Finds the earliest assignment index at which `pkg` satisfies `term`.
    fn satisfier_index(&self, pkg: &str, term: &Term) -> usize {
        let mut acc: Option<Term> = None;
        for (idx, a) in self.assignments.iter().enumerate() {
            if a.pkg() != pkg {
                continue;
            }
            let t = a.term();
            acc = Some(match acc {
                Some(prev) => prev.intersect(&t).unwrap_or(t),
                None => t,
            });
            if acc.as_ref().unwrap().relation(term) == SetRelation::Subset {
                return idx;
            }
        }
        self.assignments.len().saturating_sub(1)
    }
}

/// Conflict error returned when PubGrub proves no valid version assignment exists.
#[derive(Debug, Clone)]
pub struct SolveError {
    pub explanation: String,
    pub derivation_steps: Vec<String>,
}

impl fmt::Display for SolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.explanation)
    }
}

/// Runs deterministic PubGrub CDCL version resolution starting from `(root_pkg, root_ver)`.
pub fn resolve<P: DependencyProvider>(
    provider: &P,
    root_pkg: &str,
    root_ver: SemVer,
) -> Result<BTreeMap<String, SemVer>, SolveError> {
    let mut incompats: Vec<Incompatibility> = Vec::new();
    let mut by_pkg: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut partial = PartialSolution::default();
    let mut expanded_versions: BTreeSet<(String, SemVer)> = BTreeSet::new();

    let add_incompat = |incompats: &mut Vec<Incompatibility>,
                        by_pkg: &mut BTreeMap<String, Vec<usize>>,
                        inc: Incompatibility|
     -> usize {
        let id = incompats.len();
        for pkg in inc.terms.keys() {
            by_pkg.entry(pkg.clone()).or_default().push(id);
        }
        incompats.push(inc);
        id
    };

    // Root incompatibility: root MUST be root_ver (`not (root == root_ver)` is incompatible)
    let mut root_terms = BTreeMap::new();
    root_terms.insert(
        root_pkg.to_string(),
        Term::negative(VersionSet::singleton(root_ver.clone())),
    );
    add_incompat(
        &mut incompats,
        &mut by_pkg,
        Incompatibility {
            terms: root_terms,
            cause: IncompatibilityCause::Root,
        },
    );

    let mut changed: Vec<String> = vec![root_pkg.to_string()];

    loop {
        // 1. Unit Propagation
        while let Some(pkg) = changed.pop() {
            let Some(ids) = by_pkg.get(&pkg).cloned() else {
                continue;
            };
            for inc_id in ids.into_iter().rev() {
                match partial.relation(&incompats[inc_id]) {
                    IncompatRelation::Satisfied => {
                        // Conflict resolution (CDCL backjump!)
                        let root_cause_id = resolve_conflict(
                            root_pkg,
                            inc_id,
                            &mut incompats,
                            &mut by_pkg,
                            &mut partial,
                        )?;
                        // After backtracking, derive the newly learned unit clause
                        if let IncompatRelation::AlmostSatisfied(unsat_pkg) =
                            partial.relation(&incompats[root_cause_id])
                        {
                            let neg = incompats[root_cause_id].terms[&unsat_pkg].negate();
                            partial.derive(unsat_pkg.clone(), neg, root_cause_id);
                            changed.clear();
                            changed.push(unsat_pkg);
                            break;
                        }
                    }
                    IncompatRelation::AlmostSatisfied(unsat_pkg) => {
                        let neg = incompats[inc_id].terms[&unsat_pkg].negate();
                        if partial.derive(unsat_pkg.clone(), neg, inc_id) {
                            changed.push(unsat_pkg);
                        }
                    }
                    IncompatRelation::Disjoint | IncompatRelation::Inconclusive => {}
                }
            }
        }

        // 2. Decision Making (MRV heuristic over undecided positively-constrained packages)
        let mut best_choice: Option<(usize, String, Vec<SemVer>)> = None;
        for (pkg, term) in &partial.terms {
            if !term.positive || partial.decisions.contains_key(pkg) {
                continue;
            }
            let all_vers = provider.available_versions(pkg).map_err(|e| SolveError {
                explanation: format!("failed fetching versions for `{pkg}`: {e}"),
                derivation_steps: vec![e],
            })?;
            let matching: Vec<SemVer> = all_vers
                .into_iter()
                .filter(|v| term.range.contains(v))
                .collect();
            let count = matching.len();
            let replace = match &best_choice {
                None => true,
                Some((best_n, best_name, _)) => count < *best_n || (count == *best_n && pkg < best_name),
            };
            if replace {
                best_choice = Some((count, pkg.clone(), matching));
            }
        }

        let Some((count, pkg, matching)) = best_choice else {
            // Every positively required package has a valid decision!
            return Ok(partial.decisions);
        };

        if count == 0 {
            let needed = partial.terms[&pkg].range.clone();
            let mut terms = BTreeMap::new();
            terms.insert(pkg.clone(), Term::positive(needed.clone()));
            add_incompat(
                &mut incompats,
                &mut by_pkg,
                Incompatibility {
                    terms,
                    cause: IncompatibilityCause::NoVersions {
                        pkg: pkg.clone(),
                        needed,
                    },
                },
            );
            changed.push(pkg);
            continue;
        }

        // Highest matching SemVer (deterministic!)
        let chosen = matching.last().unwrap().clone();
        if expanded_versions.insert((pkg.clone(), chosen.clone())) {
            match provider.dependencies(&pkg, &chosen) {
                Err(reason) => {
                    let mut terms = BTreeMap::new();
                    terms.insert(pkg.clone(), Term::exact(chosen.clone()));
                    add_incompat(
                        &mut incompats,
                        &mut by_pkg,
                        Incompatibility {
                            terms,
                            cause: IncompatibilityCause::PolicyRejected {
                                pkg: pkg.clone(),
                                ver: chosen,
                                reason,
                            },
                        },
                    );
                    changed.push(pkg);
                    continue;
                }
                Ok(deps) => {
                    let mut conflict = false;
                    for (dep_name, dep_range) in deps {
                        if dep_name == pkg {
                            continue;
                        }
                        let mut terms = BTreeMap::new();
                        terms.insert(pkg.clone(), Term::exact(chosen.clone()));
                        terms.insert(dep_name.clone(), Term::negative(dep_range.clone()));
                        let inc = Incompatibility {
                            terms,
                            cause: IncompatibilityCause::Dependency {
                                depender: pkg.clone(),
                                depender_ver: chosen.clone(),
                                dep: dep_name.clone(),
                                req: dep_range,
                            },
                        };
                        let id = add_incompat(&mut incompats, &mut by_pkg, inc);
                        if matches!(partial.relation(&incompats[id]), IncompatRelation::Satisfied) {
                            conflict = true;
                        }
                    }
                    if conflict {
                        changed.push(pkg);
                        continue;
                    }
                }
            }
        }

        partial.decide(pkg.clone(), chosen);
        changed.push(pkg);
    }
}

fn resolve_conflict(
    root_pkg: &str,
    mut incompat_id: usize,
    incompats: &mut Vec<Incompatibility>,
    by_pkg: &mut BTreeMap<String, Vec<usize>>,
    partial: &mut PartialSolution,
) -> Result<usize, SolveError> {
    let mut new_incompat_added = false;
    loop {
        if incompats[incompat_id].is_root_failure(root_pkg) {
            let (explanation, steps) = explain_incompatibility(incompat_id, incompats);
            return Err(SolveError {
                explanation,
                derivation_steps: steps,
            });
        }

        // Find the term satisfied by the most recent assignment in `partial`
        let mut most_recent_pkg = String::new();
        let mut most_recent_idx = 0usize;
        let mut prev_level = 0usize;

        for (pkg, term) in &incompats[incompat_id].terms {
            let idx = partial.satisfier_index(pkg, term);
            let lvl = partial.assignments[idx].level();
            if most_recent_pkg.is_empty() || idx > most_recent_idx {
                if !most_recent_pkg.is_empty() {
                    let old_lvl = partial.assignments[most_recent_idx].level();
                    prev_level = prev_level.max(old_lvl);
                }
                most_recent_pkg = pkg.clone();
                most_recent_idx = idx;
            } else {
                prev_level = prev_level.max(lvl);
            }
        }

        let satisfier = partial.assignments[most_recent_idx].clone();
        let most_recent_level = satisfier.level();
        let incompat_term = incompats[incompat_id].terms[&most_recent_pkg].clone();

        // Check if prior assignments for `most_recent_pkg` also contributed
        let diff_term = satisfier.term().difference(&incompat_term);
        if let Some(ref d) = diff_term {
            let prior_idx = partial.satisfier_index(&most_recent_pkg, &d.negate());
            if prior_idx < most_recent_idx {
                prev_level = prev_level.max(partial.assignments[prior_idx].level());
            }
        }

        match satisfier {
            Assignment::Decision { .. } => {
                partial.backtrack(prev_level);
                if new_incompat_added {
                    return Ok(incompat_id);
                }
                return Ok(incompat_id);
            }
            Assignment::Derivation { cause, .. } => {
                if prev_level < most_recent_level {
                    partial.backtrack(prev_level);
                    return Ok(incompat_id);
                }
                // CDCL Resolution: combine `incompat` with `cause` eliminating `most_recent_pkg`
                let mut merged = incompats[incompat_id].terms.clone();
                merged.remove(&most_recent_pkg);
                for (k, v) in &incompats[cause].terms {
                    if k == &most_recent_pkg {
                        continue;
                    }
                    let combined = match merged.get(k) {
                        Some(existing) => existing.intersect(v).unwrap_or_else(|| v.clone()),
                        None => v.clone(),
                    };
                    merged.insert(k.clone(), combined);
                }
                if let Some(d) = diff_term {
                    merged.insert(most_recent_pkg.clone(), d.negate());
                }
                let new_id = incompats.len();
                for k in merged.keys() {
                    by_pkg.entry(k.clone()).or_default().push(new_id);
                }
                incompats.push(Incompatibility {
                    terms: merged,
                    cause: IncompatibilityCause::ConflictResolution(incompat_id, cause),
                });
                incompat_id = new_id;
                new_incompat_added = true;
            }
        }
    }
}

/// Renders a clear, human-readable PubGrub incompatibility derivation chain for diagnostics.
pub fn explain_incompatibility(id: usize, incompats: &[Incompatibility]) -> (String, Vec<String>) {
    let mut steps = Vec::new();
    let mut visited = BTreeSet::new();
    collect_steps(id, incompats, &mut visited, &mut steps);
    let summary = format!(
        "Version solving failed (PubGrub incompatibility derivation):\n{}",
        steps
            .iter()
            .enumerate()
            .map(|(i, s)| format!("  {}. {s}", i + 1))
            .collect::<Vec<_>>()
            .join("\n")
    );
    (summary, steps)
}

fn format_incompat_clause(inc: &Incompatibility) -> String {
    if inc.terms.is_empty() {
        return "version solving is impossible".into();
    }
    let parts: Vec<String> = inc
        .terms
        .iter()
        .map(|(p, t)| format!("{p} {t}"))
        .collect();
    format!("incompatible: {}", parts.join(" AND "))
}

fn collect_steps(
    id: usize,
    incompats: &[Incompatibility],
    visited: &mut BTreeSet<usize>,
    steps: &mut Vec<String>,
) {
    if !visited.insert(id) {
        return;
    }
    let inc = &incompats[id];
    match &inc.cause {
        IncompatibilityCause::Root => {}
        IncompatibilityCause::Dependency {
            depender,
            depender_ver,
            dep,
            req,
        } => {
            steps.push(format!("{depender} {depender_ver} depends on {dep} {req}"));
        }
        IncompatibilityCause::NoVersions { pkg, needed } => {
            steps.push(format!("no available version of {pkg} satisfies {needed}"));
        }
        IncompatibilityCause::PolicyRejected { pkg, ver, reason } => {
            steps.push(format!("{pkg} {ver} rejected by policy: {reason}"));
        }
        IncompatibilityCause::ConflictResolution(c1, c2) => {
            collect_steps(*c1, incompats, visited, steps);
            collect_steps(*c2, incompats, visited, steps);
            steps.push(format!("therefore {}", format_incompat_clause(inc)));
        }
    }
}
