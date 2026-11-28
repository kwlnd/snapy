//! Small stateless controls of the design system.

use std::time::Duration;

use gpui::{Animation, AnimationExt, App, ClickEvent, CursorStyle, Div, ElementId, FontWeight, IntoElement, SharedString, Stateful, Window, div, ease_out_quint, prelude::*, px};

use super::theme::{self, c, ca};

pub fn semibold(el: Div) -> Div {
    el.font_weight(FontWeight::SEMIBOLD)
}

/// Primary (filled white) or secondary (1px line) button; the caller adds `on_click`.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, enabled: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(32.0))
        .px(theme::SPACE_3)
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_size(theme::BODY)
        .child(label.into());
    let base = if primary {
        base.bg(c(theme::FILL)).text_color(c(theme::ON_FILL)).font_weight(FontWeight::MEDIUM)
    } else {
        base.border_1().border_color(c(theme::LINE_STRONG)).text_color(c(theme::INK))
    };
    if !enabled {
        return base.opacity(0.4);
    }
    base.cursor(CursorStyle::PointingHand).hover(move |s| if primary { s.bg(c(theme::FILL_HOVER)) } else { s.bg(ca(theme::HOVER)) })
}

/// How long chrome takes to appear or move.
pub const QUICK: Duration = Duration::from_millis(160);

/// Fades `el` in while it rises a few pixels into place: menus, tooltips,
/// toasts. Plays once each time an element with this `id` appears.
pub fn pop_in(id: impl Into<ElementId>, el: Div) -> impl IntoElement {
    el.relative().with_animation(id, Animation::new(QUICK).with_easing(ease_out_quint()), |el, d| el.opacity(d).top(px(6.0 * (1.0 - d))))
}

/// Fades `el` in: pictures that finish loading.
pub fn fade_in(id: impl Into<ElementId>, el: Div) -> impl IntoElement {
    el.with_animation(id, Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()), |el, d| el.opacity(d))
}

/// A 36x20 switch whose knob slides over; the caller adds `on_click`.
pub fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    let id: ElementId = id.into();
    // A new id when it flips, so the slide plays once per flip.
    let slide = ElementId::Name(format!("{id}-knob-{on}").into());
    let (from, to) = if on { (2.0, 18.0) } else { (18.0, 2.0) };
    let knob = div()
        .absolute()
        .top(px(2.0))
        .size(px(14.0))
        .rounded_full()
        .bg(c(if on { theme::ON_FILL } else { theme::INK_MUTED }))
        .with_animation(slide, Animation::new(QUICK).with_easing(ease_out_quint()), move |el, d| el.left(px(from + (to - from) * d)));
    div()
        .id(id)
        .relative()
        .w(px(36.0))
        .h(px(20.0))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(c(if on { theme::FILL } else { theme::LINE_STRONG }))
        .bg(c(if on { theme::FILL } else { theme::SURFACE_2 }))
        .cursor(CursorStyle::PointingHand)
        .hover(|s| s.border_color(ca(0xffffff40)))
        .child(knob)
}

/// Round chips; `on_select(index)` fires on a click.
pub fn segmented(id: &'static str, labels: &[&str], selected: usize, on_select: impl Fn(usize, &mut Window, &mut App) + Clone + 'static) -> Div {
    let mut row = div().flex().flex_row().flex_none().gap(theme::SPACE_1).p(px(3.0)).rounded_full().bg(c(theme::SURFACE_2));
    for (i, label) in labels.iter().enumerate() {
        let on = i == selected;
        let handler = on_select.clone();
        row = row.child(
            div()
                .id((id, i))
                .h(px(26.0))
                .px(theme::SPACE_3)
                .flex()
                .items_center()
                .rounded_full()
                .text_size(theme::FOOTNOTE)
                .cursor(CursorStyle::PointingHand)
                .when(on, |s| s.bg(c(theme::FILL)).text_color(c(theme::ON_FILL)).font_weight(FontWeight::MEDIUM))
                .when(!on, |s| s.text_color(c(theme::INK_MUTED)).hover(|s| s.bg(ca(theme::HOVER))))
                .child(label.to_string())
                .on_click(move |_: &ClickEvent, window, cx| handler(i, window, cx)),
        );
    }
    row
}

/// A card with a semibold title.
pub fn section(title: &str) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(theme::SPACE_2)
        .px(theme::SPACE_4)
        .py(theme::SPACE_3)
        .rounded(theme::RADIUS_LG)
        .bg(c(theme::SURFACE))
        .child(semibold(div().text_size(theme::BODY).text_color(c(theme::INK)).pb(theme::SPACE_1)).child(title.to_string()))
}

/// Width of the control column of settings rows: fits the widest chip row.
pub const CONTROL_W: gpui::Pixels = px(304.0);

/// A label on the left (wraps when narrow), the control in a fixed column on the right.
pub fn row(label: &str, control: impl IntoElement) -> Div {
    div()
        .w_full()
        .min_h(px(30.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(theme::SPACE_3)
        .child(div().flex_1().min_w_0().text_size(theme::BODY).text_color(c(theme::INK_MUTED)).child(label.to_string()))
        .child(div().w(CONTROL_W).flex_none().flex().flex_row().child(control))
}

pub fn hint(text: &str) -> Div {
    div().text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(text.to_string())
}

/// A context menu panel at `position` with a click-away backdrop; `on_dismiss`
/// runs when the backdrop is clicked.
pub fn popup_menu(position: gpui::Point<gpui::Pixels>, items: Vec<Stateful<Div>>, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let panel = div()
        .flex()
        .flex_col()
        .min_w(px(190.0))
        .p(px(6.0))
        .rounded(theme::RADIUS_LG)
        .bg(c(theme::SURFACE_2))
        .border_1()
        .border_color(c(theme::LINE_STRONG))
        .text_size(theme::BODY)
        // A press on the menu is not a press outside it: without this the
        // backdrop closes the menu before the item's click arrives.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(items);
    gpui::deferred(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| on_dismiss(window, cx))
            .child(gpui::anchored().position(position).snap_to_window_with_margin(px(8.0)).child(pop_in("popup-menu", panel))),
    )
    .with_priority(10)
}

/// One row of a `popup_menu`, an icon before the label; the caller adds `on_click`.
pub fn menu_item(id: impl Into<ElementId>, glyph: crate::editor::icons::Icon, label: &str, danger: bool) -> Stateful<Div> {
    let ink = if danger { theme::DANGER } else { theme::INK };
    div()
        .id(id)
        .h(px(32.0))
        .px(theme::SPACE_3)
        .flex()
        .items_center()
        .gap(px(10.0))
        .rounded(theme::RADIUS_MD)
        .text_color(c(ink))
        .cursor(CursorStyle::PointingHand)
        .hover(|s| s.bg(ca(theme::HOVER)))
        .child(super::icons::icon(glyph, px(16.0), if danger { theme::DANGER } else { theme::INK_MUTED }))
        .child(label.to_string())
}

/// A text tooltip view.
pub struct TipView(pub SharedString);

impl gpui::Render for TipView {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        pop_in(
            "tooltip",
            div()
                .px(theme::SPACE_3)
                .py(px(6.0))
                .rounded(theme::RADIUS_MD)
                .bg(c(theme::SURFACE_2))
                .border_1()
                .border_color(c(theme::LINE_STRONG))
                .text_size(theme::FOOTNOTE)
                .text_color(c(theme::INK))
                .font_family(theme::FONT)
                .child(self.0.clone()),
        )
    }
}

/// `.tooltip(tip(text))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| TipView(text.clone())).into()
}

/// Any panel at `position` with a click-away backdrop.
pub fn popup_panel(position: gpui::Point<gpui::Pixels>, panel: Div, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    gpui::deferred(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| on_dismiss(window, cx))
            .child(gpui::anchored().position(position).snap_to_window_with_margin(px(8.0)).child(pop_in(
                "popup-panel",
                panel
                    .rounded(theme::RADIUS_LG)
                    .bg(c(theme::SURFACE_2))
                    .border_1()
                    .border_color(c(theme::LINE_STRONG))
                    .text_size(theme::BODY)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            ))),
    )
    .with_priority(10)
}

/// A floating glass capsule (chrome over content).
pub fn glass() -> Div {
    glass_look().occlude()
}

/// The glass look without blocking the mouse: for a drag ghost, which sits
/// under the cursor and would otherwise hide every drop target.
pub fn glass_look() -> Div {
    div()
        .rounded(theme::RADIUS_XL)
        .bg(ca(theme::BAR))
        .border_1()
        .border_color(ca(theme::GLASS_RIM))
        .shadow(vec![gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.5), offset: gpui::point(px(0.0), px(6.0)), blur_radius: px(20.0), spread_radius: px(0.0) }])
}

/// A 36 px round chip button: a tool or an option; selected is the filled chip.
pub fn chip(id: impl Into<ElementId>, selected: bool, enabled: bool) -> Stateful<Div> {
    let base = div().id(id).size(px(36.0)).flex_none().flex().items_center().justify_center().rounded_full();
    let base = if selected { base.bg(c(theme::FILL)) } else { base };
    if !enabled {
        return base.opacity(0.35);
    }
    base.cursor(CursorStyle::PointingHand).when(!selected, |s| s.hover(|s| s.bg(ca(theme::HOVER))))
}
