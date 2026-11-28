//! Look of every window: neutral graphite, after the «графит стекло апп»
//! design system but softer (user, 2026-11-21: pure black and white was far
//! too contrasty). Steps of grey separate window, cards and fields; the
//! selected state and the main action are a light graphite plate, not white.
//! Glass only on chrome floating over content.

use gpui::{Hsla, Pixels, Rgba, px, rgb, rgba};

pub const BG: u32 = 0x18191b;
pub const SURFACE: u32 = 0x202124;
pub const SURFACE_2: u32 = 0x2a2b2f;
pub const LINE: u32 = 0x2e2f33;
pub const LINE_STRONG: u32 = 0x3b3c41;
pub const INK: u32 = 0xe8e8ea;
pub const INK_MUTED: u32 = 0xa4a5aa;
pub const INK_SUBTLE: u32 = 0x7f8086;
pub const DANGER: u32 = 0xe5534b;
/// Selected chips and segments, the main button, a switched-on switch.
pub const FILL: u32 = 0x4b4c52;
pub const FILL_HOVER: u32 = 0x57585e;
/// Text and icons on `FILL`.
pub const ON_FILL: u32 = 0xf4f4f5;
/// Raised panels that are not glass: notes, the recorder bar.
pub const PANEL: u32 = 0x222326;

/// Glass tint: raised tone instead of a lens blur.
pub const BAR: u32 = 0x1d1e21e8;
pub const GLASS_RIM: u32 = 0xffffff1c;
/// Hover wash on chrome controls.
pub const HOVER: u32 = 0xffffff10;
pub const SELECTION: u32 = 0xffffff24;
/// Hairlines between groups inside a panel.
pub const DIVIDER: u32 = 0xffffff12;

pub const RADIUS_SM: Pixels = px(6.0);
pub const RADIUS_MD: Pixels = px(10.0);
pub const RADIUS_LG: Pixels = px(14.0);
pub const RADIUS_XL: Pixels = px(22.0);

pub const TITLE: Pixels = px(20.0);
pub const BODY: Pixels = px(14.0);
pub const FOOTNOTE: Pixels = px(13.0);
pub const CAPTION: Pixels = px(11.5);

/// Spacing scale: icon to label, inside controls, card padding, row padding, between groups.
pub const SPACE_1: Pixels = px(4.0);
pub const SPACE_2: Pixels = px(8.0);
pub const SPACE_3: Pixels = px(12.0);
pub const SPACE_4: Pixels = px(16.0);
pub const SPACE_6: Pixels = px(24.0);

pub const FONT: &str = "Segoe UI";
/// Hex values. Consolas ships with every Windows; JetBrains Mono (the old
/// choice) is rarely installed, and gpui then fell back to Segoe UI.
pub const FONT_MONO: &str = "Consolas";

pub fn c(hex: u32) -> Rgba {
    rgb(hex)
}

pub fn ca(hex: u32) -> Rgba {
    rgba(hex)
}

pub fn hsla(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Short hotkey for labels: `Control+PrintScreen` → `Ctrl+PrtSc`.
pub fn hotkey_label(hotkey: &str) -> String {
    hotkey.replace("PrintScreen", "PrtSc").replace("Control", "Ctrl").replace("Super", "Win")
}
