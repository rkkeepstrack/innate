//! The amp's face: two pre-rendered images (everything dark, everything lit) with the moving
//! parts drawn on top.

use crate::params::{ChannelChoice, InnateParams};
use crate::shared::Shared;
use crate::{Innate, Task};
use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, TextureHandle};
use nice_plug::context::gui::{AsyncExecutor, GuiContext, ParamSetter};
use nice_plug::prelude::*;
use nice_plug_egui::NiceEguiApp;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

pub mod layout;

const ACCENT: Color32 = Color32::from_rgb(0xff, 0x6a, 0x2b);
const POINTER: Color32 = Color32::from_rgb(0xf6, 0xf2, 0xe9);
const DISPLAY_TEXT: Color32 = Color32::from_rgb(0xff, 0xb2, 0x7a);
/// What the orange parts turn into while the amp is bypassed.
const UNLIT: Color32 = Color32::from_rgb(0x2a, 0x28, 0x26);
const UNLIT_TEXT: Color32 = Color32::from_rgb(0x6d, 0x66, 0x5b);
const TIP_FILL: Color32 = Color32::from_rgb(0x1b, 0x1a, 0x18);

/// A knob travels from 7 o'clock to 5 o'clock.
const SWEEP_DEG: f32 = 270.0;
/// Knob turns per pixel dragged.
const DRAG_SPEED: f32 = 0.005;
const FINE_DRAG_SPEED: f32 = 0.001;
/// Meters show this many dB below full scale.
const METER_FLOOR_DB: f32 = -48.0;
/// Everything below this is squeezed into the first fifth of a meter; -12 to 0 is what gets read.
const METER_KNEE_DB: f32 = -12.0;
const METER_KNEE_AT: f32 = 0.2;
const METER_MARKS_DB: [f32; 3] = [-12.0, -6.0, 0.0];
const METER_SMALL_MARKS_DB: [f32; 2] = [-9.0, -3.0];
/// Where peaks should land when setting a level.
const METER_TARGET_DB: (f32, f32) = (-12.0, -6.0);

/// Position along a meter, 0..1.
fn meter_pos(db: f32) -> f32 {
    let db = db.clamp(METER_FLOOR_DB, 0.0);
    if db < METER_KNEE_DB {
        METER_KNEE_AT * (db - METER_FLOOR_DB) / (METER_KNEE_DB - METER_FLOOR_DB)
    } else {
        METER_KNEE_AT + (1.0 - METER_KNEE_AT) * (db - METER_KNEE_DB) / -METER_KNEE_DB
    }
}
const INK: Color32 = Color32::from_rgb(0x1b, 0x1a, 0x18);
/// Tubes glow a little even in silence.
const IDLE_GLOW: f32 = 0.3;
/// Some hosts stop running the plugin without saying so. The amp is drawn switched off once a
/// few audio blocks' time has passed without one arriving, within these limits.
const BYPASS_AFTER_BLOCKS: f32 = 3.0;
const BYPASS_AFTER_RANGE: (f32, f32) = (0.04, 0.25);

fn rect(r: layout::Rect, origin: Pos2) -> Rect {
    Rect::from_min_size(origin + vec2(r[0], r[1]), vec2(r[2], r[3]))
}

fn decode_png(bytes: &[u8]) -> egui::ColorImage {
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().expect("embedded panel image is a valid PNG");
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("embedded panel image decodes");
    egui::ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &buf[..info.buffer_size()])
}

#[derive(Clone)]
struct Textures {
    off: TextureHandle,
    lit: TextureHandle,
}

impl Textures {
    /// Kept in the egui context itself: every time the window is reopened it gets a new context,
    /// and textures of the old one draw as nothing.
    fn of(ctx: &egui::Context) -> Self {
        let id = egui::Id::unique("innate-panel-textures");
        if let Some(textures) = ctx.data(|d| d.get_temp::<Textures>(id)) {
            return textures;
        }
        let textures = Textures {
            off: ctx.load_texture("panel-off", decode_png(include_bytes!("../../assets/panel_off.png")), egui::TextureOptions::LINEAR),
            lit: ctx.load_texture("panel-lit", decode_png(include_bytes!("../../assets/panel_lit.png")), egui::TextureOptions::LINEAR),
        };
        ctx.data_mut(|d| d.insert_temp(id, textures.clone()));
        textures
    }
}

pub struct InnateEditor {
    params: Arc<InnateParams>,
    shared: Arc<Shared>,
    executor: Option<AsyncExecutor<Innate>>,
    gui: Option<GuiContext>,
    /// Filled by the file dialog's thread.
    picked: Arc<Mutex<Option<PathBuf>>>,
    dialog_open: Arc<AtomicBool>,
    glow: f32,
    /// The audio block count last seen, and when it last moved.
    heartbeat: (u64, std::time::Instant),
    /// Folder of the last file loaded in this window, so the arrows can leave the built-in cab again.
    last_dir: Option<PathBuf>,
    /// Highest level each meter has shown, in dB, since it was last clicked or the window opened.
    held: [f32; 2],
}

impl InnateEditor {
    pub fn new(params: Arc<InnateParams>, shared: Arc<Shared>) -> Self {
        Self { params, shared, executor: None, gui: None, picked: Arc::default(), dialog_open: Arc::default(), glow: IDLE_GLOW, heartbeat: (0, std::time::Instant::now()), last_dir: None, held: [METER_FLOOR_DB; 2] }
    }

    pub fn set_executor(&mut self, executor: AsyncExecutor<Innate>) {
        self.executor = Some(executor);
    }

    fn load_ir(&mut self, path: &Path) {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            self.last_dir = Some(dir.to_path_buf());
        }
        self.params.ir_path.set(path.to_string_lossy().into_owned());
        if let Some(executor) = &self.executor {
            executor.execute_background(Task::LoadIr);
        }
    }

    /// The WAV before or after the current one in its folder, wrapping around. The built-in cab
    /// (an empty path) sits between the last file and the first, so there is a way back to it.
    fn neighbour(&self, step: isize) -> Option<PathBuf> {
        let current = PathBuf::from(self.params.ir_path.get());
        let on_built_in = current.as_os_str().is_empty();
        let dir = if on_built_in { self.last_dir.as_deref()? } else { current.parent()? };
        let mut wavs: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("wav")))
            .collect();
        wavs.sort();
        if on_built_in {
            return if step > 0 { wavs.first().cloned() } else { wavs.last().cloned() };
        }
        // a file that was deleted meanwhile has no place in the list; start over from the top
        let Some(here) = wavs.iter().position(|p| *p == current) else { return wavs.first().cloned() };
        let next = here as isize + step;
        if next < 0 || next >= wavs.len() as isize {
            return Some(PathBuf::new());
        }
        wavs.get(next as usize).cloned()
    }

    fn open_file_dialog(&self) {
        if self.dialog_open.swap(true, Relaxed) {
            return;
        }
        let (picked, dialog_open, shared) = (self.picked.clone(), self.dialog_open.clone(), self.shared.clone());
        let start = PathBuf::from(self.params.ir_path.get());
        std::thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new().set_title("Load cab IR").add_filter("WAV", &["wav", "WAV"]);
            if let Some(dir) = start.parent().filter(|d| d.is_dir()) {
                dialog = dialog.set_directory(dir);
            }
            if let Some(path) = dialog.pick_file() {
                *picked.lock().unwrap() = Some(path);
            }
            dialog_open.store(false, Relaxed);
            shared.repaint.request_repaint();
        });
    }

    /// Draws the whole editor. Without a `setter` (no host attached) the controls don't respond.
    pub fn draw(&mut self, ui: &mut egui::Ui, setter: Option<&ParamSetter>) {
        let ctx = ui.ctx().clone();
        let textures = Textures::of(&ctx);
        let (off, lit) = (textures.off.id(), textures.lit.id());

        // the window's corner, not the ui's: the ui starts inside a margin
        let origin = Pos2::ZERO;
        let size = vec2(layout::SIZE[0], layout::SIZE[1]);
        let full = Rect::from_min_size(origin, size);
        let painter = ui.painter().with_clip_rect(full);
        let uv = |r: Rect| Rect::from_min_max(((r.min - origin) / size).to_pos2(), ((r.max - origin) / size).to_pos2());
        let light = |r: Rect, amount: f32| {
            let a = (amount.clamp(0.0, 1.0) * 255.0) as u8;
            painter.image(lit, r, uv(r), Color32::from_rgba_premultiplied(a, a, a, a));
        };

        painter.image(off, full, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

        let blocks = self.shared.blocks.load(Relaxed);
        if blocks != self.heartbeat.0 {
            self.heartbeat = (blocks, std::time::Instant::now());
        }
        let told_off = self.shared.bypassed.load(Relaxed) || self.shared.suspended.load(Relaxed);
        let patience = (BYPASS_AFTER_BLOCKS * self.shared.block_seconds.load(Relaxed)).clamp(BYPASS_AFTER_RANGE.0, BYPASS_AFTER_RANGE.1);
        let running = !told_off && self.heartbeat.1.elapsed().as_secs_f32() < patience;

        // tube glow follows how loud the amp is; a bypassed amp is cold
        let level = self.shared.out_peak.load(Relaxed);
        let target = if running { IDLE_GLOW + (1.0 - IDLE_GLOW) * (level * 4.0).min(1.0) } else { 0.0 };
        // the glow swells and fades with the playing, but switching off is at once
        self.glow = if running { self.glow + (target - self.glow) * 0.1 } else { 0.0 };
        light(rect(layout::VENT, origin), self.glow);
        if running {
            light(rect(layout::POWER, origin).expand(12.0), 1.0);
        }
        let accent = if running { ACCENT } else { UNLIT };

        let meters = [(layout::METER_IN, &self.shared.in_peak), (layout::METER_OUT, &self.shared.out_peak)];
        for ((r, peak), held) in meters.into_iter().zip(&mut self.held) {
            let db = if running { 20.0 * peak.load(Relaxed).max(1e-6).log10() } else { METER_FLOOR_DB };
            let r = rect(r, origin);
            // a click on the meter, or a little above and below it, forgets the peak
            if ui.allocate_rect(r.expand2(vec2(0.0, 7.0)), Sense::click()).clicked() {
                *held = METER_FLOOR_DB;
            }
            *held = held.max(db);
            let x = |db: f32| r.left() + r.width() * meter_pos(db);
            // the stretch to aim for, a shade darker than the rest of the track
            let target = Rect::from_x_y_ranges(x(METER_TARGET_DB.0)..=x(METER_TARGET_DB.1), r.y_range());
            painter.rect_filled(target, 0.0, Color32::from_black_alpha(36));
            painter.rect_filled(Rect::from_min_max(r.min, pos2(x(db), r.bottom())), 0.0, accent);
            if *held > METER_FLOOR_DB {
                let at = x(*held).min(r.right() - 1.0);
                painter.rect_filled(Rect::from_min_max(pos2(at - 1.0, r.top()), pos2(at + 1.0, r.bottom())), 0.0, INK);
            }
            for mark in METER_MARKS_DB {
                let at = x(mark).min(r.right() - 0.5);
                painter.line_segment([pos2(at, r.top() - 3.0), pos2(at, r.top())], Stroke::new(1.0, INK));
                painter.text(pos2(at, r.top() - 4.0), Align2::CENTER_BOTTOM, format!("{mark:.0}"), FontId::proportional(7.5), INK);
            }
            for mark in METER_SMALL_MARKS_DB {
                painter.line_segment([pos2(x(mark), r.top() - 2.0), pos2(x(mark), r.top())], Stroke::new(1.0, INK));
            }
        }

        let channel = self.params.channel.value();
        for (r, choice) in [(layout::CH2, ChannelChoice::Two), (layout::CH4, ChannelChoice::Four)] {
            let r = rect(r, origin);
            if channel == choice && running {
                // the halo reaches past the button, but must stay clear of its neighbour
                light(r.expand2(vec2(4.0, 8.0)), 1.0);
            }
            if button(ui, &painter, r) {
                set(setter, &self.params.channel, choice);
            }
        }

        let cab_on = self.params.cab_on.value();
        let cab_rect = rect(layout::CAB_ON, origin);
        if cab_on && running {
            light(cab_rect.expand2(vec2(4.0, 8.0)), 1.0);
        }
        if button(ui, &painter, cab_rect) {
            set(setter, &self.params.cab_on, !cab_on);
        }

        if button(ui, &painter, rect(layout::IR_LOAD, origin)) {
            self.open_file_dialog();
        }
        for (r, step) in [(layout::IR_PREV, -1), (layout::IR_NEXT, 1)] {
            if button(ui, &painter, rect(r, origin)) {
                if let Some(path) = self.neighbour(step) {
                    self.load_ir(&path);
                }
            }
        }
        let picked = self.picked.lock().unwrap().take();
        if let Some(path) = picked {
            self.load_ir(&path);
        }

        let display = rect(layout::IR_FILE, origin);
        // people click the name to change it, so that works too
        if button(ui, &painter, display) {
            self.open_file_dialog();
        }
        let status = self.shared.ir_status.lock().unwrap().text();
        painter.with_clip_rect(display.shrink2(vec2(8.0, 0.0))).text(
            display.left_center() + vec2(10.0, 0.0),
            Align2::LEFT_CENTER,
            status,
            FontId::monospace(11.0),
            if running { DISPLAY_TEXT } else { UNLIT_TEXT },
        );

        let p = self.params.clone();
        let knobs: [(layout::Rect, &FloatParam); 11] = [
            (layout::INPUT, &p.input),
            (layout::GATE, &p.gate),
            (layout::GAIN, &p.gain),
            (layout::BASS, &p.bass),
            (layout::MID, &p.mid),
            (layout::TREBLE, &p.treble),
            (layout::VOLUME, &p.volume),
            (layout::MASTER, &p.master),
            (layout::PRESENCE, &p.presence),
            (layout::DEEP, &p.deep),
            (layout::OUTPUT, &p.output),
        ];
        let mut tip = None;
        for (r, param) in knobs {
            let r = rect(r, origin);
            if knob(ui, &painter, r, param, setter, accent) {
                tip = Some((r, param));
            }
        }
        // last, so it is never hidden behind the next knob
        if let Some((r, param)) = tip {
            let text = param.normalized_value_to_string(param.unmodulated_normalized_value(), true);
            let galley = painter.layout_no_wrap(text, FontId::monospace(10.0), Color32::WHITE);
            let bubble = Rect::from_center_size(pos2(r.center().x, r.top() - 11.0), galley.size() + vec2(14.0, 6.0));
            painter.rect_filled(bubble, 3.0, TIP_FILL);
            painter.galley(bubble.center() - galley.size() / 2.0, galley, Color32::WHITE);
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

fn set<P: Param>(setter: Option<&ParamSetter>, param: &P, value: P::Plain) {
    if let Some(setter) = setter {
        setter.begin_set_parameter(param);
        setter.set_parameter(param, value);
        setter.end_set_parameter(param);
    }
}

fn button(ui: &mut egui::Ui, painter: &egui::Painter, r: Rect) -> bool {
    let response = ui.allocate_rect(r, Sense::click());
    if response.hovered() {
        painter.rect_filled(r, 3.0, Color32::from_white_alpha(if response.is_pointer_button_down_on() { 30 } else { 14 }));
    }
    response.clicked()
}

/// Draws a knob's value ring and pointer and handles dragging. Returns whether to show its value.
fn knob(ui: &mut egui::Ui, painter: &egui::Painter, r: Rect, param: &FloatParam, setter: Option<&ParamSetter>, ring: Color32) -> bool {
    let response = ui.allocate_rect(r, Sense::click_and_drag());
    if let Some(setter) = setter {
        if response.double_clicked() {
            setter.begin_set_parameter(param);
            setter.set_parameter_normalized(param, param.default_normalized_value());
            setter.end_set_parameter(param);
        }
        if response.drag_started() {
            setter.begin_set_parameter(param);
        }
        if response.dragged() {
            let speed = if ui.input(|i| i.modifiers.shift) { FINE_DRAG_SPEED } else { DRAG_SPEED };
            let value = param.unmodulated_normalized_value() - response.drag_delta().y * speed;
            setter.set_parameter_normalized(param, value.clamp(0.0, 1.0));
        }
        if response.drag_stopped() {
            setter.end_set_parameter(param);
        }
    }

    let value = param.unmodulated_normalized_value();
    let centre = r.center();
    let radius = r.width() / 2.0;
    let direction = |turn: f32| {
        let angle = (-SWEEP_DEG / 2.0 + SWEEP_DEG * turn).to_radians();
        vec2(angle.sin(), -angle.cos())
    };

    // the ring in the image is the outer tenth of the dial
    let ring_width = radius * 0.1;
    let steps = (value * 64.0).ceil() as usize;
    if steps > 0 {
        let arc: Vec<Pos2> = (0..=steps)
            .map(|n| centre + direction(value * n as f32 / steps as f32) * (radius - ring_width / 2.0))
            .collect();
        painter.add(egui::Shape::line(arc, Stroke::new(ring_width, ring)));
    }

    // the cap sits 7 px inside a full-size dial, 6 px inside the small one
    let cap = radius - if radius > 24.0 { 7.0 } else { 6.0 };
    let dir = direction(value);
    painter.line_segment([centre + dir * (cap - 2.0), centre + dir * (cap * 0.32)], Stroke::new(2.0, POINTER));

    response.hovered() || response.dragged()
}

impl NiceEguiApp for InnateEditor {
    fn build(
        &mut self,
        _egui_ctx: egui::Context,
        nice_gui_ctx: GuiContext,
        _frame: &mut nice_plug_egui::Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        self.gui = Some(nice_gui_ctx);
        // a freshly opened window starts with clean meters
        self.held = [METER_FLOOR_DB; 2];
        Ok(())
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut nice_plug_egui::Frame) {
        let Some(gui) = self.gui.clone() else { return };
        self.draw(ui, Some(&gui.param_setter()));
    }
}
