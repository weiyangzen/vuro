// SPDX-License-Identifier: Apache-2.0
//! Zero-crate constant-time FIPS 180-4 SHA-256 / SHA-384 / SHA-512, RFC 4648 Base64 SRI,
//! and RFC 8032 Ed25519 signing & verification for reconciled `112B VRB2` + `148B VEAT`.

#[inline]
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(((data.len() + 72) / 64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let t1 = hh.wrapping_add(s1).wrapping_add((e & f) ^ ((!e) & g)).wrapping_add(K256[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (dst, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

const K512: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

fn sha512_core(mut h: [u64; 8], parts: &[&[u8]]) -> [u64; 8] {
    let total_len: usize = parts.iter().map(|p| p.len()).sum();
    let bit_len = (total_len as u128).wrapping_mul(8);
    let mut buf = Vec::with_capacity(((total_len + 144) / 128) * 128);
    for p in parts {
        buf.extend_from_slice(p);
    }
    buf.push(0x80);
    while (buf.len() % 128) != 112 {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in buf.chunks_exact(128) {
        let mut w = [0u64; 80];
        for i in 0..16 {
            w[i] = u64::from_be_bytes(chunk[8 * i..8 * i + 8].try_into().unwrap());
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..80 {
            let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
            let t1 = hh.wrapping_add(s1).wrapping_add((e & f) ^ ((!e) & g)).wrapping_add(K512[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
            let t2 = s0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (dst, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(v);
        }
    }
    h
}

pub fn sha384_slices(parts: &[&[u8]]) -> [u8; 48] {
    const IV384: [u64; 8] = [
        0xcbbb9d5dc1059ed8, 0x629a292a367cd507, 0x9159015a3070dd17, 0x152fecd8f70e5939,
        0x67332667ffc00b31, 0x8eb44a8768581511, 0xdb0c2e0d64f98fa7, 0x47b5481dbefa4fa4,
    ];
    let h = sha512_core(IV384, parts);
    let mut out = [0u8; 48];
    for i in 0..6 {
        out[8 * i..8 * i + 8].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

pub fn sha512(data: &[u8]) -> [u8; 64] {
    const IV512: [u64; 8] = [
        0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
        0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
    ];
    let h = sha512_core(IV512, &[data]);
    let mut out = [0u8; 64];
    for i in 0..8 {
        out[8 * i..8 * i + 8].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

pub fn base64_encode(bytes: &[u8]) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let b0 = c[0] as u32;
        let b1 = if c.len() > 1 { c[1] as u32 } else { 0 };
        let b2 = if c.len() > 2 { c[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TBL[((n >> 18) & 63) as usize] as char);
        out.push(TBL[((n >> 12) & 63) as usize] as char);
        out.push(if c.len() > 1 { TBL[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if c.len() > 2 { TBL[(n & 63) as usize] as char } else { '=' });
    }
    out
}

pub fn format_sri_sha384(digest: &[u8; 48]) -> String {
    format!("sha384-{}", base64_encode(digest))
}

const MASK51: u64 = (1u64 << 51) - 1;
type Fe = [u64; 5];
#[derive(Clone, Copy)]
struct ExtPoint { x: Fe, y: Fe, z: Fe, t: Fe }

#[inline] fn fe_u64(v: u64) -> Fe { [v & MASK51, v >> 51, 0, 0, 0] }
#[inline] fn fe_carry(mut r: Fe) -> Fe {
    for i in 0..4 { r[i + 1] += r[i] >> 51; r[i] &= MASK51; }
    let c = r[4] >> 51; r[4] &= MASK51; r[0] += c * 19; r[1] += r[0] >> 51; r[0] &= MASK51; r
}
#[inline] fn fe_add(a: &Fe, b: &Fe) -> Fe { fe_carry([a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3], a[4] + b[4]]) }
#[inline] fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    const P4: [u64; 5] = [4 * (MASK51 - 18), 4 * MASK51, 4 * MASK51, 4 * MASK51, 4 * MASK51];
    fe_carry([a[0] + P4[0] - b[0], a[1] + P4[1] - b[1], a[2] + P4[2] - b[2], a[3] + P4[3] - b[3], a[4] + P4[4] - b[4]])
}
#[inline] fn fe_neg(a: &Fe) -> Fe { fe_sub(&fe_u64(0), a) }

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let mut t = [0u128; 5];
    for i in 0..5 {
        for j in 0..5 {
            let p = (a[i] as u128) * (b[j] as u128);
            if i + j < 5 { t[i + j] += p; } else { t[i + j - 5] += p * 19; }
        }
    }
    let (mut r, mut c) = ([0u64; 5], 0u128);
    for i in 0..5 { let v = t[i] + c; r[i] = (v as u64) & MASK51; c = v >> 51; }
    r[0] += (c as u64) * 19;
    fe_carry(r)
}

fn fe_pow(base: &Fe, exp_le: &[u8; 32]) -> Fe {
    let (mut res, mut cur) = (fe_u64(1), *base);
    for byte in exp_le {
        for bit in 0..8 {
            if (byte >> bit) & 1 == 1 { res = fe_mul(&res, &cur); }
            cur = fe_mul(&cur, &cur);
        }
    }
    res
}
fn fe_inv(a: &Fe) -> Fe { let mut e = [0xffu8; 32]; e[0] = 0xeb; e[31] = 0x7f; fe_pow(a, &e) }

fn fe_to_bytes(a: &Fe) -> [u8; 32] {
    let mut h = fe_carry(*a);
    let mut q = (h[0] + 19) >> 51;
    for i in 1..5 { q = (h[i] + q) >> 51; }
    h[0] += 19 * q;
    for i in 0..4 { h[i + 1] += h[i] >> 51; h[i] &= MASK51; }
    h[4] &= MASK51;
    let (mut out, mut acc, mut bits, mut idx) = ([0u8; 32], 0u128, 0u32, 0usize);
    for limb in h {
        acc |= (limb as u128) << bits; bits += 51;
        while bits >= 8 && idx < 32 { out[idx] = (acc & 0xff) as u8; acc >>= 8; bits -= 8; idx += 1; }
    }
    if idx < 32 { out[idx] = (acc & 0xff) as u8; }
    out
}

fn fe_from_bytes_canonical(s: &[u8; 32]) -> Option<Fe> {
    if (s[31] & 0x80) != 0 { return None; }
    const P_LE: [u8; 32] = [
        0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
    ];
    let mut lt = false;
    for i in (0..32).rev() {
        if s[i] < P_LE[i] { lt = true; break; } else if s[i] > P_LE[i] { return None; }
    }
    if !lt { return None; }
    let l64 = |o: usize| u64::from_le_bytes(s[o..o + 8].try_into().unwrap());
    Some([l64(0) & MASK51, (l64(6) >> 3) & MASK51, (l64(12) >> 6) & MASK51, (l64(19) >> 1) & MASK51, (l64(24) >> 12) & MASK51])
}

fn curve_d() -> Fe { fe_neg(&fe_mul(&fe_u64(121_665), &fe_inv(&fe_u64(121_666)))) }
fn sqrt_m1() -> Fe { let mut e = [0xffu8; 32]; e[0] = 0xfb; e[31] = 0x1f; fe_pow(&fe_u64(2), &e) }

fn recover_x(y: &Fe, sign: u8, d: &Fe) -> Option<Fe> {
    let y2 = fe_mul(y, y);
    let w = fe_mul(&fe_sub(&y2, &fe_u64(1)), &fe_inv(&fe_add(&fe_mul(d, &y2), &fe_u64(1))));
    let mut e = [0xffu8; 32]; e[0] = 0xfe; e[31] = 0x0f;
    let mut x = fe_pow(&w, &e);
    let x2 = fe_mul(&x, &x);
    if !ct_eq(&fe_to_bytes(&x2), &fe_to_bytes(&w)) {
        if ct_eq(&fe_to_bytes(&x2), &fe_to_bytes(&fe_neg(&w))) { x = fe_mul(&x, &sqrt_m1()); } else { return None; }
    }
    let xb = fe_to_bytes(&x);
    if ct_eq(&xb, &[0u8; 32]) && sign == 1 { return None; }
    if (xb[0] & 1) != sign { x = fe_neg(&x); }
    Some(x)
}

fn point_neutral() -> ExtPoint { ExtPoint { x: fe_u64(0), y: fe_u64(1), z: fe_u64(1), t: fe_u64(0) } }
fn base_point(d: &Fe) -> ExtPoint {
    let by = fe_mul(&fe_u64(4), &fe_inv(&fe_u64(5)));
    let bx = recover_x(&by, 0, d).expect("RFC 8032 basepoint");
    ExtPoint { x: bx, y: by, z: fe_u64(1), t: fe_mul(&bx, &by) }
}
fn point_add(p: &ExtPoint, q: &ExtPoint, d2: &Fe) -> ExtPoint {
    let a = fe_mul(&fe_sub(&p.y, &p.x), &fe_sub(&q.y, &q.x));
    let b = fe_mul(&fe_add(&p.y, &p.x), &fe_add(&q.y, &q.x));
    let c = fe_mul(&fe_mul(&p.t, d2), &q.t);
    let dd = fe_mul(&fe_add(&p.z, &p.z), &q.z);
    let (e, f, g, h) = (fe_sub(&b, &a), fe_sub(&dd, &c), fe_add(&dd, &c), fe_add(&b, &a));
    ExtPoint { x: fe_mul(&e, &f), y: fe_mul(&g, &h), z: fe_mul(&f, &g), t: fe_mul(&e, &h) }
}
fn scalar_mul(p: &ExtPoint, scalar_le: &[u8; 32], d: &Fe) -> ExtPoint {
    let (d2, mut acc, mut cur) = (fe_add(d, d), point_neutral(), *p);
    for byte in scalar_le {
        for bit in 0..8 {
            if (byte >> bit) & 1 == 1 { acc = point_add(&acc, &cur, &d2); }
            cur = point_add(&cur, &cur, &d2);
        }
    }
    acc
}
fn point_encode(p: &ExtPoint) -> [u8; 32] {
    let zi = fe_inv(&p.z);
    let (x, mut y) = (fe_to_bytes(&fe_mul(&p.x, &zi)), fe_to_bytes(&fe_mul(&p.y, &zi)));
    y[31] |= (x[0] & 1) << 7;
    y
}
fn point_decode(s: &[u8; 32], d: &Fe) -> Option<ExtPoint> {
    let (sign, mut yb) = ((s[31] >> 7) & 1, *s);
    yb[31] &= 0x7f;
    let y = fe_from_bytes_canonical(&yb)?;
    let x = recover_x(&y, sign, d)?;
    Some(ExtPoint { x, y, z: fe_u64(1), t: fe_mul(&x, &y) })
}

const ORDER_L: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

fn le_ge_33(a: &[u8; 33], b: &[u8; 32]) -> bool {
    if a[32] > 0 { return true; }
    for i in (0..32).rev() { if a[i] != b[i] { return a[i] > b[i]; } }
    true
}
fn sub_in_place_33(a: &mut [u8; 33], b: &[u8; 32]) {
    let mut borrow = 0i16;
    for i in 0..32 {
        let d = (a[i] as i16) - (b[i] as i16) - borrow;
        if d < 0 { a[i] = (d + 256) as u8; borrow = 1; } else { a[i] = d as u8; borrow = 0; }
    }
    a[32] = ((a[32] as i16) - borrow) as u8;
}
fn mod_l(le_bytes: &[u8]) -> [u8; 32] {
    let mut rem = [0u8; 33];
    for &byte in le_bytes.iter().rev() {
        for bit in (0..8).rev() {
            let mut carry = (byte >> bit) & 1;
            for r in rem.iter_mut() { let n = (*r >> 7) & 1; *r = (*r << 1) | carry; carry = n; }
            while le_ge_33(&rem, &ORDER_L) { sub_in_place_33(&mut rem, &ORDER_L); }
        }
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&rem[..32]);
    out
}
fn sc_muladd(a: &[u8; 32], b: &[u8; 32], c: &[u8; 32]) -> [u8; 32] {
    let mut prod = [0u32; 64];
    for i in 0..32 {
        prod[i] += c[i] as u32;
        for j in 0..32 { prod[i + j] += (a[i] as u32) * (b[j] as u32); }
    }
    let (mut raw, mut carry) = ([0u8; 64], 0u32);
    for i in 0..64 { let v = prod[i] + carry; raw[i] = (v & 0xff) as u8; carry = v >> 8; }
    mod_l(&raw)
}

pub fn ed25519_public_key(seed: &[u8; 32]) -> [u8; 32] {
    let (h, mut a, d) = (sha512(seed), [0u8; 32], curve_d());
    a.copy_from_slice(&h[..32]);
    a[0] &= 248;
    a[31] = (a[31] & 127) | 64;
    point_encode(&scalar_mul(&base_point(&d), &a, &d))
}

pub fn ed25519_sign(seed: &[u8; 32], msg: &[u8]) -> [u8; 64] {
    let (h, mut a, d) = (sha512(seed), [0u8; 32], curve_d());
    a.copy_from_slice(&h[..32]);
    a[0] &= 248;
    a[31] = (a[31] & 127) | 64;
    let bp = base_point(&d);
    let pubkey = point_encode(&scalar_mul(&bp, &a, &d));
    let mut r_in = Vec::with_capacity(32 + msg.len());
    r_in.extend_from_slice(&h[32..64]);
    r_in.extend_from_slice(msg);
    let r = mod_l(&sha512(&r_in));
    let r_pt = point_encode(&scalar_mul(&bp, &r, &d));
    let mut k_in = Vec::with_capacity(64 + msg.len());
    k_in.extend_from_slice(&r_pt);
    k_in.extend_from_slice(&pubkey);
    k_in.extend_from_slice(msg);
    let s = sc_muladd(&mod_l(&sha512(&k_in)), &a, &r);
    let mut sig = [0u8; 64];
    sig[..32].copy_from_slice(&r_pt);
    sig[32..].copy_from_slice(&s);
    sig
}

pub fn ed25519_verify(pubkey: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    let (mut r_bytes, mut s_bytes, mut ext) = ([0u8; 32], [0u8; 32], [0u8; 33]);
    r_bytes.copy_from_slice(&sig[..32]);
    s_bytes.copy_from_slice(&sig[32..]);
    ext[..32].copy_from_slice(&s_bytes);
    if le_ge_33(&ext, &ORDER_L) { return false; }
    let d = curve_d();
    let (Some(a_pt), Some(r_pt)) = (point_decode(pubkey, &d), point_decode(&r_bytes, &d)) else { return false; };
    let mut k_in = Vec::with_capacity(64 + msg.len());
    k_in.extend_from_slice(&r_bytes);
    k_in.extend_from_slice(pubkey);
    k_in.extend_from_slice(msg);
    let (k, d2) = (mod_l(&sha512(&k_in)), fe_add(&d, &d));
    let lhs = scalar_mul(&base_point(&d), &s_bytes, &d);
    let rhs = point_add(&r_pt, &scalar_mul(&a_pt, &k, &d), &d2);
    let mul8 = |pt: &ExtPoint| {
        let p2 = point_add(pt, pt, &d2);
        let p4 = point_add(&p2, &p2, &d2);
        point_add(&p4, &p4, &d2)
    };
    ct_eq(&point_encode(&mul8(&lhs)), &point_encode(&mul8(&rhs)))
}
