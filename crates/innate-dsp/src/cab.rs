use fft_convolver::FFTConvolver;

const CONVOLVER_BLOCK: usize = 128;
const CROSSFADE_MS: f64 = 20.0;
const SCRATCH: usize = 256;

/// An impulse response with its convolver already built. Building allocates, so it happens away
/// from the audio thread, and so does dropping.
pub struct PreparedIr {
    convolver: FFTConvolver<f32>,
}

impl PreparedIr {
    pub fn new(ir: &[f32]) -> Result<Self, String> {
        let mut convolver = FFTConvolver::default();
        convolver.init(CONVOLVER_BLOCK, ir).map_err(|e| format!("{e:?}"))?;
        Ok(Self { convolver })
    }
}

/// Cabinet convolution with click-free IR swaps and bypass.
pub struct Cab {
    current: Option<PreparedIr>,
    previous: Option<PreparedIr>,
    retired: Option<PreparedIr>,
    /// 0 = all previous, 1 = all current
    swap_mix: f32,
    /// 0 = bypassed, 1 = cab
    enable_mix: f32,
    enabled: bool,
    step: f32,
    wet: [f32; SCRATCH],
    old: [f32; SCRATCH],
}

impl Cab {
    pub fn new(sr: f64) -> Self {
        Self {
            current: None,
            previous: None,
            retired: None,
            swap_mix: 1.0,
            enable_mix: 1.0,
            enabled: true,
            step: (1.0 / (CROSSFADE_MS * 1e-3 * sr)) as f32,
            wet: [0.0; SCRATCH],
            old: [0.0; SCRATCH],
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    pub fn has_ir(&self) -> bool {
        self.current.is_some()
    }

    /// Starts crossfading to a new IR (or to none). Hands the IR back if the previous swap hasn't
    /// finished or its leftover hasn't been collected yet; try again on a later block.
    pub fn swap(&mut self, next: Option<PreparedIr>) -> Result<(), Option<PreparedIr>> {
        if self.previous.is_some() || self.retired.is_some() || self.swap_mix < 1.0 {
            return Err(next);
        }
        self.previous = std::mem::replace(&mut self.current, next);
        self.swap_mix = 0.0;
        Ok(())
    }

    /// The IR that was swapped out, once its fade is done. Drop it off the audio thread.
    pub fn take_retired(&mut self) -> Option<PreparedIr> {
        self.retired.take()
    }

    pub fn process_block(&mut self, io: &mut [f32]) {
        for chunk in io.chunks_mut(SCRATCH) {
            let n = chunk.len();
            let swapping = self.swap_mix < 1.0;
            let idle = !self.enabled && self.enable_mix == 0.0 && !swapping;
            if idle || (self.current.is_none() && !swapping) {
                // nothing to convolve; keep the bypass fade in step so enabling later is seamless
                self.enable_mix = if self.enabled { 1.0 } else { 0.0 };
                continue;
            }

            match &mut self.current {
                Some(ir) => ir.convolver.process(chunk, &mut self.wet[..n]).unwrap_or(()),
                None => self.wet[..n].copy_from_slice(chunk),
            }
            if swapping {
                match &mut self.previous {
                    Some(ir) => ir.convolver.process(chunk, &mut self.old[..n]).unwrap_or(()),
                    None => self.old[..n].copy_from_slice(chunk),
                }
            }

            let target = if self.enabled { 1.0 } else { 0.0 };
            for i in 0..n {
                let mut wet = self.wet[i];
                if self.swap_mix < 1.0 {
                    wet = self.old[i] * (1.0 - self.swap_mix) + wet * self.swap_mix;
                    self.swap_mix = (self.swap_mix + self.step).min(1.0);
                }
                if self.enable_mix < target {
                    self.enable_mix = (self.enable_mix + self.step).min(1.0);
                } else if self.enable_mix > target {
                    self.enable_mix = (self.enable_mix - self.step).max(0.0);
                }
                chunk[i] = chunk[i] * (1.0 - self.enable_mix) + wet * self.enable_mix;
            }
            if self.swap_mix >= 1.0 && self.previous.is_some() {
                self.retired = self.previous.take();
            }
            if !self.enabled && self.enable_mix == 0.0 && self.swap_mix >= 1.0 {
                // it gets no input while bypassed, and would greet the next note with this one's tail
                if let Some(ir) = &mut self.current {
                    ir.convolver.reset();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{rms, sine};

    const SR: f64 = 48_000.0;

    fn run(cab: &mut Cab, input: &[f32]) -> Vec<f32> {
        let mut out = input.to_vec();
        for block in out.chunks_mut(100) {
            cab.process_block(block);
        }
        out
    }

    fn settle(cab: &mut Cab) {
        run(cab, &vec![0.0; 4800]);
    }

    fn max_step(x: &[f32]) -> f32 {
        x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn without_an_ir_it_passes_audio_through() {
        let mut cab = Cab::new(SR);
        let input = sine(440.0, SR, 0.5, 1000);
        assert_eq!(run(&mut cab, &input), input);
    }

    #[test]
    fn a_unit_impulse_ir_is_the_identity() {
        let mut cab = Cab::new(SR);
        cab.swap(Some(PreparedIr::new(&[1.0, 0.0, 0.0, 0.0]).unwrap())).ok().unwrap();
        settle(&mut cab);
        let input = sine(440.0, SR, 0.5, 2000);
        let out = run(&mut cab, &input);
        assert!(input.iter().zip(&out).all(|(a, b)| (a - b).abs() < 1e-4));
    }

    #[test]
    fn convolves_with_the_ir() {
        let mut cab = Cab::new(SR);
        cab.swap(Some(PreparedIr::new(&[0.0, 0.0, 0.5]).unwrap())).ok().unwrap();
        settle(&mut cab);
        let input = sine(440.0, SR, 0.5, 2000);
        let out = run(&mut cab, &input);
        assert!(input.iter().zip(&out[2..]).all(|(a, b)| (a * 0.5 - b).abs() < 1e-4));
    }

    #[test]
    fn swapping_irs_while_playing_does_not_click() {
        let mut cab = Cab::new(SR);
        cab.swap(Some(PreparedIr::new(&[1.0]).unwrap())).ok().unwrap();
        settle(&mut cab);
        let input = sine(220.0, SR, 0.5, 9600);
        let mut out = run(&mut cab, &input[..4800]);
        let normal = max_step(&out);
        cab.swap(Some(PreparedIr::new(&[-0.2]).unwrap())).ok().unwrap();
        out.extend(run(&mut cab, &input[4800..]));
        assert!(max_step(&out) <= normal * 1.2, "{} vs {normal}", max_step(&out));
        assert!((rms(&out[8000..]) / rms(&input[8000..]) - 0.2).abs() < 0.01);
        assert!(cab.take_retired().is_some());
    }

    #[test]
    fn a_second_swap_waits_for_the_first() {
        let mut cab = Cab::new(SR);
        cab.swap(Some(PreparedIr::new(&[1.0]).unwrap())).ok().unwrap();
        assert!(cab.swap(Some(PreparedIr::new(&[0.5]).unwrap())).is_err());
        settle(&mut cab);
        assert!(cab.swap(Some(PreparedIr::new(&[0.5]).unwrap())).is_ok());
    }

    #[test]
    fn switching_the_cab_back_on_does_not_replay_old_audio() {
        let mut cab = Cab::new(SR);
        let echo: Vec<f32> = (0..4800).map(|n| if n % 480 == 0 { 0.5 } else { 0.0 }).collect();
        cab.swap(Some(PreparedIr::new(&echo).unwrap())).ok().unwrap();
        settle(&mut cab);
        cab.set_enabled(false);
        run(&mut cab, &sine(220.0, SR, 0.5, 4800));
        cab.set_enabled(true);
        let out = run(&mut cab, &vec![0.0; 9600]);
        assert_eq!(crate::analysis::peak(&out), 0.0);
    }

    #[test]
    fn bypass_fades_instead_of_jumping() {
        let mut cab = Cab::new(SR);
        cab.swap(Some(PreparedIr::new(&[-0.5]).unwrap())).ok().unwrap();
        settle(&mut cab);
        let input = sine(220.0, SR, 0.5, 9600);
        let mut out = run(&mut cab, &input[..4800]);
        cab.set_enabled(false);
        out.extend(run(&mut cab, &input[4800..]));
        assert!(max_step(&out) <= max_step(&input) * 1.2);
        assert!(input[8000..].iter().zip(&out[8000..]).all(|(a, b)| (a - b).abs() < 1e-4));
    }
}
