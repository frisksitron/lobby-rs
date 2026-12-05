//! Live Push-to-Talk transmit gate shared between the desktop hotkeys and `lobby-voice-tx`.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Shared atomic Push-to-Talk state: `enabled` selects Push-to-Talk vs Voice Activity, and
/// `pressed` tracks whether the user is holding their Push-to-Talk trigger.
#[derive(Debug, Clone, Default)]
pub struct PttControl {
    enabled: Arc<AtomicBool>,
    pressed: Arc<AtomicBool>,
}

impl PttControl {
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.pressed.store(false, Ordering::Relaxed);
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_pressed(&self, pressed: bool) {
        self.pressed.store(pressed, Ordering::Relaxed);
    }

    pub fn is_pressed(&self) -> bool {
        self.pressed.load(Ordering::Relaxed)
    }
}
