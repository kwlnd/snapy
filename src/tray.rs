use anyhow::Result;
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::config::Hotkeys;
use crate::ui::theme::hotkey_label;
use crate::lang::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Region,
    Fullscreen,
    ActiveWindow,
    PickWindow,
    LastRegion,
    ColorPicker,
    Text,
    Draw,
    Record,
    Board,
    /// Pins and reference boards take clicks again.
    ClicksBack,
    Scroll,
    /// Captures after the delay (`capture.delay_seconds`).
    DelayedRegion,
    DelayedFullscreen,
    DelayedActive,
    /// The delay to count down, in seconds.
    DelaySeconds(u32),
    OpenImage,
    UploadFile,
    /// Index into the uploader list the menu was built with.
    Uploader(usize),
    UploadersFolder,
    History,
    OpenFolder,
    CheckUpdates,
    Settings,
    ReloadSettings,
    ToggleAutostart,
    Exit,
}

const ITEMS: &[(TrayAction, &str)] = &[
    (TrayAction::Region, "region"),
    (TrayAction::Fullscreen, "fullscreen"),
    (TrayAction::ActiveWindow, "active-window"),
    (TrayAction::PickWindow, "pick-window"),
    (TrayAction::LastRegion, "last"),
    (TrayAction::ColorPicker, "color"),
    (TrayAction::Text, "text"),
    (TrayAction::Draw, "draw"),
    (TrayAction::Record, "record"),
    (TrayAction::Board, "board"),
    (TrayAction::ClicksBack, "clicks-back"),
    (TrayAction::Scroll, "scroll"),
    (TrayAction::DelayedRegion, "delay-region"),
    (TrayAction::DelayedFullscreen, "delay-fullscreen"),
    (TrayAction::DelayedActive, "delay-active"),
    (TrayAction::OpenImage, "open"),
    (TrayAction::UploadFile, "upload-file"),
    (TrayAction::UploadersFolder, "uploaders-folder"),
    (TrayAction::History, "history"),
    (TrayAction::OpenFolder, "folder"),
    (TrayAction::CheckUpdates, "updates"),
    (TrayAction::Settings, "settings"),
    (TrayAction::ReloadSettings, "reload"),
    (TrayAction::ToggleAutostart, "autostart"),
    (TrayAction::Exit, "exit"),
];

const UPLOADER_PREFIX: &str = "uploader:";
const DELAY_PREFIX: &str = "delay-s:";
/// The delays the tray offers.
pub const DELAYS: [u32; 3] = [3, 5, 10];

pub struct Tray {
    icon: TrayIcon,
    autostart: CheckMenuItem,
    record: MenuItem,
    record_hotkey: String,
    uploaders: Vec<(String, CheckMenuItem)>,
    /// «Область через N с», «Весь экран…», «Активное окно…».
    delayed: [MenuItem; 3],
    delays: Vec<(u32, CheckMenuItem)>,
}

fn delayed_labels(seconds: u32) -> [String; 3] {
    [
        tr!("Область через {seconds} с", "Region in {seconds} s"),
        tr!("Весь экран через {seconds} с", "Full screen in {seconds} s"),
        tr!("Активное окно через {seconds} с", "Active window in {seconds} s"),
    ]
}

fn label(text: &str, hotkey: &str) -> String {
    if hotkey.trim().is_empty() { text.to_string() } else { format!("{text}\t{}", hotkey_label(hotkey)) }
}

fn icon(recording: bool) -> Option<Icon> {
    let rgba = if recording { crate::icon::recording_rgba(32) } else { crate::icon::rgba(32) };
    Icon::from_rgba(rgba, 32, 32).ok()
}

impl Tray {
    /// `uploaders`: names to choose from; `uploader` is the current one.
    pub fn new(hotkeys: &Hotkeys, autostart: bool, uploaders: &[String], uploader: &str) -> Result<Self> {
        let item = |action: TrayAction, text: String| {
            let id = ITEMS.iter().find(|(a, _)| *a == action).map(|(_, id)| *id).unwrap_or_default();
            MenuItem::with_id(id, text, true, None)
        };
        let region = item(TrayAction::Region, label(t("Снять область", "Capture region"), &hotkeys.region));
        let fullscreen = item(TrayAction::Fullscreen, label(t("Весь экран", "Full screen"), &hotkeys.fullscreen));
        let active = item(TrayAction::ActiveWindow, label(t("Активное окно", "Active window"), &hotkeys.active_window));
        let pick = item(TrayAction::PickWindow, label(t("Выбрать окно", "Pick a window"), &hotkeys.window));
        let last = item(TrayAction::LastRegion, label(t("Прошлая область", "Last region"), &hotkeys.last_region));
        let color = item(TrayAction::ColorPicker, label(t("Пипетка", "Colour picker"), &hotkeys.color));
        let text = item(TrayAction::Text, label(t("Текст с экрана", "Text from the screen"), &hotkeys.text));
        let scroll = item(TrayAction::Scroll, label(t("Длинный скрин", "Long screenshot"), &hotkeys.scroll));
        let draw = item(TrayAction::Draw, label(t("Рисовать на экране", "Draw on screen"), &hotkeys.draw));
        let record = item(TrayAction::Record, label(t("Записать экран", "Record screen"), &hotkeys.record));
        let board = item(TrayAction::Board, label(t("Доска", "Board"), &hotkeys.board));
        let clicks_back = item(TrayAction::ClicksBack, t("Вернуть клики закрепам и доскам", "Clicks back to pins and boards").into());
        let open = item(TrayAction::OpenImage, t("Открыть картинку на доске…", "Open a picture on a board…").into());
        let upload_file = item(TrayAction::UploadFile, t("Загрузить файл…", "Upload a file…").into());
        let history = item(TrayAction::History, t("История", "History").into());
        let folder = item(TrayAction::OpenFolder, t("Папка со скринами", "Captures folder").into());
        let updates = item(TrayAction::CheckUpdates, t("Проверить обновления…", "Check for updates…").into());
        let settings = item(TrayAction::Settings, t("Настройки…", "Settings…").into());
        let reload = item(TrayAction::ReloadSettings, t("Перечитать настройки", "Reload settings").into());
        let autostart = CheckMenuItem::with_id("autostart", t("Запускать вместе с Windows", "Run at Windows startup"), true, autostart, None);
        let exit = item(TrayAction::Exit, t("Выйти", "Exit").into());

        let uploaders: Vec<(String, CheckMenuItem)> = uploaders
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let checked = name.eq_ignore_ascii_case(uploader);
                (name.clone(), CheckMenuItem::with_id(format!("{UPLOADER_PREFIX}{i}"), name, true, checked, None))
            })
            .collect();
        let [l_region, l_full, l_active] = delayed_labels(DELAYS[0]);
        let delayed = [item(TrayAction::DelayedRegion, l_region), item(TrayAction::DelayedFullscreen, l_full), item(TrayAction::DelayedActive, l_active)];
        let delays: Vec<(u32, CheckMenuItem)> =
            DELAYS.iter().map(|&s| (s, CheckMenuItem::with_id(format!("{DELAY_PREFIX}{s}"), tr!("{s} секунд", "{s} seconds"), true, s == DELAYS[0], None))).collect();
        let delay_menu = Submenu::new(t("Снимок с задержкой", "Delayed capture"), true);
        for d in &delayed {
            delay_menu.append(d)?;
        }
        delay_menu.append(&PredefinedMenuItem::separator())?;
        for (_, check) in &delays {
            delay_menu.append(check)?;
        }

        let target = Submenu::new(t("Куда загружать", "Upload to"), true);
        for (_, check) in &uploaders {
            target.append(check)?;
        }
        target.append(&PredefinedMenuItem::separator())?;
        target.append(&item(TrayAction::UploadersFolder, t("Свои загрузчики (.sxcu)…", "Custom uploaders (.sxcu)…").into()))?;

        let menu = Menu::with_items(&[
            &region,
            &fullscreen,
            &active,
            &pick,
            &last,
            &color,
            &text,
            &scroll,
            &delay_menu,
            &PredefinedMenuItem::separator(),
            &draw,
            &record,
            &board,
            &clicks_back,
            &PredefinedMenuItem::separator(),
            &open,
            &upload_file,
            &target,
            &history,
            &folder,
            &PredefinedMenuItem::separator(),
            &settings,
            &reload,
            &autostart,
            &updates,
            &PredefinedMenuItem::separator(),
            &exit,
        ])?;

        let tray = TrayIconBuilder::new()
            .with_tooltip(t("Snapy — клик, чтобы снять область", "Snapy — click to capture a region"))
            .with_icon(icon(false).ok_or_else(|| anyhow::anyhow!("tray icon"))?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        Ok(Self { icon: tray, autostart, record, record_hotkey: hotkeys.record.clone(), uploaders, delayed, delays })
    }

    pub fn action(&self, id: &MenuId) -> Option<TrayAction> {
        if let Some(s) = id.0.strip_prefix(DELAY_PREFIX) {
            return s.parse().ok().map(TrayAction::DelaySeconds);
        }
        if let Some(i) = id.0.strip_prefix(UPLOADER_PREFIX) {
            return i.parse().ok().filter(|i| *i < self.uploaders.len()).map(TrayAction::Uploader);
        }
        ITEMS.iter().find(|(_, s)| id.0 == *s).map(|(a, _)| *a)
    }

    pub fn uploader_name(&self, index: usize) -> Option<&str> {
        self.uploaders.get(index).map(|(name, _)| name.as_str())
    }

    pub fn set_uploader(&self, name: &str) {
        for (n, check) in &self.uploaders {
            check.set_checked(n.eq_ignore_ascii_case(name));
        }
    }

    /// Shows the delay in the delayed-capture items and ticks it.
    pub fn set_delay(&self, seconds: u32) {
        for (item, text) in self.delayed.iter().zip(delayed_labels(seconds)) {
            item.set_text(text);
        }
        for (s, check) in &self.delays {
            check.set_checked(*s == seconds);
        }
    }

    pub fn set_autostart_checked(&self, checked: bool) {
        self.autostart.set_checked(checked);
    }

    /// Recording shows as a red dot on the icon; the menu item stops it.
    pub fn set_recording(&self, recording: bool) {
        let text = if recording { t("Остановить запись", "Stop recording") } else { t("Записать экран", "Record screen") };
        self.record.set_text(label(text, &self.record_hotkey));
        let _ = self.icon.set_icon(icon(recording));
        let tip = if recording { t("Snapy — идёт запись", "Snapy — recording") } else { t("Snapy — клик, чтобы снять область", "Snapy — click to capture a region") };
        let _ = self.icon.set_tooltip(Some(tip));
    }
}
