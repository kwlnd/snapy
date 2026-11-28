//! The gpui application shell: owns the event loop, the tray, the global hotkeys
//! and the "open with snapy" receiver, and routes them to windows.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use gpui::{App, AppContext, Application, Bounds, Context, IntoElement, Pixels, Render, Size, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, div, prelude::*, px, size};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

use crate::hotkeys::CaptureMode;
use crate::capture::{Capture, Shot};
use crate::editor::document::Document;
use crate::geom::IRect;
use crate::{history, output};
use crate::config::Config;
use crate::hotkeys::Hotkeys;
use crate::lang::t;
use crate::tray::{Tray, TrayAction};
use crate::ui::theme::{self, c};
use crate::editor::{Editor, EditorEvent, Source};
use crate::views::editor::{ChromeView, EditorOut, EditorView};
use crate::views::history::{History, HistoryAction};
use crate::record::{Finished as RecordingDone, Recording};
use crate::views::recorder::Recorder;
use crate::views::overlay::{Finished, Overlay, OverlayMode, OverlayResult};
use crate::views::pin::{Pin, PinEvent};
use crate::views::notice::{self, Dismiss, Notice, NoticeAction};
use crate::views::settings::{Settings, SettingsAction};
use crate::views::color::{ColorAction, ColorPicker};
use crate::{ipc, platform, upload};

/// Everything that can wake the shell from another thread.
enum Event {
    Hotkey(GlobalHotKeyEvent),
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    Ipc(ipc::Msg),
    /// Upload result; clipboard failure does not discard the link.
    Uploaded(Result<crate::transfer::Completed, String>),
    UploadFile(std::path::PathBuf),
    OpenFile(std::path::PathBuf),
    RecordingFinished(RecordingDone),
    /// All queued saves are done: quit if nothing failed.
    ExitReady,
    /// The answer of an update check.
    /// The answer of an update check; `quiet` ones only speak when there is one.
    UpdateChecked(Result<crate::update::Status, String>, bool),
    /// A save started by an editor finished.
    EditorSaved { key: u64, revision: u64, sequence: u64, path: Option<std::path::PathBuf>, model_saved: bool, result: Result<(), String> },
    /// A background save finished.
    Saved { result: Result<(), String> },
}

pub struct Shell {
    config: Config,
    tray: Option<Tray>,
    hotkeys: Hotkeys,
    settings: Option<WindowHandle<Settings>>,
    history: Option<WindowHandle<History>>,
    notice: Option<WindowHandle<Notice>>,
    overlay: Option<WindowHandle<Overlay>>,
    editors: std::collections::HashMap<u64, WindowHandle<EditorView>>,
    draw: Option<WindowHandle<EditorView>>,
    exit_pending: bool,
    /// Quitting saved recovery copies of unsaved editors and is trying again.
    recovering: bool,
    next_editor: u64,
    recording: Option<Recording>,
    recorder: Option<WindowHandle<Recorder>>,
    /// The colour picker window and the colours picked since start, newest first.
    color: Option<WindowHandle<ColorPicker>>,
    colors: Vec<[u8; 3]>,
    last_region: Option<IRect>,
    /// Pictures pinned on top of the screen.
    pins: Vec<WindowHandle<Pin>>,
    events: async_channel::Sender<Event>,
    _receiver: ipc::Receiver,
}

type Handle = Rc<RefCell<Shell>>;

const HOTKEY_RETRY: Duration = Duration::from_secs(2);

/// The invisible window that keeps gpui's loop alive.
struct Placeholder(String);

impl Render for Placeholder {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(theme::BG))
            .text_color(c(theme::INK))
            .font_family(theme::FONT)
            .child(div().flex_1().flex().items_center().justify_center().child(self.0.clone()))
    }
}

/// Window options of every normal snapy window: our own title bar, centred.
pub fn window_options(cx: &mut App, title: &str, content: Size<Pixels>, min: Size<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, content, cx))),
        titlebar: Some(TitlebarOptions { title: Some(title.to_string().into()), appears_transparent: true, ..Default::default() }),
        window_min_size: Some(min),
        focus: true,
        show: true,
        ..Default::default()
    }
}

/// Back in the tray, the pages the windows used stay resident: give them back
/// to Windows a moment after start and after the last window closes (gpui
/// trims the GPU memory 1.5 s after a close, this runs after that).
fn trim_when_idle(cx: &mut App) {
    const DELAY: Duration = Duration::from_secs(3);
    // Only the invisible placeholder is left.
    fn idle(cx: &App) -> bool {
        cx.windows().len() <= 1
    }
    let closes = Rc::new(std::cell::Cell::new(0u64));
    let schedule = move |cx: &mut App| {
        let n = closes.get() + 1;
        closes.set(n);
        let closes = closes.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(DELAY).await;
            if closes.get() == n && cx.update(|cx| idle(cx)).unwrap_or(false) {
                platform::trim_working_set();
            }
        })
        .detach();
    };
    schedule(cx);
    cx.on_window_closed(move |cx| {
        if idle(cx) {
            schedule(cx);
        }
    })
    .detach();
}

fn open_placeholder(cx: &mut App, title: String, visible: bool) {
    let mut options = window_options(cx, &title, size(px(420.0), px(180.0)), size(px(200.0), px(100.0)));
    if !visible {
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1.0), px(1.0)), cx)));
        options.focus = false;
        options.show = false;
    }
    if let Err(err) = cx.open_window(options, |_, cx| cx.new(|_| Placeholder(title))) {
        log::error!("window: {err:#}");
    }
}

pub fn run(open_on_start: Option<std::path::PathBuf>) -> Result<()> {
    let config = Config::load().unwrap_or_else(|err| {
        platform::message_box(&tr!("Не получилось прочитать настройки, беру стандартные:\n{err:#}", "Couldn't read the settings, using the defaults:\n{err:#}"), true);
        Config::default()
    });
    crate::lang::set(config.language);
    crate::editor::panels::restore(config.editor.board_layout);

    let (tx, rx) = async_channel::unbounded::<Event>();
    {
        let sink = tx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e| drop(sink.send_blocking(Event::Hotkey(e)))));
        let sink = tx.clone();
        TrayIconEvent::set_event_handler(Some(move |e| drop(sink.send_blocking(Event::Tray(e)))));
        let sink = tx.clone();
        MenuEvent::set_event_handler(Some(move |e| drop(sink.send_blocking(Event::Menu(e)))));
    }

    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx: &mut App| {
        crate::ui::input::bind_keys(cx);
        // gpui quits when its last window closes, but snapy lives in the tray:
        // one invisible window keeps the loop alive.
        open_placeholder(cx, "snapy".into(), false);

        let started = (|| -> Result<Shell> {
            let sink = tx.clone();
            let receiver = ipc::Receiver::new(move |msg| drop(sink.send_blocking(Event::Ipc(msg))))?;
            let tray = build_tray(&config)?;
            let mut hotkeys = Hotkeys::new()?;
            report_hotkey_errors(&hotkeys.apply(&config.hotkeys));
            Ok(Shell { config, tray: Some(tray), hotkeys, settings: None, history: None, notice: None, overlay: None, editors: Default::default(), draw: None, exit_pending: false, recovering: false, next_editor: 1, recording: None, recorder: None, color: None, colors: Vec::new(), last_region: None, pins: Vec::new(), events: tx.clone(), _receiver: receiver })
        })();
        let shell: Handle = match started {
            Ok(shell) => Rc::new(RefCell::new(shell)),
            Err(err) => {
                log::error!("startup failed: {err:#}");
                platform::message_box(&tr!("Snapy не запустился:\n{err:#}", "Snapy didn't start:\n{err:#}"), true);
                cx.quit();
                return;
            }
        };

        // Handy for screenshots and tests: SNAPY_OPEN=settings opens that window at start.
        match std::env::var("SNAPY_OPEN").as_deref() {
            Ok("settings") => show_settings(&shell, cx),
            // `editor:<w>x<h>` picks the picture size.
            Ok(open) if open == "editor" || open.starts_with("editor:") => {
                let (w, h) = open.strip_prefix("editor:").and_then(|s| s.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or((800u32, 500u32));
                // A gradient with a one-pixel checkerboard in the middle (crisp vs smooth zoom).
                let image = image::RgbaImage::from_fn(w, h, |x, y| {
                    let (dx, dy) = (x as i64 - w as i64 / 2, y as i64 - h as i64 / 2);
                    if dx.abs() < 32 && dy.abs() < 32 {
                        let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                        image::Rgba([v, v, v, 255])
                    } else {
                        image::Rgba([(x * 200 / w) as u8, (y * 166 / h) as u8, 160, 255])
                    }
                });
                let source = Source { image: Arc::new(image), scale: 1.0, created: chrono::Local::now(), output: None, document: None, screen: None };
                open_editor(&shell, cx, source, None);
            }
            Ok("draw") => toggle_draw(&shell, cx),
            Ok("board") => {
                open_board(&shell, cx, Vec::new());
            }
            Ok("pin") => {
                let image = image::RgbaImage::from_fn(480, 300, |x, y| image::Rgba([(x * 200 / 480) as u8, (y * 166 / 300) as u8, 160, 255]));
                open_pin(&shell, cx, Arc::new(image), None);
            }
            Ok("reference") => send_to_board(&shell, cx, Arc::new(image::RgbaImage::from_fn(480, 300, |x, y| image::Rgba([(x * 200 / 480) as u8, (y * 166 / 300) as u8, 160, 255])))),
            Ok("record-test") => start_recording(&shell, cx, IRect::new(100, 100, 500, 400)),
            Ok("region") => capture(&shell, cx, CaptureMode::Region),
            Ok("history") => show_history(&shell, cx),
            Ok("color") => picked_color(&shell, cx, [0x2f, 0x7d, 0xd8], (900, 300)),
            Ok("pick") => capture(&shell, cx, CaptureMode::Color),
            // delay:<seconds>:<region|fullscreen|active>
            Ok(open) if open.starts_with("delay:") => {
                let mut parts = open.split(':').skip(1);
                let seconds = parts.next().and_then(|s| s.parse().ok()).unwrap_or(3);
                let mode = match parts.next() {
                    Some("fullscreen") => CaptureMode::Fullscreen,
                    Some("active") => CaptureMode::ActiveWindow,
                    _ => CaptureMode::Region,
                };
                capture_delayed(&shell, cx, mode, seconds);
            }
            Ok("notice") => notify(&shell, cx, "Ссылка скопирована", "https://files.catbox.moe/abc123.png".into(), Some(NoticeAction::OpenUrl("https://example.com".into())), false, false),
            _ => {}
        }
        if let Some(path) = open_on_start {
            open_file(&shell, cx, path);
        }

        trim_when_idle(cx);
        check_updates_later(&shell);

        let events = shell.clone();
        cx.spawn(async move |cx| {
            while let Ok(event) = rx.recv().await {
                let events = events.clone();
                if cx.update(move |cx| handle(&events, cx, event)).is_err() {
                    break;
                }
            }
        })
        .detach();

        // Hotkeys another program held are taken over as soon as it lets go.
        let retry = shell;
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(HOTKEY_RETRY).await;
                let mut shell = retry.borrow_mut();
                if shell.hotkeys.has_busy() {
                    for taken in shell.hotkeys.retry_busy() {
                        log::info!("hotkey {taken} is free now");
                    }
                }
            }
        })
        .detach();
    });
    Ok(())
}

fn build_tray(config: &Config) -> Result<Tray> {
    let uploaders: Vec<String> = upload::all().into_iter().map(|u| u.name).collect();
    let tray = Tray::new(&config.hotkeys, platform::autostart_enabled(), &uploaders, &config.upload.uploader)?;
    tray.set_delay(config.capture.delay_seconds);
    Ok(tray)
}

fn report_hotkey_errors(errors: &[String]) {
    if errors.is_empty() {
        return;
    }
    let tools = platform::running_screenshot_tools();
    let culprit = if tools.is_empty() {
        t(
            "Если занят PrtSc — выключи в параметрах Windows: специальные возможности → клавиатура → «использовать клавишу print screen для запуска функции создания фрагмента экрана».",
            "If PrtSc is taken, turn it off in Windows settings: accessibility → keyboard → «use the print screen key to open screen capture».",
        )
        .to_string()
    } else {
        tr!("Скорее всего их держит {} — закрой его или убери у него эти хоткеи.", "Most likely {} holds them — close it or remove these hotkeys there.", tools.join(", "))
    };
    platform::message_box_async(
        tr!("Не получилось занять сочетания клавиш:\n{}\n\n{culprit}", "Couldn't register these key combinations:\n{}\n\n{culprit}", errors.join("\n")),
        true,
    );
}

fn handle(shell: &Handle, cx: &mut App, event: Event) {
    match event {
        Event::Hotkey(e) => {
            let mode = shell.borrow().hotkeys.mode(e.id);
            if e.state == HotKeyState::Pressed && let Some(mode) = mode {
                capture(shell, cx, mode);
            }
        }
        Event::Tray(TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) => capture_later(shell, cx, CaptureMode::Region, 150),
        Event::Tray(_) => {}
        Event::Menu(e) => {
            let action = shell.borrow().tray.as_ref().and_then(|t| t.action(&e.id));
            if let Some(action) = action {
                on_tray_action(shell, cx, action);
            }
        }
        Event::Ipc(ipc::Msg::Open(path)) | Event::OpenFile(path) => open_file(shell, cx, path),
        Event::EditorSaved { key, revision, sequence, path, model_saved, result } => {
            let handle = shell.borrow().editors.get(&key).copied();
            let result2 = result.clone();
            // An open editor shows a failure itself, with «Сохранить как…» and «Повторить».
            let shown = handle.is_some_and(|handle| {
                handle
                    .update(cx, |view, _, cx| {
                        view.editor.save_finished(revision, sequence, path, model_saved, &result2);
                        cx.notify();
                    })
                    .is_ok()
            });
            if let Err(error) = result
                && !shown
            {
                platform::message_box_async(error, true);
            }
            let history = shell.borrow().history;
            if let Some(handle) = history {
                handle.update(cx, |history, _, cx| history.refresh(cx)).ok();
            }
        }
        Event::UploadFile(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
            upload_in_background(shell, cx, name, crate::transfer::Data::File(path));
        }
        Event::RecordingFinished(finished) => on_recording_finished(shell, cx, finished),
        Event::ExitReady => finish_exit(shell, cx),
        Event::UpdateChecked(result, quiet) => on_update_checked(shell, cx, result, quiet),
        Event::Saved { result } => {
            if let Err(error) = result {
                platform::message_box_async(error, true);
            }
            let history = shell.borrow().history;
            if let Some(handle) = history {
                handle.update(cx, |history, _, cx| history.refresh(cx)).ok();
            }
        }
        Event::Uploaded(Ok(done)) => {
            let title = if done.copied { t("Ссылка скопирована", "Link copied") } else { t("Загружено", "Uploaded") };
            notify(shell, cx, title, done.url.clone(), Some(NoticeAction::OpenUrl(done.url)), false, false);
        }
        Event::Uploaded(Err(err)) => {
            notify(shell, cx, t("Не загрузилось", "Upload failed"), err, None, true, false);
        }
        Event::Ipc(ipc::Msg::Quit) => request_exit(shell, cx),
    }
}

/// Switches to `config`: hotkeys, tray and open windows follow it.
fn apply_config(shell: &Handle, cx: &mut App, config: Config) {
    crate::lang::set(config.language);
    crate::editor::panels::restore(config.editor.board_layout);
    let (settings, config) = {
        let mut s = shell.borrow_mut();
        // Re-registering unchanged keys would only repeat the «already taken» dialog.
        let hotkeys_changed = s.config.hotkeys != config.hotkeys;
        s.config = config;
        if hotkeys_changed {
            let hotkeys = s.config.hotkeys.clone();
            let errors = s.hotkeys.apply(&hotkeys);
            report_hotkey_errors(&errors);
        }
        s.tray = None;
        match build_tray(&s.config) {
            Ok(tray) => {
                tray.set_recording(s.recording.is_some());
                s.tray = Some(tray);
            }
            Err(err) => log::error!("tray: {err:#}"),
        }
        (s.settings, s.config.clone())
    };
    if let Some(handle) = settings {
        handle.update(cx, |settings, _, cx| settings.config_changed(&config, cx)).ok();
    }
}

fn reload_config(shell: &Handle, cx: &mut App) {
    match Config::load() {
        Ok(config) => apply_config(shell, cx, config),
        Err(err) => platform::message_box(&tr!("В файле настроек ошибка:\n{err:#}", "The settings file has an error:\n{err:#}"), true),
    }
}

fn show_settings(shell: &Handle, cx: &mut App) {
    let existing = shell.borrow().settings;
    if let Some(handle) = existing
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let config = shell.borrow().config.clone();
    let options = window_options(cx, t("Snapy — настройки", "Snapy — settings"), size(px(700.0), px(760.0)), size(px(560.0), px(420.0)));
    let owner = shell.clone();
    let opened = cx.open_window(options, move |_, cx| {
        let view = cx.new(|cx| Settings::new(&config, cx));
        cx.subscribe(&view, move |view, action: &SettingsAction, cx| on_settings_action(&owner, cx, view, action)).detach();
        view
    });
    match opened {
        Ok(handle) => {
            shell.borrow_mut().settings = Some(handle);
            handle.update(cx, |_, window, _| {
                platform::round_corners(window);
                window.activate_window();
            })
            .ok();
        }
        Err(err) => platform::message_box(&tr!("Не получилось открыть настройки:\n{err:#}", "Couldn't open the settings:\n{err:#}"), true),
    }
}

fn on_settings_action(shell: &Handle, cx: &mut App, view: gpui::Entity<Settings>, action: &SettingsAction) {
    match action {
        SettingsAction::Save { config, autostart } => {
            if let Err(err) = config.save() {
                platform::message_box(&tr!("Настройки не сохранены: {err:#}", "Settings not saved: {err:#}"), true);
                return;
            }
            if *autostart != platform::autostart_enabled() && let Err(err) = platform::set_autostart(*autostart) {
                let rollback = shell.borrow().config.save();
                platform::message_box(
                    &tr!(
                        "Не получилось поменять автозапуск: {err:#}{}",
                        "Couldn't change run at startup: {err:#}{}",
                        rollback.err().map(|e| tr!("; не удалось восстановить настройки: {e:#}", "; couldn't restore the settings: {e:#}")).unwrap_or_default()
                    ),
                    true,
                );
                return;
            }
            apply_config(shell, cx, (**config).clone());
            view.update(cx, |settings, cx| settings.save_finished(cx));
        }
        SettingsAction::Close => {
            let handle = shell.borrow_mut().settings.take();
            if let Some(handle) = handle {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            }
        }
        SettingsAction::CheckUpdates => check_updates(shell),
        SettingsAction::OpenUploaders => {
            let dir = upload::dir();
            let _ = std::fs::create_dir_all(&dir);
            platform::open_path(&dir);
        }
    }
}

fn on_tray_action(shell: &Handle, cx: &mut App, action: TrayAction) {
    match action {
        TrayAction::Region => capture_later(shell, cx, CaptureMode::Region, 250),
        TrayAction::Fullscreen => capture_later(shell, cx, CaptureMode::Fullscreen, 250),
        TrayAction::ActiveWindow => capture_later(shell, cx, CaptureMode::ActiveWindow, 250),
        TrayAction::PickWindow => capture_later(shell, cx, CaptureMode::Window, 250),
        TrayAction::LastRegion => capture_later(shell, cx, CaptureMode::LastRegion, 250),
        TrayAction::ColorPicker => capture_later(shell, cx, CaptureMode::Color, 250),
        TrayAction::Text => capture_later(shell, cx, CaptureMode::Text, 250),
        TrayAction::Scroll => capture_later(shell, cx, CaptureMode::Scroll, 250),
        TrayAction::Draw => capture_later(shell, cx, CaptureMode::Draw, 250),
        TrayAction::Record => capture_later(shell, cx, CaptureMode::Record, 250),
        TrayAction::Settings => show_settings(shell, cx),
        TrayAction::Board => {
            open_board(shell, cx, Vec::new());
        }
        TrayAction::ClicksBack => clicks_back(shell, cx),
        TrayAction::DelayedRegion | TrayAction::DelayedFullscreen | TrayAction::DelayedActive => {
            let mode = match action {
                TrayAction::DelayedFullscreen => CaptureMode::Fullscreen,
                TrayAction::DelayedActive => CaptureMode::ActiveWindow,
                _ => CaptureMode::Region,
            };
            let seconds = shell.borrow().config.capture.delay_seconds;
            capture_delayed(shell, cx, mode, seconds);
        }
        TrayAction::DelaySeconds(seconds) => {
            let config = {
                let mut s = shell.borrow_mut();
                s.config.capture.delay_seconds = seconds;
                if let Some(tray) = &s.tray {
                    tray.set_delay(seconds);
                }
                s.config.clone()
            };
            if let Err(err) = config.save() {
                platform::message_box_async(tr!("Настройки не сохранены: {err:#}", "Settings not saved: {err:#}"), true);
            }
        }
        TrayAction::History => show_history(shell, cx),
        TrayAction::OpenFolder => open_captures_folder(shell),
        TrayAction::CheckUpdates => check_updates(shell),
        TrayAction::OpenImage => {
            // Only what `open_file` can open: pictures and snapy boards.
            let mut kinds = output::PICTURE_EXTENSIONS.to_vec();
            kinds.push(crate::board_file::EXTENSION);
            pick_file(shell, Some((t("Картинки и доски Snapy", "Pictures and Snapy boards"), kinds)), |path| Event::OpenFile(path))
        }
        // Any file can be uploaded.
        TrayAction::UploadFile => pick_file(shell, None, |path| Event::UploadFile(path)),
        TrayAction::ReloadSettings => reload_config(shell, cx),
        TrayAction::Uploader(i) => {
            let name = shell.borrow().tray.as_ref().and_then(|t| t.uploader_name(i)).map(str::to_owned);
            if let Some(name) = name {
                let config = {
                    let mut s = shell.borrow_mut();
                    s.config.upload.uploader = name.clone();
                    if let Some(tray) = &s.tray {
                        tray.set_uploader(&name);
                    }
                    s.config.clone()
                };
                if let Err(err) = config.save() {
                    platform::message_box_async(tr!("Настройки не сохранены: {err:#}", "Settings not saved: {err:#}"), true);
                }
                let settings = shell.borrow().settings;
                if let Some(handle) = settings {
                    handle.update(cx, |settings, _, cx| settings.config_changed(&config, cx)).ok();
                }
            }
        }
        TrayAction::ToggleAutostart => {
            if let Err(err) = platform::set_autostart(!platform::autostart_enabled()) {
                platform::message_box(&tr!("Не получилось поменять автозапуск:\n{err:#}", "Couldn't change run at startup:\n{err:#}"), true);
                return;
            }
            if let Some(tray) = &shell.borrow().tray {
                tray.set_autostart_checked(platform::autostart_enabled());
            }
        }
        TrayAction::UploadersFolder => {
            let dir = upload::dir();
            let _ = std::fs::create_dir_all(&dir);
            platform::open_path(&dir);
        }
        TrayAction::Exit => request_exit(shell, cx),
    }
}

fn open_captures_folder(shell: &Handle) {
    let folder = shell.borrow().config.output.folder.clone();
    let _ = std::fs::create_dir_all(&folder);
    platform::open_path(&folder);
}

/// A file dialog off the UI thread; the choice comes back as an event.
fn pick_file(shell: &Handle, filter: Option<(&'static str, Vec<&'static str>)>, event: impl Fn(std::path::PathBuf) -> Event + Send + 'static) {
    let tx = shell.borrow().events.clone();
    std::thread::spawn(move || {
        let mut dialog = rfd::FileDialog::new();
        if let Some((name, extensions)) = &filter {
            dialog = dialog.add_filter(*name, extensions);
        }
        if let Some(path) = dialog.pick_file() {
            drop(tx.send_blocking(event(path)));
        }
    });
}

/// Asks `update::check` off the UI thread; the answer comes back as an event.
fn check_updates(shell: &Handle) {
    let tx = shell.borrow().events.clone();
    std::thread::spawn(move || {
        let result = crate::update::check().map_err(|e| format!("{e:#}"));
        drop(tx.send_blocking(Event::UpdateChecked(result, false)));
    });
}

/// The quiet check a minute after start (`update.check_on_start`).
fn check_updates_later(shell: &Handle) {
    if !shell.borrow().config.update.check_on_start {
        return;
    }
    let tx = shell.borrow().events.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        let result = crate::update::check().map_err(|e| format!("{e:#}"));
        drop(tx.send_blocking(Event::UpdateChecked(result, true)));
    });
}

fn on_update_checked(shell: &Handle, cx: &mut App, result: Result<crate::update::Status, String>, quiet: bool) {
    use crate::update::{Status, VERSION};
    match result {
        Ok(Status::UpToDate) if quiet => {}
        Ok(Status::UpToDate) => notify(shell, cx, t("Обновлений нет", "No updates"), tr!("Snapy {VERSION} — последняя версия", "Snapy {VERSION} is the latest version"), None, false, false),
        Ok(Status::Available { version, installer, page }) => {
            // A click installs it (the installer restarts snapy); without an installer, the page.
            let (detail, action) = match installer {
                Some(url) => (tr!("Snapy {version} · сейчас {VERSION} · нажми, чтобы обновить", "Snapy {version} · now {VERSION} · click to update"), NoticeAction::InstallUpdate(url)),
                None => (tr!("Snapy {version} · сейчас {VERSION}", "Snapy {version} · now {VERSION}"), NoticeAction::OpenUrl(page)),
            };
            notify(shell, cx, t("Есть обновление", "Update available"), detail, Some(action), false, true)
        }
        Err(_) if quiet => {}
        Err(err) => notify(shell, cx, t("Не получилось проверить обновления", "Couldn't check for updates"), err, None, true, false),
    }
}

/// A note in the screen corner; replaces the previous one.
fn notify(shell: &Handle, cx: &mut App, title: &str, detail: String, action: Option<NoticeAction>, error: bool, sticky: bool) {
    let previous = shell.borrow_mut().notice.take();
    if let Some(handle) = previous {
        handle.update(cx, |_, window, _| window.remove_window()).ok();
    }
    let options = notice::options(cx);
    let title = title.to_string();
    let opened = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| Notice::new(window, cx, title, detail, action, error, sticky));
        cx.subscribe(&view, |_, _: &Dismiss, _| {}).detach();
        view
    });
    match opened {
        Ok(handle) => {
            // The note closes itself: the window removes on `Dismiss`.
            let view = handle.entity(cx).ok();
            if let Some(view) = view {
                cx.subscribe(&view, move |_, _: &Dismiss, cx| {
                    handle.update(cx, |_, window, _| window.remove_window()).ok();
                })
                .detach();
            }
            shell.borrow_mut().notice = Some(handle);
        }
        Err(err) => log::error!("notice: {err:#}"),
    }
}

/// Uploads with the chosen uploader; the link goes to the clipboard.
fn upload_in_background(shell: &Handle, cx: &mut App, name: String, data: crate::transfer::Data) {
    let (uploader, tx) = {
        let s = shell.borrow();
        (s.config.upload.uploader.clone(), s.events.clone())
    };
    match crate::transfer::submit(uploader.clone(), name.clone(), data, move |result| drop(tx.send_blocking(Event::Uploaded(result)))) {
        Ok(()) => notify(shell, cx, t("Загружаю…", "Uploading…"), format!("{name} → {uploader}"), None, false, true),
        Err(e) => notify(shell, cx, t("Не загрузилось", "Upload failed"), format!("{e:#}"), None, true, false),
    }
}

fn show_history(shell: &Handle, cx: &mut App) {
    let existing = shell.borrow().history;
    if let Some(handle) = existing
        && handle.update(cx, |history, window, cx| {
            history.refresh(cx);
            window.activate_window();
        })
        .is_ok()
    {
        return;
    }
    let options = window_options(cx, t("Snapy — история", "Snapy — history"), size(px(1000.0), px(700.0)), size(px(520.0), px(360.0)));
    let owner = shell.clone();
    let opened = cx.open_window(options, move |_, cx| {
        let folder = shell.borrow().config.output.folder.clone();
        let view = cx.new(|cx| History::new(folder, cx));
        cx.subscribe(&view, move |_, action: &HistoryAction, cx| on_history_action(&owner, cx, action)).detach();
        view
    });
    match opened {
        Ok(handle) => {
            shell.borrow_mut().history = Some(handle);
            handle.update(cx, |_, window, _| {
                platform::round_corners(window);
                window.activate_window();
            })
            .ok();
        }
        Err(err) => platform::message_box(&tr!("Не получилось открыть историю:
{err:#}", "Couldn't open the history:
{err:#}"), true),
    }
}

fn on_history_action(shell: &Handle, cx: &mut App, action: &HistoryAction) {
    match action {
        HistoryAction::Open(item) => open_history_item(shell, cx, item),
        HistoryAction::OpenFolder => open_captures_folder(shell),
        HistoryAction::Upload(item) => {
            let name = item.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
            let data = if item.kind == history::Kind::Board {
                crate::transfer::Data::Board(item.path.clone())
            } else {
                crate::transfer::Data::File(item.path.clone())
            };
            let name = if item.kind == history::Kind::Board { format!("{}.png", name.trim_end_matches(".snapy")) } else { name };
            upload_in_background(shell, cx, name, data);
        }
        HistoryAction::Copy(item) => {
            let (item, ticket) = (item.clone(), crate::output::clipboard_request());
            crate::jobs::disk(move || {
                let result = history::picture(&item).and_then(|image| crate::output::clipboard_write(ticket, || crate::output::copy_image(&image)));
                if let Err(e) = result {
                    platform::message_box_async(tr!("Не удалось скопировать: {e:#}", "Couldn't copy: {e:#}"), true);
                }
            });
        }
    }
}

/// The tray menu needs a moment to fade out before the screen is frozen.
/// One countdown at a time.
static COUNTING_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Counts `seconds` down in a small pill (hidden from the capture; a click or
/// Esc cancels), then captures as `mode` — the region picker for a region.
fn capture_delayed(shell: &Handle, cx: &mut App, mode: CaptureMode, seconds: u32) {
    use std::sync::atomic::Ordering;
    use crate::views::countdown::{self, Countdown, CountdownOut};
    if COUNTING_DOWN.swap(true, Ordering::SeqCst) {
        return;
    }
    let owner = shell.clone();
    let opened = cx.open_window(countdown::options(), move |window, cx| {
        let me = window.window_handle();
        let view = cx.new(|cx| Countdown::new(window, cx, seconds));
        cx.subscribe(&view, move |_, out: &CountdownOut, cx| {
            COUNTING_DOWN.store(false, Ordering::SeqCst);
            let done = matches!(out, CountdownOut::Done);
            let shell = owner.clone();
            cx.defer(move |cx| {
                me.update(cx, |_, window, _| window.remove_window()).ok();
                if done {
                    // A moment for the pill to leave the screen (it is not captured anyway).
                    capture_later(&shell, cx, mode, 120);
                }
            });
        })
        .detach();
        view
    });
    if let Err(err) = opened {
        COUNTING_DOWN.store(false, Ordering::SeqCst);
        log::error!("countdown: {err:#}");
        capture(shell, cx, mode);
    }
}

fn capture_later(shell: &Handle, cx: &mut App, mode: CaptureMode, delay_ms: u64) {
    let shell = shell.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(delay_ms)).await;
        cx.update(move |cx| capture(&shell, cx, mode)).ok();
    })
    .detach();
}

fn capture(shell: &Handle, cx: &mut App, mode: CaptureMode) {
    log::info!("capture {mode:?}");
    if mode == CaptureMode::Board {
        open_board(shell, cx, Vec::new());
        return;
    }
    if mode == CaptureMode::Draw {
        toggle_draw(shell, cx);
        return;
    }
    if mode == CaptureMode::ClicksBack {
        clicks_back(shell, cx);
        return;
    }
    if mode == CaptureMode::Record {
        let recording = shell.borrow().recording.as_ref().map(|r| r.stop());
        if recording.is_some() {
            return;
        }
    }
    let open = shell.borrow().overlay;
    if let Some(handle) = open
        && handle.update(cx, |_, _, _| ()).is_ok()
    {
        return;
    }
    let (with_cursor, last_region) = {
        let s = shell.borrow();
        (s.config.capture.show_cursor && matches!(mode, CaptureMode::Fullscreen | CaptureMode::ActiveWindow), s.last_region)
    };
    let capture = match Capture::take(with_cursor, &[]) {
        Ok(capture) => capture,
        Err(err) => {
            log::error!("capture failed: {err:#}");
            platform::message_box(&tr!("Не получилось снять экран:\n{err:#}", "Couldn't capture the screen:\n{err:#}"), true);
            return;
        }
    };
    let full = capture.full();
    let rect = match mode {
        CaptureMode::Region | CaptureMode::Window | CaptureMode::Draw | CaptureMode::Record | CaptureMode::Board | CaptureMode::Color | CaptureMode::Text | CaptureMode::Pin | CaptureMode::Scroll => None,
        CaptureMode::ClicksBack => None,
        CaptureMode::Fullscreen => Some(full),
        CaptureMode::ActiveWindow => Some(capture.foreground.map_or(full, |r| capture.to_image_rect(r))),
        CaptureMode::LastRegion => last_region.map(|r| capture.to_image_rect(r)),
    };
    match rect {
        // PrtSc and the last region are quick grabs: clipboard and disk, no editor.
        Some(rect) => {
            if let Some(shot) = capture.shot(rect) {
                finish_capture(shell, cx, shot, mode == CaptureMode::ActiveWindow);
            }
        }
        None => {
            let purpose = match mode {
                CaptureMode::Window => OverlayMode::Window,
                CaptureMode::Record => OverlayMode::Record,
                CaptureMode::Color => OverlayMode::Color,
                CaptureMode::Text => OverlayMode::Text,
                CaptureMode::Pin => OverlayMode::Pin,
                CaptureMode::Scroll => OverlayMode::Scroll,
                _ => OverlayMode::Region,
            };
            open_overlay(shell, cx, capture, purpose);
        }
    }
}

fn open_overlay(shell: &Handle, cx: &mut App, capture: Capture, mode: OverlayMode) {
    let magnifier = shell.borrow().config.capture.magnifier;
    let bounds = capture.bounds;
    let capture = std::sync::Arc::new(capture);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(bounds.x0 as f32), px(bounds.y0 as f32)), size(px(100.0), px(100.0))))),
        titlebar: None,
        kind: gpui::WindowKind::PopUp,
        focus: true,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let owner = shell.clone();
    let opened = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| Overlay::new(window, cx, capture, mode, magnifier));
        cx.subscribe(&view, move |view, _: &Finished, cx| on_overlay_finished(&owner, cx, view)).detach();
        view
    });
    match opened {
        Ok(handle) => shell.borrow_mut().overlay = Some(handle),
        Err(err) => platform::message_box(&tr!("Не получилось открыть выбор области:\n{err:#}", "Couldn't open the region picker:\n{err:#}"), true),
    }
}

fn on_overlay_finished(shell: &Handle, cx: &mut App, view: gpui::Entity<Overlay>) {
    let Some((result, mode, capture)) = view.update(cx, |overlay, _| overlay.finish()) else { return };
    let handle = shell.borrow_mut().overlay.take();
    if let Some(handle) = handle {
        // Removing the window from inside its own event would re-enter it: do it a tick later.
        cx.spawn(async move |cx| {
            cx.update(|cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            })
            .ok();
        })
        .detach();
    }
    match result {
        OverlayResult::Region(rect) if mode == OverlayMode::Record => {
            let rect = rect.intersect(&capture.full());
            if !rect.is_empty() {
                start_recording(shell, cx, capture.to_screen_rect(rect));
            }
        }
        OverlayResult::Region(rect) if mode == OverlayMode::Scroll => start_scroll_capture(shell, cx, &capture, rect),
        OverlayResult::Region(rect) if mode == OverlayMode::Pin => {
            if let Some(shot) = capture.shot(rect) {
                open_pin(shell, cx, shot.image, Some(shot.screen_rect));
            }
        }
        OverlayResult::Region(rect) if matches!(mode, OverlayMode::Text | OverlayMode::Qr) => {
            if let Some(shot) = capture.shot(rect) {
                read_region(shell, cx, shot.image, mode == OverlayMode::Qr);
            }
        }
        OverlayResult::Region(rect) if rect.width() >= 2 && rect.height() >= 2 => {
            if let Some(shot) = capture.shot(rect) {
                shell.borrow_mut().last_region = Some(shot.screen_rect);
                // Region grabs (Ctrl+PrtSc) go straight to the clipboard; picking a window edits it.
                finish_capture(shell, cx, shot, mode == OverlayMode::Window);
            }
        }
        OverlayResult::Color { rgb, at } => picked_color(shell, cx, rgb, at),
        _ => {}
    }
}

/// After-capture pipeline: clipboard, disk + history, editor (if `editor` and enabled).
fn finish_capture(shell: &Handle, cx: &mut App, shot: Shot, editor: bool) {
    let (config, tx) = {
        let s = shell.borrow();
        (s.config.clone(), s.events.clone())
    };
    if config.capture.sound {
        crate::sound::shutter();
    }
    let after = config.after_capture.clone();
    if after.copy_to_clipboard {
        let image = shot.image.clone();
        let ticket = output::clipboard_request();
        crate::jobs::disk(move || {
            if let Err(err) = output::clipboard_write(ticket, || output::copy_image(&image)) {
                log::error!("clipboard: {err:#}");
            }
        });
    }
    let mut output_path = None;
    if after.save_to_file {
        let path = match output::reserve_path(output::capture_path(&config.output, shot.taken_at)) {
            Ok(path) => path,
            Err(e) => {
                platform::message_box(&tr!("Не удалось создать файл снимка: {e:#}", "Couldn't create the capture file: {e:#}"), true);
                return;
            }
        };
        let image = shot.image.clone();
        let path2 = path.clone();
        crate::jobs::disk(move || {
            let result = output::save_image(&path2, &image).map_err(|e| tr!("Снимок не сохранён: {e:#}", "Capture not saved: {e:#}"));
            if let Err(e) = &result {
                log::error!("{e}");
                output::discard_reserved(&path2);
            }
            drop(tx.send_blocking(Event::Saved { result }));
        });
        output_path = Some(path);
    }
    if after.upload {
        let name = format!("{}.png", output::file_stem(&config.output, shot.taken_at));
        upload_in_background(shell, cx, name, crate::transfer::Data::Image(shot.image.clone()));
    }
    if after.open_editor && editor {
        let near = shot.screen_rect;
        let source = Source { image: shot.image, scale: shot.scale, created: shot.taken_at, output: output_path, document: None, screen: None };
        open_editor(shell, cx, source, Some(near));
    }
    // The screenshot and its PNG stay in the allocator's pages after the saves finish.
    platform::trim_working_set();
}

fn start_recording(shell: &Handle, cx: &mut App, rect: IRect) {
    let (config, tx) = {
        let s = shell.borrow();
        (s.config.clone(), s.events.clone())
    };
    let path = output::video_path(&config.output, chrono::Local::now()).with_extension(config.recording.format.extension());
    let path = match output::reserve_path(path) {
        Ok(path) => path,
        Err(e) => {
            notify(shell, cx, t("Запись не началась", "Recording didn't start"), format!("{e:#}"), None, true, false);
            return;
        }
    };
    let recording = match Recording::start(rect, path.clone(), &config.recording, move |finished| drop(tx.send_blocking(Event::RecordingFinished(finished)))) {
        Ok(recording) => recording,
        Err(err) => {
            output::discard_reserved(&path);
            notify(shell, cx, t("Запись не началась", "Recording didn't start"), format!("{err:#}"), None, true, false);
            return;
        }
    };
    let control = recording.control();
    let opened = cx.open_window(crate::views::recorder::options(), move |window, cx| cx.new(|cx| Recorder::new(window, cx, control, rect)));
    let mut s = shell.borrow_mut();
    match opened {
        Ok(handle) => s.recorder = Some(handle),
        Err(err) => log::error!("recording panel: {err:#}"),
    }
    s.recording = Some(recording);
    if let Some(tray) = &s.tray {
        tray.set_recording(true);
    }
}

fn refresh_history(shell: &Handle, cx: &mut App) {
    let history = shell.borrow().history;
    if let Some(handle) = history {
        handle.update(cx, |history, _, cx| history.refresh(cx)).ok();
    }
}

fn on_recording_finished(shell: &Handle, cx: &mut App, finished: RecordingDone) {
    let (recording, recorder) = {
        let mut s = shell.borrow_mut();
        if let Some(tray) = &s.tray {
            tray.set_recording(false);
        }
        (s.recording.take(), s.recorder.take())
    };
    if let Some(recording) = recording {
        recording.finish();
    }
    if let Some(handle) = recorder {
        handle.update(cx, |_, window, _| window.remove_window()).ok();
    }
    match finished {
        RecordingDone::Saved { path, seconds } => {
            refresh_history(shell, cx);
            let after = shell.borrow().config.after_capture.clone();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut copied = false;
            if after.copy_to_clipboard {
                let ticket = output::clipboard_request();
                match output::clipboard_write(ticket, || output::copy_file(&path)) {
                    Ok(result) => copied = result,
                    Err(err) => log::error!("copying the video: {err:#}"),
                }
            }
            if after.upload {
                upload_in_background(shell, cx, name, crate::transfer::Data::File(path));
                return;
            }
            let s = seconds.round() as u64;
            let copied = if copied { t(" · файл в буфере", " · file on the clipboard") } else { "" };
            let detail = format!("{}:{:02}{copied} · {}", s / 60, s % 60, name);
            notify(shell, cx, t("Запись сохранена", "Recording saved"), detail, Some(NoticeAction::ShowFile(path)), false, false);
        }
        RecordingDone::Discarded => {}
        RecordingDone::Failed(err) => notify(shell, cx, t("Запись не удалась", "Recording failed"), err, None, true, false),
    }
}

// ---------------------------------------------------------------------------- colour picker

/// A colour came off the screen: its hex goes to the clipboard and the picker window shows it.
/// Reads the text (or the QR code) of a picked region in the background,
/// copies it and says what it was.
fn read_region(shell: &Handle, cx: &mut App, image: Arc<image::RgbaImage>, qr: bool) {
    let shell = shell.clone();
    let ticket = output::clipboard_request();
    cx.spawn(async move |cx| {
        let read = cx
            .background_spawn(async move {
                let found = if qr { crate::ocr::one_qr(&image) } else { crate::ocr::text(&image) };
                found.and_then(|text| {
                    if !text.trim().is_empty() {
                        output::clipboard_write(ticket, || output::copy_text(&text))?;
                    }
                    Ok(text)
                })
            })
            .await;
        cx.update(|cx| {
            match read {
                Ok(text) if text.trim().is_empty() => notify(&shell, cx, t("Текст не найден", "No text found"), String::new(), None, true, false),
                Ok(text) => {
                    let url = (text.starts_with("http://") || text.starts_with("https://")).then(|| NoticeAction::OpenUrl(text.clone()));
                    let title = if qr { t("QR скопирован", "QR copied") } else { t("Текст скопирован", "Text copied") };
                    let preview: String = text.lines().next().unwrap_or_default().chars().take(120).collect();
                    notify(&shell, cx, title, preview, url, false, false);
                }
                Err(e) => notify(&shell, cx, if qr { t("QR не прочитан", "QR not read") } else { t("Текст не прочитан", "Text not read") }, format!("{e:#}"), None, true, false),
            }
        })
        .ok();
    })
    .detach();
}

/// A long screenshot: once the region picker is gone, the window under the
/// rect is scrolled and the grabs stitched off the UI thread
/// (`capture::scroll`); the picture then goes the usual way.
fn start_scroll_capture(shell: &Handle, cx: &mut App, capture: &crate::capture::Capture, rect: IRect) {
    let rect = rect.intersect(&capture.full());
    if rect.width() < 16 || rect.height() < 16 {
        return;
    }
    let screen_rect = capture.to_screen_rect(rect);
    let (mx, my) = screen_rect.center();
    let scale = capture.monitor_at(mx, my).map_or(1.0, |m| m.scale);
    let max_height = shell.borrow().config.capture.scroll_max_height;
    notify(shell, cx, t("Длинный скрин: прокручиваю…", "Long screenshot: scrolling…"), t("Esc — стоп", "Esc — stop").into(), None, false, true);
    // The note may sit over the region: keep it out of the grabs.
    let note = shell.borrow().notice;
    if let Some(note) = note {
        note.update(cx, |_, window, _| {
            platform::exclude_from_capture(window);
        })
        .ok();
    }
    let shell = shell.clone();
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                // The region picker leaves the screen first.
                std::thread::sleep(Duration::from_millis(250));
                let stop = std::sync::atomic::AtomicBool::new(false);
                crate::capture::scroll::capture(screen_rect, max_height, &stop)
            })
            .await;
        cx.update(|cx| {
            let note = shell.borrow_mut().notice.take();
            if let Some(note) = note {
                note.update(cx, |_, window, _| window.remove_window()).ok();
            }
            match result {
                Ok((mut image, reason)) => {
                    // The grabs are BGRA, like the screen capture.
                    for px in image.pixels_mut() {
                        px.0.swap(0, 2);
                    }
                    log::info!("long screenshot {}x{} ({reason:?})", image.width(), image.height());
                    let shot = crate::capture::Shot { image: Arc::new(image), scale, screen_rect, taken_at: chrono::Local::now() };
                    finish_capture(&shell, cx, shot, false);
                }
                Err(err) => notify(&shell, cx, t("Длинный скрин не получился", "Long screenshot failed"), format!("{err:#}"), None, true, false),
            }
        })
        .ok();
    })
    .detach();
}

fn picked_color(shell: &Handle, cx: &mut App, rgb: [u8; 3], at: (i32, i32)) {
    let hex = crate::views::color::hex(rgb);
    let ticket = output::clipboard_request();
    let copied = match output::clipboard_write(ticket, || output::copy_text(&hex)) {
        Ok(copied) => copied,
        Err(err) => {
            log::error!("copy colour: {err:#}");
            false
        }
    };
    let (recent, existing) = {
        let mut s = shell.borrow_mut();
        s.colors.retain(|c| *c != rgb);
        s.colors.insert(0, rgb);
        s.colors.truncate(12);
        (s.colors.clone(), s.color)
    };
    if let Some(handle) = existing {
        let recent = recent.clone();
        let shown = handle.update(cx, |picker, window, cx| {
            picker.set_color(rgb, recent, copied, cx);
            window.activate_window();
        });
        if shown.is_ok() {
            return;
        }
    }
    // Beside the picked point, inside its monitor.
    let monitors = crate::capture::monitors::enumerate();
    let monitor = crate::capture::monitors::at(&monitors, at.0, at.1).copied();
    let scale = monitor.map_or(1.0, |m| m.scale) as f64;
    let work = monitor.map_or(IRect::new(0, 0, 1280, 800), |m| m.work);
    let (w, h) = (340.0, (600.0_f64).min(work.height() as f64 * 0.92 / scale));
    let gap = 24.0 * scale;
    let mut x = at.0 as f64 + gap;
    if x + w * scale > work.x1 as f64 {
        x = at.0 as f64 - gap - w * scale;
    }
    let y = (at.1 as f64 - 60.0 * scale).clamp(work.y0 as f64, (work.y1 as f64 - h * scale).max(work.y0 as f64));
    let mut options = window_options(cx, t("Snapy — цвет", "Snapy — colour"), size(px(w as f32), px(h as f32)), size(px(300.0), px(360.0)));
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(gpui::point(px((x / scale) as f32), px((y / scale) as f32)), size(px(w as f32), px(h as f32)))));
    let owner = shell.clone();
    let opened = cx.open_window(options, move |_, cx| {
        let view = cx.new(|cx| ColorPicker::new(rgb, recent, copied, cx));
        cx.subscribe(&view, move |_, action: &ColorAction, cx| match action {
            ColorAction::PickAgain => pick_color_again(&owner, cx),
        })
        .detach();
        view
    });
    match opened {
        Ok(handle) => {
            shell.borrow_mut().color = Some(handle);
            handle.update(cx, |_, window, _| {
                platform::round_corners(window);
                window.activate_window();
            })
            .ok();
        }
        Err(err) => log::error!("colour picker: {err:#}"),
    }
}

/// The picker's pipette: the window gets out of the way, then the screen freezes again.
fn pick_color_again(shell: &Handle, cx: &mut App) {
    let handle = shell.borrow_mut().color.take();
    if let Some(handle) = handle {
        // Removing the window from inside its own event would re-enter it: a tick later.
        cx.spawn(async move |cx| {
            cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window()).ok()).ok();
        })
        .detach();
    }
    capture_later(shell, cx, CaptureMode::Color, 200);
}

// ---------------------------------------------------------------------------- editors

/// Opens the editor on `source`; an already open project just comes to the front.
fn open_editor(shell: &Handle, cx: &mut App, source: Source, near: Option<IRect>) -> Option<WindowHandle<EditorView>> {
    if let Some(path) = &source.output {
        let open: Vec<WindowHandle<EditorView>> = shell.borrow().editors.values().copied().collect();
        for handle in open {
            let same = handle.update(cx, |view, window, _| {
                let same = view.editor.output.as_ref() == Some(path);
                if same {
                    window.activate_window();
                }
                same
            });
            if same.is_ok_and(|s| s) {
                return Some(handle);
            }
        }
    }
    let (config, tx, key) = {
        let mut s = shell.borrow_mut();
        let key = s.next_editor;
        s.next_editor += 1;
        (s.config.clone(), s.events.clone(), key)
    };
    let board = source.document.as_ref().is_some_and(|d| d.board);
    let monitors = crate::capture::monitors::enumerate();
    let (mx, my) = near.map(|r| r.center()).unwrap_or_else(|| monitors.first().map_or((0, 0), |m| m.rect.center()));
    let monitor = crate::capture::monitors::at(&monitors, mx, my).copied();
    let scale = monitor.map_or(1.0, |m| m.scale) as f64;
    let work = monitor.map_or(IRect::new(0, 0, 1280, 800), |m| m.work);
    // A board gets a roomy window; a picture a window around it.
    let (w, h) = if board { (1600.0 * scale, 1000.0 * scale) } else { (source.image.width() as f64, source.image.height() as f64) };
    let max_w = work.width() as f64 * 0.92 / scale;
    let max_h = work.height() as f64 * 0.92 / scale;
    let wanted_w = w / scale + 72.0 + 20.0 + 32.0;
    let wanted_h = h / scale + 76.0 + 56.0 + 32.0 + 36.0;
    // A board, or a picture that would fill the screen anyway, opens maximized
    // instead of as a window stretched to the screen's edges.
    let maximized = board || wanted_w >= max_w || wanted_h >= max_h;
    // 1040 fits the style bar, the action bar and the caption pill in one row.
    let width = wanted_w.clamp(1040.0_f64.min(max_w), max_w);
    let height = wanted_h.clamp(780.0_f64.min(max_h), max_h);
    let x = (work.x0 as f64 + (work.width() as f64 - width * scale) / 2.0) / scale;
    let y = (work.y0 as f64 + (work.height() as f64 - height * scale) / 2.0) / scale;
    let mut options = window_options(cx, "snapy", size(px(width as f32), px(height as f32)), size(px(900.0), px(700.0)));
    let bounds = Bounds::new(gpui::point(px(x as f32), px(y as f32)), size(px(width as f32), px(height as f32)));
    options.window_bounds = Some(if maximized { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) });
    let offscreen = platform::offscreen_tests();
    if offscreen {
        // Created hidden, then parked off the screen (gpui pulls an off-screen
        // origin back onto a monitor) and shown there.
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(0.0), px(0.0)), size(px(1040.0), px(780.0)))));
        options.focus = false;
        options.show = false;
    }

    let notify: crate::editor::Notify = std::sync::Arc::new(move |event| match event {
        EditorEvent::Uploaded(result) => drop(tx.send_blocking(Event::Uploaded(result))),
        EditorEvent::Saved { revision, sequence, path, model_saved, result } => {
            drop(tx.send_blocking(Event::EditorSaved { key, revision, sequence, path, model_saved, result }))
        }
    });
    let editor = Editor::new(source, config.output.clone(), config.upload.clone(), &config.editor, notify);
    let owner = shell.clone();
    let opened = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| EditorView::new(window, cx, editor));
        watch_editor(&owner, cx, &view, key);
        view
    });
    match opened {
        Ok(handle) => {
            shell.borrow_mut().editors.insert(key, handle);
            handle.update(cx, |view, window, _| {
                platform::round_corners(window);
                if offscreen {
                    platform::park_offscreen(window);
                } else {
                    window.activate_window();
                }
                // Debug: `SNAPY_ZOOM=<k>` opens at that zoom (tests can't hold Ctrl).
                if let Some(zoom) = std::env::var("SNAPY_ZOOM").ok().and_then(|z| z.parse::<f32>().ok()) {
                    view.editor.set_zoom(zoom);
                }
            })
            .ok();
            Some(handle)
        }
        Err(err) => {
            platform::message_box(&tr!("Не получилось открыть редактор:\n{err:#}", "Couldn't open the editor:\n{err:#}"), true);
            None
        }
    }
}

/// Routes an editor window's messages to the shell; a closed one leaves the registry.
fn watch_editor(owner: &Handle, cx: &mut App, view: &gpui::Entity<EditorView>, key: u64) {
    let shell = owner.clone();
    cx.subscribe(view, move |_, out: &EditorOut, cx| match out {
        EditorOut::Presets(presets) => set_presets(&shell, cx, presets.clone()),
        EditorOut::Pin(image) => open_pin(&shell, cx, image.clone(), None),
        EditorOut::Layout(layout) => keep_board_layout(&shell, *layout),
        EditorOut::DrawClosed { live } => {
            let changed = {
                let mut s = shell.borrow_mut();
                s.draw = None;
                match live {
                    Some(live) if *live != s.config.capture.draw_live => {
                        s.config.capture.draw_live = *live;
                        Some(s.config.clone())
                    }
                    _ => None,
                }
            };
            if let Some(config) = changed
                && let Err(err) = config.save()
            {
                log::error!("saving settings: {err:#}");
            }
        }
    })
    .detach();
    let shell = owner.clone();
    cx.observe_release(view, move |_, cx| {
        // Released inside gpui's effect flush: touch the shell a tick later.
        cx.defer(move |_| {
            let Ok(mut s) = shell.try_borrow_mut() else {
                log::warn!("editor {key} closed while the shell was busy");
                return;
            };
            if let Some(handle) = s.editors.remove(&key)
                && s.draw == Some(handle)
            {
                s.draw = None;
            }
        });
    })
    .detach();
}

/// An editor saved or removed a style: the config and every open editor get it.
/// Board panels were arranged (None: reset): kept in the config for every
/// board, also after a restart. Other open boards keep their places until reopened.
fn keep_board_layout(shell: &Handle, layout: Option<crate::editor::panels::Layout>) {
    crate::editor::panels::restore(layout);
    let config = {
        let mut s = shell.borrow_mut();
        s.config.editor.board_layout = layout;
        s.config.clone()
    };
    if let Err(err) = config.save() {
        platform::message_box_async(tr!("Настройки не сохранены: {err:#}", "Settings not saved: {err:#}"), true);
    }
}

fn set_presets(shell: &Handle, cx: &mut App, presets: Vec<crate::editor::document::StylePreset>) {
    let (config, editors) = {
        let mut s = shell.borrow_mut();
        s.config.editor.presets = presets;
        (s.config.clone(), s.editors.values().copied().collect::<Vec<_>>())
    };
    if let Err(err) = config.save() {
        platform::message_box_async(tr!("Настройки не сохранены: {err:#}", "Settings not saved: {err:#}"), true);
    }
    for handle in editors {
        handle.update(cx, |view, _, cx| {
            view.editor.config_changed(&config.output, &config.upload, &config.editor);
            cx.notify();
        })
        .ok();
    }
    let history = shell.borrow().history;
    if let Some(handle) = history {
        let folder = config.output.folder.clone();
        handle.update(cx, |history, _, cx| history.set_folder(folder, cx)).ok();
    }
}

/// A new board in its own window, with `images` already on it.
fn open_board(shell: &Handle, cx: &mut App, images: Vec<image::RgbaImage>) -> Option<WindowHandle<EditorView>> {
    let source = Source {
        image: Arc::new(image::RgbaImage::new(1, 1)),
        scale: 1.0,
        created: chrono::Local::now(),
        output: None,
        document: Some(Document::new_board(1.0)),
        screen: None,
    };
    let handle = open_editor(shell, cx, source, None)?;
    handle
        .update(cx, |view, _, cx| {
            view.editor.add_images(images);
            cx.notify();
        })
        .ok();
    Some(handle)
}

// ---------------------------------------------------------------------------- pins

/// Pins `image` on top of the screen: over `at` (physical screen rect where
/// the picture was, e.g. a region capture) at 100%, else at the cursor.
pub(crate) fn open_pin(shell: &Handle, cx: &mut App, image: Arc<image::RgbaImage>, at: Option<IRect>) {
    let cursor = platform::cursor_pos();
    let monitors = crate::capture::monitors::enumerate();
    let monitor = crate::capture::monitors::at(&monitors, cursor.0, cursor.1).map_or(IRect::new(0, 0, 1920, 1080), |m| m.work);
    let (rect, zoom) = crate::views::pin::start_rect(image.dimensions(), at, cursor, monitor);
    let opened = cx.open_window(crate::views::pin::options(rect), move |window, cx| cx.new(|cx| Pin::new(window, cx, image, rect, zoom)));
    let handle = match opened {
        Ok(handle) => handle,
        Err(err) => return log::error!("pin: {err:#}"),
    };
    shell.borrow_mut().pins.push(handle);
    if let Ok(view) = handle.entity(cx) {
        let owner = shell.clone();
        cx.subscribe(&view, move |_, event: &PinEvent, cx| match event {
            PinEvent::ToBoard(image) => send_to_board(&owner, cx, image.clone()),
            PinEvent::CloseAll => close_pins(&owner, cx),
            PinEvent::Closed => owner.borrow_mut().pins.retain(|h| *h != handle),
        })
        .detach();
    }
}

/// Closes every pin.
pub(crate) fn close_pins(shell: &Handle, cx: &mut App) {
    let pins = std::mem::take(&mut shell.borrow_mut().pins);
    for handle in pins {
        handle.update(cx, |pin, _, cx| pin.close(cx)).ok();
    }
}

/// Clicks reach the pins and the reference boards again (they let clicks
/// through and cannot be clicked to turn that off).
pub(crate) fn clicks_back(shell: &Handle, cx: &mut App) {
    let (pins, editors): (Vec<_>, Vec<_>) = {
        let s = shell.borrow();
        (s.pins.clone(), s.editors.values().copied().collect())
    };
    for handle in pins {
        handle.update(cx, |pin, _, cx| pin.set_through(false, cx)).ok();
    }
    for handle in editors {
        handle.update(cx, |view, window, cx| view.set_click_through(false, window, cx)).ok();
    }
}

/// Puts `image` on the newest open board (one in reference mode first), or
/// on a new board in reference mode.
pub(crate) fn send_to_board(shell: &Handle, cx: &mut App, image: Arc<image::RgbaImage>) {
    let mut editors: Vec<(u64, WindowHandle<EditorView>)> = shell.borrow().editors.iter().map(|(k, h)| (*k, *h)).collect();
    editors.sort_by_key(|(k, _)| std::cmp::Reverse(*k));
    let boards: Vec<(WindowHandle<EditorView>, bool)> = editors
        .into_iter()
        .filter_map(|(_, h)| h.update(cx, |view, _, _| view.editor.doc.board.then(|| view.reference())).ok().flatten().map(|r| (h, r)))
        .collect();
    let target = boards.iter().find(|(_, r)| *r).or(boards.first()).map(|(h, _)| *h);
    let picture = (*image).clone();
    match target {
        Some(handle) => {
            handle
                .update(cx, |view, window, cx| {
                    view.editor.add_images(vec![picture]);
                    window.activate_window();
                    cx.notify();
                })
                .ok();
        }
        None => {
            if let Some(handle) = open_board(shell, cx, vec![picture]) {
                handle.update(cx, |view, window, cx| view.set_reference(true, window, cx)).ok();
            }
        }
    }
}

/// Opened pictures (tray, "open with", drag onto history) go onto a new board.
fn open_file(shell: &Handle, cx: &mut App, path: std::path::PathBuf) {
    if crate::board_file::is_board_file(&path) {
        match crate::board_file::load(&path) {
            Ok(project) => {
                history::remember_board(&path);
                let source = Source {
                    image: Arc::new(image::RgbaImage::new(1, 1)),
                    scale: project.document.scale,
                    created: project.created,
                    output: Some(path),
                    document: Some(project.document),
                    screen: None,
                };
                open_editor(shell, cx, source, None);
            }
            Err(err) => platform::message_box(&tr!("Не получилось открыть доску {}:\n{err:#}", "Couldn't open the board {}:\n{err:#}", path.display()), true),
        }
        return;
    }
    match image::open(&path) {
        Ok(img) => {
            open_board(shell, cx, vec![img.to_rgba8()]);
        }
        Err(err) => platform::message_box(&tr!("Не получилось открыть {}:\n{err}", "Couldn't open {}:\n{err}", path.display()), true),
    }
}

/// Opens a history entry: a picture in the editor (with its layers when they
/// were kept), a board on its board, a recording in the player.
fn open_history_item(shell: &Handle, cx: &mut App, item: &history::Item) {
    match item.kind {
        history::Kind::Video => platform::open_path(&item.path),
        history::Kind::Board => open_file(shell, cx, item.path.clone()),
        history::Kind::Picture => {
            let opened = if item.layers {
                history::load_layers(&item.path).map(|(project, image)| (image, Some(project.document), project.created))
            } else {
                image::open(&item.path).map(|img| (img.to_rgba8(), None, item.modified)).map_err(anyhow::Error::from)
            };
            match opened {
                Ok((image, document, created)) => {
                    let scale = document.as_ref().map_or(1.0, |d| d.scale);
                    let source = Source { image: Arc::new(image), scale, created, output: Some(item.path.clone()), document, screen: None };
                    open_editor(shell, cx, source, None);
                }
                Err(err) => platform::message_box(&tr!("Не получилось открыть {}:
{err:#}", "Couldn't open {}:
{err:#}", item.path.display()), true),
            }
        }
    }
}

/// Shift+PrtSc: the whole desktop becomes a canvas; pressing it again closes it.
fn toggle_draw(shell: &Handle, cx: &mut App) {
    let open = shell.borrow().draw;
    if let Some(handle) = open {
        if handle.update(cx, |view, window, cx| view.close_window(window, cx)).is_ok() {
            return;
        }
        shell.borrow_mut().draw = None;
    }
    if shell.borrow().overlay.is_some() {
        return;
    }
    let (config, tx, key) = {
        let mut s = shell.borrow_mut();
        let key = s.next_editor;
        s.next_editor += 1;
        (s.config.clone(), s.events.clone(), key)
    };
    let bounds = crate::capture::screen::virtual_screen();
    let monitors = crate::capture::monitors::enumerate();
    let mut cursor = windows::Win32::Foundation::POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut cursor);
    }
    let monitor = crate::capture::monitors::at(&monitors, cursor.x, cursor.y).copied();
    let monitor_rect = monitor.map_or(bounds, |m| m.rect);
    let (w, h) = (bounds.width().max(1) as u32, bounds.height().max(1) as u32);
    let live = config.capture.draw_live;
    // A still frame is grabbed before the window exists, so it is not in the picture.
    let frozen = if live { None } else { crate::capture::screen::capture_rect(bounds, false).ok() };
    let image = frozen.unwrap_or_else(|| image::RgbaImage::new(w, h));
    let source = Source {
        image: Arc::new(image),
        scale: monitor.map_or(1.0, |m| m.scale),
        created: chrono::Local::now(),
        output: None,
        document: None,
        screen: Some(crate::editor::ScreenMode { live, bounds, hwnd: 0, can_live: true }),
    };
    let notify: crate::editor::Notify = std::sync::Arc::new(move |event| match event {
        EditorEvent::Uploaded(result) => drop(tx.send_blocking(Event::Uploaded(result))),
        EditorEvent::Saved { revision, sequence, path, model_saved, result } => {
            drop(tx.send_blocking(Event::EditorSaved { key, revision, sequence, path, model_saved, result }))
        }
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(bounds.x0 as f32), px(bounds.y0 as f32)), size(px(100.0), px(100.0))))),
        titlebar: None,
        kind: gpui::WindowKind::PopUp,
        focus: true,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let owner = shell.clone();
    let opened = cx.open_window(options, move |window, cx| {
        crate::platform::disable_transitions(window);
        crate::platform::place_topmost(window, bounds);
        let mut source = source;
        if let Some(screen) = &mut source.screen {
            screen.hwnd = crate::platform::raw_hwnd(window);
        }
        let editor = Editor::new(source, config.output.clone(), config.upload.clone(), &config.editor, notify);
        let view = cx.new(|cx| EditorView::new(window, cx, editor));
        watch_editor(&owner, cx, &view, key);
        view
    });
    let handle = match opened {
        Ok(handle) => handle,
        Err(err) => {
            platform::message_box(&tr!("Не получилось открыть рисование:\n{err:#}", "Couldn't open drawing:\n{err:#}"), true);
            return;
        }
    };
    shell.borrow_mut().draw = Some(handle);
    shell.borrow_mut().editors.insert(key, handle);
    let draw_hwnd = handle.update(cx, |view, window, _| {
        let _ = view;
        crate::platform::raw_hwnd(window)
    });
    // The toolbars: a window of their own over the monitor, owned by the drawing window.
    if let (Ok(view), Ok(draw_hwnd)) = (handle.entity(cx), draw_hwnd) {
        let chrome_options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(monitor_rect.x0 as f32), px(monitor_rect.y0 as f32)), size(px(100.0), px(100.0))))),
            titlebar: None,
            kind: gpui::WindowKind::PopUp,
            focus: false,
            show: true,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        if let Err(err) = cx.open_window(chrome_options, move |window, cx| cx.new(|cx| ChromeView::new(window, cx, view, draw_hwnd, monitor_rect))) {
            log::warn!("draw toolbars: {err:#}");
        }
    }
    handle.update(cx, |_, window, _| crate::platform::force_foreground(window)).ok();
}

/// Quit once every editor has queued its save and the disk queue is empty.
fn request_exit(shell: &Handle, cx: &mut App) {
    let (editors, tx) = {
        let mut s = shell.borrow_mut();
        if s.exit_pending {
            return;
        }
        s.exit_pending = true;
        (s.editors.values().copied().collect::<Vec<_>>(), s.events.clone())
    };
    for handle in editors {
        handle.update(cx, |view, _, _| view.editor.on_close()).ok();
    }
    if !crate::transfer::is_idle() {
        notify(shell, cx, t("Выйду после загрузки…", "Quitting after the upload…"), String::new(), None, false, true);
    }
    // A save's acknowledgement is sent before its job counts as done, so after
    // the flush every one of them is already queued ahead of `ExitReady`.
    std::thread::spawn(move || {
        crate::jobs::flush();
        crate::transfer::wait_idle();
        drop(tx.send_blocking(Event::ExitReady));
    });
}

fn finish_exit(shell: &Handle, cx: &mut App) {
    let editors: Vec<_> = {
        let mut s = shell.borrow_mut();
        s.exit_pending = false;
        s.editors.values().copied().collect()
    };
    let unsaved: Vec<_> = editors.into_iter().filter(|h| h.update(cx, |view, _, _| view.editor.needs_save()).unwrap_or(false)).collect();
    let recovered = std::mem::take(&mut shell.borrow_mut().recovering);
    if !unsaved.is_empty() && !recovered {
        // A save failed earlier: keep the work as copies in the captures
        // folder, then try quitting again.
        shell.borrow_mut().recovering = true;
        for handle in unsaved {
            handle.update(cx, |view, _, _| view.editor.save_recovery()).ok();
        }
        request_exit(shell, cx);
    } else if !unsaved.is_empty() {
        platform::message_box_async(t("Выход отменён: изменения не сохранились, и копию в папку снимков сохранить тоже не удалось.", "Exit cancelled: the changes were not saved, and a copy in the captures folder could not be saved either.").into(), true);
    } else {
        // A recording in progress is finished into a playable file first.
        let recording = shell.borrow_mut().recording.take();
        if let Some(recording) = recording {
            recording.stop();
            recording.finish();
        }
        cx.quit();
    }
}
