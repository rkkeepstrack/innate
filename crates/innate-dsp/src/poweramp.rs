use crate::filters::{Biquad, OnePole};

const PRESENCE_HZ: f64 = 2_400.0;
const PRESENCE_MAX_DB: f64 = 9.0;
const DEEP_HZ: f64 = 110.0;
const DEEP_MAX_DB: f64 = 10.0;
/// The knob starts gently: noon gives 2.8 dB, what 10 o'clock gave when it was linear.
const DEEP_CURVE: f64 = 1.85;
/// Resonant bass cut after the clipping: a bump at the low strings and nothing below them.
/// Tuned against the reference recordings, which had 8 dB less rumble at 50 Hz than the first build.
const RESONANCE_HZ: f64 = 80.0;
const RESONANCE_Q: f64 = 1.2;
/// Sharpness of the clipping knee: 2 is a gentle arc, higher gets closer to a hard clip.
const KNEE: f32 = 3.1;
/// The clipping curve is looked up: two `powf` per oversampled sample were a tenth of the amp's CPU.
const CURVE_LEN: usize = 2048;
/// Beyond this input the curve is flat to within 0.05%.
const CURVE_MAX: f32 = 8.0;

fn clip(x: f32) -> f32 {
    x / (1.0 + x.abs().powf(KNEE)).powf(1.0 / KNEE)
}

/// Push-pull output section. Presence and Deep stand in for the feedback loop letting go of the
/// highs and lows, so they sit in front of the clipping like the real controls do.
#[derive(Clone, Debug)]
pub struct PowerAmp {
    sr: f64,
    drive: f32,
    presence: Biquad,
    deep: Biquad,
    dc_block: OnePole,
    transformer_low: OnePole,
    transformer: OnePole,
    resonance: Biquad,
    curve: Vec<f32>,
}

impl PowerAmp {
    pub fn new(sr: f64) -> Self {
        Self {
            sr,
            drive: 1.0,
            presence: Biquad::identity(sr),
            deep: Biquad::identity(sr),
            dc_block: OnePole::highpass(25.0, sr),
            transformer_low: OnePole::highpass(20.0, sr),
            resonance: Biquad::highpass(RESONANCE_HZ, RESONANCE_Q, sr),
            curve: (0..=CURVE_LEN).map(|n| clip(n as f32 * CURVE_MAX / CURVE_LEN as f32)).collect(),
            transformer: OnePole::lowpass(20_000.0, sr),
        }
    }

    pub fn set_drive(&mut self, drive: f32) {
        self.drive = drive;
    }

    /// Knob positions 0..1.
    pub fn set_tone(&mut self, presence: f32, deep: f32) {
        let p = Biquad::high_shelf(PRESENCE_HZ, 0.707, presence as f64 * PRESENCE_MAX_DB, self.sr);
        let turned = deep.clamp(0.0, 1.0) as f64;
        let d = Biquad::peak(DEEP_HZ, 0.7, DEEP_MAX_DB * turned.powf(DEEP_CURVE), self.sr);
        self.presence.set_coefs_from(&p);
        self.deep.set_coefs_from(&d);
    }

    pub fn reset(&mut self) {
        self.presence.reset();
        self.deep.reset();
        self.dc_block.reset();
        self.transformer_low.reset();
        self.transformer.reset();
        self.resonance.reset();
    }

    pub fn process(&mut self, x: f32) -> f32 {
        let mut one = [x];
        self.process_block(&mut one);
        one[0]
    }

    /// One filter after the other over the block, which the CPU gets through faster than one
    /// sample through all of them.
    pub fn process_block(&mut self, io: &mut [f32]) {
        let drive = self.drive;
        io.iter_mut().for_each(|s| *s *= drive);
        self.dc_block.process_block(io);
        self.presence.process_block(io);
        self.deep.process_block(io);
        let curve = &self.curve[..=CURVE_LEN];
        for s in io.iter_mut() {
            let x = *s;
            // a NaN stays one: the lookup would swallow it, and the amp would never learn that a filter blew up
            if !x.is_nan() {
                let pos = (x.abs() * (CURVE_LEN as f32 / CURVE_MAX)).min(CURVE_LEN as f32 - 1.0);
                let i = pos as usize;
                let frac = pos - i as f32;
                *s = (curve[i] * (1.0 - frac) + curve[i + 1] * frac).copysign(x);
            }
        }
        // lopsided input clips to a lopsided output, and a transformer passes no DC
        self.transformer_low.process_block(io);
        self.resonance.process_block(io);
        self.transformer.process_block(io);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{sine, sine_gain_db, tone_amplitude};

    const SR: f64 = 192_000.0;

    fn amp(presence: f32, deep: f32) -> PowerAmp {
        let mut pa = PowerAmp::new(SR);
        pa.set_tone(presence, deep);
        pa
    }

    #[test]
    fn quiet_signals_pass_unchanged() {
        let mut pa = amp(0.0, 0.0);
        assert!(sine_gain_db(1000.0, SR, 0.01, |x| pa.process(x)).abs() < 1.0);
    }

    #[test]
    fn output_is_bounded_whatever_goes_in() {
        let mut pa = amp(1.0, 1.0);
        pa.set_drive(50.0);
        let worst = sine(110.0, SR, 100.0, 96_000).iter().map(|&x| pa.process(x).abs()).fold(0.0, f32::max);
        // the clipper stops at 1; the resonance after it rings on a square wave
        assert!(worst <= 3.0, "{worst}");
    }

    #[test]
    fn presence_and_deep_lift_their_ends() {
        let gain = |p: f32, d: f32, f: f64| {
            let mut pa = amp(p, d);
            sine_gain_db(f, SR, 0.01, |x| pa.process(x))
        };
        let presence_lift = gain(1.0, 0.0, 4000.0) - gain(0.0, 0.0, 4000.0);
        let deep_lift = gain(0.0, 1.0, 110.0) - gain(0.0, 0.0, 110.0);
        assert!(presence_lift > 4.0 && presence_lift < 9.5, "{presence_lift}");
        assert!(deep_lift > 3.0 && deep_lift < 10.5, "{deep_lift}");
    }

    #[test]
    fn push_pull_clipping_is_odd_harmonics() {
        let mut pa = amp(0.0, 0.0);
        pa.set_drive(5.0);
        let out: Vec<f32> = sine(220.0, SR, 1.0, 192_000).iter().map(|&x| pa.process(x)).collect();
        let tail = &out[96_000..];
        let second = tone_amplitude(tail, 440.0, SR);
        let third = tone_amplitude(tail, 660.0, SR);
        assert!(third > 0.05 && third > 20.0 * second, "2nd {second} 3rd {third}");
    }
}
