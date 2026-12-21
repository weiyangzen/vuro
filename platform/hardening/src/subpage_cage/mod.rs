// SPDX-License-Identifier: Apache-2.0
//! Sub-Page Coalescing `VirtualCage` (`<= 12 KiB`/App Marginal Footprint) with
//! Generation-Tag Temporal Isolation, MTE 4-Bit Spatial Coloring & PAC Authentication (`VUR-Z-006`).

pub mod buddy;
pub mod density_opt;

use std::fmt;
use std::ptr;

use crate::cage::{CageError, CageRegion, VirtualCage};
use buddy::CoalescingSubpagePool;

pub use buddy::{CoalescingSubpagePool as SubpagePool, FreeSpan, MAX_MARGINAL_CAGE_BYTES, SUBPAGE_ALIGN};
pub type SubpageCage = SubpageVirtualCage;
pub use density_opt::{select_size_class, AppCageRequest, BucketDensityReport, SubpageBucketOptimizer, SIZE_CLASS_BUCKETS};

pub const RETIRED_GENERATION: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubpageError {
    InvalidSize,
    ExceedsMarginalCap { requested: usize, cap: usize },
    CapacityExhausted,
    UseAfterFree { expected_gen: u32, got_gen: u32 },
    MteTagMismatch { expected: u8, got: u8 },
    PacAuthFailed,
    BtiTargetInvalid,
    OutOfBounds { offset: usize, len: usize, slot_size: usize },
    InvalidSlot,
    DoubleFree,
    BackingCage(CageError),
}

impl fmt::Display for SubpageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CageSlotMeta {
    pub slot_id: u32,
    pub base_offset: usize,
    pub requested_size: usize,
    pub aligned_size: usize,
    pub generation: u32,
    pub mte_tag: u8,
    pub live: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaggedCagePtr {
    pub slot_id: u32,
    pub offset: usize,
    pub gen_tag: u32,
    pub mte_tag: u8,
    pub pac_mac: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CageDensityStats {
    pub live_tenants: usize,
    pub allocated_slab_bytes: usize,
    pub metadata_bytes: usize,
    pub backing_usable_bytes: usize,
    pub marginal_bytes_per_tenant: usize,
    pub free_spans: usize,
}

#[inline]
fn compute_pac(secret: u64, slot_id: u32, base_offset: usize, gen_tag: u32, mte_tag: u8) -> u64 {
    let mut x = secret
        ^ ((slot_id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ ((base_offset as u64).rotate_left(17))
        ^ ((gen_tag as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        ^ ((mte_tag as u64) << 56);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

pub struct SubpageVirtualCage {
    backing: VirtualCage,
    backing_region: CageRegion,
    slab_ptr: *mut u8,
    slab_len: usize,
    pool: CoalescingSubpagePool,
    slots: Vec<CageSlotMeta>,
    pac_secret: u64,
    next_mte_color: u8,
    bti_valid_entries: Vec<u32>,
}

unsafe impl Send for SubpageVirtualCage {}

impl SubpageVirtualCage {
    pub fn new(total_slab_bytes: usize, guard_pages: usize) -> Result<Self, SubpageError> {
        let aligned_total = CoalescingSubpagePool::align_64(total_slab_bytes)
            .ok_or(SubpageError::InvalidSize)?;
        let mut backing = VirtualCage::new(aligned_total, guard_pages)
            .map_err(SubpageError::BackingCage)?;
        let slab_len = backing.usable_len();
        let backing_region = backing
            .alloc_region(slab_len)
            .map_err(SubpageError::BackingCage)?;
        let (usable_start, _) = backing.usable_range();
        let pool = CoalescingSubpagePool::new(slab_len).ok_or(SubpageError::InvalidSize)?;
        let pac_secret = (usable_start as u64).wrapping_mul(0xD1B5_4A32_D192_ED03) ^ 0xA55A_5AA5_C33C_3CC3;
        Ok(Self {
            backing,
            backing_region,
            slab_ptr: usable_start as *mut u8,
            slab_len,
            pool,
            slots: Vec::new(),
            pac_secret,
            next_mte_color: 1,
            bti_valid_entries: Vec::new(),
        })
    }

    pub fn backing_cage(&self) -> &VirtualCage {
        &self.backing
    }

    pub fn backing_region(&self) -> CageRegion {
        self.backing_region
    }

    pub fn metadata_is_out_of_band(&self) -> bool {
        if !self.backing.meta_is_out_of_band() {
            return false;
        }
        if self.slots.capacity() == 0 {
            return true;
        }
        let ms = self.slots.as_ptr() as usize;
        let me = ms.saturating_add(self.slots.capacity() * std::mem::size_of::<CageSlotMeta>());
        let (rs, re) = self.backing.reservation_range();
        me <= rs || ms >= re
    }

    pub fn register_bti_landing_pad(&mut self, entry_id: u32) {
        if !self.bti_valid_entries.contains(&entry_id) {
            self.bti_valid_entries.push(entry_id);
        }
    }

    pub fn verify_bti_target(&self, entry_id: u32) -> Result<(), SubpageError> {
        if self.bti_valid_entries.contains(&entry_id) {
            Ok(())
        } else {
            Err(SubpageError::BtiTargetInvalid)
        }
    }

    pub fn alloc_tenant(&mut self, requested_size: usize) -> Result<TaggedCagePtr, SubpageError> {
        if requested_size == 0 {
            return Err(SubpageError::InvalidSize);
        }
        let aligned = CoalescingSubpagePool::align_64(requested_size).ok_or(SubpageError::InvalidSize)?;
        if aligned > MAX_MARGINAL_CAGE_BYTES {
            return Err(SubpageError::ExceedsMarginalCap {
                requested: aligned,
                cap: MAX_MARGINAL_CAGE_BYTES,
            });
        }
        let (base_offset, aligned_size) = self
            .pool
            .alloc(aligned)
            .ok_or(SubpageError::CapacityExhausted)?;
        unsafe {
            ptr::write_bytes(self.slab_ptr.add(base_offset), 0, aligned_size);
        }

        let mte_tag = self.next_mte_color & 0x0F;
        self.next_mte_color = ((self.next_mte_color + 1) & 0x0F).max(1);

        if let Some((idx, slot)) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, s)| !s.live && s.generation < RETIRED_GENERATION)
        {
            slot.base_offset = base_offset;
            slot.requested_size = requested_size;
            slot.aligned_size = aligned_size;
            slot.mte_tag = mte_tag;
            slot.live = true;
            let pac_mac = compute_pac(self.pac_secret, idx as u32, base_offset, slot.generation, mte_tag);
            return Ok(TaggedCagePtr {
                slot_id: idx as u32,
                offset: 0,
                gen_tag: slot.generation,
                mte_tag,
                pac_mac,
            });
        }

        let slot_id = u32::try_from(self.slots.len()).map_err(|_| SubpageError::CapacityExhausted)?;
        let generation = 1u32;
        self.slots.push(CageSlotMeta {
            slot_id,
            base_offset,
            requested_size,
            aligned_size,
            generation,
            mte_tag,
            live: true,
        });
        let pac_mac = compute_pac(self.pac_secret, slot_id, base_offset, generation, mte_tag);
        Ok(TaggedCagePtr {
            slot_id,
            offset: 0,
            gen_tag: generation,
            mte_tag,
            pac_mac,
        })
    }

    fn validate_ptr(&self, ptr: TaggedCagePtr, access_len: usize) -> Result<&CageSlotMeta, SubpageError> {
        let slot = self.slots.get(ptr.slot_id as usize).ok_or(SubpageError::InvalidSlot)?;
        if !slot.live || ptr.gen_tag != slot.generation {
            return Err(SubpageError::UseAfterFree {
                expected_gen: slot.generation,
                got_gen: ptr.gen_tag,
            });
        }
        if ptr.mte_tag != slot.mte_tag {
            return Err(SubpageError::MteTagMismatch {
                expected: slot.mte_tag,
                got: ptr.mte_tag,
            });
        }
        let expected_pac = compute_pac(
            self.pac_secret,
            slot.slot_id,
            slot.base_offset,
            slot.generation,
            slot.mte_tag,
        );
        if ptr.pac_mac != expected_pac {
            return Err(SubpageError::PacAuthFailed);
        }
        let end = ptr.offset.checked_add(access_len).ok_or(SubpageError::OutOfBounds {
            offset: ptr.offset,
            len: access_len,
            slot_size: slot.requested_size,
        })?;
        if end > slot.requested_size {
            return Err(SubpageError::OutOfBounds {
                offset: ptr.offset,
                len: access_len,
                slot_size: slot.requested_size,
            });
        }
        Ok(slot)
    }

    pub fn write_bytes(&mut self, ptr: TaggedCagePtr, data: &[u8]) -> Result<(), SubpageError> {
        let slot = *self.validate_ptr(ptr, data.len())?;
        let abs_off = slot.base_offset + ptr.offset;
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), self.slab_ptr.add(abs_off), data.len());
        }
        Ok(())
    }

    pub fn read_bytes(&self, ptr: TaggedCagePtr, len: usize) -> Result<Vec<u8>, SubpageError> {
        let slot = self.validate_ptr(ptr, len)?;
        let abs_off = slot.base_offset + ptr.offset;
        let mut out = vec![0u8; len];
        unsafe {
            ptr::copy_nonoverlapping(self.slab_ptr.add(abs_off), out.as_mut_ptr(), len);
        }
        Ok(out)
    }

    pub fn realloc_tenant(&mut self, old: TaggedCagePtr, new_size: usize) -> Result<TaggedCagePtr, SubpageError> {
        let old_slot = *self.validate_ptr(old, 0)?;
        if new_size == 0 {
            return Err(SubpageError::InvalidSize);
        }
        let new_aligned = CoalescingSubpagePool::align_64(new_size).ok_or(SubpageError::InvalidSize)?;
        if new_aligned > MAX_MARGINAL_CAGE_BYTES {
            return Err(SubpageError::ExceedsMarginalCap {
                requested: new_aligned,
                cap: MAX_MARGINAL_CAGE_BYTES,
            });
        }
        let copy_len = old_slot.requested_size.min(new_size);
        let saved = self.read_bytes(TaggedCagePtr { offset: 0, ..old }, copy_len)?;

        unsafe {
            ptr::write_bytes(self.slab_ptr.add(old_slot.base_offset), 0, old_slot.aligned_size);
        }
        if !self.pool.free(old_slot.base_offset, old_slot.aligned_size) {
            return Err(SubpageError::DoubleFree);
        }
        let (new_base, new_alloc) = self
            .pool
            .alloc(new_aligned)
            .ok_or(SubpageError::CapacityExhausted)?;
        unsafe {
            ptr::write_bytes(self.slab_ptr.add(new_base), 0, new_alloc);
            ptr::copy_nonoverlapping(saved.as_ptr(), self.slab_ptr.add(new_base), copy_len);
        }

        let new_mte = ((old_slot.mte_tag + 1) & 0x0F).max(1);
        let slot = &mut self.slots[old.slot_id as usize];
        slot.base_offset = new_base;
        slot.requested_size = new_size;
        slot.aligned_size = new_alloc;
        slot.generation = slot.generation.saturating_add(1);
        slot.mte_tag = new_mte;
        slot.live = true;
        let pac_mac = compute_pac(self.pac_secret, slot.slot_id, new_base, slot.generation, new_mte);
        Ok(TaggedCagePtr {
            slot_id: slot.slot_id,
            offset: 0,
            gen_tag: slot.generation,
            mte_tag: new_mte,
            pac_mac,
        })
    }

    pub fn free_tenant(&mut self, ptr: TaggedCagePtr) -> Result<(), SubpageError> {
        let slot = self.slots.get_mut(ptr.slot_id as usize).ok_or(SubpageError::InvalidSlot)?;
        if !slot.live {
            return Err(SubpageError::DoubleFree);
        }
        if ptr.gen_tag != slot.generation {
            return Err(SubpageError::UseAfterFree {
                expected_gen: slot.generation,
                got_gen: ptr.gen_tag,
            });
        }
        if ptr.mte_tag != slot.mte_tag {
            return Err(SubpageError::MteTagMismatch {
                expected: slot.mte_tag,
                got: ptr.mte_tag,
            });
        }
        let expected_pac = compute_pac(self.pac_secret, slot.slot_id, slot.base_offset, slot.generation, slot.mte_tag);
        if ptr.pac_mac != expected_pac {
            return Err(SubpageError::PacAuthFailed);
        }
        let (base, len) = (slot.base_offset, slot.aligned_size);
        unsafe {
            ptr::write_bytes(self.slab_ptr.add(base), 0, len);
        }
        if !self.pool.free(base, len) {
            return Err(SubpageError::DoubleFree);
        }
        slot.live = false;
        slot.generation = slot.generation.saturating_add(1);
        slot.mte_tag = ((slot.mte_tag + 1) & 0x0F).max(1);
        Ok(())
    }

    pub fn verify_pairwise_disjoint(&self) -> bool {
        let mut spans: Vec<(usize, usize)> = self
            .slots
            .iter()
            .filter(|s| s.live)
            .map(|s| (s.base_offset, s.base_offset + s.aligned_size))
            .collect();
        spans.sort_unstable_by_key(|&(start, _)| start);
        for w in spans.windows(2) {
            if w[0].1 > w[1].0 {
                return false;
            }
        }
        spans.iter().all(|&(s, e)| s % SUBPAGE_ALIGN == 0 && e <= self.slab_len)
    }

    pub fn stats(&self) -> CageDensityStats {
        let live_tenants = self.slots.iter().filter(|s| s.live).count();
        let allocated_slab_bytes = self.pool.allocated_bytes();
        let metadata_bytes = self.slots.len() * std::mem::size_of::<CageSlotMeta>();
        let marginal_bytes_per_tenant = if live_tenants == 0 {
            0
        } else {
            (allocated_slab_bytes + metadata_bytes).div_ceil(live_tenants)
        };
        CageDensityStats {
            live_tenants,
            allocated_slab_bytes,
            metadata_bytes,
            backing_usable_bytes: self.slab_len,
            marginal_bytes_per_tenant,
            free_spans: self.pool.free_span_count(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hundred_tenant_density_under_12kib_and_spatial_disjointness() {
        let mut cage = SubpageVirtualCage::new(2 * 1024 * 1024, 2).expect("subpage cage");
        assert!(cage.metadata_is_out_of_band());
        assert!(!cage.backing_cage().is_executable());

        let mut ptrs = Vec::with_capacity(100);
        for i in 0..100usize {
            let req = 2048 + (i % 7) * 1024;
            let p = cage.alloc_tenant(req).expect("alloc tenant");
            let tag_bytes = (i as u32).to_le_bytes();
            cage.write_bytes(p, &tag_bytes).expect("write tenant header");
            ptrs.push((p, req, tag_bytes));
        }

        assert!(cage.verify_pairwise_disjoint());
        let st = cage.stats();
        assert_eq!(st.live_tenants, 100);
        assert!(
            st.marginal_bytes_per_tenant <= MAX_MARGINAL_CAGE_BYTES,
            "marginal footprint {} > 12288 B",
            st.marginal_bytes_per_tenant
        );

        for &(p, req, expected) in &ptrs {
            assert_eq!(cage.read_bytes(p, 4).unwrap(), expected);
            let oob = TaggedCagePtr { offset: req - 2, ..p };
            assert!(matches!(cage.read_bytes(oob, 4), Err(SubpageError::OutOfBounds { .. })));
        }

        for i in (0..100).step_by(2) {
            let p = ptrs[i].0;
            cage.free_tenant(p).expect("free");
            assert!(matches!(cage.read_bytes(p, 4), Err(SubpageError::UseAfterFree { .. })));
            assert_eq!(cage.free_tenant(p), Err(SubpageError::DoubleFree));
        }
        for i in (1..100).step_by(2) {
            cage.free_tenant(ptrs[i].0).expect("free");
        }
        assert_eq!(cage.stats().live_tenants, 0);
        assert_eq!(cage.stats().allocated_slab_bytes, 0);
        assert_eq!(cage.stats().free_spans, 1);
    }

    #[test]
    fn temporal_realloc_pac_mte_bti_and_cap_enforcement() {
        let mut cage = SubpageVirtualCage::new(256 * 1024, 1).expect("cage");

        assert!(matches!(
            cage.alloc_tenant(MAX_MARGINAL_CAGE_BYTES + 64),
            Err(SubpageError::ExceedsMarginalCap { .. })
        ));

        let p1 = cage.alloc_tenant(1024).unwrap();
        cage.write_bytes(p1, b"zroid-subpage").unwrap();

        let mut bad_pac = p1;
        bad_pac.pac_mac ^= 1;
        assert_eq!(cage.read_bytes(bad_pac, 4), Err(SubpageError::PacAuthFailed));

        let mut bad_mte = p1;
        bad_mte.mte_tag ^= 0x03;
        assert!(matches!(cage.read_bytes(bad_mte, 4), Err(SubpageError::MteTagMismatch { .. })));

        let p2 = cage.realloc_tenant(p1, 4096).unwrap();
        assert_eq!(p2.gen_tag, p1.gen_tag + 1);
        assert_eq!(cage.read_bytes(p2, 13).unwrap(), b"zroid-subpage");
        assert!(matches!(cage.read_bytes(p1, 4), Err(SubpageError::UseAfterFree { .. })));

        cage.register_bti_landing_pad(0x1004);
        assert!(cage.verify_bti_target(0x1004).is_ok());
        assert_eq!(cage.verify_bti_target(0x9999), Err(SubpageError::BtiTargetInvalid));
    }
}
