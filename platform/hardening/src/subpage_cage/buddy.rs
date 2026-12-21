// SPDX-License-Identifier: Apache-2.0
//! 64-byte-aligned sub-page coalescing free-interval allocator with deterministic
//! pairwise spatial disjointness verification (`VUR-Z-006`).

pub const SUBPAGE_ALIGN: usize = 64;
pub const MAX_MARGINAL_CAGE_BYTES: usize = 12_288; // 12 KiB per app ceiling (ZRuntimeMemory.lean)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpan {
    pub offset: usize,
    pub len: usize,
}

#[derive(Debug, Clone)]
pub struct CoalescingSubpagePool {
    capacity: usize,
    free: Vec<FreeSpan>,
    allocated_bytes: usize,
}

impl CoalescingSubpagePool {
    pub fn new(capacity: usize) -> Option<Self> {
        if capacity == 0 || capacity % SUBPAGE_ALIGN != 0 {
            return None;
        }
        Some(Self {
            capacity,
            free: vec![FreeSpan { offset: 0, len: capacity }],
            allocated_bytes: 0,
        })
    }

    #[inline]
    pub fn align_64(n: usize) -> Option<usize> {
        if n == 0 {
            return None;
        }
        n.checked_add(SUBPAGE_ALIGN - 1).map(|v| v & !(SUBPAGE_ALIGN - 1))
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn allocated_bytes(&self) -> usize {
        self.allocated_bytes
    }

    pub fn free_span_count(&self) -> usize {
        self.free.len()
    }

    pub fn alloc(&mut self, req_bytes: usize) -> Option<(usize, usize)> {
        let need = Self::align_64(req_bytes)?;
        let idx = self.free.iter().position(|s| s.len >= need)?;
        let span = self.free[idx];
        let off = span.offset;
        if span.len == need {
            self.free.remove(idx);
        } else {
            self.free[idx] = FreeSpan {
                offset: span.offset + need,
                len: span.len - need,
            };
        }
        self.allocated_bytes += need;
        Some((off, need))
    }

    pub fn free(&mut self, offset: usize, len: usize) -> bool {
        if len == 0 || offset % SUBPAGE_ALIGN != 0 || len % SUBPAGE_ALIGN != 0 {
            return false;
        }
        let end = match offset.checked_add(len) {
            Some(e) if e <= self.capacity => e,
            _ => return false,
        };
        for s in &self.free {
            let se = s.offset + s.len;
            if offset < se && s.offset < end {
                return false;
            }
        }
        let pos = self.free.partition_point(|s| s.offset < offset);
        self.free.insert(pos, FreeSpan { offset, len });
        if pos + 1 < self.free.len() && self.free[pos].offset + self.free[pos].len == self.free[pos + 1].offset {
            self.free[pos].len += self.free[pos + 1].len;
            self.free.remove(pos + 1);
        }
        if pos > 0 && self.free[pos - 1].offset + self.free[pos - 1].len == self.free[pos].offset {
            self.free[pos - 1].len += self.free[pos].len;
            self.free.remove(pos);
        }
        self.allocated_bytes = self.allocated_bytes.saturating_sub(len);
        true
    }
}
