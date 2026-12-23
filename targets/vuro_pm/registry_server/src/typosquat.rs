// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Anti-typosquatting Levenshtein & confusable-skeleton name guard plus sparse index path mapping.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Structured rejection emitted when a candidate package name triggers anti-typosquatting rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TyposquatViolation {
    pub candidate: String,
    pub similar_to: String,
    pub levenshtein_distance: usize,
    pub damerau_distance: usize,
    pub reason: String,
}

/// Validates package naming rules: `[a-z][a-z0-9_-]{1,63}`, no `--`/`__`, no trailing `-`/`_`.
pub fn validate_package_name(name: &str) -> Result<(), String> {
    let bytes = name.as_bytes();
    if bytes.len() < 2 || bytes.len() > 64 {
        return Err(format!("package name `{name}` must be 2..=64 characters"));
    }
    if !bytes[0].is_ascii_lowercase() {
        return Err(format!("package name `{name}` must start with lowercase ASCII letter"));
    }
    if matches!(bytes[bytes.len() - 1], b'-' | b'_') {
        return Err(format!("package name `{name}` must not end with `-` or `_`"));
    }
    if name.contains("--") || name.contains("__") || name.contains("-_") || name.contains("_-") {
        return Err(format!("package name `{name}` must not contain consecutive separators"));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    {
        return Err(format!("package name `{name}` contains invalid characters"));
    }
    Ok(())
}

/// Normalizes a package name to its visual/confusable skeleton (strips separators and maps homoglyphs).
pub fn confusable_skeleton(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let chars: Vec<char> = name.to_ascii_lowercase().chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '-' || ch == '_' {
            i += 1;
            continue;
        }
        if ch == 'r' && i + 1 < chars.len() && chars[i + 1] == 'n' {
            out.push('m');
            i += 2;
            continue;
        }
        if ch == 'v' && i + 1 < chars.len() && chars[i + 1] == 'v' {
            out.push('w');
            i += 2;
            continue;
        }
        let mapped = match ch {
            '0' => 'o',
            '1' | 'i' => 'l',
            '3' => 'e',
            '5' => 's',
            other => other,
        };
        out.push(mapped);
        i += 1;
    }
    out
}

/// Exact Wagner-Fischer Levenshtein edit distance over Unicode scalar values.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (m, n) = (a.len(), b.len());
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// Optimal String Alignment (restricted Damerau-Levenshtein) catching adjacent transpositions as cost 1.
pub fn damerau_levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (m, n) = (a.len(), b.len());
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for (i, row) in dp.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=n {
        dp[0][j] = j;
    }
    for i in 1..=m {
        for j in 1..=n {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(dp[i - 2][j - 2] + 1);
            }
            dp[i][j] = best;
        }
    }
    dp[m][n]
}

/// Enforces anti-typosquatting policy across all existing registered packages:
/// - Different publisher: unconditionally rejects Levenshtein `<= 2`, Damerau `<= 2`, or equal confusable skeleton.
/// - Same publisher: unconditionally rejects equal confusable skeleton or Damerau `<= 1`; allows
///   legitimate distinct siblings under a shared namespace prefix (`vuro-sql` vs `vuro-url`) only
///   when the post-prefix suffixes differ by at least 2 edits AND >50% of suffix length.
pub fn check_typosquat(
    candidate: &str,
    candidate_publisher_pubkey: &str,
    existing_owners: &BTreeMap<String, String>,
) -> Result<(), TyposquatViolation> {
    let cand_skel = confusable_skeleton(candidate);
    for (existing, owner_pk) in existing_owners {
        if existing == candidate {
            continue;
        }
        let ex_skel = confusable_skeleton(existing);
        let lev = levenshtein(candidate, existing);
        let dam = damerau_levenshtein(candidate, existing);
        let skel_lev = levenshtein(&cand_skel, &ex_skel);
        let same_owner = owner_pk == candidate_publisher_pubkey;

        if cand_skel == ex_skel {
            return Err(TyposquatViolation {
                candidate: candidate.to_string(),
                similar_to: existing.clone(),
                levenshtein_distance: lev,
                damerau_distance: dam,
                reason: format!("confusable skeleton collision with `{existing}`"),
            });
        }

        if !same_owner && (lev <= 2 || dam <= 2 || skel_lev <= 1) {
            return Err(TyposquatViolation {
                candidate: candidate.to_string(),
                similar_to: existing.clone(),
                levenshtein_distance: lev,
                damerau_distance: dam,
                reason: format!(
                    "cross-publisher typosquat guard: edit distance (lev={lev}, dam={dam}) <= 2 from `{existing}`"
                ),
            });
        }

        if same_owner && (lev <= 1 || dam <= 1) {
            return Err(TyposquatViolation {
                candidate: candidate.to_string(),
                similar_to: existing.clone(),
                levenshtein_distance: lev,
                damerau_distance: dam,
                reason: format!(
                    "near-duplicate name rejected: edit distance (lev={lev}, dam={dam}) <= 1 from `{existing}`"
                ),
            });
        }

        if same_owner && (lev == 2 || dam == 2) {
            let distinct_ns_sibling = match (candidate.split_once('-'), existing.split_once('-')) {
                (Some((p1, s1)), Some((p2, s2))) if p1 == p2 => {
                    let s_lev = levenshtein(s1, s2);
                    let max_len = s1.len().max(s2.len());
                    s_lev >= 2 && s_lev * 2 >= max_len
                }
                _ => false,
            };
            if !distinct_ns_sibling {
                return Err(TyposquatViolation {
                    candidate: candidate.to_string(),
                    similar_to: existing.clone(),
                    levenshtein_distance: lev,
                    damerau_distance: dam,
                    reason: format!(
                        "typosquat guard: edit distance (lev={lev}, dam={dam}) <= 2 from `{existing}`"
                    ),
                });
            }
        }
    }
    Ok(())
}

/// Computes Cargo-style sparse SemVer index path for `name` (e.g., `vu/ro/vuro-json`).
pub fn sparse_index_path(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    match lower.len() {
        0 => String::new(),
        1 => format!("1/{lower}"),
        2 => format!("2/{lower}"),
        3 => format!("3/{}/{lower}", &lower[..1]),
        _ => format!("{}/{}/{lower}", &lower[..2], &lower[2..4]),
    }
}
