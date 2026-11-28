//! Updates from the GitHub releases of kwlnd/snapy (the public repository).
//!
//! `check` reads the latest release and compares its tag with `VERSION`;
//! `install` downloads that release's `snapy-<v>-setup.exe` and runs it
//! silently with `/update=1`: the installer closes the running snapy itself
//! (`--quit`, saves finish first), installs over it and starts it again.
//! The tray and the settings check by hand; with `update.check_on_start`
//! snapy also checks quietly a little after it starts.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

/// The running version, from Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const LATEST: &str = "https://api.github.com/repos/kwlnd/snapy/releases/latest";

pub enum Status {
    UpToDate,
    /// A newer version, the installer to download and the release page.
    Available { version: String, installer: Option<String>, page: String },
}

/// Asks whether a newer version exists. Blocking: call it off the UI thread.
/// `SNAPY_FAKE_UPDATE=<version>` pretends that version is out, to try the flow.
pub fn check() -> Result<Status> {
    if let Ok(version) = std::env::var("SNAPY_FAKE_UPDATE") {
        let page = format!("https://github.com/kwlnd/snapy/releases/tag/v{version}");
        return Ok(Status::Available { version, installer: None, page });
    }
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .user_agent(concat!("snapy/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    let mut response = agent.get(LATEST).header("Accept", "application/vnd.github+json").call()?;
    let release: serde_json::Value = serde_json::from_str(&response.body_mut().read_to_string()?)?;
    Ok(status_of(&release))
}

/// The answer for a GitHub `releases/latest` object.
fn status_of(release: &serde_json::Value) -> Status {
    let tag = release["tag_name"].as_str().unwrap_or_default();
    let version = tag.trim_start_matches('v').to_string();
    if !newer(&version, VERSION) {
        return Status::UpToDate;
    }
    let installer = release["assets"].as_array().and_then(|assets| {
        assets.iter().find_map(|a| {
            let name = a["name"].as_str()?;
            name.ends_with("-setup.exe").then(|| a["browser_download_url"].as_str().map(str::to_string)).flatten()
        })
    });
    let page = release["html_url"].as_str().unwrap_or("https://github.com/kwlnd/snapy/releases").to_string();
    Status::Available { version, installer, page }
}

/// Whether `candidate` (e.g. `0.4.0`) is newer than `current`.
fn newer(candidate: &str, current: &str) -> bool {
    let parts = |v: &str| -> Option<Vec<u64>> { v.split(['.', '-']).take(3).map(|p| p.parse().ok()).collect() };
    match (parts(candidate), parts(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Downloads the installer and starts it silently; snapy is then closed by
/// the installer and started again by it. Blocking: call it off the UI thread.
pub fn install(installer: &str) -> Result<()> {
    if !installer.starts_with("https://github.com/") {
        bail!("unexpected installer address {installer}");
    }
    let dir = std::env::temp_dir().join("snapy-update");
    std::fs::create_dir_all(&dir)?;
    let name = installer.rsplit('/').next().filter(|n| n.ends_with(".exe")).unwrap_or("snapy-setup.exe");
    let path: PathBuf = dir.join(name);
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .user_agent(concat!("snapy/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    let mut response = agent.get(installer).call()?;
    let bytes = response.body_mut().with_config().limit(200 * 1024 * 1024).read_to_vec()?;
    anyhow::ensure!(bytes.starts_with(b"MZ"), "the download is not a program");
    std::fs::write(&path, &bytes).with_context(|| format!("writing {}", path.display()))?;
    std::process::Command::new(&path)
        .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/update=1"])
        .spawn()
        .with_context(|| format!("starting {}", path.display()))?;
    Ok(())
}

