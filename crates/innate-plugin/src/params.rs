use nice_plug::prelude::*;
use innate_dsp::amp::{AmpParams, Channel};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

/// The Gate knob's lowest position switches the gate off.
pub const GATE_OFF_DB: f32 = -80.0;

#[derive(Enum, Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChannelChoice {
    #[id = "ii"]
    #[name = "II"]
    Two,
    #[id = "iv"]
    #[name = "IV"]
    Four,
}

#[derive(Params)]
pub struct InnateParams {
    #[id = "channel"]
    pub channel: EnumParam<ChannelChoice>,
    #[id = "input"]
    pub input: FloatParam,
    #[id = "gate"]
    pub gate: FloatParam,
    #[id = "gain"]
    pub gain: FloatParam,
    #[id = "bass"]
    pub bass: FloatParam,
    #[id = "mid"]
    pub mid: FloatParam,
    #[id = "treble"]
    pub treble: FloatParam,
    #[id = "volume"]
    pub volume: FloatParam,
    #[id = "master"]
    pub master: FloatParam,
    #[id = "presence"]
    pub presence: FloatParam,
    #[id = "deep"]
    pub deep: FloatParam,
    #[id = "cab_on"]
    pub cab_on: BoolParam,
    /// What the host's bypass button switches, in hosts that hand bypassing to the plugin.
    #[id = "bypass"]
    pub bypass: BoolParam,
    #[id = "output"]
    pub output: FloatParam,

    #[persist = "ir_path"]
    pub ir_path: IrPath,
}

/// Path of the cab IR, empty for none. It counts its changes, because the host restores a
/// session by writing here and tells nobody.
#[derive(Default)]
pub struct IrPath {
    path: Mutex<String>,
    version: AtomicU64,
}

impl IrPath {
    pub fn get(&self) -> String {
        self.path.lock().unwrap().clone()
    }

    pub fn set(&self, path: String) {
        *self.path.lock().unwrap() = path;
        self.version.fetch_add(1, Relaxed);
    }

    pub fn version(&self) -> u64 {
        self.version.load(Relaxed)
    }
}

impl<'a> nice_plug::params::persist::PersistentField<'a, String> for IrPath {
    fn set(&self, new_value: String) {
        IrPath::set(self, new_value);
    }

    fn map<F, R>(&self, f: F) -> R
    where
        F: Fn(&String) -> R,
    {
        f(&self.path.lock().unwrap())
    }
}

fn knob(name: &str, default: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 10.0 })
        .with_value_to_string(formatters::v2s_f32_rounded(1))
}

impl Default for InnateParams {
    fn default() -> Self {
        Self {
            channel: EnumParam::new("Channel", ChannelChoice::Four),
            input: FloatParam::new("Input", 0.0, FloatRange::Linear { min: -12.0, max: 12.0 })
                .with_unit(" dB")
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            gate: FloatParam::new("Gate", -60.0, FloatRange::Linear { min: GATE_OFF_DB, max: -20.0 })
                .with_value_to_string(std::sync::Arc::new(|db| {
                    if db <= GATE_OFF_DB + 0.5 { "Off".to_string() } else { format!("{db:.0} dB") }
                }))
                .with_string_to_value(std::sync::Arc::new(|text| {
                    let text = text.trim();
                    if text.eq_ignore_ascii_case("off") {
                        return Some(GATE_OFF_DB);
                    }
                    text.trim_end_matches("dB").trim().parse().ok()
                })),
            gain: knob("Gain", 5.0),
            bass: knob("Bass", 5.0),
            mid: knob("Mid", 5.0),
            treble: knob("Treble", 5.0),
            volume: knob("Volume", 5.0),
            master: knob("Master", 5.0),
            presence: knob("Presence", 5.0),
            deep: knob("Deep", 5.0),
            cab_on: BoolParam::new("Cab", true),
            bypass: BoolParam::new("Bypass", false).make_bypass(),
            output: FloatParam::new("Output", 0.0, FloatRange::Linear { min: -24.0, max: 12.0 })
                .with_unit(" dB")
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            ir_path: IrPath::default(),
        }
    }
}

impl InnateParams {
    pub fn amp_params(&self) -> AmpParams {
        let gate = self.gate.value();
        AmpParams {
            channel: match self.channel.value() {
                ChannelChoice::Two => Channel::Two,
                ChannelChoice::Four => Channel::Four,
            },
            input_db: self.input.value(),
            gate_db: (gate > GATE_OFF_DB + 0.5).then_some(gate),
            gain: self.gain.value() / 10.0,
            bass: self.bass.value() / 10.0,
            mid: self.mid.value() / 10.0,
            treble: self.treble.value() / 10.0,
            volume: self.volume.value() / 10.0,
            master: self.master.value() / 10.0,
            presence: self.presence.value() / 10.0,
            deep: self.deep.value() / 10.0,
            output_db: self.output.value(),
        }
    }
}
