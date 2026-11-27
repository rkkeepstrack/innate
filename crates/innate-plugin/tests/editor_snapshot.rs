//! Renders the editor offscreen, so its look can be checked without a host or a screen.

use innate::editor::{layout, InnateEditor};
use innate::params::InnateParams;
use innate::shared::{IrStatus, Shared};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;

const SCALE: f32 = 2.0;

#[test]
fn editor_renders_the_panel_with_live_parts_on_top() {
    let params = Arc::new(InnateParams::default());
    let shared = Arc::new(Shared::default());
    shared.in_peak.store(0.25, Relaxed);
    shared.out_peak.store(0.2, Relaxed);
    *shared.ir_status.lock().unwrap() = IrStatus::Loaded("built-in cab · 48 kHz · 70 ms".into());
    let mut editor = InnateEditor::new(params, shared.clone());

    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(layout::SIZE[0], layout::SIZE[1]))
        .with_pixels_per_point(SCALE)
        .wgpu()
        .build_ui(|ui| {
            // audio keeps arriving, or a slow machine would catch the amp looking bypassed
            shared.blocks.fetch_add(1, Relaxed);
            editor.draw(ui, None)
        });
    harness.run_steps(30);
    let image = harness.render().expect("offscreen render");

    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/editor-snapshot.png");
    image.save(&out).expect("snapshot written");

    assert_eq!(image.width(), (layout::SIZE[0] * SCALE) as u32);
    assert_eq!(image.height(), (layout::SIZE[1] * SCALE) as u32);

    let at = |x: f32, y: f32| image.get_pixel((x * SCALE) as u32, (y * SCALE) as u32).0;
    // bone steel of the head, above the logo
    let steel = at(185.0, 105.0);
    assert!(steel[0] > 200 && steel[1] > 190 && steel[2] > 170, "{steel:?}");
    // the input meter is at -12 dB, a fifth of the way along: lit at its start, dark near its end
    let (start, end) = (at(layout::METER_IN[0] + 3.0, layout::METER_IN[1] + 1.5), at(layout::METER_IN[0] + 140.0, layout::METER_IN[1] + 1.5));
    assert!(start[0] > 230 && start[2] < 90, "{start:?}");
    assert!(end[2] > 120, "{end:?}");
    // Gain is at 5: the value ring is lit at 9 o'clock and not at 3 o'clock
    let (cx, cy, r) = (layout::GAIN[0] + 35.0, layout::GAIN[1] + 35.0, 33.2);
    let (left, right) = (at(cx - r, cy), at(cx + r, cy));
    assert!(left[0] > 230 && left[2] < 90, "{left:?}");
    assert!(right[2] > 120, "{right:?}");
}

#[test]
fn a_reopened_editor_still_has_its_panel() {
    let mut editor = InnateEditor::new(Arc::new(InnateParams::default()), Arc::new(Shared::default()));
    // every harness is a fresh egui context, like every time the host reopens the window
    for opening in 1..=2 {
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(layout::SIZE[0], layout::SIZE[1]))
            .wgpu()
            .build_ui(|ui| editor.draw(ui, None));
        harness.run_steps(3);
        let image = harness.render().expect("offscreen render");
        let steel = image.get_pixel(185, 105).0;
        assert!(steel[0] > 200, "opening {opening}: {steel:?}");
    }
}

#[test]
fn an_amp_that_gets_no_audio_is_drawn_switched_off() {
    let shared = Arc::new(Shared::default());
    let mut editor = InnateEditor::new(Arc::new(InnateParams::default()), shared.clone());
    let power = |editor: &mut InnateEditor| {
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(layout::SIZE[0], layout::SIZE[1]))
            .wgpu()
            .build_ui(|ui| editor.draw(ui, None));
        harness.run_steps(40);
        let image = harness.render().expect("offscreen render");
        // the ring of the power light, at its left edge
        image.get_pixel(layout::POWER[0] as u32 - 1, (layout::POWER[1] + layout::POWER[3] / 2.0) as u32).0
    };
    shared.blocks.store(1, Relaxed);
    let on = power(&mut editor);
    std::thread::sleep(std::time::Duration::from_millis(350));
    let off = power(&mut editor);
    assert!(on[0] > 200 && on[2] < 120, "running: {on:?}");
    assert!(off[0] < 150, "bypassed: {off:?}");
}

#[test]
fn a_bypassed_amp_has_nothing_orange_left() {
    let shared = Arc::new(Shared::default());
    shared.bypassed.store(true, Relaxed);
    shared.in_peak.store(0.5, Relaxed);
    *shared.ir_status.lock().unwrap() = IrStatus::Loaded("built-in cab · 48 kHz · 70 ms".into());
    let mut editor = InnateEditor::new(Arc::new(InnateParams::default()), shared);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(layout::SIZE[0], layout::SIZE[1]))
        .with_pixels_per_point(SCALE)
        .wgpu()
        .build_ui(|ui| editor.draw(ui, None));
    harness.run_steps(60);
    let image = harness.render().expect("offscreen render");
    image.save(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/editor-bypassed.png")).expect("snapshot written");
    let orange = image.pixels().filter(|p| p.0[0] > 200 && p.0[1] > 60 && p.0[1] < 150 && p.0[2] < 90).count();
    assert_eq!(orange, 0);
}

/// A host that ignores everything, so the editor can be drawn the way it is inside one.
struct NoHost;

impl nice_plug::context::gui::GuiContextInner for NoHost {
    fn plugin_api(&self) -> nice_plug::prelude::PluginApi {
        nice_plug::prelude::PluginApi::Clap
    }
    unsafe fn raw_begin_set_parameter(&self, _: nice_plug::prelude::ParamPtr) {}
    unsafe fn raw_set_parameter_normalized(&self, _: nice_plug::prelude::ParamPtr, _: f32) {}
    unsafe fn raw_end_set_parameter(&self, _: nice_plug::prelude::ParamPtr) {}
    fn get_state(&self) -> nice_plug::prelude::PluginState {
        unimplemented!()
    }
    fn set_state(&self, _: nice_plug::prelude::PluginState) {}
    fn request_restart(&self) {}
}

#[test]
fn the_editor_as_a_host_shows_it() {
    let shared = Arc::new(Shared::default());
    shared.blocks.store(1, Relaxed);
    let mut editor = InnateEditor::new(Arc::new(InnateParams::default()), shared);
    let setter = nice_plug::context::gui::ParamSetter::new(&NoHost);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(layout::SIZE[0], layout::SIZE[1]))
        .with_pixels_per_point(SCALE)
        .wgpu()
        .build_ui(|ui| editor.draw(ui, Some(&setter)));
    harness.run_steps(10);
    let image = harness.render().expect("offscreen render");
    image.save(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/editor-hosted.png")).expect("snapshot written");
}
