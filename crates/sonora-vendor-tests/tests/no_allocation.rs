//! After construction, the vendored sonora makes no call to the memory allocator (`alloc`,
//! `alloc_zeroed`, `realloc` or `dealloc`) in `process_render_f32`, `process_capture_f32`,
//! `set_capture_fixed_post_gain`, or in an `apply_config` that keeps the set of enabled
//! parts: in every configuration the application uses, from the first block on, with mono
//! and stereo render and capture, through the echo canceller's stereo switch both ways.
//!
//! The counting is per thread (see `alloc_counter`), so the tests can run in parallel.
//!
//! The default run takes the 322 s stereo round trip and the sweeps in a few configurations
//! (`LONG_RUN`, `some_configurations`), so that it stays short; the ignored `full_*` tests
//! take every configuration: `cargo test --release -p sonora-vendor-tests -- --ignored full_`.

use sonora_vendor_tests::{
    Driver, LONG_RUN, Settings,
    alloc_counter::{CountingAllocator, Counts, counting},
    run, run_schedule,
    signals::{
        Mics, Near, PATTERNS, Render, Room, Schedule, Segment, saturated, stereo_round_trip, varied,
    },
    silent_block,
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

sonora_vendor_tests::define_engine!(vendored, sonora);

use vendored::Engine;

fn assert_none(what: &str, counts: Counts) {
    assert_eq!(counts, Counts::default(), "{what}: calls to the allocator");
}

/// The counter sees each kind of call
#[test]
fn the_counter_counts() {
    let ((), counts) = counting(|| {
        let mut v: Vec<u8> = Vec::with_capacity(10);
        v.push(1);
        v.reserve(1000);
        drop(std::hint::black_box(v));
        drop(std::hint::black_box(vec![0.0f32; 1000]));
    });
    assert_eq!(
        counts,
        Counts {
            alloc: 1,
            alloc_zeroed: 1,
            realloc: 1,
            dealloc: 2
        }
    );
}

/// Every configuration, a few seconds of everything, counted from the first block
#[test]
fn every_configuration_from_the_first_block() {
    from_the_first_block(Settings::all(&[1, 4], &[20, 90]));
}

/// As `every_configuration_from_the_first_block`, with every noise level and more gains
#[test]
#[ignore = "long; run with --ignored full_"]
fn full_every_configuration_from_the_first_block() {
    from_the_first_block(Settings::all(&[1, 2, 3, 4], &[1, 20, 90]));
}

fn from_the_first_block(configurations: Vec<Settings>) {
    for settings in configurations {
        let mut engine = Engine::new(settings);
        let tally = run(&mut engine, &mut Room::new(1), &varied(1.0));
        assert_eq!(tally.blocks, 750);
        assert_none(&format!("{settings:?}"), tally.counts);
    }
}

/// Long enough for every event in the echo canceller: to stereo after 2 s, back to mono
/// 300 s after the last stereo, to stereo again (a block processor used before), and the
/// comfort noise generator's switch 4 s in. In the configurations of `LONG_RUN`.
#[test]
fn through_the_stereo_switches() {
    round_trip(LONG_RUN.to_vec());
}

/// As `through_the_stereo_switches`, every configuration
#[test]
#[ignore = "long; run with --ignored full_"]
fn full_every_configuration_through_the_stereo_switches() {
    let configurations = Settings::all(&[2], &[20]);
    assert_eq!(configurations.len(), 14);
    round_trip(configurations);
}

/// In parallel, it is long
fn round_trip(configurations: Vec<Settings>) {
    std::thread::scope(|scope| {
        for (i, settings) in configurations.into_iter().enumerate() {
            scope.spawn(move || {
                let mut engine = Engine::new(settings);
                let tally = run(
                    &mut engine,
                    &mut Room::new(100 + i as u64),
                    &stereo_round_trip(),
                );
                assert_eq!(tally.blocks, 32_200);
                assert_none(&format!("{settings:?}"), tally.counts);
            });
        }
    });
}

/// Render and capture calls in bursts and at unequal rates (render faster: the render queue
/// overflows; capture faster: the render buffer runs dry), and clipping microphones, from the
/// first call
#[test]
fn irregular_calls_and_clipping() {
    irregular(sonora_vendor_tests::some_configurations());
}

/// As `irregular_calls_and_clipping`, every configuration
#[test]
#[ignore = "long; run with --ignored full_"]
fn full_irregular_calls_and_clipping() {
    irregular(Settings::all(&[2], &[20]));
}

fn irregular(configurations: Vec<Settings>) {
    std::thread::scope(|scope| {
        for (i, settings) in configurations.into_iter().enumerate() {
            scope.spawn(move || {
                for (j, pattern) in PATTERNS.iter().enumerate() {
                    let segments = varied(1.0);
                    let schedule = Schedule::new(Room::new(200 + j as u64), &segments, pattern);
                    let tally = run_schedule(&mut Engine::new(settings), schedule);
                    // 750 blocks each way; at 2:1 one side ends after 750 + 375 calls
                    assert!(tally.blocks >= 1125, "{}", tally.blocks);
                    assert_none(&format!("{settings:?}, calls {pattern:?}"), tally.counts);
                }
                let tally = run(
                    &mut Engine::new(settings),
                    &mut Room::new(300 + i as u64),
                    &saturated(),
                );
                assert_none(&format!("{settings:?}, clipping"), tally.counts);
                let segments = saturated();
                let schedule = Schedule::new(Room::new(400), &segments, PATTERNS[3]);
                let tally = run_schedule(&mut Engine::new(settings), schedule);
                assert_none(&format!("{settings:?}, clipping, irregular"), tally.counts);
            });
        }
    });
}

/// After a change that turns a part on or off on the instance there is (which may
/// allocate, as building does), the blocks that follow do not
#[test]
fn the_first_blocks_after_a_rebuild() {
    let s = |echo: bool, noise: u8, gain_db: u8| Settings {
        echo,
        noise,
        gain_db,
        high_pass_filter: true,
    };
    let mut engine = Engine::new(s(false, 2, 0));
    let mut room = Room::new(3);
    for settings in [
        s(true, 2, 0),
        s(true, 2, 20),
        s(true, 0, 20),
        s(false, 0, 20),
        s(true, 3, 20),
    ] {
        engine.configure(settings);
        let tally = run(&mut engine, &mut room, &varied(1.0));
        assert_none(&format!("after a change to {settings:?}"), tally.counts);
    }
}

/// Runs a few blocks of mixed content, counted
fn blocks(engine: &mut Engine, room: &mut Room, count: usize) -> Counts {
    let segments = [
        Segment::new(0.5, Render::StereoSpeech, Near::Talker, Mics::Stereo),
        Segment::new(0.5, Render::MonoSpeech, Near::Quiet, Mics::Mono),
    ];
    let mut total = Counts::default();
    let mut left = count;
    let mut output = silent_block();
    'outer: loop {
        for segment in &segments {
            for _ in 0..segment.blocks() {
                if left == 0 {
                    break 'outer;
                }
                let (render, capture) = room.next(segment.render, segment.near, segment.mics);
                let ((), counts) = counting(|| {
                    engine.process_render(&render);
                    engine.process_capture(&capture, &mut output);
                });
                total = total + counts;
                left -= 1;
            }
        }
    }
    total
}

/// Changes that keep the set of enabled parts, as the application makes them, between
/// blocks: a new gain (the runtime setter), a new noise suppression level (`apply_config`
/// and the setter). Counted with the blocks around them.
#[test]
fn changes_that_keep_the_parts() {
    for high_pass_filter in [true, false] {
        for (echo, noise, gain) in [
            (true, true, true),
            (true, true, false),
            (true, false, true),
            (false, true, true),
            (false, true, false),
            (false, false, true),
        ] {
            let s = |noise_level: u8, gain_db: u8| Settings {
                echo,
                noise: if noise { noise_level } else { 0 },
                gain_db: if gain { gain_db } else { 0 },
                high_pass_filter,
            };
            let mut engine = Engine::new(s(1, 10));
            let mut room = Room::new(4);
            // Into the stereo echo canceller, so that the changes also meet that
            assert_none("warm up", blocks(&mut engine, &mut room, 350));
            let changes = [
                s(1, 20),
                s(2, 20),
                s(4, 20),
                s(4, 49),
                s(4, 50),
                s(3, 90),
                s(1, 1),
                s(2, 60),
                s(2, 61),
                s(4, 61),
            ];
            for settings in changes {
                let ((), counts) = counting(|| engine.configure(settings));
                assert_none(&format!("change to {settings:?}"), counts);
                assert_none(
                    &format!("blocks after a change to {settings:?}"),
                    blocks(&mut engine, &mut room, 30),
                );
            }
        }
    }
}

/// The public calls themselves: `set_capture_fixed_post_gain` many times between two blocks
/// (the queue has room for 100), `apply_config` with the configuration there is, and with
/// only a new noise suppression level.
#[test]
fn setter_and_apply_config_calls() {
    let settings = Settings {
        echo: true,
        noise: 2,
        gain_db: 20,
        high_pass_filter: true,
    };
    let mut engine = Engine::new(settings);
    let mut room = Room::new(5);
    assert_none("warm up", blocks(&mut engine, &mut room, 300));

    let apm = engine.apm.as_mut().unwrap();
    let ((), counts) = counting(|| {
        for i in 0..100 {
            apm.set_capture_fixed_post_gain((i % 91) as f32);
        }
    });
    assert_none("100 gains", counts);
    assert_none("blocks after 100 gains", blocks(&mut engine, &mut room, 10));

    let apm = engine.apm.as_mut().unwrap();
    let config = vendored::config(settings);
    let same = config.clone();
    let ((), counts) = counting(|| apm.apply_config(same));
    assert_none("apply_config with the same configuration", counts);

    // A configuration with the gain set at run time (`gain_setting.rs` shows that the gain
    // controller stays)
    let apm = engine.apm.as_mut().unwrap();
    apm.set_capture_fixed_post_gain(30.0);
    assert_none("blocks after a gain", blocks(&mut engine, &mut room, 3));
    let apm = engine.apm.as_mut().unwrap();
    let mut with_the_gain = vendored::config(settings);
    with_the_gain
        .gain_controller2
        .as_mut()
        .unwrap()
        .fixed_digital
        .gain_db = 30.0;
    let ((), counts) = counting(|| apm.apply_config(with_the_gain));
    assert_none("apply_config with the gain set at run time", counts);

    for level in [4, 1, 3, 2] {
        let apm = engine.apm.as_mut().unwrap();
        let config = vendored::config(Settings {
            noise: level,
            ..settings
        });
        let ((), counts) = counting(|| apm.apply_config(config));
        assert_none(&format!("apply_config to level {level}"), counts);
        assert_none("blocks after it", blocks(&mut engine, &mut room, 10));
    }
}
