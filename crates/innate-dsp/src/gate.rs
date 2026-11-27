/// Input noise gate with hysteresis and a short hold, so a decaying note closes it once.
#[derive(Clone, Debug)]
pub struct Gate {
    sr: f64,
    threshold: Option<f32>,
    env: f32,
    gain: f32,
    open: bool,
    hold: u32,
    env_release: f32,
    attack: f32,
    release: f32,
}

const HOLD_MS: f64 = 60.0;
/// Slow, because the amp behind the gate squashes the fade: most of it happens at full volume
/// and only the end is heard.
const RELEASE_MS: f64 = 150.0;
/// The gate closes this far below the level that opens it.
const HYSTERESIS: f32 = 0.5;

impl Gate {
    pub fn new(sr: f64) -> Self {
        let coef = |ms: f64| (1.0 - (-1.0 / (ms * 1e-3 * sr)).exp()) as f32;
        Self {
            sr,
            threshold: None,
            env: 0.0,
            gain: 0.0,
            open: false,
            hold: 0,
            env_release: 1.0 - coef(15.0),
            attack: coef(0.3),
            release: coef(RELEASE_MS),
        }
    }

    /// `None` switches the gate off.
    pub fn set_threshold_db(&mut self, db: Option<f32>) {
        self.threshold = db.map(|d| 10f32.powf(d / 20.0));
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn reset(&mut self) {
        self.env = 0.0;
        self.gain = 0.0;
        self.open = false;
        self.hold = 0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let Some(threshold) = self.threshold else {
            return x;
        };
        self.env = x.abs().max(self.env * self.env_release);
        if self.env > threshold {
            self.open = true;
            self.hold = (HOLD_MS * 1e-3 * self.sr) as u32;
        } else if self.env < threshold * HYSTERESIS {
            if self.hold > 0 {
                self.hold -= 1;
            } else {
                self.open = false;
            }
        }
        let (target, coef) = if self.open { (1.0, self.attack) } else { (0.0, self.release) };
        self.gain += (target - self.gain) * coef;
        x * self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{db, rms, sine};

    const SR: f64 = 48_000.0;

    fn gate(db: Option<f32>) -> Gate {
        let mut g = Gate::new(SR);
        g.set_threshold_db(db);
        g
    }

    #[test]
    fn switched_off_it_changes_nothing() {
        let mut g = gate(None);
        for x in sine(440.0, SR, 0.0003, 4800) {
            assert_eq!(g.process(x), x);
        }
    }

    #[test]
    fn noise_under_the_threshold_is_silenced() {
        let mut g = gate(Some(-40.0));
        let loud: Vec<f32> = sine(440.0, SR, 0.5, 4800).iter().map(|&x| g.process(x)).collect();
        assert!(rms(&loud[2400..]) > 0.3);
        let hiss = sine(440.0, SR, 0.001, 96_000);
        let out: Vec<f32> = hiss.iter().map(|&x| g.process(x)).collect();
        assert!(db(rms(&out[72_000..]) / rms(&hiss[72_000..])) < -40.0);
    }

    #[test]
    fn opens_within_two_milliseconds() {
        let mut g = gate(Some(-40.0));
        let input = sine(1000.0, SR, 0.1, 480);
        let out: Vec<f32> = input.iter().map(|&x| g.process(x)).collect();
        let n = 96;
        assert!((out[n + 12] / input[n + 12]) > 0.9, "{}", out[n + 12] / input[n + 12]);
    }

    #[test]
    fn a_decaying_note_closes_it_exactly_once() {
        let mut g = gate(Some(-40.0));
        let mut closings = 0;
        let mut was_open = false;
        for (n, x) in sine(196.0, SR, 0.5, 144_000).into_iter().enumerate() {
            // beating decay, the kind that makes a gate without hysteresis chatter
            let t = n as f32 / SR as f32;
            let wobble = 1.0 + 0.4 * (t * 40.0).sin();
            g.process(x * (-t * 4.0).exp() * wobble);
            if was_open && !g.is_open() {
                closings += 1;
            }
            was_open = g.is_open();
        }
        assert_eq!(closings, 1);
    }
}
