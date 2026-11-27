use std::f64::consts::PI;

/// a * b + c. One instruction where the CPU has it, which shortens the wait from one sample to
/// the next; `mul_add` without that instruction is a slow library call.
#[inline(always)]
pub(crate) fn fused(a: f64, b: f64, c: f64) -> f64 {
    if cfg!(any(target_arch = "aarch64", target_feature = "fma")) {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

/// First-order low-pass / high-pass (TPT form, exact -3 dB at the cutoff).
#[derive(Clone, Debug)]
pub struct OnePole {
    g: f64,
    /// g / (1 + g), so the audio loop has no division
    k: f64,
    s: f64,
    highpass: bool,
    sr: f64,
}

impl OnePole {
    pub fn lowpass(fc: f64, sr: f64) -> Self {
        let mut f = Self { g: 0.0, k: 0.0, s: 0.0, highpass: false, sr };
        f.set_cutoff(fc);
        f
    }

    pub fn highpass(fc: f64, sr: f64) -> Self {
        let mut f = Self { g: 0.0, k: 0.0, s: 0.0, highpass: true, sr };
        f.set_cutoff(fc);
        f
    }

    pub fn set_cutoff(&mut self, fc: f64) {
        self.g = (PI * fc.min(self.sr * 0.49) / self.sr).tan();
        self.k = self.g / (1.0 + self.g);
    }

    pub fn reset(&mut self) {
        self.s = 0.0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let v = (x - self.s) * self.k;
        let lp = v + self.s;
        self.s = lp + v;
        (if self.highpass { x - lp } else { lp }) as f32
    }

    /// Same filter as `process`, four samples at a time: the state four samples on is worked
    /// out directly from the state now, so the CPU doesn't have to finish one sample before it
    /// can start the next. This loop runs at the oversampled rate.
    pub fn process_block(&mut self, io: &mut [f32]) {
        let (k, highpass, mut state) = (self.k, self.highpass, self.s);
        let (keep, feed) = (1.0 - 2.0 * k, 2.0 * k);
        let (keep2, keep3, keep4) = (keep * keep, keep * keep * keep, keep * keep * keep * keep);
        let out = |x: f64, state: f64| {
            let lp = state + (x - state) * k;
            (if highpass { x - lp } else { lp }) as f32
        };
        let mut quads = io.chunks_exact_mut(4);
        for quad in &mut quads {
            let x = [quad[0] as f64, quad[1] as f64, quad[2] as f64, quad[3] as f64];
            let s1 = state * keep + x[0] * feed;
            let s2 = state * keep2 + (x[0] * keep + x[1]) * feed;
            let s3 = state * keep3 + (x[0] * keep2 + x[1] * keep + x[2]) * feed;
            let s4 = state * keep4 + (x[0] * keep3 + x[1] * keep2 + x[2] * keep + x[3]) * feed;
            quad[0] = out(x[0], state);
            quad[1] = out(x[1], s1);
            quad[2] = out(x[2], s2);
            quad[3] = out(x[3], s3);
            state = s4;
        }
        for s in quads.into_remainder() {
            let x = *s as f64;
            *s = out(x, state);
            state = state * keep + x * feed;
        }
        self.s = state;
    }

    pub fn magnitude_db(&self, f: f64) -> f64 {
        let r = (PI * f / self.sr).tan() / self.g;
        let lp = 1.0 / (1.0 + r * r).sqrt();
        20.0 * (if self.highpass { r * lp } else { lp }).max(1e-12).log10()
    }
}

/// RBJ cookbook biquad, transposed direct form II.
#[derive(Clone, Debug)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
    sr: f64,
}

impl Biquad {
    fn from_coefs(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64, sr: f64) -> Self {
        Self { b: [b0 / a0, b1 / a0, b2 / a0], a: [a1 / a0, a2 / a0], z: [0.0; 2], sr }
    }

    pub fn identity(sr: f64) -> Self {
        Self { b: [1.0, 0.0, 0.0], a: [0.0; 2], z: [0.0; 2], sr }
    }

    pub fn highpass(fc: f64, q: f64, sr: f64) -> Self {
        let (w, alpha) = Self::prep(fc, q, sr);
        let c = w.cos();
        Self::from_coefs((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha, sr)
    }

    pub fn peak(fc: f64, q: f64, gain_db: f64, sr: f64) -> Self {
        let (w, alpha) = Self::prep(fc, q, sr);
        let a = 10f64.powf(gain_db / 40.0);
        let c = w.cos();
        Self::from_coefs(1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a, sr)
    }

    pub fn high_shelf(fc: f64, q: f64, gain_db: f64, sr: f64) -> Self {
        let (w, alpha) = Self::prep(fc, q, sr);
        let a = 10f64.powf(gain_db / 40.0);
        let c = w.cos();
        let k = 2.0 * a.sqrt() * alpha;
        Self::from_coefs(
            a * ((a + 1.0) + (a - 1.0) * c + k),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - k),
            (a + 1.0) - (a - 1.0) * c + k,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - k,
            sr,
        )
    }

    fn prep(fc: f64, q: f64, sr: f64) -> (f64, f64) {
        let w = 2.0 * PI * fc.min(sr * 0.49) / sr;
        (w, w.sin() / (2.0 * q))
    }

    /// Takes over another filter's coefficients and keeps the running state, for knob changes.
    pub fn set_coefs_from(&mut self, other: &Biquad) {
        self.b = other.b;
        self.a = other.a;
    }

    pub fn reset(&mut self) {
        self.z = [0.0; 2];
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y as f32
    }

    pub fn process_block(&mut self, io: &mut [f32]) {
        // Same filter as `process` with the output substituted into the state updates, so each
        // state feeds the next sample through one multiply-add.
        let (b, a, [mut z0, mut z1]) = (self.b, self.a, self.z);
        let (c1, c2) = (b[1] - a[0] * b[0], b[2] - a[1] * b[0]);
        for s in io {
            let x = *s as f64;
            let y = b[0] * x + z0;
            let next = fused(-a[0], z0, fused(c1, x, z1));
            z1 = fused(-a[1], z0, c2 * x);
            z0 = next;
            *s = y as f32;
        }
        self.z = [z0, z1];
    }

    pub fn magnitude_db(&self, f: f64) -> f64 {
        let w = 2.0 * PI * f / self.sr;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b[0] + self.b[1] * c1 + self.b[2] * c2;
        let ni = -(self.b[1] * s1 + self.b[2] * s2);
        let dr = 1.0 + self.a[0] * c1 + self.a[1] * c2;
        let di = -(self.a[0] * s1 + self.a[1] * s2);
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).max(1e-24).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::sine_gain_db;

    const SR: f64 = 192_000.0;

    #[test]
    fn one_poles_are_3db_down_at_cutoff() {
        let mut lp = OnePole::lowpass(1000.0, SR);
        let mut hp = OnePole::highpass(1000.0, SR);
        assert!((sine_gain_db(1000.0, SR, 0.5, |x| lp.process(x)) + 3.01).abs() < 0.1);
        assert!((sine_gain_db(1000.0, SR, 0.5, |x| hp.process(x)) + 3.01).abs() < 0.1);
    }

    #[test]
    fn one_pole_slopes_go_the_right_way() {
        let mut lp = OnePole::lowpass(1000.0, SR);
        let mut hp = OnePole::highpass(1000.0, SR);
        assert!(sine_gain_db(8000.0, SR, 0.5, |x| lp.process(x)) < -17.0);
        assert!(sine_gain_db(125.0, SR, 0.5, |x| hp.process(x)) < -17.0);
        assert!(sine_gain_db(100.0, SR, 0.5, |x| lp.process(x)).abs() < 0.1);
    }

    #[test]
    fn high_shelf_reaches_its_gain() {
        let mut hs = Biquad::high_shelf(2000.0, 0.707, 6.0, SR);
        assert!((sine_gain_db(8000.0, SR, 0.2, |x| hs.process(x)) - 6.0).abs() < 0.5);
        assert!(sine_gain_db(200.0, SR, 0.2, |x| hs.process(x)).abs() < 0.5);
    }

    #[test]
    fn measured_response_matches_the_formula() {
        let filters = [Biquad::peak(700.0, 1.2, 5.0, SR), Biquad::high_shelf(3000.0, 0.707, 6.0, SR)];
        for proto in filters {
            for f in [60.0, 300.0, 700.0, 2500.0, 9000.0] {
                let mut filt = proto.clone();
                let measured = sine_gain_db(f, SR, 0.2, |x| filt.process(x));
                assert!((measured - proto.magnitude_db(f)).abs() < 0.2, "{f} Hz: {measured}");
            }
        }
        let lp = OnePole::lowpass(3400.0, SR);
        let mut run = lp.clone();
        let measured = sine_gain_db(10_000.0, SR, 0.2, |x| run.process(x));
        assert!((measured - lp.magnitude_db(10_000.0)).abs() < 0.2);
    }
}
