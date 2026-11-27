//! Reads a cabinet impulse response from a WAV file and gets it into shape for the convolver.

use std::f64::consts::PI;
use std::fmt;
use std::path::Path;

const MAX_IR_SECONDS: f64 = 0.2;
/// Somebody will pick a whole song by accident; this much is enough to find an IR behind its leading silence.
const MAX_READ_SECONDS: f64 = 2.0;
const FADE_OUT_SECONDS: f64 = 0.005;
/// Half-width of the resampling kernel, in input samples.
const SINC_TAPS: isize = 32;

#[derive(Debug)]
pub enum IrError {
    Read(String),
    Empty,
}

impl fmt::Display for IrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrError::Read(e) => write!(f, "can't read WAV: {e}"),
            IrError::Empty => write!(f, "IR file is silent"),
        }
    }
}

impl std::error::Error for IrError {}

/// Loads the left channel, resampled to `target_sr`, trimmed to 200 ms and scaled so the cab
/// doesn't change the level.
pub fn load(path: &Path, target_sr: f64) -> Result<Vec<f32>, IrError> {
    let (frames, source_sr) = read_left_channel(path, MAX_READ_SECONDS)?;
    prepare(&frames, source_sr, target_sr)
}

/// The left channel of a WAV file and its sample rate, reading no more than `max_seconds`.
pub fn read_left_channel(path: &Path, max_seconds: f64) -> Result<(Vec<f32>, f64), IrError> {
    decode(hound::WavReader::open(path).map_err(|e| IrError::Read(e.to_string()))?, max_seconds)
}

/// [`load`] for a WAV file that is already in memory.
pub fn load_bytes(wav: &[u8], target_sr: f64) -> Result<Vec<f32>, IrError> {
    let reader = hound::WavReader::new(std::io::Cursor::new(wav)).map_err(|e| IrError::Read(e.to_string()))?;
    let (frames, source_sr) = decode(reader, MAX_READ_SECONDS)?;
    prepare(&frames, source_sr, target_sr)
}

fn decode<R: std::io::Read>(mut reader: hound::WavReader<R>, max_seconds: f64) -> Result<(Vec<f32>, f64), IrError> {
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let max_frames = (max_seconds * spec.sample_rate as f64) as usize;
    let frames: Result<Vec<f32>, _> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().step_by(channels).take(max_frames).collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().step_by(channels).take(max_frames).map(|s| s.map(|v| v as f32 * scale)).collect()
        }
    };
    Ok((frames.map_err(|e| IrError::Read(e.to_string()))?, spec.sample_rate as f64))
}

pub fn prepare(samples: &[f32], source_sr: f64, target_sr: f64) -> Result<Vec<f32>, IrError> {
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak == 0.0 || !peak.is_finite() {
        return Err(IrError::Empty);
    }
    // captures often start with a few milliseconds of nothing, which would only add latency
    let start = samples.iter().position(|s| s.abs() > peak * 1e-3).unwrap_or(0);
    let wanted = (MAX_IR_SECONDS * source_sr).ceil() as usize + 1;
    let source = &samples[start..samples.len().min(start + wanted)];
    let mut ir = resample(source, source_sr, target_sr);

    let max_len = (MAX_IR_SECONDS * target_sr) as usize;
    if ir.len() > max_len {
        ir.truncate(max_len);
        let fade = ((FADE_OUT_SECONDS * target_sr) as usize).min(max_len);
        for (n, s) in ir[max_len - fade..].iter_mut().enumerate() {
            *s *= 1.0 - (n + 1) as f32 / fade as f32;
        }
    }

    let gain = guitar_band_gain(&ir, target_sr);
    if gain == 0.0 {
        return Err(IrError::Empty);
    }
    ir.iter_mut().for_each(|s| *s = (*s as f64 / gain) as f32);
    Ok(ir)
}

/// How much louder the IR makes an amp's output, taken as its average gain over the octaves a
/// distorted guitar fills. Scaling by this keeps the level the same with the cab on or off;
/// scaling to unit energy made every cab louder, because a cab passes little above 6 kHz.
fn guitar_band_gain(ir: &[f32], sr: f64) -> f64 {
    const POINTS: usize = 48;
    let (low, high) = (80.0f64, 6000.0f64.min(sr * 0.45));
    let mut power = 0.0;
    for n in 0..POINTS {
        let f = low * (high / low).powf(n as f64 / (POINTS - 1) as f64);
        let w = 2.0 * PI * f / sr;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &s) in ir.iter().enumerate() {
            re += s as f64 * (w * i as f64).cos();
            im -= s as f64 * (w * i as f64).sin();
        }
        power += re * re + im * im;
    }
    (power / POINTS as f64).sqrt()
}

/// Windowed-sinc resampling; offline, so quality over speed.
fn resample(input: &[f32], from: f64, to: f64) -> Vec<f32> {
    if (from - to).abs() < 1e-6 {
        return input.to_vec();
    }
    let ratio = to / from;
    // going down, the kernel also has to remove what the new rate can't hold
    let cutoff = ratio.min(1.0) * 0.96;
    let reach = (SINC_TAPS as f64 / cutoff).ceil() as isize;
    let out_len = (input.len() as f64 * ratio).ceil() as usize;
    (0..out_len)
        .map(|n| {
            let pos = n as f64 / ratio;
            let centre = pos.floor() as isize;
            let mut acc = 0.0;
            for k in (centre - reach + 1)..=(centre + reach) {
                if k < 0 || k as usize >= input.len() {
                    continue;
                }
                let d = pos - k as f64;
                let x = PI * d * cutoff;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                let window = 0.5 + 0.5 * (PI * d / reach as f64).cos();
                acc += input[k as usize] as f64 * sinc * window * cutoff;
            }
            acc as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{sine, tone_amplitude};

    fn write_wav(name: &str, channels: u16, sr: u32, frames: &[Vec<f32>]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("innate-test-{}-{name}.wav", std::process::id()));
        let spec = hound::WavSpec { channels, sample_rate: sr, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for frame in frames {
            for s in frame {
                w.write_sample((s * 8_388_607.0) as i32).unwrap();
            }
        }
        w.finalize().unwrap();
        path
    }

    #[test]
    fn resampling_keeps_a_tone_where_it_was() {
        let burst: Vec<Vec<f32>> = sine(3000.0, 44_100.0, 0.5, 4410).into_iter().map(|s| vec![s]).collect();
        let path = write_wav("tone", 1, 44_100, &burst);
        let ir = load(&path, 48_000.0).unwrap();
        std::fs::remove_file(path).ok();
        assert!((ir.len() as i64 - 4800).abs() <= 2, "{}", ir.len());
        let at = |f: f64| tone_amplitude(&ir[200..4400], f, 48_000.0);
        assert!(at(3000.0) > 20.0 * at(2900.0) && at(3000.0) > 20.0 * at(3100.0));
    }

    #[test]
    fn stereo_files_use_the_left_channel() {
        let frames: Vec<Vec<f32>> = (0..100).map(|n| vec![if n == 0 { 0.5 } else { 0.0 }, 0.9]).collect();
        let path = write_wav("stereo", 2, 48_000, &frames);
        let ir = load(&path, 48_000.0).unwrap();
        std::fs::remove_file(path).ok();
        assert!((ir[0] - 1.0).abs() < 1e-3 && ir[1..].iter().all(|s| s.abs() < 1e-3));
    }

    #[test]
    fn long_files_are_cut_to_200_ms_and_faded() {
        let noise: Vec<f32> = (0..96_000).map(|n| ((n * 7919 % 1000) as f32 / 500.0 - 1.0) * 0.5).collect();
        let ir = prepare(&noise, 48_000.0, 48_000.0).unwrap();
        assert_eq!(ir.len(), 9600);
        assert_eq!(*ir.last().unwrap(), 0.0);
    }

    #[test]
    fn leading_silence_is_cut() {
        let mut raw = vec![0.0f32; 500];
        raw.extend([0.8, -0.4, 0.2, -0.1]);
        let ir = prepare(&raw, 48_000.0, 48_000.0).unwrap();
        assert_eq!(ir.len(), 4);
        assert!(ir[0] > 0.0 && ir[1] < 0.0);
    }

    #[test]
    fn a_cab_shaped_ir_neither_adds_nor_takes_level() {
        // a crude cab: everything between 100 Hz and 5 kHz, at some arbitrary level
        let sr = 48_000.0;
        let mut ir = vec![0.0f32; 2048];
        ir[0] = 7.0;
        let mut hp = crate::filters::OnePole::highpass(100.0, sr);
        let mut lp = crate::filters::OnePole::lowpass(5000.0, sr);
        let mut lp2 = crate::filters::OnePole::lowpass(5000.0, sr);
        ir.iter_mut().for_each(|s| *s = lp2.process(lp.process(hp.process(*s))));
        let ir = prepare(&ir, sr, sr).unwrap();
        // a note in the middle of the band comes out about as loud as it went in
        let tone = sine(800.0, sr, 0.5, 9600);
        let out: Vec<f32> = (0..tone.len()).map(|n| ir.iter().enumerate().filter(|(k, _)| *k <= n).map(|(k, h)| h * tone[n - k]).sum()).collect();
        let gain = crate::analysis::db(crate::analysis::rms(&out[4800..]) / crate::analysis::rms(&tone[4800..]));
        assert!(gain.abs() < 2.0, "{gain} dB");
    }

    #[test]
    fn an_ir_that_ends_by_itself_is_left_alone() {
        assert_eq!(prepare(&[0.5], 48_000.0, 48_000.0).unwrap(), vec![1.0]);
        let short = prepare(&[0.6, 0.0, 0.8], 48_000.0, 48_000.0).unwrap();
        assert!((short[2] / short[0] - 0.8 / 0.6).abs() < 1e-5, "{short:?}");
    }

    #[test]
    fn only_the_start_of_a_long_file_is_read() {
        let song: Vec<Vec<f32>> = (0..48_000 * 5).map(|n| vec![((n * 7919 % 1000) as f32 / 500.0 - 1.0) * 0.5]).collect();
        let path = write_wav("song", 1, 48_000, &song);
        let (frames, sr) = read_left_channel(&path, MAX_READ_SECONDS).unwrap();
        std::fs::remove_file(path).ok();
        assert_eq!((frames.len(), sr), (96_000, 48_000.0));
    }

    #[test]
    fn unreadable_and_silent_files_are_errors() {
        assert!(matches!(load(Path::new("/nonexistent/nope.wav"), 48_000.0), Err(IrError::Read(_))));
        assert!(matches!(prepare(&[0.0; 64], 48_000.0, 48_000.0), Err(IrError::Empty)));
    }
}
