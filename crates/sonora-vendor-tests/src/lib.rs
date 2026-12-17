//! Shared parts of the tests in `tests/`: generated signals, a counting allocator, and a
//! copy of how the application drives sonora, written once for the vendored crate and once
//! for the published 0.2.0 (see [`define_engine`]).
//!
//! Everything runs at 48 kHz in stereo with 10 ms blocks, as the application does.

pub mod alloc_counter;
pub mod signals;

/// Samples per channel in one 10 ms block at 48 kHz
pub const BLOCK_FRAMES: usize = 480;

/// Blocks per second
pub const BLOCKS_PER_SECOND: usize = 100;

/// One block, a channel each
pub type Block = [Vec<f32>; 2];

/// A block of silence
pub fn silent_block() -> Block {
    [vec![0.0; BLOCK_FRAMES], vec![0.0; BLOCK_FRAMES]]
}

/// What the application configures, as its `Resolved` settings in
/// `oden_rs_audio::processing`, plus whether the high-pass filter runs (a constant there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub echo: bool,
    /// 0 is off, 1 to 4 are the four levels from low to very high
    pub noise: u8,
    /// 0 is off
    pub gain_db: u8,
    pub high_pass_filter: bool,
}

impl Settings {
    pub const OFF: Self = Self {
        echo: false,
        noise: 0,
        gain_db: 0,
        high_pass_filter: true,
    };

    pub fn is_off(&self) -> bool {
        !self.echo && self.noise == 0 && self.gain_db == 0
    }

    /// Whether going from `self` to `other` turns a submodule on or off. The application
    /// makes a new instance for such a change (elsewhere), and changes the instance in place
    /// for any other.
    pub fn same_submodules(&self, other: &Self) -> bool {
        self.echo == other.echo
            && (self.noise > 0) == (other.noise > 0)
            && (self.gain_db > 0) == (other.gain_db > 0)
            && self.high_pass_filter == other.high_pass_filter
    }

    /// Every combination of echo canceller, noise suppressor and gain controller that is not
    /// all off, with the high-pass filter on and off. `noise_levels` and `gains` are the values
    /// used when that part is on.
    pub fn all(noise_levels: &[u8], gains: &[u8]) -> Vec<Self> {
        let mut all = Vec::new();
        for high_pass_filter in [true, false] {
            for echo in [false, true] {
                for &noise in [0].iter().chain(noise_levels) {
                    for &gain_db in [0].iter().chain(gains) {
                        let settings = Self {
                            echo,
                            noise,
                            gain_db,
                            high_pass_filter,
                        };
                        if !settings.is_off() {
                            all.push(settings);
                        }
                    }
                }
            }
        }
        all
    }
}

/// The configurations the default test run takes through the 322 s stereo round trip: the
/// application's with everything on, and the echo canceller alone without the high-pass
/// filter. The `full_*` tests (ignored by default, `cargo test --release -- --ignored full_`)
/// take every configuration.
pub const LONG_RUN: [Settings; 2] = [
    Settings {
        echo: true,
        noise: 3,
        gain_db: 20,
        high_pass_filter: true,
    },
    Settings {
        echo: true,
        noise: 0,
        gain_db: 0,
        high_pass_filter: false,
    },
];

/// The configurations the default test run takes through the sweeps that the `full_*` tests
/// run in every configuration: [`LONG_RUN`], the echo canceller alone with the high-pass
/// filter, and noise suppression with gain.
pub fn some_configurations() -> Vec<Settings> {
    let mut some = LONG_RUN.to_vec();
    some.push(Settings {
        echo: true,
        noise: 0,
        gain_db: 0,
        high_pass_filter: true,
    });
    some.push(Settings {
        echo: false,
        noise: 2,
        gain_db: 20,
        high_pass_filter: true,
    });
    some
}

/// How a test drives an instance; [`define_engine`] implements it for each sonora crate
pub trait Driver {
    fn new(settings: Settings) -> Self;
    fn settings(&self) -> Settings;
    /// A change that keeps the instance, as the application makes it
    fn configure(&mut self, settings: Settings);
    fn process_render(&mut self, render: &Block);
    fn process_capture(&mut self, capture: &Block, output: &mut Block);
}

/// What a run through a scenario cost
#[derive(Debug, Clone, Default)]
pub struct Tally {
    /// Blocks with more than 200 calls, and their calls
    pub spikes: Vec<(u64, u64)>,
    pub blocks: u64,
    pub counts: alloc_counter::Counts,
    pub blocks_with_calls: u64,
    /// The block with the most calls, and its calls
    pub worst_block: (u64, u64),
    /// The first block with calls
    pub first_block_with_calls: Option<u64>,
    pub time: std::time::Duration,
}

impl Tally {
    pub fn calls_per_block(&self) -> f64 {
        self.counts.total() as f64 / self.blocks.max(1) as f64
    }

    pub fn micros_per_block(&self) -> f64 {
        self.time.as_secs_f64() * 1e6 / self.blocks.max(1) as f64
    }
}

/// Runs `driver` through `segments` of `room`, a render and a capture block at a time,
/// counting the calls to the allocator in each pair of process calls.
pub fn run<D: Driver>(
    driver: &mut D,
    room: &mut signals::Room,
    segments: &[signals::Segment],
) -> Tally {
    let mut tally = Tally::default();
    let mut output = silent_block();
    for segment in segments {
        for _ in 0..segment.blocks() {
            let (render, capture) = room.next(segment.render, segment.near, segment.mics);
            let start = std::time::Instant::now();
            let ((), counts) = alloc_counter::counting(|| {
                driver.process_render(&render);
                driver.process_capture(&capture, &mut output);
            });
            tally.time += start.elapsed();
            if counts.total() > 200 {
                tally.spikes.push((tally.blocks, counts.total()));
            }
            if counts.total() > 0 {
                tally.blocks_with_calls += 1;
                tally.first_block_with_calls.get_or_insert(tally.blocks);
                if counts.total() > tally.worst_block.1 {
                    tally.worst_block = (tally.blocks, counts.total());
                }
            }
            tally.counts = tally.counts + counts;
            tally.blocks += 1;
        }
    }
    tally
}

/// [`run`] for calls in an irregular order (see [`signals::Schedule`]), counting the calls to
/// the allocator in each process call. `tally.blocks` counts the calls.
pub fn run_schedule<D: Driver>(driver: &mut D, schedule: signals::Schedule<'_>) -> Tally {
    let mut tally = Tally::default();
    let mut output = silent_block();
    for call in schedule {
        let start = std::time::Instant::now();
        let ((), counts) = alloc_counter::counting(|| match &call {
            signals::Call::Render(render) => driver.process_render(render),
            signals::Call::Capture(capture) => driver.process_capture(capture, &mut output),
        });
        tally.time += start.elapsed();
        if counts.total() > 0 {
            tally.blocks_with_calls += 1;
            tally.first_block_with_calls.get_or_insert(tally.blocks);
        }
        tally.counts = tally.counts + counts;
        tally.blocks += 1;
    }
    tally
}

/// Defines a module `$name` with an `Engine` that drives the sonora crate `$krate` as the
/// application's `SonoraProcessor` does (`projs/oden_rs_audio/src/processing/sonora_processor.rs`),
/// so that the same code runs on the vendored crate and on the published 0.2.0.
#[macro_export]
macro_rules! define_engine {
    ($name:ident, $krate:ident) => {
        pub mod $name {
            use $crate::{BLOCK_FRAMES, Block, Settings};
            use $krate::{
                AudioProcessing, Config, StreamConfig,
                config::{
                    EchoCanceller, GainController2, HighPassFilter, MaxProcessingRate,
                    NoiseSuppression, NoiseSuppressionLevel, Pipeline,
                },
            };

            pub fn config(settings: Settings) -> Config {
                let level = match settings.noise {
                    0 => None,
                    1 => Some(NoiseSuppressionLevel::Low),
                    2 => Some(NoiseSuppressionLevel::Moderate),
                    3 => Some(NoiseSuppressionLevel::High),
                    _ => Some(NoiseSuppressionLevel::VeryHigh),
                };

                Config {
                    pipeline: Pipeline {
                        maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz,
                        multi_channel_render: true,
                        multi_channel_capture: true,
                        ..Pipeline::default()
                    },
                    high_pass_filter: settings.high_pass_filter.then(HighPassFilter::default),
                    echo_canceller: settings.echo.then(|| EchoCanceller {
                        enforce_high_pass_filtering: settings.high_pass_filter,
                        ..EchoCanceller::default()
                    }),
                    noise_suppression: level.map(|level| NoiseSuppression {
                        level,
                        ..NoiseSuppression::default()
                    }),
                    gain_controller2: (settings.gain_db > 0).then(GainController2::default),
                    ..Config::default()
                }
            }

            pub fn build(settings: Settings) -> Box<AudioProcessing> {
                let stream = StreamConfig::new(48_000, 2);
                let mut apm = Box::new(
                    AudioProcessing::builder()
                        .config(config(settings))
                        .capture_config(stream)
                        .render_config(stream)
                        .build(),
                );
                if settings.gain_db > 0 {
                    apm.set_capture_fixed_post_gain(f32::from(settings.gain_db));
                }
                apm
            }

            pub struct Engine {
                pub settings: Settings,
                pub apm: Option<Box<AudioProcessing>>,
                render_output: Block,
            }

            impl Engine {
                /// Made as the application makes it, on another thread
                fn new_inner(settings: Settings) -> Self {
                    Self {
                        settings,
                        apm: (!settings.is_off()).then(|| build(settings)),
                        render_output: $crate::silent_block(),
                    }
                }

                /// `SonoraProcessor::configure` for an instance that exists and stays
                fn configure_inner(&mut self, settings: Settings) {
                    let previous = self.settings;
                    if settings == previous {
                        return;
                    }
                    self.settings = settings;
                    if settings.is_off() {
                        self.apm = None;
                        return;
                    }
                    let Some(apm) = &mut self.apm else {
                        self.apm = Some(build(settings));
                        return;
                    };
                    let only_the_gain = previous.gain_db > 0
                        && settings.gain_db > 0
                        && Settings {
                            gain_db: previous.gain_db,
                            ..settings
                        } == previous;
                    if !only_the_gain {
                        apm.apply_config(config(settings));
                    }
                    if settings.gain_db > 0 {
                        apm.set_capture_fixed_post_gain(f32::from(settings.gain_db));
                    }
                }

                fn process_render_inner(&mut self, render: &Block) {
                    if !self.settings.echo {
                        return;
                    }
                    let Some(apm) = &mut self.apm else {
                        return;
                    };
                    let input = [render[0].as_slice(), render[1].as_slice()];
                    let [left, right] = &mut self.render_output;
                    let mut output = [left.as_mut_slice(), right.as_mut_slice()];
                    apm.process_render_f32(&input, &mut output)
                        .expect("render block");
                }

                /// With everything off the capture goes through as it came
                fn process_capture_inner(&mut self, capture: &Block, output: &mut Block) {
                    let [left, right] = output;
                    let Some(apm) = &mut self.apm else {
                        left.copy_from_slice(&capture[0]);
                        right.copy_from_slice(&capture[1]);
                        return;
                    };
                    debug_assert_eq!(left.len(), BLOCK_FRAMES);
                    let input = [capture[0].as_slice(), capture[1].as_slice()];
                    let mut output = [left.as_mut_slice(), right.as_mut_slice()];
                    apm.process_capture_f32(&input, &mut output)
                        .expect("capture block");
                }
            }

            impl $crate::Driver for Engine {
                fn new(settings: Settings) -> Self {
                    Self::new_inner(settings)
                }

                fn settings(&self) -> Settings {
                    self.settings
                }

                fn configure(&mut self, settings: Settings) {
                    self.configure_inner(settings)
                }

                fn process_render(&mut self, render: &Block) {
                    self.process_render_inner(render)
                }

                fn process_capture(&mut self, capture: &Block, output: &mut Block) {
                    self.process_capture_inner(capture, output)
                }
            }
        }
    };
}
