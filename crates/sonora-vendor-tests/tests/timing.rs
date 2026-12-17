//! Measurement for the record, not a check: the time of `process_render_f32` alone and of
//! `process_capture_f32` alone, per call, published 0.2.0 against the vendored copy, in the
//! application's configuration. The runs of the two alternate (and which goes first
//! alternates), so that the state of the machine affects both alike. Without the counting
//! allocator, which would add to every allocation 0.2.0 makes.
//!
//! `cargo test --release -p sonora-vendor-tests --test timing -- --ignored --nocapture`

use std::time::Instant;

use sonora_vendor_tests::{
    BLOCK_FRAMES, Block, Settings,
    signals::{Mics, Near, Render, Room},
    silent_block,
};

sonora_vendor_tests::define_engine!(vendored, sonora);
sonora_vendor_tests::define_engine!(upstream, sonora_upstream);

const RUNS: usize = 12;
/// Blocks measured per run, after `WARM_UP` blocks (past the switch to stereo)
const BLOCKS: usize = 1500;
const WARM_UP: usize = 400;

/// The blocks of one run, made beforehand so that making them is not timed
fn blocks(render: Render) -> Vec<(Block, Block)> {
    let mut room = Room::new(77);
    (0..WARM_UP + BLOCKS)
        .map(|_| room.next(render, Near::Talker, Mics::Stereo))
        .collect()
}

/// Nanoseconds per render call and per capture call, measured blocks only
macro_rules! time_run {
    ($module:ident, $settings:expr, $blocks:expr, $render_ns:expr, $capture_ns:expr) => {{
        let mut apm = $module::build($settings);
        let mut render_output = silent_block();
        let mut output = silent_block();
        for (i, (render, capture)) in $blocks.iter().enumerate() {
            let input = [render[0].as_slice(), render[1].as_slice()];
            let [l, r] = &mut render_output;
            let start = Instant::now();
            apm.process_render_f32(&input, &mut [l, r]).unwrap();
            let render_time = start.elapsed();
            let input = [capture[0].as_slice(), capture[1].as_slice()];
            let [l, r] = &mut output;
            let start = Instant::now();
            apm.process_capture_f32(&input, &mut [l, r]).unwrap();
            let capture_time = start.elapsed();
            std::hint::black_box(&output);
            if i >= WARM_UP {
                $render_ns.push(render_time.as_nanos() as f64);
                $capture_ns.push(capture_time.as_nanos() as f64);
            }
        }
        assert_eq!(output[0].len(), BLOCK_FRAMES);
    }};
}

fn stats(mut ns: Vec<f64>) -> String {
    ns.sort_by(f64::total_cmp);
    let mean = ns.iter().sum::<f64>() / ns.len() as f64;
    let at = |q: f64| ns[((ns.len() - 1) as f64 * q) as usize] / 1e3;
    format!(
        "median {:6.2}  mean {:6.2}  p99 {:6.2} us",
        at(0.5),
        mean / 1e3,
        at(0.99)
    )
}

/// Medians of each run, to show the spread between runs
fn run_medians(per_run: &[Vec<f64>]) -> String {
    let medians: Vec<String> = per_run
        .iter()
        .map(|run| {
            let mut run = run.clone();
            run.sort_by(f64::total_cmp);
            format!("{:.2}", run[run.len() / 2] / 1e3)
        })
        .collect();
    medians.join(" ")
}

#[test]
#[ignore = "a measurement, run by hand in release"]
fn render_and_capture_per_call() {
    let all = Settings {
        echo: true,
        noise: 2,
        gain_db: 20,
        high_pass_filter: true,
    };
    let echo = Settings {
        echo: true,
        noise: 0,
        gain_db: 0,
        high_pass_filter: true,
    };
    for (name, settings) in [("echo + noise + gain", all), ("echo alone", echo)] {
        for render in [Render::MonoSpeech, Render::StereoSpeech] {
            let blocks = blocks(render);
            let mut upstream_render = vec![Vec::new(); RUNS];
            let mut upstream_capture = vec![Vec::new(); RUNS];
            let mut vendored_render = vec![Vec::new(); RUNS];
            let mut vendored_capture = vec![Vec::new(); RUNS];
            for run in 0..RUNS {
                let upstream_first = run % 2 == 0;
                for turn in 0..2 {
                    if (turn == 0) == upstream_first {
                        time_run!(
                            upstream,
                            settings,
                            blocks,
                            upstream_render[run],
                            upstream_capture[run]
                        );
                    } else {
                        time_run!(
                            vendored,
                            settings,
                            blocks,
                            vendored_render[run],
                            vendored_capture[run]
                        );
                    }
                }
            }
            println!("{name}, {render:?} render, {RUNS} runs x {BLOCKS} blocks:");
            for (call, old, new) in [
                ("render ", &upstream_render, &vendored_render),
                ("capture", &upstream_capture, &vendored_capture),
            ] {
                println!(
                    "  {call}    0.2.0: {}   run medians {}",
                    stats(old.concat()),
                    run_medians(old)
                );
                println!(
                    "  {call} vendored: {}   run medians {}",
                    stats(new.concat()),
                    run_medians(new)
                );
            }
        }
    }
}

/// The vendored copy alone, everything on, stereo render, for a profiler:
///
/// `perf record --call-graph fp target/release/deps/timing-<hash> --ignored vendored_alone`
#[test]
#[ignore = "for a profiler, run by hand in release"]
fn vendored_alone() {
    let settings = Settings {
        echo: true,
        noise: 2,
        gain_db: 20,
        high_pass_filter: true,
    };
    let blocks = blocks(Render::StereoSpeech);
    let mut render_ns = Vec::new();
    let mut capture_ns = Vec::new();
    for _ in 0..RUNS {
        time_run!(vendored, settings, blocks, render_ns, capture_ns);
    }
    println!("render  {}", stats(render_ns));
    println!("capture {}", stats(capture_ns));
}
