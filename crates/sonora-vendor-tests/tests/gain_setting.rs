//! A gain set with `set_capture_fixed_post_gain` no longer makes the next `apply_config`
//! rebuild gain controller 2 and reset its limiter (vendored copy). In 0.2.0 the setter
//! wrote the gain into the configuration, so any later `apply_config` saw a difference.

use sonora_vendor_tests::{
    Settings,
    signals::{Mics, Near, Render, Room},
    silent_block,
};

sonora_vendor_tests::define_engine!(vendored, sonora);
sonora_vendor_tests::define_engine!(upstream, sonora_upstream);

const SETTINGS: Settings = Settings {
    echo: true,
    noise: 2,
    gain_db: 30,
    high_pass_filter: true,
};

/// Output blocks, with `between` called before every seventh block from 3 s to 6 s. (A
/// limiter reset changes the output only while the limiter's level estimate is decaying, so
/// output alone may not show that the gain controller was kept; `no_allocation.rs` checks
/// that no new one is made.)
macro_rules! run {
    ($module:ident, $between:expr) => {{
        let mut apm = $module::build(SETTINGS);
        let mut room = Room::new(9);
        let mut outputs = Vec::new();
        for block in 0..800 {
            if (300..600).contains(&block) && block % 7 == 0 {
                $between(&mut *apm);
            }
            let (render, capture) = room.next(Render::MonoSpeech, Near::Talker, Mics::Stereo);
            let mut render_output = silent_block();
            let [l, r] = &mut render_output;
            apm.process_render_f32(&[&render[0], &render[1]], &mut [l, r])
                .unwrap();
            let mut output = silent_block();
            let [l, r] = &mut output;
            apm.process_capture_f32(&[&capture[0], &capture[1]], &mut [l, r])
                .unwrap();
            outputs.push(output);
        }
        (outputs, apm)
    }};
}

#[test]
fn apply_config_keeps_a_gain_set_at_run_time() {
    // The application's way: the same configuration again, then the gain again
    let (reapplied, apm) = run!(vendored, |apm: &mut sonora::AudioProcessing| {
        apm.apply_config(vendored::config(SETTINGS));
        apm.set_capture_fixed_post_gain(30.0);
    });
    let (untouched, _) = run!(vendored, |_: &mut sonora::AudioProcessing| {});
    assert!(
        reapplied == untouched,
        "the gain controller was made anew or its limiter reset"
    );
    // The configuration says what is set, as in 0.2.0
    assert_eq!(
        apm.config()
            .gain_controller2
            .as_ref()
            .unwrap()
            .fixed_digital
            .gain_db,
        30.0
    );

    // Without setting the gain again: it stays
    let (reapplied_only, _) = run!(vendored, |apm: &mut sonora::AudioProcessing| {
        apm.apply_config(vendored::config(SETTINGS));
    });
    assert!(reapplied_only == untouched);

    // 0.2.0 made the gain controller anew at 0 dB, then ramped to 30 dB
    let (upstream_reapplied, _) = run!(upstream, |apm: &mut sonora_upstream::AudioProcessing| {
        apm.apply_config(upstream::config(SETTINGS));
        apm.set_capture_fixed_post_gain(30.0);
    });
    let (upstream_untouched, _) = run!(upstream, |_: &mut sonora_upstream::AudioProcessing| {});
    assert!(upstream_untouched == untouched);
    assert!(upstream_reapplied != upstream_untouched);
}

/// A change of the gain controller's configuration itself still makes it anew, as in 0.2.0
#[test]
fn a_new_gain_controller_configuration_still_rebuilds() {
    let change = |config: &mut sonora::Config| {
        config
            .gain_controller2
            .as_mut()
            .unwrap()
            .fixed_digital
            .gain_db = 6.0;
    };
    let (vendored_outputs, _) = run!(vendored, |apm: &mut sonora::AudioProcessing| {
        let mut config = vendored::config(SETTINGS);
        change(&mut config);
        apm.apply_config(config);
    });
    let (upstream_outputs, _) = run!(upstream, |apm: &mut sonora_upstream::AudioProcessing| {
        let mut config = upstream::config(SETTINGS);
        config
            .gain_controller2
            .as_mut()
            .unwrap()
            .fixed_digital
            .gain_db = 6.0;
        apm.apply_config(config);
    });
    assert!(vendored_outputs == upstream_outputs);
}

/// A configuration that says the gain set at run time is no change, as in 0.2.0: the gain
/// controller and its limiter stay. A near-end talker at 40 dB, without noise suppression,
/// keeps the limiter compressing, so that a new limiter (which starts from a scaling factor
/// of 1) shows in the output.
#[test]
fn a_configuration_with_the_gain_set_at_run_time_is_no_change() {
    const LOUD: Settings = Settings {
        gain_db: 40,
        noise: 0,
        ..SETTINGS
    };
    macro_rules! loud {
        ($module:ident, $apply_at:expr) => {{
            let mut apm = $module::build(LOUD);
            let mut room = Room::new(9);
            let mut outputs = Vec::new();
            for block in 0..500 {
                if Some(block) == $apply_at {
                    let mut config = $module::config(LOUD);
                    config
                        .gain_controller2
                        .as_mut()
                        .unwrap()
                        .fixed_digital
                        .gain_db = 40.0;
                    apm.apply_config(config);
                }
                let (render, capture) = room.next(Render::MonoSpeech, Near::Talker, Mics::Stereo);
                let mut render_output = silent_block();
                let [l, r] = &mut render_output;
                apm.process_render_f32(&[&render[0], &render[1]], &mut [l, r])
                    .unwrap();
                let mut output = silent_block();
                let [l, r] = &mut output;
                apm.process_capture_f32(&[&capture[0], &capture[1]], &mut [l, r])
                    .unwrap();
                outputs.push(output);
            }
            (outputs, apm)
        }};
    }
    let (untouched, _) = loud!(vendored, None::<usize>);
    // The limiter is at work
    assert!(
        untouched[300..]
            .iter()
            .flatten()
            .flatten()
            .any(|x| x.abs() > 0.99)
    );
    // At many points: a new limiter shows only where the old one was compressing
    let mut last = None;
    for apply_at in (300..500).step_by(10) {
        let (vendored_outputs, apm) = loud!(vendored, Some(apply_at));
        let (upstream_outputs, upstream_apm) = loud!(upstream, Some(apply_at));
        assert!(vendored_outputs == upstream_outputs, "at {apply_at}");
        assert!(vendored_outputs == untouched, "at {apply_at}");
        last = Some((apm, upstream_apm));
    }
    let (apm, upstream_apm) = last.unwrap();
    let gain = |gc2: Option<&sonora::config::GainController2>| gc2.unwrap().fixed_digital.gain_db;
    assert_eq!(gain(apm.config().gain_controller2.as_ref()), 40.0);
    assert_eq!(
        upstream_apm
            .config()
            .gain_controller2
            .as_ref()
            .unwrap()
            .fixed_digital
            .gain_db,
        40.0
    );
}
