//! Hotkey field: click it, press the combination. Esc cancels, Backspace alone
//! turns the hotkey off. Keys come from [`crate::key_capture`], so PrtSc and
//! hotkeys snapy holds itself can be set too. Looks like [`super::input`].

use gpui::{ClickEvent, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString, Subscription, Task, Window, div, prelude::*, px};

use super::input::InputEvent;
use super::theme::{self, c};
use crate::key_capture::{self, Captured};
use crate::lang::t;

struct Listening {
    token: u64,
    /// Modifiers held so far.
    mods: String,
    _task: Task<()>,
}

pub struct HotkeyField {
    id: SharedString,
    focus_handle: FocusHandle,
    text: String,
    placeholder: SharedString,
    invalid: bool,
    listening: Option<Listening>,
    /// Stop listening when the field or the window loses focus; made on the first click.
    _watch: Vec<Subscription>,
}

impl EventEmitter<InputEvent> for HotkeyField {}

impl HotkeyField {
    pub fn new(cx: &mut Context<Self>, id: impl Into<SharedString>, text: &str, placeholder: &str) -> Self {
        Self {
            id: id.into(),
            focus_handle: cx.focus_handle(),
            text: text.to_string(),
            placeholder: placeholder.to_string().into(),
            invalid: false,
            listening: None,
            _watch: Vec::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the text from outside (no `Change` event).
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.text != text {
            self.text = text.to_string();
            cx.notify();
        }
    }

    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        if self.invalid != invalid {
            self.invalid = invalid;
            cx.notify();
        }
    }

    fn click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.listening.is_some() {
            self.stop(cx);
            return;
        }
        if self._watch.is_empty() {
            let blur = cx.on_blur(&self.focus_handle, window, |this, _, cx| this.stop(cx));
            let activation = cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.stop(cx);
                }
            });
            self._watch = vec![blur, activation];
        }
        window.focus(&self.focus_handle);
        let Some((token, keys)) = key_capture::start() else { return };
        let task = cx.spawn(async move |this, cx| {
            while let Ok(key) = keys.recv().await {
                if this.update(cx, |this, cx| this.heard(key, cx)).is_err() {
                    break;
                }
            }
        });
        self.listening = Some(Listening { token, mods: String::new(), _task: task });
        cx.notify();
    }

    fn heard(&mut self, key: Captured, cx: &mut Context<Self>) {
        match key {
            Captured::Mods(mods) => {
                if let Some(listening) = &mut self.listening {
                    listening.mods = mods;
                }
            }
            Captured::Done(text) => self.finish(text, cx),
            Captured::Clear => self.finish(String::new(), cx),
            Captured::Cancel => self.stop(cx),
        }
        cx.notify();
    }

    fn finish(&mut self, text: String, cx: &mut Context<Self>) {
        self.stop(cx);
        if self.text != text {
            self.text = text;
            cx.emit(InputEvent::Change);
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(listening) = self.listening.take() {
            key_capture::stop(listening.token);
            cx.notify();
        }
    }
}

impl Drop for HotkeyField {
    fn drop(&mut self) {
        if let Some(listening) = &self.listening {
            key_capture::stop(listening.token);
        }
    }
}

impl Render for HotkeyField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let listening = self.listening.as_ref();
        let ring = if listening.is_some() {
            theme::LINE_STRONG
        } else if self.invalid {
            theme::DANGER
        } else {
            theme::SURFACE_2
        };
        let (label, muted) = match listening {
            Some(l) if l.mods.is_empty() => (t("Нажми сочетание…", "Press the keys…").to_string(), true),
            Some(l) => (format!("{}+…", theme::hotkey_label(&l.mods)), false),
            None if self.text.trim().is_empty() => (self.placeholder.to_string(), true),
            None => (theme::hotkey_label(&self.text), false),
        };
        div()
            .id(self.id.clone())
            .track_focus(&self.focus_handle)
            .cursor_pointer()
            .on_click(cx.listener(Self::click))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .h(px(36.0))
            .flex()
            .items_center()
            .px(px(14.0))
            .rounded(theme::RADIUS_MD)
            .bg(c(theme::SURFACE_2))
            .border_1()
            .border_color(c(ring))
            .text_size(theme::BODY)
            .line_height(px(20.0))
            .text_color(c(if muted { theme::INK_SUBTLE } else { theme::INK }))
            .whitespace_nowrap()
            .child(label)
    }
}

impl Focusable for HotkeyField {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
