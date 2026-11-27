//! Measurement helpers shared by the tests and the render tool.

use std::f64::consts::TAU;

pub fn sine(freq: f64, sr: f64, amp: f32, len: usize) -> Vec<f32> {
    (0..len)
        .map(|n| amp * (TAU * freq * n as f64 / sr).sin() as f32)
        .collect()
}

pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, &s| m.max(s.abs()))
}

pub fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

/// Amplitude of the `freq` component, Hann-windowed so leakage from strong neighbours stays low.
pub fn tone_amplitude(x: &[f32], freq: f64, sr: f64) -> f64 {
    let n = x.len() as f64;
    let (mut re, mut im, mut wsum) = (0.0, 0.0, 0.0);
    for (i, &s) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (TAU * i as f64 / n).cos();
        let ph = TAU * freq * i as f64 / sr;
        re += w * s as f64 * ph.cos();
        im -= w * s as f64 * ph.sin();
        wsum += w;
    }
    2.0 * (re * re + im * im).sqrt() / wsum
}

/// Gain in dB a block applies to a steady sine, measured after it has settled.
pub fn sine_gain_db(freq: f64, sr: f64, amp: f32, mut f: impl FnMut(f32) -> f32) -> f64 {
    let len = (sr * 0.5) as usize;
    let input = sine(freq, sr, amp, len);
    let out: Vec<f32> = input.iter().map(|&s| f(s)).collect();
    let tail = len / 2;
    db(tone_amplitude(&out[tail..], freq, sr) / tone_amplitude(&input[tail..], freq, sr))
}
