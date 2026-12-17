//! AVX2+FMA kernels of the three-band filter bank.
//!
//! Vendored copy: added. Each output sample takes the operations of the scalar code in its
//! order: `mul_add` is one FMA, `a + b * c` a multiply and an add, so the output is
//! bit-identical to it.

#[cfg(target_arch = "x86")]
use std::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

use super::{
    AVX2, FILTER_SIZE, FULL_BAND_SIZE, NUM_BANDS, SPLIT_BAND_SIZE, STRIDE, ThreeBandFilterBank,
};

/// [`ThreeBandFilterBank::analysis`] built for AVX2 and FMA
///
/// # Safety
/// Requires AVX2 and FMA.
#[target_feature(enable = "avx2", enable = "fma")]
pub(super) unsafe fn analysis(
    bank: &mut ThreeBandFilterBank,
    input: &[f32; FULL_BAND_SIZE],
    output: &mut [[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
) {
    // SAFETY: the caller guarantees AVX2 and FMA.
    unsafe { bank.analysis_with::<AVX2>(input, output) }
}

/// [`ThreeBandFilterBank::synthesis`] built for AVX2 and FMA
///
/// # Safety
/// Requires AVX2 and FMA.
#[target_feature(enable = "avx2", enable = "fma")]
pub(super) unsafe fn synthesis(
    bank: &mut ThreeBandFilterBank,
    input: &[[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
    output: &mut [f32; FULL_BAND_SIZE],
) {
    // SAFETY: the caller guarantees AVX2 and FMA.
    unsafe { bank.synthesis_with::<AVX2>(input, output) }
}

/// Part 3 of `filter_core`, the samples whose four taps are all in `input`, 8 at a time:
/// `f0 * x[k] + (f1 * x[k - 4] + (f2 * x[k - 8] + f3 * x[k - 12]))`, each `+` fused.
///
/// # Safety
/// Requires AVX2 and FMA.
#[target_feature(enable = "avx2", enable = "fma")]
#[inline]
pub(super) unsafe fn filter_core_part_3(
    filter: &[f32; FILTER_SIZE],
    input: &[f32; SPLIT_BAND_SIZE],
    in_shift: usize,
    output: &mut [f32; SPLIT_BAND_SIZE],
) {
    const FIRST: usize = FILTER_SIZE * STRIDE;
    const _: () = assert!((SPLIT_BAND_SIZE - FIRST).is_multiple_of(8));

    let f0 = _mm256_set1_ps(filter[0]);
    let f1 = _mm256_set1_ps(filter[1]);
    let f2 = _mm256_set1_ps(filter[2]);
    let f3 = _mm256_set1_ps(filter[3]);

    for k in (FIRST..SPLIT_BAND_SIZE).step_by(8) {
        // The 8 samples of each tap, the oldest first: `taps[..8]` for the fourth
        let base = k - in_shift;
        let taps = &input[base - 3 * STRIDE..base + 8];
        let out = &mut output[k..k + 8];

        // SAFETY: each load reads 8 floats inside `taps`, the store writes the 8 of `out`.
        unsafe {
            let x3 = _mm256_loadu_ps(taps.as_ptr());
            let x2 = _mm256_loadu_ps(taps.as_ptr().add(STRIDE));
            let x1 = _mm256_loadu_ps(taps.as_ptr().add(2 * STRIDE));
            let x0 = _mm256_loadu_ps(taps.as_ptr().add(3 * STRIDE));

            let sum = _mm256_mul_ps(f3, x3);
            let sum = _mm256_fmadd_ps(f2, x2, sum);
            let sum = _mm256_fmadd_ps(f1, x1, sum);
            let sum = _mm256_fmadd_ps(f0, x0, sum);
            _mm256_storeu_ps(out.as_mut_ptr(), sum);
        }
    }
}

/// `acc[n] += scale * x[n]`, 8 at a time, the product rounded before the sum
///
/// # Safety
/// Requires AVX2 and FMA.
#[target_feature(enable = "avx2", enable = "fma")]
#[inline]
pub(super) unsafe fn scaled_accumulate(
    acc: &mut [f32; SPLIT_BAND_SIZE],
    scale: f32,
    x: &[f32; SPLIT_BAND_SIZE],
) {
    const _: () = assert!(SPLIT_BAND_SIZE.is_multiple_of(8));

    let scale = _mm256_set1_ps(scale);

    for (acc, x) in acc.chunks_exact_mut(8).zip(x.chunks_exact(8)) {
        // SAFETY: both chunks hold 8 floats.
        unsafe {
            let product = _mm256_mul_ps(scale, _mm256_loadu_ps(x.as_ptr()));
            let sum = _mm256_add_ps(_mm256_loadu_ps(acc.as_ptr()), product);
            _mm256_storeu_ps(acc.as_mut_ptr(), sum);
        }
    }
}
