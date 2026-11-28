//! Full-screen region picker over a frozen screenshot: hover a window to
//! select it, drag a rectangle, inspect pixels in the magnifier.

use std::sync::Arc;
use std::time::Instant;

use gpui::{
    Bounds, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Render,
    RenderImage, Window, canvas, div, fill, img, point, prelude::*, px, size,
};

use crate::capture::Capture;
use crate::geom::IRect;
use crate::lang::t;
use crate::platform;
use crate::ui::theme::{self, c, ca};

/// What the picked area is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayMode {
    Region,
    /// Window picker: clicks only, no dragging.
    Window,
    Record,
    /// Colour picker: the magnifier only, a click takes the pixel.
    Color,
    /// A region whose text goes to the clipboard (T in the region picker).
    Text,
    /// A region whose QR code is read (Q in the region picker).
    Qr,
    /// A region pinned on top of everything (P in the region picker).
    Pin,
    /// A region of a window that is scrolled and stitched (L in the region picker).
    Scroll,
}

pub enum OverlayResult {
    /// Selected rect in capture image coordinates.
    Region(IRect),
    /// The pixel under the cursor and where it is on the screen.
    Color { rgb: [u8; 3], at: (i32, i32) },
    Cancel,
}

/// The user is done; `Overlay::finish` hands over the outcome.
pub struct Finished;

impl EventEmitter<Finished> for Overlay {}

pub struct Overlay {
    capture: Arc<Capture>,
    picture: Arc<RenderImage>,
    mode: OverlayMode,
    pub magnifier: bool,
    focus: FocusHandle,
    press: Option<(i32, i32)>,
    dragging: bool,
    shift: bool,
    ctrl: bool,
    /// Cursor in image pixels.
    cursor: (i32, i32),
    opened: Instant,
    result: Option<OverlayResult>,
}

const CELLS: i32 = 15;
const CELL: f32 = 8.0;

impl Overlay {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, capture: Arc<Capture>, mode: OverlayMode, magnifier: bool) -> Self {
        platform::disable_transitions(window);
        platform::place_topmost(window, capture.bounds);
        platform::force_foreground(window);
        let picture = capture.picture.clone();
        let cursor = (capture.cursor.0 - capture.bounds.x0, capture.cursor.1 - capture.bounds.y0);
        let focus = cx.focus_handle();
        window.focus(&focus);
        // The hints fade after 4 s (see `hints`): repaint only while they fade,
        // not the whole time (each repaint is a full-screen frame).
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            for _ in 0..22 {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
            }
        })
        .detach();
        Self { capture, picture, mode, magnifier, focus, press: None, dragging: false, shift: false, ctrl: false, cursor, opened: Instant::now(), result: None }
    }

    /// The outcome, with the capture it was picked from.
    pub fn finish(&mut self) -> Option<(OverlayResult, OverlayMode, Arc<Capture>)> {
        self.result.take().map(|r| (r, self.mode, self.capture.clone()))
    }

    /// Clicks only: no dragging, no whole-screen keys.
    fn windows_only(&self) -> bool {
        matches!(self.mode, OverlayMode::Window | OverlayMode::Color)
    }

    fn color_at(&self, px: (i32, i32)) -> OverlayResult {
        let rgb = self.capture.rgb_at(px.0, px.1).unwrap_or_default();
        OverlayResult::Color { rgb, at: (px.0 + self.capture.bounds.x0, px.1 + self.capture.bounds.y0) }
    }

    fn image_bounds(&self) -> IRect {
        self.capture.full()
    }

    /// Window (or control with Ctrl, or monitor) under an image pixel.
    fn hover_rect(&self, px: (i32, i32), controls: bool) -> IRect {
        let b = self.capture.bounds;
        let (sx, sy) = (px.0 + b.x0, px.1 + b.y0);
        let list = if controls { &self.capture.windows.detailed } else { &self.capture.windows.windows };
        let screen_rect = list.iter().find(|r| r.contains(sx, sy)).copied().or_else(|| self.capture.monitor_at(sx, sy).map(|m| m.rect)).unwrap_or(b);
        self.capture.to_image_rect(screen_rect).intersect(&self.image_bounds())
    }

    fn monitor_rect(&self, px: (i32, i32)) -> IRect {
        let b = self.capture.bounds;
        let m = self.capture.monitor_at(px.0 + b.x0, px.1 + b.y0).map_or(b, |m| m.rect);
        self.capture.to_image_rect(m).intersect(&self.image_bounds())
    }

    fn done(&mut self, result: OverlayResult, cx: &mut Context<Self>) {
        if self.result.is_none() {
            self.result = Some(result);
            cx.emit(Finished);
        }
    }

    fn to_pixels(&self, position: gpui::Point<gpui::Pixels>, window: &Window) -> (i32, i32) {
        let scale = window.scale_factor();
        let image = self.image_bounds();
        (((f32::from(position.x) * scale).floor() as i32).clamp(0, image.x1 - 1), ((f32::from(position.y) * scale).floor() as i32).clamp(0, image.y1 - 1))
    }

    fn selection(&self) -> IRect {
        match self.press {
            Some(start) if self.dragging => {
                let mut end = self.cursor;
                if self.shift {
                    let side = (end.0 - start.0).abs().max((end.1 - start.1).abs());
                    end = (start.0 + side * (end.0 - start.0).signum(), start.1 + side * (end.1 - start.1).signum());
                }
                IRect::from_pixels(start, end).intersect(&self.image_bounds())
            }
            _ => self.hover_rect(self.cursor, self.ctrl),
        }
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.cursor = self.to_pixels(event.position, window);
        if event.button == MouseButton::Right {
            if self.dragging {
                self.press = None;
                self.dragging = false;
                cx.notify();
            } else {
                self.done(OverlayResult::Cancel, cx);
            }
            return;
        }
        self.press = Some(self.cursor);
        self.dragging = false;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.cursor = self.to_pixels(event.position, window);
        self.shift = event.modifiers.shift;
        self.ctrl = event.modifiers.control;
        if let Some(start) = self.press
            && !self.dragging
            && !self.windows_only()
            && ((self.cursor.0 - start.0).abs() > 3 || (self.cursor.1 - start.1).abs() > 3)
        {
            self.dragging = true;
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        self.cursor = self.to_pixels(event.position, window);
        if self.press.is_some() && self.mode == OverlayMode::Color {
            self.press = None;
            let picked = self.color_at(self.cursor);
            self.done(picked, cx);
        } else if self.press.is_some() {
            let selection = self.selection();
            self.press = None;
            self.done(OverlayResult::Region(selection), cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = crate::ui::keys::latin(event.keystroke.key.as_str());
        let m = event.keystroke.modifiers;
        self.shift = m.shift;
        self.ctrl = m.control;
        let cursor = self.cursor;
        match key {
            "escape" => self.done(OverlayResult::Cancel, cx),
            "space" if !self.windows_only() => {
                let rect = self.monitor_rect(cursor);
                self.done(OverlayResult::Region(rect), cx)
            }
            "f" if !self.windows_only() => {
                let rect = self.image_bounds();
                self.done(OverlayResult::Region(rect), cx)
            }
            "enter" if self.mode == OverlayMode::Color => {
                let picked = self.color_at(cursor);
                self.done(picked, cx)
            }
            "enter" => {
                let rect = self.hover_rect(cursor, m.control);
                self.done(OverlayResult::Region(rect), cx)
            }
            "c" if !m.control && self.mode == OverlayMode::Region => {
                let picked = self.color_at(cursor);
                self.done(picked, cx)
            }
            // The picked region is read instead of captured.
            "t" if !m.control && matches!(self.mode, OverlayMode::Region | OverlayMode::Qr | OverlayMode::Pin) => {
                self.mode = OverlayMode::Text;
                self.opened = Instant::now();
                cx.notify();
            }
            "l" if !m.control && matches!(self.mode, OverlayMode::Region | OverlayMode::Text | OverlayMode::Qr | OverlayMode::Pin) => {
                self.mode = OverlayMode::Scroll;
                self.opened = Instant::now();
                cx.notify();
            }
            "p" if !m.control && matches!(self.mode, OverlayMode::Region | OverlayMode::Text | OverlayMode::Qr) => {
                self.mode = OverlayMode::Pin;
                self.opened = Instant::now();
                cx.notify();
            }
            "q" if !m.control && matches!(self.mode, OverlayMode::Region | OverlayMode::Text | OverlayMode::Pin) => {
                self.mode = OverlayMode::Qr;
                self.opened = Instant::now();
                cx.notify();
            }
            "left" | "right" | "up" | "down" => {
                let step = if m.shift { 10 } else { 1 };
                let d = match key {
                    "left" => (-step, 0),
                    "right" => (step, 0),
                    "up" => (0, -step),
                    _ => (0, step),
                };
                let b = self.capture.bounds;
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetCursorPos(cursor.0 + d.0 + b.x0, cursor.1 + d.1 + b.y0);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn hints(&self, monitor: IRect, scale: f32) -> Option<gpui::AnyElement> {
        let age = self.opened.elapsed().as_secs_f32();
        let alpha = (1.0 - (age - 4.0) / 0.6).clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return None;
        }
        let text = match self.mode {
            OverlayMode::Window => t("Клик — окно   ·   Ctrl — элементы   ·   Esc — отмена", "Click — window   ·   Ctrl — elements   ·   Esc — cancel"),
            OverlayMode::Color => t("Клик — взять цвет   ·   стрелки — на пиксель   ·   Esc — отмена", "Click — take the colour   ·   arrows — by a pixel   ·   Esc — cancel"),
            OverlayMode::Record => t("Запись: тяни — область   ·   клик — окно   ·   пробел — экран   ·   Esc — отмена", "Recording: drag — region   ·   click — window   ·   space — screen   ·   Esc — cancel"),
            OverlayMode::Region => t(
                "Тяни — область   ·   клик — окно   ·   пробел — экран   ·   C — цвет   ·   T — текст   ·   Q — QR   ·   P — закрепить   ·   L — длинный   ·   Esc — отмена",
                "Drag — region   ·   click — window   ·   space — screen   ·   C — colour   ·   T — text   ·   Q — QR   ·   P — pin   ·   L — long   ·   Esc — cancel",
            ),
            OverlayMode::Text => t("Текст: тяни — область   ·   клик — окно   ·   Q — QR   ·   Esc — отмена", "Text: drag — region   ·   click — window   ·   Q — QR   ·   Esc — cancel"),
            OverlayMode::Scroll => t("Длинный скрин: тяни — область прокрутки   ·   клик — окно   ·   Esc — отмена", "Long screenshot: drag — the area that scrolls   ·   click — window   ·   Esc — cancel"),
            OverlayMode::Pin => t("Закрепить: тяни — область   ·   клик — окно   ·   T — текст   ·   Esc — отмена", "Pin: drag — region   ·   click — window   ·   T — text   ·   Esc — cancel"),
            OverlayMode::Qr => t("QR: тяни — область   ·   клик — окно   ·   пробел — экран   ·   T — текст   ·   Esc — отмена", "QR: drag — region   ·   click — window   ·   space — screen   ·   T — text   ·   Esc — cancel"),
        };
        // Centred on top of the monitor under the cursor; hidden when the cursor is near.
        let cx_px = (monitor.x0 + monitor.x1) as f32 / 2.0 / scale;
        let top = monitor.y0 as f32 / scale + 20.0;
        let (px_x, px_y) = (self.cursor.0 as f32 / scale, self.cursor.1 as f32 / scale);
        if (px_x - cx_px).abs() < 360.0 && (px_y - top).abs() < 80.0 {
            return None;
        }
        Some(
            div()
                .absolute()
                .left(px(cx_px - 330.0))
                .top(px(top))
                .w(px(660.0))
                .flex()
                .justify_center()
                .opacity(alpha)
                .child(
                    div()
                        .px(theme::SPACE_4)
                        .py(px(10.0))
                        .rounded(theme::RADIUS_XL)
                        .bg(ca(theme::BAR))
                        .border_1()
                        .border_color(ca(theme::GLASS_RIM))
                        .text_size(theme::FOOTNOTE)
                        .text_color(c(theme::INK_MUTED))
                        .child(text),
                )
                .into_any_element(),
        )
    }

    fn magnifier(&self, monitor: IRect, scale: f32) -> gpui::AnyElement {
        let (cx_, cy_) = self.cursor;
        let side = CELLS as f32 * CELL;
        let info_h = 44.0;
        let total_h = side + info_h + 8.0;
        let p = (cx_ as f32 / scale, cy_ as f32 / scale);
        let mon = (monitor.x0 as f32 / scale, monitor.y0 as f32 / scale, monitor.x1 as f32 / scale, monitor.y1 as f32 / scale);
        let mut x = p.0 + 28.0;
        let mut y = p.1 + 28.0;
        if x + side > mon.2 {
            x = p.0 - 28.0 - side;
        }
        if y + total_h > mon.3 {
            y = p.1 - 28.0 - total_h;
        }
        let half = CELLS / 2;
        let mut colors = Vec::with_capacity((CELLS * CELLS) as usize);
        for dy in -half..=half {
            for dx in -half..=half {
                colors.push(self.capture.rgb_at(cx_ + dx, cy_ + dy).map_or(theme::BG, |[r, g, b]| ((r as u32) << 16) | ((g as u32) << 8) | b as u32));
            }
        }
        let center = colors[(half * CELLS + half) as usize];
        let sx = cx_ + self.capture.bounds.x0;
        let sy = cy_ + self.capture.bounds.y0;
        let grid = canvas(
            move |bounds, _, _| (bounds, colors),
            move |_, (bounds, colors), window, _| {
                // A canvas is not clipped by its parent's rounding: the corner cells
                // carry the frame's radius (one cell) themselves.
                let r = px(CELL);
                let last = CELLS - 1;
                for (i, color) in colors.iter().enumerate() {
                    let (col, row) = (i as i32 % CELLS, i as i32 / CELLS);
                    let corners = gpui::Corners {
                        top_left: if col == 0 && row == 0 { r } else { px(0.0) },
                        top_right: if col == last && row == 0 { r } else { px(0.0) },
                        bottom_right: if col == last && row == last { r } else { px(0.0) },
                        bottom_left: if col == 0 && row == last { r } else { px(0.0) },
                    };
                    let cell = Bounds::new(point(bounds.left() + px(col as f32 * CELL), bounds.top() + px(row as f32 * CELL)), size(px(CELL), px(CELL)));
                    window.paint_quad(fill(cell, c(*color)).corner_radii(corners));
                }
                // The centre cell: dark ring outside, light ring inside.
                let cell = Bounds::new(point(bounds.left() + px(half as f32 * CELL), bounds.top() + px(half as f32 * CELL)), size(px(CELL), px(CELL)));
                window.paint_quad(gpui::outline(cell.dilate(px(1.0)), c(theme::BG), gpui::BorderStyle::Solid));
                window.paint_quad(gpui::outline(cell, c(theme::INK), gpui::BorderStyle::Solid));
            },
        )
        .size(px(side));
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(side))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().relative().w(px(side)).h(px(side)).child(grid).child(div().absolute().inset_0().rounded(px(CELL)).border_1().border_color(ca(theme::GLASS_RIM))))
            .child(
                div()
                    .w(px(side))
                    .h(px(info_h))
                    .px(px(8.0))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .rounded(theme::RADIUS_MD)
                    .bg(ca(theme::BAR))
                    .border_1()
                    .border_color(ca(theme::GLASS_RIM))
                    .child(div().size(px(28.0)).flex_none().rounded(theme::RADIUS_SM).bg(c(center)).border_1().border_color(ca(0xffffff1c)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().font_family(theme::FONT_MONO).text_size(theme::FOOTNOTE).text_color(c(theme::INK)).child(format!("#{center:06x}")))
                            .child(div().text_size(theme::CAPTION).text_color(c(theme::INK_MUTED)).child(format!("{sx}, {sy}"))),
                    ),
            )
            .into_any_element()
    }
}

impl Focusable for Overlay {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let sel = self.selection();
        let image = self.image_bounds();
        let monitor = self.monitor_rect(self.cursor);
        let l = |v: i32| px(v as f32 / scale);
        let shade = ca(0x00000080);
        let ink = if self.mode == OverlayMode::Record { theme::DANGER } else { theme::INK };

        let (sw, sh) = (sel.width(), sel.height());
        let label_w = 90.0;
        let mut lx = sel.x0 as f32 / scale;
        let mut ly = sel.y0 as f32 / scale - 34.0;
        if ly < monitor.y0 as f32 / scale + 4.0 {
            ly = sel.y0 as f32 / scale + 8.0;
            lx += 8.0;
        }
        lx = lx.clamp(monitor.x0 as f32 / scale + 4.0, (monitor.x1 as f32 / scale - label_w - 4.0).max(monitor.x0 as f32 / scale));
        let picking = self.mode == OverlayMode::Color;

        let root = div()
            .id("overlay")
            .key_context("Overlay")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .font_family(theme::FONT)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(img(self.picture.clone()).absolute().top_0().left_0().w(l(image.x1)).h(l(image.y1)).object_fit(ObjectFit::Fill));
        // The colour picker shows the screen as it is: no shade, frame or size.
        if picking {
            return root.child(self.magnifier(monitor, scale)).children(self.hints(monitor, scale)).into_any_element();
        }
        root
            // Shade around the selection.
            .child(div().absolute().left_0().top_0().w(l(image.x1)).h(l(sel.y0)).bg(shade))
            .child(div().absolute().left_0().top(l(sel.y1)).w(l(image.x1)).h(l(image.y1 - sel.y1)).bg(shade))
            .child(div().absolute().left_0().top(l(sel.y0)).w(l(sel.x0)).h(l(sel.y1 - sel.y0)).bg(shade))
            .child(div().absolute().left(l(sel.x1)).top(l(sel.y0)).w(l(image.x1 - sel.x1)).h(l(sel.y1 - sel.y0)).bg(shade))
            // Recording marks its area in red, like the frame shown while it records.
            .child(
                div()
                    .absolute()
                    .left(l(sel.x0))
                    .top(l(sel.y0))
                    .w(l(sw))
                    .h(l(sh))
                    .border(if self.dragging { px(1.0) } else { px(2.0) })
                    .border_color(c(ink)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(lx))
                    .top(px(ly))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(theme::RADIUS_SM)
                    .bg(ca(theme::BAR))
                    .border_1()
                    .border_color(ca(theme::GLASS_RIM))
                    .text_size(theme::CAPTION)
                    .text_color(c(theme::INK))
                    .child(format!("{sw} × {sh}")),
            )
            .children(self.magnifier.then(|| self.magnifier(monitor, scale)))
            .children(self.hints(monitor, scale))
            .into_any_element()
    }
}
