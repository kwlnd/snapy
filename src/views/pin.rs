//! Pins: a picture held on top of every window, like a sticky note.
//!
//! Drag anywhere to move it, the wheel zooms around the cursor, Ctrl+wheel
//! changes how see-through it is, a double click or Esc closes it, Ctrl+C
//! copies it. The right button opens a menu in a small window of its own (a
//! pin can be smaller than the menu). Pins never go to the history.

use std::sync::Arc;

use gpui::{
    AnyWindowHandle, Bounds, Context, EventEmitter, FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, ObjectFit,
    Render, RenderImage, ScrollDelta, ScrollWheelEvent, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, div, img, point, prelude::*, px, size,
};
use image::RgbaImage;

use crate::editor::icons::Icon;
use crate::geom::IRect;
use crate::lang::t;
use crate::platform;
use crate::ui::theme::{self, c, ca};
use crate::ui::widgets::menu_item;

/// What a pin asks the app for.
pub enum PinEvent {
    /// Put this picture on the reference board.
    ToBoard(Arc<RgbaImage>),
    CloseAll,
    /// The pin's window is going away.
    Closed,
}

pub struct Pin {
    image: Arc<RgbaImage>,
    picture: Arc<RenderImage>,
    zoom: f32,
    opacity: f32,
    /// Clicks fall through to the windows under the pin.
    through: bool,
    hwnd: isize,
    own: AnyWindowHandle,
    focus: FocusHandle,
    menu: Option<gpui::WindowHandle<PinMenu>>,
}

impl EventEmitter<PinEvent> for Pin {}

const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 8.0;
const MIN_OPACITY: f32 = 0.1;

/// One wheel notch of zoom: ×1.1, stopping at 100% on the way through it.
pub(crate) fn next_zoom(zoom: f32, up: bool) -> f32 {
    let next = if up { zoom * 1.1 } else { zoom / 1.1 };
    let next = if (zoom < 1.0 && next > 1.0) || (zoom > 1.0 && next < 1.0) { 1.0 } else { next };
    next.clamp(MIN_ZOOM, MAX_ZOOM)
}

/// One Ctrl+wheel notch of opacity: 10 points.
pub(crate) fn next_opacity(opacity: f32, up: bool) -> f32 {
    let next = ((opacity * 10.0).round() + if up { 1.0 } else { -1.0 }) / 10.0;
    next.clamp(MIN_OPACITY, 1.0)
}

/// `rect` resized to `w`×`h` so the screen point `anchor` keeps its place on the picture.
pub(crate) fn zoomed_rect(rect: IRect, anchor: (i32, i32), w: i32, h: i32) -> IRect {
    let fx = (anchor.0 - rect.x0) as f64 / rect.width().max(1) as f64;
    let fy = (anchor.1 - rect.y0) as f64 / rect.height().max(1) as f64;
    let x0 = anchor.0 - (fx * w as f64).round() as i32;
    let y0 = anchor.1 - (fy * h as f64).round() as i32;
    IRect::new(x0, y0, x0 + w, y0 + h)
}

/// Where a new pin goes and its zoom: over `at` (where the picture was on
/// screen) at 100%, else centred on the cursor and shrunk to fit its monitor.
pub(crate) fn start_rect(picture: (u32, u32), at: Option<IRect>, cursor: (i32, i32), monitor: IRect) -> (IRect, f32) {
    let (w, h) = (picture.0.max(1) as i32, picture.1.max(1) as i32);
    if let Some(at) = at {
        return (IRect::new(at.x0, at.y0, at.x0 + w, at.y0 + h), 1.0);
    }
    let fit = (monitor.width() as f32 * 0.8 / w as f32).min(monitor.height() as f32 * 0.8 / h as f32).min(1.0).max(MIN_ZOOM);
    let (w, h) = (((w as f32 * fit).round() as i32).max(1), ((h as f32 * fit).round() as i32).max(1));
    let x0 = (cursor.0 - w / 2).clamp(monitor.x0, (monitor.x1 - w).max(monitor.x0));
    let y0 = (cursor.1 - h / 2).clamp(monitor.y0, (monitor.y1 - h).max(monitor.y0));
    (IRect::new(x0, y0, x0 + w, y0 + h), fit)
}

/// Moves and sizes a window (physical pixels) on the next turn of the event
/// loop: `SetWindowPos` sends `WM_SIZE` at once, and gpui loses that resize
/// while the app is busy with the event that asked for it.
fn place<T: 'static>(hwnd: isize, rect: IRect, cx: &mut Context<T>) {
    cx.spawn(async move |_, _| platform::set_window_rect(hwnd, rect)).detach();
}

/// The window of a pin: borderless, no taskbar button, see-through behind the picture.
pub fn options(rect: IRect) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(rect.x0 as f32), px(rect.y0 as f32)), size(px(rect.width() as f32), px(rect.height() as f32))))),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: true,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}

impl Pin {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, image: Arc<RgbaImage>, rect: IRect, zoom: f32) -> Self {
        platform::disable_transitions(window);
        platform::borderless(window);
        let hwnd = platform::raw_hwnd(window);
        // gpui placed it in logical pixels; the picture is physical.
        place(hwnd, rect, cx);
        let mut bgra = (*image).clone();
        for px in bgra.pixels_mut() {
            px.0.swap(0, 2);
        }
        let picture = Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]));
        let focus = cx.focus_handle();
        Self { image, picture, zoom, opacity: 1.0, through: false, hwnd, own: window.window_handle(), focus, menu: None }
    }

    pub fn through(&self) -> bool {
        self.through
    }

    /// Clicks fall through the pin, or reach it again.
    pub fn set_through(&mut self, on: bool, cx: &mut Context<Self>) {
        self.through = on;
        platform::set_click_through(self.hwnd, on);
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: f32, anchor: Option<(i32, i32)>, cx: &mut Context<Self>) {
        let Some(rect) = platform::window_rect(self.hwnd) else { return };
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (w, h) = (((self.image.width() as f32 * self.zoom).round() as i32).max(8), ((self.image.height() as f32 * self.zoom).round() as i32).max(8));
        let anchor = anchor.unwrap_or(rect.center());
        place(self.hwnd, zoomed_rect(rect, anchor, w, h), cx);
    }

    fn copy(&self) {
        let (image, ticket) = (self.image.clone(), crate::output::clipboard_request());
        crate::jobs::disk(move || {
            if let Err(e) = crate::output::clipboard_write(ticket, || crate::output::copy_image(&image)) {
                platform::message_box_async(tr!("Не удалось скопировать: {e:#}", "Couldn't copy: {e:#}"), true);
            }
        });
    }

    fn save_as(&self) {
        let (image, owner) = (self.image.clone(), self.hwnd);
        let name = format!("{}.png", chrono::Local::now().format(crate::config::DEFAULT_NAME));
        std::thread::spawn(move || {
            let path = rfd::FileDialog::new()
                .set_parent(&platform::Owner(owner))
                .add_filter("png", &["png"])
                .add_filter("jpeg", &["jpg", "jpeg"])
                .set_file_name(name)
                .save_file();
            if let Some(path) = path {
                let path = if path.extension().is_none() { path.with_extension("png") } else { path };
                if let Err(e) = crate::output::save_image(&path, &image) {
                    platform::message_box_async(tr!("Не удалось сохранить: {e:#}", "Couldn't save: {e:#}"), true);
                }
            }
        });
    }

    /// Closes the pin and frees its picture.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        cx.emit(PinEvent::Closed);
        let (own, picture) = (self.own, self.picture.clone());
        cx.defer(move |cx| {
            own.update(cx, |_, window, _| {
                let _ = window.drop_image(picture);
                window.remove_window();
            })
            .ok();
        });
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            cx.defer(move |cx| {
                menu.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
    }

    fn act(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        self.menu = None;
        match action {
            MenuAction::Copy => self.copy(),
            MenuAction::Save => self.save_as(),
            MenuAction::ToBoard => cx.emit(PinEvent::ToBoard(self.image.clone())),
            MenuAction::Actual => self.set_zoom(1.0, None, cx),
            MenuAction::Opacity(o) => self.opacity = o,
            MenuAction::Through => self.set_through(true, cx),
            MenuAction::Close => self.close(cx),
            MenuAction::CloseAll => cx.emit(PinEvent::CloseAll),
        }
        cx.notify();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menu(cx);
        window.focus(&self.focus);
        cx.stop_propagation();
        if event.click_count >= 2 {
            self.close(cx);
        } else {
            // gpui keeps a press on a focusable element to itself: ask Windows to move.
            platform::start_window_drag(self.hwnd);
        }
    }

    fn open_menu(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.close_menu(cx);
        let me = cx.entity().downgrade();
        let (opacity, cursor) = (self.opacity, platform::cursor_pos());
        let rect = PinMenu::rect(cursor);
        let opened = cx.open_window(PinMenu::options(rect), move |window, cx| cx.new(|cx| PinMenu::new(window, cx, me, opacity, rect)));
        match opened {
            Ok(handle) => self.menu = Some(handle),
            Err(e) => log::warn!("pin menu: {e:#}"),
        }
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let dy = match event.delta {
            ScrollDelta::Lines(d) => d.y,
            ScrollDelta::Pixels(d) => f32::from(d.y),
        };
        if dy == 0.0 {
            return;
        }
        if event.modifiers.control {
            self.opacity = next_opacity(self.opacity, dy > 0.0);
        } else {
            self.set_zoom(next_zoom(self.zoom, dy > 0.0), Some(platform::cursor_pos()), cx);
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = crate::ui::keys::latin(event.keystroke.key.as_str());
        let ctrl = event.keystroke.modifiers.control;
        match key {
            "escape" => self.close(cx),
            "c" if ctrl => self.copy(),
            "0" if ctrl => self.set_zoom(1.0, None, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Pin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("pin")
            .group("pin")
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::open_menu))
            // Windows would show its own window menu on the release.
            .on_mouse_up(MouseButton::Right, cx.listener(|_, _: &MouseUpEvent, _, cx| cx.stop_propagation()))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(img(self.picture.clone()).size_full().object_fit(ObjectFit::Fill).opacity(self.opacity))
            // A hairline on hover, so the edge shows against a picture alike.
            .child(div().absolute().inset_0().border_1().border_color(ca(0x00000000)).group_hover("pin", |s| s.border_color(c(theme::LINE_STRONG))))
    }
}

#[derive(Clone, Copy)]
enum MenuAction {
    Copy,
    Save,
    ToBoard,
    Actual,
    Opacity(f32),
    Through,
    Close,
    CloseAll,
}

/// The pin's menu, in a window of its own at the cursor; it closes when it
/// loses focus or a row is picked.
pub struct PinMenu {
    pin: WeakEntity<Pin>,
    opacity: f32,
    _activation: gpui::Subscription,
}

const MENU_W: f32 = 236.0;
const ROW_H: f32 = 32.0;
const ROWS: usize = 11;

impl PinMenu {
    /// The menu's rect in physical pixels: at the cursor, inside its monitor.
    fn rect(cursor: (i32, i32)) -> IRect {
        let monitors = crate::capture::monitors::enumerate();
        let monitor = crate::capture::monitors::at(&monitors, cursor.0, cursor.1);
        let scale = monitor.map_or(1.0, |m| m.scale);
        let (w, h) = ((MENU_W * scale).round() as i32, (((ROWS as f32) * ROW_H + 14.0) * scale).round() as i32);
        let area = monitor.map_or(IRect::new(cursor.0, cursor.1, cursor.0 + w, cursor.1 + h), |m| m.rect);
        let x0 = cursor.0.min(area.x1 - w).max(area.x0);
        let y0 = cursor.1.min(area.y1 - h).max(area.y0);
        IRect::new(x0, y0, x0 + w, y0 + h)
    }

    fn options(rect: IRect) -> WindowOptions {
        WindowOptions { focus: true, window_background: WindowBackgroundAppearance::Opaque, ..options(rect) }
    }

    fn new(window: &mut Window, cx: &mut Context<Self>, pin: WeakEntity<Pin>, opacity: f32, rect: IRect) -> Self {
        platform::disable_transitions(window);
        platform::borderless(window);
        platform::round_corners(window);
        place(platform::raw_hwnd(window), rect, cx);
        window.activate_window();
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.dismiss(window, cx);
            }
        });
        Self { pin, opacity, _activation: activation }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.pin.update(cx, |pin, _| pin.menu = None);
        window.remove_window();
    }

    fn row(&self, id: &'static str, glyph: Icon, label: String, danger: bool, action: MenuAction, cx: &mut Context<Self>) -> impl IntoElement {
        menu_item(id, glyph, &label, danger).on_click(cx.listener(move |this, _, window, cx| {
            let _ = this.pin.update(cx, |pin, cx| pin.act(action, cx));
            window.remove_window();
        }))
    }
}

impl Render for PinMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div().size_full().flex().flex_col().p(px(6.0)).bg(c(theme::SURFACE_2)).text_color(c(theme::INK)).font_family(theme::FONT).text_size(theme::BODY);
        panel = panel
            .child(self.row("p-copy", Icon::Copy, t("Скопировать", "Copy").into(), false, MenuAction::Copy, cx))
            .child(self.row("p-save", Icon::Save, t("Сохранить как…", "Save as…").into(), false, MenuAction::Save, cx))
            .child(self.row("p-board", Icon::Layers, t("На доску", "To the board").into(), false, MenuAction::ToBoard, cx))
            .child(self.row("p-actual", Icon::Image, t("Масштаб 100%", "Zoom 100%").into(), false, MenuAction::Actual, cx));
        for (id, value) in [("p-o100", 1.0f32), ("p-o75", 0.75), ("p-o50", 0.5), ("p-o25", 0.25)] {
            let mark = if (self.opacity - value).abs() < 0.01 { "  ✓" } else { "" };
            let label = tr!("Непрозрачность {}%{mark}", "Opacity {}%{mark}", (value * 100.0) as u32);
            panel = panel.child(self.row(id, Icon::Eye, label, false, MenuAction::Opacity(value), cx));
        }
        panel
            .child(self.row("p-through", Icon::EyeOff, t("Сквозь клики", "Click-through").into(), false, MenuAction::Through, cx))
            .child(self.row("p-close", Icon::Close, t("Закрыть", "Close").into(), false, MenuAction::Close, cx))
            .child(self.row("p-closeall", Icon::Trash, t("Закрыть все", "Close all").into(), true, MenuAction::CloseAll, cx))
    }
}

