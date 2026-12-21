// SPDX-License-Identifier: Apache-2.0
//! Private Wasm helpers for the four non-native intrinsics. Range reduction
//! and polynomial evaluation use f64 intermediates, rounded only at the ABI.
use super::binary::*;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, LN_2, LOG2_E, PI, TAU};
use vuro_web_ir::Math;

pub fn helper(m: Math) -> Option<Func> {
    match m {
        Math::Sin | Math::Cos => Some(trig(m == Math::Cos)),
        Math::Exp => Some(exp()),
        Math::Atan2 => Some(atan2()),
        _ => None,
    }
}

fn horner(f: &mut Func, x: usize, coeff: &[f64]) {
    f.double(*coeff.last().unwrap());
    for &c in coeff.iter().rev().skip(1) {
        f.get(x);
        f.op(0xa2);
        f.double(c);
        f.op(0xa0);
    }
}

fn trig(cos: bool) -> Func {
    let mut f = Func::new("", &[F32], &[F32]);
    let x = f.local(F64);
    let r = f.local(F64);
    let sq = f.local(F64);
    f.get(0);
    f.op(0xbb);
    f.set(x);
    if !cos {
        f.get(0);
        f.float(0.);
        f.op(0x5b);
        f.when();
        f.get(0);
        f.op(0x0f);
        f.end();
    }
    // Split 1/(2*pi) into 24-bit limbs. Each product with an f32
    // significand is exact in f64, even when the integer part is enormous.
    for c in [
        0.15915489196777344,
        5.1124121824841495e-8,
        7.342738037334397e-17,
        8.135945344989493e-24,
        6.1778468600120854e-30,
        3.2976799360429236e-37,
        2.8971783207221377e-44,
        1.7634890219471794e-52,
        7.939289770954947e-59,
    ] {
        f.get(r);
        f.get(x);
        f.double(c);
        f.op(0xa2);
        f.tee(sq);
        f.get(sq);
        f.op(0x9e);
        f.op(0xa1);
        f.op(0xa0);
        f.tee(r);
        f.get(r);
        f.op(0x9e);
        f.op(0xa1);
        f.set(r);
    }
    if cos {
        f.double(0.25);
        f.get(r);
        f.op(0x99);
        f.op(0xa1);
        f.set(r);
    } else {
        f.get(r);
        f.op(0x99);
        f.double(0.25);
        f.op(0x64);
        f.when();
        f.double(0.5);
        f.get(r);
        f.op(0xa6);
        f.get(r);
        f.op(0xa1);
        f.set(r);
        f.end();
    }
    f.get(r);
    f.double(TAU);
    f.op(0xa2);
    f.tee(x);
    f.get(x);
    f.op(0xa2);
    f.set(sq);
    let mut coeff = vec![1.0];
    for i in 1..=9 {
        coeff.push(-coeff[i - 1] / ((2 * i) * (2 * i + 1)) as f64);
    }
    horner(&mut f, sq, &coeff);
    f.get(x);
    f.op(0xa2);
    f.op(0xb6);
    f
}

fn exp() -> Func {
    let mut f = Func::new("", &[F32], &[F32]);
    let n = f.local(F64);
    let r = f.local(F64);
    // Handle NaN and both infinities before the integer exponent conversion.
    f.get(0);
    f.get(0);
    f.op(0x5c);
    f.when();
    f.get(0);
    f.op(0x0f);
    f.end();
    for (op, limit, ans) in [(0x5e, 89., f32::INFINITY), (0x5d, -104., 0.)] {
        f.get(0);
        f.float(limit);
        f.op(op);
        f.when();
        f.float(ans);
        f.op(0x0f);
        f.end();
    }
    f.get(0);
    f.op(0xbb);
    f.double(LOG2_E);
    f.op(0xa2);
    f.op(0x9e);
    f.set(n);
    f.get(0);
    f.op(0xbb);
    f.get(n);
    f.double(LN_2);
    f.op(0xa2);
    f.op(0xa1);
    f.set(r);
    let mut coeff = vec![1.0];
    for i in 1..=12 {
        coeff.push(coeff[i - 1] / i as f64);
    }
    horner(&mut f, r, &coeff);
    // Synthesize 2^n from the biased f64 exponent.
    f.get(n);
    f.op(0xaa);
    f.int(1023);
    f.op(0x6a);
    f.op(0xad);
    f.raw(&[0x42, 52, 0x86, 0xbf, 0xa2, 0xb6]);
    f
}

fn atan2() -> Func {
    let mut f = Func::new("", &[F32, F32], &[F32]);
    let y = f.local(F64);
    let x = f.local(F64);
    let r = f.local(F64);
    let bias = f.local(F64);
    let sq = f.local(F64);
    for (arg, v) in [(0, y), (1, x)] {
        f.get(arg);
        f.op(0xbb);
        f.op(0x99);
        f.set(v);
    }
    // The 0/0 and infinity/infinity ratios need explicit limits.
    f.get(x);
    f.get(y);
    f.op(0xa5);
    f.double(0.);
    f.op(0x61);
    f.when();
    f.double(0.);
    f.set(r);
    f.op(0x05);
    f.get(x);
    f.get(y);
    f.op(0xa4);
    f.double(f64::INFINITY);
    f.op(0x61);
    f.when();
    f.double(1.);
    f.set(r);
    f.op(0x05);
    f.get(x);
    f.get(y);
    f.op(0xa4);
    f.get(x);
    f.get(y);
    f.op(0xa5);
    f.op(0xa3);
    f.set(r);
    f.end();
    f.end();
    f.get(r);
    f.double(0.41421356237309503);
    f.op(0x64);
    f.when();
    f.double(FRAC_PI_4);
    f.set(bias);
    f.get(r);
    f.double(1.);
    f.op(0xa1);
    f.get(r);
    f.double(1.);
    f.op(0xa0);
    f.op(0xa3);
    f.set(r);
    f.end();
    f.get(r);
    f.get(r);
    f.op(0xa2);
    f.set(sq);
    let coeff: Vec<_> = (0..=14)
        .map(|i| (if i % 2 == 0 { 1. } else { -1. }) / (2 * i + 1) as f64)
        .collect();
    horner(&mut f, sq, &coeff);
    f.get(r);
    f.op(0xa2);
    f.get(bias);
    f.op(0xa0);
    f.set(r);
    f.get(y);
    f.get(x);
    f.op(0x64);
    f.when();
    f.double(FRAC_PI_2);
    f.get(r);
    f.op(0xa1);
    f.set(r);
    f.end();
    f.get(1);
    f.op(0xbc);
    f.int(0);
    f.op(0x48);
    f.when();
    f.double(PI);
    f.get(r);
    f.op(0xa1);
    f.set(r);
    f.end();
    f.get(r);
    f.get(0);
    f.op(0xbb);
    f.op(0xa6);
    f.op(0xb6);
    f
}
