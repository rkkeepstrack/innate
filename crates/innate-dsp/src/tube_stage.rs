use crate::filters::{fused, OnePole};
use crate::koren::loaded_plate_current;

const TABLE_LEN: usize = 4096;
const V_MIN: f64 = -16.0;
const V_MAX: f64 = 4.0;
/// Grid-to-cathode resistance once the grid goes positive and starts drawing current.
const R_GRID_ON: f64 = 2_000.0;
/// Samples by which the tube lookup trails the cathode voltage, see `TubeStage::tube`.
const LAG: usize = 4;

/// One common-cathode 12AX7 stage and the network that feeds its grid:
///
/// ```text
/// source ─ r_src ─ c_in ─┬─ (tap) ─ r_series ─ grid
///                      r_shunt
///                        ⏚
/// ```
#[derive(Clone, Debug)]
pub struct StageSpec {
    pub vb: f64,
    pub rp: f64,
    pub rk: f64,
    /// Cathode bypass cap; `None` leaves the cathode resistor unbypassed.
    pub ck: Option<f64>,
    /// Coupling cap; `None` for a stage fed directly (the input stage).
    pub c_in: Option<f64>,
    pub r_src: f64,
    pub r_shunt: f64,
    pub r_series: f64,
    /// Low-pass formed by the resistance in front of the grid and the Miller capacitance.
    pub miller_fc: f64,
    /// Low-pass of the cap across the plate resistor.
    pub plate_fc: f64,
}

#[derive(Clone, Debug)]
pub struct TubeStage {
    spec: StageSpec,
    table: Vec<f64>,
    divider: f64,
    tap: f64,
    vk0: f64,
    vp0: f64,
    vk: f64,
    /// The cathode voltage one to four samples ago.
    vk_lag: [f64; LAG],
    vc: f64,
    // reciprocals and products of the spec, so the audio loop has no divisions
    table_scale: f64,
    grid_conductance: f64,
    leak_conductance: f64,
    cap_charge: f64,
    cathode_charge: f64,
    cathode_conductance: f64,
    miller: OnePole,
    plate: OnePole,
}

impl TubeStage {
    pub fn new(spec: StageSpec, sr: f64) -> Self {
        let i0 = loaded_plate_current(0.0, spec.vb, spec.rp, spec.rk, 0.0);
        let vk0 = i0 * spec.rk;
        let vp0 = spec.vb - i0 * spec.rp;
        // Bypassed: indexed by grid-cathode voltage, cathode held at its bias.
        // Unbypassed: the cathode follows the current at once, so everything is a fixed function
        // of the voltage in front of the grid resistor, grid conduction included. Looking the
        // cathode up a few samples late, as the bypassed stages may, cost half a dB over 10 kHz
        // here once the stage ran at a lower rate.
        let volts = |n: usize| V_MIN + (V_MAX - V_MIN) * n as f64 / (TABLE_LEN - 1) as f64;
        let table: Vec<f64> = match spec.ck {
            Some(_) => (0..TABLE_LEN).map(|n| loaded_plate_current(volts(n) + vk0, spec.vb, spec.rp, 0.0, vk0)).collect(),
            None => {
                // Current for each grid voltage first, then the voltage in front of the grid
                // resistor that puts the grid there: the same, unless the grid is above the
                // cathode and conducts, which drops the difference across the resistor.
                let grid_share = spec.r_series / (spec.r_series + R_GRID_ON);
                let by_grid: Vec<(f64, f64)> = (0..TABLE_LEN)
                    .map(|n| {
                        let vg = volts(n);
                        let ip = loaded_plate_current(vg, spec.vb, spec.rp, spec.rk, 0.0);
                        let vk = ip * spec.rk;
                        (if vg > vk { (vg - grid_share * vk) / (1.0 - grid_share) } else { vg }, ip)
                    })
                    .collect();
                let mut at = 0;
                (0..TABLE_LEN)
                    .map(|n| {
                        let v = volts(n);
                        while at + 2 < TABLE_LEN && by_grid[at + 1].0 < v {
                            at += 1;
                        }
                        let ((v0, i0), (v1, i1)) = (by_grid[at], by_grid[at + 1]);
                        i0 + (i1 - i0) * ((v - v0) / (v1 - v0)).clamp(0.0, 1.0)
                    })
                    .collect()
            }
        };
        // one more, so the top position has a neighbour to interpolate with
        let table = [table.as_slice(), &table[TABLE_LEN - 1..]].concat();
        let mut stage = Self {
            divider: spec.r_shunt / (spec.r_src + spec.r_shunt),
            miller: OnePole::lowpass(spec.miller_fc, sr),
            plate: OnePole::lowpass(spec.plate_fc, sr),
            table,
            tap: 1.0,
            vk0,
            vp0,
            vk: vk0,
            vk_lag: [vk0; LAG],
            vc: 0.0,
            table_scale: (TABLE_LEN - 1) as f64 / (V_MAX - V_MIN),
            grid_conductance: 1.0 / (spec.r_series + R_GRID_ON),
            leak_conductance: 1.0 / (spec.r_src + spec.r_shunt),
            cap_charge: spec.c_in.map_or(0.0, |c| 1.0 / (sr * c)),
            cathode_charge: spec.ck.map_or(0.0, |ck| 1.0 / (sr * ck)),
            cathode_conductance: 1.0 / spec.rk,
            spec,
        };
        // settle on the interpolated table's own idle point, or silence would come out as a DC step
        if stage.spec.ck.is_some() {
            let (mut lo, mut hi) = (0.0, 20.0);
            for _ in 0..60 {
                let vk = 0.5 * (lo + hi);
                if stage.spec.rk * stage.current(-vk) > vk {
                    lo = vk;
                } else {
                    hi = vk;
                }
            }
            stage.vk0 = 0.5 * (lo + hi);
            stage.vp0 = stage.spec.vb - stage.current(-stage.vk0) * stage.spec.rp;
        } else {
            stage.vp0 = stage.spec.vb - stage.current(0.0) * stage.spec.rp;
            stage.vk0 = stage.current(0.0) * stage.spec.rk;
        }
        stage.vk = stage.vk0;
        stage.vk_lag = [stage.vk0; LAG];
        stage
    }

    /// Position of a pot wiper between the shunt resistor's top (1.0) and ground (0.0).
    pub fn set_tap(&mut self, tap: f32) {
        self.tap = tap as f64;
    }

    pub fn reset(&mut self) {
        self.vk = self.vk0;
        self.vk_lag = [self.vk0; LAG];
        self.vc = 0.0;
        self.miller.reset();
        self.plate.reset();
    }

    #[inline]
    fn current(&self, v: f64) -> f64 {
        let pos = ((v - V_MIN) * self.table_scale).clamp(0.0, (TABLE_LEN - 1) as f64);
        let i = (pos as usize).min(TABLE_LEN - 2);
        let frac = pos - i as f64;
        self.table[i] * (1.0 - frac) + self.table[i + 1] * frac
    }

    /// Volts in (from the previous stage), AC plate volts out.
    pub fn process(&mut self, vs: f32) -> f32 {
        let mut one = [vs];
        self.process_block(&mut one);
        one[0]
    }

    pub fn process_block(&mut self, io: &mut [f32]) {
        self.miller.process_block(io);
        self.tube(io);
        self.plate.process_block(io);
    }

    /// The tube itself. Each sample needs the cathode voltage, which needs the previous sample's
    /// current: a chain the CPU can't overlap. So the lookup works with the cathode voltage of
    /// four samples ago; the cathode moves millivolts per sample, and the stage runs twice as fast.
    ///
    /// The rest is arranged to keep the wait from one sample to the next short: grid conduction
    /// and the clamps are min/max instead of branches, and nothing goes through an integer and back.
    fn tube(&mut self, io: &mut [f32]) {
        let s = &self.spec;
        let gain = self.tap * self.divider;
        let (scale, table) = (self.table_scale, &self.table[..TABLE_LEN + 1]);
        let (rp, offset) = (s.rp, s.vb - self.vp0);
        let (mut vc, mut vk, [mut vk1, mut vk2, mut vk3, mut vk4]) = (self.vc, self.vk, self.vk_lag);

        // Coupling cap: vc' = vc * keep + vs * leak + ig * bias, where grid current ig has nowhere
        // to go but into the cap, which is what shifts the bias. ig is 0 or grid_g * (vt - vk),
        // whichever is larger, so vc' is the larger of the two results: one multiply-add each.
        // Without a coupling cap, keep is 1, the rest 0, and vc stays 0.
        let leak = self.cap_charge * self.leak_conductance;
        let keep = 1.0 - leak;
        let bias_g = self.cap_charge * self.tap * self.grid_conductance;
        let keep_conducting = keep - bias_g * gain;

        // Grid conduction as a second slope: above the cathode the grid follows only this much.
        let conducting = 1.0 - self.grid_conductance * s.r_series;
        let top = (TABLE_LEN - 1) as f64;
        let base = -V_MIN * scale;
        let bypassed = s.ck.is_some();
        let (charge, cathode_keep, rk) = (self.cathode_charge, 1.0 - self.cathode_charge * self.cathode_conductance, s.rk);

        for x in io.iter_mut() {
            let vs = *x as f64;
            let gvs = gain * vs;
            let vt = fused(-gain, vc, gvs);
            let fed = vs * leak;
            vc = fused(vc, keep, fed).max(fused(vc, keep_conducting, fused(bias_g, gvs - vk4, fed)));

            let u = vt - vk4;
            // an unbypassed stage's table already contains its grid conduction
            let reach = if bypassed { (u * scale).min(u * scale * conducting) } else { vt * scale };
            let pos = (reach + base).max(0.0).min(top);
            let i = (pos as usize) & (TABLE_LEN - 1);
            let ip = fused(table[i + 1] - table[i], pos - pos.floor(), table[i]);

            (vk4, vk3, vk2, vk1) = (vk3, vk2, vk1, vk);
            vk = if bypassed { fused(vk, cathode_keep, charge * ip) } else { ip * rk };
            *x = (offset - ip * rp) as f32;
        }
        // min and max swallow a NaN, the cap keeps it: hand it on, or the amp never learns that
        // something blew up
        if !vc.is_finite() {
            io.fill(f32::NAN);
        }
        (self.vc, self.vk, self.vk_lag) = (vc, vk, [vk1, vk2, vk3, vk4]);
    }

    /// Voltage the coupling cap has been charged to by grid current.
    pub fn bias_shift(&self) -> f64 {
        self.vc
    }

    /// Mid-band voltage gain around the bias point (negative: the stage inverts).
    pub fn small_signal_gain(&self) -> f64 {
        let dv = 0.01;
        let at = |vg: f64| match self.spec.ck {
            Some(_) => self.current(vg - self.vk0),
            None => self.current(vg),
        };
        -(at(dv) - at(-dv)) / (2.0 * dv) * self.spec.rp
    }

    pub fn bias_voltage(&self) -> f64 {
        self.vk0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::sine;

    const SR: f64 = 192_000.0;

    fn bypassed() -> StageSpec {
        StageSpec {
            vb: 367.0,
            rp: 120e3,
            rk: 680.0,
            ck: Some(2.2e-6),
            c_in: Some(4.7e-9),
            r_src: 41e3,
            r_shunt: 500e3,
            r_series: 470e3,
            miller_fc: 20_000.0,
            plate_fc: 40_000.0,
        }
    }

    #[test]
    fn bypassed_stage_has_12ax7_gain_and_inverts() {
        let stage = TubeStage::new(bypassed(), SR);
        let gain = stage.small_signal_gain();
        assert!(gain < -45.0 && gain > -75.0, "gain {gain}");
        assert!(stage.bias_voltage() > 0.8 && stage.bias_voltage() < 2.5);
    }

    #[test]
    fn unbypassed_stage_has_less_gain() {
        let spec = StageSpec { ck: None, rk: 640.0, ..bypassed() };
        let gain = TubeStage::new(spec, SR).small_signal_gain();
        let full = TubeStage::new(bypassed(), SR).small_signal_gain();
        assert!(gain < -30.0 && gain > full + 8.0, "gain {gain} vs {full}");
    }

    #[test]
    fn small_signal_through_the_whole_stage_matches_the_gain() {
        let mut stage = TubeStage::new(bypassed(), SR);
        let expected = stage.small_signal_gain().abs() * 500.0 / 541.0;
        let out: Vec<f32> = sine(1000.0, SR, 0.01, 96_000).iter().map(|&x| stage.process(x)).collect();
        let peak = crate::analysis::peak(&out[48_000..]) as f64;
        assert!((peak / 0.01 / expected - 1.0).abs() < 0.1, "{} vs {expected}", peak / 0.01);
    }

    #[test]
    fn overdrive_clips_asymmetrically_and_stays_bounded() {
        let mut stage = TubeStage::new(bypassed(), SR);
        let out: Vec<f32> = sine(400.0, SR, 30.0, 96_000).iter().map(|&x| stage.process(x)).collect();
        let tail = &out[48_000..];
        let hi = tail.iter().cloned().fold(f32::MIN, f32::max);
        let lo = tail.iter().cloned().fold(f32::MAX, f32::min);
        // cutoff sends the plate up to the supply, grid conduction stops it on the way down
        assert!(hi > 50.0 && hi < 367.0, "hi {hi}");
        assert!(lo < -20.0 && lo > -367.0, "lo {lo}");
        assert!((hi / -lo - 1.0).abs() > 0.2, "hi {hi} lo {lo}");
    }

    #[test]
    fn overdrive_shifts_the_bias_and_silence_restores_it() {
        let mut stage = TubeStage::new(bypassed(), SR);
        // averaged over whole cycles, so the cap's ordinary AC swing drops out
        let mut mean = 0.0;
        for (n, x) in sine(2000.0, SR, 60.0, 19_200).into_iter().enumerate() {
            stage.process(x);
            if n >= 9_600 {
                mean += stage.bias_shift() / 9_600.0;
            }
        }
        assert!(mean > 0.5, "shift {mean}");
        for _ in 0..(SR * 0.3) as usize {
            stage.process(0.0);
        }
        assert!(stage.bias_shift().abs() < 0.05);
    }

    #[test]
    fn coupling_cap_cuts_bass() {
        let spec = StageSpec { c_in: Some(1e-9), r_src: 261e3, r_shunt: 250e3, r_series: 47e3, ..bypassed() };
        let gain_at = |f: f64| {
            let mut stage = TubeStage::new(spec.clone(), SR);
            crate::analysis::sine_gain_db(f, SR, 0.005, |x| stage.process(x))
        };
        assert!(gain_at(2000.0) - gain_at(80.0) > 9.0);
    }
}
