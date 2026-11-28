//! Settings window: every key of the config file, edited in place.

use std::path::PathBuf;
use std::str::FromStr;

use global_hotkey::hotkey::HotKey;
use gpui::{ClickEvent, Context, Entity, EventEmitter, FontWeight, IntoElement, Render, Subscription, Window, div, prelude::*, px};

use crate::config::{self, Config};
use crate::editor::document::Look;
use crate::lang::{Language, t};
use crate::ui::hotkey_field::HotkeyField;
use crate::ui::input::{InputEvent, TextInput};
use crate::ui::theme::{self, c};
use crate::ui::widgets::{button, hint, row, section, segmented, switch};
use crate::{chrome, platform, upload};

pub enum SettingsAction {
    /// Apply and write the config; `autostart` is the "run at startup" switch.
    Save { config: Box<Config>, autostart: bool },
    OpenUploaders,
    CheckUpdates,
    Close,
}

impl EventEmitter<SettingsAction> for Settings {}

pub struct Settings {
    draft: Config,
    saved: Config,
    autostart: bool,
    saved_autostart: bool,
    uploaders: Vec<String>,
    /// "сохранено" shows until the next change.
    just_saved: bool,
    picking_folder: bool,
    hotkey_inputs: Vec<Entity<HotkeyField>>,
    folder: Entity<TextInput>,
    subfolder: Entity<TextInput>,
    file_name: Entity<TextInput>,
    video_name: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

/// The pattern applied to the current time, or None if chrono cannot format it.
pub fn pattern_preview(pattern: &str) -> Option<String> {
    use std::fmt::Write as _;
    let mut out = String::new();
    write!(out, "{}", chrono::Local::now().format(pattern)).ok()?;
    Some(out)
}

fn hotkey_values(h: &config::Hotkeys) -> [&String; 13] {
    [&h.region, &h.fullscreen, &h.active_window, &h.window, &h.draw, &h.record, &h.board, &h.last_region, &h.color, &h.text, &h.pin, &h.clicks_back, &h.scroll]
}

fn hotkey_values_mut(h: &mut config::Hotkeys) -> [&mut String; 13] {
    [&mut h.region, &mut h.fullscreen, &mut h.active_window, &mut h.window, &mut h.draw, &mut h.record, &mut h.board, &mut h.last_region, &mut h.color, &mut h.text, &mut h.pin, &mut h.clicks_back, &mut h.scroll]
}

fn hotkey_valid(text: &str) -> bool {
    text.trim().is_empty() || HotKey::from_str(text.trim()).is_ok()
}

impl Settings {
    pub fn new(config: &Config, cx: &mut Context<Self>) -> Self {
        let autostart = platform::autostart_enabled();
        let mut subscriptions = Vec::new();
        let off = t("Выключено", "Off");
        let hotkey_inputs: Vec<_> = hotkey_values(&config.hotkeys)
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let input = cx.new(|cx| HotkeyField::new(cx, format!("hotkey-{i}"), v, off));
                subscriptions.push(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.read_inputs(cx);
                    }
                }));
                input
            })
            .collect();
        let mut field = |cx: &mut Context<Self>, text: &str, placeholder: &str| {
            let input = cx.new(|cx| TextInput::new(cx, text, placeholder));
            subscriptions.push(cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.read_inputs(cx);
                }
            }));
            input
        };
        let folder = field(cx, &config.output.folder.display().to_string(), "");
        let subfolder = field(cx, &config.output.subfolder, t("Без подпапки", "No subfolder"));
        let file_name = field(cx, &config.output.file_name, "");
        let video_name = field(cx, &config.output.video_name, "");
        Self {
            draft: config.clone(),
            saved: config.clone(),
            autostart,
            saved_autostart: autostart,
            uploaders: upload::all().into_iter().map(|u| u.name).collect(),
            just_saved: false,
            picking_folder: false,
            hotkey_inputs,
            folder,
            subfolder,
            file_name,
            video_name,
            _subscriptions: subscriptions,
        }
    }

    /// Text fields -> draft.
    fn read_inputs(&mut self, cx: &mut Context<Self>) {
        let texts: Vec<String> = self.hotkey_inputs.iter().map(|i| i.read(cx).text().to_string()).collect();
        for (slot, text) in hotkey_values_mut(&mut self.draft.hotkeys).into_iter().zip(texts) {
            *slot = text;
        }
        self.draft.output.folder = PathBuf::from(self.folder.read(cx).text());
        self.draft.output.subfolder = self.subfolder.read(cx).text().to_string();
        self.draft.output.file_name = self.file_name.read(cx).text().to_string();
        self.draft.output.video_name = self.video_name.read(cx).text().to_string();
        self.refresh_validity(cx);
        cx.notify();
    }

    /// Draft -> text fields (after a cancel or an outside change).
    fn write_inputs(&mut self, cx: &mut Context<Self>) {
        let values: Vec<String> = hotkey_values(&self.draft.hotkeys).into_iter().cloned().collect();
        for (input, text) in self.hotkey_inputs.iter().zip(values) {
            input.update(cx, |i, cx| i.set_text(&text, cx));
        }
        let o = self.draft.output.clone();
        self.folder.update(cx, |i, cx| i.set_text(&o.folder.display().to_string(), cx));
        self.subfolder.update(cx, |i, cx| i.set_text(&o.subfolder, cx));
        self.file_name.update(cx, |i, cx| i.set_text(&o.file_name, cx));
        self.video_name.update(cx, |i, cx| i.set_text(&o.video_name, cx));
        self.refresh_validity(cx);
    }

    fn refresh_validity(&mut self, cx: &mut Context<Self>) {
        let values = hotkey_values(&self.draft.hotkeys);
        let ids: Vec<Option<u32>> = values.iter().map(|v| HotKey::from_str(v.trim()).ok().map(|h| h.id())).collect();
        // Bad text, or the same combination as another field.
        let flags: Vec<bool> = values
            .iter()
            .zip(&ids)
            .map(|(v, id)| !hotkey_valid(v) || id.is_some_and(|id| ids.iter().filter(|other| **other == Some(id)).count() > 1))
            .collect();
        for (input, bad) in self.hotkey_inputs.iter().zip(flags) {
            input.update(cx, |i, cx| i.set_invalid(bad, cx));
        }
        let o = self.draft.output.clone();
        self.subfolder.update(cx, |i, cx| i.set_invalid(pattern_preview(&o.subfolder).is_none(), cx));
        self.file_name.update(cx, |i, cx| i.set_invalid(pattern_preview(&o.file_name).is_none(), cx));
        self.video_name.update(cx, |i, cx| i.set_invalid(pattern_preview(&o.video_name).is_none(), cx));
    }

    /// The config changed elsewhere (tray, editor): show it, keeping unsaved edits.
    pub fn config_changed(&mut self, config: &Config, cx: &mut Context<Self>) {
        macro_rules! sync {
            ($($field:ident),*) => { $(if self.draft.$field == self.saved.$field { self.draft.$field = config.$field.clone(); })* };
        }
        sync!(version, hotkeys, capture, after_capture, output, upload, recording, editor);
        self.saved = config.clone();
        let autostart = platform::autostart_enabled();
        if self.autostart == self.saved_autostart {
            self.autostart = autostart;
        }
        self.saved_autostart = autostart;
        self.write_inputs(cx);
        cx.notify();
    }

    pub fn save_finished(&mut self, cx: &mut Context<Self>) {
        self.saved = self.draft.clone();
        self.saved_autostart = platform::autostart_enabled();
        self.autostart = self.saved_autostart;
        self.just_saved = true;
        cx.notify();
    }

    fn changed(&self) -> bool {
        self.draft != self.saved || self.autostart != self.saved_autostart
    }

    /// What blocks saving, in plain words.
    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let values = hotkey_values(&self.draft.hotkeys);
        if values.iter().any(|text| !hotkey_valid(text)) {
            problems.push(t("Не понял сочетание клавиш", "Not a key combination").into());
        }
        let mut ids = std::collections::HashSet::new();
        if values.iter().filter_map(|text| HotKey::from_str(text).ok()).any(|h| !ids.insert(h.id())) {
            problems.push(t("Сочетания клавиш повторяются", "Key combinations repeat").into());
        }
        let o = &self.draft.output;
        if [&o.subfolder, &o.file_name, &o.video_name].iter().any(|p| pattern_preview(p).is_none()) {
            problems.push(t("Ошибка в шаблоне имени", "Error in the name pattern").into());
        }
        if o.folder.as_os_str().is_empty() {
            problems.push(t("Не выбрана папка", "No folder chosen").into());
        }
        problems
    }

    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        if self.picking_folder {
            return;
        }
        self.picking_folder = true;
        let start = self.draft.output.folder.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_spawn(async move { rfd::FileDialog::new().set_title(t("Папка для снимков", "Folder for captures")).set_directory(start).pick_folder() })
                .await;
            this.update(cx, |this, cx| {
                this.picking_folder = false;
                if let Some(folder) = picked {
                    this.draft.output.folder = folder.clone();
                    this.folder.update(cx, |i, cx| i.set_text(&folder.display().to_string(), cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle(&self, id: &'static str, on: bool, cx: &mut Context<Self>, set: impl Fn(&mut Self, bool) + 'static) -> impl IntoElement {
        switch(id, on).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            set(this, !on);
            this.just_saved = false;
            cx.notify();
        }))
    }

    fn switch_row(&self, label: &str, id: &'static str, on: bool, cx: &mut Context<Self>, set: impl Fn(&mut Self, bool) + 'static) -> impl IntoElement {
        row(label, self.toggle(id, on, cx, set))
    }

    fn hotkeys_section(&self) -> impl IntoElement {
        let labels = [
            t("Область", "Region"),
            t("Весь экран", "Full screen"),
            t("Активное окно", "Active window"),
            t("Выбрать окно", "Pick a window"),
            t("Рисовать на экране", "Draw on screen"),
            t("Запись экрана", "Screen recording"),
            t("Доска", "Board"),
            t("Последняя область", "Last region"),
            t("Пипетка", "Colour picker"),
            t("Текст с экрана", "Text from the screen"),
            t("Закрепить область", "Pin a region"),
            t("Вернуть клики закрепам", "Clicks back to pins"),
            t("Длинный скрин", "Long screenshot"),
        ];
        let mut card = section(t("Сочетания клавиш", "Hotkeys"));
        for (label, input) in labels.into_iter().zip(&self.hotkey_inputs) {
            card = card.child(row(label, input.clone()));
        }
        card.child(hint(t("Кликни по полю и нажми сочетание. Esc — отмена, Backspace — выключить.", "Click a field and press the keys. Esc cancels, Backspace turns it off.")))
    }

    fn after_capture_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let a = &self.draft.after_capture;
        let cap = &self.draft.capture;
        section(t("После снимка", "After capture"))
            .child(self.switch_row(t("Копировать в буфер", "Copy to clipboard"), "copy", a.copy_to_clipboard, cx, |s, v| s.draft.after_capture.copy_to_clipboard = v))
            .child(self.switch_row(t("Сохранять в папку", "Save to folder"), "save", a.save_to_file, cx, |s, v| s.draft.after_capture.save_to_file = v))
            .child(self.switch_row(t("Открывать редактор для снимков окна", "Open the editor for window captures"), "editor", a.open_editor, cx, |s, v| s.draft.after_capture.open_editor = v))
            .child(self.switch_row(t("Загружать и копировать ссылку", "Upload and copy the link"), "upload", a.upload, cx, |s, v| s.draft.after_capture.upload = v))
            .child(self.switch_row(t("Курсор на снимках экрана и окна", "Cursor on screen and window captures"), "cursor", cap.show_cursor, cx, |s, v| s.draft.capture.show_cursor = v))
            .child(self.switch_row(t("Лупа при выборе области", "Magnifier when picking a region"), "magnifier", cap.magnifier, cx, |s, v| s.draft.capture.magnifier = v))
            .child(self.switch_row(t("Звук затвора при снимке", "Shutter sound on capture"), "sound", cap.sound, cx, |s, v| s.draft.capture.sound = v))
            .child(row(t("Снимок с задержкой (в трее)", "Delayed capture (tray)"), self.delay_pick(cx)))
    }

    fn delay_pick(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let delays = crate::tray::DELAYS;
        let labels: Vec<String> = delays.iter().map(|s| tr!("{s} с", "{s} s")).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let selected = delays.iter().position(|&s| s == self.draft.capture.delay_seconds).unwrap_or(0);
        let view = cx.entity();
        segmented("delay", &labels, selected, move |i, _, cx| {
            view.update(cx, |this, cx| {
                this.draft.capture.delay_seconds = delays[i];
                this.just_saved = false;
                cx.notify();
            })
        })
    }

    fn files_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let o = &self.draft.output;
        let sub = pattern_preview(&o.subfolder).unwrap_or_default();
        let example = |name: &str, ext: &str| {
            let stem = pattern_preview(name).unwrap_or_default();
            if sub.is_empty() { format!("{stem}.{ext}") } else { format!("{sub}\\{stem}.{ext}") }
        };
        let now = tr!("Сейчас: {}  ·  {}", "Now: {}  ·  {}", example(&o.file_name, "png"), example(&o.video_name, "mp4"));
        let choose = button("choose-folder", t("Выбрать…", "Choose…"), false, !self.picking_folder).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_folder(cx)));
        section(t("Файлы", "Files"))
            .child(row(t("Папка", "Folder"), div().w_full().flex().flex_row().items_center().gap(theme::SPACE_2).child(choose).child(div().flex_1().min_w_0().child(self.folder.clone()))))
            .child(row(t("Подпапка", "Subfolder"), self.subfolder.clone()))
            .child(row(t("Имя скриншота", "Screenshot name"), self.file_name.clone()))
            .child(row(t("Имя записи", "Recording name"), self.video_name.clone()))
            .child(hint(&now))
            .child(hint(t("%Y год, %m месяц, %d день, %H-%M-%S время; двоеточие в имени файла Windows не разрешает.", "%Y year, %m month, %d day, %H-%M-%S time; Windows doesn't allow a colon in file names.")))
            .child(self.switch_row(t("Сохранять слои снимков", "Keep the layers of captures"), "keep-layers", self.draft.editor.keep_layers, cx, |s, v| s.draft.editor.keep_layers = v))
            .child(hint(t("Рядом с картинкой ляжет скрытый файл .snapy: из истории стрелки и текст можно будет двигать. Без него сохраняется плоская картинка.", "A hidden .snapy file goes beside the picture, so arrows and text stay movable from the history. Without it the picture is saved flat.")))
    }

    fn upload_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let names: Vec<&str> = self.uploaders.iter().map(String::as_str).collect();
        let selected = self.uploaders.iter().position(|n| n.eq_ignore_ascii_case(&self.draft.upload.uploader)).unwrap_or(0);
        let view = cx.entity();
        let pick = segmented("uploader", &names, selected, move |i, _, cx| {
            view.update(cx, |this, cx| {
                this.draft.upload.uploader = this.uploaders[i].clone();
                this.just_saved = false;
                cx.notify();
            })
        });
        let open = button("open-uploaders", t("Открыть папку", "Open folder"), false, true).on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsAction::OpenUploaders)));
        section(t("Загрузка", "Upload")).child(row(t("Куда загружать", "Upload to"), pick)).child(row(t("Свои загрузчики (.sxcu)", "Custom uploaders (.sxcu)"), div().flex().child(open)))
    }

    fn recording_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let options = [15u32, 30, 60];
        let selected = options.iter().position(|&f| f == self.draft.recording.fps as u32).unwrap_or(1);
        let view = cx.entity();
        let fps = segmented("fps", &["15", "30", "60"], selected, move |i, _, cx| {
            view.update(cx, |this, cx| {
                this.draft.recording.fps = options[i] as _;
                this.just_saved = false;
                cx.notify();
            })
        });
        let gif = self.draft.recording.format == config::RecordFormat::Gif;
        let view = cx.entity();
        let format = segmented("rec-format", &["MP4", "GIF"], gif as usize, move |i, _, cx| {
            view.update(cx, |this, cx| {
                this.draft.recording.format = if i == 1 { config::RecordFormat::Gif } else { config::RecordFormat::Mp4 };
                this.just_saved = false;
                cx.notify();
            })
        });
        let mut card = section(t("Запись экрана", "Screen recording"))
            .child(row(t("Формат", "Format"), format))
            .child(row(t("Кадров в секунду", "Frames per second"), fps))
            .child(hint(t("60 кадров — плавнее, но тяжелее для процессора", "60 frames — smoother, but heavier on the processor")))
            .child(self.switch_row(t("Показывать курсор", "Show the cursor"), "rec-cursor", self.draft.recording.show_cursor, cx, |s, v| s.draft.recording.show_cursor = v));
        if gif {
            card = card.child(hint(t("GIF: до 15 кадров в секунду, длинная сторона до 960 пикселей, без звука.", "GIF: up to 15 frames per second, the long side up to 960 pixels, no sound.")));
        } else {
            card = card
                .child(self.switch_row(t("Звук системы", "System sound"), "rec-system", self.draft.recording.system_audio, cx, |s, v| s.draft.recording.system_audio = v))
                .child(self.switch_row(t("Микрофон", "Microphone"), "rec-mic", self.draft.recording.microphone, cx, |s, v| s.draft.recording.microphone = v));
        }
        card
    }

    fn misc_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Auto, Russian, English, then every translation file built in.
        let langs = Language::all();
        let labels: Vec<&str> = langs.iter().map(|l| if *l == Language::Auto { t("Как в Windows", "As Windows") } else { l.name() }).collect();
        let selected = langs.iter().position(|l| *l == self.draft.language).unwrap_or(0);
        let view = cx.entity();
        let language = segmented("language", &labels, selected, move |i, _, cx| {
            view.update(cx, |this, cx| {
                this.draft.language = langs[i];
                this.just_saved = false;
                cx.notify();
            })
        });
        let look = if self.draft.editor.look == Look::Clean { 1 } else { 0 };
        let view = cx.entity();
        let looks = segmented("look", &[t("От руки", "Hand-drawn"), t("Ровно", "Clean")], look, move |i, _, cx| {
            view.update(cx, |this, cx| {
                this.draft.editor.look = if i == 1 { Look::Clean } else { Look::Sketch };
                this.just_saved = false;
                cx.notify();
            })
        });
        let check = button("check-updates", t("Проверить обновления", "Check for updates"), false, true).on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsAction::CheckUpdates)));
        let version = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(theme::SPACE_3)
            .child(div().text_color(c(theme::INK_MUTED)).child(crate::update::VERSION))
            .child(check);
        section(t("Прочее", "Other"))
            .child(row(t("Язык", "Language"), language))
            .child(row(t("Стиль пометок по умолчанию", "Default annotation look"), looks))
            .child(row(
                t("Запускать вместе с Windows", "Run at Windows startup"),
                self.toggle("autostart", self.autostart, cx, |s, v| s.autostart = v),
            ))
            .child(row(t("Версия", "Version"), version))
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.changed();
        if changed {
            self.just_saved = false;
        }
        let problems = self.problems();
        let valid = problems.is_empty();
        let note = if !valid {
            div().text_color(c(theme::DANGER)).child(problems.join(" · "))
        } else if self.just_saved {
            div().text_color(c(theme::INK_MUTED)).child(t("Сохранено", "Saved"))
        } else if changed {
            div().text_color(c(theme::INK_MUTED)).child(t("Есть несохранённые изменения", "There are unsaved changes"))
        } else {
            div()
        };

        let save = button("save-settings", t("Сохранить", "Save"), true, changed && valid).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if this.changed() && this.problems().is_empty() {
                cx.emit(SettingsAction::Save { config: Box::new(this.draft.clone()), autostart: this.autostart });
            }
        }));
        // Cancel drops the edits; with nothing to drop it closes the window.
        let cancel = if changed {
            button("cancel-settings", t("Отменить", "Cancel"), false, true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.draft = this.saved.clone();
                this.autostart = this.saved_autostart;
                this.write_inputs(cx);
                cx.notify();
            }))
        } else {
            button("close-settings", t("Закрыть", "Close"), false, true).on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsAction::Close)))
        };

        let body = div()
            .id("settings-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(theme::SPACE_6)
            .pb(theme::SPACE_6)
            .flex()
            .flex_col()
            .gap(theme::SPACE_3)
            .child(self.hotkeys_section())
            .child(self.after_capture_section(cx))
            .child(self.files_section(cx))
            .child(self.upload_section(cx))
            .child(self.recording_section(cx))
            .child(self.misc_section(cx));

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(theme::BG))
            .text_color(c(theme::INK))
            .font_family(theme::FONT)
            .text_size(theme::BODY)
            // The page header is the title bar: it drags the window, the caption buttons sit at its end.
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_start()
                    .child(chrome::drag_area(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(56.0))
                            .flex()
                            .items_center()
                            .pl(theme::SPACE_6)
                            .child(div().text_size(theme::TITLE).font_weight(FontWeight::SEMIBOLD).text_color(c(theme::INK)).child(t("Настройки", "Settings"))),
                    ))
                    .child(chrome::caption_buttons(window)),
            )
            .child(body)
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(theme::SPACE_6)
                    .py(theme::SPACE_3)
                    .bg(c(theme::SURFACE))
                    .child(div().text_size(theme::FOOTNOTE).child(note))
                    .child(div().flex().flex_row().gap(theme::SPACE_2).child(cancel).child(save)),
            )
    }
}
