//! 3-band FIR filter bank with DCT modulation.
//!
//! Splits a 480-sample (48 kHz, 10 ms) frame into three 160-sample sub-bands
//! (0–8 kHz, 8–16 kHz, 16–24 kHz) and can merge them back.
//!
//! Ported from `modules/audio_processing/three_band_filter_bank.h/cc`.
//!
//! Vendored copy: the filter runs in AVX2+FMA (x86) or NEON (aarch64) where the CPU has it,
//! see `avx2.rs` and `neon.rs`. Every output sample is computed with the same operations in
//! the same order as the scalar code, so the output is bit-identical to it.

use sonora_simd::SimdBackend;

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod avx2;
#[cfg(target_arch = "aarch64")]
mod neon;

/// The kernels [`ThreeBandFilterBank::analysis_with`] and
/// [`ThreeBandFilterBank::synthesis_with`] are built with: a const generic, so that each
/// SIMD module's `#[target_feature]` wrapper gets its own copy compiled for its instructions.
const SCALAR: u8 = 0;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
const AVX2: u8 = 1;
#[cfg(target_arch = "aarch64")]
const NEON: u8 = 2;

const SQRT_3: f32 = 1.732_050_8;

const SPARSITY: usize = 4;
const STRIDE_LOG2: usize = 2;
const STRIDE: usize = 1 << STRIDE_LOG2;
const NUM_ZERO_FILTERS: usize = 2;
const FILTER_SIZE: usize = 4;
const MEMORY_SIZE: usize = FILTER_SIZE * STRIDE - 1; // 15

/// Number of frequency bands.
pub const NUM_BANDS: usize = 3;
/// Full-band frame size (480 samples = 48 kHz × 10 ms).
pub const FULL_BAND_SIZE: usize = 480;
/// Split-band frame size (160 samples per band).
pub const SPLIT_BAND_SIZE: usize = FULL_BAND_SIZE / NUM_BANDS;

const NUM_NON_ZERO_FILTERS: usize = SPARSITY * NUM_BANDS - NUM_ZERO_FILTERS; // 10
const SUB_SAMPLING: usize = NUM_BANDS;
const ZERO_FILTER_INDEX_1: usize = 3;
const ZERO_FILTER_INDEX_2: usize = 9;

#[rustfmt::skip]
const FILTER_COEFFS: [[f32; FILTER_SIZE]; NUM_NON_ZERO_FILTERS] = [
    [-0.00047749, -0.00496888, 0.16547118,  0.00425496],
    [-0.00173287, -0.01585778, 0.14989004,  0.00994113],
    [-0.00304815, -0.02536082, 0.12154542,  0.01157993],
    [-0.00346946, -0.02587886, 0.04760441,  0.00607594],
    [-0.00154717, -0.01136076, 0.01387458,  0.00186353],
    [ 0.00186353,  0.01387458,-0.01136076, -0.00154717],
    [ 0.00607594,  0.04760441,-0.02587886, -0.00346946],
    [ 0.00983212,  0.08543175,-0.02982767, -0.00383509],
    [ 0.00994113,  0.14989004,-0.01585778, -0.00173287],
    [ 0.00425496,  0.16547118,-0.00496888, -0.00047749],
];

#[rustfmt::skip]
const DCT_MODULATION: [[f32; NUM_BANDS]; NUM_NON_ZERO_FILTERS] = [
    [ 2.0,     2.0,    2.0],
    [ SQRT_3,  0.0,   -SQRT_3],
    [ 1.0,    -2.0,    1.0],
    [-1.0,     2.0,   -1.0],
    [-SQRT_3,  0.0,    SQRT_3],
    [-2.0,    -2.0,   -2.0],
    [-SQRT_3,  0.0,    SQRT_3],
    [-1.0,     2.0,   -1.0],
    [ 1.0,    -2.0,    1.0],
    [ SQRT_3,  0.0,   -SQRT_3],
];

/// Polyphase filter core: filters `input` through `filter` with shift `in_shift`,
/// using and updating `state`.
///
/// Direct port of C++ `FilterCore` in `three_band_filter_bank.cc`.
///
/// # Safety
/// The CPU has the instructions of kernel `K`.
#[inline(always)]
unsafe fn filter_core<const K: u8>(
    filter: &[f32; FILTER_SIZE],
    input: &[f32; SPLIT_BAND_SIZE],
    in_shift: usize,
    output: &mut [f32; SPLIT_BAND_SIZE],
    state: &mut [f32; MEMORY_SIZE],
) {
    debug_assert!(in_shift < STRIDE);

    // Zero-initialize output (matches C++ std::fill).
    output.fill(0.0);

    let f0 = filter[0];
    let f1 = filter[1];
    let f2 = filter[2];
    let f3 = filter[3];

    // Part 1: samples that depend entirely on state (0..in_shift, at most 3 iterations).
    #[allow(clippy::needless_range_loop, reason = "index used in arithmetic")]
    for k in 0..in_shift {
        let j = MEMORY_SIZE + k - in_shift;
        output[k] = f0.mul_add(
            state[j],
            f1.mul_add(
                state[j - STRIDE],
                f2.mul_add(state[j - 2 * STRIDE], f3 * state[j - 3 * STRIDE]),
            ),
        );
    }

    // Part 2: transition samples (partially from input, partially from state).
    // Matches C++ loop structure with loop_limit = min(kFilterSize, 1 + (shift >> kStrideLog2)).
    #[allow(clippy::needless_range_loop, reason = "index used in arithmetic")]
    for k in in_shift..(FILTER_SIZE * STRIDE) {
        let shift = k - in_shift;
        let loop_limit = (1 + (shift >> STRIDE_LOG2)).min(FILTER_SIZE);

        // Taps sourced from input.
        for i in 0..loop_limit {
            output[k] += input[shift - i * STRIDE] * filter[i];
        }

        // Taps sourced from state.
        let j_base = MEMORY_SIZE + shift - loop_limit * STRIDE;
        for i in loop_limit..FILTER_SIZE {
            output[k] += state[j_base - (i - loop_limit) * STRIDE] * filter[i];
        }
    }

    // Part 3: samples fully within input (hottest path — 144 of 160 iterations).
    // All 4 taps read from input at fixed offsets.
    match K {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        // SAFETY: the caller guarantees the CPU has AVX2 and FMA.
        AVX2 => unsafe { avx2::filter_core_part_3(filter, input, in_shift, output) },
        #[cfg(target_arch = "aarch64")]
        // SAFETY: the caller guarantees the CPU has NEON.
        NEON => unsafe { neon::filter_core_part_3(filter, input, in_shift, output) },
        _ =>
        {
            #[allow(clippy::needless_range_loop, reason = "index used in arithmetic")]
            for k in (FILTER_SIZE * STRIDE)..SPLIT_BAND_SIZE {
                let base = k - in_shift;
                output[k] = f0.mul_add(
                    input[base],
                    f1.mul_add(
                        input[base - STRIDE],
                        f2.mul_add(input[base - 2 * STRIDE], f3 * input[base - 3 * STRIDE]),
                    ),
                );
            }
        }
    }

    // Update state from end of input.
    state.copy_from_slice(&input[SPLIT_BAND_SIZE - MEMORY_SIZE..]);
}

/// `acc[n] += scale * x[n]`, the product rounded before the sum, as the C++ does.
///
/// # Safety
/// The CPU has the instructions of kernel `K`.
#[inline(always)]
unsafe fn scaled_accumulate<const K: u8>(
    acc: &mut [f32; SPLIT_BAND_SIZE],
    scale: f32,
    x: &[f32; SPLIT_BAND_SIZE],
) {
    match K {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        // SAFETY: the caller guarantees the CPU has AVX2 and FMA.
        AVX2 => unsafe { avx2::scaled_accumulate(acc, scale, x) },
        #[cfg(target_arch = "aarch64")]
        // SAFETY: the caller guarantees the CPU has NEON.
        NEON => unsafe { neon::scaled_accumulate(acc, scale, x) },
        _ => {
            for (a, x) in acc.iter_mut().zip(x) {
                *a += scale * x;
            }
        }
    }
}

/// 3-band QMF filter bank for analysis and synthesis.
#[derive(Debug)]
pub struct ThreeBandFilterBank {
    state_analysis: [[f32; MEMORY_SIZE]; NUM_NON_ZERO_FILTERS],
    state_synthesis: [[f32; MEMORY_SIZE]; NUM_NON_ZERO_FILTERS],
    // Vendored copy: the kernels to use
    backend: SimdBackend,
}

impl Default for ThreeBandFilterBank {
    fn default() -> Self {
        Self::new()
    }
}

impl ThreeBandFilterBank {
    pub fn new() -> Self {
        Self::with_backend(sonora_simd::detect_backend())
    }

    /// With the kernels of `backend`, which must be one the CPU has, see
    /// [`sonora_simd::available_backends`]
    pub(crate) fn with_backend(backend: SimdBackend) -> Self {
        Self {
            state_analysis: [[0.0; MEMORY_SIZE]; NUM_NON_ZERO_FILTERS],
            state_synthesis: [[0.0; MEMORY_SIZE]; NUM_NON_ZERO_FILTERS],
            backend,
        }
    }

    /// Splits a 480-sample fullband frame into 3 × 160-sample sub-bands.
    pub fn analysis(
        &mut self,
        input: &[f32; FULL_BAND_SIZE],
        output: &mut [[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
    ) {
        match self.backend {
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            // SAFETY: detect_backend() only returns Avx2 after confirming avx2+fma.
            SimdBackend::Avx2 => unsafe { avx2::analysis(self, input, output) },
            #[cfg(target_arch = "aarch64")]
            // SAFETY: NEON is always available on aarch64.
            SimdBackend::Neon => unsafe { neon::analysis(self, input, output) },
            // SAFETY: the scalar kernels need nothing of the CPU.
            _ => unsafe { self.analysis_with::<SCALAR>(input, output) },
        }
    }

    /// Merges 3 × 160-sample sub-bands into a 480-sample fullband frame.
    pub fn synthesis(
        &mut self,
        input: &[[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
        output: &mut [f32; FULL_BAND_SIZE],
    ) {
        match self.backend {
            #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
            // SAFETY: detect_backend() only returns Avx2 after confirming avx2+fma.
            SimdBackend::Avx2 => unsafe { avx2::synthesis(self, input, output) },
            #[cfg(target_arch = "aarch64")]
            // SAFETY: NEON is always available on aarch64.
            SimdBackend::Neon => unsafe { neon::synthesis(self, input, output) },
            // SAFETY: the scalar kernels need nothing of the CPU.
            _ => unsafe { self.synthesis_with::<SCALAR>(input, output) },
        }
    }

    /// [`Self::analysis`] with the kernels `K`
    ///
    /// # Safety
    /// The CPU has the instructions of kernel `K`.
    #[inline(always)]
    unsafe fn analysis_with<const K: u8>(
        &mut self,
        input: &[f32; FULL_BAND_SIZE],
        output: &mut [[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
    ) {
        // Initialize output to zero.
        for band in output.iter_mut() {
            band.fill(0.0);
        }

        for downsampling_index in 0..SUB_SAMPLING {
            // Downsample: pick every SUB_SAMPLING-th sample with offset.
            let mut in_subsampled = [0.0f32; SPLIT_BAND_SIZE];
            for k in 0..SPLIT_BAND_SIZE {
                in_subsampled[k] =
                    input[(SUB_SAMPLING - 1) - downsampling_index + SUB_SAMPLING * k];
            }

            for in_shift in 0..STRIDE {
                // Choose filter, skip zero filters.
                let index = downsampling_index + in_shift * SUB_SAMPLING;
                if index == ZERO_FILTER_INDEX_1 || index == ZERO_FILTER_INDEX_2 {
                    continue;
                }
                let filter_index = if index < ZERO_FILTER_INDEX_1 {
                    index
                } else if index < ZERO_FILTER_INDEX_2 {
                    index - 1
                } else {
                    index - 2
                };

                let filter = &FILTER_COEFFS[filter_index];
                let dct_mod = &DCT_MODULATION[filter_index];

                // Filter.
                let mut out_subsampled = [0.0f32; SPLIT_BAND_SIZE];
                // SAFETY: the caller guarantees the CPU has the instructions of K.
                unsafe {
                    filter_core::<K>(
                        filter,
                        &in_subsampled,
                        in_shift,
                        &mut out_subsampled,
                        &mut self.state_analysis[filter_index],
                    );
                }

                // Band-modulate and accumulate.
                for band in 0..NUM_BANDS {
                    // SAFETY: as above.
                    unsafe {
                        scaled_accumulate::<K>(&mut output[band], dct_mod[band], &out_subsampled)
                    };
                }
            }
        }
    }

    /// [`Self::synthesis`] with the kernels `K`
    ///
    /// # Safety
    /// The CPU has the instructions of kernel `K`.
    #[inline(always)]
    unsafe fn synthesis_with<const K: u8>(
        &mut self,
        input: &[[f32; SPLIT_BAND_SIZE]; NUM_BANDS],
        output: &mut [f32; FULL_BAND_SIZE],
    ) {
        output.fill(0.0);

        for upsampling_index in 0..SUB_SAMPLING {
            for in_shift in 0..STRIDE {
                // Choose filter, skip zero filters.
                let index = upsampling_index + in_shift * SUB_SAMPLING;
                if index == ZERO_FILTER_INDEX_1 || index == ZERO_FILTER_INDEX_2 {
                    continue;
                }
                let filter_index = if index < ZERO_FILTER_INDEX_1 {
                    index
                } else if index < ZERO_FILTER_INDEX_2 {
                    index - 1
                } else {
                    index - 2
                };

                let filter = &FILTER_COEFFS[filter_index];
                let dct_mod = &DCT_MODULATION[filter_index];

                // Prepare filter input by modulating the banded input.
                let mut in_subsampled = [0.0f32; SPLIT_BAND_SIZE];
                for band in 0..NUM_BANDS {
                    // SAFETY: the caller guarantees the CPU has the instructions of K.
                    unsafe {
                        scaled_accumulate::<K>(&mut in_subsampled, dct_mod[band], &input[band])
                    };
                }

                // Filter.
                let mut out_subsampled = [0.0f32; SPLIT_BAND_SIZE];
                // SAFETY: as above.
                unsafe {
                    filter_core::<K>(
                        filter,
                        &in_subsampled,
                        in_shift,
                        &mut out_subsampled,
                        &mut self.state_synthesis[filter_index],
                    );
                }

                // Upsample.
                let upsampling_scaling = SUB_SAMPLING as f32;
                for k in 0..SPLIT_BAND_SIZE {
                    output[upsampling_index + SUB_SAMPLING * k] +=
                        upsampling_scaling * out_subsampled[k];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::array;

    use super::*;

    #[test]
    fn analysis_produces_output() {
        let mut fb = ThreeBandFilterBank::new();
        // Impulse input.
        let mut input = [0.0f32; FULL_BAND_SIZE];
        input[0] = 1.0;
        let mut output = [[0.0f32; SPLIT_BAND_SIZE]; NUM_BANDS];
        fb.analysis(&input, &mut output);

        // At least one band should have non-zero output.
        let total_energy: f32 = output.iter().flat_map(|b| b.iter()).map(|x| x * x).sum();
        assert!(
            total_energy > 0.0,
            "output should be non-zero for impulse input"
        );
    }

    #[test]
    fn synthesis_produces_output() {
        let mut fb = ThreeBandFilterBank::new();
        // Put a signal in band 0.
        let mut input = [[0.0f32; SPLIT_BAND_SIZE]; NUM_BANDS];
        input[0][0] = 1.0;
        let mut output = [0.0f32; FULL_BAND_SIZE];
        fb.synthesis(&input, &mut output);

        let total_energy: f32 = output.iter().map(|x| x * x).sum();
        assert!(total_energy > 0.0, "output should be non-zero");
    }

    #[test]
    fn analysis_synthesis_roundtrip() {
        use std::f32::consts::PI;

        let mut fb_analysis = ThreeBandFilterBank::new();
        let mut fb_synthesis = ThreeBandFilterBank::new();

        // Create a signal and process multiple frames to let filter settle.
        let num_frames = 20;
        let mut last_input = [0.0f32; FULL_BAND_SIZE];
        let mut last_output = [0.0f32; FULL_BAND_SIZE];

        for frame in 0..num_frames {
            let mut input = [0.0f32; FULL_BAND_SIZE];
            // Sine wave at ~1 kHz (well within band 0).
            for (i, sample) in input.iter_mut().enumerate() {
                let t = (frame * FULL_BAND_SIZE + i) as f32 / 48000.0;
                *sample = (2.0 * PI * 1000.0 * t).sin();
            }

            let mut bands = [[0.0f32; SPLIT_BAND_SIZE]; NUM_BANDS];
            fb_analysis.analysis(&input, &mut bands);

            let mut output = [0.0f32; FULL_BAND_SIZE];
            fb_synthesis.synthesis(&bands, &mut output);

            last_input = input;
            last_output = output;
        }

        // After many frames, the output should approximate the input
        // (with a fixed delay of 24 samples and ~9.5 dB SNR).
        // Just check that the output has significant energy.
        let input_energy: f32 = last_input.iter().map(|x| x * x).sum();
        let output_energy: f32 = last_output.iter().map(|x| x * x).sum();
        assert!(
            output_energy > input_energy * 0.05,
            "roundtrip should preserve most energy: input={input_energy}, output={output_energy}",
        );
    }

    // Vendored copy: the SIMD kernels against the scalar code
    #[test]
    fn every_backend_gives_the_scalar_output_to_the_bit() {
        // Noise from loud to denormal, and steps, over enough frames to carry the state
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut frame = |n: usize| -> [f32; FULL_BAND_SIZE] {
            array::from_fn(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let noise = (seed >> 40) as f32 / (1u64 << 23) as f32 - 1.0;
                let level = [3e4, 1.0, 1e-3, 1e-40][n % 4];
                if i % 97 == 0 { level } else { noise * level }
            })
        };
        let frames: Vec<_> = (0..64).map(&mut frame).collect();

        let run = |backend| {
            let mut bank = ThreeBandFilterBank::with_backend(backend);
            let mut out = Vec::new();
            for input in &frames {
                let mut bands = [[0.0f32; SPLIT_BAND_SIZE]; NUM_BANDS];
                bank.analysis(input, &mut bands);
                let mut merged = [0.0f32; FULL_BAND_SIZE];
                bank.synthesis(&bands, &mut merged);
                out.extend(bands.iter().flatten().chain(&merged).map(|v| v.to_bits()));
            }
            out
        };

        let scalar = run(SimdBackend::Scalar);
        for backend in sonora_simd::available_backends() {
            assert!(run(backend) == scalar, "{}", backend.name());
        }
    }

    #[test]
    fn zero_input_produces_zero_output() {
        let mut fb = ThreeBandFilterBank::new();
        let input = [0.0f32; FULL_BAND_SIZE];
        let mut output = [[1.0f32; SPLIT_BAND_SIZE]; NUM_BANDS];
        fb.analysis(&input, &mut output);

        for band in &output {
            for &s in band {
                assert_eq!(s, 0.0);
            }
        }
    }
}
