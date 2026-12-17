# Vendored sonora 0.2.0, without allocations while processing

[sonora](https://github.com/dignifiedquire/sonora) is a pure Rust port of WebRTC audio
processing (echo canceller 3, noise suppression, gain controller 2), BSD-3-Clause (see
`LICENSE`). The audio engine (`projs/oden_rs_audio`) uses it on its audio worker thread,
where nothing may call the memory allocator once it runs. sonora 0.2.0 allocates and frees
on every block, so this is a copy patched not to.

This is a stand-alone cargo workspace (own `Cargo.lock`, own target directory). The
application takes the crates with `[patch.crates-io]` in the root `Cargo.toml`; the root
workspace must `exclude` this directory.

## Where it comes from

- Upstream: https://github.com/dignifiedquire/sonora
- Commit `a024d6ef8351add55be5e8b1d6cc35f555787660` ("chore: Release"), tagged
  `sonora-v0.2.0` (and `sonora-aec3-v0.2.0` etc.): what crates.io has as 0.2.0. Checked
  file by file against `~/.cargo/registry/src/*/sonora-*-0.2.0`: identical, except the
  `Cargo.toml` that `cargo publish` rewrites (the published `Cargo.toml.orig` is identical).
- On top: the changes of upstream PR #39 (b10927e) and PR #40 (`alloc-free-followup`,
  head 7cfea3f), reviewed, see below. Neither was merged at the time.

Crate names and versions (0.2.0) are kept, so `[patch.crates-io]` takes them.

## What is here, and what was left out

`crates/`: `sonora`, `sonora-aec3`, `sonora-agc2`, `sonora-common-audio`, `sonora-fft`,
`sonora-ns`, `sonora-simd` (the whole dependency graph of `sonora`), with their sources,
unit tests and READMEs (the READMEs are the crate docs, `include_str!`). Plus
`sonora-vendor-tests`, which is ours (unpublished).

Left out of the upstream tree: `cpp/` (C++ reference), `fuzz/`, `.github/`,
`crates/sonora-ffi`, `crates/sonora-sys`, `crates/sonora-bench`, the `sonora` benches and
examples (with the `examples` feature and the dev-dependencies only they used), and 9.9 MB
of the 10 MB in `sonora-agc2/tests/resources/rnn_vad`: test vectors of the WebRTC RNN VAD.
Only two tests read any of them: `pitch_search_int.dat` (5 KB) is kept;
`pitch_lp_res.dat` / `pitch_lp_res_arm64.dat` (3 MB each) are not, and the test that reads
them (`rnn_vad::pitch_search::tests::pitch_search_within_tolerance`) is `#[ignore]`d. The
other five files no test reads. The code `include!`s only `src/rnn_vad/*.inc`, which stay.

## What was changed, and why

Everything changed is marked "Vendored copy" in a comment. Behaviour is that of 0.2.0
except for the two deliberate changes in "Settings" below; `sonora-vendor-tests` proves
the output bit-identical otherwise.

### Allocation sites removed

| Site in 0.2.0 | Calls per block | Now |
|---|---|---|
| `sonora/src/echo_canceller3.rs` `empty_render_queue`, `process_capture_sub_frame`: `Vec<Vec<&[f32]>>` views of the sub-frame | 16 | PR #40: `FrameBlocker::insert_owned_sub_frame_and_extract_block` takes the owned buffers |
| `sonora-aec3/src/echo_remover.rs` `process_capture`: 11 per-channel scratch `Vec`s | ~27 | PR #40: allocated once (`CaptureScratch`). **Changed**: reset to the same zeros/defaults at the start of every block (`CaptureScratch::reset`) |
| `sonora-aec3/src/residual_echo_estimator.rs` `power_data.to_vec()` (stereo render) | 2.5 | PR #40: an array |
| `sonora-aec3/src/frame_blocker.rs`: `vec![Vec::with_capacity(..); n]` clones lose the capacity | ~21 in the first blocks | PR #40: one `with_capacity` per buffer |
| `sonora-aec3/src/comfort_noise_generator.rs`: `n2_initial = None` 1000 blocks after a block processor is made | one free | `n2_initial` is always there, with a flag `n2_initial_active` |
| `sonora/src/gain_controller2.rs` `extract_channels` / `Vec<&mut [f32]>` / write back, three times | 8 | channels passed in place: `with_channels_mut` puts the slices on the stack (up to 8 channels), `AudioBuffer::channels_mut` |
| `sonora-agc2/src/limiter.rs` `signal_refs: Vec<&[f32]>` | 1 | `FixedDigitalLevelEstimator::compute_level_of` takes the `&mut [f32]` channels |
| `gain_controller2.rs` noise level estimator `Vec<&[f32]>` (adaptive digital only) | 2 | `with_channels` |
| `sonora/src/audio_buffer.rs` temporaries in downmix, int16 and resampling paths (not used at 48 kHz stereo f32) | | PR #40: one scratch buffer |
| **Stereo detection switch** (`echo_canceller3.rs` `initialize`): new `BlockProcessor`, `FrameBlocker`, sub-frame view, `Block::set_num_channels` growing | ~1400 in one block, 2 s after stereo starts, 300 s after it stops, and again | see below |
| `audio_processing_impl.rs` `VecDeque::push_back` of the first runtime setting | 1 per instance | `with_capacity(100)` at construction (the queue size of the C++ original) |
| `apply_config` with a new noise suppression level: `initialize_noise_suppressor` + `Fft4g::new` | 8 | `NoiseSuppressor::set_level`, see below |

### The stereo switch

`EchoCanceller3` gives its block processor a fresh state, for the new number of render
channels, when the multichannel content detector changes its mind (2 s of stereo render;
300 s without). That happens inside `process_capture_f32`. Now both setups (block
processor, render frame blocker, render sub-frame view) are made at construction, plus one
copy of each kept as made and never used (`Standby` in `echo_canceller3.rs`). At the
switch the setups are swapped (`mem::swap`) and the one taken into use is made fresh with
`clone_from` from its pristine copy. For that, every type in the block processor has a
`Clone` whose `clone_from` copies field by field into the existing allocations
(`sonora-aec3/src/clone_in_place.rs`, a macro that does not compile if a field is left
out; `Vec`/`Option`/`Box` `clone_from` reuse what is there when the shapes match). When,
and to what, the switch happens is unchanged; the state after it is the state `new`
gives, as upstream. Only made when a switch can happen (stereo detection on and more than
one render channel); with mono render nothing extra is made.

Cost: four block processors instead of one per instance with stereo render (construction
memory and time, see the tests' report). The copy at the switch is a memcpy of the state.

### Settings (deliberate behaviour changes)

- **Noise suppression level** (`apply_config` with only a new level): the suppressors
  there are take the new level (`NoiseSuppressor::set_level` sets the suppression
  parameters in the suppressor, its Wiener filter and noise estimator) instead of being
  made anew. The level only selects those parameters, so the suppressor goes on as one made
  at the new level, from what it has learnt. The echo canceller is untouched, as before.
  Two details make the change continuous and exact:
  - During start-up (the first 50 analysed frames) the noise estimator's white noise level
    sums observations already multiplied by the over-subtraction factor; it is rescaled to
    the new factor (with the parametric spectrum made from it), so it is what the same
    observations give under the new factor (`noise_estimator.rs`, test
    `level_change_during_start_up_rescales_the_white_noise_level`).
  - The new minimum gain can move the upper-band gain at once (0.14 to 0.5 after ten
    seconds of noise at very high changed to low). In 0.2.0 the upper-band gain is constant
    within a block and steps at block boundaries, in steady state by up to about 0.1; a level
    change would step it by up to 0.36, applied at once to the delayed upper bands. The
    first block after a level change therefore ramps linearly from the gain applied last to
    the new one (`process_upper_band`). With a constant upper band of 1000 the largest
    sample-to-sample step across the change goes from 359.7 to 2.25, for the worst
    transition; steady state has steps up to 100.8 (test
    `level_change_ramps_the_upper_band_gain`, every transition). The lower band needs
    nothing: its filter acts in the frequency domain and the overlap-add spreads it.

  `tests/noise_level.rs`, all 12 transitions, with and without echo canceller and gain:
  the difference to a suppressor made at the new level, relative to the signal, is
  asserted below -100 dB in the last 10 s of the run (55 to 65 s after the change); the
  echo canceller statistics are those without the change, block for block. The difference
  does not fall steadily: decisions of the suppressor that go the other way bring it back
  up to -55 dB as late as 25 s after the change. On x86-64 Linux the output is that of the
  reference bit for bit from 27 to 41 s after the change on, in every transition. (0.2.0's
  new suppressor is still -8 to -19 dB away from that reference after 65 s.)
- **Gain set at run time** (`set_capture_fixed_post_gain`): 0.2.0 wrote the gain into the
  configuration, so every later `apply_config` saw a gain controller change, rebuilt gain
  controller 2 at the configured gain and reset its limiter. `apply_config` now treats the
  gain controller configuration as changed only if it differs both from the configuration
  as the caller gave it (`gain_controller2_as_configured`) and from the current one (which
  holds a gain set at run time, as 0.2.0 compares). If unchanged and nothing is
  reinitialised, the gain controller and the run-time gain stay (and `config()` still shows
  that gain, as in 0.2.0). A real change of the gain controller configuration, or a
  reinitialisation, makes it anew at the configured gain, as in 0.2.0. An `apply_config`
  whose gain equals the run-time gain keeps it, as in 0.2.0 (`gain_setting.rs`). Note: with
  adaptive digital off, `GainController2::new` allocates nothing, so a rebuild is not seen
  by the allocator; the tests compare output where the limiter is compressing.

### Other changes

- `Clone` added (or, for `Block` and `CascadedBiQuadFilter`, `clone_from` made in place)
  for the block processor's types, see above. Public types that gain `Clone`:
  `BlockProcessor`, `FrameBlocker`, `CascadedBiQuadFilter`. Additive.
- New public items (additive): `NoiseSuppressor::set_level`, and for the SIMD kernels
  below `sonora_simd::Biquad` and `SimdBackend::biquad_cascade`. Everything else new is
  crate-private. No public API was removed or changed.
- `sonora/Cargo.toml`: benches, examples and their optional dependencies removed.
- `sonora/tests/no_allocation.rs`: from PR #40, counting frees and `alloc_zeroed` too.
- `debug_assert`s, edition 2024, MSRV 1.91 and the lints are as upstream. No `unsafe` was
  added to the crates for the allocations (the counting allocator in the tests is `unsafe`,
  with `SAFETY`); the SIMD kernels below are.

### SIMD kernels

Two loops took most of the time of a block, on x86-64 most of all: there the baseline has
no fused multiply-add, so every `f32::mul_add` is a call of `fmaf`. Both now run in SIMD
where the CPU has it. Every output sample takes the same operations in the same order as
the scalar code (`mul_add` one fused multiply-add, `a + b * c` a multiply and an add), so
the output is bit-identical: `same_output` against 0.2.0, and a test per kernel against the
scalar code on every backend the CPU has.

- `sonora/src/three_band_filter_bank.rs`, the band split and merge of every 10 ms of
  render and capture: the 4-tap filter in 8 lanes of AVX2 with FMA
  (`three_band_filter_bank/avx2.rs`) or 4 lanes of NEON (`neon.rs`), the band modulation
  in lanes too. Analysis and synthesis are built for those instructions through a const
  generic, so that the few samples of the filter left scalar use them as well.
- `sonora-common-audio/src/cascaded_biquad_filter.rs`, in the high-pass filter and the
  AEC3 decimator: the sections run in `sonora-simd` (`SimdBackend::biquad_cascade`),
  built with FMA on x86 and for aarch64. A recursion leaves nothing to compute in lanes;
  up to four sections now run sample by sample instead of one after the other, so that
  the CPU overlaps their recursions. `process` copies its input and filters in place, the
  same arithmetic as the first section reading `x` and writing `y`.

x86 without AVX2 and FMA (the SSE2 backend) keeps the scalar code: SSE2 has no fused
multiply-add, and a multiply and an add round differently. The kernels add `unsafe`
(target features, intrinsics), each block with `SAFETY`, in `sonora` and `sonora-simd`;
`sonora-common-audio` stays `#![deny(unsafe_code)]`.

### PR #39/#40: what was taken

Taken: the echo remover scratch (with the change below), the sub-frame views, the frame
blocker capacity fix and `insert_owned_sub_frame_and_extract_block` (keeping the published
signature of `insert_sub_frame_and_extract_block`), the residual echo estimator array, the
`AudioBuffer` scratch and in-place resampling (the resampler writes the whole destination,
checked by a `debug_assert`), the fullband copy without `take()`, the
`process_capture_works_after_a_panic` and frame blocker tests, `no_allocation.rs`.

Changed: PR #40 dropped the per-block reset of the echo remover scratch, arguing that every
element read is written first in the same call. That is plausible but not shown, and a
mistake would change the output silently; the reset is back (a few KB of memset per
block), so the result equals 0.2.0's fresh buffers by construction.

Not taken: the clippy-lint reshuffles from upstream `main` that came along
(`echo_audibility.rs`, `matched_filter_lag_aggregator.rs`, second half of
`residual_echo_estimator.rs`, `as_chunks` in the RNN VAD tests: no allocation, and the
toolchain here gives no warning on 0.2.0), the profile/Cargo/lockfile/CI/FFI changes.

Not covered by the PRs, done here: gain controller 2 and the limiter, the stereo switch,
the comfort noise free, the runtime-setting queue, `apply_config`.

## Tests (`crates/sonora-vendor-tests`)

- `no_allocation`: a counting global allocator (`alloc`, `alloc_zeroed`, `realloc`,
  `dealloc`, per thread). Zero calls in `process_render_f32`/`process_capture_f32` from the
  first block, every configuration the application uses (echo / noise at all levels / gain,
  all combinations, high-pass filter on and off), mono and stereo render and capture, 322 s
  through the switch to stereo, back to mono and to stereo again; render and capture calls
  in bursts and at unequal rates (render 2:1, capture 2:1, irregular); clipping
  microphones; after rebuilds; in `set_capture_fixed_post_gain` and in `apply_config` that
  keeps the parts.
- `same_output`: the published 0.2.0 (`sonora_upstream`) and this copy side by side on
  generated speech-like noise, tones, echo with a render reference, double talk, mono and
  stereo, clipping: every output sample bit-identical, also through the 322 s round trip,
  with calls in bursts and at unequal rates, and through the application's changes (gain,
  parts on and off).
- `noise_level`, `gain_setting`: the deliberate changes, see above.
- `report` (ignored, by hand): allocator calls and time per block, before and after.
- `timing` (ignored, by hand, `--release`): `process_render_f32` and `process_capture_f32`
  alone, per call, 0.2.0 and this copy in alternating runs, without the counting
  allocator. On aarch64 (12 runs x 1500 blocks, 48 kHz stereo, after the switch to stereo),
  medians: render 3.92-4.04 us here against 3.96-4.08 us in 0.2.0 (equal, within 2 %);
  capture 2-3 % faster here (62.3 against 64.3 us with everything on, mono render; 72.5
  against 75.0 us stereo render). That was before the SIMD kernels; with them, on x86-64
  (Ryzen 9 9950X, AVX2): render 2.8 us against 28.7 us in 0.2.0; capture 46.0 against
  94.0 us with everything on and mono render, 55.5 against 103.7 us stereo render, 35.8
  against 83.6 us for the echo canceller alone. Not timed on aarch64, where `mul_add` was
  an instruction already. `vendored_alone` runs this copy only, for a profiler.

The default run (`cargo test`, what CI runs) takes the 322 s stereo round trip and the
sweeps in a few configurations (`LONG_RUN`, `some_configurations` in `src/lib.rs`): the
application's with everything on, the echo canceller alone with and without the high-pass
filter, noise suppression with gain. The ignored `full_*` tests take every configuration
and every level transition:

```sh
cargo test --release -p sonora-vendor-tests -- --ignored full_
```

On a 10-core aarch64 Mac, `cargo test --locked` in the default (debug) profile takes 55 s
from a clean target directory (14 s of it building) and 38 s on a built tree; the `full_*`
tests about a minute in release.

Not covered: more than two channels (the reviewers' scratch runs with 1 to 9 channels
passed), sample rates other than 48 kHz in the vendor tests (`sonora/tests/no_allocation.rs`
covers 16, 32, 44.1 and 48 kHz and int16).

### Where it was run

All of this was run on aarch64 macOS, where sonora uses its NEON paths. The SSE2 and AVX2
paths (`sonora-simd`, the x86 backends of the FFT and matched filter) were read, not run.
On an x86_64 machine, from this directory:

```sh
CARGO_TARGET_DIR=<somewhere> cargo test --release
CARGO_TARGET_DIR=<somewhere> cargo test --release -p sonora-vendor-tests --test report -- --ignored --nocapture
```

`same_output` compares with the published 0.2.0 on the same machine, so it checks the x86
paths there too. (The ignored `pitch_search_within_tolerance` would need its reference data
back, for either architecture, see above.)

The SIMD kernels were run on x86-64 Linux (Ryzen 9 9950X: the AVX2 backend, and the
scalar and SSE2 backends in the kernels' tests) and on aarch64 Linux under QEMU
(`qemu-aarch64-static`, the NEON backend). `cargo test --release` passes on both,
`same_output` included, and the `full_*` tests on x86-64, except `noise_level`'s
`a_new_level_becomes_the_level_after_adapting`: three transitions without the echo
canceller (1 to 2, 1 to 3, 4 to 2) stay at -55, -66 and -72 dB after 25 s, where it asks
for -100 dB. The numbers are the same on both, and on x86-64 the same at the commit before
the kernels: it is not from them.

## What still allocates

Outside the application's configuration, these allocate or free on every block (or on
the first one), unchanged from 0.2.0. Do not turn one of them on assuming it does not:

| Where | When |
|---|---|
| `gain_controller2.rs` `with_channels` / `with_channels_mut` | more than 8 channels: a `Vec` of channel slices per block |
| `input_volume_controller.rs` `analyze_input_audio` (clipping predictor) | input volume controller on: `Vec<&[f32]>` per block |
| `residual_echo_detector.rs` `analyze_render_audio` (`render_buffer.push`), `audio_processing_impl.rs` `process_render_stream_locked` (`red_render_queue_buffer`) | residual echo detector on (`echo_detector(true)`) |
| `sonora-fft/src/pffft.rs` ordered backward transform (`tmp` vector) | used by the RNN VAD: adaptive digital gain or input volume controller on |
| `sonora-common-audio/src/push_sinc_resampler.rs` `resample_i16` | first call (sizes its buffer) |
| `audio_converter.rs` `convert` | render input and output stream formats differ |
| `audio_processing_impl.rs` runtime-settings queue | more than 100 runtime settings between two capture calls |
| `apply_config` | a submodule turned on or off, a pipeline change, or a change of the gain controller configuration itself (rebuilds, as 0.2.0) |
| construction, drop, stream format changes | always |

## Updating

Take the new upstream tree for the seven crates, re-apply the "Vendored copy" changes
(`diff -r` against the upstream tag lists them), and add any new types inside the block processor
to `impl_clone_in_place!` (`cargo test -p sonora-aec3 clone_from` and the 322 s tests catch
a missed one). Run `cargo test --release` here: `no_allocation` and `same_output` (with
`sonora_upstream` moved to the new published version) must pass.
