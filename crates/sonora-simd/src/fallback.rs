//! Scalar fallback implementations of SIMD operations.

use crate::Biquad;

pub(crate) fn dot_product(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

pub(crate) fn dual_dot_product(input: &[f32], k1: &[f32], k2: &[f32]) -> (f32, f32) {
    let mut sum1 = 0.0f32;
    let mut sum2 = 0.0f32;
    for i in 0..input.len() {
        sum1 += input[i] * k1[i];
        sum2 += input[i] * k2[i];
    }
    (sum1, sum2)
}

/// Sinc resampler convolution: dual dot product with interpolation in f64.
///
/// Matches C++ `Convolve_C` which interpolates in `double` precision.
pub(crate) fn convolve_sinc(
    input: &[f32],
    k1: &[f32],
    k2: &[f32],
    kernel_interpolation_factor: f64,
) -> f32 {
    let mut sum1 = 0.0f32;
    let mut sum2 = 0.0f32;
    for i in 0..input.len() {
        sum1 += input[i] * k1[i];
        sum2 += input[i] * k2[i];
    }
    // Interpolate in f64 matching C++ Convolve_C:
    //   static_cast<float>((1.0 - kernel_interpolation_factor) * sum1 +
    //                       kernel_interpolation_factor * sum2);
    ((1.0 - kernel_interpolation_factor) * sum1 as f64 + kernel_interpolation_factor * sum2 as f64)
        as f32
}

pub(crate) fn multiply_accumulate(acc: &mut [f32], a: &[f32], b: &[f32]) {
    for i in 0..acc.len() {
        acc[i] += a[i] * b[i];
    }
}

pub(crate) fn sum(x: &[f32]) -> f32 {
    x.iter().sum()
}

pub(crate) fn elementwise_sqrt(x: &mut [f32]) {
    for v in x.iter_mut() {
        *v = v.sqrt();
    }
}

pub(crate) fn elementwise_multiply(x: &[f32], y: &[f32], z: &mut [f32]) {
    for i in 0..z.len() {
        z[i] = x[i] * y[i];
    }
}

pub(crate) fn elementwise_accumulate(x: &[f32], z: &mut [f32]) {
    for i in 0..z.len() {
        z[i] += x[i];
    }
}

pub(crate) fn power_spectrum(re: &[f32], im: &[f32], out: &mut [f32]) {
    for i in 0..out.len() {
        out[i] = re[i] * re[i] + im[i] * im[i];
    }
}

pub(crate) fn elementwise_min(a: &[f32], b: &[f32], out: &mut [f32]) {
    for i in 0..out.len() {
        out[i] = a[i].min(b[i]);
    }
}

pub(crate) fn elementwise_max(a: &[f32], b: &[f32], out: &mut [f32]) {
    for i in 0..out.len() {
        out[i] = a[i].max(b[i]);
    }
}

pub(crate) fn complex_multiply_accumulate(
    x_re: &[f32],
    x_im: &[f32],
    h_re: &[f32],
    h_im: &[f32],
    acc_re: &mut [f32],
    acc_im: &mut [f32],
) {
    for i in 0..acc_re.len() {
        // (x_re + j*x_im) * (h_re + j*h_im) =
        //   (x_re*h_re - x_im*h_im) + j*(x_re*h_im + x_im*h_re)
        // Note: AEC3 uses conjugate multiply convention (+ for real, - for imag):
        //   real = x_re*h_re + x_im*h_im
        //   imag = x_re*h_im - x_im*h_re
        acc_re[i] += x_re[i] * h_re[i] + x_im[i] * h_im[i];
        acc_im[i] += x_re[i] * h_im[i] - x_im[i] * h_re[i];
    }
}

pub(crate) fn complex_multiply_accumulate_standard(
    x_re: &[f32],
    x_im: &[f32],
    h_re: &[f32],
    h_im: &[f32],
    acc_re: &mut [f32],
    acc_im: &mut [f32],
) {
    for i in 0..acc_re.len() {
        // Standard complex multiply: (x_re + j*x_im) * (h_re + j*h_im)
        //   real = x_re*h_re - x_im*h_im
        //   imag = x_re*h_im + x_im*h_re
        acc_re[i] += x_re[i] * h_re[i] - x_im[i] * h_im[i];
        acc_im[i] += x_re[i] * h_im[i] + x_im[i] * h_re[i];
    }
}

/// One sample through one section, with the operations of C++ `CascadedBiQuadFilter`
#[inline(always)]
fn biquad_step(section: &mut Biquad, input: f32) -> f32 {
    let [b0, b1, b2] = section.b;
    let [a1, a2] = section.a;
    let [x1, x2] = section.x;
    let [y1, y2] = section.y;
    let output = b0.mul_add(
        input,
        b1.mul_add(x1, b2.mul_add(x2, (-a1).mul_add(y1, -a2 * y2))),
    );
    section.x = [input, x1];
    section.y = [output, y1];
    output
}

/// Vendored copy: the sections of `CascadedBiQuadFilter`. Inlined into the `avx2` and `neon`
/// kernels, built there with their instructions.
#[inline(always)]
pub(crate) fn biquad_cascade(sections: &mut [Biquad], y: &mut [f32]) {
    match sections.len() {
        0 => {}
        1 => biquad_cascade_interleaved::<1>(sections, y),
        2 => biquad_cascade_interleaved::<2>(sections, y),
        3 => biquad_cascade_interleaved::<3>(sections, y),
        4 => biquad_cascade_interleaved::<4>(sections, y),
        _ => {
            for section in sections {
                for sample in y.iter_mut() {
                    *sample = biquad_step(section, *sample);
                }
            }
        }
    }
}

/// `N` sections sample by sample, their state in registers. The same operations as one
/// section after the other: each section sees the same inputs in the same order.
#[inline(always)]
fn biquad_cascade_interleaved<const N: usize>(sections: &mut [Biquad], y: &mut [f32]) {
    let mut local: [Biquad; N] = sections.try_into().expect("N sections");
    for sample in y.iter_mut() {
        let mut value = *sample;
        for section in &mut local {
            value = biquad_step(section, value);
        }
        *sample = value;
    }
    sections.copy_from_slice(&local);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dot_product_empty() {
        assert_eq!(dot_product(&[], &[]), 0.0);
    }

    #[test]
    fn test_dot_product_single() {
        assert_eq!(dot_product(&[3.0], &[4.0]), 12.0);
    }

    #[test]
    fn test_sum_empty() {
        assert_eq!(sum(&[]), 0.0);
    }
}
