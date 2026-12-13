// SPDX-License-Identifier: Apache-2.0
//! Statistical analysis and ABBA / BAAB trial scheduling for Hero 2 (`CIO-007`).
//!
//! Implements median, mean, P95, Student-t 95% confidence intervals, paired difference 95% CIs,
//! and symmetric ABBA / BAAB interleaved run schedules (`N >= 15`) to cancel thermal/cache drift.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleStats {
    pub n: usize,
    pub median: f64,
    pub mean: f64,
    pub p95: f64,
    pub min: f64,
    pub max: f64,
    pub std_dev: f64,
    pub ci95_low: f64,
    pub ci95_high: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedComparison {
    pub baseline: String,
    pub candidate: String,
    pub metric: String,
    pub n_pairs: usize,
    pub baseline_median: f64,
    pub candidate_median: f64,
    pub ratio_baseline_over_candidate: f64,
    pub diff_mean: f64,
    pub diff_ci95_low: f64,
    pub diff_ci95_high: f64,
    pub ci95_excludes_zero: bool,
}

/// Two-sided 95% Student-t critical value `t_{0.975, df}` for `df = 1..=30`, asymptotic normal above.
pub fn t_crit_95(df: usize) -> f64 {
    const TABLE: [f64; 30] = [
        12.7062, 4.3027, 3.1824, 2.7764, 2.5706, 2.4469, 2.3646, 2.3060, 2.2622, 2.2281,
        2.2010, 2.1788, 2.1604, 2.1448, 2.1314, 2.1199, 2.1098, 2.1009, 2.0930, 2.0860,
        2.0796, 2.0739, 2.0687, 2.0639, 2.0595, 2.0555, 2.0518, 2.0484, 2.0452, 2.0423,
    ];
    if df == 0 {
        return 0.0;
    }
    if df <= TABLE.len() {
        TABLE[df - 1]
    } else {
        1.9600
    }
}

pub fn summarize(samples: &[f64]) -> SampleStats {
    if samples.is_empty() {
        return SampleStats {
            n: 0,
            median: 0.0,
            mean: 0.0,
            p95: 0.0,
            min: 0.0,
            max: 0.0,
            std_dev: 0.0,
            ci95_low: 0.0,
            ci95_high: 0.0,
        };
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    };
    let p95 = percentile_sorted(&sorted, 0.95);
    let mean = sorted.iter().sum::<f64>() / n as f64;
    let variance = if n > 1 {
        sorted.iter().map(|&x| (x - mean) * (x - mean)).sum::<f64>() / (n - 1) as f64
    } else {
        0.0
    };
    let std_dev = variance.sqrt();
    let half_width = if n > 1 {
        t_crit_95(n - 1) * std_dev / (n as f64).sqrt()
    } else {
        0.0
    };
    SampleStats {
        n,
        median,
        mean,
        p95,
        min: sorted[0],
        max: sorted[n - 1],
        std_dev,
        ci95_low: mean - half_width,
        ci95_high: mean + half_width,
    }
}

fn percentile_sorted(sorted: &[f64], q: f64) -> f64 {
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

/// Computes paired difference (`baseline[i] - candidate[i]`) and its Student-t 95% CI.
pub fn paired_compare(
    baseline_name: &str,
    candidate_name: &str,
    metric: &str,
    baseline_samples: &[f64],
    candidate_samples: &[f64],
) -> PairedComparison {
    let n = baseline_samples.len().min(candidate_samples.len());
    let diffs: Vec<f64> = (0..n)
        .map(|i| baseline_samples[i] - candidate_samples[i])
        .collect();
    let dstats = summarize(&diffs);
    let bstats = summarize(&baseline_samples[..n]);
    let cstats = summarize(&candidate_samples[..n]);
    let ratio = if cstats.median > 0.0 {
        bstats.median / cstats.median
    } else {
        0.0
    };
    let excludes_zero = dstats.ci95_low > 0.0 || dstats.ci95_high < 0.0;
    PairedComparison {
        baseline: baseline_name.to_string(),
        candidate: candidate_name.to_string(),
        metric: metric.to_string(),
        n_pairs: n,
        baseline_median: bstats.median,
        candidate_median: cstats.median,
        ratio_baseline_over_candidate: ratio,
        diff_mean: dstats.mean,
        diff_ci95_low: dstats.ci95_low,
        diff_ci95_high: dstats.ci95_high,
        ci95_excludes_zero: excludes_zero,
    }
}

/// Builds an alternating `ABBA` / `BAAB` execution schedule across `rounds` for `k` participants.
///
/// Block 0 (`r = 0..4`): `F, R, R, F` (`ABBA`)
/// Block 1 (`r = 4..8`): `R, F, F, R` (`BAAB`)
/// Block 2 (`r = 8..12`): `F, R, R, F` (`ABBA`)
/// Block 3 (`r = 12..16`): `R, F, F, R` (`BAAB`)
pub fn abba_baab_schedule(rounds: usize, num_participants: usize) -> Vec<(String, Vec<usize>)> {
    let fwd: Vec<usize> = (0..num_participants).collect();
    let rev: Vec<usize> = (0..num_participants).rev().collect();
    let mut out = Vec::with_capacity(rounds);
    for r in 0..rounds {
        let block = r / 4;
        let slot = r % 4;
        let is_abba_block = block % 2 == 0;
        let is_forward = if is_abba_block {
            slot == 0 || slot == 3
        } else {
            slot == 1 || slot == 2
        };
        let label = format!(
            "{}:{}",
            if is_abba_block { "ABBA" } else { "BAAB" },
            if is_forward { "FWD" } else { "REV" }
        );
        out.push((label, if is_forward { fwd.clone() } else { rev.clone() }));
    }
    out
}
