//! State the audio thread, the editor and the background loader all look at.

use atomic_float::AtomicF32;
use nice_plug_egui::RepaintNotifier;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Mutex;

/// What the display calls the cab that ships inside the plugin.
pub const BUILT_IN_NAME: &str = "built-in cab";

#[derive(Clone, Debug, PartialEq)]
pub enum IrStatus {
    /// Nothing loaded yet; the built-in cab is what will play.
    BuiltIn,
    Loading(String),
    Loaded(String),
    Failed(String),
}

impl IrStatus {
    pub fn text(&self) -> String {
        match self {
            IrStatus::BuiltIn => BUILT_IN_NAME.to_string(),
            IrStatus::Loading(name) => format!("loading {name}"),
            IrStatus::Loaded(text) | IrStatus::Failed(text) => text.clone(),
        }
    }
}

pub struct Shared {
    /// 0 until the host has activated the plugin.
    pub sample_rate: AtomicF32,
    pub in_peak: AtomicF32,
    pub out_peak: AtomicF32,
    /// Counts audio blocks. When it stands still, the host has stopped running the plugin.
    pub blocks: AtomicU64,
    /// Longest audio block the host has announced, in seconds; 0 until activated.
    pub block_seconds: AtomicF32,
    pub bypassed: AtomicBool,
    /// The host has said it is putting the plugin to sleep or taking it offline.
    pub suspended: AtomicBool,
    pub ir_status: Mutex<IrStatus>,
    /// Asks an open editor to redraw; safe to call from the audio thread.
    pub repaint: RepaintNotifier,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            sample_rate: AtomicF32::new(0.0),
            in_peak: AtomicF32::new(0.0),
            out_peak: AtomicF32::new(0.0),
            blocks: AtomicU64::new(0),
            block_seconds: AtomicF32::new(0.0),
            bypassed: AtomicBool::new(false),
            suspended: AtomicBool::new(false),
            ir_status: Mutex::new(IrStatus::BuiltIn),
            repaint: RepaintNotifier::new(),
        }
    }
}
