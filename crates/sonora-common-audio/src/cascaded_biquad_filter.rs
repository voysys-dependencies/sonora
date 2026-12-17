//! Cascaded biquad (IIR) filter — direct form 1.
//!
//! Ported from `modules/audio_processing/utility/cascaded_biquad_filter.h/cc`.

use sonora_simd::{Biquad, SimdBackend};

/// Coefficients for a single second-order (biquad) IIR section.
///
/// Transfer function: `H(z) = (b[0] + b[1]*z^-1 + b[2]*z^-2) / (1 + a[0]*z^-1 + a[1]*z^-2)`
#[derive(Debug, Clone, Copy)]
pub struct BiQuadCoefficients {
    /// Feedforward (numerator) coefficients `[b0, b1, b2]`.
    pub b: [f32; 3],
    /// Feedback (denominator) coefficients `[a1, a2]` (the leading 1 is implicit).
    pub a: [f32; 2],
}

/// Cascaded biquad filter applying multiple second-order sections in series.
///
/// Vendored copy: the sections run in `sonora_simd`, with the same operations as before
/// (see [`SimdBackend::biquad_cascade`]), so the output is bit-identical.
#[derive(Debug)]
pub struct CascadedBiQuadFilter {
    biquads: Vec<Biquad>,
    backend: SimdBackend,
}

// Vendored copy: `Clone` with a `clone_from` that copies into the existing sections, so that
// the echo canceller can reset its block processor without allocating.
impl Clone for CascadedBiQuadFilter {
    fn clone(&self) -> Self {
        Self {
            biquads: self.biquads.clone(),
            backend: self.backend,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.biquads.clone_from(&source.biquads);
        self.backend = source.backend;
    }
}

impl CascadedBiQuadFilter {
    /// Creates a new cascaded filter from the given second-order sections.
    pub fn new(coefficients: &[BiQuadCoefficients]) -> Self {
        Self::with_backend(coefficients, sonora_simd::detect_backend())
    }

    /// With the kernels of `backend`, which must be one the CPU has, see
    /// [`sonora_simd::available_backends`]
    pub(crate) fn with_backend(coefficients: &[BiQuadCoefficients], backend: SimdBackend) -> Self {
        Self {
            biquads: coefficients
                .iter()
                .map(|c| Biquad {
                    b: c.b,
                    a: c.a,
                    ..Biquad::default()
                })
                .collect(),
            backend,
        }
    }

    /// Filters `x` into `y` (separate input/output).
    pub fn process(&mut self, x: &[f32], y: &mut [f32]) {
        // The first section reading `x` and writing `y` is the same as all of them in `y`
        y.copy_from_slice(x);
        self.process_in_place(y);
    }

    /// Filters `y` in-place through all stages.
    pub fn process_in_place(&mut self, y: &mut [f32]) {
        self.backend.biquad_cascade(&mut self.biquads, y);
    }

    /// Resets all filter states to zero.
    pub fn reset(&mut self) {
        for bq in &mut self.biquads {
            bq.x = [0.0; 2];
            bq.y = [0.0; 2];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lowpass_coefficients() -> BiQuadCoefficients {
        // Simple lowpass: b = [0.25, 0.5, 0.25], a = [0.1, 0.2]
        BiQuadCoefficients {
            b: [0.25, 0.5, 0.25],
            a: [0.1, 0.2],
        }
    }

    /// The loop of 0.2.0: one section after the other over the whole block
    fn reference(sections: &mut [([f32; 5], [f32; 4])], y: &mut [f32]) {
        for (c, state) in sections {
            let [b0, b1, b2, a0, a1] = *c;
            let [mut x0, mut x1, mut y0, mut y1] = *state;
            for v in y.iter_mut() {
                let tmp = *v;
                *v = b0.mul_add(
                    tmp,
                    b1.mul_add(x0, b2.mul_add(x1, (-a0).mul_add(y0, -a1 * y1))),
                );
                x1 = x0;
                x0 = tmp;
                y1 = y0;
                y0 = *v;
            }
            *state = [x0, x1, y0, y1];
        }
    }

    // Vendored copy: every backend against the loop of 0.2.0
    #[test]
    fn every_backend_gives_the_output_of_0_2_0_to_the_bit() {
        let coefficients: Vec<BiQuadCoefficients> = (0..6)
            .map(|i| {
                let i = i as f32;
                BiQuadCoefficients {
                    b: [0.9 - 0.05 * i, -1.8 + 0.07 * i, 0.9 - 0.03 * i],
                    a: [-1.9 + 0.1 * i, 0.91 - 0.08 * i],
                }
            })
            .collect();
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        };

        for sections in 0..=coefficients.len() {
            let blocks: Vec<Vec<f32>> = (0..20)
                .map(|block| {
                    (0..160)
                        .map(|_| noise() * [1e4, 1.0, 1e-38][block % 3])
                        .collect()
                })
                .collect();

            let mut state: Vec<([f32; 5], [f32; 4])> = coefficients[..sections]
                .iter()
                .map(|c| ([c.b[0], c.b[1], c.b[2], c.a[0], c.a[1]], [0.0; 4]))
                .collect();
            let mut expected = Vec::new();
            for block in &blocks {
                let mut y = block.clone();
                reference(&mut state, &mut y);
                expected.extend(y.iter().map(|v| v.to_bits()));
            }

            for backend in sonora_simd::available_backends() {
                let mut filter =
                    CascadedBiQuadFilter::with_backend(&coefficients[..sections], backend);
                let mut got = Vec::new();
                for (i, block) in blocks.iter().enumerate() {
                    let mut y = vec![0.0; block.len()];
                    if i % 2 == 0 {
                        filter.process(block, &mut y);
                    } else {
                        y.copy_from_slice(block);
                        filter.process_in_place(&mut y);
                    }
                    got.extend(y.iter().map(|v| v.to_bits()));
                }
                assert!(got == expected, "{} sections, {}", sections, backend.name());
            }
        }
    }

    #[test]
    fn empty_filter_is_passthrough() {
        let mut filter = CascadedBiQuadFilter::new(&[]);
        let input = [1.0, 2.0, 3.0, 4.0];
        let mut output = [0.0f32; 4];
        filter.process(&input, &mut output);
        assert_eq!(output, input);
    }

    #[test]
    fn single_stage_produces_output() {
        let mut filter = CascadedBiQuadFilter::new(&[lowpass_coefficients()]);
        let input = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut output = [0.0f32; 8];
        filter.process(&input, &mut output);
        // First output should be b[0] * 1.0 = 0.25
        assert!((output[0] - 0.25).abs() < 1e-6);
        // Subsequent outputs should be non-zero due to filter memory.
        assert!(output[1] != 0.0);
    }

    #[test]
    fn process_in_place_matches_process() {
        let coeffs = [lowpass_coefficients()];
        let mut filter1 = CascadedBiQuadFilter::new(&coeffs);
        let mut filter2 = CascadedBiQuadFilter::new(&coeffs);

        let input = [1.0, 0.5, -0.3, 0.7, -0.1, 0.4, 0.0, -0.5];
        let mut output1 = [0.0f32; 8];
        filter1.process(&input, &mut output1);

        let mut output2 = input;
        filter2.process_in_place(&mut output2);

        for (a, b) in output1.iter().zip(output2.iter()) {
            assert!((a - b).abs() < 1e-6, "{a} != {b}");
        }
    }

    #[test]
    fn reset_clears_state() {
        let coeffs = [lowpass_coefficients()];
        let mut filter = CascadedBiQuadFilter::new(&coeffs);

        let input = [1.0, 1.0, 1.0, 1.0];
        let mut output = [0.0f32; 4];
        filter.process(&input, &mut output);

        filter.reset();

        let mut output2 = [0.0f32; 4];
        filter.process(&input, &mut output2);

        // After reset, output should be the same as the first time.
        for (a, b) in output.iter().zip(output2.iter()) {
            assert!((a - b).abs() < 1e-6, "{a} != {b}");
        }
    }

    #[test]
    fn multi_stage_filter() {
        let coeffs = [lowpass_coefficients(), lowpass_coefficients()];
        let mut filter = CascadedBiQuadFilter::new(&coeffs);
        let input = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut output = [0.0f32; 8];
        filter.process(&input, &mut output);
        // Two stages should further smooth the impulse response.
        assert!(output[0].abs() < 0.25);
    }
}
