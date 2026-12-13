// SPDX-License-Identifier: Apache-2.0
// Fair idiomatic hand-tuned Float32Array SoA JavaScript peer (Node.js v22, Bun 1.2, and Browser).
// Implements the exact same 10,000-entity Auto-SoA particle kernel and IEEE 802.3 CRC32 as
// `particles_10k.vuro` and `bench/rust_nostd_peer/src/lib.rs`.

const f32 = Math.fround;

const CRC32_TABLE = new Uint32Array(256);
for (let i = 0; i < 256; i++) {
  let c = i;
  for (let b = 0; b < 8; b++) {
    c = (c & 1) !== 0 ? ((c >>> 1) ^ 0xedb88320) >>> 0 : (c >>> 1);
  }
  CRC32_TABLE[i] = c >>> 0;
}

/** Standard IEEE 802.3 CRC32 over an arbitrary byte buffer. */
export function crc32Bytes(bytes) {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    c = (c >>> 8) ^ CRC32_TABLE[(c ^ bytes[i]) & 0xff];
  }
  return (c ^ 0xffffffff) >>> 0;
}

/** Bit-by-bit IEEE 802.3 CRC32 byte step (identical algorithm to particles_10k.vuro & rust_nostd_peer). */
function crc32Byte(crc, b) {
  let c = (crc ^ (b & 0xff)) >>> 0;
  for (let bit = 0; bit < 8; bit++) {
    c = (c & 1) !== 0 ? ((c >>> 1) ^ 0xedb88320) >>> 0 : (c >>> 1);
  }
  return c >>> 0;
}

/** Update running IEEE 802.3 CRC32 with 4 little-endian bytes of a u32 word. */
function crc32U32(c, v) {
  let c0 = crc32Byte(c, v & 0xff);
  let c1 = crc32Byte(c0, (v >>> 8) & 0xff);
  let c2 = crc32Byte(c1, (v >>> 16) & 0xff);
  return crc32Byte(c2, (v >>> 24) & 0xff);
}

export function createSoaParticles(count) {
  return {
    len: count,
    posX: new Float32Array(count),
    posY: new Float32Array(count),
    posZ: new Float32Array(count),
    velX: new Float32Array(count),
    velY: new Float32Array(count),
    velZ: new Float32Array(count),
    mass: new Float32Array(count),
  };
}

export function initParticlesInto(ps, count) {
  const posX = ps.posX;
  const posY = ps.posY;
  const posZ = ps.posZ;
  const velX = ps.velX;
  const velY = ps.velY;
  const velZ = ps.velZ;
  const mass = ps.mass;
  let seed = 0x9e3779b9 >>> 0;
  for (let i = 0; i < count; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const rx = ((seed >>> 20) & 0x7ff) - 1024;
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const ry = ((seed >>> 20) & 0x7ff) - 1024;
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const rz = ((seed >>> 20) & 0x7ff) - 1024;
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    const rm = ((seed >>> 24) & 0xff) + 64;

    const px = f32(f32(rx) * 0.000732421875);
    const py = f32(f32(ry) * 0.000732421875);
    const pz = f32(f32(rz) * 0.00048828125);
    posX[i] = px;
    posY[i] = py;
    posZ[i] = pz;
    velX[i] = f32(-py * 0.5);
    velY[i] = f32(px * 0.5);
    velZ[i] = f32(-pz * 0.25);
    mass[i] = f32(f32(rm) * 0.015625);
  }
  ps.len = count;
  return ps;
}

export function initParticles(count) {
  return initParticlesInto(createSoaParticles(count), count);
}

export function integrateParticles(ps, dt, drag) {
  const n = ps.len;
  const posX = ps.posX;
  const posY = ps.posY;
  const posZ = ps.posZ;
  const velX = ps.velX;
  const velY = ps.velY;
  const velZ = ps.velZ;
  const fdt = f32(dt);
  const fdrag = f32(drag);
  for (let i = 0; i < n; i++) {
    const px = posX[i];
    const py = posY[i];
    const pz = posZ[i];
    let vx = f32(f32(velX[i] - f32(py * 0.015625)) - f32(px * 0.0078125));
    let vy = f32(f32(velY[i] + f32(px * 0.015625)) - f32(py * 0.0078125));
    let vz = f32(velZ[i] - f32(pz * 0.0078125));
    vx = f32(vx - f32(vx * fdrag));
    vy = f32(vy - f32(vy * fdrag));
    vz = f32(vz - f32(vz * fdrag));
    let nx = f32(px + f32(vx * fdt));
    let ny = f32(py + f32(vy * fdt));
    let nz = f32(pz + f32(vz * fdt));
    if (nx > 1.0) nx = f32(nx - 2.0);
    if (nx < -1.0) nx = f32(nx + 2.0);
    if (ny > 1.0) ny = f32(ny - 2.0);
    if (ny < -1.0) ny = f32(ny + 2.0);
    if (nz > 1.0) nz = f32(nz - 2.0);
    if (nz < -1.0) nz = f32(nz + 2.0);
    posX[i] = nx;
    posY[i] = ny;
    posZ[i] = nz;
    velX[i] = vx;
    velY[i] = vy;
    velZ[i] = vz;
  }
}

export function crc32Particles(ps) {
  const n = ps.len;
  const posX = ps.posX;
  const posY = ps.posY;
  const posZ = ps.posZ;
  const velX = ps.velX;
  let crc = 0xffffffff;
  for (let i = 0; i < n; i++) {
    const qx = Math.trunc(f32(f32(posX[i] + 4.0) * 65536.0)) >>> 0;
    const qy = Math.trunc(f32(f32(posY[i] + 4.0) * 65536.0)) >>> 0;
    const qz = Math.trunc(f32(f32(posZ[i] + 4.0) * 65536.0)) >>> 0;
    const qvx = Math.trunc(f32(f32(velX[i] + 8.0) * 65536.0)) >>> 0;
    crc = crc32U32(crc, qx);
    crc = crc32U32(crc, qy);
    crc = crc32U32(crc, qz);
    crc = crc32U32(crc, qvx);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

/** Raw IEEE-754 little-endian byte CRC32 over all 4 primary Float32Array columns. */
export function rawFloatColumnsCrc32(posX, posY, posZ, velX) {
  let c = 0xffffffff;
  for (const col of [posX, posY, posZ, velX]) {
    const u8 = new Uint8Array(col.buffer, col.byteOffset, col.byteLength);
    for (let i = 0; i < u8.length; i++) {
      c = (c >>> 8) ^ CRC32_TABLE[(c ^ u8[i]) & 0xff];
    }
  }
  return (c ^ 0xffffffff) >>> 0;
}

export function stepAndCrc32(ps, steps) {
  for (let s = 0; s < steps; s++) {
    integrateParticles(ps, 0.015625, 0.015625);
  }
  return crc32Particles(ps);
}

const REUSABLE_10K = createSoaParticles(10000);

export function runBench10k() {
  initParticlesInto(REUSABLE_10K, 10000);
  return stepAndCrc32(REUSABLE_10K, 64);
}

export function runBench10kAndColumns() {
  initParticlesInto(REUSABLE_10K, 10000);
  const crc32 = stepAndCrc32(REUSABLE_10K, 64);
  const rawColsCrc32 = rawFloatColumnsCrc32(
    REUSABLE_10K.posX,
    REUSABLE_10K.posY,
    REUSABLE_10K.posZ,
    REUSABLE_10K.velX,
  );
  return { crc32, rawColsCrc32 };
}

export function runRefSmoke() {
  const ps = initParticles(16);
  return stepAndCrc32(ps, 4);
}
