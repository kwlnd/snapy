//! The countdown before a delayed capture: a small glass pill at the top of
//! the monitor under the cursor, hidden from screen capture, never takes
//! focus. A click on it or Esc cancels; at zero it reports `Done`.

use std::time::{Duration, Instant};

use gpui::{Bounds, ClickEvent, Context, CursorStyle, EventEmitter, FontWeight, IntoElement, Render, Window, WindowKind, WindowOptions, div, point, prelude::*, px, size};

use crate::lang::t;
use crate::platform;
use crate::ui::theme::{self, c};

/// Capsule size in logical pixels.
pub const WIDTH: f32 = 300.0;
pub const HEIGHT: f32 = 48.0;

pub enum CountdownOut {
    Done,
    Cancelled,
}

impl EventEmitter<CountdownOut> for Countdown {}

pub struct Countdown {
    until: Instant,
    finished: bool,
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

/// Seconds left, rounded up: 3, 2, 1 (0 when done).
pub fn seconds_left(left: Duration) -> u64 {
    left.as_millis().div_ceil(1000) as u64
}

fn esc_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    // The pill never has focus, so Esc is read from the keyboard state: held
    // now, or pressed since the last look (a quick tap between two ticks).
    let state = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16;
    state & 0x8001 != 0
}

impl Countdown {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, seconds: u32) -> Self {
        platform::disable_transitions(window);
        platform::round_corners(window);
        if !platform::exclude_from_capture(window) {
            log::warn!("the countdown may show up in the capture");
        }
        let scale = window.scale_factor();
        let (w, h) = ((WIDTH * scale).round() as i32, (HEIGHT * scale).round() as i32);
        let mut cursor = windows::Win32::Foundation::POINT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor);
        }
        let monitors = crate::capture::monitors::enumerate();
        let area = crate::capture::monitors::at(&monitors, cursor.x, cursor.y).map_or(crate::capture::screen::virtual_screen(), |m| m.work);
        let x = area.x0 + (area.width() - w) / 2;
        let y = area.y0 + (24.0 * scale).round() as i32;
        platform::place_noactivate(window, crate::geom::IRect::new(x, y, x + w, y + h));
        platform::set_no_activate(window);
        // Forget an Esc pressed before the countdown began.
        let _ = esc_down();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let alive = this.update(cx, |this, cx| this.tick(cx)).unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
        Self { until: Instant::now() + Duration::from_secs(seconds.max(1) as u64), finished: false }
    }

    /// One step of the clock; false once it is over.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if self.finished {
            return false;
        }
        if esc_down() {
            self.finish(CountdownOut::Cancelled, cx);
            return false;
        }
        if Instant::now() >= self.until {
            self.finish(CountdownOut::Done, cx);
            return false;
        }
        cx.notify();
        true
    }

    fn finish(&mut self, out: CountdownOut, cx: &mut Context<Self>) {
        if !self.finished {
            self.finished = true;
            cx.emit(out);
        }
    }
}

impl Render for Countdown {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let left = seconds_left(self.until.saturating_duration_since(Instant::now()));
        div()
            .id("countdown")
            .size_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(18.0))
            .bg(c(theme::PANEL))
            .font_family(theme::FONT)
            .cursor(CursorStyle::PointingHand)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.finish(CountdownOut::Cancelled, cx)))
            .child(div().w(px(28.0)).text_size(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(c(theme::INK)).child(left.to_string()))
            .child(div().text_size(theme::FOOTNOTE).text_color(c(theme::INK_MUTED)).child(t("Снимок… Esc или клик — отмена", "Capturing… Esc or a click cancels")))
    }
}

