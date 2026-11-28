//! User configuration stored as TOML in `%APPDATA%\Snapy\config.toml`.

use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Bumped when defaults change in a way old files must be migrated to.
pub const CONFIG_VERSION: u32 = 6;

fn legacy_version() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(default = "legacy_version")]
    pub version: u32,
    /// Interface language: `auto` (from Windows), `ru` or `en`.
    pub language: crate::lang::Language,
    pub hotkeys: Hotkeys,
    pub capture: Capture,
    pub after_capture: AfterCapture,
    pub output: Output,
    pub upload: Upload,
    pub recording: Recording,
    pub editor: Editor,
    pub update: Update,
}

/// Updates from GitHub releases (see `update.rs`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Update {
    /// Look for a newer version quietly a little after snapy starts.
    pub check_on_start: bool,
}

impl Default for Update {
    fn default() -> Self {
        Self { check_on_start: true }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            language: crate::lang::Language::Auto,
            hotkeys: Hotkeys::default(),
            capture: Capture::default(),
            after_capture: AfterCapture::default(),
            output: Output::default(),
            upload: Upload::default(),
            recording: Recording::default(),
            editor: Editor::default(),
            update: Update::default(),
        }
    }
}

/// Hotkey strings in `global-hotkey` syntax, e.g. `"Ctrl+Shift+PrintScreen"`.
/// An empty string disables the hotkey. Defaults follow ShareX.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub region: String,
    pub fullscreen: String,
    pub active_window: String,
    /// Pick a window with the mouse.
    pub window: String,
    pub last_region: String,
    /// Draw straight on the screen.
    pub draw: String,
    /// Start / stop screen recording.
    pub record: String,
    /// Open an empty board.
    pub board: String,
    /// Pick a colour off the screen.
    pub color: String,
    /// Copy the text of a screen region (OCR).
    pub text: String,
    /// Pin a screen region on top of everything.
    pub pin: String,
    /// A long screenshot: pick a region, snapy scrolls the window and stitches it.
    pub scroll: String,
    /// Give clicks back to pins and reference boards that let them through.
    pub clicks_back: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            region: "Ctrl+PrintScreen".into(),
            fullscreen: "PrintScreen".into(),
            active_window: "Alt+PrintScreen".into(),
            window: "Ctrl+Shift+PrintScreen".into(),
            last_region: String::new(),
            draw: "Shift+PrintScreen".into(),
            // ShareX records on Shift+PrtSc, which draws on the screen here.
            record: "Ctrl+Alt+PrintScreen".into(),
            board: "Ctrl+Alt+B".into(),
            color: "Ctrl+Alt+C".into(),
            text: "Ctrl+Alt+T".into(),
            pin: "Ctrl+Alt+P".into(),
            scroll: "Ctrl+Alt+L".into(),
            clicks_back: "Ctrl+Alt+X".into(),
        }
    }
}

impl Hotkeys {
    /// Defaults of config version 1.
    fn legacy() -> Self {
        Self {
            region: "PrintScreen".into(),
            fullscreen: "Ctrl+PrintScreen".into(),
            active_window: "Alt+PrintScreen".into(),
            window: "Ctrl+Shift+PrintScreen".into(),
            last_region: "Shift+PrintScreen".into(),
            draw: "Shift+PrintScreen".into(),
            record: "Ctrl+Alt+PrintScreen".into(),
            board: "Ctrl+Alt+B".into(),
            // Version 1 files have no colour key: serde fills in the default.
            color: Self::default().color,
            text: Self::default().text,
            pin: Self::default().pin,
            scroll: Self::default().scroll,
            clicks_back: Self::default().clicks_back,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    /// Draw the mouse cursor into full-screen and window captures.
    pub show_cursor: bool,
    /// Show the magnifier loupe in region capture.
    pub magnifier: bool,
    /// Draw-on-screen starts over the live desktop instead of a still frame.
    pub draw_live: bool,
    /// A shutter click when a screenshot is taken.
    pub sound: bool,
    /// A long screenshot stops at this height, in pixels.
    pub scroll_max_height: u32,
    /// Seconds a delayed capture (tray «Снимок с задержкой») counts down.
    pub delay_seconds: u32,
}

impl Default for Capture {
    fn default() -> Self {
        Self { show_cursor: false, magnifier: true, draw_live: false, sound: true, scroll_max_height: 20_000, delay_seconds: 3 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AfterCapture {
    /// Screenshots: the image; recordings: the video file.
    pub copy_to_clipboard: bool,
    pub save_to_file: bool,
    pub open_editor: bool,
    /// Upload screenshots and recordings; the link replaces the clipboard content.
    pub upload: bool,
}

impl Default for AfterCapture {
    fn default() -> Self {
        Self { copy_to_clipboard: true, save_to_file: true, open_editor: true, upload: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Upload {
    /// A built-in host (`pomf.lain.la`, `qu.ax`, `tmpfiles.org`, `catbox.moe`) or the `Name` of a ShareX `.sxcu` file in `%APPDATA%\Snapy\uploaders`.
    pub uploader: String,
}

impl Default for Upload {
    fn default() -> Self {
        Self { uploader: crate::upload::DEFAULT_UPLOADER.into() }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Editor {
    /// How shapes are drawn: `sketch` (hand-drawn) or `clean`; the editor remembers the last pick.
    pub look: crate::editor::document::Look,
    /// Styles saved from the editor's «стиль» group.
    pub presets: Vec<crate::editor::document::StylePreset>,
    /// Keep a capture's layers in a hidden `<file>.snapy` beside it, so the
    /// history can reopen them; otherwise saves are flat pictures.
    pub keep_layers: bool,
    /// Where the board panels sit, once the user arranged them (None: the
    /// default places).
    pub board_layout: Option<crate::editor::panels::Layout>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recording {
    pub fps: u32,
    pub show_cursor: bool,
    /// What the computer plays (WASAPI loopback of the default output), MP4 only.
    pub system_audio: bool,
    /// The default microphone, MP4 only; mixed with the system sound.
    pub microphone: bool,
    pub format: RecordFormat,
    /// GIF frames per second (capped at 30; GIFs get big fast).
    pub gif_fps: u32,
    /// A GIF is scaled down so its longest side is at most this.
    pub gif_max_side: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordFormat {
    #[default]
    Mp4,
    Gif,
}

impl RecordFormat {
    pub fn extension(self) -> &'static str {
        match self {
            RecordFormat::Mp4 => "mp4",
            RecordFormat::Gif => "gif",
        }
    }
}

impl Default for Recording {
    fn default() -> Self {
        Self { fps: 30, show_cursor: true, system_audio: true, microphone: false, format: RecordFormat::Mp4, gif_fps: 15, gif_max_side: 960 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    /// Root folder for captures.
    pub folder: PathBuf,
    /// Sub-folder pattern (chrono format), empty for none.
    pub subfolder: String,
    /// Screenshot file name pattern (chrono format) without extension.
    pub file_name: String,
    /// Screen recording file name pattern.
    pub video_name: String,
}

/// File name pattern of config versions before 4.
const LEGACY_FILE_NAME: &str = "Snapy_%Y-%m-%d_%H-%M-%S";
/// Default names of version 4, in either language.
const WORDY_NAMES: &[&str] = &["скрин %Y-%m-%d в %H.%M.%S", "screenshot %Y-%m-%d at %H.%M.%S", "запись %Y-%m-%d в %H.%M.%S", "recording %Y-%m-%d at %H.%M.%S"];
/// Default capture and recording name: Latin, and sorts by time.
pub const DEFAULT_NAME: &str = "snp_%Y-%m-%d_%H-%M-%S";

impl Default for Output {
    fn default() -> Self {
        let folder = dirs::picture_dir().unwrap_or_else(|| PathBuf::from(".")).join("Snapy");
        Self {
            folder,
            subfolder: "%Y-%m".into(),
            file_name: DEFAULT_NAME.into(),
            video_name: DEFAULT_NAME.into(),
        }
    }
}

/// Debug: `SNAPY_HOME=<dir>` keeps config and history there, so test runs
/// leave the real ones alone.
fn home_override() -> Option<PathBuf> {
    std::env::var_os("SNAPY_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    home_override().map_or_else(|| dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("Snapy"), |home| home.join("config"))
}

pub fn data_dir() -> PathBuf {
    home_override().map_or_else(|| dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("Snapy"), |home| home.join("data"))
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

impl Config {
    /// Loads the config, writing the defaults on first run so the user has a file to edit.
    pub fn load() -> Result<Self> {
        let path = config_path();
        if !path.exists() {
            let config = Config::default();
            config.save()?;
            return Ok(config);
        }
        let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let mut config: Config = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        if config.migrate() {
            config.save()?;
        }
        Ok(config)
    }

    /// Upgrades older files; returns whether anything changed.
    fn migrate(&mut self) -> bool {
        if self.version >= CONFIG_VERSION {
            return false;
        }
        // Untouched old defaults move to the ShareX layout; customized keys stay.
        // Newer versions only add settings, which serde fills in; saving writes them out.
        if self.version < 2 && self.hotkeys == Hotkeys::legacy() {
            self.hotkeys = Hotkeys::default();
        }
        // The old name hid the time in "14-05-00"; untouched patterns get the readable one.
        if self.version < 4 && self.output.file_name == LEGACY_FILE_NAME {
            self.output.file_name = Output::default().file_name;
        }
        // The wordy Russian names sorted badly and were Cyrillic; untouched ones become `snp_…`.
        if self.version < 5 {
            for name in [&mut self.output.file_name, &mut self.output.video_name] {
                if WORDY_NAMES.contains(&name.as_str()) {
                    *name = DEFAULT_NAME.into();
                }
            }
        }
        // catbox.moe refused anonymous uploads (412); the old default moves to the new one.
        if self.version < 6 && self.upload.uploader == "catbox.moe" {
            self.upload.uploader = crate::upload::DEFAULT_UPLOADER.into();
        }
        self.version = CONFIG_VERSION;
        true
    }

    pub fn save(&self) -> Result<()> {
        let path = config_path();
        fs::create_dir_all(config_dir())?;
        let text = toml::to_string_pretty(self)?;
        crate::atomic_file::write(&path, |file| {
            use std::io::Write;
            file.write_all(text.as_bytes())?;
            Ok(())
        }).with_context(|| format!("writing {}", path.display()))
    }
}

