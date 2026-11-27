use nice_plug::{editor::dpi::LogicalSize, prelude::*};
use nice_plug_egui::{create_egui_editor, EguiEditor, EguiEditorState, EguiNiceSettings};
use innate_dsp::amp::Amp;
use innate_dsp::cab::{Cab, PreparedIr};
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};

pub mod editor;
pub mod params;
pub mod shared;

use editor::InnateEditor;
use params::InnateParams;
use shared::{IrStatus, Shared};

/// Peak meters fall this much per second.
const METER_FALL_DB_PER_S: f32 = 30.0;

pub enum Task {
    /// Read the file `ir_path` points at and hand it to the audio thread.
    LoadIr,
    /// Free the IRs the audio thread is done with.
    DropRetired,
}

/// What the loader hands the audio thread: an IR to fade to, or `None` to unload the cab.
type CabChange = Option<PreparedIr>;
/// Only the newest change matters, so this holds one. The audio thread only ever tries the lock.
type Handoff = Arc<Mutex<Option<CabChange>>>;

pub struct Innate {
    params: Arc<InnateParams>,
    shared: Arc<Shared>,
    editor_state: Arc<EguiEditorState>,
    editor: Option<InnateEditor>,

    amp: Option<Amp>,
    cab: Option<Cab>,
    mono: Vec<f32>,
    meter_fall: f32,

    handoff: Handoff,
    /// Taken from the handoff, waiting for the cab to finish its previous swap.
    pending: Option<CabChange>,
    /// `ir_path` version the loader was last asked to load.
    requested: u64,
    retired: rtrb::Producer<PreparedIr>,
    /// The loader's end of the retired queue, until the task executor takes it.
    retired_rx: Option<rtrb::Consumer<PreparedIr>>,
}

impl Default for Innate {
    fn default() -> Self {
        let params = Arc::new(InnateParams::default());
        let shared = Arc::new(Shared::default());
        let (retired, retired_rx) = rtrb::RingBuffer::new(8);
        Self {
            editor: Some(InnateEditor::new(params.clone(), shared.clone())),
            editor_state: EguiEditorState::from_size(LogicalSize::new(editor::layout::SIZE[0], editor::layout::SIZE[1]), 1.0),
            params,
            shared,
            amp: None,
            cab: None,
            mono: Vec::new(),
            meter_fall: 1.0,
            handoff: Handoff::default(),
            pending: None,
            requested: 0,
            retired,
            retired_rx: Some(retired_rx),
        }
    }
}

impl Innate {
    /// Sends an IR the audio thread is done with to where freeing it is allowed.
    fn retire(&mut self, ir: PreparedIr, context: &mut impl ProcessContext<Self>) {
        if self.retired.push(ir).is_ok() {
            context.execute_background(Task::DropRetired);
        }
    }
}

/// Runs off the audio thread. Asked more often than needed (by the editor, by activation, by the
/// audio thread noticing a new path), so it remembers what it already loaded.
struct Loader {
    params: Arc<InnateParams>,
    shared: Arc<Shared>,
    handoff: Handoff,
    /// `ir_path` version and sample rate of the last load.
    done: Option<(u64, f32)>,
}

impl Loader {
    fn load(&mut self) {
        let version = self.params.ir_path.version();
        let sr = self.shared.sample_rate.load(Relaxed);
        if sr <= 0.0 || self.done == Some((version, sr)) {
            // not activated yet (activation asks again), or nothing new
            return;
        }
        let rate_changed = self.done.is_some_and(|(_, loaded_at)| loaded_at != sr);
        let change = load_ir(&self.params.ir_path.get(), sr as f64, &self.shared);
        let stale = {
            let mut handoff = self.handoff.lock().unwrap();
            match change {
                Some(change) => handoff.replace(change),
                // an IR resampled for the old rate must not reach the new cab
                None if rate_changed => handoff.take(),
                None => None,
            }
        };
        drop(stale);
        self.done = Some((version, sr));
        self.shared.repaint.request_repaint();
    }
}

/// `None` keeps whatever cab is playing.
/// The cab a fresh instance plays through, and what an empty path means.
static BUILT_IN_IR: &[u8] = include_bytes!("../assets/default_ir.wav");

fn load_ir(path: &str, sr: f64, shared: &Shared) -> Option<CabChange> {
    let built_in = path.is_empty();
    let name = match Path::new(path).file_name() {
        _ if built_in => shared::BUILT_IN_NAME.to_string(),
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.to_string(),
    };
    *shared.ir_status.lock().unwrap() = IrStatus::Loading(name.clone());
    let ir = if built_in { innate_dsp::ir::load_bytes(BUILT_IN_IR, sr) } else { innate_dsp::ir::load(Path::new(path), sr) };
    let loaded = ir.map_err(|e| e.to_string()).and_then(|ir| Ok((ir.len(), PreparedIr::new(&ir)?)));
    match loaded {
        Ok((len, prepared)) => {
            let ms = len as f64 / sr * 1000.0;
            *shared.ir_status.lock().unwrap() = IrStatus::Loaded(format!("{name} · {:.0} kHz · {ms:.0} ms", sr / 1000.0));
            Some(Some(prepared))
        }
        Err(e) => {
            let missing = !built_in && !Path::new(path).exists();
            *shared.ir_status.lock().unwrap() =
                IrStatus::Failed(if missing { format!("missing: {name}, cab bypassed") } else { format!("{name}: {e}") });
            // a file that vanished must not leave another cab playing under its name
            missing.then_some(None)
        }
    }
}

impl Plugin for Innate {
    const NAME: &'static str = "Innate";
    const VENDOR: &'static str = "Raphael Kalinowski";
    const URL: &'static str = "https://example.invalid/innate";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(2),
            main_output_channels: NonZeroU32::new(2),
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: NonZeroU32::new(1),
            main_output_channels: NonZeroU32::new(1),
            ..AudioIOLayout::const_default()
        },
    ];

    type Editor = EguiEditor<InnateEditor>;
    type SysExMessage = ();
    type BackgroundTask = Task;

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn task_executor(&mut self) -> TaskExecutor<Self> {
        let loader = Mutex::new(Loader {
            params: self.params.clone(),
            shared: self.shared.clone(),
            handoff: self.handoff.clone(),
            done: None,
        });
        let retired = Mutex::new(self.retired_rx.take().expect("task executor requested twice"));
        Box::new(move |task| match task {
            Task::LoadIr => loader.lock().unwrap().load(),
            Task::DropRetired => {
                let mut retired = retired.lock().unwrap();
                while retired.pop().is_ok() {}
            }
        })
    }

    fn editor(&mut self, async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        let mut editor = self.editor.take()?;
        editor.set_executor(async_executor);
        // The meters want 60 redraws a second, and an amp that the host has bypassed must still
        // get to draw itself dark; egui's own "repaint after" timer fired only now and then.
        let (shared, state) = (Arc::downgrade(&self.shared), self.editor_state.clone());
        std::thread::spawn(move || {
            while let Some(shared) = shared.upgrade() {
                let open = state.is_open();
                if open {
                    shared.repaint.request_repaint();
                }
                drop(shared);
                std::thread::sleep(std::time::Duration::from_millis(if open { 16 } else { 250 }));
            }
        });
        create_egui_editor(self.editor_state.clone(), self.shared.repaint.clone(), EguiNiceSettings::new(), editor)
    }

    fn activate(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl ActivateContext<Self>,
    ) -> bool {
        let sr = buffer_config.sample_rate as f64;
        if self.amp.as_ref().map(|a| a.sample_rate()) != Some(sr) {
            let mut amp = Amp::new(sr);
            amp.set_params(&self.params.amp_params());
            amp.reset();
            self.amp = Some(amp);
            self.cab = Some(Cab::new(sr));
            self.pending = None;
        }
        self.mono.resize(buffer_config.max_buffer_size as usize, 0.0);
        self.meter_fall = 10f32.powf(-METER_FALL_DB_PER_S / 20.0 * buffer_config.max_buffer_size as f32 / sr as f32);
        self.shared.sample_rate.store(sr as f32, Relaxed);
        self.shared.block_seconds.store(buffer_config.max_buffer_size as f32 / sr as f32, Relaxed);
        context.set_latency_samples(self.amp.as_ref().map_or(0, Amp::latency_samples));

        self.requested = self.params.ir_path.version();
        context.execute(Task::LoadIr);
        true
    }

    fn stop_processing(&mut self) {
        self.shared.suspended.store(true, Relaxed);
        self.shared.repaint.request_repaint();
    }

    fn deactivate(&mut self) {
        self.shared.suspended.store(true, Relaxed);
        self.shared.repaint.request_repaint();
    }

    fn reset(&mut self) {
        if let Some(amp) = &mut self.amp {
            amp.set_params(&self.params.amp_params());
            amp.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        if self.amp.is_none() || self.cab.is_none() {
            return ProcessStatus::Normal;
        }
        self.shared.blocks.fetch_add(1, Relaxed);
        self.shared.suspended.store(false, Relaxed);
        let bypassed = self.params.bypass.value();
        self.shared.bypassed.store(bypassed, Relaxed);
        if bypassed {
            // The guitar passes untouched. It arrives a few samples early, because the host
            // still compensates for the oversampling delay; nobody mixes a bypassed amp that tightly.
            return ProcessStatus::KeepAlive;
        }

        // the host restores a session by writing the path; nothing else announces it
        let version = self.params.ir_path.version();
        if version != self.requested {
            self.requested = version;
            context.execute_background(Task::LoadIr);
        }
        let arrived = self.handoff.try_lock().ok().and_then(|mut handoff| handoff.take());
        if let Some(next) = arrived {
            // a newer IR overtook one that never got its turn
            if let Some(Some(stale)) = self.pending.replace(next) {
                self.retire(stale, context);
            }
        }
        let (Some(amp), Some(cab)) = (&mut self.amp, &mut self.cab) else {
            return ProcessStatus::Normal;
        };
        if let Some(next) = self.pending.take() {
            if let Err(back) = cab.swap(next) {
                self.pending = Some(back);
            }
        }

        let n = buffer.samples().min(self.mono.len());
        let channels = buffer.as_slice();
        let mono = &mut self.mono[..n];
        mono.fill(0.0);
        for channel in channels.iter() {
            for (m, s) in mono.iter_mut().zip(channel.iter()) {
                *m += *s / channels.len() as f32;
            }
        }
        let amp_params = self.params.amp_params();
        // the meter shows what reaches the amp, so Level can be set by it
        let in_peak = mono.iter().fold(0.0f32, |m, s| m.max(s.abs())) * 10f32.powf(amp_params.input_db / 20.0);

        amp.set_params(&amp_params);
        cab.set_enabled(self.params.cab_on.value());
        amp.process_block(mono);
        cab.process_block(mono);

        let out_peak = mono.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        for channel in channels.iter_mut() {
            channel[..n].copy_from_slice(mono);
        }

        if let Some(old) = cab.take_retired() {
            self.retire(old, context);
        }
        if self.editor_state.is_open() {
            let fall = self.meter_fall;
            self.shared.in_peak.store(in_peak.max(self.shared.in_peak.load(Relaxed) * fall), Relaxed);
            self.shared.out_peak.store(out_peak.max(self.shared.out_peak.load(Relaxed) * fall), Relaxed);
        }
        // not Normal: a host that stops calling quiet plugins would look like a bypass to the editor
        ProcessStatus::KeepAlive
    }
}

impl ClapPlugin for Innate {
    const CLAP_ID: &'static str = "dev.rakali.innate";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("High gain guitar amp with a cab IR loader");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] =
        &[ClapFeature::AudioEffect, ClapFeature::Distortion, ClapFeature::Mono, ClapFeature::Stereo];
}

impl Vst3Plugin for Innate {
    const VST3_CLASS_ID: [u8; 16] = *b"InnateAmpRakali1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Distortion];
}

nice_export_clap!(Innate);
nice_export_vst3!(Innate);

#[cfg(test)]
mod tests {
    use super::*;

    fn write_ir(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("innate-plugin-test-{}-{name}.wav", std::process::id()));
        let rate = 44_100u32;
        let mut bytes = Vec::new();
        // 100 frames of 16-bit mono PCM, written by hand to keep a WAV writer out of this crate
        let data_len = 200u32;
        bytes.extend(b"RIFF");
        bytes.extend((36 + data_len).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 2).to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(data_len.to_le_bytes());
        for n in 0..100i32 {
            bytes.extend(((20_000 - n * 200) as i16).to_le_bytes());
        }
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn loader(path: &str, sr: f32) -> Loader {
        let params = Arc::new(InnateParams::default());
        params.ir_path.set(path.to_string());
        let shared = Arc::new(Shared::default());
        shared.sample_rate.store(sr, Relaxed);
        Loader { params, shared, handoff: Handoff::default(), done: None }
    }

    fn take(loader: &Loader) -> Option<CabChange> {
        loader.handoff.lock().unwrap().take()
    }

    fn status(loader: &Loader) -> IrStatus {
        loader.shared.ir_status.lock().unwrap().clone()
    }

    #[test]
    fn loading_waits_until_the_sample_rate_is_known() {
        let path = write_ir("early");
        let mut loader = loader(path.to_str().unwrap(), 0.0);
        loader.load();
        assert!(take(&loader).is_none());
        loader.shared.sample_rate.store(48_000.0, Relaxed);
        loader.load();
        std::fs::remove_file(&path).ok();
        assert!(matches!(take(&loader), Some(Some(_))));
    }

    #[test]
    fn an_empty_path_loads_the_built_in_cab() {
        let mut loader = loader("", 48_000.0);
        loader.load();
        assert!(matches!(take(&loader), Some(Some(_))));
        let IrStatus::Loaded(text) = status(&loader) else { panic!("not loaded") };
        assert!(text.starts_with("built-in cab") && text.contains("48 kHz"), "{text}");
    }

    #[test]
    fn the_built_in_cab_loads_at_every_rate() {
        for sr in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
            let ir = innate_dsp::ir::load_bytes(BUILT_IN_IR, sr).unwrap();
            assert!(ir.len() > 100 && ir.iter().all(|s| s.is_finite()), "{sr}");
        }
    }

    #[test]
    fn a_readable_file_is_prepared_and_named_in_the_display() {
        let path = write_ir("ok");
        let mut loader = loader(path.to_str().unwrap(), 48_000.0);
        loader.load();
        std::fs::remove_file(&path).ok();
        assert!(matches!(take(&loader), Some(Some(_))));
        let IrStatus::Loaded(text) = status(&loader) else { panic!("not loaded") };
        assert!(text.contains("-ok.wav") && text.contains("48 kHz"), "{text}");
    }

    #[test]
    fn a_missing_file_bypasses_the_cab_and_says_so() {
        let mut loader = loader("/nonexistent/cabs/v30.wav", 48_000.0);
        loader.load();
        assert!(matches!(take(&loader), Some(None)));
        assert_eq!(status(&loader), IrStatus::Failed("missing: v30.wav, cab bypassed".into()));
    }

    #[test]
    fn a_broken_file_keeps_the_previous_cab() {
        let path = std::env::temp_dir().join(format!("innate-plugin-test-{}-broken.wav", std::process::id()));
        std::fs::write(&path, b"not a wav file").unwrap();
        let mut loader = loader(path.to_str().unwrap(), 48_000.0);
        loader.load();
        std::fs::remove_file(&path).ok();
        assert!(take(&loader).is_none());
        assert!(matches!(status(&loader), IrStatus::Failed(_)));
    }

    #[test]
    fn the_same_request_is_loaded_once_and_a_restored_session_again() {
        use nice_plug::params::persist::PersistentField;
        let (first, second) = (write_ir("first"), write_ir("second"));
        let mut loader = loader(first.to_str().unwrap(), 48_000.0);
        loader.load();
        assert!(take(&loader).is_some());
        loader.load();
        assert!(take(&loader).is_none());

        // what the host does when it restores a session or a preset
        PersistentField::set(&loader.params.ir_path, second.to_str().unwrap().to_string());
        loader.load();
        assert!(matches!(take(&loader), Some(Some(_))));
        let IrStatus::Loaded(text) = status(&loader) else { panic!("not loaded") };
        assert!(text.contains("-second.wav"), "{text}");
        std::fs::remove_file(&first).ok();
        std::fs::remove_file(&second).ok();
    }

    #[test]
    fn a_new_sample_rate_reloads_and_never_leaves_the_old_rates_ir_behind() {
        let path = write_ir("rate");
        let mut loader = loader(path.to_str().unwrap(), 44_100.0);
        loader.load();
        loader.shared.sample_rate.store(48_000.0, Relaxed);
        std::fs::write(&path, b"broken meanwhile").unwrap();
        loader.load();
        std::fs::remove_file(&path).ok();
        assert!(take(&loader).is_none());
    }

    #[test]
    fn knobs_map_to_amp_settings() {
        let amp = InnateParams::default().amp_params();
        assert_eq!(amp.gate_db, Some(-60.0));
        assert!((amp.gain - 0.5).abs() < 1e-6 && (amp.master - 0.5).abs() < 1e-6);
        assert_eq!(amp.channel, innate_dsp::amp::Channel::Four);
    }
}
