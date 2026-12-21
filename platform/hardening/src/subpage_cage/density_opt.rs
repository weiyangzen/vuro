// SPDX-License-Identifier: Apache-2.0
//! Wave-3 Harvest #2 (`VUR-Z-011` / `plt#PLT-024`): `VirtualCage` CoW Sub-Page Bucket Density
//! Optimizer maintaining `<= 12 KiB`/app marginal footprint across simultaneous multi-app workloads.

use std::collections::BTreeMap;

use super::buddy::{MAX_MARGINAL_CAGE_BYTES, SUBPAGE_ALIGN};
use super::{SubpageError, SubpageVirtualCage, TaggedCagePtr};

/// Standard 64B-aligned sub-page size-class buckets minimizing internal fragmentation.
pub const SIZE_CLASS_BUCKETS: [usize; 6] = [128, 256, 512, 1024, 2048, 4096];

#[derive(Debug, Clone)]
pub struct AppCageRequest {
    pub app_id: String,
    pub ro_template_hash: u64,
    pub ro_bytes: usize,
    pub rw_heap_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct BucketDensityReport {
    pub app_count: usize,
    pub unique_cow_templates: usize,
    pub baseline_16k_page_bytes_per_app: usize,
    pub optimized_marginal_bytes_per_app: usize,
    pub cow_bytes_deduped: usize,
    pub pairwise_disjoint: bool,
    pub meets_12kib_budget: bool,
}

impl BucketDensityReport {
    pub fn memory_reduction_pct(&self) -> f64 {
        if self.baseline_16k_page_bytes_per_app == 0 {
            return 0.0;
        }
        let saved = self
            .baseline_16k_page_bytes_per_app
            .saturating_sub(self.optimized_marginal_bytes_per_app);
        (saved as f64) * 100.0 / (self.baseline_16k_page_bytes_per_app as f64)
    }
}

/// Quantizes `bytes` upward into the tightest 64B-aligned size-class bucket (never exceeding 12 KiB).
pub fn select_size_class(bytes: usize) -> usize {
    for &b in &SIZE_CLASS_BUCKETS {
        if bytes <= b {
            return b;
        }
    }
    let aligned = bytes.div_ceil(SUBPAGE_ALIGN) * SUBPAGE_ALIGN;
    aligned.min(MAX_MARGINAL_CAGE_BYTES)
}

/// CoW Sub-Page Bucket Packing Optimizer layered directly on top of `SubpageVirtualCage` (`VUR-Z-006`).
pub struct SubpageBucketOptimizer {
    cage: SubpageVirtualCage,
    cow_shared_slots: BTreeMap<u64, (TaggedCagePtr, usize)>,
    app_rw_slots: BTreeMap<String, TaggedCagePtr>,
    cow_bytes_deduped: usize,
}

impl SubpageBucketOptimizer {
    pub fn new(total_slab_bytes: usize, guard_pages: usize) -> Result<Self, SubpageError> {
        Ok(Self {
            cage: SubpageVirtualCage::new(total_slab_bytes, guard_pages)?,
            cow_shared_slots: BTreeMap::new(),
            app_rw_slots: BTreeMap::new(),
            cow_bytes_deduped: 0,
        })
    }

    pub fn place_apps(&mut self, reqs: &[AppCageRequest]) -> Result<BucketDensityReport, SubpageError> {
        let mut baseline_total_16k = 0usize;
        for req in reqs {
            // Unoptimized baseline rounds RO + RW to separate 16 KiB OS pages per app!
            let base_ro = req.ro_bytes.div_ceil(16_384) * 16_384;
            let base_rw = req.rw_heap_bytes.div_ceil(16_384) * 16_384;
            baseline_total_16k += base_ro + base_rw;

            // CoW immutable template sharing across apps with identical runtime/std template hash
            let ro_bucket = select_size_class(req.ro_bytes.max(SUBPAGE_ALIGN));
            if self.cow_shared_slots.contains_key(&req.ro_template_hash) {
                self.cow_bytes_deduped += ro_bucket;
            } else {
                let ptr = self.cage.alloc_tenant(ro_bucket)?;
                self.cow_shared_slots.insert(req.ro_template_hash, (ptr, ro_bucket));
            }

            // Dedicated mutable RW sub-page slot (strictly isolated with unique gen_tag + MTE + PAC!)
            let rw_bucket = select_size_class(req.rw_heap_bytes.max(SUBPAGE_ALIGN));
            let rw_ptr = self.cage.alloc_tenant(rw_bucket)?;
            self.cage.write_bytes(rw_ptr, &[0xA5u8; 16])?;
            self.app_rw_slots.insert(req.app_id.clone(), rw_ptr);
        }

        let st = self.cage.stats();
        let app_count = self.app_rw_slots.len().max(1);
        let total_live_bytes = st.allocated_slab_bytes + st.metadata_bytes;
        let marginal_per_app = total_live_bytes.div_ceil(app_count);
        let disjoint = self.cage.verify_pairwise_disjoint();

        Ok(BucketDensityReport {
            app_count,
            unique_cow_templates: self.cow_shared_slots.len(),
            baseline_16k_page_bytes_per_app: baseline_total_16k.div_ceil(app_count),
            optimized_marginal_bytes_per_app: marginal_per_app,
            cow_bytes_deduped: self.cow_bytes_deduped,
            pairwise_disjoint: disjoint,
            meets_12kib_budget: marginal_per_app <= MAX_MARGINAL_CAGE_BYTES && disjoint,
        })
    }

    pub fn cage(&self) -> &SubpageVirtualCage {
        &self.cage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vur_z_011_eight_app_cow_bucket_density_well_under_12kib() {
        let mut opt = SubpageBucketOptimizer::new(1024 * 1024, 2).expect("optimizer");
        let apps: Vec<AppCageRequest> = (0..8)
            .map(|i| AppCageRequest {
                app_id: format!("org.zroid.app{}", i),
                ro_template_hash: 0x5655_524F_0001 + (i % 2) as u64, // 2 shared UI templates across 8 apps
                ro_bytes: 3800,
                rw_heap_bytes: 3200 + (i * 192),
            })
            .collect();

        let rep = opt.place_apps(&apps).expect("place 8 apps");
        assert_eq!(rep.app_count, 8);
        assert_eq!(rep.unique_cow_templates, 2);
        assert!(rep.pairwise_disjoint);
        assert!(rep.meets_12kib_budget);
        assert!(
            rep.optimized_marginal_bytes_per_app <= MAX_MARGINAL_CAGE_BYTES,
            "marginal {} > 12288",
            rep.optimized_marginal_bytes_per_app
        );
        assert!(rep.memory_reduction_pct() > 75.0);
    }
}
