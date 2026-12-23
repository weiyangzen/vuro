// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Transitive `effect(...)` capability graph builder & policy auditor for `vuro.lock`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use vuro_pm_cli::{LockedPackage, VuroLockfile};
use vuro_pm_registry::normalize_effects;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityNode {
    pub name: String,
    pub version: String,
    pub direct_effects: Vec<String>,
    pub transitive_effects: Vec<String>,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityEdge {
    pub from: String,
    pub to: String,
    pub introduced_effects: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityGraph {
    pub schema: String,
    pub root_name: String,
    pub root_version: String,
    pub root_declared_effects: Vec<String>,
    pub root_effective_effects: Vec<String>,
    pub total_packages: usize,
    pub capability_summary: BTreeMap<String, Vec<String>>,
    pub nodes: Vec<CapabilityNode>,
    pub edges: Vec<CapabilityEdge>,
    pub violations: Vec<String>,
    pub dot: String,
}

/// Computes the complete deterministic transitive `effect(...)` capability graph for `lockfile`.
pub fn build_capability_graph(lockfile: &VuroLockfile) -> Result<CapabilityGraph, String> {
    let by_name: BTreeMap<&str, &LockedPackage> = lockfile
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();

    let mut memo: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for pkg in &lockfile.packages {
        let mut stack = Vec::new();
        compute_eff(&pkg.name, &by_name, &mut memo, &mut stack)?;
    }

    let root_declared_set = eff_set(&lockfile.root_effects)?;
    let mut root_effective_set = root_declared_set.clone();
    let mut capability_summary: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut violations = Vec::new();

    for pkg in &lockfile.packages {
        let direct = normalize_effects(&pkg.effects)?;
        let trans_set = memo.get(&pkg.name).cloned().unwrap_or_default();
        let transitive = set_to_vec(&trans_set);
        for eff in &trans_set {
            root_effective_set.insert(eff.clone());
            capability_summary
                .entry(eff.clone())
                .or_default()
                .push(format!("{}@{}", pkg.name, pkg.version));
            if !root_declared_set.contains(eff) {
                violations.push(format!(
                    "package `{}@{}` introduces undeclared transitive capability `effect({eff})`",
                    pkg.name, pkg.version
                ));
            }
        }
        if trans_set.is_empty() {
            capability_summary
                .entry("pure".to_string())
                .or_default()
                .push(format!("{}@{}", pkg.name, pkg.version));
        }

        let dep_names: Vec<String> = pkg.dependencies.keys().cloned().collect();
        for dep_name in &dep_names {
            let dep_effs = memo.get(dep_name).cloned().unwrap_or_default();
            edges.push(CapabilityEdge {
                from: format!("{}@{}", pkg.name, pkg.version),
                to: format!("{}@{}", dep_name, pkg.dependencies[dep_name]),
                introduced_effects: set_to_vec(&dep_effs),
            });
        }

        nodes.push(CapabilityNode {
            name: pkg.name.clone(),
            version: pkg.version.clone(),
            direct_effects: direct,
            transitive_effects: transitive,
            dependencies: dep_names,
        });
    }

    for v in capability_summary.values_mut() {
        v.sort();
        v.dedup();
    }

    let mut dot = String::from("digraph vuro_capabilities {\n  rankdir=LR;\n");
    for n in &nodes {
        dot.push_str(&format!(
            "  \"{}@{}\" [label=\"{}@{}\\neffect({})\"];\n",
            n.name,
            n.version,
            n.name,
            n.version,
            n.transitive_effects.join(",")
        ));
    }
    for e in &edges {
        dot.push_str(&format!(
            "  \"{}\" -> \"{}\" [label=\"{}\"];\n",
            e.from,
            e.to,
            e.introduced_effects.join(",")
        ));
    }
    dot.push_str("}\n");

    Ok(CapabilityGraph {
        schema: "vuro.capability_graph.v2".to_string(),
        root_name: lockfile.root_name.clone(),
        root_version: lockfile.root_version.clone(),
        root_declared_effects: normalize_effects(&lockfile.root_effects)?,
        root_effective_effects: set_to_vec(&root_effective_set),
        total_packages: nodes.len(),
        capability_summary,
        nodes,
        edges,
        violations,
        dot,
    })
}

fn eff_set(effects: &[String]) -> Result<BTreeSet<String>, String> {
    let norm = normalize_effects(effects)?;
    Ok(norm.into_iter().filter(|e| e != "pure").collect())
}

fn set_to_vec(set: &BTreeSet<String>) -> Vec<String> {
    if set.is_empty() {
        vec!["pure".to_string()]
    } else {
        set.iter().cloned().collect()
    }
}

fn compute_eff(
    name: &str,
    by_name: &BTreeMap<&str, &LockedPackage>,
    memo: &mut BTreeMap<String, BTreeSet<String>>,
    stack: &mut Vec<String>,
) -> Result<BTreeSet<String>, String> {
    if let Some(cached) = memo.get(name) {
        return Ok(cached.clone());
    }
    if stack.iter().any(|s| s == name) {
        return Err(format!("dependency cycle detected: {} -> {name}", stack.join(" -> ")));
    }
    let pkg = by_name
        .get(name)
        .ok_or_else(|| format!("missing package `{name}` in vuro.lock"))?;
    stack.push(name.to_string());
    let mut acc = eff_set(&pkg.effects)?;
    for dep in pkg.dependencies.keys() {
        acc.extend(compute_eff(dep, by_name, memo, stack)?);
    }
    stack.pop();
    memo.insert(name.to_string(), acc.clone());
    Ok(acc)
}
