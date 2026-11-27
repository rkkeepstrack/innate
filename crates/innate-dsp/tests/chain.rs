use assert_no_alloc::{assert_no_alloc, AllocDisabler};
use innate_dsp::amp::{Amp, AmpParams, Channel};
use innate_dsp::analysis::{db, peak, rms, sine, tone_amplitude};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

const SR: f64 = 48_000.0;

fn amp_with(params: AmpParams) -> Amp {
    let mut amp = Amp::new(SR);
    amp.set_params(&params);
    amp.reset();
    amp
}

fn run(amp: &mut Amp, input: &[f32]) -> Vec<f32> {
    let mut out = input.to_vec();
    for block in out.chunks_mut(256) {
        amp.process_block(block);
    }
    out
}

fn high_gain(channel: Channel) -> AmpParams {
    AmpParams { channel, gain: 1.0, ..AmpParams::default() }
}

/// Harmonic content relative to the fundamental, from the first 20 harmonics.
fn thd(out: &[f32], f0: f64) -> f64 {
    let fundamental = tone_amplitude(out, f0, SR);
    let harmonics: f64 = (2..=20)
        .filter(|k| (*k as f64) * f0 < SR / 2.0)
        .map(|k| tone_amplitude(out, k as f64 * f0, SR).powi(2))
        .sum();
    harmonics.sqrt() / fundamental
}

#[test]
fn silence_in_silence_out() {
    for channel in [Channel::Two, Channel::Four] {
        let mut amp = amp_with(high_gain(channel));
        let out = run(&mut amp, &vec![0.0; 48_000]);
        assert!(db(peak(&out) as f64) < -100.0, "{channel:?}: {} dB", db(peak(&out) as f64));
    }
}

#[test]
fn survives_abuse_without_nans() {
    let mut amp = amp_with(high_gain(Channel::Four));
    let mut input = vec![0.0f32; 24_000];
    for (n, s) in input.iter_mut().enumerate() {
        *s = match n % 4000 {
            0 => 10.0,
            1 => -10.0,
            2..=600 => 10.0 * ((n as f32) * 0.3).sin(),
            _ => 0.0,
        };
    }
    input[100] = f32::NAN;
    input[200] = f32::INFINITY;
    let out = run(&mut amp, &input);
    assert!(out.iter().all(|s| s.is_finite()));
    assert!(peak(&out) <= 2.0);
    // and it still makes sound afterwards
    let out = run(&mut amp, &sine(220.0, SR, 0.2, 24_000));
    assert!(rms(&out[12_000..]) > 0.01);
}

#[test]
fn output_carries_no_dc() {
    let mut amp = amp_with(high_gain(Channel::Two));
    let out = run(&mut amp, &sine(196.0, SR, 0.3, 96_000));
    let tail = &out[48_000..];
    let mean = tail.iter().map(|&s| s as f64).sum::<f64>() / tail.len() as f64;
    assert!(db(mean.abs()) < -60.0, "{} dB", db(mean.abs()));
}

#[test]
fn channel_two_is_clean_at_gain_zero_and_crunchy_at_ten() {
    let play = |gain: f32| {
        let mut amp = amp_with(AmpParams { channel: Channel::Two, gain, master: 0.3, ..AmpParams::default() });
        let out = run(&mut amp, &sine(220.0, SR, 0.05, 96_000));
        thd(&out[48_000..], 220.0)
    };
    let (clean, dirty) = (play(0.0), play(1.0));
    assert!(clean < 0.02, "gain 0: {clean}");
    // the tone stack sits after the distortion, so it shapes how much of it is left to measure
    assert!(dirty > 0.1 && dirty > 10.0 * clean, "gain 10: {dirty}, gain 0: {clean}");
}

#[test]
fn channel_four_is_more_saturated_than_two() {
    let play = |channel: Channel| {
        let mut amp = amp_with(AmpParams { channel, gain: 0.35, master: 0.3, ..AmpParams::default() });
        let out = run(&mut amp, &sine(220.0, SR, 0.02, 96_000));
        thd(&out[48_000..], 220.0)
    };
    let (two, four) = (play(Channel::Two), play(Channel::Four));
    assert!(four > two * 1.2, "II {two} IV {four}");
}

#[test]
fn aliasing_stays_far_below_the_note() {
    let level = alias_level_db(&mut amp_with(high_gain(Channel::Four)));
    assert!(level < -47.0, "worst alias at {level} dB");
}

#[test]
#[ignore = "prints a comparison, run with --ignored --nocapture"]
fn alias_levels_by_oversampling_factor() {
    for factor in [1, 2, 4, 8] {
        let mut amp = Amp::with_oversampling(SR, factor);
        amp.set_params(&high_gain(Channel::Four));
        amp.reset();
        println!("{factor}x: {:.1} dB", alias_level_db(&mut amp));
    }
}

fn alias_level_db(amp: &mut Amp) -> f64 {
    // an awkward frequency, so folded harmonics land between the real ones
    alias_level_at(amp, 1_237.0)
}

fn alias_level_at(amp: &mut Amp, f0: f64) -> f64 {
    let out = run(amp, &sine(f0, SR, 0.3, 144_000));
    let tail = &out[48_000..];
    let fundamental = tone_amplitude(tail, f0, SR);
    let mut worst = 0.0f64;
    for k in (SR / 2.0 / f0) as usize + 1..400 {
        let f = k as f64 * f0;
        let folded = (f % SR).min(SR - f % SR);
        let nearest_harmonic = (folded / f0).round() * f0;
        if folded < 16_000.0 && (folded - nearest_harmonic).abs() > 40.0 {
            worst = worst.max(tone_amplitude(tail, folded, SR));
        }
    }
    db(worst / fundamental)
}

#[test]
#[ignore = "prints a comparison, run with --ignored --nocapture"]
fn alias_levels_with_the_back_end_cranked() {
    let loud = AmpParams { volume: 1.0, master: 1.0, ..high_gain(Channel::Four) };
    let settings = [
        ("Gain 10, rest default", high_gain(Channel::Four)),
        ("+ Volume 10", AmpParams { volume: 1.0, ..high_gain(Channel::Four) }),
        ("+ Master 10", AmpParams { master: 1.0, ..high_gain(Channel::Four) }),
        ("+ Volume and Master 10", loud),
        ("+ Treble and Presence 10 too", AmpParams { treble: 1.0, presence: 1.0, ..loud }),
    ];
    for f0 in [1_237.0, 4_993.0] {
        println!("note at {f0} Hz: worst alias, everything at 8x / front 2x and back 4x");
        for (name, params) in settings {
            let level = |front, back| {
                let mut amp = Amp::with_section_rates(SR, 8, front, back);
                amp.set_params(&params);
                amp.reset();
                alias_level_at(&mut amp, f0)
            };
            println!("  {name:<30} {:6.1} dB / {:6.1} dB", level(8, 8), level(2, 4));
        }
    }
}

#[test]
fn processing_never_allocates() {
    let mut amp = amp_with(high_gain(Channel::Four));
    let mut block = sine(110.0, SR, 0.3, 512);
    assert_no_alloc(|| {
        amp.process_block(&mut block);
        amp.set_params(&AmpParams { channel: Channel::Two, treble: 0.9, ..AmpParams::default() });
        amp.process_block(&mut block);
    });
}

#[test]
fn switching_channels_does_not_click() {
    let mut amp = amp_with(AmpParams { gain: 0.5, ..AmpParams::default() });
    let input = sine(110.0, SR, 0.2, 48_000);
    let mut out = run(&mut amp, &input[..24_000]);
    amp.set_params(&AmpParams { channel: Channel::Four, gain: 0.5, ..AmpParams::default() });
    out.extend(run(&mut amp, &input[24_000..]));
    let before = out[12_000..24_000].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    let during = out[24_000..26_000].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    let after = out[36_000..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(during <= before.max(after) * 1.5 + 0.01, "step {during} vs normal {before} / {after}");
    assert!(rms(&out[36_000..]) > 0.01);
}

#[test]
fn turning_knobs_while_playing_stays_smooth() {
    let mut amp = amp_with(AmpParams { gain: 0.2, ..AmpParams::default() });
    let input = sine(110.0, SR, 0.05, 48_000);
    let mut out = run(&mut amp, &input[..24_000]);
    amp.set_params(&AmpParams { gain: 0.2, volume: 1.0, master: 0.9, treble: 1.0, bass: 0.0, ..AmpParams::default() });
    out.extend(run(&mut amp, &input[24_000..]));
    let jump = out[24_000..24_100].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    let later = out[40_000..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(jump <= later * 1.5 + 0.01, "jump {jump} vs settled {later}");
}

#[test]
fn reports_latency_for_each_rate() {
    assert!(Amp::new(48_000.0).latency_samples() > 0);
    assert!(Amp::new(96_000.0).latency_samples() > 0);
    assert!(Amp::new(192_000.0).latency_samples() > 0);
}

#[test]
fn cab_convolution_and_ir_swaps_never_allocate() {
    use innate_dsp::cab::{Cab, PreparedIr};
    let ir: Vec<f32> = (0..9600).map(|n| ((n * 7919 % 1000) as f32 / 500.0 - 1.0) * (-(n as f32) / 800.0).exp()).collect();
    let (first, second) = (PreparedIr::new(&ir).unwrap(), PreparedIr::new(&ir[..4000]).unwrap());
    let mut cab = Cab::new(SR);
    let mut block = sine(110.0, SR, 0.3, 512);
    let mut second = Some(second);
    assert_no_alloc(|| {
        cab.swap(Some(first)).ok().unwrap();
        for _ in 0..8 {
            cab.process_block(&mut block);
        }
        cab.swap(second.take()).ok().unwrap();
        for _ in 0..8 {
            cab.process_block(&mut block);
        }
        cab.set_enabled(false);
        cab.process_block(&mut block);
    });
    assert!(block.iter().all(|s| s.is_finite()));
    assert!(cab.take_retired().is_some());
}
