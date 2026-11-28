//! Window chrome drawn by us. There is no title bar strip: the caption buttons
//! sit in the window's top-right corner over the interface, and a part of the
//! interface (a page header, a grip) is the drag area. The system bar is hidden
//! (`appears_transparent`); the areas are registered with `window_control_area`,
//! so Windows still does the dragging, double-click maximize, edge snapping and
//! snap layouts itself.

use gpui::{AnyElement, Div, IntoElement, Pixels, Window, WindowControlArea, div, prelude::*, px};

use crate::ui::theme::{self, c, ca};
use crate::ui::widgets::glass;

/// Height of the caption buttons in a window corner.
pub const CAPTION_H: Pixels = px(32.0);
const BUTTON_W: f32 = 46.0;
const PILL_BUTTON: f32 = 34.0;
const PILL_GRIP: f32 = 22.0;
/// Windows 11's close button red.
const CLOSE_HOVER: u32 = 0xc42b1c;

/// Makes `el` the window's drag area: drag moves the window, a double click maximizes.
pub fn drag_area(el: Div) -> Div {
    el.window_control_area(WindowControlArea::Drag)
}

/// Minimize, maximize and close flush with the window's top-right corner, as
/// Windows 11 draws them: the whole button lights up, close turns red (the
/// window's rounded corner clips the close button, like the system one).
pub fn caption_buttons(window: &Window) -> Div {
    let ink = ink(window);
    let button = |area, glyph, close| system_button(area, glyph, close);
    div()
        .flex_none()
        .flex()
        .flex_row()
        .child(button(WindowControlArea::Min, minimize_glyph(ink), false))
        .child(button(WindowControlArea::Max, maximize_glyph(window.is_maximized(), ink), false))
        .child(button(WindowControlArea::Close, close_glyph(ink), true))
}

/// The caption buttons in a glass pill with a grip to drag the window by:
/// for canvases, where nothing else can be the drag area.
pub fn caption_pill(window: &Window) -> Div {
    let ink = ink(window);
    let button = |area, glyph, close| hover_circle(div().w(px(PILL_BUTTON)).h(px(30.0)), area, glyph, close);
    let mut dots = div().flex().flex_wrap().gap(px(3.0)).w(px(11.0)).justify_center();
    for _ in 0..6 {
        dots = dots.child(div().size(px(3.0)).rounded_full().bg(c(theme::INK_SUBTLE)));
    }
    glass()
        .flex()
        .flex_row()
        .items_center()
        .p(px(4.0))
        .child(drag_area(div().w(px(PILL_GRIP)).h(px(30.0)).flex().items_center().justify_center().child(dots)))
        .child(button(WindowControlArea::Min, minimize_glyph(ink), false))
        .child(button(WindowControlArea::Max, maximize_glyph(window.is_maximized(), ink), false))
        .child(button(WindowControlArea::Close, close_glyph(ink), true))
}

/// A caption button of a page header: a 46x32 cell that fills on hover.
fn system_button(area: WindowControlArea, glyph: AnyElement, close: bool) -> Div {
    div()
        .w(px(BUTTON_W))
        .h(CAPTION_H)
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .when(close, |s| s.group("caption-close").hover(|s| s.bg(c(CLOSE_HOVER))))
        .when(!close, |s| s.hover(|s| s.bg(ca(theme::HOVER))))
        .child(glyph)
}

/// A caption button in a pill: the whole `cell` is the hit area, the hover is a circle in its
/// middle (a square highlight ran past the pill's and the window's rounded edges).
fn hover_circle(cell: Div, area: WindowControlArea, glyph: AnyElement, close: bool) -> Div {
    let group: &'static str = match area {
        WindowControlArea::Min => "caption-min",
        WindowControlArea::Max => "caption-max",
        _ => "caption-close",
    };
    cell.group(group).flex().items_center().justify_center().window_control_area(area).child(
        div()
            .size(px(28.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .group_hover(group, move |s| if close { s.bg(c(CLOSE_HOVER)) } else { s.bg(ca(theme::HOVER)) })
            .child(glyph),
    )
}

fn ink(window: &Window) -> u32 {
    if window.is_window_active() { theme::INK_MUTED } else { theme::INK_SUBTLE }
}

fn minimize_glyph(ink: u32) -> AnyElement {
    div().w(px(10.0)).h(px(1.0)).bg(c(ink)).into_any_element()
}

fn maximize_glyph(maximized: bool, ink: u32) -> AnyElement {
    if maximized {
        // Restore: a square with the corner of a second one behind it (no fill, so any background works).
        div()
            .relative()
            .size(px(11.0))
            .child(div().absolute().top(px(0.0)).right(px(0.0)).size(px(8.0)).border_t_1().border_r_1().border_color(c(ink)).rounded(px(1.0)))
            .child(div().absolute().bottom(px(0.0)).left(px(0.0)).size(px(8.0)).border_1().border_color(c(ink)).rounded(px(1.0)))
            .into_any_element()
    } else {
        div().size(px(9.0)).border_1().border_color(c(ink)).rounded(px(1.0)).into_any_element()
    }
}

/// The cross turns white when its button turns red.
fn close_glyph(ink: u32) -> AnyElement {
    div().text_size(px(13.0)).text_color(c(ink)).group_hover("caption-close", |s| s.text_color(c(0xffffff))).child("✕").into_any_element()
}
