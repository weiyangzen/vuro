//! Virtual memory sandbox cage with `PROT_NONE` guard pages and strictly out-of-band metadata (`G01`).
//!
//! All [`RegionMeta`] descriptors live on the host heap disjoint from the caged virtual reservation
//! (never inline at `user_addr - 64`). Leading/trailing guards and freed pages are `PROT_NONE`,
//! and live pages are strictly non-executable (`PROT_READ | PROT_WRITE` or `PROT_READ` only).

use std::ptr;
use std::slice;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CageError {
    InvalidSize, OutOfMemory, OsError(i32), OutOfBounds, InvalidRegion, ReadOnlyRegion, CapacityExhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CageRegion { pub slot: u32, pub id: u64 }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionMeta {
    pub id: u64,
    pub offset: usize,
    pub len: usize,
    pub mapped_len: usize,
    pub live: bool,
    pub writable: bool,
}

pub fn cage_page_size() -> usize {
    static PAGE_SIZE: OnceLock<usize> = OnceLock::new();
    *PAGE_SIZE.get_or_init(os::query_page_size)
}

#[inline]
fn align_up(value: usize, align: usize) -> Result<usize, CageError> {
    let mask = align - 1;
    value.checked_add(mask).map(|v| v & !mask).ok_or(CageError::InvalidSize)
}

pub struct VirtualCage {
    page_size: usize,
    guard_bytes: usize,
    reservation_base: *mut u8,
    reservation_len: usize,
    usable_base: *mut u8,
    usable_len: usize,
    bump_offset: usize,
    next_id: u64,
    regions: Vec<RegionMeta>,
    free_ranges: Vec<(usize, usize)>,
}

// SAFETY: `VirtualCage` uniquely owns its OS virtual mapping and out-of-band metadata.
unsafe impl Send for VirtualCage {}

impl VirtualCage {
    /// Reserves leading/trailing `PROT_NONE` guard pages (`guard_pages.max(1)`) around `usable_bytes`.
    pub fn new(usable_bytes: usize, guard_pages: usize) -> Result<Self, CageError> {
        if usable_bytes == 0 { return Err(CageError::InvalidSize); }
        let ps = cage_page_size();
        let guard_bytes = guard_pages.max(1).checked_mul(ps).ok_or(CageError::InvalidSize)?;
        let usable_len = align_up(usable_bytes, ps)?;
        let reservation_len = guard_bytes.checked_mul(2).and_then(|g| g.checked_add(usable_len)).ok_or(CageError::InvalidSize)?;
        let reservation_base = os::reserve_prot_none(reservation_len)?;
        // SAFETY: `guard_bytes < reservation_len` inside freshly reserved mapping.
        let usable_base = unsafe { reservation_base.add(guard_bytes) };
        Ok(Self {
            page_size: ps, guard_bytes, reservation_base, reservation_len, usable_base, usable_len,
            bump_offset: 0, next_id: 1, regions: Vec::new(), free_ranges: Vec::new(),
        })
    }

    #[inline] pub fn page_size(&self) -> usize { self.page_size }
    #[inline] pub fn guard_bytes(&self) -> usize { self.guard_bytes }
    #[inline] pub fn usable_len(&self) -> usize { self.usable_len }
    #[inline] pub const fn is_executable(&self) -> bool { false }
    #[inline] pub fn leading_guard_range(&self) -> (usize, usize) { let s = self.reservation_base as usize; (s, s + self.guard_bytes) }
    #[inline] pub fn usable_range(&self) -> (usize, usize) { let s = self.usable_base as usize; (s, s + self.usable_len) }
    #[inline] pub fn trailing_guard_range(&self) -> (usize, usize) { let s = (self.usable_base as usize) + self.usable_len; (s, s + self.guard_bytes) }
    #[inline] pub fn reservation_range(&self) -> (usize, usize) { let s = self.reservation_base as usize; (s, s + self.reservation_len) }

    #[inline]
    pub fn is_in_guard(&self, addr: usize) -> bool {
        let (ls, le) = self.leading_guard_range();
        let (ts, te) = self.trailing_guard_range();
        (addr >= ls && addr < le) || (addr >= ts && addr < te)
    }

    #[inline]
    pub fn check_bounds(&self, offset: usize, len: usize) -> Result<usize, CageError> {
        let end = offset.checked_add(len).ok_or(CageError::OutOfBounds)?;
        if end > self.usable_len { Err(CageError::OutOfBounds) } else { Ok(end) }
    }

    #[inline]
    pub fn contains_range(&self, addr: usize, len: usize) -> bool {
        let (us, ue) = self.usable_range();
        addr.checked_add(len).map_or(false, |end| addr >= us && end <= ue)
    }

    /// Proves host metadata storage lies strictly outside `[reservation_base, reservation_end)`.
    pub fn meta_is_out_of_band(&self) -> bool {
        if self.regions.capacity() == 0 { return true; }
        let ms = self.regions.as_ptr() as usize;
        let me = ms.saturating_add(self.regions.capacity().saturating_mul(std::mem::size_of::<RegionMeta>()));
        let (rs, re) = self.reservation_range();
        me <= rs || ms >= re
    }

    /// Creates a `VUR-Z-006` sub-page coalescing cage (`<= 12 KiB`/app marginal footprint)
    /// backed by a guard-paged `VirtualCage` slab.
    pub fn new_subpage_cage(
        total_slab_bytes: usize,
        guard_pages: usize,
    ) -> Result<crate::subpage_cage::SubpageCage, crate::subpage_cage::SubpageError> {
        crate::subpage_cage::SubpageCage::new(total_slab_bytes, guard_pages)
    }

    /// Creates a `VUR-Z-011` CoW sub-page bucket density optimizer backed by `SubpageCage`.
    pub fn new_subpage_optimizer(
        total_slab_bytes: usize,
        guard_pages: usize,
    ) -> Result<crate::subpage_cage::SubpageBucketOptimizer, crate::subpage_cage::SubpageError> {
        crate::subpage_cage::SubpageBucketOptimizer::new(total_slab_bytes, guard_pages)
    }

    /// Commits (`PROT_READ | PROT_WRITE`, non-exec) a zeroed region with out-of-band metadata.
    pub fn alloc_region(&mut self, len: usize) -> Result<CageRegion, CageError> {
        if len == 0 { return Err(CageError::InvalidSize); }
        let mapped_len = align_up(len, self.page_size)?;
        let offset = if let Some(pos) = self.free_ranges.iter().position(|&(_, flen)| flen == mapped_len) {
            self.free_ranges.swap_remove(pos).0
        } else {
            let end = self.bump_offset.checked_add(mapped_len).ok_or(CageError::CapacityExhausted)?;
            if end > self.usable_len { return Err(CageError::CapacityExhausted); }
            let off = self.bump_offset;
            self.bump_offset = end;
            off
        };
        let ptr = unsafe { self.usable_base.add(offset) };
        if let Err(e) = os::commit_rw(ptr, mapped_len) {
            self.free_ranges.push((offset, mapped_len));
            return Err(e);
        }
        unsafe { ptr::write_bytes(ptr, 0, mapped_len) };

        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or(CageError::CapacityExhausted)?;
        let meta = RegionMeta { id, offset, len, mapped_len, live: true, writable: true };
        if let Some((idx, slot)) = self.regions.iter_mut().enumerate().find(|(_, r)| !r.live) {
            *slot = meta;
            return Ok(CageRegion { slot: idx as u32, id });
        }
        if self.regions.len() >= u32::MAX as usize {
            let _ = os::decommit_prot_none(ptr, mapped_len);
            self.free_ranges.push((offset, mapped_len));
            return Err(CageError::CapacityExhausted);
        }
        let slot = self.regions.len() as u32;
        self.regions.push(meta);
        Ok(CageRegion { slot, id })
    }

    fn resolve(&self, region: CageRegion) -> Result<&RegionMeta, CageError> {
        let meta = self.regions.get(region.slot as usize).ok_or(CageError::InvalidRegion)?;
        if !meta.live || meta.id != region.id { Err(CageError::InvalidRegion) } else { Ok(meta) }
    }

    pub fn region_meta(&self, region: CageRegion) -> Result<RegionMeta, CageError> { self.resolve(region).copied() }
    pub fn region_addr(&self, region: CageRegion) -> Result<usize, CageError> { Ok((self.usable_base as usize) + self.resolve(region)?.offset) }
    pub fn live_region_count(&self) -> usize { self.regions.iter().filter(|r| r.live).count() }

    pub fn make_readonly(&mut self, region: CageRegion) -> Result<(), CageError> {
        let meta = self.regions.get_mut(region.slot as usize).ok_or(CageError::InvalidRegion)?;
        if !meta.live || meta.id != region.id { return Err(CageError::InvalidRegion); }
        os::protect_ro(unsafe { self.usable_base.add(meta.offset) }, meta.mapped_len)?;
        meta.writable = false;
        Ok(())
    }

    pub fn checked_slice(&self, region: CageRegion, rel_offset: usize, len: usize) -> Result<&[u8], CageError> {
        let meta = self.resolve(region)?;
        if rel_offset.checked_add(len).ok_or(CageError::OutOfBounds)? > meta.len { return Err(CageError::OutOfBounds); }
        let abs = meta.offset.checked_add(rel_offset).ok_or(CageError::OutOfBounds)?;
        self.check_bounds(abs, len)?;
        Ok(unsafe { slice::from_raw_parts(self.usable_base.add(abs), len) })
    }

    pub fn checked_slice_mut(&mut self, region: CageRegion, rel_offset: usize, len: usize) -> Result<&mut [u8], CageError> {
        let meta = *self.resolve(region)?;
        if !meta.writable { return Err(CageError::ReadOnlyRegion); }
        if rel_offset.checked_add(len).ok_or(CageError::OutOfBounds)? > meta.len { return Err(CageError::OutOfBounds); }
        let abs = meta.offset.checked_add(rel_offset).ok_or(CageError::OutOfBounds)?;
        self.check_bounds(abs, len)?;
        Ok(unsafe { slice::from_raw_parts_mut(self.usable_base.add(abs), len) })
    }

    pub fn free_region(&mut self, region: CageRegion) -> Result<(), CageError> {
        let meta = self.regions.get_mut(region.slot as usize).ok_or(CageError::InvalidRegion)?;
        if !meta.live || meta.id != region.id { return Err(CageError::InvalidRegion); }
        let (offset, mapped_len) = (meta.offset, meta.mapped_len);
        meta.live = false;
        meta.writable = false;
        os::decommit_prot_none(unsafe { self.usable_base.add(offset) }, mapped_len)?;
        self.free_ranges.push((offset, mapped_len));
        Ok(())
    }
}

impl Drop for VirtualCage {
    fn drop(&mut self) {
        if !self.reservation_base.is_null() && self.reservation_len > 0 {
            let _ = os::release_mapping(self.reservation_base, self.reservation_len);
        }
    }
}

#[cfg(unix)]
mod os {
    use std::ffi::c_void;
    use std::ptr;
    use super::CageError;

    const PROT_NONE: i32 = 0;
    const PROT_READ: i32 = 1;
    const PROT_WRITE: i32 = 2;
    const MAP_PRIVATE: i32 = 2;
    const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

    #[cfg(any(target_os = "linux", target_os = "android"))] const MAP_ANON: i32 = 0x20;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))] const MAP_ANON: i32 = 0x1000;
    #[cfg(any(target_os = "linux", target_os = "android"))] const SC_PAGESIZE: i32 = 30;
    #[cfg(any(target_os = "macos", target_os = "ios"))] const SC_PAGESIZE: i32 = 29;
    #[cfg(any(target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))] const SC_PAGESIZE: i32 = 47;
    #[cfg(any(target_os = "linux", target_os = "android"))] const MADV_RECLAIM: i32 = 4;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))] const MADV_RECLAIM: i32 = 5;

    extern "C" {
        fn sysconf(name: i32) -> isize;
        fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> i32;
        fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
        fn madvise(addr: *mut c_void, len: usize, advice: i32) -> i32;
    }

    fn last_os_err() -> CageError { CageError::OsError(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1)) }
    pub fn query_page_size() -> usize { let v = unsafe { sysconf(SC_PAGESIZE) }; if v > 0 && (v as usize).is_power_of_two() { v as usize } else { 4096 } }
    pub fn reserve_prot_none(len: usize) -> Result<*mut u8, CageError> {
        let p = unsafe { mmap(ptr::null_mut(), len, PROT_NONE, MAP_PRIVATE | MAP_ANON, -1, 0) };
        if p == MAP_FAILED || p.is_null() { Err(last_os_err()) } else { Ok(p as *mut u8) }
    }
    pub fn commit_rw(ptr: *mut u8, len: usize) -> Result<(), CageError> { if unsafe { mprotect(ptr as *mut c_void, len, PROT_READ | PROT_WRITE) } == 0 { Ok(()) } else { Err(last_os_err()) } }
    pub fn protect_ro(ptr: *mut u8, len: usize) -> Result<(), CageError> { if unsafe { mprotect(ptr as *mut c_void, len, PROT_READ) } == 0 { Ok(()) } else { Err(last_os_err()) } }
    pub fn decommit_prot_none(ptr: *mut u8, len: usize) -> Result<(), CageError> {
        let _ = unsafe { madvise(ptr as *mut c_void, len, MADV_RECLAIM) };
        if unsafe { mprotect(ptr as *mut c_void, len, PROT_NONE) } == 0 { Ok(()) } else { Err(last_os_err()) }
    }
    pub fn release_mapping(ptr: *mut u8, len: usize) -> Result<(), CageError> { if unsafe { munmap(ptr as *mut c_void, len) } == 0 { Ok(()) } else { Err(last_os_err()) } }
}

#[cfg(not(unix))]
mod os {
    use std::alloc::{alloc_zeroed, dealloc, Layout};
    use super::CageError;
    const FALLBACK_PAGE: usize = 65536;
    pub fn query_page_size() -> usize { FALLBACK_PAGE }
    pub fn reserve_prot_none(len: usize) -> Result<*mut u8, CageError> {
        let p = unsafe { alloc_zeroed(Layout::from_size_align(len, FALLBACK_PAGE).map_err(|_| CageError::InvalidSize)?) };
        if p.is_null() { Err(CageError::OutOfMemory) } else { Ok(p) }
    }
    pub fn commit_rw(_: *mut u8, _: usize) -> Result<(), CageError> { Ok(()) }
    pub fn protect_ro(_: *mut u8, _: usize) -> Result<(), CageError> { Ok(()) }
    pub fn decommit_prot_none(_: *mut u8, _: usize) -> Result<(), CageError> { Ok(()) }
    pub fn release_mapping(ptr: *mut u8, len: usize) -> Result<(), CageError> {
        unsafe { dealloc(ptr, Layout::from_size_align(len, FALLBACK_PAGE).map_err(|_| CageError::InvalidSize)?) };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cage_guard_pages_out_of_band_metadata_and_bounds() {
        let ps = cage_page_size();
        let mut cage = VirtualCage::new(ps * 4, 2).expect("cage");
        assert!(!cage.is_executable());
        let (ls, le) = cage.leading_guard_range();
        let (us, ue) = cage.usable_range();
        let (ts, te) = cage.trailing_guard_range();
        assert_eq!((le, ue, le - ls, te - ts), (us, ts, ps * 2, ps * 2));
        assert!(cage.is_in_guard(ls) && cage.is_in_guard(le - 64) && cage.is_in_guard(ts) && !cage.is_in_guard(us));
        assert!(cage.contains_range(us, ps * 4) && !cage.contains_range(le - 64, 64) && !cage.contains_range(us, ps * 4 + 1));
        assert_eq!(cage.check_bounds(usize::MAX, 1), Err(CageError::OutOfBounds));

        let r1 = cage.alloc_region(128).unwrap();
        let r2 = cage.alloc_region(ps + 17).unwrap();
        assert!(cage.meta_is_out_of_band());
        assert!(cage.is_in_guard(cage.region_addr(r1).unwrap() - 64));
        {
            let s = cage.checked_slice_mut(r1, 0, 128).unwrap();
            assert!(s.iter().all(|&b| b == 0));
            s[0] = 0xDE; s[127] = 0xAD;
        }
        assert_eq!((cage.checked_slice(r1, 0, 1).unwrap()[0], cage.checked_slice(r1, 127, 1).unwrap()[0]), (0xDE, 0xAD));
        assert_eq!(cage.checked_slice(r1, 128, 1), Err(CageError::OutOfBounds));
        cage.make_readonly(r1).unwrap();
        assert_eq!(cage.checked_slice_mut(r1, 0, 4), Err(CageError::ReadOnlyRegion));
        cage.free_region(r1).unwrap();
        assert_eq!(cage.checked_slice(r1, 0, 1), Err(CageError::InvalidRegion));
        let r3 = cage.alloc_region(64).unwrap();
        assert!(cage.checked_slice(r3, 0, 64).unwrap().iter().all(|&b| b == 0));
        assert_eq!(cage.alloc_region(ps * 4), Err(CageError::CapacityExhausted));
        cage.free_region(r2).unwrap();
        cage.free_region(r3).unwrap();
        assert_eq!(cage.live_region_count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_proc_maps_proves_prot_none_guards_and_non_exec_interior() {
        let ps = cage_page_size();
        let mut cage = VirtualCage::new(ps * 2, 1).unwrap();
        let r = cage.alloc_region(ps).unwrap();
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let perms = |addr: usize| -> Option<String> {
            maps.lines().find_map(|line| {
                let mut it = line.split_whitespace();
                let (lo_s, hi_s) = it.next()?.split_once('-')?;
                let p = it.next()?;
                let (lo, hi) = (usize::from_str_radix(lo_s, 16).ok()?, usize::from_str_radix(hi_s, 16).ok()?);
                (addr >= lo && addr < hi).then(|| p.to_string())
            })
        };
        assert_eq!(perms(cage.leading_guard_range().0).as_deref(), Some("---p"));
        assert_eq!(perms(cage.region_addr(r).unwrap()).as_deref(), Some("rw-p"));
        assert_eq!(perms(cage.trailing_guard_range().0).as_deref(), Some("---p"));
    }

    #[test]
    fn virtual_cage_wires_subpage_cage_under_12kib() {
        let mut sc = VirtualCage::new_subpage_cage(128 * 1024, 1).expect("subpage cage");
        let p = sc.alloc_tenant(4096).expect("alloc tenant");
        sc.write_bytes(p, b"zpk-cage").expect("write");
        assert_eq!(sc.read_bytes(p, 8).expect("read"), b"zpk-cage");
        assert!(sc.stats().marginal_bytes_per_tenant <= crate::subpage_cage::MAX_MARGINAL_CAGE_BYTES);
        let (_c2, _p2, st2) = crate::provision_zpk_subpage_cage(128 * 1024, 4096).expect("provision");
        assert!(st2.marginal_bytes_per_tenant <= crate::subpage_cage::MAX_MARGINAL_CAGE_BYTES);
    }
}
