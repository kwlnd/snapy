//! The shutter played when a screenshot is taken: a soft, airy double click
//! built into the exe and played asynchronously from memory.
//!
//! `assets/shutter.wav` is variant 5 ("soft snap") of `assets/shutter_synth.py`
//! (`python assets/shutter_synth.py <dir>` writes all six candidates).

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

/// 48 kHz mono 16-bit PCM, peak at -2 dBFS.
static SHUTTER: &[u8] = include_bytes!("../assets/shutter.wav");

/// Plays the shutter without waiting for it.
pub fn shutter() {
    // The buffer is static, so it outlives the asynchronous playback.
    let ok = unsafe { PlaySoundW(PCWSTR(SHUTTER.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
    if !ok.as_bool() {
        log::warn!("shutter sound did not play");
    }
}

