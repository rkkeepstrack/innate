//! Runs a WAV file or a built-in test signal through the amp, for tuning and measuring.

use rustfft::{num_complex::Complex, FftPlanner};
use innate_dsp::amp::{Amp, AmpParams, Channel, STAGE_NAMES};
use innate_dsp::analysis::{db, peak, rms};
use innate_dsp::cab::{Cab, PreparedIr};
use std::path::PathBuf;

const USAGE: &str = "usage: innate-render [--in file.wav | --signal chord|mute|lead|sine|sweep] [--out file.wav]
       [--channel 2|4] [--gain 0-10] [--bass] [--mid] [--treble] [--volume] [--master]
       [--presence] [--deep] [--input-db dB] [--gate dB] [--output-db dB] [--ir cab.wav] [--sr 48000]
       [--level dBFS-peak] [--analyze]";

struct Args {
    input: Option<PathBuf>,
    signal: String,
    out: Option<PathBuf>,
    ir: Option<PathBuf>,
    sr: f64,
    level_db: f64,
    analyze: bool,
    params: AmpParams,
}

fn parse() -> Args {
    let mut a = Args {
        input: None,
        signal: "chord".into(),
        out: None,
        ir: None,
        sr: 48_000.0,
        level_db: -9.0,
        analyze: false,
        params: AmpParams::default(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        if flag == "--analyze" {
            a.analyze = true;
            continue;
        }
        let Some(v) = it.next() else { die(&format!("{flag} needs a value")) };
        let num = || v.parse::<f32>().unwrap_or_else(|_| die(&format!("{flag}: not a number: {v}")));
        let knob = || (num() / 10.0).clamp(0.0, 1.0);
        match flag.as_str() {
            "--in" => a.input = Some(v.clone().into()),
            "--signal" => a.signal = v.clone(),
            "--out" => a.out = Some(v.clone().into()),
            "--ir" => a.ir = Some(v.clone().into()),
            "--sr" => a.sr = num() as f64,
            "--level" => a.level_db = num() as f64,
            "--channel" => a.params.channel = if v == "4" { Channel::Four } else { Channel::Two },
            "--gain" => a.params.gain = knob(),
            "--bass" => a.params.bass = knob(),
            "--mid" => a.params.mid = knob(),
            "--treble" => a.params.treble = knob(),
            "--volume" => a.params.volume = knob(),
            "--master" => a.params.master = knob(),
            "--presence" => a.params.presence = knob(),
            "--deep" => a.params.deep = knob(),
            "--gate" => a.params.gate_db = Some(num()),
            "--input-db" => a.params.input_db = num(),
            "--output-db" => a.params.output_db = num(),
            _ => die(&format!("unknown option {flag}")),
        }
    }
    a
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}\n{USAGE}");
    std::process::exit(2)
}

/// Karplus-Strong string: close enough to a pickup signal to see how the amp reacts to one.
fn pluck(freq: f64, sr: f64, seconds: f64, damping: f32, seed: u32) -> Vec<f32> {
    let period = (sr / freq).round() as usize;
    let mut rng = seed.wrapping_mul(2654435761).max(1);
    let mut line: Vec<f32> = (0..period)
        .map(|_| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng as f32 / u32::MAX as f32 * 2.0 - 1.0
        })
        .collect();
    // a pick doesn't excite the string with white noise
    for _ in 0..3 {
        let mut prev = 0.0;
        for s in line.iter_mut() {
            prev += 0.45 * (*s - prev);
            *s = prev;
        }
    }
    let mut out = Vec::with_capacity((sr * seconds) as usize);
    let mut i = 0;
    for _ in 0..(sr * seconds) as usize {
        let next = (i + 1) % period;
        let y = line[i];
        line[i] = damping * 0.5 * (line[i] + line[next]);
        out.push(y);
        i = next;
    }
    out
}

fn mix(parts: &[Vec<f32>]) -> Vec<f32> {
    let len = parts.iter().map(Vec::len).max().unwrap_or(0);
    (0..len).map(|n| parts.iter().map(|p| p.get(n).copied().unwrap_or(0.0)).sum()).collect()
}

fn signal(name: &str, sr: f64) -> Vec<f32> {
    match name {
        // E5 power chord, left ringing
        "chord" => mix(&[pluck(82.41, sr, 3.0, 0.9992, 1), pluck(123.47, sr, 3.0, 0.9992, 2), pluck(164.81, sr, 3.0, 0.999, 3)]),
        // palm-muted eighths on the low E at 180 bpm
        "mute" => {
            let hit = mix(&[pluck(82.41, sr, 0.1667, 0.985, 1), pluck(123.47, sr, 0.1667, 0.985, 2)]);
            (0..12).flat_map(|_| hit.clone()).collect()
        }
        "lead" => pluck(659.26, sr, 3.0, 0.9996, 4),
        "sine" => innate_dsp::analysis::sine(220.0, sr, 1.0, (sr * 2.0) as usize),
        "sweep" => {
            let len = (sr * 4.0) as usize;
            let mut phase = 0.0f64;
            (0..len)
                .map(|n| {
                    let f = 40.0 * (10_000.0f64 / 40.0).powf(n as f64 / len as f64);
                    phase += std::f64::consts::TAU * f / sr;
                    phase.sin() as f32
                })
                .collect()
        }
        _ => die(&format!("unknown signal {name}")),
    }
}

fn band_levels(x: &[f32], sr: f64) -> Vec<(String, f64)> {
    let n = x.len().next_power_of_two() / 2;
    let n = n.max(1024).min(x.len().next_power_of_two());
    let mut buf: Vec<Complex<f32>> = (0..n)
        .map(|i| {
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
            Complex::new(x.get(i).copied().unwrap_or(0.0) * w, 0.0)
        })
        .collect();
    FftPlanner::new().plan_fft_forward(n).process(&mut buf);
    let edges = [20.0, 80.0, 160.0, 320.0, 640.0, 1250.0, 2500.0, 5000.0, 10_000.0, 20_000.0];
    edges
        .windows(2)
        .map(|e| {
            let (lo, hi) = ((e[0] * n as f64 / sr) as usize, ((e[1] * n as f64 / sr) as usize).min(n / 2));
            let energy: f64 = buf[lo..hi.max(lo)].iter().map(|c| c.norm_sqr() as f64).sum();
            (format!("{:>5.0}-{:<5.0} Hz", e[0], e[1]), 10.0 * (energy / (n as f64 * n as f64) * 8.0).max(1e-20).log10())
        })
        .collect()
}

fn main() {
    let args = parse();
    let (mut audio, sr) = match &args.input {
        Some(path) => innate_dsp::ir::read_left_channel(path, f64::INFINITY).unwrap_or_else(|e| die(&format!("{}: {e}", path.display()))),
        None => {
            let mut s = signal(&args.signal, args.sr);
            let scale = 10f32.powf(args.level_db as f32 / 20.0) / peak(&s).max(1e-9);
            s.iter_mut().for_each(|v| *v *= scale);
            (s, args.sr)
        }
    };
    let input_rms = rms(&audio);

    let mut amp = Amp::new(sr);
    amp.set_params(&args.params);
    amp.reset();
    let mut cab = Cab::new(sr);
    if let Some(path) = &args.ir {
        let ir = innate_dsp::ir::load(path, sr).unwrap_or_else(|e| die(&e.to_string()));
        cab.swap(Some(PreparedIr::new(&ir).unwrap_or_else(|e| die(&e)))).ok();
        // let the fade-in from dry finish before the audio starts
        cab.process_block(&mut vec![0.0; (sr * 0.05) as usize]);
    }

    let started = std::time::Instant::now();
    for block in audio.chunks_mut(256) {
        amp.process_block(block);
        cab.process_block(block);
    }
    let elapsed = started.elapsed().as_secs_f64();

    if args.analyze {
        println!("input  rms {:6.1} dBFS", db(input_rms));
        println!("output rms {:6.1} dBFS  peak {:6.1} dBFS  crest {:4.1} dB", db(rms(&audio)), db(peak(&audio) as f64), db(peak(&audio) as f64 / rms(&audio)));
        println!("cpu    {:.1}% of real time ({}x oversampling at {} Hz)", 100.0 * elapsed / (audio.len() as f64 / sr), amp.oversampling(), sr);
        for (name, v) in STAGE_NAMES.iter().zip(amp.take_stage_peaks()) {
            println!("  {name:<13} peak {v:8.2}");
        }
        let middle = &audio[audio.len() / 8..];
        for (band, level) in band_levels(middle, sr) {
            println!("  {band} {level:6.1} dB");
        }
    }

    if let Some(path) = &args.out {
        let spec = hound::WavSpec { channels: 1, sample_rate: sr as u32, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap_or_else(|e| die(&e.to_string()));
        for s in &audio {
            w.write_sample((s.clamp(-1.0, 1.0) * 8_388_607.0) as i32).unwrap();
        }
        w.finalize().unwrap();
    }
}
