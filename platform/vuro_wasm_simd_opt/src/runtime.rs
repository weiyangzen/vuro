// SPDX-License-Identifier: Apache-2.0
use super::binary::*;

// Globals: bump pointer, mark stack byte depth, non-reusable mark serial.
// Stack entries are (heap pointer, serial), in the reserved low-memory prefix.
pub fn install(m: &mut Module, simd: bool) {
    let mut f = Func::new("vuro_heap_top", &[], &[I32]);
    f.global(0);
    m.add(f);
    let mut f = Func::new("vuro_heap_mark", &[], &[I32]);
    f.global(1);
    f.int(HEAP_BASE);
    f.op(0x4f);
    f.trap_if();
    f.global(2);
    f.int(-1);
    f.op(0x46);
    f.trap_if();
    f.global(2);
    f.int(1);
    f.op(0x6a);
    f.put_global(2);
    f.global(1);
    f.global(0);
    f.mem(0x36, 0);
    f.global(1);
    f.global(2);
    f.mem(0x36, 4);
    f.global(1);
    f.int(8);
    f.op(0x6a);
    f.put_global(1);
    f.global(2);
    m.add(f);

    let mut f = Func::new("vuro_heap_rewind", &[I32], &[]);
    let slot = f.local(I32);
    let base = f.local(I32);
    f.global(1);
    f.op(0x45);
    f.trap_if();
    f.global(1);
    f.int(8);
    f.op(0x6b);
    f.tee(slot);
    f.mem(0x28, 4);
    f.get(0);
    f.op(0x47);
    f.trap_if();
    f.get(slot);
    f.mem(0x28, 0);
    f.tee(base);
    f.int(HEAP_BASE);
    f.op(0x49);
    f.trap_if();
    f.get(base);
    f.int(15);
    f.op(0x71);
    f.trap_if();
    f.get(base);
    f.global(0);
    f.op(0x4b);
    f.trap_if();
    f.get(slot);
    f.put_global(1);
    f.get(base);
    f.put_global(0);
    m.add(f);

    let mut f = Func::new("vuro_alloc", &[I32], &[I32]);
    let end = f.local(I32);
    let pages = f.local(I32);
    f.get(0);
    f.int(MAX_BYTES);
    f.global(0);
    f.op(0x6b);
    f.op(0x4b);
    f.trap_if();
    f.global(0);
    f.get(0);
    f.op(0x6a);
    f.int(15);
    f.op(0x6a);
    f.int(-16);
    f.op(0x71);
    f.tee(end);
    f.int(65535);
    f.op(0x6a);
    f.int(16);
    f.op(0x76);
    f.tee(pages);
    f.raw(&[0x3f, 0]);
    f.op(0x4b);
    f.when();
    f.get(pages);
    f.raw(&[0x3f, 0, 0x6b, 0x40, 0]);
    f.int(-1);
    f.op(0x46);
    f.trap_if();
    f.end();
    f.global(0);
    f.get(end);
    f.put_global(0);
    let alloc = m.add(f);
    let mut f = Func::new("vuro_alloc_zero", &[I32], &[I32]);
    let ptr = f.local(I32);
    f.get(0);
    f.call(alloc);
    f.tee(ptr);
    f.int(0);
    f.get(0);
    f.raw(&[0xfc, 11, 0]);
    f.get(ptr);
    m.add(f);
    for (name, copy) in [("vuro_memory_copy", true), ("vuro_memory_fill", false)] {
        let mut f = Func::new(name, &[I32; 3], &[]);
        f.get(0);
        f.int(HEAP_BASE);
        f.op(0x49);
        f.trap_if();
        f.get(0);
        f.get(1);
        f.get(2);
        if copy {
            f.raw(&[0xfc, 10, 0, 0]);
        } else {
            f.raw(&[0xfc, 11, 0]);
        }
        m.add(f);
    }
    m.add(compact(simd));
}

// Non-zero u32 flags select 32-bit records. Drain each group's bits least
// significant first. Reading before storing also permits src == dst.
fn compact(simd: bool) -> Func {
    let mut f = Func::new("vuro_compact", &[I32; 4], &[I32]);
    let i = f.local(I32);
    let out = f.local(I32);
    let bits = f.local(I32);
    let row = f.local(I32);
    let size = f.byte_count(3);
    for ptr in 0..3 {
        f.range(ptr, size);
    }
    for ptr in 0..2 {
        // Reject partially overlapping writes (exact in-place compaction is safe).
        f.get(2);
        f.get(ptr);
        f.op(0x4b);
        f.get(2);
        f.get(ptr);
        f.get(size);
        f.op(0x6a);
        f.op(0x49);
        f.op(0x71);
        f.trap_if();
    }
    if simd {
        f.block();
        f.start_loop();
        f.get(3);
        f.get(i);
        f.op(0x6b);
        f.int(4);
        f.op(0x49);
        f.br_if(1);
        f.addr(0, i);
        f.simd(0);
        f.raw(&[2, 0]);
        f.int(0);
        f.simd(0x11);
        f.simd(0x38);
        f.simd(0xa4);
        f.set(bits);
        f.block();
        f.start_loop();
        f.get(bits);
        f.op(0x45);
        f.br_if(1);
        f.get(i);
        f.get(bits);
        f.op(0x68);
        f.op(0x6a);
        f.set(row);
        copy_word(&mut f, row, out);
        f.get(bits);
        f.get(bits);
        f.int(1);
        f.op(0x6b);
        f.op(0x71);
        f.set(bits);
        f.br(0);
        f.end();
        f.end();
        f.inc(i, 4);
        f.br(0);
        f.end();
        f.end();
    }
    f.block();
    f.start_loop();
    f.get(i);
    f.get(3);
    f.op(0x4f);
    f.br_if(1);
    f.addr(0, i);
    f.mem(0x28, 0);
    f.when();
    copy_word(&mut f, i, out);
    f.end();
    f.inc(i, 1);
    f.br(0);
    f.end();
    f.end();
    f.get(out);
    f
}
fn copy_word(f: &mut Func, row: usize, out: usize) {
    f.addr(2, out);
    f.addr(1, row);
    f.mem(0x28, 0);
    f.mem(0x36, 0);
    f.inc(out, 1);
}
