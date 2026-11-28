//! The annotation editor window: canvas, floating tool chrome, popups.

use std::sync::Arc;
use std::time::Duration;

use emath::{Pos2, Rect, Vec2, pos2, vec2};
use gpui::{
    Bounds, ClickEvent, ContentMask, Context, Corners, CursorStyle, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Render, RenderImage, ScrollDelta, ScrollWheelEvent, Subscription, Window, canvas, div, fill, point, prelude::*, px, quad, size, uniform_list,
};

use crate::editor::document::{FillMode, Kind, Look, PALETTE, Tool, TextStyle};
use crate::editor::icons::Icon;
use crate::editor::layers::{Drop, Row, kind_icon};
use crate::editor::panels::{self, ANCHORS, Layout};
use crate::editor::{self, CursorKind, Drag, Editor, Mods, PointerButton, text};
use crate::lang::t;
use crate::ui::icons::icon;
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::theme::{self, c, ca};
use crate::ui::widgets::{button, chip, glass, glass_look, popup_panel, segmented, tip};
use crate::{chrome, platform};

const EDGE: f32 = 12.0;
const CHROME_LEFT: f32 = EDGE + 48.0 + 12.0;

enum Menu {
    More(Point<Pixels>),
    Presets(Point<Pixels>),
    Color(Point<Pixels>),
    Row(Point<Pixels>, Row),
}

/// What the editor window tells the app.
pub enum EditorOut {
    Presets(Vec<crate::editor::document::StylePreset>),
    /// A draw-mode window closed; `live` is the live/still choice to remember.
    DrawClosed { live: Option<bool> },
    /// Pin this picture on top of everything.
    Pin(std::sync::Arc<image::RgbaImage>),
    /// The panels were arranged (None: back to the default places); the app
    /// keeps it in the config for every board.
    Layout(Option<panels::Layout>),
}

impl gpui::EventEmitter<EditorOut> for EditorView {}

pub struct EditorView {
    pub editor: Editor,
    focus: FocusHandle,
    /// Canvas bounds of the last frame, in window points.
    area: Rect,
    ppp: f32,
    mouse: Pos2,
    /// The editor's picture as [`CANVAS_TILE`] tiles on the image's pixel grid.
    canvas_tiles: std::collections::HashMap<(i32, i32), Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    crop_label: Option<(Rect, String)>,
    menu: Option<Menu>,
    hex: Entity<TextInput>,
    /// The custom colour popup's saturation / value field and hue strip.
    hsv: crate::ui::hsv::Hsv,
    /// Dragging the font size: where the drag started (x) and the size then.
    px_drag: Option<(f32, u16)>,
    /// The font size is being typed in `px_input`.
    px_editing: bool,
    px_input: Entity<TextInput>,
    preset_name: Entity<TextInput>,
    font_query: Entity<TextInput>,
    layout: Layout,
    /// The layout as the app last kept it (see `persist_layout`).
    kept_layout: Layout,
    panel_drag: Option<(usize, Pos2)>,
    /// Board panels move only while this is on (the pencil button by the zoom).
    arranging: bool,
    /// This view's window: the draw toolbars, in a window of their own, close it through this.
    own_window: gpui::AnyWindowHandle,
    renaming: Option<(Row, Entity<TextInput>)>,
    /// The "save the board?" question is open.
    asking: bool,
    /// A board in reference mode (PureRef-like): on top of every window, no
    /// background, grid or panels, only the pictures and a small pill.
    reference: Option<Reference>,
    /// Wakes the job poller when something starts that it must follow.
    wake: async_channel::Sender<()>,
    _subscriptions: Vec<Subscription>,
}

/// Reference mode of a board.
#[derive(Clone, Copy)]
struct Reference {
    /// How see-through the pictures are (0.1..=1).
    opacity: f32,
    /// Clicks fall through the window; only the app turns it off.
    through: bool,
}

/// Everything the canvas paints, computed before painting.
#[derive(Default)]
struct Plan {
    background: Option<u32>,
    /// A see-through shade over the whole window (0xRRGGBBAA), under the
    /// pictures: the draw-mode dim over the live screen.
    shade: Option<u32>,
    /// Painted under the pictures (the board grid).
    under: Vec<(Rect, u32)>,
    fills: Vec<(Rect, u32)>,
    /// Picture tiles (board or editor) and the area they are clipped to.
    tiles: Vec<(Arc<RenderImage>, Rect)>,
    tiles_clip: Option<Rect>,
    /// The tiles are enlarged (an image pixel covers more than one device
    /// pixel): sample the nearest pixel so they stay crisp, not blurred.
    tiles_nearest: bool,
    border: Option<Rect>,
    dots: Vec<(Pos2, bool)>,
    caret: Option<(Pos2, Pos2)>,
}

/// The font size after dragging its label `dx` points from where the drag
/// started at `start` px: a step per 4 points, per 16 with Shift (fine).
fn dragged_px(start: u16, dx: f32, fine: bool) -> u16 {
    let per_step = if fine { 16.0 } else { 4.0 };
    (start as i32 + (dx / per_step).round() as i32).clamp(1, 1000) as u16
}

/// A picture shown at `device_per_pixel` device pixels per image pixel is
/// enlarged (and drawn with crisp, nearest pixels) above 100%.
fn enlarged(device_per_pixel: f32) -> bool {
    device_per_pixel > 1.01
}

fn bounds_of(r: Rect) -> Bounds<Pixels> {
    Bounds::new(point(px(r.min.x), px(r.min.y)), size(px(r.width()), px(r.height())))
}

fn rect_of(b: Bounds<Pixels>) -> Rect {
    Rect::from_min_size(pos2(f32::from(b.origin.x), f32::from(b.origin.y)), vec2(f32::from(b.size.width), f32::from(b.size.height)))
}

/// A toast: rises in when a new message comes (each text plays it once).
fn toast_pill(text: String) -> impl IntoElement {
    let id = ("toast", { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); text.hash(&mut h); h.finish() as usize });
    crate::ui::widgets::pop_in(id, glass().px(theme::SPACE_4).py(px(9.0)).text_size(theme::BODY).child(text))
}

/// Side of an editor picture tile in image pixels.
const CANVAS_TILE: u32 = 256;

fn bgra(pixmap: &tiny_skia::Pixmap) -> Option<Arc<RenderImage>> {
    let mut data = pixmap.data().to_vec();
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let image = image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), data)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

/// Dashes along the four edges of `r` as thin rects.
fn dashed(r: Rect, color: u32, dash: f32, gap: f32, out: &mut Vec<(Rect, u32)>) {
    let thickness = 1.0;
    let mut x = r.min.x;
    while x < r.max.x {
        let w = dash.min(r.max.x - x);
        out.push((Rect::from_min_size(pos2(x, r.min.y), vec2(w, thickness)), color));
        out.push((Rect::from_min_size(pos2(x, r.max.y - thickness), vec2(w, thickness)), color));
        x += dash + gap;
    }
    let mut y = r.min.y;
    while y < r.max.y {
        let h = dash.min(r.max.y - y);
        out.push((Rect::from_min_size(pos2(r.min.x, y), vec2(thickness, h)), color));
        out.push((Rect::from_min_size(pos2(r.max.x - thickness, y), vec2(thickness, h)), color));
        y += dash + gap;
    }
}

fn rgb_of(c: [u8; 4]) -> u32 {
    ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32
}

impl EditorView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, mut editor: Editor) -> Self {
        editor.owner = platform::raw_hwnd(window);
        let focus = cx.focus_handle();
        window.focus(&focus);
        if !platform::offscreen_tests() {
            platform::force_foreground(window);
        }
        let mut subscriptions = Vec::new();

        let hex = cx.new(|cx| TextInput::new(cx, "", "#rrggbb"));
        subscriptions.push(cx.subscribe(&hex, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = input.read(cx).text().trim().trim_start_matches('#').to_string();
                if text.len() == 6 && let Ok(v) = u32::from_str_radix(&text, 16) {
                    this.editor.apply_color([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]);
                    this.hsv.set_rgb([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
                    cx.notify();
                }
            }
        }));
        let preset_name = cx.new(|cx| TextInput::new(cx, "", t("Название стиля", "Style name")));
        subscriptions.push(cx.subscribe(&preset_name, |this, input, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                this.editor.preset_name = input.read(cx).text().to_string();
                cx.notify();
            }
            InputEvent::Enter => this.save_preset(cx),
        }));
        let px_input = cx.new(|cx| TextInput::new(cx, "", "px"));
        subscriptions.push(cx.subscribe(&px_input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Enter) {
                this.finish_px_typing(cx);
            }
        }));
        let font_query = cx.new(|cx| TextInput::new(cx, "", t("Поиск", "Search")));
        subscriptions.push(cx.subscribe(&font_query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }));

        // Closing the window never loses annotations; draw mode also reports
        // its live / frozen choice (Alt+F4 lands here, not in `close_window`).
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let ask = view.update(cx, |this, cx| this.ask_before_closing(window, cx)).unwrap_or(false);
            if ask {
                return false;
            }
            let _ = view.update(cx, |this, cx| {
                this.persist_layout(cx);
                if this.editor.screen.is_some() {
                    cx.emit(EditorOut::DrawClosed { live: this.editor.screen_live() });
                }
                this.editor.on_close();
                this.release_pictures(window);
            });
            true
        });

        // Poll background jobs and animate the caret / toast while something is
        // going on; an idle window sleeps until `render` sees new work.
        let (wake, woken) = async_channel::bounded::<()>(1);
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(busy) = this.update(cx, |this, _| this.editor.busy()) else { break };
                if busy {
                    cx.background_executor().timer(Duration::from_millis(120)).await;
                } else if woken.recv().await.is_err() {
                    break;
                }
                let alive = this
                    .update(cx, |this, cx| {
                        if this.editor.busy() {
                            this.editor.poll_jobs();
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        Self {
            editor,
            focus,
            area: Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0)),
            ppp: window.scale_factor(),
            mouse: Pos2::ZERO,
            canvas_tiles: Default::default(),
            stale: Vec::new(),
            crop_label: None,
            menu: None,
            hex,
            hsv: Default::default(),
            px_drag: None,
            px_editing: false,
            px_input,
            preset_name,
            font_query,
            layout: panels::load(),
            kept_layout: panels::load(),
            panel_drag: None,
            arranging: false,
            own_window: window.window_handle(),
            asking: false,
            reference: None,
            renaming: None,
            wake,
            _subscriptions: subscriptions,
        }
    }

    fn save_preset(&mut self, cx: &mut Context<Self>) {
        self.editor.do_save_preset();
        self.preset_name.update(cx, |i, cx| i.set_text("", cx));
        self.flush_presets(cx);
        cx.notify();
    }

    /// Saved styles changed: the app stores them.
    fn flush_presets(&mut self, cx: &mut Context<Self>) {
        if let Some(presets) = self.editor.take_presets() {
            cx.emit(EditorOut::Presets(presets));
        }
    }

    fn typing(&self, window: &Window, cx: &Context<Self>) -> bool {
        [&self.hex, &self.preset_name, &self.font_query, &self.px_input].iter().any(|i| i.read(cx).is_focused(window))
    }

    /// Applies a typed font size and shows the label again.
    fn finish_px_typing(&mut self, cx: &mut Context<Self>) {
        if !self.px_editing {
            return;
        }
        self.px_editing = false;
        if let Ok(px) = self.px_input.read(cx).text().trim().trim_end_matches("px").trim().parse::<u16>() {
            self.editor.apply_font_px(px.clamp(1, 1000));
        }
        cx.notify();
    }

    fn mods(m: gpui::Modifiers) -> Mods {
        Mods { ctrl: m.control, shift: m.shift, alt: m.alt }
    }

    // ------------------------------------------------------------------ input

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            return;
        }
        let key = crate::ui::keys::latin(event.keystroke.key.as_str());
        // Ctrl+T: a board's reference mode.
        if self.editor.doc.board && key == "t" && event.keystroke.modifiers.control && !event.keystroke.modifiers.shift {
            let on = self.reference.is_none();
            self.set_reference(on, window, cx);
            return;
        }
        self.editor.key_down(key, event.keystroke.key_char.as_deref(), Self::mods(event.keystroke.modifiers));
        self.after_input(window, cx);
    }

    fn on_key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.editor.key_up(crate::ui::keys::latin(event.keystroke.key.as_str()));
    }

    fn after_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.close_requested {
            self.editor.close_requested = false;
            self.close_window(window, cx);
            return;
        }
        cx.notify();
    }

    /// Closes this view's window from a click in another window (the draw toolbars):
    /// `close_requested` alone is only seen after input in this window.
    fn close_soon(&mut self, cx: &mut Context<Self>) {
        let (me, own) = (cx.entity(), self.own_window);
        cx.defer(move |cx| {
            let _ = own.update(cx, |_, window, cx| me.update(cx, |view, cx| view.close_window(window, cx)));
        });
    }

    /// A board that was never saved asks first; true when the window must stay
    /// open for now (the answer closes it, or saves and then closes it).
    fn ask_before_closing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.editor.unsaved_board() {
            return false;
        }
        if self.asking {
            return true;
        }
        self.asking = true;
        let answers = [t("Сохранить…", "Save…"), t("Не сохранять", "Don't save"), t("Отмена", "Cancel")];
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            t("Сохранить доску?", "Save the board?"),
            Some(t("Она ещё ни разу не сохранялась и пропадёт.", "It was never saved and will be lost.")),
            &answers,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.ok();
            this.update_in(cx, |this, window, cx| {
                this.asking = false;
                match choice {
                    Some(0) => {
                        this.editor.close_after_save = true;
                        this.editor.do_save_as();
                        let _ = this.wake.try_send(());
                    }
                    Some(1) => {
                        this.editor.discard = true;
                        this.close_window(window, cx);
                    }
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        true
    }

    /// Whether this board is in reference mode.
    pub fn reference(&self) -> bool {
        self.reference.is_some()
    }

    /// Reference mode on or off (boards only): on top of every window, a
    /// see-through background, no grid or panels.
    pub fn set_reference(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.doc.board || on == self.reference.is_some() {
            return;
        }
        if on {
            self.reference = Some(Reference { opacity: 1.0, through: false });
            platform::set_topmost(window);
            window.set_background_appearance(gpui::WindowBackgroundAppearance::Transparent);
        } else {
            self.set_click_through(false, window, cx);
            self.reference = None;
            platform::set_not_topmost(window);
            window.set_background_appearance(gpui::WindowBackgroundAppearance::Opaque);
        }
        self.menu = None;
        cx.notify();
    }

    /// Clicks fall through a reference board to the windows under it, or reach it again.
    pub fn set_click_through(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reference) = &mut self.reference else { return };
        if reference.through == on {
            return;
        }
        reference.through = on;
        platform::set_click_through(platform::raw_hwnd(window), on);
        cx.notify();
    }

    fn step_reference_opacity(&mut self, up: bool, cx: &mut Context<Self>) {
        if let Some(reference) = &mut self.reference {
            reference.opacity = crate::views::pin::next_opacity(reference.opacity, up);
            cx.notify();
        }
    }

    /// The only chrome of a reference board: drag grip, opacity, click-through, leave.
    fn reference_pill(&self, reference: Reference, cx: &mut Context<Self>) -> impl IntoElement {
        let mut dots = div().flex().flex_wrap().gap(px(3.0)).w(px(11.0)).justify_center();
        for _ in 0..6 {
            dots = dots.child(div().size(px(3.0)).rounded_full().bg(c(theme::INK_SUBTLE)));
        }
        let less = chip("ref-less", false, true).size(px(30.0)).child("−").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step_reference_opacity(false, cx)));
        let more = chip("ref-more", false, true).size(px(30.0)).child("+").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.step_reference_opacity(true, cx)));
        glass()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(4.0))
            .child(
                div()
                    .id("ref-grip")
                    .w(px(22.0))
                    .h(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        platform::start_window_drag(this.editor.owner);
                    }))
                    .child(dots),
            )
            .child(less)
            .child(div().w(px(40.0)).text_center().text_size(theme::CAPTION).text_color(c(theme::INK_MUTED)).child(format!("{}%", (reference.opacity * 100.0).round() as u32)))
            .child(more)
            .child(
                chip("ref-through", false, true)
                    .size(px(30.0))
                    .tooltip(tip(t("Сквозь клики (вернуть — хоткеем или из трея)", "Click-through (undo with the hotkey or from the tray)")))
                    .child(icon(Icon::EyeOff, px(16.0), theme::INK))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.set_click_through(true, window, cx))),
            )
            .child(
                chip("ref-leave", false, true)
                    .size(px(30.0))
                    .tooltip(tip(t("Выйти из режима референсов · Ctrl+T", "Leave reference mode · Ctrl+T")))
                    .child(icon(Icon::Close, px(16.0), theme::INK))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.set_reference(false, window, cx))),
            )
    }

    /// Saves what must be saved and closes the window.
    pub fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask_before_closing(window, cx) {
            return;
        }
        self.persist_layout(cx);
        if self.editor.screen.is_some() {
            cx.emit(EditorOut::DrawClosed { live: self.editor.screen_live() });
        }
        self.editor.on_close();
        window.remove_window();
    }

    /// Hands the panel layout to the app when it changed since it was last kept.
    fn persist_layout(&mut self, cx: &mut Context<Self>) {
        if self.layout != self.kept_layout {
            self.kept_layout = self.layout;
            cx.emit(EditorOut::Layout(Some(self.layout)));
        }
    }

    fn local(&self, p: Point<Pixels>) -> Pos2 {
        pos2(f32::from(p.x), f32::from(p.y))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.menu = None;
        self.commit_rename(cx);
        let button = match event.button {
            MouseButton::Left => PointerButton::Primary,
            MouseButton::Middle => PointerButton::Middle,
            _ => return,
        };
        let pos = self.local(event.position);
        if !self.area.contains(pos) {
            return;
        }
        self.mouse = pos;
        self.editor.pointer_down(pos, self.area, self.ppp, button, Self::mods(event.modifiers));
        if event.click_count == 2 && button == PointerButton::Primary {
            self.editor.double_click(pos, self.area, self.ppp);
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let pos = self.local(event.position);
        if let Some((i, last)) = &mut self.panel_drag {
            let d = pos - *last;
            *last = pos;
            self.layout.panels[*i].offset += d;
            cx.notify();
            return;
        }
        self.mouse = pos;
        let dragging = !matches!(self.editor.drag, Drag::None);
        if dragging {
            self.editor.pointer_move(pos, self.area, self.ppp, Self::mods(event.modifiers));
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((i, _)) = self.panel_drag.take() {
            // Dropped near an anchor the panel sticks to it; elsewhere it stays where it is.
            let pointer = self.local(event.position);
            let (anchor, distance) = panels::nearest(pointer, self.area);
            if distance < panels::SNAP {
                self.layout.panels[i] = panels::Placement { anchor, offset: Vec2::ZERO };
            }
            panels::save(self.layout);
            cx.notify();
            return;
        }
        self.editor.pointer_up();
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let pos = self.local(event.position);
        if !self.area.contains(pos) {
            return;
        }
        let delta = match event.delta {
            ScrollDelta::Pixels(p) => vec2(f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => vec2(l.x * 48.0, l.y * 48.0),
        };
        self.editor.scroll(pos, delta, event.modifiers.control, self.area, self.ppp);
        cx.notify();
    }

    // ------------------------------------------------------------------ painting plan

    fn plan(&mut self, bounds: Bounds<Pixels>, ppp: f32) -> Plan {
        let area = rect_of(bounds);
        self.area = area;
        self.ppp = ppp;
        let map = self.editor.current_mapping(area, ppp);
        let mut plan = Plan::default();
        self.crop_label = None;

        if self.editor.doc.board && self.reference.is_some() {
            // Reference mode: the pictures float over the desktop.
            self.board_picture(&mut plan, &map, area, ppp);
        } else if self.editor.doc.board {
            let bg = crate::editor::render::BOARD_BG;
            plan.background = Some(rgb_of(bg));
            // Graph paper: thin lines, every fourth one a little brighter; the step doubles when zoomed out.
            let mut grid = crate::editor::BOARD_GRID;
            while grid * map.scale < 14.0 {
                grid *= 2.0;
            }
            let first = map.to_image(area.min);
            let (i0, j0) = ((first.x / grid).floor() as i64, (first.y / grid).floor() as i64);
            let (minor, major) = (0xffffff07u32, 0xffffff0eu32);
            let hair = 1.0 / ppp;
            let mut i = i0;
            loop {
                let x = (map.to_screen(pos2(i as f32 * grid, 0.0)).x * ppp).round() / ppp;
                if x > area.max.x {
                    break;
                }
                plan.under.push((Rect::from_min_size(pos2(x, area.min.y), vec2(hair, area.height())), if i % 4 == 0 { major } else { minor }));
                i += 1;
            }
            let mut j = j0;
            loop {
                let y = (map.to_screen(pos2(0.0, j as f32 * grid)).y * ppp).round() / ppp;
                if y > area.max.y {
                    break;
                }
                plan.under.push((Rect::from_min_size(pos2(area.min.x, y), vec2(area.width(), hair)), if j % 4 == 0 { major } else { minor }));
                j += 1;
            }
            self.board_picture(&mut plan, &map, area, ppp);
        } else {
            plan.background = if self.editor.screen.is_some() { None } else { Some(theme::BG) };
            plan.shade = self.editor.canvas.dim_for_view(&self.editor.doc).map(u32::from);
            if let Some((region, patch)) = self.editor.canvas.sync(&self.editor.doc) {
                let size = self.editor.canvas.size();
                self.patch_canvas(region, &patch, (size.x as i32, size.y as i32));
            }
            let shown = if self.editor.tool == Tool::Crop { self.editor.doc.bounds() } else { self.editor.doc.visible() };
            let image_rect = map.rect(shown.to_rect());
            let t = CANVAS_TILE as f32;
            for (&(i, j), image) in &self.canvas_tiles {
                let size = image.size(0);
                let (w, h) = (i32::from(size.width) as f32, i32::from(size.height) as f32);
                let rect = map.rect(Rect::from_min_size(pos2(i as f32 * t, j as f32 * t), vec2(w, h)));
                plan.tiles.push((image.clone(), rect));
            }
            plan.tiles_clip = Some(image_rect);
            plan.tiles_nearest = enlarged(map.scale * ppp);
            if self.editor.screen.is_none() {
                plan.border = Some(image_rect.expand(1.0));
            }
            if self.editor.tool == Tool::Crop {
                self.crop_plan(&mut plan, &map, image_rect);
            }
        }
        self.selection_plan(&mut plan, &map);
        plan
    }

    /// Frees the window's picture textures; gpui keeps an image in its atlas
    /// until it is dropped by hand.
    fn release_pictures(&mut self, window: &mut Window) {
        let tiles: Vec<_> = self.editor.board.as_mut().map(|b| b.tiles.drain().filter_map(|(_, t)| t).collect()).unwrap_or_default();
        let canvas: Vec<_> = self.canvas_tiles.drain().map(|(_, t)| t).collect();
        for image in self.stale.drain(..).chain(tiles).chain(canvas) {
            let _ = window.drop_image(image);
        }
    }

    /// Writes a patch of the editor's picture into the tiles it covers: a
    /// stroke re-uploads a tile or two, not the whole picture.
    fn patch_canvas(&mut self, region: crate::geom::IRect, patch: &tiny_skia::Pixmap, (width, height): (i32, i32)) {
        let t = CANVAS_TILE as i32;
        if region == crate::geom::IRect::new(0, 0, width, height) {
            self.stale.extend(self.canvas_tiles.drain().map(|(_, tile)| tile));
        }
        if region.x1 <= region.x0 || region.y1 <= region.y0 {
            return;
        }
        let src = patch.data();
        let src_w = patch.width() as usize;
        for j in region.y0 / t..=(region.y1 - 1) / t {
            for i in region.x0 / t..=(region.x1 - 1) / t {
                let tile = crate::geom::IRect::new(i * t, j * t, ((i + 1) * t).min(width), ((j + 1) * t).min(height));
                let hit = tile.intersect(&region);
                let (tw, th) = (tile.width() as usize, tile.height() as usize);
                let old = self.canvas_tiles.remove(&(i, j));
                let mut bytes = match (&old, hit == tile) {
                    (Some(old), false) => old.as_bytes(0).map(<[u8]>::to_vec).unwrap_or_else(|| vec![0; tw * th * 4]),
                    _ => vec![0; tw * th * 4],
                };
                for y in hit.y0..hit.y1 {
                    let from = ((y - region.y0) as usize * src_w + (hit.x0 - region.x0) as usize) * 4;
                    let to = ((y - tile.y0) as usize * tw + (hit.x0 - tile.x0) as usize) * 4;
                    let n = hit.width() as usize * 4;
                    for (d, s) in bytes[to..to + n].chunks_exact_mut(4).zip(src[from..from + n].chunks_exact(4)) {
                        // gpui wants BGRA.
                        d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
                    }
                }
                self.stale.extend(old);
                // A clear tile shows nothing: no image, no GPU upload (live
                // draw mode is all clear until something is drawn).
                if bytes.iter().all(|&b| b == 0) {
                    continue;
                }
                if let Some(image) = image::RgbaImage::from_raw(tw as u32, th as u32, bytes) {
                    self.canvas_tiles.insert((i, j), Arc::new(RenderImage::new(vec![image::Frame::new(image)])));
                }
            }
        }
    }

    fn board_picture(&mut self, plan: &mut Plan, map: &editor::Mapping, area: Rect, ppp: f32) {
        use crate::editor::render::{BOARD_TILE, marker_grays, render_board_tile};
        use crate::geom::IRect;
        let ed = &mut self.editor;
        let Some(board) = &mut ed.board else { return };
        let doc = &ed.doc;
        let zoom = map.scale * ppp;
        let tile = BOARD_TILE as f32;

        // A new zoom renders every tile again.
        if board.zoom != Some(zoom) {
            self.stale.extend(board.tiles.drain().filter_map(|(_, t)| t));
            board.zoom = Some(zoom);
        }

        // An edit renders again only the tiles under what changed.
        let cur: Vec<(u64, u64, bool, IRect)> = doc.shapes.iter().map(|s| (s.id, s.fingerprint(), doc.shown(s), s.paint_bounds(doc.scale))).collect();
        if cur != board.seen {
            let mut dirty = Vec::new();
            let mut everything = false;
            let prev: std::collections::HashMap<u64, (usize, u64, bool, IRect)> = board.seen.iter().enumerate().map(|(i, &(id, f, shown, b))| (id, (i, f, shown, b))).collect();
            let mut last_rank = None;
            for &(id, f, shown, b) in &cur {
                match prev.get(&id) {
                    Some(&(rank, pf, pshown, pb)) => {
                        // Shapes changed places: what covers what is different.
                        everything |= last_rank.is_some_and(|last| rank < last);
                        last_rank = Some(rank);
                        if (pf, pshown, pb) != (f, shown, b) {
                            dirty.extend([(pshown, pb), (shown, b)].into_iter().filter(|(s, _)| *s).map(|(_, b)| b));
                        }
                    }
                    None if shown => dirty.push(b),
                    None => {}
                }
            }
            let ids: std::collections::HashSet<u64> = cur.iter().map(|c| c.0).collect();
            dirty.extend(board.seen.iter().filter(|(id, _, shown, _)| *shown && !ids.contains(id)).map(|c| c.3));
            board.images.retain(doc);
            let grays = marker_grays(doc, &mut board.images, &mut board.gray_cache);
            dirty.extend(cur.iter().filter(|c| grays.get(&c.0) != board.grays.get(&c.0) && grays.contains_key(&c.0)).map(|c| c.3));
            board.grays = grays;
            board.seen = cur;
            if everything {
                self.stale.extend(board.tiles.drain().filter_map(|(_, t)| t));
            } else {
                for r in dirty {
                    let (i0, j0) = ((r.x0 as f32 * zoom / tile).floor() as i32, (r.y0 as f32 * zoom / tile).floor() as i32);
                    let (i1, j1) = ((r.x1 as f32 * zoom / tile).floor() as i32, (r.y1 as f32 * zoom / tile).floor() as i32);
                    board.tiles.retain(|&(i, j), t| {
                        let hit = (i0..=i1).contains(&i) && (j0..=j1).contains(&j);
                        if hit && let Some(t) = t.take() {
                            self.stale.push(t);
                        }
                        !hit
                    });
                }
            }
        }

        // Tiles are fixed to the board in device pixels, the view slides over them.
        let origin = map.to_image(area.min);
        let (off_x, off_y) = ((origin.x * zoom).round(), (origin.y * zoom).round());
        let (w, h) = ((area.width() * ppp).round(), (area.height() * ppp).round());
        let (i0, j0) = ((off_x / tile).floor() as i32, (off_y / tile).floor() as i32);
        let (i1, j1) = (((off_x + w - 1.0) / tile).floor() as i32, ((off_y + h - 1.0) / tile).floor() as i32);
        board.tiles.retain(|&(i, j), t| {
            let near = (i0 - 1..=i1 + 1).contains(&i) && (j0 - 1..=j1 + 1).contains(&j);
            if !near && let Some(t) = t.take() {
                self.stale.push(t);
            }
            near
        });
        for j in j0..=j1 {
            for i in i0..=i1 {
                let image = board.tiles.entry((i, j)).or_insert_with(|| {
                    let min = pos2(i as f32 * tile / zoom, j as f32 * tile / zoom);
                    let rect = Rect::from_min_size(min, vec2(tile / zoom, tile / zoom));
                    if !board.seen.iter().any(|&(_, _, shown, b)| shown && b.to_rect().intersects(rect)) {
                        return None;
                    }
                    render_board_tile(doc, &mut board.images, min, zoom, BOARD_TILE, &board.grays).and_then(|p| bgra(&p))
                });
                if let Some(image) = image {
                    let at = pos2(area.min.x + (i as f32 * tile - off_x) / ppp, area.min.y + (j as f32 * tile - off_y) / ppp);
                    plan.tiles.push((image.clone(), Rect::from_min_size(at, vec2(tile / ppp, tile / ppp))));
                }
            }
        }
        plan.tiles_clip = Some(area);
    }

    fn crop_plan(&mut self, plan: &mut Plan, map: &editor::Mapping, image_rect: Rect) {
        let Some(crop) = self.editor.doc.crop else { return };
        let r = map.rect(crop.to_rect());
        let scrim = 0x00000099;
        for part in [
            Rect::from_min_max(image_rect.min, pos2(image_rect.max.x, r.min.y)),
            Rect::from_min_max(pos2(image_rect.min.x, r.max.y), image_rect.max),
            Rect::from_min_max(pos2(image_rect.min.x, r.min.y), pos2(r.min.x, r.max.y)),
            Rect::from_min_max(pos2(r.max.x, r.min.y), pos2(image_rect.max.x, r.max.y)),
        ] {
            plan.fills.push((part, scrim));
        }
        for (a, b) in [(r.left_top(), vec2(r.width(), 1.0)), (pos2(r.min.x, r.max.y - 1.0), vec2(r.width(), 1.0)), (r.left_top(), vec2(1.0, r.height())), (pos2(r.max.x - 1.0, r.min.y), vec2(1.0, r.height()))] {
            plan.fills.push((Rect::from_min_size(a, b), (theme::INK << 8) | 0xff));
        }
        for p in crate::editor::document::box_handles(r) {
            plan.dots.push((p, false));
        }
        self.crop_label = Some((r, format!("{} × {}", crop.width(), crop.height())));
    }

    fn selection_plan(&mut self, plan: &mut Plan, map: &editor::Mapping) {
        let ed = &self.editor;
        let scale = ed.doc.scale;
        let ink = (theme::INK << 8) | 0xd9;
        if !ed.group.is_empty() {
            // A group: a dashed frame around each member, no handles.
            for shape in ed.selection_ids().into_iter().filter_map(|id| ed.doc.get(id)) {
                let r = map.rect(shape.geometry_bounds(scale)).expand(4.0);
                dashed(r, ink, 4.0, 4.0, &mut plan.fills);
            }
            return;
        }
        let Some(shape) = ed.selected.and_then(|id| ed.doc.get(id)) else { return };
        if matches!(ed.drag, Drag::Create { .. }) && !matches!(shape.kind, Kind::Rect(_) | Kind::Ellipse(_) | Kind::Marker(_)) {
            return;
        }
        let handles = shape.handles(scale);
        let boxed = matches!(shape.kind, Kind::Rect(_) | Kind::Ellipse(_) | Kind::Marker(_) | Kind::Blur(_) | Kind::Pixelate(_) | Kind::Spotlight(_) | Kind::Text { .. });
        if handles.is_empty() || boxed {
            let r = map.rect(shape.geometry_bounds(scale)).expand(if boxed { 0.0 } else { 5.0 });
            dashed(r, ink, 4.0, 4.0, &mut plan.fills);
        }
        if !matches!(ed.drag, Drag::Create { .. }) {
            for (handle, p) in handles {
                plan.dots.push((map.to_screen(p), handle == crate::editor::document::Handle::Bend));
            }
        }
        if let (Some(edit), Kind::Text { pos, text }) = (&ed.editing, &shape.kind)
            && edit.id == shape.id
        {
            let em = shape.style.font_em(scale);
            let layout = text::layout(text, em, shape.style.fonts());
            let top = *pos + layout.carets.get(edit.caret).copied().unwrap_or_default().to_vec2();
            let blink = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()) / 500) % 2 == 0;
            if blink {
                plan.caret = Some((map.to_screen(top), map.to_screen(top + vec2(0.0, layout.line_height))));
            }
            if text.is_empty() {
                let r = map.rect(Rect::from_min_size(*pos, vec2(em * 4.0, layout.line_height))).expand(3.0);
                dashed(r, (theme::INK_SUBTLE << 8) | 0xff, 3.0, 3.0, &mut plan.fills);
            }
        }
    }

    // ------------------------------------------------------------------ chrome pieces

    fn separator_v() -> impl IntoElement {
        div().w(px(1.0)).h(px(20.0)).mx(px(8.0)).flex_none().bg(ca(theme::DIVIDER))
    }

    /// A divider across a vertical pill, centred under the 36 px chips.
    fn separator_h() -> impl IntoElement {
        div().h(px(1.0)).w(px(20.0)).my(px(4.0)).mx_auto().flex_none().bg(ca(theme::DIVIDER))
    }

    /// A chip with an icon; `act` runs on click.
    fn icon_chip(&self, id: impl Into<gpui::ElementId>, glyph: Icon, selected: bool, enabled: bool, tooltip: &str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> impl IntoElement {
        let color = if selected { theme::ON_FILL } else if enabled { theme::INK } else { theme::INK_MUTED };
        let el = chip(id, selected, enabled).child(icon(glyph, px(20.0), color)).tooltip(tip(tooltip.to_string()));
        if enabled {
            el.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                act(this, cx);
                cx.notify();
            }))
        } else {
            el
        }
    }

    /// Tool indices a divider goes before: select | drawing | effects | crop.
    fn tool_groups(&self) -> &'static [usize] {
        if self.editor.screen.is_some() { &[1, 9] } else { &[1, 9, 12] }
    }

    fn tool_palette(&self, cx: &mut Context<Self>) -> gpui::Div {
        let groups = self.tool_groups();
        let mut col = div().flex().flex_col().gap(px(2.0));
        for (i, &(tool, glyph, tooltip)) in self.editor.tool_list().iter().enumerate() {
            if groups.contains(&i) {
                col = col.child(Self::separator_h());
            }
            col = col.child(self.icon_chip(("tool", i), glyph, self.editor.tool == tool, true, t(tooltip.0, tooltip.1), cx, move |this, _| this.editor.select_tool(tool)));
        }
        col
    }

    fn look_palette(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut col = div().flex().flex_col().gap(px(2.0)).child(div().w(px(36.0)).h(px(18.0)).flex().items_center().justify_center().text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(t("Стиль", "Look")));
        for (look, glyph, tooltip) in [(Look::Sketch, Icon::Sketch, t("Стиль: от руки", "Look: hand-drawn")), (Look::Clean, Icon::Clean, t("Стиль: ровно и жирно", "Look: clean and bold"))] {
            col = col.child(self.icon_chip(("look", look as usize), glyph, self.editor.style.look == look, true, tooltip, cx, move |this, _| this.editor.apply_look(look)));
        }
        col.child(
            self.icon_chip("presets", Icon::Palette, false, true, t("Мои стили и шрифт", "My styles and font"), cx, |_, _| {})
                .into_any_element()
                .pipe_menu(cx, |this, p, _| this.menu = Some(Menu::Presets(p))),
        )
    }

    fn swatch(&self, i: usize, color: [u8; 4], selected: bool, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(("swatch", i))
            .size(px(28.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor(CursorStyle::PointingHand)
            .when(selected, |s| s.border_2().border_color(c(theme::INK)))
            .child(div().size(px(18.0)).rounded_full().bg(c(rgb_of(color))))
            .tooltip(tip(tr!("Цвет · {}", "Colour · {}", i + 1)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.editor.apply_color(color);
                cx.notify();
            }))
    }

    fn style_bar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let ed = &self.editor;
        let shown = ed.shown();
        // Wraps instead of running under the caption pill when the window is narrow.
        let mut bar = div().flex().flex_row().flex_wrap().items_center().gap_y(px(4.0));
        for (i, color) in PALETTE.iter().enumerate() {
            bar = bar.child(self.swatch(i, *color, shown == *color, cx));
        }
        let custom_selected = !PALETTE.contains(&shown);
        let custom = div()
            .id("custom-colour")
            .size(px(28.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor(CursorStyle::PointingHand)
            .when(custom_selected, |s| s.border_2().border_color(c(theme::INK)))
            .child(div().size(px(18.0)).rounded_full().border_1().border_color(c(theme::LINE_STRONG)).bg(c(if custom_selected { rgb_of(shown) } else { theme::SURFACE_2 })).child(
                div().size_full().flex().items_center().justify_center().text_size(px(12.0)).text_color(c(theme::INK_MUTED)).child(if custom_selected { "" } else { "+" }),
            ))
            .tooltip(tip(t("Свой цвет", "Custom colour")))
            .into_any_element()
            .pipe_menu(cx, |this, p, cx| {
                let rgb = rgb_of(this.editor.shown());
                let hex = format!("#{rgb:06x}");
                this.hex.update(cx, |i, cx| i.set_text(&hex, cx));
                this.hsv.set_rgb([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
                this.menu = Some(Menu::Color(p));
            });
        bar = bar.child(custom).child(Self::separator_v());
        for size_n in 1..=5u8 {
            let selected = ed.style.size == size_n;
            let d = 4.0 + size_n as f32 * 2.0;
            bar = bar.child(
                div()
                    .id(("size", size_n as usize))
                    .size(px(28.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::PointingHand)
                    .child(div().size(px(d)).rounded_full().bg(c(if selected { theme::INK } else { theme::INK_SUBTLE })))
                    .tooltip(tip(t("Толщина · [ и ]", "Thickness · [ and ]")))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.editor.apply_size(size_n);
                        cx.notify();
                    })),
            );
        }
        let target = ed.target();
        if matches!(target, Some(Tool::Rect | Tool::Ellipse | Tool::Text)) {
            bar = bar.child(Self::separator_v());
        }
        match target {
            Some(Tool::Rect | Tool::Ellipse) => {
                for (fill_mode, tooltip) in [
                    (FillMode::Outline, t("Контур", "Outline")),
                    (FillMode::Tinted, t("Контур и лёгкая заливка", "Outline and light fill")),
                    (FillMode::Solid, t("Заливка", "Fill")),
                ] {
                    bar = bar.child(self.icon_chip(("fill", fill_mode as usize), Icon::Fill(fill_mode), ed.style.fill == fill_mode, true, tooltip, cx, move |this, _| this.editor.apply_fill(fill_mode)));
                }
            }
            Some(Tool::Text) => {
                let current = ed.text_style_now();
                for (style, tooltip) in [
                    (TextStyle::Plain, t("Просто текст", "Plain text")),
                    (TextStyle::Outline, t("Текст с обводкой", "Outlined text")),
                    (TextStyle::Label, t("Текст на плашке", "Text on a label")),
                ] {
                    let selected = current == style;
                    let sample = match style {
                        TextStyle::Plain => div().text_color(c(if selected { theme::ON_FILL } else { theme::INK })).child("Aa"),
                        TextStyle::Outline => div().font_weight(FontWeight::BOLD).text_color(c(if selected { theme::ON_FILL } else { theme::INK })).child("Aa"),
                        TextStyle::Label => div().px(px(4.0)).rounded(px(4.0)).bg(c(if selected { theme::ON_FILL } else { theme::INK })).text_color(c(if selected { theme::FILL } else { theme::BG })).child("Aa"),
                    };
                    bar = bar.child(
                        chip(("textstyle", style as usize), selected, true)
                            .child(sample.text_size(px(14.0)))
                            .tooltip(tip(tooltip))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.editor.apply_text_style(style);
                                cx.notify();
                            })),
                    );
                }
                let labels = match current {
                    TextStyle::Plain => None,
                    TextStyle::Outline => Some([t("Буквы", "Letters"), t("Обводка", "Outline")]),
                    TextStyle::Label => Some([t("Плашка", "Label"), t("Буквы", "Letters")]),
                };
                if let Some(labels) = labels {
                    let view = cx.entity();
                    bar = bar.child(Self::separator_v()).child(segmented("slot", &labels, ed.color_slot.min(1) as usize, move |i, _, cx| {
                        view.update(cx, |this, cx| {
                            this.editor.color_slot = i as u8;
                            cx.notify();
                        })
                    }));
                }
                let px_now = ed.font_px_now();
                let step = |id: &'static str, label: &'static str, delta: i32, cx: &mut Context<Self>| {
                    chip(id, false, true).size(px(28.0)).text_size(px(16.0)).child(label).on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        let d = if e.modifiers().shift { delta * 10 } else { delta };
                        let px_now = this.editor.font_px_now() as i32;
                        this.editor.apply_font_px((px_now + d).clamp(1, 1000) as u16);
                        cx.notify();
                    }))
                };
                bar = bar
                    .child(Self::separator_v())
                    .child(step("px-minus", "−", -1, cx))
                    .child(self.font_px_label(px_now, cx))
                    .child(step("px-plus", "+", 1, cx));
            }
            _ => {}
        }
        bar
    }

    /// After a failed save: what went wrong, and a way out (another place,
    /// or the same place again once the problem is fixed).
    fn save_error_bar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let error = self.editor.save_error.as_ref()?;
        let first_line = error.lines().next().unwrap_or_default().to_string();
        let bar = glass()
            .rounded_full()
            .pl(theme::SPACE_4)
            .pr(px(6.0))
            .py(px(6.0))
            .max_w(px(720.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(theme::SPACE_2)
            .child(div().size(px(8.0)).flex_none().rounded_full().bg(c(theme::DANGER)))
            .child(div().min_w_0().truncate().text_size(theme::FOOTNOTE).child(first_line))
            .child(button("save-elsewhere", t("Сохранить как…", "Save as…"), true, true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.editor.save_elsewhere();
                let _ = this.wake.try_send(());
                cx.notify();
            })))
            .child(button("save-retry", t("Повторить", "Retry"), false, true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.editor.retry_save();
                let _ = this.wake.try_send(());
                cx.notify();
            })))
            .child(
                div()
                    .id("save-error-close")
                    .size(px(28.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(ca(theme::HOVER)))
                    .tooltip(tip(t("Скрыть: при выходе копия сохранится в папку снимков", "Hide: on quitting a copy goes to the captures folder")))
                    .child(icon(Icon::Close, px(14.0), theme::INK_MUTED))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.editor.save_error = None;
                        cx.notify();
                    })),
            );
        Some(bar.into_any_element())
    }

    /// The font size between − and +: drag it left / right (Shift: finer),
    /// double-click to type it.
    fn font_px_label(&self, px_now: u16, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.px_editing {
            return div().w(px(64.0)).child(self.px_input.clone()).into_any_element();
        }
        let dragging = self.px_drag.is_some();
        let view = cx.entity().downgrade();
        // While dragging, follow the mouse anywhere in the window.
        let tracker = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if !dragging {
                    return;
                }
                let moved = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Bubble {
                        return;
                    }
                    let _ = moved.update(cx, |this, cx| {
                        let Some((x0, start)) = this.px_drag else { return };
                        if e.pressed_button == Some(MouseButton::Left) {
                            this.editor.apply_font_px(dragged_px(start, f32::from(e.position.x) - x0, e.modifiers.shift));
                        } else {
                            this.px_drag = None;
                            this.editor.end_batch();
                        }
                        cx.notify();
                    });
                });
                let released = view.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Bubble && e.button == MouseButton::Left {
                        let _ = released.update(cx, |this, cx| {
                            if this.px_drag.take().is_some() {
                                this.editor.end_batch();
                            }
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .id("px-label")
            .relative()
            .w(px(52.0))
            .h(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(ca(theme::HOVER)))
            .text_size(theme::FOOTNOTE)
            .text_color(c(theme::INK))
            .tooltip(tip(t("Размер шрифта: тяни влево-вправо, Shift — точнее, двойной клик — ввести", "Font size: drag left / right, Shift — finer, double-click — type it")))
            .child(format!("{px_now} px"))
            .child(tracker)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.editor.begin_batch();
                    this.px_drag = Some((f32::from(e.position.x), this.editor.font_px_now()));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                if e.click_count() == 2 {
                    let now = this.editor.font_px_now().to_string();
                    this.px_input.update(cx, |i, cx| i.set_text(&now, cx));
                    this.px_editing = true;
                    let focus = this.px_input.read(cx).focus_handle_clone();
                    window.focus(&focus);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn action_bar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let ed = &self.editor;
        let mut bar = div().flex().flex_row().items_center().gap(px(2.0));
        bar = bar
            .child(self.icon_chip("undo", Icon::Undo, false, !ed.undo.is_empty(), t("Отменить · Ctrl+Z", "Undo · Ctrl+Z"), cx, |this, _| this.editor.do_undo()))
            .child(self.icon_chip("redo", Icon::Redo, false, !ed.redo.is_empty(), t("Вернуть · Ctrl+Y", "Redo · Ctrl+Y"), cx, |this, _| this.editor.do_redo()))
            .child(Self::separator_v());
        if ed.doc.board {
            bar = bar.child(self.icon_chip("add-picture", Icon::ImagePlus, false, true, t("Добавить картинку · или Ctrl+V, или перетащи файл", "Add a picture · or Ctrl+V, or drop a file"), cx, |this, _| this.editor.do_pick_images()));
        }
        bar = bar
            .child(self.icon_chip("save", Icon::Save, false, true, t("Сохранить · Ctrl+S", "Save · Ctrl+S"), cx, |this, _| this.editor.save()))
            .child(self.icon_chip("upload", Icon::Upload, false, true, t("Загрузить и скопировать ссылку · Ctrl+U", "Upload and copy the link · Ctrl+U"), cx, |this, _| this.editor.upload()))
            .child(self.icon_chip("more", Icon::More, false, true, t("Ещё", "More"), cx, |_, _| {}).into_any_element().pipe_menu(cx, |this, p, _| this.menu = Some(Menu::More(p))))
            .child(div().w(px(4.0)))
            .child(button("copy", t("Копировать", "Copy"), true, true).tooltip(tip("ctrl+c")).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.editor.copy();
                cx.notify();
            })));
        bar
    }

    fn info_text(&self) -> String {
        let ed = &self.editor;
        let v = ed.doc.visible();
        let mut text = if ed.doc.board {
            match ed.doc.shapes.len() {
                0 => t("Пустая доска — Ctrl+V вставит картинку", "Empty board — Ctrl+V pastes a picture").to_string(),
                n => tr!("Доска · объектов: {n}", "Board · objects: {n}"),
            }
        } else {
            format!("{} × {}", v.width(), v.height())
        };
        if let Some(name) = ed.output.as_ref().and_then(|p| p.file_name()) {
            text.push_str("   ");
            text.push_str(&name.to_string_lossy());
        }
        if ed.saving.dirty {
            text.push_str("   •");
        }
        text
    }

    fn zoom_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let zoom = self.editor.view.zoom;
        div()
            .id("zoom")
            .px(px(10.0))
            .h(px(24.0))
            .flex()
            .items_center()
            .rounded(theme::RADIUS_MD)
            .text_size(theme::CAPTION)
            .text_color(c(theme::INK_MUTED))
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(ca(theme::HOVER)))
            .tooltip(tip(t("Вписать / 100% · Ctrl+0, Ctrl+1", "Fit / 100% · Ctrl+0, Ctrl+1")))
            .child(format!("{:.0}%", zoom * 100.0))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.editor.toggle_fit();
                cx.notify();
            }))
    }

    // ------------------------------------------------------------------ popups

    fn menu_row(&self, id: &'static str, label: &str, shortcut: &str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> impl IntoElement {
        div()
            .id(id)
            .h(px(32.0))
            .px(theme::SPACE_3)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(theme::SPACE_4)
            .rounded(theme::RADIUS_SM)
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(ca(theme::HOVER)))
            .child(div().text_color(c(theme::INK)).child(label.to_string()))
            .child(div().text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(shortcut.to_string()))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.menu = None;
                act(this, window, cx);
                cx.notify();
            }))
    }

    fn more_menu(&self, at: Point<Pixels>, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div().flex().flex_col().min_w(px(230.0)).p(px(6.0));
        panel = panel
            .child(self.menu_row("m-saveas", t("Сохранить как…", "Save as…"), "ctrl+shift+s", cx, |this, _, _| this.editor.do_save_as()))
            .child(self.menu_row("m-pin", t("Закрепить поверх окон", "Pin on top"), "", cx, |this, _, cx| {
                if let Some(image) = this.editor.picture_for_pin() {
                    cx.emit(EditorOut::Pin(std::sync::Arc::new(image)));
                }
            }))
            .child(self.menu_row("m-text", t("Скопировать текст", "Copy the text"), "ctrl+shift+c", cx, |this, _, _| {
                this.editor.copy_text();
                let _ = this.wake.try_send(());
            }))
            .child(self.menu_row("m-copyclose", t("Скопировать и закрыть", "Copy and close"), "ctrl+enter", cx, |this, window, cx| {
                this.editor.copy();
                this.editor.close_requested = true;
                this.after_input(window, cx);
            }));
        if let Some(path) = self.editor.output.clone() {
            panel = panel.child(self.menu_row("m-show", t("Показать в папке", "Show in folder"), "", cx, move |_, _, _| platform::show_in_explorer(&path)));
        }
        if self.layout != Layout::default() {
            panel = panel.child(self.menu_row("m-layout", t("Сбросить расположение панелей", "Reset the panel layout"), "", cx, |this, _, cx| {
                this.layout = Layout::default();
                this.kept_layout = this.layout;
                panels::save(this.layout);
                cx.emit(EditorOut::Layout(None));
            }));
        }
        if self.editor.doc.board {
            let label = if self.reference.is_some() { t("Выйти из режима референсов", "Leave reference mode") } else { t("Режим референсов", "Reference mode") };
            panel = panel.child(self.menu_row("m-reference", label, "ctrl+t", cx, |this, window, cx| {
                let on = this.reference.is_none();
                this.set_reference(on, window, cx);
            }));
        }
        if self.editor.doc.crop.is_some() {
            panel = panel.child(self.menu_row("m-crop", t("Сбросить обрезку", "Reset crop"), "", cx, |this, _, _| this.editor.do_reset_crop()));
        }
        panel = panel
            .child(div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(ca(theme::DIVIDER)))
            .child(self.menu_row("m-fit", t("Вписать в окно", "Fit to window"), "ctrl+0", cx, |this, _, _| this.editor.view.fit = true))
            .child(self.menu_row("m-actual", t("Реальный размер", "Actual size"), "ctrl+1", cx, |this, _, _| this.editor.zoom_to_actual()));
        let view = cx.entity();
        popup_panel(at, panel, move |_, cx| {
            view.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
        })
    }

    fn color_menu(&self, at: Point<Pixels>, cx: &mut Context<Self>) -> impl IntoElement {
        let extra: [u32; 16] = [
            0xffffff, 0xd9d9d9, 0xa8a8a8, 0x737373, 0x404040, 0x000000, 0xff6b6b, 0xffa94d, 0xffe066, 0x69db7c, 0x38d9a9, 0x4dabf7, 0x748ffc, 0xf783ac, 0xb2f2bb, 0xffd8a8,
        ];
        let mut grid = div().flex().flex_row().flex_wrap().gap(px(6.0)).w(px(8.0 * 30.0));
        for (i, color) in extra.iter().enumerate() {
            let color = *color;
            grid = grid.child(
                div()
                    .id(("extra", i))
                    .size(px(24.0))
                    .rounded_full()
                    .bg(c(color))
                    .border_1()
                    .border_color(ca(0xffffff1c))
                    .cursor(CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let rgb = [(color >> 16) as u8, (color >> 8) as u8, color as u8];
                        this.editor.apply_color([rgb[0], rgb[1], rgb[2], 255]);
                        this.hsv.set_rgb(rgb);
                        let hex = format!("#{color:06x}");
                        this.hex.update(cx, |i, cx| i.set_text(&hex, cx));
                        cx.notify();
                    })),
            );
        }
        // Drags through the field recolour live, as one undo step.
        fn changed(this: &mut EditorView, done: bool, cx: &mut Context<EditorView>) {
            this.editor.begin_batch();
            let [r, g, b] = this.hsv.rgb();
            this.editor.apply_color([r, g, b, 255]);
            if done {
                this.editor.end_batch();
            }
            let hex = format!("#{r:02x}{g:02x}{b:02x}");
            this.hex.update(cx, |i, cx| i.set_text(&hex, cx));
        }
        fn get(this: &mut EditorView) -> &mut crate::ui::hsv::Hsv {
            &mut this.hsv
        }
        let picker = div()
            .w(px(240.0))
            .flex()
            .flex_col()
            .gap(theme::SPACE_3)
            .child(self.hsv.field("custom-sv", 132.0, cx, get, changed))
            .child(self.hsv.hue_strip("custom-hue", cx, get, changed));
        let panel = div().flex().flex_col().gap(theme::SPACE_3).p(theme::SPACE_3).child(picker).child(div().w(px(240.0)).child(self.hex.clone())).child(grid);
        let view = cx.entity();
        popup_panel(at, panel, move |_, cx| {
            view.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
        })
    }

    fn presets_menu(&self, at: Point<Pixels>, cx: &mut Context<Self>) -> impl IntoElement {
        let ed = &self.editor;
        let current = ed.style_now();
        let caption = |text: String| div().px(theme::SPACE_3).py(px(6.0)).text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(text);
        let mut panel = div().flex().flex_col().w(px(280.0)).p(px(6.0)).child(caption(t("Мои стили", "My styles").to_string()));
        for (i, preset) in ed.presets.iter().enumerate() {
            let style = preset.style;
            let current_one = preset.style == current;
            panel = panel.child(
                div()
                    .id(("preset", i))
                    .h(px(30.0))
                    .px(theme::SPACE_3)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .rounded(theme::RADIUS_SM)
                    .cursor(CursorStyle::PointingHand)
                    .when(current_one, |s| s.bg(ca(theme::HOVER)))
                    .hover(|s| s.bg(ca(theme::HOVER)))
                    .child(div().flex().flex_row().items_center().gap(theme::SPACE_2).child(div().size(px(10.0)).rounded_full().bg(c(rgb_of(style.color)))).child(preset.name.clone()))
                    .child(
                        div()
                            .id(("preset-x", i))
                            .size(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(ca(theme::HOVER)))
                            .child(icon(Icon::Close, px(14.0), theme::INK_SUBTLE))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.editor.presets.remove(i);
                                this.editor.presets_changed = true;
                                this.flush_presets(cx);
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.editor.do_apply_preset(style);
                        cx.notify();
                    })),
            );
        }
        if ed.presets.is_empty() {
            panel = panel.child(div().px(theme::SPACE_3).h(px(24.0)).text_size(theme::FOOTNOTE).text_color(c(theme::INK_SUBTLE)).child(t("Пока пусто: настрой и сохрани", "Empty for now: set up and save")));
        }
        let ready = !ed.preset_name.trim().is_empty();
        panel = panel.child(
            div()
                .flex()
                .flex_row()
                .gap(theme::SPACE_2)
                .p(px(4.0))
                .child(div().flex_1().child(self.preset_name.clone()))
                .child(button("save-preset", t("Сохранить", "Save"), false, ready).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_preset(cx)))),
        );
        panel = panel.child(div().h(px(1.0)).mx(px(8.0)).my(px(6.0)).bg(ca(theme::DIVIDER)));
        let font_caption = current.font.map_or_else(|| t("Шрифт текста", "Text font").to_owned(), |f| tr!("Шрифт текста · {}", "Text font · {}", text::font_name(f)));
        panel = panel.child(caption(font_caption)).child(div().p(px(4.0)).child(self.font_query.clone()));

        let query = self.font_query.read(cx).text().trim().to_lowercase();
        let fonts: Vec<(String, text::FontFile)> = text::installed().iter().filter(|(name, _)| query.is_empty() || name.to_lowercase().contains(&query)).cloned().collect();
        let picked = current.font;
        let rows = fonts.len() + 1;
        let list = uniform_list(
            "fonts",
            rows,
            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|row| {
                        let (label, font): (String, Option<text::FontFile>) = match row {
                            0 => (t("Как у стиля", "From the look").to_string(), None),
                            i => (fonts[i - 1].0.clone(), Some(fonts[i - 1].1)),
                        };
                        div()
                            .id(("font", row))
                            .h(px(30.0))
                            .px(theme::SPACE_3)
                            .flex()
                            .items_center()
                            .rounded(theme::RADIUS_SM)
                            .cursor(CursorStyle::PointingHand)
                            .when(picked == font, |s| s.bg(ca(theme::HOVER)))
                            .hover(|s| s.bg(ca(theme::HOVER)))
                            .child(label)
                            .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                                this.editor.apply_font(font);
                                cx.notify();
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .h(px(240.0))
        .w_full();
        panel = panel.child(list);
        let view = cx.entity();
        popup_panel(at, panel, move |_, cx| {
            view.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
        })
    }

    fn cursor(&self) -> CursorStyle {
        match self.editor.cursor_at(self.mouse, self.area, self.ppp) {
            CursorKind::Default => CursorStyle::Arrow,
            CursorKind::Grab => CursorStyle::OpenHand,
            CursorKind::Grabbing => CursorStyle::ClosedHand,
            CursorKind::Crosshair => CursorStyle::Crosshair,
            CursorKind::Text => CursorStyle::IBeam,
        }
    }
}

/// Opens a menu at the click position instead of running an action.
trait PipeMenu: Sized {
    fn pipe_menu(self, cx: &mut Context<EditorView>, open: impl Fn(&mut EditorView, Point<Pixels>, &mut Context<EditorView>) + 'static) -> gpui::AnyElement;
}

impl PipeMenu for gpui::AnyElement {
    fn pipe_menu(self, cx: &mut Context<EditorView>, open: impl Fn(&mut EditorView, Point<Pixels>, &mut Context<EditorView>) + 'static) -> gpui::AnyElement {
        div()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    // The popup sits just under the button.
                    open(this, point(e.position.x - px(18.0), e.position.y + px(26.0)), cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(self)
            .into_any_element()
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A save started on closing finished: close now.
        if self.editor.close_requested {
            self.editor.close_requested = false;
            self.close_soon(cx);
        }
        // Typing the font size ends when the field loses focus too.
        if self.px_editing && !self.px_input.read(cx).is_focused(window) {
            self.finish_px_typing(cx);
        }
        if self.editor.busy() {
            let _ = self.wake.try_send(());
        }
        for old in self.stale.drain(..) {
            let _ = window.drop_image(old);
        }
        let view = cx.entity();
        let surface = canvas(
            {
                let view = view.clone();
                move |bounds, window, cx| view.update(cx, |this, _| this.plan(bounds, window.scale_factor()))
            },
            move |bounds, plan: Plan, window, _| {
                let _ = bounds;
                if let Some(bg) = plan.background {
                    window.paint_quad(fill(bounds, c(bg)));
                }
                if let Some(alpha) = plan.shade {
                    window.paint_quad(fill(bounds, ca(alpha)));
                }
                if let Some(border) = plan.border {
                    window.paint_quad(quad(bounds_of(border), Corners::default(), gpui::transparent_black(), px(1.0), c(theme::LINE), gpui::BorderStyle::Solid));
                }
                for (rect, color) in &plan.under {
                    window.paint_quad(fill(bounds_of(*rect), ca(*color)));
                }
                if let Some(clip) = plan.tiles_clip {
                    window.with_content_mask(Some(ContentMask { bounds: bounds_of(clip) }), |window| {
                        for (image, rect) in &plan.tiles {
                            let _ = window.paint_image_sampled(bounds_of(*rect), Corners::default(), image.clone(), 0, false, plan.tiles_nearest);
                        }
                    });
                }
                for (rect, color) in &plan.fills {
                    window.paint_quad(fill(bounds_of(*rect), ca(*color)));
                }
                for (p, bend) in &plan.dots {
                    let r = 4.5;
                    let b = Bounds::new(point(px(p.x - r), px(p.y - r)), size(px(2.0 * r), px(2.0 * r)));
                    let (bg, ring) = if *bend { (theme::BG, theme::INK) } else { (theme::INK, theme::BG) };
                    window.paint_quad(quad(b, Corners::all(px(r)), c(bg), px(1.5), c(ring), gpui::BorderStyle::Solid));
                }
                if let Some((a, b)) = plan.caret {
                    window.paint_quad(fill(Bounds::new(point(px(a.x - 0.75), px(a.y)), size(px(1.5), px(b.y - a.y))), c(theme::INK)));
                }
            },
        )
        .absolute()
        .size_full();

        let board = self.editor.doc.board;
        if self.editor.screen.is_some() {
            // Draw mode: only the drawings; the toolbars live in a window of their own.
            return div()
                .id("editor")
                .key_context("Editor")
                .track_focus(&self.focus)
                .size_full()
                .relative()
                .overflow_hidden()
                .cursor(self.cursor())
                .on_key_down(cx.listener(Self::on_key_down))
                .on_key_up(cx.listener(Self::on_key_up))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .child(surface)
                .into_any_element();
        }
        if let Some(reference) = self.reference {
            // Reference mode: the pictures over the desktop, a pill to hold on to.
            return div()
                .id("editor")
                .key_context("Editor")
                .track_focus(&self.focus)
                .size_full()
                .relative()
                .overflow_hidden()
                .text_color(c(theme::INK))
                .font_family(theme::FONT)
                .text_size(theme::BODY)
                .cursor(self.cursor())
                .on_key_down(cx.listener(Self::on_key_down))
                .on_key_up(cx.listener(Self::on_key_up))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
                .on_mouse_move(cx.listener(Self::on_mouse_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                .on_scroll_wheel(cx.listener(Self::on_scroll))
                .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                    this.editor.add_image_files(paths.paths().to_vec());
                    cx.notify();
                }))
                .child(div().absolute().size_full().opacity(reference.opacity).child(surface))
                .child(div().absolute().top(px(EDGE)).left(px(EDGE)).child(self.reference_pill(reference, cx)))
                .into_any_element();
        }
        let toast = self.editor.toast_text();
        let mut root = div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(c(theme::BG))
            .text_color(c(theme::INK))
            .font_family(theme::FONT)
            .text_size(theme::BODY)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.editor.add_image_files(paths.paths().to_vec());
                cx.notify();
            }));

        let mut body = div().relative().flex_1().min_h_0().w_full().overflow_hidden().cursor(self.cursor()).child(surface);

        // The editor and the board share one chrome: the same panels in the
        // same places, layers included.
        body = body.child(self.board_chrome(cx));
        if self.panel_drag.is_some() {
            body = body.child(self.anchor_overlay());
        }
        if !board {
            // Size and file name of the picture, under the tools.
            let info = glass().rounded(theme::RADIUS_LG).absolute().left(px(CHROME_LEFT)).bottom(px(EDGE)).px(px(12.0)).py(px(6.0)).text_size(theme::CAPTION).text_color(c(theme::INK_MUTED)).child(self.info_text());
            body = body.child(info);
        }

        // No title bar: the window's buttons float in the corner like the other chrome.
        body = body.child(chrome::caption_pill(window).absolute().top(px(EDGE)).right(px(EDGE)));

        if let Some((r, label)) = &self.crop_label {
            let (x, y) = (r.min.x - self.area.min.x, r.min.y - self.area.min.y - 34.0);
            body = body.child(glass().rounded(theme::RADIUS_SM).absolute().left(px(x)).top(px(y.max(4.0))).px(px(8.0)).py(px(4.0)).text_size(theme::CAPTION).child(label.clone()));
        }
        if let Some(bar) = self.save_error_bar(cx) {
            // A failed save stays on screen until it is dealt with; it replaces the toast.
            body = body.child(div().absolute().bottom(px(EDGE + 18.0)).left_0().right_0().flex().justify_center().child(bar));
        } else if let Some((text, alpha)) = toast {
            body = body.child(
                div().absolute().bottom(px(EDGE + 18.0)).left_0().right_0().flex().justify_center().opacity(alpha).child(toast_pill(text)),
            );
        }
        root = root.child(body);

        match &self.menu {
            Some(Menu::More(at)) => root = root.child(self.more_menu(*at, cx)),
            Some(Menu::Presets(at)) => root = root.child(self.presets_menu(*at, cx)),
            Some(Menu::Color(at)) => root = root.child(self.color_menu(*at, cx)),
            Some(Menu::Row(at, row)) => root = root.child(self.row_menu(*at, *row, cx)),
            None => {}
        }
        root.into_any_element()
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

use gpui::Focusable;
#[allow(dead_code)]
fn _vec(_: Vec2) {}

// ---------------------------------------------------------------------------- board chrome

/// A row dragged in the outliner.
#[derive(Clone, Copy)]
struct DragRow(Row);

struct DragGhost(String);

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        glass_look().rounded(theme::RADIUS_LG).px(theme::SPACE_3).py(px(6.0)).text_size(theme::FOOTNOTE).text_color(c(theme::INK)).font_family(theme::FONT).child(self.0.clone())
    }
}

impl EditorView {
    /// Positions `child` by the panel's anchor and offset.
    fn panel_slot(&self, i: usize, child: impl IntoElement) -> gpui::Div {
        let p = self.layout.panels[i];
        let mut wrap = div().absolute().top(px(panels::EDGE)).left(px(panels::EDGE)).right(px(panels::EDGE)).bottom(px(panels::EDGE)).flex();
        wrap = match p.anchor.x {
            0 => wrap.justify_start(),
            1 => wrap.justify_center(),
            _ => wrap.justify_end(),
        };
        // A panel in the top-right corner goes below the window's caption pill.
        if p.anchor == (panels::Anchor { x: 2, y: 0 }) {
            wrap = wrap.top(px(panels::EDGE + 46.0));
        }
        wrap = match p.anchor.y {
            0 => wrap.items_start(),
            1 => wrap.items_center(),
            _ => wrap.items_end(),
        };
        // A panel dragged far out in a bigger window stays reachable in this one.
        let offset = panels::clamped_offset(p, self.area);
        wrap.child(div().relative().left(px(offset.x)).top(px(offset.y)).child(child))
    }

    /// The handle a panel is dragged by: six dots, shown only while arranging.
    fn grip(&self, i: usize, vertical_panel: bool, across: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.arranging {
            return div().into_any_element();
        }
        let (w, h) = if vertical_panel { (across, 14.0) } else { (14.0, across) };
        let mut dots = div().flex().flex_wrap().gap(px(3.0)).w(px(if vertical_panel { 3.0 * 4.0 + 6.0 } else { 2.0 * 4.0 + 3.0 })).justify_center();
        for _ in 0..6 {
            dots = dots.child(div().size(px(3.0)).rounded_full().bg(c(theme::INK_SUBTLE)));
        }
        div()
            .id(("grip", i))
            .w(px(w))
            .h(px(h))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::OpenHand)
            .hover(|s| s.opacity(0.8))
            .tooltip(tip(t("Перетащи панель — она прилипнет к краю или углу", "Drag the panel — it sticks to an edge or corner")))
            .child(dots)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.panel_drag = Some((i, this.local(e.position)));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// Turns panel arranging on and off; the panels stay put by default.
    fn arrange_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.arranging;
        div()
            .id("arrange-panels")
            .size(px(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor(CursorStyle::PointingHand)
            .when(on, |s| s.bg(c(theme::FILL)))
            .when(!on, |s| s.hover(|s| s.bg(ca(theme::HOVER))))
            .tooltip(tip(if on {
                t("Готово: закрепить панели", "Done: pin the panels")
            } else {
                t("Переставить панели: тащи за точки, они прилипают к краям и углам", "Arrange panels: drag them by the dots, they stick to edges and corners")
            }))
            .child(icon(Icon::Pen, px(14.0), if on { theme::ON_FILL } else { theme::INK_MUTED }))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.arranging = !this.arranging;
                this.panel_drag = None;
                // Done arranging: the places are kept for every board, after a restart too.
                if !this.arranging {
                    this.persist_layout(cx);
                }
                cx.notify();
            }))
    }

    fn anchor_overlay(&self) -> impl IntoElement {
        let pointer = self.mouse;
        let target = Some(panels::nearest(pointer, self.area)).filter(|(_, d)| *d < panels::SNAP).map(|(a, _)| a);
        let mut layer = div().absolute().inset_0();
        for a in ANCHORS {
            let p = panels::anchor_point(a, self.area);
            let (x, y) = (p.x - self.area.min.x, p.y - self.area.min.y);
            let on = Some(a) == target;
            let d = if on { 14.0 } else { 12.0 };
            let dot = div().absolute().left(px(x - d / 2.0)).top(px(y - d / 2.0)).size(px(d)).rounded_full();
            layer = layer.child(if on { dot.bg(c(theme::INK)) } else { dot.border_2().border_color(c(theme::INK_SUBTLE)) });
        }
        layer
    }

    fn board_chrome(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let horizontal = panels::horizontal(&self.layout, panels::TOOLS);
        let tools = if horizontal {
            let mut row = div().flex().flex_row().items_center().gap(px(2.0)).child(self.grip(panels::TOOLS, false, 36.0, cx));
            let groups = self.tool_groups();
            for (i, &(tool, glyph, tooltip)) in self.editor.tool_list().iter().enumerate() {
                if groups.contains(&i) {
                    row = row.child(Self::separator_v());
                }
                row = row.child(self.icon_chip(("tool", i), glyph, self.editor.tool == tool, true, t(tooltip.0, tooltip.1), cx, move |this, _| this.editor.select_tool(tool)));
            }
            row = row.child(Self::separator_v());
            for (look, glyph, tooltip) in [(Look::Sketch, Icon::Sketch, t("Стиль: от руки", "Look: hand-drawn")), (Look::Clean, Icon::Clean, t("Стиль: ровно и жирно", "Look: clean and bold"))] {
                row = row.child(self.icon_chip(("look", look as usize), glyph, self.editor.style.look == look, true, tooltip, cx, move |this, _| this.editor.apply_look(look)));
            }
            row.child(self.icon_chip("presets", Icon::Palette, false, true, t("Мои стили и шрифт", "My styles and font"), cx, |_, _| {}).into_any_element().pipe_menu(cx, |this, p, _| this.menu = Some(Menu::Presets(p))))
        } else {
            div().flex().flex_col().gap(px(2.0)).child(self.grip(panels::TOOLS, true, 36.0, cx)).child(self.tool_palette(cx)).child(Self::separator_h()).child(self.look_palette(cx))
        };
        let tools = self.panel_slot(panels::TOOLS, glass().p(px(6.0)).child(tools));

        // The bar keeps to the window width: in a narrow window the style part
        // wraps onto more lines instead of running past the edges (the text
        // section then vanished off-screen).
        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .max_w_full()
            .child(self.grip(panels::BAR, false, 36.0, cx))
            .child(self.style_bar(cx).min_w_0().flex_shrink())
            .child(Self::separator_v())
            .child(self.action_bar(cx));
        // Room on both sides for the tools pill and the caption pill.
        let room = (f32::from(self.area.width()) - 2.0 * 150.0).max(320.0);
        let bar = self.panel_slot(panels::BAR, glass().max_w(px(room)).px(px(10.0)).py(px(6.0)).child(bar));

        let outliner_body = self.outliner(cx);
        let outliner = self.panel_slot(panels::OUTLINER, glass().p(px(8.0)).child(outliner_body));

        let zoom = div().flex().flex_row().items_center().gap(px(2.0)).child(self.grip(panels::ZOOM, false, 24.0, cx)).child(self.arrange_button(cx)).child(self.zoom_bar(cx));
        let zoom = self.panel_slot(panels::ZOOM, glass().rounded(theme::RADIUS_LG).px(px(6.0)).py(px(2.0)).child(zoom));

        div().absolute().inset_0().child(tools).child(bar).child(outliner).child(zoom)
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        if let Some((row, input)) = self.renaming.take() {
            let text = input.read(cx).text().to_string();
            self.editor.rename_row(row, text);
            cx.notify();
        }
    }

    fn start_rename(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.editor.row_name(row);
        let input = cx.new(|cx| TextInput::new(cx, &name, ""));
        let handle = input.read(cx).focus_handle_clone();
        self.subscribe_rename(&input, cx);
        self.renaming = Some((row, input));
        window.focus(&handle);
        cx.notify();
    }

    fn subscribe_rename(&mut self, input: &Entity<TextInput>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Enter) {
                this.commit_rename(cx);
            }
        });
        self._subscriptions.push(sub);
    }

    fn header_button(&self, id: &'static str, glyph: Icon, tooltip: &str, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> impl IntoElement {
        div()
            .id(id)
            .size(px(28.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor(CursorStyle::PointingHand)
            .hover(|s| s.bg(ca(theme::HOVER)))
            .child(icon(glyph, px(16.0), theme::INK_MUTED))
            .tooltip(tip(tooltip.to_string()))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                act(this, window, cx);
                cx.notify();
            }))
    }

    fn outliner(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let collapsed = self.layout.outliner_collapsed;
        let max_height = (self.area.height() * 0.62).max(160.0);
        let rows = self.editor.outliner_rows();
        if collapsed {
            let mut col = div().flex().flex_col().gap(px(2.0)).child(self.grip(panels::OUTLINER, true, 36.0, cx)).child(self.icon_chip(
                "unfold",
                Icon::Layers,
                false,
                true,
                t("Развернуть слои", "Unfold layers"),
                cx,
                |this, _| {
                    this.layout.outliner_collapsed = false;
                    panels::save(this.layout);
                },
            ));
            if !rows.is_empty() {
                let mut list = div().id("layers-compact").flex().flex_col().gap(px(2.0)).max_h(px(max_height)).overflow_y_scroll();
                for (i, (row, _)) in rows.iter().enumerate() {
                    let row = *row;
                    let (glyph, name, selected) = match row {
                        Row::Collection(id) => match self.editor.doc.collection(id) {
                            Some(c) => (Icon::Folder, c.name.clone(), false),
                            None => continue,
                        },
                        Row::Shape(id) => match self.editor.doc.get(id) {
                            Some(sh) => (kind_icon(&sh.kind), self.editor.doc.display_name(sh), self.editor.is_selected_pub(id)),
                            None => continue,
                        },
                    };
                    list = list.child(self.icon_chip(("crow", i), glyph, selected, true, &name, cx, move |this, _| this.editor.select_row(row, false)));
                }
                col = col.child(Self::separator_h()).child(list);
            }
            return col;
        }

        let count = self.editor.doc.shapes.len();
        let has_selection = !self.editor.selection_ids().is_empty();
        let new_tip = if has_selection { t("Новая коллекция из выделенного", "New collection from the selection") } else { t("Новая коллекция", "New collection") };
        let mut header = div()
            .w_full()
            .h(px(32.0))
            .flex()
            .flex_row()
            .items_center()
            .child(self.grip(panels::OUTLINER, false, 32.0, cx))
            .child(div().ml(px(4.0)).text_size(theme::FOOTNOTE).font_weight(FontWeight::SEMIBOLD).child(t("Слои", "Layers")));
        if count > 0 {
            header = header.child(div().ml(px(6.0)).text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(count.to_string()));
        }
        header = header.child(div().flex_1()).child(self.header_button("new-collection", Icon::FolderPlus, new_tip, cx, |this, window, cx| {
            if let Some(row) = this.editor.new_collection() {
                this.start_rename(row, window, cx);
            }
        })).child(self.header_button("fold", Icon::ChevronRight, t("Свернуть в столбик", "Fold into a column"), cx, |this, _, _| {
            this.layout.outliner_collapsed = true;
            panels::save(this.layout);
        }));

        let mut list = div().id("layers").flex().flex_col().gap(px(2.0)).max_h(px(max_height)).overflow_y_scroll();
        if rows.is_empty() {
            list = list.child(
                div()
                    .h(px(72.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(icon(Icon::Layers, px(20.0), theme::INK_SUBTLE))
                    .child(div().text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(t("Здесь появится всё, что нарисовано", "Everything you draw shows up here"))),
            );
        }
        for (i, (row, depth)) in rows.into_iter().enumerate() {
            if let Some(el) = self.outliner_row(i, row, depth, cx) {
                list = list.child(el);
            }
        }
        // A slot under the list takes a shape out of its collection.
        if !self.editor.doc.collections.is_empty() {
            list = list.child(
                div()
                    .id("root-slot")
                    .h(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(c(theme::LINE_STRONG))
                    .text_size(theme::CAPTION)
                    .text_color(c(theme::INK_SUBTLE))
                    .drag_over::<DragRow>(|s, _, _, _| s.border_color(c(theme::INK)).text_color(c(theme::INK)))
                    .on_drop(cx.listener(|this, d: &DragRow, _, cx| {
                        this.editor.apply_drop(d.0, Drop::Root);
                        cx.notify();
                    }))
                    .child(t("Без коллекции", "No collection")),
            );
        }
        div().w(px(256.0)).flex().flex_col().gap(px(2.0)).child(header).child(div().h(px(1.0)).mx(px(6.0)).my(px(3.0)).bg(ca(theme::DIVIDER))).child(list)
    }

    fn outliner_row(&mut self, index: usize, row: Row, depth: usize, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ed = &self.editor;
        let (glyph, name, hidden, selected, members) = match row {
            Row::Collection(id) => {
                let c = ed.doc.collection(id)?;
                let members: Vec<u64> = ed.doc.shapes.iter().filter(|s| s.collection == Some(id)).map(|s| s.id).collect();
                let selected = !members.is_empty() && members.iter().all(|m| ed.is_selected_pub(*m));
                (Icon::Folder, c.name.clone(), c.hidden, selected, Some(members.len()))
            }
            Row::Shape(id) => {
                let shape = ed.doc.get(id)?;
                (kind_icon(&shape.kind), ed.doc.display_name(shape), !ed.doc.shown(shape), ed.is_selected_pub(id), None)
            }
        };
        let collapsed = matches!(row, Row::Collection(id) if ed.doc.collection(id).is_some_and(|c| c.collapsed));
        let ink = if hidden { theme::INK_SUBTLE } else if selected { theme::INK } else { theme::INK_MUTED };
        let collection = matches!(row, Row::Collection(_));
        let renaming = self.renaming.as_ref().filter(|(r, _)| *r == row).map(|(_, input)| input.clone());
        let ghost_name = name.clone();

        let mut el = div()
            .id(("row", index))
            .h(px(30.0))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .pl(px(8.0 + depth as f32 * 18.0))
            .pr(px(10.0))
            .rounded_full()
            .cursor(CursorStyle::PointingHand)
            .when(selected, |s| s.bg(ca(0xffffff1c)))
            .when(!selected, |s| s.hover(|s| s.bg(ca(theme::HOVER))));
        if let Row::Collection(id) = row {
            el = el.child(
                div()
                    .id(("chev", index))
                    .size(px(14.0))
                    .flex_none()
                    .child(icon(if collapsed { Icon::ChevronRight } else { Icon::ChevronDown }, px(14.0), theme::INK_SUBTLE))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.editor.toggle_collapsed(id);
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        }
        el = el.child(icon(glyph, px(16.0), ink));
        el = match renaming {
            Some(input) => el.child(div().flex_1().min_w_0().child(input)),
            None => el.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::FOOTNOTE)
                    .when(collection, |s| s.font_weight(FontWeight::SEMIBOLD))
                    .text_color(c(if collection && !hidden { theme::INK } else { ink }))
                    .child(name),
            ),
        };
        let eye = div()
            .id(("eye", index))
            .size(px(16.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.editor.toggle_hidden(row);
                cx.stop_propagation();
                cx.notify();
            }));
        el = el.child(if hidden {
            eye.child(icon(Icon::EyeOff, px(16.0), theme::INK_SUBTLE))
        } else if let Some(n) = members {
            eye.text_size(theme::CAPTION).text_color(c(theme::INK_SUBTLE)).child(n.to_string())
        } else {
            eye.child(icon(Icon::Eye, px(16.0), theme::INK_SUBTLE))
        });
        let el = el
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if e.click_count() == 2 {
                    this.start_rename(row, window, cx);
                } else {
                    this.editor.select_row(row, e.modifiers().control);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.menu = Some(Menu::Row(e.position, row));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_drag(DragRow(row), move |_, _, _, cx| {
                let label = ghost_name.clone();
                cx.new(|_| DragGhost(label))
            })
            .drag_over::<DragRow>(|s, _, _, _| s.border_1().border_color(c(theme::INK)))
            .on_drop(cx.listener(move |this, d: &DragRow, _, cx| {
                let drop = match (d.0, row) {
                    (Row::Shape(_), Row::Shape(t)) => Some(Drop::Above(t)),
                    (Row::Shape(_), Row::Collection(c)) => Some(Drop::Into(c)),
                    (Row::Collection(_), Row::Collection(c)) => Some(Drop::BeforeCollection(c)),
                    (Row::Collection(_), Row::Shape(_)) => None,
                };
                if let Some(drop) = drop {
                    this.editor.apply_drop(d.0, drop);
                }
                cx.notify();
            }));
        Some(el.into_any_element())
    }

    fn row_menu(&self, at: Point<Pixels>, row: Row, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div().flex().flex_col().min_w(px(210.0)).p(px(6.0));
        match row {
            Row::Shape(id) => {
                panel = panel.child(self.menu_row("r-rename", t("Переименовать", "Rename"), "", cx, move |this, window, cx| this.start_rename(row, window, cx)));
                let top = self.editor.doc.shapes.len() as i64;
                for (key, label, step) in [("r-up", t("На слой выше", "Layer up"), 1i64), ("r-down", t("На слой ниже", "Layer down"), -1), ("r-top", t("На самый верх", "To the top"), top), ("r-bottom", t("В самый низ", "To the bottom"), -top)] {
                    panel = panel.child(self.menu_row(key, label, "", cx, move |this, _, _| this.editor.shift_layers(id, step)));
                }
                for (i, (cid, name)) in self.editor.doc.collections.iter().map(|c| (c.id, c.name.clone())).enumerate() {
                    let label = tr!("В коллекцию «{}»", "To collection «{}»", name);
                    panel = panel.child(self.menu_row(["r-c0", "r-c1", "r-c2", "r-c3", "r-c4", "r-c5", "r-c6", "r-c7"][i.min(7)], &label, "", cx, move |this, _, _| this.editor.apply_drop(row, Drop::Into(cid))));
                }
                panel = panel
                    .child(self.menu_row("r-nocol", t("Без коллекции", "No collection"), "", cx, move |this, _, _| this.editor.apply_drop(row, Drop::Root)))
                    .child(self.menu_row("r-newcol", t("Новая коллекция", "New collection"), "", cx, move |this, window, cx| {
                        if !this.editor.is_selected_pub(id) {
                            this.editor.select_only(id);
                        }
                        if let Some(row) = this.editor.new_collection() {
                            this.start_rename(row, window, cx);
                        }
                    }))
                    .child(self.menu_row("r-delete", t("Удалить", "Delete"), "", cx, move |this, _, _| {
                        if !this.editor.is_selected_pub(id) {
                            this.editor.select_only(id);
                        }
                        this.editor.delete_selection();
                    }));
            }
            Row::Collection(id) => {
                panel = panel
                    .child(self.menu_row("r-rename", t("Переименовать", "Rename"), "", cx, move |this, window, cx| this.start_rename(row, window, cx)))
                    .child(self.menu_row("r-selall", t("Выделить всё в ней", "Select everything in it"), "", cx, move |this, _, _| this.editor.select_row(row, false)))
                    .child(self.menu_row("r-remove", t("Убрать коллекцию", "Remove collection"), "", cx, move |this, _, _| this.editor.remove_collection(id)));
            }
        }
        let view = cx.entity();
        popup_panel(at, panel, move |_, cx| {
            view.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            })
        })
    }
}

// ---------------------------------------------------------------------------- draw mode chrome

impl EditorView {
    /// Toolbars of draw mode, as the direct children of the chrome window.
    fn screen_chrome(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let live = self.editor.screen.is_some_and(|s| s.live);
        let can_live = self.editor.screen.is_some_and(|s| s.can_live);
        let tools = div()
            .absolute()
            .left(px(EDGE))
            .top_0()
            .bottom_0()
            .flex()
            .flex_col()
            .justify_center()
            .child(glass().p(px(6.0)).child(div().flex().flex_col().gap(px(2.0)).child(self.tool_palette(cx)).child(Self::separator_h()).child(self.look_palette(cx))));
        let layers_body = self.outliner(cx);
        let layers = div().absolute().right(px(EDGE)).top_0().bottom_0().flex().flex_col().justify_center().child(glass().p(px(8.0)).child(layers_body));

        let mut actions = div().flex().flex_row().items_center().gap(px(2.0));
        if can_live {
            let view = cx.entity();
            actions = actions.child(segmented("live", &[t("Живой", "Live"), t("Стоп-кадр", "Still")], if live { 0 } else { 1 }, move |i, _, cx| {
                view.update(cx, |this, cx| {
                    this.editor.do_set_live(i == 0);
                    cx.notify();
                })
            }));
            actions = actions.child(Self::separator_v());
        }
        let ed = &self.editor;
        actions = actions
            .child(self.icon_chip("undo", Icon::Undo, false, !ed.undo.is_empty(), t("Отменить · Ctrl+Z", "Undo · Ctrl+Z"), cx, |this, _| this.editor.do_undo()))
            .child(self.icon_chip("redo", Icon::Redo, false, !ed.redo.is_empty(), t("Вернуть · Ctrl+Y", "Redo · Ctrl+Y"), cx, |this, _| this.editor.do_redo()))
            .child(self.icon_chip("clear", Icon::Trash, false, !ed.doc.shapes.is_empty(), t("Стереть всё · Delete", "Clear all · Delete"), cx, |this, _| this.editor.do_clear()))
            .child(Self::separator_v())
            .child(self.icon_chip("save", Icon::Save, false, true, t("Сохранить · Ctrl+S", "Save · Ctrl+S"), cx, |this, _| this.editor.save()))
            .child(self.icon_chip("copy", Icon::Copy, false, true, t("Скопировать экран · Ctrl+C", "Copy the screen · Ctrl+C"), cx, |this, _| this.editor.copy()))
            .child(self.icon_chip("upload", Icon::Upload, false, true, t("Загрузить и скопировать ссылку · Ctrl+U", "Upload and copy the link · Ctrl+U"), cx, |this, _| this.editor.upload()))
            .child(self.icon_chip("close", Icon::Close, false, true, t("Закрыть без сохранения · Esc", "Close without saving · Esc"), cx, |this, cx| this.close_soon(cx)));
        let bar = div()
            .absolute()
            .top(px(EDGE))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(glass().px(px(10.0)).py(px(6.0)).flex().flex_row().items_center().child(self.style_bar(cx)).child(Self::separator_v()).child(actions));

        let mut out = vec![tools.into_any_element(), bar.into_any_element(), layers.into_any_element()];
        if let Some((text, alpha)) = self.editor.toast_text() {
            out.push(
                div()
                    .absolute()
                    .bottom(px(EDGE + 18.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .opacity(alpha)
                    .child(toast_pill(text))
                    .into_any_element(),
            );
        }
        out
    }
}

/// The window with the draw-mode toolbars: transparent, click-through around the
/// bars, hidden from screen capture.
pub struct ChromeView {
    /// Weak: a strong handle would keep the drawing alive after its window closed.
    editor: gpui::WeakEntity<EditorView>,
    hits: platform::HitRegions,
}

impl ChromeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, editor: Entity<EditorView>, draw_hwnd: isize, monitor: crate::geom::IRect) -> Self {
        platform::disable_transitions(window);
        if std::env::var_os("SNAPY_SHOW_CHROME").is_none() && !platform::exclude_from_capture(window) {
            log::warn!("the draw toolbars may show up in the picture");
        }
        platform::set_owner(window, draw_hwnd);
        platform::borderless(window);
        platform::place_noactivate(window, monitor);
        platform::set_no_activate(window);
        let hits = platform::HitRegions::default();
        platform::pass_clicks_outside(window, &hits);
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        // The toolbars go with the drawing window.
        let me = window.window_handle();
        cx.observe_release(&editor, move |_, _, cx| {
            me.update(cx, |_, window, _| window.remove_window()).ok();
        })
        .detach();
        Self { editor: editor.downgrade(), hits }
    }
}

impl Render for ChromeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let hits = self.hits.clone();
        let panels = self.editor.update(cx, |view, cx| view.screen_chrome(cx)).unwrap_or_default();
        div()
            .size_full()
            .relative()
            .font_family(theme::FONT)
            .text_size(theme::BODY)
            .text_color(c(theme::INK))
            .on_children_prepainted(move |bounds, _, _| {
                let rects = bounds
                    .iter()
                    .map(|b| {
                        crate::geom::IRect::new(
                            (f32::from(b.left()) * scale).floor() as i32,
                            (f32::from(b.top()) * scale).floor() as i32,
                            (f32::from(b.right()) * scale).ceil() as i32,
                            (f32::from(b.bottom()) * scale).ceil() as i32,
                        )
                    })
                    .collect();
                hits.set(rects);
            })
            .children(panels)
    }
}

