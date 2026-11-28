use std::collections::HashMap;
use std::str::FromStr;

use anyhow::Result;
use global_hotkey::GlobalHotKeyManager;
use global_hotkey::hotkey::HotKey;

use crate::config;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Region,
    Fullscreen,
    ActiveWindow,
    /// Pick a window with the mouse.
    Window,
    LastRegion,
    /// Draw straight on the screen.
    Draw,
    /// Start or stop screen recording.
    Record,
    /// Open an empty board (not a capture, but it shares the hotkey machinery).
    Board,
    /// Pick a colour off the frozen screen, then edit and copy it.
    Color,
    /// Pick a region and copy its text (OCR).
    Text,
    /// Pick a region and pin it on top of everything.
    Pin,
    /// Pins and reference boards take clicks again.
    ClicksBack,
    /// Pick a region; the window under it is scrolled and stitched.
    Scroll,
}

pub struct Hotkeys {
    manager: GlobalHotKeyManager,
    registered: HashMap<u32, (HotKey, CaptureMode)>,
    /// Valid hotkeys another program holds right now; retried periodically.
    busy: Vec<(String, HotKey, CaptureMode)>,
}

impl Hotkeys {
    pub fn new() -> Result<Self> {
        Ok(Self { manager: GlobalHotKeyManager::new()?, registered: HashMap::new(), busy: Vec::new() })
    }

    /// Re-registers everything from the config; returns human-readable errors.
    pub fn apply(&mut self, cfg: &config::Hotkeys) -> Vec<String> {
        for (hotkey, _) in self.registered.values() {
            let _ = self.manager.unregister(*hotkey);
        }
        self.registered.clear();
        self.busy.clear();

        let mut errors = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (text, mode) in [
            (&cfg.region, CaptureMode::Region),
            (&cfg.fullscreen, CaptureMode::Fullscreen),
            (&cfg.active_window, CaptureMode::ActiveWindow),
            (&cfg.window, CaptureMode::Window),
            (&cfg.draw, CaptureMode::Draw),
            (&cfg.record, CaptureMode::Record),
            (&cfg.board, CaptureMode::Board),
            (&cfg.last_region, CaptureMode::LastRegion),
            (&cfg.color, CaptureMode::Color),
            (&cfg.text, CaptureMode::Text),
            (&cfg.pin, CaptureMode::Pin),
            (&cfg.clicks_back, CaptureMode::ClicksBack),
            (&cfg.scroll, CaptureMode::Scroll),
        ] {
            if text.trim().is_empty() {
                continue;
            }
            match HotKey::from_str(text) {
                Ok(hotkey) => {
                    if !seen.insert(hotkey.id()) { errors.push(tr!("{text} — повторяется в настройках", "{text} — used twice in the settings")); continue; }
                    if self.manager.register(hotkey).is_ok() {
                        self.registered.insert(hotkey.id(), (hotkey, mode));
                    } else {
                        errors.push(tr!("{} — уже занято", "{} — already taken", crate::ui::theme::hotkey_label(text)));
                        self.busy.push((text.clone(), hotkey, mode));
                    }
                }
                Err(err) => errors.push(tr!("{} — не понял сочетание ({err})", "{} — not a key combination ({err})", crate::ui::theme::hotkey_label(text))),
            }
        }
        errors
    }

    pub fn has_busy(&self) -> bool {
        !self.busy.is_empty()
    }

    /// Tries to take over hotkeys that were busy; returns the ones that succeeded.
    pub fn retry_busy(&mut self) -> Vec<String> {
        let mut taken = Vec::new();
        let manager = &self.manager;
        let registered = &mut self.registered;
        self.busy.retain(|(text, hotkey, mode)| {
            if manager.register(*hotkey).is_ok() {
                registered.insert(hotkey.id(), (*hotkey, *mode));
                taken.push(text.clone());
                false
            } else {
                true
            }
        });
        taken
    }

    pub fn mode(&self, id: u32) -> Option<CaptureMode> {
        self.registered.get(&id).map(|(_, mode)| *mode)
    }
}
