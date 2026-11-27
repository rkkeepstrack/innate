use halfband::iir;

/// Runs a per-sample closure at 2x, 4x or 8x the block's sample rate.
pub struct Oversampler {
    factor: usize,
    up: (iir::Upsampler12, iir::Upsampler8, iir::Upsampler6),
    down: (iir::Downsampler12, iir::Downsampler8, iir::Downsampler6),
}

impl Oversampler {
    /// `factor` is 1, 2, 4 or 8.
    pub fn new(factor: usize) -> Self {
        assert!(matches!(factor, 1 | 2 | 4 | 8), "unsupported oversampling factor {factor}");
        Self { factor, up: Default::default(), down: Default::default() }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    pub fn reset(&mut self) {
        self.up.0.clear();
        self.up.1.clear();
        self.up.2.clear();
        self.down.0.clear();
        self.down.1.clear();
        self.down.2.clear();
    }

    /// Delay the filters add, in samples at the outer rate.
    pub fn latency_samples(&self) -> u32 {
        let mut total = 0.0;
        if self.factor >= 2 {
            total += self.up.0.latency(2) + self.down.0.latency(2);
        }
        if self.factor >= 4 {
            total += self.up.1.latency(4) + self.down.1.latency(4);
        }
        if self.factor >= 8 {
            total += self.up.2.latency(8) + self.down.2.latency(8);
        }
        total.round() as u32
    }

    /// Writes `factor` samples to `out` for every sample of `input`.
    pub fn up(&mut self, input: &[f32], out: &mut [f32]) {
        let up = &mut self.up;
        match self.factor {
            1 => out[..input.len()].copy_from_slice(input),
            2 => {
                for (s, o) in input.iter().zip(out.chunks_exact_mut(2)) {
                    o.copy_from_slice(&up.0.process(*s));
                }
            }
            4 => {
                for (s, o) in input.iter().zip(out.chunks_exact_mut(4)) {
                    let [a, b] = up.0.process(*s);
                    o[..2].copy_from_slice(&up.1.process(a));
                    o[2..].copy_from_slice(&up.1.process(b));
                }
            }
            _ => {
                for (s, o) in input.iter().zip(out.chunks_exact_mut(8)) {
                    for (h, half) in up.0.process(*s).into_iter().zip(o.chunks_exact_mut(4)) {
                        let [a, b] = up.1.process(h);
                        half[..2].copy_from_slice(&up.2.process(a));
                        half[2..].copy_from_slice(&up.2.process(b));
                    }
                }
            }
        }
    }

    /// The reverse of [`Self::up`]: `factor` samples of `input` make one of `out`.
    pub fn down(&mut self, input: &[f32], out: &mut [f32]) {
        let down = &mut self.down;
        match self.factor {
            1 => out.copy_from_slice(&input[..out.len()]),
            2 => {
                for (i, o) in input.chunks_exact(2).zip(out) {
                    *o = down.0.process(i[0], i[1]);
                }
            }
            4 => {
                for (i, o) in input.chunks_exact(4).zip(out) {
                    *o = down.0.process(down.1.process(i[0], i[1]), down.1.process(i[2], i[3]));
                }
            }
            _ => {
                for (i, o) in input.chunks_exact(8).zip(out) {
                    let a = down.1.process(down.2.process(i[0], i[1]), down.2.process(i[2], i[3]));
                    let b = down.1.process(down.2.process(i[4], i[5]), down.2.process(i[6], i[7]));
                    *o = down.0.process(a, b);
                }
            }
        }
    }

    /// One stage of [`Self::up`] on its own: stage `k` doubles the rate from 2^k times the base rate.
    pub fn up_stage(&mut self, k: usize, input: &[f32], out: &mut [f32]) {
        let pairs = input.iter().zip(out.chunks_exact_mut(2));
        match k {
            0 => pairs.for_each(|(s, o)| o.copy_from_slice(&self.up.0.process(*s))),
            1 => pairs.for_each(|(s, o)| o.copy_from_slice(&self.up.1.process(*s))),
            _ => pairs.for_each(|(s, o)| o.copy_from_slice(&self.up.2.process(*s))),
        }
    }

    /// The reverse of [`Self::up_stage`]: stage `k` halves the rate down to 2^k times the base rate.
    pub fn down_stage(&mut self, k: usize, input: &[f32], out: &mut [f32]) {
        let pairs = input.chunks_exact(2).zip(out);
        match k {
            0 => pairs.for_each(|(i, o)| *o = self.down.0.process(i[0], i[1])),
            1 => pairs.for_each(|(i, o)| *o = self.down.1.process(i[0], i[1])),
            _ => pairs.for_each(|(i, o)| *o = self.down.2.process(i[0], i[1])),
        }
    }

    /// Runs `f` on every oversampled sample of the block.
    pub fn process_block(&mut self, io: &mut [f32], mut f: impl FnMut(f32) -> f32) {
        let mut inner = [0.0f32; 8 * 16];
        let factor = self.factor;
        for chunk in io.chunks_mut(16) {
            let inner = &mut inner[..chunk.len() * factor];
            self.up(chunk, inner);
            inner.iter_mut().for_each(|s| *s = f(*s));
            self.down(inner, chunk);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{db, rms, sine, tone_amplitude};

    const SR: f64 = 48_000.0;

    #[test]
    fn passband_is_flat() {
        for factor in [2, 4, 8] {
            for f in [100.0, 1000.0, 10_000.0, 15_000.0] {
                let mut os = Oversampler::new(factor);
                let mut block = sine(f, SR, 0.5, 24_000);
                os.process_block(&mut block, |x| x);
                let gain = db(tone_amplitude(&block[12_000..], f, SR) / 0.5);
                assert!(gain.abs() < 0.1, "{factor}x at {f} Hz: {gain} dB");
            }
        }
    }

    #[test]
    fn reported_latency_matches_the_measured_delay() {
        for factor in [2, 4, 8] {
            let mut os = Oversampler::new(factor);
            // a slow burst, so the delay of its envelope is what gets measured
            let input: Vec<f32> = (0..4800)
                .map(|n| {
                    let t = (n as f32 - 2400.0) / 300.0;
                    (-t * t).exp() * (n as f32 * 0.26).sin()
                })
                .collect();
            let mut out = input.clone();
            os.process_block(&mut out, |x| x);
            let best = (0..40)
                .max_by(|&a, &b| {
                    let corr = |lag: usize| -> f32 { input.iter().zip(&out[lag..]).map(|(x, y)| x * y).sum() };
                    corr(a).total_cmp(&corr(b))
                })
                .unwrap();
            assert!((best as i64 - os.latency_samples() as i64).abs() <= 1, "{factor}x: {best} vs {}", os.latency_samples());
        }
    }

    #[test]
    fn content_above_nyquist_is_thrown_away() {
        let mut os = Oversampler::new(4);
        let mut n = 0u32;
        let mut block = vec![0.0f32; 24_000];
        // 30 kHz generated at the inner rate would fold down to 18 kHz
        os.process_block(&mut block, |_| {
            n += 1;
            (std::f64::consts::TAU * 30_000.0 * n as f64 / (4.0 * SR)).sin() as f32
        });
        assert!(db(rms(&block[12_000..])) < -60.0, "{} dB", db(rms(&block[12_000..])));
    }
}
