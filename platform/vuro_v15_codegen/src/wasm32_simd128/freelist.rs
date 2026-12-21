// SPDX-License-Identifier: Apache-2.0
//! Bounded 4..256 MiB Segregated Freelist Linear-Memory Allocator Emitter for Wasm32 (`VUR-Z-009`).
//! Replaces the 1 MiB bump-only MVP with O(1) size-class reuse, bounded `memory.grow`,
//! live leak/reuse telemetry, and deterministic `unreachable` traps on double-free / cage OOM.

/// Wasm32 linear-memory page size (64 KiB).
pub const WASM_PAGE_BYTES: u32 = 65_536;
/// Default Tier-S2 sandbox minimum linear memory: 4 MiB (64 pages).
pub const DEFAULT_MIN_PAGES: u32 = 64;
/// Default Tier-S2 sandbox maximum linear memory: 256 MiB (4,096 pages).
pub const DEFAULT_MAX_PAGES: u32 = 4_096;

/// Linear-memory header addresses (inside reserved page 0 `[0..65536)`).
pub const OFF_INIT: u32 = 0;
pub const OFF_BUMP: u32 = 4;
pub const OFF_LIMIT: u32 = 8;
pub const OFF_LIVE_BYTES: u32 = 12;
pub const OFF_LIVE_BLOCKS: u32 = 16;
pub const OFF_HIGH_WATER: u32 = 20;
pub const OFF_REUSE_HITS: u32 = 24;
pub const OFF_FREE_HEADS: u32 = 64; // 16 size classes x 4B = [64..128)
pub const NUM_SIZE_CLASSES: u32 = 16; // 32B .. 1MiB
pub const HEAP_START_ADDR: u32 = 65_536;
pub const BLOCK_HDR_BYTES: u32 = 16;
pub const MAGIC_LIVE: i32 = 0x5646_4C41; // "VFLA"
pub const MAGIC_FREE: i32 = 0x4652_4545; // "FREE"

/// Configuration for Tier-S2 Wasm32 bounded linear-memory cage (`4..256 MiB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreelistConfig {
    pub min_pages: u32,
    pub max_pages: u32,
}

impl Default for FreelistConfig {
    fn default() -> Self {
        Self { min_pages: DEFAULT_MIN_PAGES, max_pages: DEFAULT_MAX_PAGES }
    }
}

impl FreelistConfig {
    pub fn validate(self) -> Result<(), String> {
        if self.min_pages < DEFAULT_MIN_PAGES {
            return Err(format!(
                "min_pages {} below 4 MiB (64-page) Tier-S2 floor",
                self.min_pages
            ));
        }
        if self.max_pages > DEFAULT_MAX_PAGES || self.max_pages < self.min_pages {
            return Err(format!(
                "max_pages {} invalid for 4..256 MiB (64..4096 page) Tier-S2 cage",
                self.max_pages
            ));
        }
        Ok(())
    }
}

/// Low-level Wasm32 LEB128 + bytecode emission helpers.
pub fn push_uleb(out: &mut Vec<u8>, mut v: u32) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

pub fn push_sleb(out: &mut Vec<u8>, mut v: i32) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
        out.push(if done { b } else { b | 0x80 });
        if done {
            break;
        }
    }
}

pub fn emit_i32_const(code: &mut Vec<u8>, v: i32) {
    code.push(0x41);
    push_sleb(code, v);
}

pub fn emit_local_get(code: &mut Vec<u8>, idx: u32) {
    code.push(0x20);
    push_uleb(code, idx);
}

pub fn emit_local_set(code: &mut Vec<u8>, idx: u32) {
    code.push(0x21);
    push_uleb(code, idx);
}

pub fn emit_local_tee(code: &mut Vec<u8>, idx: u32) {
    code.push(0x22);
    push_uleb(code, idx);
}

pub fn emit_i32_load(code: &mut Vec<u8>, offset: u32) {
    code.push(0x28);
    push_uleb(code, 2); // align=4B
    push_uleb(code, offset);
}

pub fn emit_i32_store(code: &mut Vec<u8>, offset: u32) {
    code.push(0x36);
    push_uleb(code, 2); // align=4B
    push_uleb(code, offset);
}

pub fn encode_func_body(locals: &[(u32, u8)], instrs: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(instrs.len() + 16);
    push_uleb(&mut body, locals.len() as u32);
    for &(count, ty) in locals {
        push_uleb(&mut body, count);
        body.push(ty);
    }
    body.extend_from_slice(instrs);
    body.push(0x0B); // end
    let mut framed = Vec::with_capacity(body.len() + 5);
    push_uleb(&mut framed, body.len() as u32);
    framed.extend_from_slice(&body);
    framed
}

/// Emit `vuro_fl_init() -> ()`: resets freelist headers, bump pointer, and telemetry counters.
pub fn build_fl_init_body() -> Vec<u8> {
    let mut c = Vec::new();
    // Zero page-0 allocator metadata [0..256) using bulk-memory `memory.fill`
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 256);
    c.extend_from_slice(&[0xFC, 0x0B, 0x00]); // memory.fill mem0

    // init = 1
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 1);
    emit_i32_store(&mut c, OFF_INIT);

    // bump = HEAP_START_ADDR (65536)
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, HEAP_START_ADDR as i32);
    emit_i32_store(&mut c, OFF_BUMP);

    // limit = memory.size(0) << 16
    emit_i32_const(&mut c, 0);
    c.extend_from_slice(&[0x3F, 0x00]); // memory.size 0
    emit_i32_const(&mut c, 16);
    c.push(0x74); // i32.shl
    emit_i32_store(&mut c, OFF_LIMIT);

    encode_func_body(&[], &c)
}

/// Emit `vuro_fl_alloc(req_size: i32) -> i32`:
/// O(1) segregated-class freelist pop with fallback bump + bounded `memory.grow`.
pub fn build_fl_alloc_body(init_fn_idx: u32) -> Vec<u8> {
    // param 0: req_size (i32)
    // locals: 1: class_idx, 2: class_sz, 3: head_addr, 4: blk, 5: total, 6: new_bump, 7: pages_need
    let mut c = Vec::new();

    // Auto-init if OFF_INIT == 0
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_INIT);
    c.push(0x45); // i32.eqz
    c.extend_from_slice(&[0x04, 0x40]); // if void
    c.push(0x10);
    push_uleb(&mut c, init_fn_idx);
    c.push(0x0B); // end if

    // Reject negative request sizes
    emit_local_get(&mut c, 0);
    emit_i32_const(&mut c, 0);
    c.push(0x48); // i32.lt_s
    c.extend_from_slice(&[0x04, 0x40]);
    c.push(0x00); // unreachable
    c.push(0x0B);

    // Compute size class: class_idx = 0, class_sz = 32; while (class_sz < req_size) { class_sz <<= 1; class_idx++; }
    emit_i32_const(&mut c, 0);
    emit_local_set(&mut c, 1);
    emit_i32_const(&mut c, 32);
    emit_local_set(&mut c, 2);

    c.extend_from_slice(&[0x02, 0x40]); // block $break
    c.extend_from_slice(&[0x03, 0x40]); // loop $cont
    emit_local_get(&mut c, 2);
    emit_local_get(&mut c, 0);
    c.push(0x4F); // i32.ge_u (class_sz >= req_size)
    c.extend_from_slice(&[0x0D, 0x01]); // br_if $break
    emit_local_get(&mut c, 1);
    emit_i32_const(&mut c, (NUM_SIZE_CLASSES - 1) as i32);
    c.push(0x4F); // i32.ge_u
    c.extend_from_slice(&[0x04, 0x40]);
    c.push(0x00); // unreachable (> 1 MiB single block exceeds segregated class max)
    c.push(0x0B);
    emit_local_get(&mut c, 2);
    emit_i32_const(&mut c, 1);
    c.push(0x74); // i32.shl
    emit_local_set(&mut c, 2);
    emit_local_get(&mut c, 1);
    emit_i32_const(&mut c, 1);
    c.push(0x6A); // i32.add
    emit_local_set(&mut c, 1);
    c.extend_from_slice(&[0x0C, 0x00]); // br $cont
    c.push(0x0B); // end loop
    c.push(0x0B); // end block

    // head_addr = OFF_FREE_HEADS + (class_idx << 2)
    emit_i32_const(&mut c, OFF_FREE_HEADS as i32);
    emit_local_get(&mut c, 1);
    emit_i32_const(&mut c, 2);
    c.push(0x74); // shl
    c.push(0x6A); // add
    emit_local_tee(&mut c, 3);
    emit_i32_load(&mut c, 0);
    emit_local_tee(&mut c, 4); // blk = *head_addr

    // Fast path: reuse from freelist if blk != 0
    c.extend_from_slice(&[0x04, 0x40]); // if (blk != 0)
    // Verify blk.magic == MAGIC_FREE
    emit_local_get(&mut c, 4);
    emit_i32_load(&mut c, 0);
    emit_i32_const(&mut c, MAGIC_FREE);
    c.push(0x47); // i32.ne
    c.extend_from_slice(&[0x04, 0x40]);
    c.push(0x00); // unreachable (corrupted freelist)
    c.push(0x0B);

    // *head_addr = blk.next_free (offset 12)
    emit_local_get(&mut c, 3);
    emit_local_get(&mut c, 4);
    emit_i32_load(&mut c, 12);
    emit_i32_store(&mut c, 0);

    // blk.magic = MAGIC_LIVE; blk.next_free = 0
    emit_local_get(&mut c, 4);
    emit_i32_const(&mut c, MAGIC_LIVE);
    emit_i32_store(&mut c, 0);
    emit_local_get(&mut c, 4);
    emit_i32_const(&mut c, 0);
    emit_i32_store(&mut c, 12);

    // reuse_hits++
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_REUSE_HITS);
    emit_i32_const(&mut c, 1);
    c.push(0x6A);
    emit_i32_store(&mut c, OFF_REUSE_HITS);

    // live_blocks++
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIVE_BLOCKS);
    emit_i32_const(&mut c, 1);
    c.push(0x6A);
    emit_i32_store(&mut c, OFF_LIVE_BLOCKS);

    // live_bytes += class_sz
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIVE_BYTES);
    emit_local_get(&mut c, 2);
    c.push(0x6A);
    emit_i32_store(&mut c, OFF_LIVE_BYTES);

    // return blk + 16
    emit_local_get(&mut c, 4);
    emit_i32_const(&mut c, BLOCK_HDR_BYTES as i32);
    c.push(0x6A);
    c.push(0x0F); // return
    c.push(0x0B); // end if

    // Slow path: bump-allocate total = 16 + class_sz
    emit_local_get(&mut c, 2);
    emit_i32_const(&mut c, BLOCK_HDR_BYTES as i32);
    c.push(0x6A);
    emit_local_set(&mut c, 5); // total

    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_BUMP);
    emit_local_tee(&mut c, 4); // blk = bump
    emit_local_get(&mut c, 5);
    c.push(0x6A);
    emit_local_set(&mut c, 6); // new_bump = blk + total

    // If new_bump > limit, grow memory up to max_pages
    emit_local_get(&mut c, 6);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIMIT);
    c.push(0x4B); // i32.gt_u
    c.extend_from_slice(&[0x04, 0x40]); // if need grow
    // pages_need = ((new_bump - limit) + 65535) >> 16
    emit_local_get(&mut c, 6);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIMIT);
    c.push(0x6B); // i32.sub
    emit_i32_const(&mut c, 65_535);
    c.push(0x6A);
    emit_i32_const(&mut c, 16);
    c.push(0x76); // i32.shr_u
    emit_local_tee(&mut c, 7);
    c.extend_from_slice(&[0x40, 0x00]); // memory.grow 0
    emit_i32_const(&mut c, -1);
    c.push(0x46); // i32.eq (failed -> hit 256 MiB cage cap!)
    c.extend_from_slice(&[0x04, 0x40]);
    c.push(0x00); // unreachable
    c.push(0x0B);
    // update limit = memory.size << 16
    emit_i32_const(&mut c, 0);
    c.extend_from_slice(&[0x3F, 0x00]);
    emit_i32_const(&mut c, 16);
    c.push(0x74);
    emit_i32_store(&mut c, OFF_LIMIT);
    c.push(0x0B); // end if grow

    // bump = new_bump
    emit_i32_const(&mut c, 0);
    emit_local_get(&mut c, 6);
    emit_i32_store(&mut c, OFF_BUMP);

    // Stamp block header [MAGIC_LIVE, class_idx, class_sz, 0]
    emit_local_get(&mut c, 4);
    emit_i32_const(&mut c, MAGIC_LIVE);
    emit_i32_store(&mut c, 0);
    emit_local_get(&mut c, 4);
    emit_local_get(&mut c, 1);
    emit_i32_store(&mut c, 4);
    emit_local_get(&mut c, 4);
    emit_local_get(&mut c, 2);
    emit_i32_store(&mut c, 8);
    emit_local_get(&mut c, 4);
    emit_i32_const(&mut c, 0);
    emit_i32_store(&mut c, 12);

    // Update live_blocks, live_bytes, high_water
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIVE_BLOCKS);
    emit_i32_const(&mut c, 1);
    c.push(0x6A);
    emit_i32_store(&mut c, OFF_LIVE_BLOCKS);

    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIVE_BYTES);
    emit_local_get(&mut c, 2);
    c.push(0x6A);
    emit_local_tee(&mut c, 5); // reuse local 5 as new_live_bytes
    emit_i32_store(&mut c, OFF_LIVE_BYTES);

    emit_local_get(&mut c, 5);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_HIGH_WATER);
    c.push(0x4B); // i32.gt_u
    c.extend_from_slice(&[0x04, 0x40]);
    emit_i32_const(&mut c, 0);
    emit_local_get(&mut c, 5);
    emit_i32_store(&mut c, OFF_HIGH_WATER);
    c.push(0x0B);

    // Return blk + 16
    emit_local_get(&mut c, 4);
    emit_i32_const(&mut c, BLOCK_HDR_BYTES as i32);
    c.push(0x6A);

    encode_func_body(&[(7, 0x7F)], &c)
}

/// Emit `vuro_fl_free(ptr: i32) -> ()`:
/// Validates `MAGIC_LIVE` (trapping with `unreachable` on double-free/UAF!), flips to `MAGIC_FREE`,
/// decrements live telemetry, and pushes block onto its O(1) segregated size-class freelist!
pub fn build_fl_free_body() -> Vec<u8> {
    // param 0: ptr (i32)
    // locals: 1: blk, 2: class_idx, 3: class_sz, 4: head_addr
    let mut c = Vec::new();

    // If ptr == 0, ignore cleanly (C free(NULL) semantics)
    emit_local_get(&mut c, 0);
    c.push(0x45); // i32.eqz
    c.extend_from_slice(&[0x04, 0x40]);
    c.push(0x0F); // return
    c.push(0x0B);

    // Reject pointers below heap start
    emit_local_get(&mut c, 0);
    emit_i32_const(&mut c, (HEAP_START_ADDR + BLOCK_HDR_BYTES) as i32);
    c.push(0x49); // i32.lt_u
    c.extend_from_slice(&[0x04, 0x40]);
    c.push(0x00); // unreachable
    c.push(0x0B);

    // blk = ptr - 16
    emit_local_get(&mut c, 0);
    emit_i32_const(&mut c, BLOCK_HDR_BYTES as i32);
    c.push(0x6B); // i32.sub
    emit_local_tee(&mut c, 1);

    // Check blk.magic == MAGIC_LIVE (catches double-free & invalid pointers!)
    emit_i32_load(&mut c, 0);
    emit_i32_const(&mut c, MAGIC_LIVE);
    c.push(0x47); // i32.ne
    c.extend_from_slice(&[0x04, 0x40]);
    c.push(0x00); // unreachable -> double-free trap!
    c.push(0x0B);

    // Stamp blk.magic = MAGIC_FREE
    emit_local_get(&mut c, 1);
    emit_i32_const(&mut c, MAGIC_FREE);
    emit_i32_store(&mut c, 0);

    // class_idx = blk[4], class_sz = blk[8]
    emit_local_get(&mut c, 1);
    emit_i32_load(&mut c, 4);
    emit_local_set(&mut c, 2);
    emit_local_get(&mut c, 1);
    emit_i32_load(&mut c, 8);
    emit_local_set(&mut c, 3);

    // live_blocks--
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIVE_BLOCKS);
    emit_i32_const(&mut c, 1);
    c.push(0x6B);
    emit_i32_store(&mut c, OFF_LIVE_BLOCKS);

    // live_bytes -= class_sz
    emit_i32_const(&mut c, 0);
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, OFF_LIVE_BYTES);
    emit_local_get(&mut c, 3);
    c.push(0x6B);
    emit_i32_store(&mut c, OFF_LIVE_BYTES);

    // head_addr = OFF_FREE_HEADS + (class_idx << 2)
    emit_i32_const(&mut c, OFF_FREE_HEADS as i32);
    emit_local_get(&mut c, 2);
    emit_i32_const(&mut c, 2);
    c.push(0x74);
    c.push(0x6A);
    emit_local_set(&mut c, 4);

    // blk.next_free = *head_addr; *head_addr = blk
    emit_local_get(&mut c, 1);
    emit_local_get(&mut c, 4);
    emit_i32_load(&mut c, 0);
    emit_i32_store(&mut c, 12);
    emit_local_get(&mut c, 4);
    emit_local_get(&mut c, 1);
    emit_i32_store(&mut c, 0);

    encode_func_body(&[(4, 0x7F)], &c)
}

/// Emit simple telemetry getter reading one `i32` word at `off` in page 0.
pub fn build_fl_getter_body(off: u32) -> Vec<u8> {
    let mut c = Vec::new();
    emit_i32_const(&mut c, 0);
    emit_i32_load(&mut c, off);
    encode_func_body(&[], &c)
}

/// Emit `vuro_fl_page_count() -> i32` returning `memory.size 0`.
pub fn build_fl_page_count_body() -> Vec<u8> {
    encode_func_body(&[], &[0x3F, 0x00])
}
