//! A small glass note in the corner of the screen for things that finish in
//! the background: "ссылка скопирована", "запись сохранена". It never takes focus;
//! clicking it opens what it is about.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, Bounds, Context, CursorStyle, EventEmitter, FontWeight, IntoElement, Render, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, size};

use crate::ui::theme::{self, c};
use crate::{capture, platform};

pub enum NoticeAction {
    OpenUrl(String),
    ShowFile(PathBuf),
    /// Download this installer and run it (`update::install`).
    InstallUpdate(String),
}

/// The note asks to be closed (clicked, timed out).
pub struct Dismiss;

pub struct Notice {
    title: String,
    detail: String,
    action: Option<NoticeAction>,
    error: bool,
    /// Stays until replaced (work in progress).
    sticky: bool,
    shown: Instant,
    hovered: bool,
}

impl EventEmitter<Dismiss> for Notice {}

const WIDTH: f32 = 360.0;
const HEIGHT: f32 = 60.0;
const EDGE: f32 = 12.0;

pub fn options(cx: &mut App) -> WindowOptions {
    let monitors = capture::monitors::enumerate();
    let mut cursor = windows::Win32::Foundation::POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor);
    }
    let monitor = capture::monitors::at(&monitors, cursor.x, cursor.y).or(monitors.first()).copied();
    let scale = monitor.map_or(1.0, |m| m.scale);
    let work = monitor.map_or(crate::geom::IRect::new(0, 0, 1280, 800), |m| m.work);
    // gpui positions windows in logical pixels.
    let x = work.x1 as f32 / scale - WIDTH - EDGE;
    let y = work.y1 as f32 / scale - HEIGHT - EDGE;
    let _ = cx;
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(x), px(y)), size(px(WIDTH), px(HEIGHT))))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Opaque,
        ..Default::default()
    }
}

impl Notice {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, title: String, detail: String, action: Option<NoticeAction>, error: bool, sticky: bool) -> Self {
        platform::disable_transitions(window);
        platform::round_corners(window);
        platform::set_topmost(window);
        platform::set_no_activate(window);
        // Expiry: checked twice a second; hovering the note keeps it.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let gone = this
                    .update(cx, |this, cx| {
                        let life = if this.error { 8.0 } else { 5.0 };
                        if this.hovered {
                            this.shown = Instant::now();
                        } else if !this.sticky && this.shown.elapsed().as_secs_f32() > life {
                            cx.emit(Dismiss);
                            return true;
                        }
                        false
                    })
                    .unwrap_or(true);
                if gone {
                    break;
                }
            }
        })
        .detach();
        Self { title, detail, action, error, sticky, shown: Instant::now(), hovered: false }
    }
}

impl Render for Notice {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let clickable = self.action.is_some();
        div()
            .id("notice")
            .size_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(theme::SPACE_3)
            .px(theme::SPACE_4)
            // The window itself is rounded by DWM; an inner radius or border would clip against it.
            .bg(c(theme::PANEL))
            .font_family(theme::FONT)
            .when(clickable, |s| s.cursor(CursorStyle::PointingHand).hover(|s| s.bg(c(theme::SURFACE))))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| this.hovered = *hovered))
            .on_click(cx.listener(|this, _, _, cx| {
                match this.action.take() {
                    Some(NoticeAction::OpenUrl(url)) => platform::open_path(std::path::Path::new(&url)),
                    Some(NoticeAction::ShowFile(path)) => platform::show_in_explorer(&path),
                    Some(NoticeAction::InstallUpdate(url)) => {
                        std::thread::spawn(move || {
                            if let Err(e) = crate::update::install(&url) {
                                platform::message_box_async(tr!("Не получилось обновиться: {e:#}", "Couldn't update: {e:#}"), true);
                            }
                        });
                    }
                    None => {}
                }
                cx.emit(Dismiss);
            }))
            .child(div().flex_none().size(px(8.0)).rounded_full().bg(c(if self.error { theme::DANGER } else { theme::INK })))
            .child(div().flex_1().min_w_0().child(crate::ui::widgets::pop_in(
                "notice-text",
                div()
                    .flex()
                    .flex_col()
                    .child(div().truncate().text_size(theme::BODY).font_weight(FontWeight::SEMIBOLD).text_color(c(theme::INK)).child(self.title.clone()))
                    .child(div().truncate().text_size(theme::FOOTNOTE).text_color(c(theme::INK_MUTED)).child(self.detail.clone())),
            )))
    }
}
