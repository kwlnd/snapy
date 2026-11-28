//! Reads a key combination straight off the keyboard for the hotkey fields.
//!
//! A low-level keyboard hook sees every key before Windows matches registered
//! hotkeys, so PrtSc and snapy's own hotkeys land in the field instead of
//! firing (gpui has no PrintScreen key at all). Keys are swallowed while a
//! field listens. Everything here runs on the UI thread: the hook was set from
//! it, so Windows calls the hook from its message loop.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// What the field hears.
#[derive(Debug, PartialEq, Eq)]
pub enum Captured {
    /// The modifiers held so far, e.g. `Ctrl+Alt`; empty when none.
    Mods(String),
    /// A whole combination in `global-hotkey` syntax, e.g. `Ctrl+Shift+PrintScreen`.
    Done(String),
    /// Backspace or Delete alone: turn the hotkey off.
    Clear,
    /// Esc alone.
    Cancel,
}

struct Hook {
    handle: HHOOK,
    token: u64,
    send: async_channel::Sender<Captured>,
    /// Keys whose press was swallowed and are still down.
    held: Vec<u32>,
    /// A combination was sent: only the releases of `held` are still swallowed.
    finished: bool,
    /// The field let go while keys were down: unhook once they are up.
    closing: bool,
}

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    static NEXT_TOKEN: Cell<u64> = const { Cell::new(1) };
}

/// Starts listening; replaces any field that was listening. Returns the token
/// for [`stop`] and the channel the keys arrive on.
pub fn start() -> Option<(u64, async_channel::Receiver<Captured>)> {
    unhook_now();
    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    let handle = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(module.into()), 0) }.ok()?;
    let token = NEXT_TOKEN.with(|n| {
        let token = n.get();
        n.set(token + 1);
        token
    });
    let (send, receive) = async_channel::unbounded();
    HOOK.with(|h| *h.borrow_mut() = Some(Hook { handle, token, send, held: Vec::new(), finished: false, closing: false }));
    Some((token, receive))
}

/// Stops listening, if `token` is still the one listening. Keys still down
/// keep being swallowed until they are released, so their releases do not
/// reach other programs (a lone PrtSc release opens the Snipping Tool).
pub fn stop(token: u64) {
    let unhook = HOOK.with(|h| {
        let mut h = h.borrow_mut();
        let Some(hook) = h.as_mut().filter(|hook| hook.token == token) else { return false };
        hook.finished = true;
        hook.closing = true;
        hook.held.is_empty()
    });
    if unhook {
        unhook_now();
    }
}

fn unhook_now() {
    if let Some(hook) = HOOK.with(|h| h.borrow_mut().take()) {
        let _ = unsafe { UnhookWindowsHookEx(hook.handle) };
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let message = wparam.0 as u32;
        let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let up = message == WM_KEYUP || message == WM_SYSKEYUP;
        let (swallow, unhook) = HOOK.with(|h| match h.borrow_mut().as_mut() {
            Some(hook) if down || up => hook.key(info.vkCode, down),
            _ => (false, false),
        });
        if unhook {
            unhook_now();
        }
        if swallow {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

impl Hook {
    /// Returns (swallow the key, unhook now).
    fn key(&mut self, vk: u32, down: bool) -> (bool, bool) {
        if !down {
            let Some(i) = self.held.iter().position(|&k| k == vk) else { return (false, false) };
            self.held.remove(i);
            if !self.finished && modifier(vk).is_some() {
                let _ = self.send.try_send(Captured::Mods(mods_text(&self.held)));
            }
            return (true, self.closing && self.held.is_empty());
        }
        if self.finished {
            return (false, false);
        }
        let repeat = self.held.contains(&vk);
        if !repeat {
            self.held.push(vk);
        }
        if modifier(vk).is_some() {
            if !repeat {
                let _ = self.send.try_send(Captured::Mods(mods_text(&self.held)));
            }
            return (true, false);
        }
        if repeat {
            return (true, false);
        }
        let mods = mods_text(&self.held);
        let message = match (key_name(vk), mods.is_empty()) {
            (Some("Escape"), true) => Some(Captured::Cancel),
            (Some("Backspace" | "Delete"), true) => Some(Captured::Clear),
            (Some(key), true) => Some(Captured::Done(key.to_string())),
            (Some(key), false) => Some(Captured::Done(format!("{mods}+{key}"))),
            (None, _) => None,
        };
        if let Some(message) = message {
            self.finished = true;
            let _ = self.send.try_send(message);
        }
        (true, false)
    }
}

/// Which modifier a key is, as its bit in [`MODS`].
fn modifier(vk: u32) -> Option<usize> {
    match vk {
        0x11 | 0xA2 | 0xA3 => Some(0), // Ctrl
        0x12 | 0xA4 | 0xA5 => Some(1), // Alt
        0x10 | 0xA0 | 0xA1 => Some(2), // Shift
        0x5B | 0x5C => Some(3),        // Win
        _ => None,
    }
}

/// Modifier names in `global-hotkey` syntax, in the order they are written.
const MODS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Super"];

fn mods_text(held: &[u32]) -> String {
    let mut on = [false; 4];
    for &vk in held {
        if let Some(i) = modifier(vk) {
            on[i] = true;
        }
    }
    MODS.iter().zip(on).filter(|(_, on)| *on).map(|(name, _)| *name).collect::<Vec<_>>().join("+")
}

/// A virtual key's name in `global-hotkey` syntax; None for keys it cannot register.
fn key_name(vk: u32) -> Option<&'static str> {
    const LETTERS: [&str; 26] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z"];
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    const NUMPAD: [&str; 10] = ["Numpad0", "Numpad1", "Numpad2", "Numpad3", "Numpad4", "Numpad5", "Numpad6", "Numpad7", "Numpad8", "Numpad9"];
    const F: [&str; 20] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20"];
    Some(match vk {
        0x41..=0x5A => LETTERS[(vk - 0x41) as usize],
        0x30..=0x39 => DIGITS[(vk - 0x30) as usize],
        0x60..=0x69 => NUMPAD[(vk - 0x60) as usize],
        0x70..=0x83 => F[(vk - 0x70) as usize],
        0x2C => "PrintScreen",
        // Ctrl+Pause arrives as Cancel.
        0x13 | 0x03 => "Pause",
        0x91 => "ScrollLock",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x1B => "Escape",
        0x20 => "Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "ArrowLeft",
        0x26 => "ArrowUp",
        0x27 => "ArrowRight",
        0x28 => "ArrowDown",
        0x2D => "Insert",
        0x2E => "Delete",
        0x6A => "NumpadMultiply",
        0x6B => "NumpadAdd",
        0x6D => "NumpadSubtract",
        0x6E => "NumpadDecimal",
        0x6F => "NumpadDivide",
        0xBA => "Semicolon",
        0xBB => "Equal",
        0xBC => "Comma",
        0xBD => "Minus",
        0xBE => "Period",
        0xBF => "Slash",
        0xC0 => "Backquote",
        0xDB => "BracketLeft",
        0xDC => "Backslash",
        0xDD => "BracketRight",
        0xDE => "Quote",
        _ => return None,
    })
}

