use crate::filters::{Biquad, OnePole};
use crate::gate::Gate;
use crate::oversample::Oversampler;
use crate::poweramp::PowerAmp;
use crate::tonestack::ToneStack;
use crate::tube_stage::{StageSpec, TubeStage};

/// Supply the preamp plates hang on.
const VB: f64 = 367.0;
const RP: f64 = 120e3;
/// Output resistance of a 120k-loaded 12AX7 stage, which the next stage's network sees as its source.
const R_OUT: f64 = 41e3;

/// Corner of the low-pass on every preamp plate.
const PLATE_FC: f64 = 9_000.0;

/// Guitar volts at the input jack for a full-scale sample.
const INPUT_VOLTS: f32 = 1.5;
/// Bottom of the gain pot's travel, so 0 is the edge of breakup and not silence.
const GAIN_FLOOR_DB: f32 = -50.0;
/// How fast channel IV's gain pot gives its level back when turned up from 0. Set so that noon
/// is -18 dB, where 4 on the scale was with a square law: that much gain is the default.
const GAIN_CURVE: f32 = 1.474;
/// Channel II, clean to crunch. Not from a schematic: III's stages with a fuller coupling cap, a
/// gentler gain pot and a pad in front of the last gain stage, set by measurement on a real take
/// so that Gain 0 to 2 keeps the guitar's dynamics, 4 to 6 breaks up and 10 is a rhythm crunch.
const II_GAIN_FLOOR_DB: f32 = -34.0;
const II_GAIN_CURVE: f32 = 1.2;
const II_STAGE_PAD_DB: f32 = -20.0;
const II_MAKEUP_DB: f32 = 3.0;
const VOLUME_FLOOR_DB: f32 = -40.0;
/// Fixed lift after the tone stack: what the Treble knob adds between 5 and 7 (2 dB from about
/// 700 Hz up). The amp was being played with Treble on 10; this leaves room above noon.
const BRIGHT_HZ: f64 = 700.0;
const BRIGHT_DB: f64 = 2.0;
/// Fixed loss between the tone stack and the last preamp tube: 470k into the 470k volume pot,
/// then the resistive mixer that joins the channels. The mixer's 0.16 is a guess.
const VOLUME_FEED: f32 = 0.5 * 0.16;
/// The last preamp tube's low-passes, opened up until the top end matched the reference recordings.
const V4A_MILLER_FC: f64 = 40_000.0;
const V4A_PLATE_FC: f64 = 25_000.0;
/// Plate swing of the last preamp tube that just starts to clip the power amp with Master on 10.
/// At noon the power amp must stay clean, or the output turns into a square wave.
const POWER_AMP_SENSITIVITY: f32 = 1.0 / 41.0;
const MASTER_FLOOR_DB: f32 = -30.0;
/// Puts default settings at the level of the reference recordings, about -23 dBFS RMS.
const OUTPUT_TRIM: f32 = 0.162;
/// How much of the Master's level change is given back at the output, so the knob mostly sets
/// how hard the power amp works instead of blowing up the track level. 0 = none, 1 = all of it.
const MASTER_MAKEUP: f32 = 0.6;

const CONTROL_PERIOD: usize = 16;
const MAX_OVERSAMPLING: usize = 8;
const SMOOTHING_MS: f64 = 20.0;
const CHANNEL_FADE_MS: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Clean to crunch.
    Two,
    Four,
}

/// Knobs are 0..1 (shown as 0..10).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmpParams {
    pub channel: Channel,
    /// Level change in front of everything, for quiet or hot pickups.
    pub input_db: f32,
    /// `None` switches the gate off.
    pub gate_db: Option<f32>,
    pub gain: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub volume: f32,
    pub master: f32,
    pub presence: f32,
    pub deep: f32,
    pub output_db: f32,
}

impl Default for AmpParams {
    fn default() -> Self {
        Self {
            channel: Channel::Two,
            input_db: 0.0,
            gate_db: None,
            gain: 0.5,
            bass: 0.5,
            mid: 0.5,
            treble: 0.5,
            volume: 0.5,
            master: 0.5,
            presence: 0.5,
            deep: 0.5,
            output_db: 0.0,
        }
    }
}

/// Oversampling for the sections around the gain stages, which run at `factor`. The input stage
/// barely distorts and gets about 96 kHz; the back end only distorts with Volume or Master near
/// 10 and gets about 192 kHz. Measured on the reference take: within 0.2 dB of everything at
/// full rate up to 16 kHz, at any Treble and Presence, for a third less CPU.
fn section_rates(factor: usize) -> (usize, usize) {
    ((factor / 4).max(1), (factor / 2).max(1))
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Audio-taper pot: `floor_db` at 0, unity at 1.
fn taper(knob: f32, floor_db: f32) -> f32 {
    db_to_gain(floor_db * (1.0 - knob.clamp(0.0, 1.0)))
}

// Values marked "fitted" were tuned against recordings of a reference amp sim (docs/technical-notes.md,
// "Where the values come from") and no longer match the schematic transcription.

/// What the preamp stages share; every stage sets its own cathode and grid network on top.
const STAGE: StageSpec = StageSpec {
    vb: VB,
    rp: RP,
    plate_fc: PLATE_FC,
    rk: 0.0,
    ck: None,
    c_in: None,
    r_src: 0.0,
    r_shunt: 0.0,
    r_series: 0.0,
    miller_fc: 0.0,
};

/// Where the signal is measured for [`Amp::take_stage_peaks`].
pub const STAGE_NAMES: [&str; 6] = ["V1a out", "V1b out", "V2a out", "V3a out", "V4a out", "power amp in"];

/// The amp in three sections, because only stages that clip need the full oversampling:
/// the input stage (front), the gain stages (middle), and tone stack to power amp (back).
struct Core {
    channel: Channel,
    v1a: TubeStage,
    v1b: TubeStage,
    v2a_two: TubeStage,
    v2a_four: TubeStage,
    v3a: TubeStage,
    tone: ToneStack,
    bright: Biquad,
    v4a: TubeStage,
    v4a_dc: OnePole,
    power: PowerAmp,
    volume: f32,
    peaks: [f32; 6],
}

impl Core {
    /// `sr` is the rate of the gain stages, the other two those of the sections around them.
    fn new(sr: f64, front_sr: f64, back_sr: f64) -> Self {
        Self {
            channel: Channel::Two,
            // guitar straight into the grid
            v1a: TubeStage::new(
                StageSpec { rk: 2.2e3, ck: Some(47e-6), r_src: 10e3, r_shunt: 1e6, miller_fc: 20e3, ..STAGE },
                front_sr,
            ),
            // IV only: 1 nF, 220k, gain pot
            v1b: TubeStage::new(
                StageSpec {
                    rk: 3.3e3,
                    ck: Some(1e-6),
                    c_in: Some(1e-9),
                    r_src: R_OUT + 220e3,
                    r_shunt: 250e3,
                    r_series: 30e3,
                    miller_fc: 12e3,
                    ..STAGE
                },
                sr,
            ),
            // II: 2.2 nF, 220k, gain pot, 47k
            v2a_two: TubeStage::new(
                StageSpec {
                    rk: 680.0,
                    ck: Some(1e-6),
                    c_in: Some(2.2e-9),
                    r_src: R_OUT + 220e3,
                    r_shunt: 250e3,
                    r_series: 107e3,
                    miller_fc: 8e3,
                    ..STAGE
                },
                sr,
            ),
            // IV: 4.7 nF (fitted, was 2.2 nF), 470k over 220k, 47k
            v2a_four: TubeStage::new(
                StageSpec {
                    rk: 680.0,
                    ck: Some(1e-6),
                    c_in: Some(4.7e-9),
                    r_src: R_OUT + 470e3,
                    r_shunt: 220e3,
                    r_series: 47e3,
                    miller_fc: 8e3,
                    ..STAGE
                },
                sr,
            ),
            // 5.6 nF (fitted, was 4.7 nF), two 1M to ground, 470k into the grid; both low-passes
            // fitted, were 3.4 and 9 kHz
            v3a: TubeStage::new(
                StageSpec {
                    rk: 680.0,
                    ck: Some(2.2e-6),
                    c_in: Some(5.6e-9),
                    r_src: R_OUT,
                    r_shunt: 500e3,
                    r_series: 470e3,
                    miller_fc: 5.3e3,
                    plate_fc: 14e3,
                    ..STAGE
                },
                sr,
            ),
            tone: ToneStack::new(back_sr),
            bright: Biquad::high_shelf(BRIGHT_HZ, 0.5, BRIGHT_DB, back_sr),
            // fed from the volume pot's wiper, cathode unbypassed
            v4a: TubeStage::new(
                StageSpec { rk: 640.0, r_src: 1e3, r_shunt: 1e6, r_series: 200e3, miller_fc: V4A_MILLER_FC, plate_fc: V4A_PLATE_FC, ..STAGE },
                back_sr,
            ),
            v4a_dc: OnePole::highpass(15.0, back_sr),
            power: PowerAmp::new(back_sr),
            volume: 0.0,
            peaks: [0.0; 6],
        }
    }

    fn reset(&mut self) {
        self.v1a.reset();
        self.reset_channel_stages();
        self.v3a.reset();
        self.tone.reset();
        self.bright.reset();
        self.v4a.reset();
        self.v4a_dc.reset();
        self.power.reset();
    }

    fn reset_channel_stages(&mut self) {
        self.v1b.reset();
        self.v2a_two.reset();
        self.v2a_four.reset();
    }

    fn front(&mut self, io: &mut [f32]) {
        io.iter_mut().for_each(|s| *s *= INPUT_VOLTS);
        self.v1a.process_block(io);
        note(&mut self.peaks[0], io);
    }

    fn middle(&mut self, io: &mut [f32]) {
        match self.channel {
            Channel::Two => {
                self.v2a_two.process_block(io);
                // II's own: keeps the next stage clean until the Gain knob is well up
                let pad = db_to_gain(II_STAGE_PAD_DB);
                io.iter_mut().for_each(|s| *s *= pad);
            }
            Channel::Four => {
                self.v1b.process_block(io);
                note(&mut self.peaks[1], io);
                self.v2a_four.process_block(io);
            }
        }
        note(&mut self.peaks[2], io);
        self.v3a.process_block(io);
        note(&mut self.peaks[3], io);
        if self.channel == Channel::Two {
            let makeup = db_to_gain(II_MAKEUP_DB);
            io.iter_mut().for_each(|s| *s *= makeup);
        }
    }

    fn back(&mut self, io: &mut [f32]) {
        self.tone.process_block(io);
        self.bright.process_block(io);
        let feed = VOLUME_FEED * self.volume;
        io.iter_mut().for_each(|s| *s *= feed);
        self.v4a.process_block(io);
        self.v4a_dc.process_block(io);
        note(&mut self.peaks[4], io);
        io.iter_mut().for_each(|s| *s *= POWER_AMP_SENSITIVITY);
        note(&mut self.peaks[5], io);
        self.power.process_block(io);
    }
}

fn note(peak: &mut f32, io: &[f32]) {
    *peak = io.iter().fold(*peak, |m, s| m.max(s.abs()));
}

/// Knob settings converted to what the DSP blocks take. `Amp::now` creeps towards `Amp::target`.
#[derive(Clone, Copy)]
struct Smoothed {
    input: f32,
    gain_tap: f32,
    gain_tap_two: f32,
    volume: f32,
    master: f32,
    output: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    presence: f32,
    deep: f32,
}

impl Smoothed {
    fn from(p: &AmpParams) -> Self {
        Self {
            input: db_to_gain(p.input_db),
            gain_tap: db_to_gain(GAIN_FLOOR_DB * (1.0 - p.gain.clamp(0.0, 1.0)).powf(GAIN_CURVE)),
            gain_tap_two: db_to_gain(II_GAIN_FLOOR_DB * (1.0 - p.gain.clamp(0.0, 1.0)).powf(II_GAIN_CURVE)),
            volume: taper(p.volume, VOLUME_FLOOR_DB),
            master: taper(p.master, MASTER_FLOOR_DB),
            output: db_to_gain(p.output_db) * OUTPUT_TRIM * taper(p.master, MASTER_FLOOR_DB).powf(-MASTER_MAKEUP),
            bass: p.bass,
            mid: p.mid,
            treble: p.treble,
            presence: p.presence,
            deep: p.deep,
        }
    }

    fn approach(&mut self, target: &Smoothed, k: f32) {
        macro_rules! step {
            ($($f:ident),*) => { $( self.$f += (target.$f - self.$f) * k; )* };
        }
        step!(input, gain_tap, gain_tap_two, volume, master, output, bass, mid, treble, presence, deep);
    }
}

pub struct Amp {
    sr: f64,
    oversampler: Oversampler,
    gate: Gate,
    core: Core,
    params: AmpParams,
    target: Smoothed,
    now: Smoothed,
    smoothing: f32,
    until_control: usize,
    /// Oversampling of the front and back sections, see [`section_rates`].
    front: usize,
    back: usize,
    /// One control period at the oversampled rate, twice: every rate change goes from one to the other.
    work: [[f32; CONTROL_PERIOD * MAX_OVERSAMPLING]; 2],
    fade: f32,
    fade_step: f32,
}

impl Amp {
    pub fn new(sr: f64) -> Self {
        // measured with the chain test: 8x leaves the worst alias 49 dB under a high-gain note
        Self::with_oversampling(sr, if sr < 50_000.0 { 8 } else if sr < 100_000.0 { 4 } else { 2 })
    }

    pub fn with_oversampling(sr: f64, factor: usize) -> Self {
        let (front, back) = section_rates(factor);
        Self::with_section_rates(sr, factor, front, back)
    }

    /// For measuring what the lower rates of the front and back sections cost.
    pub fn with_section_rates(sr: f64, factor: usize, front: usize, back: usize) -> Self {
        let params = AmpParams::default();
        let target = Smoothed::from(&params);
        let mut amp = Self {
            sr,
            oversampler: Oversampler::new(factor),
            gate: Gate::new(sr),
            core: Core::new(sr * factor as f64, sr * front as f64, sr * back as f64),
            front,
            back,
            params,
            target,
            now: target,
            smoothing: (1.0 - (-(CONTROL_PERIOD as f64) / (SMOOTHING_MS * 1e-3 * sr)).exp()) as f32,
            until_control: 0,
            work: [[0.0; CONTROL_PERIOD * MAX_OVERSAMPLING]; 2],
            fade: 1.0,
            fade_step: (1.0 / (CHANNEL_FADE_MS * 1e-3 * sr)) as f32,
        };
        amp.apply_controls();
        amp
    }

    pub fn set_params(&mut self, params: &AmpParams) {
        self.params = *params;
        self.target = Smoothed::from(params);
        self.gate.set_threshold_db(params.gate_db);
    }

    pub fn oversampling(&self) -> usize {
        self.oversampler.factor()
    }

    pub fn latency_samples(&self) -> u32 {
        self.oversampler.latency_samples()
    }

    pub fn reset(&mut self) {
        self.oversampler.reset();
        self.gate.reset();
        self.core.reset();
        self.core.channel = self.params.channel;
        self.now = self.target;
        self.fade = 1.0;
        self.apply_controls();
    }

    /// Largest level seen at each point of [`STAGE_NAMES`] since the last call.
    pub fn take_stage_peaks(&mut self) -> [f32; 6] {
        std::mem::take(&mut self.core.peaks)
    }

    fn apply_controls(&mut self) {
        let s = &self.now;
        self.core.v1b.set_tap(s.gain_tap);
        self.core.v2a_two.set_tap(s.gain_tap_two);
        self.core.volume = s.volume;
        self.core.tone.set(s.bass, s.mid, s.treble);
        self.core.power.set_drive(s.master);
        self.core.power.set_tone(s.presence, s.deep);
    }

    pub fn process_block(&mut self, io: &mut [f32]) {
        for chunk in io.chunks_mut(CONTROL_PERIOD) {
            for s in chunk.iter_mut() {
                *s = self.gate.process(*s * self.now.input);
            }
            if self.until_control == 0 {
                self.now.approach(&self.target, self.smoothing);
                self.apply_controls();
                self.until_control = CONTROL_PERIOD;
            }
            self.until_control = self.until_control.saturating_sub(chunk.len());

            // up to each section's rate, down again, always from one work buffer into the other
            let [a, b] = &mut self.work;
            let (mut a, mut b) = (&mut a[..], &mut b[..]);
            let (mut rate, mut len) = (1, chunk.len());
            a[..len].copy_from_slice(chunk);
            for (section, target) in [self.front, self.oversampler.factor(), self.back, 1].into_iter().enumerate() {
                while rate < target {
                    self.oversampler.up_stage(rate.trailing_zeros() as usize, &a[..len], &mut b[..len * 2]);
                    std::mem::swap(&mut a, &mut b);
                    (rate, len) = (rate * 2, len * 2);
                }
                while rate > target {
                    self.oversampler.down_stage(rate.trailing_zeros() as usize - 1, &a[..len], &mut b[..len / 2]);
                    std::mem::swap(&mut a, &mut b);
                    (rate, len) = (rate / 2, len / 2);
                }
                match section {
                    0 => self.core.front(&mut a[..len]),
                    1 => self.core.middle(&mut a[..len]),
                    2 => self.core.back(&mut a[..len]),
                    _ => chunk.copy_from_slice(&a[..len]),
                }
            }

            for s in chunk.iter_mut() {
                let switching = self.params.channel != self.core.channel;
                if switching {
                    self.fade = (self.fade - self.fade_step).max(0.0);
                    if self.fade == 0.0 {
                        self.core.channel = self.params.channel;
                        self.core.reset_channel_stages();
                    }
                } else if self.fade < 1.0 {
                    self.fade = (self.fade + self.fade_step).min(1.0);
                }
                *s *= self.now.output * self.fade;
            }
            // a filter that blew up would otherwise stay blown up
            if chunk.iter().any(|s| !s.is_finite()) {
                chunk.fill(0.0);
                self.oversampler.reset();
                self.core.reset();
            }
        }
    }

    pub fn sample_rate(&self) -> f64 {
        self.sr
    }
}
