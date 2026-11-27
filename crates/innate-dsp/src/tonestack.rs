//! Passive treble/mid/bass network, discretised from its closed-form transfer function
//! (Yeh & Smith, "Discretization of the '59 Fender Bassman Tone Stack", DAFx-06).

use crate::filters::fused;
use std::f64::consts::PI;

const R1: f64 = 220e3; // treble pot
const R2: f64 = 1e6; // bass pot
const R3: f64 = 22e3; // mid pot
// The four below were fitted to recordings of a reference amp sim (docs/technical-notes.md);
// the schematic transcription says 39k, 560p, 22n, 22n.
const R4: f64 = 47e3; // slope resistor
const C1: f64 = 680e-12; // treble cap
const C2: f64 = 15e-9;
const C3: f64 = 27e-9;

#[derive(Clone, Debug)]
pub struct ToneStack {
    sr: f64,
    b: [f64; 4],
    a: [f64; 4],
    z: [f64; 3],
}

impl ToneStack {
    pub fn new(sr: f64) -> Self {
        let mut ts = Self { sr, b: [0.0; 4], a: [0.0; 4], z: [0.0; 3] };
        ts.set(0.5, 0.5, 0.5);
        ts
    }

    /// Knob positions 0..1.
    pub fn set(&mut self, bass: f32, mid: f32, treble: f32) {
        // the bass pot is logarithmic; a pot can't quite reach either end stop
        let l = (bass as f64).clamp(0.0, 1.0).powf(3.0).max(1e-3);
        let m = (mid as f64).clamp(1e-3, 1.0);
        let t = (treble as f64).clamp(1e-3, 1.0);

        let b1 = t * C1 * R1 + m * C3 * R3 + l * (C1 * R2 + C2 * R2) + (C1 * R3 + C2 * R3);
        let b2 = t * (C1 * C2 * R1 * R4 + C1 * C3 * R1 * R4)
            - m * m * (C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + m * (C1 * C3 * R1 * R3 + C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + l * (C1 * C2 * R1 * R2 + C1 * C2 * R2 * R4 + C1 * C3 * R2 * R4)
            + l * m * (C1 * C3 * R2 * R3 + C2 * C3 * R2 * R3)
            + (C1 * C2 * R1 * R3 + C1 * C2 * R3 * R4 + C1 * C3 * R3 * R4);
        let b3 = l * m * (C1 * C2 * C3 * R1 * R2 * R3 + C1 * C2 * C3 * R2 * R3 * R4)
            - m * m * (C1 * C2 * C3 * R1 * R3 * R3 + C1 * C2 * C3 * R3 * R3 * R4)
            + m * (C1 * C2 * C3 * R1 * R3 * R3 + C1 * C2 * C3 * R3 * R3 * R4)
            + t * C1 * C2 * C3 * R1 * R3 * R4
            - t * m * C1 * C2 * C3 * R1 * R3 * R4
            + t * l * C1 * C2 * C3 * R1 * R2 * R4;
        let a0 = 1.0;
        let a1 = (C1 * R1 + C1 * R3 + C2 * R3 + C2 * R4 + C3 * R4) + m * C3 * R3 + l * (C1 * R2 + C2 * R2);
        let a2 = m * (C1 * C3 * R1 * R3 - C2 * C3 * R3 * R4 + C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + l * m * (C1 * C3 * R2 * R3 + C2 * C3 * R2 * R3)
            - m * m * (C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + l * (C1 * C2 * R2 * R4 + C1 * C2 * R1 * R2 + C1 * C3 * R2 * R4 + C2 * C3 * R2 * R4)
            + (C1 * C2 * R1 * R4 + C1 * C3 * R1 * R4 + C1 * C2 * R3 * R4 + C1 * C2 * R1 * R3 + C1 * C3 * R3 * R4 + C2 * C3 * R3 * R4);
        let a3 = l * m * (C1 * C2 * C3 * R1 * R2 * R3 + C1 * C2 * C3 * R2 * R3 * R4)
            - m * m * (C1 * C2 * C3 * R1 * R3 * R3 + C1 * C2 * C3 * R3 * R3 * R4)
            + m * (C1 * C2 * C3 * R3 * R3 * R4 + C1 * C2 * C3 * R1 * R3 * R3 - C1 * C2 * C3 * R1 * R3 * R4)
            + l * C1 * C2 * C3 * R1 * R2 * R4
            + C1 * C2 * C3 * R1 * R3 * R4;

        // bilinear transform
        let c = 2.0 * self.sr;
        let (c2, c3) = (c * c, c * c * c);
        let big_a0 = -a0 - a1 * c - a2 * c2 - a3 * c3;
        self.b = [
            (-b1 * c - b2 * c2 - b3 * c3) / big_a0,
            (-b1 * c + b2 * c2 + 3.0 * b3 * c3) / big_a0,
            (b1 * c + b2 * c2 - 3.0 * b3 * c3) / big_a0,
            (b1 * c - b2 * c2 + b3 * c3) / big_a0,
        ];
        self.a = [
            1.0,
            (-3.0 * a0 - a1 * c + a2 * c2 + 3.0 * a3 * c3) / big_a0,
            (-3.0 * a0 + a1 * c + a2 * c2 - 3.0 * a3 * c3) / big_a0,
            (-a0 + a1 * c - a2 * c2 + a3 * c3) / big_a0,
        ];
    }

    pub fn reset(&mut self) {
        self.z = [0.0; 3];
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = x as f64;
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[1] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[2] * y + self.z[2];
        self.z[2] = self.b[3] * x - self.a[3] * y;
        y as f32
    }

    pub fn process_block(&mut self, io: &mut [f32]) {
        // as in `Biquad::process_block`: the output substituted into the state updates
        let (b, a, [mut z0, mut z1, mut z2]) = (self.b, self.a, self.z);
        let (c1, c2, c3) = (b[1] - a[1] * b[0], b[2] - a[2] * b[0], b[3] - a[3] * b[0]);
        for s in io {
            let x = *s as f64;
            let y = b[0] * x + z0;
            let next0 = fused(-a[1], z0, fused(c1, x, z1));
            let next1 = fused(-a[2], z0, fused(c2, x, z2));
            z2 = fused(-a[3], z0, c3 * x);
            (z0, z1) = (next0, next1);
            *s = y as f32;
        }
        self.z = [z0, z1, z2];
    }

    pub fn magnitude_db(&self, f: f64) -> f64 {
        let w = 2.0 * PI * f / self.sr;
        let eval = |k: &[f64; 4]| {
            let (mut re, mut im) = (0.0, 0.0);
            for (n, v) in k.iter().enumerate() {
                re += v * (w * n as f64).cos();
                im -= v * (w * n as f64).sin();
            }
            re * re + im * im
        };
        10.0 * (eval(&self.b) / eval(&self.a)).max(1e-24).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::sine_gain_db;

    const SR: f64 = 192_000.0;

    fn stack(b: f32, m: f32, t: f32) -> ToneStack {
        let mut ts = ToneStack::new(SR);
        ts.set(b, m, t);
        ts
    }

    #[test]
    fn noon_settings_scoop_the_mids() {
        let ts = stack(0.5, 0.5, 0.5);
        let dip = (300..900).step_by(20).map(|f| ts.magnitude_db(f as f64)).fold(f64::MAX, f64::min);
        assert!(dip < ts.magnitude_db(80.0) - 3.0, "dip {dip} vs bass {}", ts.magnitude_db(80.0));
        assert!(dip < ts.magnitude_db(4000.0) - 3.0, "dip {dip} vs treble {}", ts.magnitude_db(4000.0));
    }

    #[test]
    fn each_knob_raises_its_own_band() {
        assert!(stack(0.9, 0.5, 0.5).magnitude_db(80.0) > stack(0.2, 0.5, 0.5).magnitude_db(80.0) + 6.0);
        assert!(stack(0.5, 0.9, 0.5).magnitude_db(600.0) > stack(0.5, 0.1, 0.5).magnitude_db(600.0) + 4.0);
        assert!(stack(0.5, 0.5, 0.9).magnitude_db(5000.0) > stack(0.5, 0.5, 0.1).magnitude_db(5000.0) + 6.0);
    }

    #[test]
    fn a_passive_network_never_amplifies() {
        for b in [0.0, 0.3, 0.7, 1.0] {
            for m in [0.0, 0.5, 1.0] {
                for t in [0.0, 0.5, 1.0] {
                    let ts = stack(b, m, t);
                    assert!(ts.a.iter().chain(ts.b.iter()).all(|v| v.is_finite()));
                    for f in [30.0, 100.0, 400.0, 1000.0, 3000.0, 8000.0, 16000.0] {
                        assert!(ts.magnitude_db(f) < 0.01, "b{b} m{m} t{t} at {f} Hz: {}", ts.magnitude_db(f));
                    }
                }
            }
        }
    }

    #[test]
    fn measured_response_matches_the_formula() {
        for f in [80.0, 500.0, 3000.0] {
            let reference = stack(0.6, 0.4, 0.7);
            let mut ts = reference.clone();
            let measured = sine_gain_db(f, SR, 0.5, |x| ts.process(x));
            assert!((measured - reference.magnitude_db(f)).abs() < 0.2, "{f} Hz");
        }
    }
}
