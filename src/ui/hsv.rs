//! HSV colour field: a saturation / value square and a hue strip, shared by
//! the colour window and the editor's custom colour popup.
//!
//! The owner keeps an [`Hsv`] and draws `field` and `hue_strip`; a press
//! starts a drag that follows the mouse anywhere in the window until release
//! (a window-wide listener, so dragging out of a popup keeps working).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, CursorStyle, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas, div,
    linear_color_stop, linear_gradient, prelude::*, px, relative,
};

use super::theme::{self, c, ca};
use crate::views::color::{hsv_to_rgb, rgb_to_hsv, rgb_u32};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Field,
    Hue,
}

/// Hue in degrees, saturation and value 0..1. Kept apart from RGB so the hue
/// survives dragging through greys.
#[derive(Default)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
    drag: Option<Part>,
    field: Rc<Cell<Bounds<Pixels>>>,
    hue: Rc<Cell<Bounds<Pixels>>>,
}

/// What a press at `x`, `y` (0..1 across the part) sets: (h, s, v), with
/// `None` for what stays.
fn value_at(part: Part, x: f32, y: f32) -> (Option<f32>, Option<f32>, Option<f32>) {
    let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    match part {
        Part::Field => (None, Some(x), Some(1.0 - y)),
        Part::Hue => (Some(x * 360.0), None, None),
    }
}

impl Hsv {
    pub fn from_rgb(rgb: [u8; 3]) -> Self {
        let mut hsv = Self::default();
        hsv.set_rgb(rgb);
        hsv
    }

    pub fn set_rgb(&mut self, rgb: [u8; 3]) {
        let (h, s, v) = rgb_to_hsv(rgb);
        // Greys have no hue: keep the one the field shows.
        if s > 0.0 {
            self.h = h;
        }
        self.s = s;
        self.v = v;
    }

    pub fn rgb(&self) -> [u8; 3] {
        hsv_to_rgb(self.h, self.s, self.v)
    }

    fn follow(&mut self, part: Part, at: Point<Pixels>) {
        let b = if part == Part::Field { self.field.get() } else { self.hue.get() };
        let (w, h) = (f32::from(b.size.width).max(1.0), f32::from(b.size.height).max(1.0));
        let x = (f32::from(at.x) - f32::from(b.left())) / w;
        let y = (f32::from(at.y) - f32::from(b.top())) / h;
        let (hue, s, v) = value_at(part, x, y);
        self.h = hue.unwrap_or(self.h);
        self.s = s.unwrap_or(self.s);
        self.v = v.unwrap_or(self.v);
    }

    /// The saturation / value square, `height` tall. `get` finds the `Hsv` in
    /// the owner; `changed` runs after every change made by the mouse, with
    /// `true` once the drag ends (one undo step for a whole drag).
    pub fn field<V: 'static>(&self, id: &'static str, height: f32, cx: &mut Context<V>, get: fn(&mut V) -> &mut Hsv, changed: fn(&mut V, bool, &mut Context<V>)) -> AnyElement {
        let pure = rgb_u32(hsv_to_rgb(self.h, 1.0, 1.0));
        let marker = div()
            .absolute()
            .left(relative(self.s))
            .top(relative(1.0 - self.v))
            .ml(px(-7.0))
            .mt(px(-7.0))
            .size(px(14.0))
            .rounded_full()
            .border_2()
            .border_color(c(0xffffff))
            // A faint dark halo keeps the white ring visible on light colours.
            .shadow(vec![gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.6), offset: gpui::point(px(0.0), px(0.0)), blur_radius: px(2.0), spread_radius: px(0.0) }]);
        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(height))
            .rounded(theme::RADIUS_MD)
            .bg(linear_gradient(90.0, linear_color_stop(c(0xffffff), 0.0), linear_color_stop(c(pure), 1.0)))
            .cursor(CursorStyle::Crosshair)
            .child(div().absolute().inset_0().rounded(theme::RADIUS_MD).bg(linear_gradient(180.0, linear_color_stop(ca(0x00000000), 0.0), linear_color_stop(ca(0x000000ff), 1.0))))
            .child(Self::tracker(&self.field, Part::Field, self.drag, cx, get, changed))
            .child(marker)
            .on_mouse_down(MouseButton::Left, Self::press(Part::Field, cx, get, changed))
            .into_any_element()
    }

    /// The hue strip.
    pub fn hue_strip<V: 'static>(&self, id: &'static str, cx: &mut Context<V>, get: fn(&mut V) -> &mut Hsv, changed: fn(&mut V, bool, &mut Context<V>)) -> AnyElement {
        // Six two-stop gradients make the rainbow (gpui gradients have two stops).
        let mut strip = div().absolute().inset_0().flex().flex_row().rounded_full().overflow_hidden();
        for i in 0..6 {
            let from = rgb_u32(hsv_to_rgb(i as f32 * 60.0, 1.0, 1.0));
            let to = rgb_u32(hsv_to_rgb((i + 1) as f32 * 60.0, 1.0, 1.0));
            // The strip's own rounding does not clip its children: round the end pieces.
            let piece = div().flex_1().h_full().bg(linear_gradient(90.0, linear_color_stop(c(from), 0.0), linear_color_stop(c(to), 1.0)));
            strip = strip.child(piece.when(i == 0, |p| p.rounded_l_full()).when(i == 5, |p| p.rounded_r_full()));
        }
        let knob = div()
            .absolute()
            .left(relative(self.h / 360.0))
            .top(px(-3.0))
            .ml(px(-5.0))
            .w(px(10.0))
            .h(px(20.0))
            .rounded_full()
            .border_2()
            .border_color(c(0xffffff))
            .bg(c(rgb_u32(hsv_to_rgb(self.h, 1.0, 1.0))));
        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(14.0))
            .cursor(CursorStyle::PointingHand)
            .child(strip)
            .child(Self::tracker(&self.hue, Part::Hue, self.drag, cx, get, changed))
            .child(knob)
            .on_mouse_down(MouseButton::Left, Self::press(Part::Hue, cx, get, changed))
            .into_any_element()
    }

    fn press<V: 'static>(part: Part, cx: &mut Context<V>, get: fn(&mut V) -> &mut Hsv, changed: fn(&mut V, bool, &mut Context<V>)) -> impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static {
        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            let hsv = get(this);
            hsv.drag = Some(part);
            hsv.follow(part, e.position);
            changed(this, false, cx);
            cx.stop_propagation();
            cx.notify();
        })
    }

    /// Measures the part (to turn positions into values) and, while it is
    /// dragged, follows the mouse anywhere in the window.
    fn tracker<V: 'static>(cell: &Rc<Cell<Bounds<Pixels>>>, part: Part, drag: Option<Part>, cx: &mut Context<V>, get: fn(&mut V) -> &mut Hsv, changed: fn(&mut V, bool, &mut Context<V>)) -> AnyElement {
        let cell = cell.clone();
        let view = cx.entity().downgrade();
        let dragging = drag == Some(part);
        canvas(
            move |bounds, _, _| cell.set(bounds),
            move |_, _, window, _| {
                if !dragging {
                    return;
                }
                let moved = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let _ = moved.update(cx, |this, cx| {
                        let hsv = get(this);
                        if e.pressed_button == Some(MouseButton::Left) {
                            hsv.follow(part, e.position);
                            changed(this, false, cx);
                        } else if hsv.drag.take().is_some() {
                            // The release happened outside the window.
                            changed(this, true, cx);
                        }
                        cx.notify();
                    });
                });
                let released = view.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                        let _ = released.update(cx, |this, cx| {
                            if get(this).drag.take().is_some() {
                                changed(this, true, cx);
                            }
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

