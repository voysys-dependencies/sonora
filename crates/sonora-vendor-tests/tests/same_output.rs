//! The vendored sonora sounds as the published 0.2.0: for the same input and settings, every
//! output sample is bit for bit the same. Both run side by side over generated signals, in
//! every configuration the application uses, long enough for the echo canceller to switch to
//! stereo, back to mono after 300 s, and to stereo again.
//!
//! Two changes are made on purpose and are not compared here: a new noise suppression level
//! is taken by the suppressor there is instead of a new one (`tests/noise_level.rs`), and a
//! gain set at run time no longer makes the next `apply_config` rebuild the gain controller.
//! Between such changes, everything else is compared.
//!
//! The default run takes the 322 s stereo round trip and the sweeps in a few configurations
//! (`LONG_RUN`, `some_configurations`), so that it stays short; the ignored `full_*` tests
//! take every configuration: `cargo test --release -p sonora-vendor-tests -- --ignored full_`.

use sonora_vendor_tests::{
    Driver, LONG_RUN, Settings,
    signals::{
        Call, Mics, Near, PATTERNS, Render, Room, Schedule, Segment, saturated, stereo_round_trip,
        varied,
    },
    silent_block, some_configurations,
};

sonora_vendor_tests::define_engine!(vendored, sonora);
sonora_vendor_tests::define_engine!(upstream, sonora_upstream);

/// A change of settings at a block
type Change = (usize, Settings);

/// Runs both through `segments`, with `changes` made through `Driver::configure`, and
/// asserts that every output block is the same. Returns the number of blocks compared.
fn compare(settings: Settings, segments: &[Segment], changes: &[Change], seed: u64) -> usize {
    let mut room = Room::new(seed);
    let mut new = vendored::Engine::new(settings);
    let mut old = upstream::Engine::new(settings);
    let mut new_output = silent_block();
    let mut old_output = silent_block();
    let mut block = 0;
    let mut nonzero = 0usize;
    for segment in segments {
        for _ in 0..segment.blocks() {
            for (at, change) in changes {
                if *at == block {
                    new.configure(*change);
                    old.configure(*change);
                }
            }
            let (render, capture) = room.next(segment.render, segment.near, segment.mics);
            new.process_render(&render);
            old.process_render(&render);
            new.process_capture(&capture, &mut new_output);
            old.process_capture(&capture, &mut old_output);
            for channel in 0..2 {
                for (i, (a, b)) in new_output[channel]
                    .iter()
                    .zip(&old_output[channel])
                    .enumerate()
                {
                    assert!(
                        a.to_bits() == b.to_bits(),
                        "{:?}: block {block}, channel {channel}, sample {i}: vendored {a} != 0.2.0 {b}",
                        new.settings()
                    );
                    nonzero += usize::from(*a != 0.0);
                }
            }
            block += 1;
        }
    }
    // Something came out
    assert!(nonzero > block * 100, "{settings:?}: mostly silence");
    block
}

/// Every configuration: all parts on and off, every noise level, high-pass filter on and off
#[test]
fn every_configuration_a_few_seconds() {
    for settings in Settings::all(&[1, 2, 3, 4], &[20]) {
        compare(settings, &varied(1.0), &[], 1);
    }
}

/// As `every_configuration_a_few_seconds`, with two gains and another seed
#[test]
#[ignore = "long; run with --ignored full_"]
fn full_every_configuration_a_few_seconds() {
    for settings in Settings::all(&[1, 2, 3, 4], &[1, 20]) {
        for seed in [1, 2] {
            compare(settings, &varied(1.0), &[], seed);
        }
    }
}

/// Through stereo, back to mono after 300 s, and stereo again, in the configurations of
/// `LONG_RUN`
#[test]
fn echo_canceller_through_the_stereo_switches() {
    round_trip(LONG_RUN.to_vec());
}

/// As `echo_canceller_through_the_stereo_switches`, every configuration with the echo
/// canceller
#[test]
#[ignore = "long; run with --ignored full_"]
fn full_echo_canceller_through_the_stereo_switches() {
    let configurations: Vec<_> = Settings::all(&[3], &[20])
        .into_iter()
        .filter(|s| s.echo)
        .collect();
    assert_eq!(configurations.len(), 8);
    round_trip(configurations);
}

/// In parallel, it is long
fn round_trip(configurations: Vec<Settings>) {
    std::thread::scope(|scope| {
        for (i, settings) in configurations.into_iter().enumerate() {
            scope.spawn(move || {
                let blocks = compare(settings, &stereo_round_trip(), &[], 10 + i as u64);
                assert_eq!(blocks, 32_200);
            });
        }
    });
}

/// Mono render only: the echo canceller never switches
#[test]
fn echo_canceller_with_mono_render() {
    let segments = [
        Segment::new(5.0, Render::MonoSpeech, Near::Talker, Mics::Stereo),
        Segment::new(3.0, Render::MonoTones, Near::Quiet, Mics::Mono),
        Segment::new(2.0, Render::Silence, Near::Talker, Mics::Stereo),
    ];
    for settings in Settings::all(&[2], &[20]).into_iter().filter(|s| s.echo) {
        compare(settings, &segments, &[], 3);
    }
}

/// Changes as the application makes them on the instance it has: a gain change alone goes
/// to the runtime setter, a change that turns a part on or off to `apply_config` (which
/// rebuilds in both). New noise levels are left out (see the module doc).
#[test]
fn changes_that_are_the_same_in_both() {
    let base = Settings {
        echo: true,
        noise: 2,
        gain_db: 10,
        high_pass_filter: true,
    };
    let s = |echo: bool, noise: u8, gain_db: u8| Settings {
        echo,
        noise,
        gain_db,
        high_pass_filter: true,
    };
    let changes = [
        (150, s(true, 2, 30)),
        (300, s(true, 2, 60)),
        (330, s(true, 2, 90)),
        // Off and on: a new part, and in 0.2.0 the gain controller anew after `apply_config`
        (450, s(false, 2, 90)),
        (600, s(true, 2, 90)),
        (700, s(true, 0, 90)),
        (800, s(true, 2, 90)),
        (900, s(true, 2, 0)),
        (1000, s(true, 2, 5)),
        (1100, s(false, 0, 5)),
        (1200, s(true, 2, 5)),
    ];
    let segments: Vec<_> = varied(1.0).into_iter().chain(varied(1.0)).collect();
    compare(base, &segments, &changes, 4);
}

/// Like `compare`, for calls in an irregular order: both get the same calls
fn compare_schedule(settings: Settings, schedule: Schedule<'_>) -> usize {
    let mut new = vendored::Engine::new(settings);
    let mut old = upstream::Engine::new(settings);
    let mut new_output = silent_block();
    let mut old_output = silent_block();
    let mut captures = 0;
    for call in schedule {
        match call {
            Call::Render(render) => {
                new.process_render(&render);
                old.process_render(&render);
            }
            Call::Capture(capture) => {
                new.process_capture(&capture, &mut new_output);
                old.process_capture(&capture, &mut old_output);
                for channel in 0..2 {
                    for (i, (a, b)) in new_output[channel]
                        .iter()
                        .zip(&old_output[channel])
                        .enumerate()
                    {
                        assert!(
                            a.to_bits() == b.to_bits(),
                            "{settings:?}: capture call {captures}, channel {channel}, sample {i}: vendored {a} != 0.2.0 {b}"
                        );
                    }
                }
                captures += 1;
            }
        }
    }
    captures
}

/// Render and capture calls in bursts and at unequal rates
#[test]
fn irregular_calls() {
    irregular(some_configurations());
}

/// As `irregular_calls`, every configuration
#[test]
#[ignore = "long; run with --ignored full_"]
fn full_irregular_calls() {
    irregular(Settings::all(&[2], &[20]));
}

fn irregular(configurations: Vec<Settings>) {
    std::thread::scope(|scope| {
        for settings in configurations {
            scope.spawn(move || {
                for (j, pattern) in PATTERNS.iter().enumerate() {
                    let segments = varied(1.0);
                    let schedule = Schedule::new(Room::new(500 + j as u64), &segments, pattern);
                    assert!(compare_schedule(settings, schedule) > 300);
                }
            });
        }
    });
}

/// Clipping microphones, every configuration, in order and in bursts
#[test]
fn clipping() {
    // The microphones do clip
    let mut room = Room::new(6);
    let clipped = (0..150)
        .flat_map(|_| room.next(Render::MonoSpeech, Near::Shouting, Mics::Mono).1)
        .flatten()
        .filter(|x| x.abs() == 1.0)
        .count();
    assert!(clipped > 1000, "{clipped}");

    for settings in Settings::all(&[4], &[20]) {
        compare(settings, &saturated(), &[], 6);
        let segments = saturated();
        let schedule = Schedule::new(Room::new(7), &segments, PATTERNS[3]);
        compare_schedule(settings, schedule);
    }
}
