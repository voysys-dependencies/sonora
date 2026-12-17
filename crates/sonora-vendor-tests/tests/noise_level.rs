//! A new noise suppression level is taken by the suppressor there is (vendored copy), where
//! 0.2.0 made a new suppressor that learnt the noise anew. Checked here:
//!
//! - after the change the output becomes what a suppressor made at the new level gives,
//!   once it has adapted: the difference to one made at the new level from the start dies
//!   away;
//! - the echo canceller goes on as it was (it keeps what it has learnt, as in 0.2.0);
//! - right after the change, the vendored output is not the restart that 0.2.0 has.
//!
//! The default run takes every transition for noise suppression alone and three with the
//! echo canceller and gain; `full_a_new_level_becomes_the_level_after_adapting` (ignored,
//! `-- --ignored full_`) takes all.

use sonora_vendor_tests::{
    BLOCKS_PER_SECOND, Driver, Settings,
    signals::{Mics, Near, Render, Room, Segment},
    silent_block,
};

sonora_vendor_tests::define_engine!(vendored, sonora);
sonora_vendor_tests::define_engine!(upstream, sonora_upstream);

/// Speech and a steady background, with double talk, mono and stereo
fn segments(seconds: f32) -> Vec<Segment> {
    let mut all = Vec::new();
    let mut total = 0.0;
    while total < seconds {
        all.push(Segment::new(
            2.0,
            Render::MonoSpeech,
            Near::Quiet,
            Mics::Stereo,
        ));
        all.push(Segment::new(
            2.0,
            Render::MonoSpeech,
            Near::Talker,
            Mics::Mono,
        ));
        all.push(Segment::new(
            1.0,
            Render::Silence,
            Near::Talker,
            Mics::Stereo,
        ));
        total += 5.0;
    }
    all
}

/// The echo canceller's statistics: echo return loss, its enhancement, delay
type Stats = (Option<f64>, Option<f64>, Option<i32>);

/// Output blocks, and the echo canceller's statistics per block
fn run<D: Driver>(
    mut driver: D,
    change: Option<(usize, Settings)>,
    seconds: f32,
    stats: impl Fn(&D) -> Stats,
) -> (Vec<[Vec<f32>; 2]>, Vec<Stats>) {
    let mut room = Room::new(21);
    let mut outputs = Vec::new();
    let mut statistics = Vec::new();
    let mut output = silent_block();
    let mut block = 0;
    for segment in segments(seconds) {
        for _ in 0..segment.blocks() {
            if let Some((at, settings)) = change
                && at == block
            {
                driver.configure(settings);
            }
            let (render, capture) = room.next(segment.render, segment.near, segment.mics);
            driver.process_render(&render);
            driver.process_capture(&capture, &mut output);
            outputs.push(output.clone());
            statistics.push(stats(&driver));
            block += 1;
        }
    }
    (outputs, statistics)
}

fn vendored_stats(engine: &vendored::Engine) -> Stats {
    let s = engine.apm.as_ref().unwrap().statistics();
    (
        s.echo_return_loss,
        s.echo_return_loss_enhancement,
        s.delay_ms,
    )
}

fn upstream_stats(engine: &upstream::Engine) -> Stats {
    let s = engine.apm.as_ref().unwrap().statistics();
    (
        s.echo_return_loss,
        s.echo_return_loss_enhancement,
        s.delay_ms,
    )
}

/// The largest difference per second, relative to the largest sample of `b` in that second
fn relative_difference_per_second(a: &[[Vec<f32>; 2]], b: &[[Vec<f32>; 2]]) -> Vec<f32> {
    a.chunks(BLOCKS_PER_SECOND)
        .zip(b.chunks(BLOCKS_PER_SECOND))
        .map(|(a, b)| {
            let mut difference = 0.0f32;
            let mut peak = 0.0f32;
            for (a, b) in a.iter().zip(b) {
                for channel in 0..2 {
                    for (x, y) in a[channel].iter().zip(&b[channel]) {
                        difference = difference.max((x - y).abs());
                        peak = peak.max(y.abs());
                    }
                }
            }
            difference / peak.max(1e-9)
        })
        .collect()
}

fn settings(echo: bool, noise: u8, gain_db: u8) -> Settings {
    Settings {
        echo,
        noise,
        gain_db,
        high_pass_filter: true,
    }
}

/// The largest of the per-second differences in `range`
fn worst(difference: &[f32], range: std::ops::Range<usize>) -> f32 {
    difference[range].iter().copied().fold(0.0, f32::max)
}

/// Every transition of the level for noise suppression alone; with the echo canceller and
/// the gain, the largest steps up and down and one in between
#[test]
fn a_new_level_becomes_the_level_after_adapting() {
    let mut cases = Vec::new();
    for from in 1..=4 {
        for to in (1..=4).filter(|&to| to != from) {
            cases.push((false, 0, from, to));
        }
    }
    for (from, to) in [(1, 4), (4, 1), (2, 3)] {
        cases.push((true, 20, from, to));
    }
    transitions(cases);
}

/// As `a_new_level_becomes_the_level_after_adapting`, every transition in both
#[test]
#[ignore = "long; run with --ignored full_"]
fn full_a_new_level_becomes_the_level_after_adapting() {
    let mut cases = Vec::new();
    for (echo, gain_db) in [(false, 0), (true, 20)] {
        for from in 1..=4 {
            for to in (1..=4).filter(|&to| to != from) {
                cases.push((echo, gain_db, from, to));
            }
        }
    }
    transitions(cases);
}

/// `(echo, gain_db, from, to)`
fn transitions(cases: Vec<(bool, u8, u8, u8)>) {
    const CHANGE_AT: usize = 5 * BLOCKS_PER_SECOND;
    const SECONDS: f32 = 70.0;
    let lines: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = cases
            .into_iter()
            .map(|(echo, gain_db, from, to)| {
                scope.spawn(move || {
                    let change = Some((CHANGE_AT, settings(echo, to, gain_db)));
                    let (changed, changed_stats) = run(
                        vendored::Engine::new(settings(echo, from, gain_db)),
                        change,
                        SECONDS,
                        vendored_stats,
                    );
                    let (made_at_new_level, _) = run(
                        vendored::Engine::new(settings(echo, to, gain_db)),
                        None,
                        SECONDS,
                        vendored_stats,
                    );
                    let (unchanged, unchanged_stats) = run(
                        vendored::Engine::new(settings(echo, from, gain_db)),
                        None,
                        SECONDS,
                        vendored_stats,
                    );
                    let (restarted, _) = run(
                        upstream::Engine::new(settings(echo, from, gain_db)),
                        change,
                        SECONDS,
                        upstream_stats,
                    );
                    let (upstream_at_new_level, _) = run(
                        upstream::Engine::new(settings(echo, to, gain_db)),
                        None,
                        SECONDS,
                        upstream_stats,
                    );

                    // Before the change all are the same; made at the new level, the
                    // vendored copy is 0.2.0 bit for bit
                    assert_eq!(changed[..CHANGE_AT], unchanged[..CHANGE_AT]);
                    assert_eq!(changed[..CHANGE_AT], restarted[..CHANGE_AT]);
                    assert_eq!(made_at_new_level, upstream_at_new_level);

                    // The level took effect, and was not a restart
                    assert_ne!(changed[CHANGE_AT..], unchanged[CHANGE_AT..]);
                    assert_ne!(changed[CHANGE_AT], restarted[CHANGE_AT]);

                    // The echo canceller runs before the noise suppressor and goes on as it
                    // was: the same statistics as without the change, block for block
                    assert_eq!(changed_stats, unchanged_stats);

                    let vendored = relative_difference_per_second(
                        &changed[CHANGE_AT..],
                        &made_at_new_level[CHANGE_AT..],
                    );
                    let upstream = relative_difference_per_second(
                        &restarted[CHANGE_AT..],
                        &made_at_new_level[CHANGE_AT..],
                    );
                    let seconds = vendored.len();
                    // Dies away: below -100 dB of the signal in the last 10 s (55 to 65 s after the
                    // change). It does not die away steadily: decisions of the suppressor that
                    // go the other way bring the difference back to -55 dB as late as 25 s
                    // after the change. On x86-64 Linux the output is that of the suppressor
                    // made at the new level bit for bit from 27 to 41 s after the change on.
                    let tail = seconds - 10..seconds;
                    let worst_in_tail = worst(&vendored, tail.clone());
                    assert!(
                        worst_in_tail < 1e-5,
                        "echo {echo}, level {from} -> {to}: still {worst_in_tail:e} after {} s",
                        tail.start
                    );
                    let identical_from = vendored
                        .iter()
                        .rposition(|&difference| difference != 0.0)
                        .map_or(0, |second| second + 1);
                    let db = |x: f32| 20.0 * x.max(1e-12).log10();
                    format!(
                        "echo {echo:5}, gain {gain_db:2}, level {from} -> {to}: difference to a suppressor made at level {to}, worst in s 0-1 / 1-5 / 5-15 / 25-35 / {}-{} after the change: vendored {:6.1} / {:6.1} / {:6.1} / {:6.1} / {:6.1} dB, the same bit for bit from s {identical_from}; 0.2.0 (new suppressor) {:6.1} / {:6.1} / {:6.1} / {:6.1} / {:6.1} dB",
                        tail.start,
                        tail.end,
                        db(worst(&vendored, 0..1)),
                        db(worst(&vendored, 1..5)),
                        db(worst(&vendored, 5..15)),
                        db(worst(&vendored, 25..35)),
                        db(worst_in_tail),
                        db(worst(&upstream, 0..1)),
                        db(worst(&upstream, 1..5)),
                        db(worst(&upstream, 5..15)),
                        db(worst(&upstream, 25..35)),
                        db(worst(&upstream, tail.clone())),
                    )
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for line in lines {
        println!("{line}");
    }
}
