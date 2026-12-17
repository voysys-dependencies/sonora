//! Measurements for the record, not checks: calls to the allocator per block and time per
//! block, of the published sonora 0.2.0 and of the vendored copy, in every configuration.
//!
//! `cargo test --release -p sonora-vendor-tests --test report -- --ignored --nocapture`
//!
//! With `SONORA_ALLOC_TRACE=1` the first calls are printed with a backtrace.

use sonora_vendor_tests::{
    Driver, Settings, Tally,
    alloc_counter::{self, CountingAllocator},
    run,
    signals::{Room, Segment, stereo_round_trip, varied},
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

sonora_vendor_tests::define_engine!(vendored, sonora);
sonora_vendor_tests::define_engine!(upstream, sonora_upstream);

fn measure<D: Driver>(settings: Settings, segments: &[Segment]) -> Tally {
    let mut room = Room::new(7);
    let mut driver = D::new(settings);
    let tally = run(&mut driver, &mut room, segments);
    for trace in alloc_counter::traces() {
        println!("{trace}");
    }
    tally
}

fn line(name: &str, tally: &Tally) -> String {
    format!(
        "{name:>9}: {:7.2} calls/block (alloc {} zeroed {} realloc {} dealloc {}), {} of {} blocks with calls, worst block {} with {}, {:7.1} us/block",
        tally.calls_per_block(),
        tally.counts.alloc,
        tally.counts.alloc_zeroed,
        tally.counts.realloc,
        tally.counts.dealloc,
        tally.blocks_with_calls,
        tally.blocks,
        tally.worst_block.0,
        tally.worst_block.1,
        tally.micros_per_block(),
    ) + &if tally.spikes.is_empty() {
        String::new()
    } else {
        format!(
            "\n           blocks with more than 200 calls: {:?}",
            tally.spikes
        )
    }
}

#[test]
#[ignore = "a report, run by hand"]
fn every_configuration() {
    let segments = varied(1.0);
    for settings in Settings::all(&[1, 4], &[20]) {
        println!("{settings:?}");
        println!(
            "{}",
            line("0.2.0", &measure::<upstream::Engine>(settings, &segments))
        );
        println!(
            "{}",
            line(
                "vendored",
                &measure::<vendored::Engine>(settings, &segments)
            )
        );
    }
}

#[test]
#[ignore = "a report, run by hand"]
fn steady_state() {
    // Mono and stereo render and capture, after the first seconds and the stereo switch
    let mut segments = varied(1.0);
    let warm_up: Vec<_> = segments.drain(..5).collect();
    for settings in Settings::all(&[2], &[20]) {
        for (name, tally) in [
            ("0.2.0", {
                let mut room = Room::new(7);
                let mut driver = upstream::Engine::new(settings);
                run(&mut driver, &mut room, &warm_up);
                run(&mut driver, &mut room, &segments)
            }),
            ("vendored", {
                let mut room = Room::new(7);
                let mut driver = vendored::Engine::new(settings);
                run(&mut driver, &mut room, &warm_up);
                run(&mut driver, &mut room, &segments)
            }),
        ] {
            println!("{settings:?}\n{}", line(name, &tally));
        }
    }
}

#[test]
#[ignore = "a report, run by hand"]
fn long_run() {
    let settings = Settings {
        echo: true,
        noise: 2,
        gain_db: 20,
        high_pass_filter: true,
    };
    let segments = stereo_round_trip();
    println!("{settings:?}");
    println!(
        "{}",
        line("0.2.0", &measure::<upstream::Engine>(settings, &segments))
    );
    println!(
        "{}",
        line(
            "vendored",
            &measure::<vendored::Engine>(settings, &segments)
        )
    );
}

/// What building an instance costs: calls to the allocator, bytes asked for, and time
#[test]
#[ignore = "a report, run by hand"]
fn construction() {
    for settings in [
        Settings {
            echo: true,
            noise: 2,
            gain_db: 20,
            high_pass_filter: true,
        },
        Settings {
            echo: false,
            noise: 2,
            gain_db: 20,
            high_pass_filter: true,
        },
    ] {
        for name in ["0.2.0", "vendored"] {
            let start = std::time::Instant::now();
            let (engine, counts, bytes) = alloc_counter::counting_bytes(|| {
                if name == "0.2.0" {
                    (Some(upstream::Engine::new(settings)), None)
                } else {
                    (None, Some(vendored::Engine::new(settings)))
                }
            });
            let elapsed = start.elapsed();
            let ((), drop_counts) = alloc_counter::counting(|| drop(engine));
            println!(
                "{settings:?} {name:>9}: build {} allocations ({} bytes asked for, {:.1} ms), drop {} frees",
                counts.alloc + counts.alloc_zeroed + counts.realloc,
                bytes,
                elapsed.as_secs_f64() * 1e3,
                drop_counts.dealloc,
            );
        }
    }
}

/// The slowest block, around the stereo switches, in the long run
#[test]
#[ignore = "a report, run by hand"]
fn slowest_blocks() {
    use sonora_vendor_tests::silent_block;
    let settings = Settings {
        echo: true,
        noise: 2,
        gain_db: 20,
        high_pass_filter: true,
    };
    for name in ["0.2.0", "vendored"] {
        let mut room = Room::new(7);
        let mut upstream_engine = (name == "0.2.0").then(|| upstream::Engine::new(settings));
        let mut vendored_engine = (name == "vendored").then(|| vendored::Engine::new(settings));
        let mut output = silent_block();
        let mut times = Vec::new();
        for segment in stereo_round_trip() {
            for _ in 0..segment.blocks() {
                let (render, capture) = room.next(segment.render, segment.near, segment.mics);
                let start = std::time::Instant::now();
                if let Some(e) = &mut upstream_engine {
                    e.process_render(&render);
                    e.process_capture(&capture, &mut output);
                }
                if let Some(e) = &mut vendored_engine {
                    e.process_render(&render);
                    e.process_capture(&capture, &mut output);
                }
                times.push(start.elapsed().as_secs_f64() * 1e6);
            }
        }
        let mut sorted = times.clone();
        sorted.sort_by(f64::total_cmp);
        println!(
            "{name:>9}: median {:.1} us, 99.9 % {:.1} us; blocks 500, 30900, 31600 (the switches): {:.1} / {:.1} / {:.1} us",
            sorted[sorted.len() / 2],
            sorted[sorted.len() * 999 / 1000],
            times[500],
            times[30_900],
            times[31_600],
        );
    }
}
