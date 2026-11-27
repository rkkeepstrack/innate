//! Compares recordings of the same performance: level, spectrum balance and how the level moves.
//! usage: compare reference.wav candidate.wav [more candidates...]

use rustfft::{num_complex::Complex, FftPlanner};
use innate_dsp::analysis::{db, peak, rms};
use std::path::Path;

const FFT: usize = 8192;
/// Third-octave band centres.
const BANDS: [f64; 26] = [
    50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0,
    2500.0, 3150.0, 4000.0, 5000.0, 6300.0, 8000.0, 10_000.0, 12_500.0, 16_000.0,
];
const WINDOW_SECONDS: f64 = 0.05;

struct Take {
    name: String,
    audio: Vec<f32>,
    sr: f64,
}

/// Average power per third-octave band, in dB.
fn spectrum(x: &[f32], sr: f64) -> Vec<f64> {
    let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT);
    let mut power = vec![0.0f64; FFT / 2];
    let mut frames = 0.0f64;
    for frame in x.windows(FFT).step_by(FFT / 2) {
        let mut buf: Vec<Complex<f32>> = frame
            .iter()
            .enumerate()
            .map(|(i, s)| Complex::new(s * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos()), 0.0))
            .collect();
        fft.process(&mut buf);
        for (p, c) in power.iter_mut().zip(&buf) {
            *p += c.norm_sqr() as f64;
        }
        frames += 1.0;
    }
    BANDS
        .iter()
        .map(|centre| {
            let (lo, hi) = (centre / 2f64.powf(1.0 / 6.0), centre * 2f64.powf(1.0 / 6.0));
            let (lo, hi) = ((lo * FFT as f64 / sr) as usize, ((hi * FFT as f64 / sr) as usize).min(FFT / 2 - 1));
            let sum: f64 = power[lo..=hi.max(lo)].iter().sum();
            10.0 * (sum / frames.max(1.0) / (FFT as f64).powi(2)).max(1e-30).log10()
        })
        .collect()
}

/// Level in dB of consecutive 50 ms windows.
fn envelope(x: &[f32], sr: f64) -> Vec<f64> {
    x.chunks((WINDOW_SECONDS * sr) as usize).map(|w| db(rms(w))).collect()
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn main() {
    let takes: Vec<Take> = std::env::args()
        .skip(1)
        .map(|arg| {
            let (audio, sr) = innate_dsp::ir::read_left_channel(Path::new(&arg), f64::INFINITY).unwrap_or_else(|e| {
                eprintln!("{arg}: {e}");
                std::process::exit(2)
            });
            let name = Path::new(&arg).file_stem().unwrap().to_string_lossy().into_owned();
            Take { name, audio, sr }
        })
        .collect();
    if takes.len() < 2 {
        eprintln!("usage: compare reference.wav candidate.wav [more candidates...]");
        std::process::exit(2);
    }

    println!("{:<30} {:>7} {:>7} {:>6} | level of 50 ms windows: {:>6} {:>6} {:>6} {:>7}", "", "peak", "rms", "crest", "p10", "p50", "p90", "p90-p10");
    for t in &takes {
        let mut env = envelope(&t.audio, t.sr);
        env.sort_by(f64::total_cmp);
        let (p10, p50, p90) = (percentile(&env, 0.1), percentile(&env, 0.5), percentile(&env, 0.9));
        let (pk, r) = (db(peak(&t.audio) as f64), db(rms(&t.audio)));
        println!("{:<30} {pk:7.1} {r:7.1} {:6.1} | {:>30.1} {p50:6.1} {p90:6.1} {:7.1}", t.name, pk - r, p10, p90 - p10);
    }

    let reference = &takes[0];
    let ref_spectrum = spectrum(&reference.audio, reference.sr);
    let ref_level = db(rms(&reference.audio));
    let ref_env = envelope(&reference.audio, reference.sr);
    for t in &takes[1..] {
        let offset = db(rms(&t.audio)) - ref_level;
        println!("\n{} against {} (level-matched, candidate is {offset:+.1} dB)", t.name, reference.name);
        let spec = spectrum(&t.audio, t.sr);
        let (mut squares, mut worst) = (0.0, 0.0f64);
        for ((centre, r), c) in BANDS.iter().zip(&ref_spectrum).zip(&spec) {
            let diff = c - offset - r;
            squares += diff * diff;
            worst = worst.max(diff.abs());
            let bar = "#".repeat((diff.abs().min(30.0)) as usize);
            println!("  {centre:>6.0} Hz {diff:+6.1} dB  {}{bar}", if diff < 0.0 { "-" } else { "+" });
        }
        // where the reference is quiet (tails, gaps), does the candidate fall away more or less?
        let env = envelope(&t.audio, t.sr);
        let mut loud = Vec::new();
        let mut quiet = Vec::new();
        let median = {
            let mut sorted = ref_env.clone();
            sorted.sort_by(f64::total_cmp);
            percentile(&sorted, 0.5)
        };
        for (r, c) in ref_env.iter().zip(&env) {
            if *r > median - 20.0 {
                (if *r >= median { &mut loud } else { &mut quiet }).push(c - offset - r);
            }
        }
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        // how far the level strays from the reference's from one window to the next
        let all: Vec<f64> = loud.iter().chain(&quiet).copied().collect();
        let centre = mean(&all);
        let tracking = (all.iter().map(|d| (d - centre).powi(2)).sum::<f64>() / all.len().max(1) as f64).sqrt();
        let crest = |x: &[f32]| db(peak(x) as f64) - db(rms(x));
        println!(
            "  score: balance {:.2} dB rms, worst band {worst:.1} dB, crest {:+.1} dB, level {offset:+.1} dB, tracking {tracking:.2} dB",
            (squares / BANDS.len() as f64).sqrt(),
            crest(&t.audio) - crest(&reference.audio),
        );
        println!("  level against the reference: {:+.1} dB in its loud half, {:+.1} dB in its quiet half", mean(&loud), mean(&quiet));
        // only means something for two renders of the same input through nearly the same amp
        let residual = |a: &[f32], b: &[f32]| {
            let diff: f64 = a.iter().zip(b).map(|(x, y)| ((x - y) as f64).powi(2)).sum();
            let signal: f64 = a.iter().map(|x| (*x as f64).powi(2)).sum();
            (signal > 0.0).then(|| 10.0 * (diff / signal).max(1e-30).log10())
        };
        let window = (0.01 * t.sr) as usize;
        let worst = reference
            .audio
            .chunks(window)
            .zip(t.audio.chunks(window))
            .filter(|(r, _)| db(rms(r)) > ref_level - 30.0)
            .filter_map(|(r, c)| residual(r, c))
            .fold(f64::MIN, f64::max);
        if let Some(overall) = residual(&reference.audio, &t.audio) {
            println!("  subtracted from the reference, sample by sample: {overall:.1} dB left overall, {worst:.1} dB in the worst 10 ms");
        }
    }
}
