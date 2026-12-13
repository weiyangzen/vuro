// SPDX-License-Identifier: Apache-2.0
//! Fair stripped `#![no_std]` `wasm32-unknown-unknown` peer implementing the exact same
//! 10,000-entity SoA particle integration and IEEE 802.3 CRC32 as `particles_10k.vuro`.
#![no_std]

use core::cell::UnsafeCell;
use core::panic::PanicInfo;

const MAX_PARTICLES: usize = 10_000;

struct SoaParticles {
    pos_x: [f32; MAX_PARTICLES],
    pos_y: [f32; MAX_PARTICLES],
    pos_z: [f32; MAX_PARTICLES],
    vel_x: [f32; MAX_PARTICLES],
    vel_y: [f32; MAX_PARTICLES],
    vel_z: [f32; MAX_PARTICLES],
    mass: [f32; MAX_PARTICLES],
}

struct SyncSoa(UnsafeCell<SoaParticles>);
// SAFETY: wasm32-unknown-unknown executes single-threaded without shared-memory atomics.
unsafe impl Sync for SyncSoa {}

static STATE: SyncSoa = SyncSoa(UnsafeCell::new(SoaParticles {
    pos_x: [0.0; MAX_PARTICLES],
    pos_y: [0.0; MAX_PARTICLES],
    pos_z: [0.0; MAX_PARTICLES],
    vel_x: [0.0; MAX_PARTICLES],
    vel_y: [0.0; MAX_PARTICLES],
    vel_z: [0.0; MAX_PARTICLES],
    mass: [0.0; MAX_PARTICLES],
}));

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    #[cfg(target_arch = "wasm32")]
    {
        core::arch::wasm32::unreachable()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        loop {}
    }
}

#[inline(always)]
fn crc32_byte(crc: u32, b: u32) -> u32 {
    let mut c = crc ^ (b & 0xFF);
    let mut bit = 0u32;
    while bit < 8 {
        if (c & 1) != 0 {
            c = (c >> 1) ^ 0xEDB8_8320;
        } else {
            c >>= 1;
        }
        bit += 1;
    }
    c
}

#[inline(always)]
fn crc32_u32(crc: u32, v: u32) -> u32 {
    let c0 = crc32_byte(crc, v & 0xFF);
    let c1 = crc32_byte(c0, (v >> 8) & 0xFF);
    let c2 = crc32_byte(c1, (v >> 16) & 0xFF);
    crc32_byte(c2, (v >> 24) & 0xFF)
}

#[no_mangle]
pub extern "C" fn init_particles(count: u32) -> u32 {
    let n = (count as usize).min(MAX_PARTICLES);
    // SAFETY: Single-threaded wasm32 guest owns `STATE`.
    let s = unsafe { &mut *STATE.0.get() };
    let mut seed: u32 = 0x9E37_79B9;
    let mut i = 0usize;
    while i < n {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let rx = (((seed >> 20) & 0x7FF) as i32) - 1024;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let ry = (((seed >> 20) & 0x7FF) as i32) - 1024;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let rz = (((seed >> 20) & 0x7FF) as i32) - 1024;
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let rm = ((seed >> 24) & 0xFF) + 64;

        let px = (rx as f32) * 0.000732421875f32;
        let py = (ry as f32) * 0.000732421875f32;
        let pz = (rz as f32) * 0.00048828125f32;
        s.pos_x[i] = px;
        s.pos_y[i] = py;
        s.pos_z[i] = pz;
        s.vel_x[i] = -py * 0.5f32;
        s.vel_y[i] = px * 0.5f32;
        s.vel_z[i] = -pz * 0.25f32;
        s.mass[i] = (rm as f32) * 0.015625f32;
        i += 1;
    }
    n as u32
}

#[no_mangle]
pub extern "C" fn integrate_particles(count: u32, dt: f32, drag: f32) {
    let n = (count as usize).min(MAX_PARTICLES);
    // SAFETY: Single-threaded wasm32 guest owns `STATE`.
    let s = unsafe { &mut *STATE.0.get() };
    let mut i = 0usize;
    while i < n {
        let px = s.pos_x[i];
        let py = s.pos_y[i];
        let pz = s.pos_z[i];
        let mut vx = s.vel_x[i] - py * 0.015625f32 - px * 0.0078125f32;
        let mut vy = s.vel_y[i] + px * 0.015625f32 - py * 0.0078125f32;
        let mut vz = s.vel_z[i] - pz * 0.0078125f32;
        vx -= vx * drag;
        vy -= vy * drag;
        vz -= vz * drag;
        let mut nx = px + vx * dt;
        let mut ny = py + vy * dt;
        let mut nz = pz + vz * dt;
        if nx > 1.0f32 {
            nx -= 2.0f32;
        }
        if nx < -1.0f32 {
            nx += 2.0f32;
        }
        if ny > 1.0f32 {
            ny -= 2.0f32;
        }
        if ny < -1.0f32 {
            ny += 2.0f32;
        }
        if nz > 1.0f32 {
            nz -= 2.0f32;
        }
        if nz < -1.0f32 {
            nz += 2.0f32;
        }
        s.pos_x[i] = nx;
        s.pos_y[i] = ny;
        s.pos_z[i] = nz;
        s.vel_x[i] = vx;
        s.vel_y[i] = vy;
        s.vel_z[i] = vz;
        i += 1;
    }
}

#[no_mangle]
pub extern "C" fn crc32_particles(count: u32) -> u32 {
    let n = (count as usize).min(MAX_PARTICLES);
    // SAFETY: Single-threaded wasm32 guest owns `STATE`.
    let s = unsafe { &*STATE.0.get() };
    let mut crc: u32 = 0xFFFF_FFFF;
    let mut i = 0usize;
    while i < n {
        let qx = ((s.pos_x[i] + 4.0f32) * 65536.0f32) as u32;
        let qy = ((s.pos_y[i] + 4.0f32) * 65536.0f32) as u32;
        let qz = ((s.pos_z[i] + 4.0f32) * 65536.0f32) as u32;
        let qvx = ((s.vel_x[i] + 8.0f32) * 65536.0f32) as u32;
        crc = crc32_u32(crc, qx);
        crc = crc32_u32(crc, qy);
        crc = crc32_u32(crc, qz);
        crc = crc32_u32(crc, qvx);
        i += 1;
    }
    crc ^ 0xFFFF_FFFF
}

#[no_mangle]
pub extern "C" fn step_and_crc32(count: u32, steps: u32) -> u32 {
    let mut s = 0u32;
    while s < steps {
        integrate_particles(count, 0.015625f32, 0.015625f32);
        s += 1;
    }
    crc32_particles(count)
}

#[no_mangle]
pub extern "C" fn run_bench_10k() -> u32 {
    init_particles(10_000);
    step_and_crc32(10_000, 64)
}

#[no_mangle]
pub extern "C" fn run_ref_smoke() -> u32 {
    init_particles(16);
    step_and_crc32(16, 4)
}

#[no_mangle]
pub extern "C" fn pos_x_ptr() -> *const f32 {
    // SAFETY: Returns immutable pointer into static `.bss` SoA column.
    unsafe { (*STATE.0.get()).pos_x.as_ptr() }
}

#[no_mangle]
pub extern "C" fn pos_y_ptr() -> *const f32 {
    unsafe { (*STATE.0.get()).pos_y.as_ptr() }
}

#[no_mangle]
pub extern "C" fn pos_z_ptr() -> *const f32 {
    unsafe { (*STATE.0.get()).pos_z.as_ptr() }
}

#[no_mangle]
pub extern "C" fn vel_x_ptr() -> *const f32 {
    unsafe { (*STATE.0.get()).vel_x.as_ptr() }
}
