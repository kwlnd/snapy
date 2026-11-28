//! snapy as a library: the app (`run`, used by `snapy.exe`) and the parts
//! `snapy-cli.exe` reuses (capture, OCR, output).

use crate::lang::t;

// `tr!`: `format!` in the interface language (macros/src/lib.rs).
#[macro_use]
extern crate snapy_macros;
pub mod lang;
pub mod ocr;
pub mod atomic_file;
pub mod board_file;
pub mod capture;
pub mod chrome;
pub mod cli;
pub mod config;
pub mod editor;
pub mod geom;
pub mod history;
pub mod hotkeys;
pub mod icon;
pub mod ipc;
pub mod key_capture;
pub mod jobs;
pub mod output;
pub mod platform;
pub mod record;
pub mod shell;
pub mod sound;
pub mod tray;
pub mod ui;
pub mod update;
pub mod views;
pub mod transfer;
pub mod upload;

/// The tray app: what `snapy.exe` runs.
pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("snapy=info,gpui=warn")).init();
    platform::install_panic_hook();
    platform::enable_dpi_awareness();
    lang::set(lang::Language::Auto);

    // The installer and uninstaller close a running snapy this way; it finishes its saves first.
    if std::env::args().nth(1).as_deref() == Some("--quit") {
        if platform::SingleInstance::acquire().is_none() {
            ipc::ask_to_quit();
            let start = std::time::Instant::now();
            while platform::SingleInstance::acquire().is_none() && start.elapsed() < std::time::Duration::from_secs(15) {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        return;
    }

    let open = std::env::args_os().nth(1).map(std::path::PathBuf::from).filter(|p| p.is_file());
    let Some(_instance) = platform::SingleInstance::acquire() else {
        if let Some(path) = &open {
            if !ipc::forward(path) { platform::message_box(t("Не получилось передать файл запущенному Snapy", "Couldn't pass the file to the running Snapy"), true); }
            return;
        }
        platform::message_box(t("Snapy уже запущен — он в трее.", "Snapy is already running — it's in the tray."), false);
        return;
    };

    // `snapy.exe <image>` opens the image in the editor.
    if let Err(err) = shell::run(open) {
        log::error!("{err:#}");
        platform::message_box(&tr!("Snapy остановился с ошибкой:\n{err:#}", "Snapy stopped with an error:\n{err:#}"), true);
    }
}
