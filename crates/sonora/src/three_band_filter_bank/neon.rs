//! NEON kernels of the three-band filter bank.
//!
//! Vendored copy: added. Each output sample takes the operations of the scalar code in its
//! order: `mul_add` is one fused multiply-add (`vfmaq_f32`, as the scalar `fmadd`),
//! `a + b * c` a multiply and an add, so the output is bit-identical to it.

use std::arch::aarch64::*;

use super::{
    FILTER_SIZE, FULL_BAND_SIZE, NEON, NUM_BANDS, SPLIT_BAND_SIZE, STRIDE, ThreeBandFilterBank,
};

/// [`ThreeBandFilterBank::analysis`] built for NEON
///
/// # Safety
/// Requires NEON (always there on aarch64).
#[target_feature(enable = "neon")]
pub(super) unsafe fn analysis(
    bank: &mut ThreeBandFilterBank,
    input: &[f32; FULL_BAND_SIZE],
    output: &mut [[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
) {
    // SAFETY: the caller guarantees NEON.
    unsafe { bank.analysis_with::<NEON>(input, output) }
}

/// [`ThreeBandFilterBank::synthesis`] built for NEON
///
/// # Safety
/// Requires NEON (always there on aarch64).
#[target_feature(enable = "neon")]
pub(super) unsafe fn synthesis(
    bank: &mut ThreeBandFilterBank,
    input: &[[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
    output: &mut [f32; FULL_BAND_SIZE],
) {
    // SAFETY: the caller guarantees NEON.
    unsafe { bank.synthesis_with::<NEON>(input, output) }
}

/// Part 3 of `filter_core`, the samples whose four taps are all in `input`, 4 at a time:
/// `f0 * x[k] + (f1 * x[k - 4] + (f2 * x[k - 8] + f3 * x[k - 12]))`, each `+` fused.
///
/// # Safety
/// Requires NEON.
#[target_feature(enable = "neon")]
#[inline]
pub(super) unsafe fn filter_core_part_3(
    filter: &[f32; FILTER_SIZE],
    input: &[f32; SPLIT_BAND_SIZE],
    in_shift: usize,
    output: &mut [f32; SPLIT_BAND_SIZE],
) {
    const FIRST: usize = FILTER_SIZE * STRIDE;
    const _: () = assert!((SPLIT_BAND_SIZE - FIRST).is_multiple_of(4));

    let f0 = vdupq_n_f32(filter[0]);
    let f1 = vdupq_n_f32(filter[1]);
    let f2 = vdupq_n_f32(filter[2]);
    let f3 = vdupq_n_f32(filter[3]);

    for k in (FIRST..SPLIT_BAND_SIZE).step_by(4) {
        // The 4 samples of each tap, the oldest first: `taps[..4]` for the fourth
        let base = k - in_shift;
        let taps = &input[base - 3 * STRIDE..base + 4];
        let out = &mut output[k..k + 4];

        // SAFETY: each load reads 4 floats inside `taps`, the store writes the 4 of `out`.
        unsafe {
            let x3 = vld1q_f32(taps.as_ptr());
            let x2 = vld1q_f32(taps.as_ptr().add(STRIDE));
            let x1 = vld1q_f32(taps.as_ptr().add(2 * STRIDE));
            let x0 = vld1q_f32(taps.as_ptr().add(3 * STRIDE));

            let sum = vmulq_f32(f3, x3);
            let sum = vfmaq_f32(sum, f2, x2);
            let sum = vfmaq_f32(sum, f1, x1);
            let sum = vfmaq_f32(sum, f0, x0);
            vst1q_f32(out.as_mut_ptr(), sum);
        }
    }
}

/// `acc[n] += scale * x[n]`, 4 at a time, the product rounded before the sum
///
/// # Safety
/// Requires NEON.
#[target_feature(enable = "neon")]
#[inline]
pub(super) unsafe fn scaled_accumulate(
    acc: &mut [f32; SPLIT_BAND_SIZE],
    scale: f32,
    x: &[f32; SPLIT_BAND_SIZE],
) {
    const _: () = assert!(SPLIT_BAND_SIZE.is_multiple_of(4));

    let scale = vdupq_n_f32(scale);

    for (acc, x) in acc.chunks_exact_mut(4).zip(x.chunks_exact(4)) {
        // SAFETY: both chunks hold 4 floats.
        unsafe {
            let product = vmulq_f32(scale, vld1q_f32(x.as_ptr()));
            let sum = vaddq_f32(vld1q_f32(acc.as_ptr()), product);
            vst1q_f32(acc.as_mut_ptr(), sum);
        }
    }
}
