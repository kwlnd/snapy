//! The colour picker window, PowerToys-style: the picked colour, a
//! saturation / value field with a hue strip, lighter and darker shades,
//! recent picks, and the colour as text in several formats, copied with a click.

use std::time::{Duration, Instant};

use gpui::{ClickEvent, Context, CursorStyle, EventEmitter, FontWeight, IntoElement, Render, Window, div, prelude::*, px};

use crate::chrome;
use crate::editor::icons::Icon;
use crate::lang::t;
use crate::output;
use crate::ui::icons::icon;
use crate::ui::theme::{self, c, ca};
use crate::ui::hsv::Hsv;
use crate::ui::widgets::tip;

pub enum ColorAction {
    /// Take another colour off the screen.
    PickAgain,
}

impl EventEmitter<ColorAction> for ColorPicker {}

pub struct ColorPicker {
    hsv: Hsv,
    recent: Vec<[u8; 3]>,
    /// Format just copied, shown as «скопировано» for a moment.
    copied: Option<(&'static str, Instant)>,
}

const FIELD_H: f32 = 156.0;
const COPIED_FOR: Duration = Duration::from_millis(1400);

impl ColorPicker {
    /// `copied_hex`: the hex was already put on the clipboard by the pick.
    pub fn new(rgb: [u8; 3], recent: Vec<[u8; 3]>, copied_hex: bool, cx: &mut Context<Self>) -> Self {
        let mut this = Self { hsv: Hsv::from_rgb(rgb), recent, copied: None };
        if copied_hex {
            this.mark_copied("hex", cx);
        }
        this
    }

    /// A new pick while the window is open.
    pub fn set_color(&mut self, rgb: [u8; 3], recent: Vec<[u8; 3]>, copied_hex: bool, cx: &mut Context<Self>) {
        self.recent = recent;
        self.set_rgb(rgb);
        if copied_hex {
            self.mark_copied("hex", cx);
        }
        cx.notify();
    }

    fn set_rgb(&mut self, rgb: [u8; 3]) {
        self.hsv.set_rgb(rgb);
    }

    fn rgb(&self) -> [u8; 3] {
        self.hsv.rgb()
    }

    fn mark_copied(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.copied = Some((key, Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR + Duration::from_millis(50)).await;
            this.update(cx, |this, cx| {
                if this.copied.is_some_and(|(_, at)| at.elapsed() >= COPIED_FOR) {
                    this.copied = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn copy(&mut self, key: &'static str, text: String, cx: &mut Context<Self>) {
        let ticket = output::clipboard_request();
        match output::clipboard_write(ticket, || output::copy_text(&text)) {
            Ok(_) => self.mark_copied(key, cx),
            Err(err) => log::error!("copy colour: {err:#}"),
        }
        cx.notify();
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let pick = div()
            .id("pick-again")
            .size(px(30.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(ca(theme::HOVER)))
            .tooltip(tip(t("Взять другой цвет с экрана", "Take another colour off the screen")))
            .child(icon(Icon::Pipette, px(16.0), theme::INK))
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ColorAction::PickAgain)));
        div()
            .flex_none()
            .w_full()
            .h(px(52.0))
            .flex()
            .flex_row()
            .items_center()
            .child(chrome::drag_area(
                div().h_full().pl(theme::SPACE_4).pr(theme::SPACE_2).flex().items_center().child(div().text_size(theme::TITLE).font_weight(FontWeight::SEMIBOLD).child(t("Цвет", "Colour"))),
            ))
            .child(pick)
            .child(chrome::drag_area(div().flex_1().h_full()))
            .child(div().h_full().flex().items_start().child(chrome::caption_buttons(window)))
            .into_any_element()
    }

    fn swatch(&self, id: (&'static str, usize), rgb: [u8; 3], size: f32, selected: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .id(id)
            .size(px(size))
            .flex_none()
            .rounded_full()
            .bg(c(rgb_u32(rgb)))
            .border_2()
            .border_color(if selected { c(theme::INK) } else { ca(0xffffff1c) })
            .cursor(CursorStyle::PointingHand)
            .tooltip(tip(hex(rgb)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.set_rgb(rgb);
                cx.notify();
            }))
            .into_any_element()
    }

    fn shades(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let rgb = self.rgb();
        let (h, s, l) = rgb_to_hsl(rgb);
        let mut row = div().w_full().flex().flex_row().gap(px(6.0));
        for (i, d) in [-0.3, -0.15, 0.0, 0.15, 0.3].into_iter().enumerate() {
            let shade = if d == 0.0 { rgb } else { hsl_to_rgb(h, s, (l + d).clamp(0.0, 1.0)) };
            let current = d == 0.0;
            row = row.child(
                div()
                    .id(("shade", i))
                    .flex_1()
                    .h(px(30.0))
                    .rounded(theme::RADIUS_SM)
                    .bg(c(rgb_u32(shade)))
                    .when(current, |s| s.border_2().border_color(c(theme::INK)))
                    .when(!current, |s| s.border_1().border_color(ca(0xffffff1c)))
                    .cursor(CursorStyle::PointingHand)
                    .tooltip(tip(if current { hex(shade) } else if d < 0.0 { tr!("Темнее · {}", "Darker · {}", hex(shade)) } else { tr!("Светлее · {}", "Lighter · {}", hex(shade)) }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_rgb(shade);
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }

    fn formats_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut list = div().w_full().flex().flex_col().gap(px(2.0));
        for (key, label, text) in formats(self.rgb()) {
            let copied = self.copied.is_some_and(|(k, at)| k == key && at.elapsed() < COPIED_FOR);
            let value = text.clone();
            list = list.child(
                div()
                    .id(key)
                    .w_full()
                    .h(px(34.0))
                    .px(theme::SPACE_3)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(theme::SPACE_3)
                    .rounded(theme::RADIUS_MD)
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(c(theme::SURFACE_2)))
                    .child(div().w(px(40.0)).flex_none().text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(label))
                    .child(div().flex_1().min_w_0().truncate().font_family(theme::FONT_MONO).text_size(theme::FOOTNOTE).text_color(c(theme::INK)).child(text))
                    .child(if copied {
                        div().text_size(theme::CAPTION).text_color(c(theme::INK_MUTED)).child(t("Скопировано", "Copied")).into_any_element()
                    } else {
                        icon(Icon::Copy, px(14.0), theme::INK_SUBTLE).into_any_element()
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.copy(key, value.clone(), cx))),
            );
        }
        list.into_any_element()
    }

    fn recent_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.recent.len() < 2 {
            return None;
        }
        let current = self.rgb();
        let mut row = div().flex().flex_row().flex_wrap().gap(px(6.0));
        for (i, rgb) in self.recent.iter().copied().enumerate() {
            row = row.child(self.swatch(("recent", i), rgb, 22.0, rgb == current, cx));
        }
        Some(div().flex().flex_col().gap(theme::SPACE_2).child(div().text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(t("Недавние", "Recent"))).child(row).into_any_element())
    }
}

impl Render for ColorPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rgb = self.rgb();
        let header = self.header(window, cx);
        let preview = div()
            .w_full()
            .h(px(52.0))
            .rounded(theme::RADIUS_MD)
            .bg(c(rgb_u32(rgb)))
            .border_1()
            .border_color(ca(0xffffff1c));
        let body = div()
            .id("colour-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(theme::SPACE_4)
            .pb(theme::SPACE_4)
            .flex()
            .flex_col()
            .gap(theme::SPACE_3)
            .child(preview)
            .child(self.hsv.field("sv-field", FIELD_H, cx, |this: &mut Self| &mut this.hsv, |_, _, _| {}))
            .child(self.hsv.hue_strip("hue-strip", cx, |this: &mut Self| &mut this.hsv, |_, _, _| {}))
            .child(self.shades(cx))
            .child(self.formats_view(cx))
            .children(self.recent_view(cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(theme::BG))
            .text_color(c(theme::INK))
            .font_family(theme::FONT)
            .text_size(theme::BODY)
            .child(header)
            .child(body)
    }
}

// ---------------------------------------------------------------------------- colour maths

pub fn rgb_u32([r, g, b]: [u8; 3]) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

pub fn hex(rgb: [u8; 3]) -> String {
    format!("#{:06x}", rgb_u32(rgb))
}

/// Hue in degrees, saturation and value 0..1.
pub fn rgb_to_hsv([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8]
}

/// Hue in degrees, saturation and lightness 0..1.
pub fn rgb_to_hsl(rgb: [u8; 3]) -> (f32, f32, f32) {
    let (h, _, _) = rgb_to_hsv(rgb);
    let [r, g, b] = rgb.map(|v| v as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let s = if max == min { 0.0 } else { (max - min) / (1.0 - (2.0 * l - 1.0).abs()) };
    (h, s, l)
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [u8; 3] {
    let v = l + s * l.min(1.0 - l);
    let sv = if v == 0.0 { 0.0 } else { 2.0 * (1.0 - l / v) };
    hsv_to_rgb(h, sv, v)
}

/// (key, label, text) of each format, in display order.
pub fn formats(rgb: [u8; 3]) -> Vec<(&'static str, &'static str, String)> {
    let [r, g, b] = rgb;
    let (h, s, l) = rgb_to_hsl(rgb);
    let (_, sv, v) = rgb_to_hsv(rgb);
    let pct = |x: f32| (x * 100.0).round() as i32;
    let k = 1.0 - r.max(g).max(b) as f32 / 255.0;
    let ink = |ch: u8| if k >= 1.0 { 0.0 } else { (1.0 - ch as f32 / 255.0 - k) / (1.0 - k) };
    vec![
        ("hex", "hex", hex(rgb)),
        ("rgb", "rgb", format!("rgb({r}, {g}, {b})")),
        ("hsl", "hsl", format!("hsl({}, {}%, {}%)", h.round() as i32 % 360, pct(s), pct(l))),
        ("hsv", "hsv", format!("hsv({}, {}%, {}%)", h.round() as i32 % 360, pct(sv), pct(v))),
        ("cmyk", "cmyk", format!("cmyk({}%, {}%, {}%, {}%)", pct(ink(r)), pct(ink(g)), pct(ink(b)), pct(k))),
    ]
}

