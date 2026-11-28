//! Publish a complete file without truncating the previous version.
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use anyhow::{Context, Result};

static NEXT: AtomicU64 = AtomicU64::new(0);

pub fn write(path: &Path, save: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    write_with(path, 0, save)
}

/// `write` for a file Explorer hides (the rename keeps the attribute).
pub fn write_hidden(path: &Path, save: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    write_with(path, FILE_ATTRIBUTE_HIDDEN, save)
}

fn write_with(path: &Path, attributes: u32, save: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(".snapy-{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).attributes(attributes).open(&temp)?;
        save(&mut file)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&temp); }
    result
}

