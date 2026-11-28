//! The small glass panel that controls a running recording: a blinking dot, the
//! clock, pause / stop / discard. Hidden from screen capture, never takes focus.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Bounds, ClickEvent, Context, CursorStyle, FontWeight, IntoElement, Render, Window, WindowKind, WindowOptions, div, point, prelude::*, px, size};

use crate::editor::icons::Icon;
use crate::geom::IRect;
use crate::lang::t;
use crate::platform;
use crate::record::{Control, State, clock};
use crate::ui::icons::icon;
use crate::ui::theme::{self, c, ca};

/// Capsule size in logical pixels.
pub const WIDTH: f32 = 248.0;
pub const HEIGHT: f32 = 48.0;

pub struct Recorder {
    control: Arc<Control>,
    blink: bool,
}

pub fn options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(WIDTH), px(HEIGHT))))),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    }
}

impl Recorder {
    /// `rect` is the recorded area in screen pixels; the panel goes next to it.
    pub fn new(window: &mut Window, cx: &mut Context<Self>, control: Arc<Control>, rect: IRect) -> Self {
        platform::disable_transitions(window);
        platform::round_corners(window);
        if !platform::exclude_from_capture(window) {
            log::warn!("the recording panel may show up in the video");
        }
        let scale = window.scale_factor();
        let (w, h) = ((WIDTH * scale).round() as i32, (HEIGHT * scale).round() as i32);
        let (place, _) = crate::record::panel_rect(rect, (w, h));
        platform::place_noactivate(window, place);
        platform::set_no_activate(window);
        // Blink and clock.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                if this.update(cx, |this, cx| {
                    this.blink = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()) % 800) < 480;
                    cx.notify();
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { control, blink: true }
    }

    fn button(&self, id: &'static str, glyph: Icon, tip: &'static str, cx: &mut Context<Self>, act: impl Fn(&Control) + 'static) -> impl IntoElement {
        let _ = tip;
        div()
            .id(id)
            .size(px(36.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(ca(theme::HOVER)))
            .child(icon(glyph, px(20.0), theme::INK))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                act(&this.control);
                cx.notify();
            }))
    }
}

impl Render for Recorder {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.control.state();
        let paused = state == State::Paused;
        let stopping = state == State::Stopping;
        let dot = if paused || stopping {
            theme::INK_SUBTLE
        } else if self.blink {
            theme::DANGER
        } else {
            0x6b2b2a
        };
        let text = if stopping { t("Сохраняю…", "Saving…").to_string() } else { clock(self.control.elapsed_ms()) };
        let mut bar = div()
            .size_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .px(px(10.0))
            .bg(c(theme::PANEL))
            .font_family(theme::FONT)
            .child(div().w(px(20.0)).flex().justify_center().child(div().size(px(10.0)).rounded_full().bg(c(dot))))
            .child(div().w(px(if stopping { 160.0 } else { 64.0 })).text_size(theme::BODY).font_weight(FontWeight::SEMIBOLD).text_color(c(if paused { theme::INK_MUTED } else { theme::INK })).child(text));
        if !stopping {
            let (glyph, tip) = if paused { (Icon::Play, t("Продолжить", "Resume")) } else { (Icon::Pause, t("Пауза", "Pause")) };
            bar = bar
                .child(div().w(px(1.0)).h(px(20.0)).mx(px(8.0)).bg(ca(theme::DIVIDER)))
                .child(self.button("pause", glyph, tip, cx, |c| c.toggle_pause()))
                .child(self.button("stop", Icon::Stop, t("Остановить и сохранить", "Stop and save"), cx, |c| c.stop()))
                .child(self.button("discard", Icon::Trash, t("Выбросить запись", "Discard the recording"), cx, |c| c.discard()));
        }
        bar
    }
}
