//! Getting images out: files and the clipboard.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};

use crate::config;
use crate::lang::t;

static CLIPBOARD: Mutex<u64> = Mutex::new(0);
/// Claim at the user's action, before starting any background encoding.
pub fn clipboard_request() -> u64 {
    let mut latest = CLIPBOARD.lock().unwrap();
    *latest += 1;
    *latest
}
pub fn clipboard_write(ticket: u64, write: impl FnOnce() -> Result<()>) -> Result<bool> {
    let latest = CLIPBOARD.lock().unwrap();
    if *latest != ticket { return Ok(false) }
    write()?;
    Ok(true)
}

/// Path for a new screenshot following the configured folder and name patterns.
pub fn capture_path(cfg: &config::Output, time: DateTime<Local>) -> PathBuf {
    path_for(cfg, time, &file_stem(cfg, time), "png")
}

/// Path for a new screen recording.
pub fn video_path(cfg: &config::Output, time: DateTime<Local>) -> PathBuf {
    path_for(cfg, time, &stem_of(&cfg.video_name, time, t("запись", "recording")), "mp4")
}

fn path_for(cfg: &config::Output, time: DateTime<Local>, stem: &str, ext: &str) -> PathBuf {
    let mut folder = cfg.folder.clone();
    if !cfg.subfolder.trim().is_empty() {
        folder.push(sanitize(&format_time(&cfg.subfolder, time)));
    }
    let mut path = folder.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{stem}_{n}.{ext}"));
        n += 1;
    }
    path
}

/// Screenshot file name without folder and extension, e.g. `скрин 2026-03-09 в 14.05.00`.
pub fn file_stem(cfg: &config::Output, time: DateTime<Local>) -> String {
    stem_of(&cfg.file_name, time, t("скрин", "screenshot"))
}

fn stem_of(pattern: &str, time: DateTime<Local>, fallback: &str) -> String {
    let stem = sanitize(&format_time(pattern, time));
    if stem.is_empty() { fallback.to_string() } else { stem }
}

/// A bad pattern ("%Q") makes chrono's Display fail, which `to_string` turns
/// into a panic; here it gives what was formatted before the error.
fn format_time(pattern: &str, time: DateTime<Local>) -> String {
    let mut out = String::new();
    let _ = write!(out, "{}", time.format(pattern));
    out
}

fn sanitize(name: &str) -> String {
    let mut name = name.chars().map(|c| if r#"<>:"|?*/\"#.contains(c) || c.is_control() { '_' } else { c }).collect::<String>().trim().trim_end_matches(['.', ' ']).to_string();
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|s| matches!(s, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))) {
        name.insert(0, '_');
    }
    name
}

/// Picture files snapy can read (the `image` crate is built with png and jpeg only).
pub const PICTURE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

/// Reserve before returning: concurrent captures cannot choose the same name.
pub fn reserve_path(mut path: PathBuf) -> Result<PathBuf> {
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let base = path.clone();
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let ext = base.extension().unwrap_or_default().to_string_lossy();
    for n in 1.. {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => path = base.with_file_name(format!("{stem}_{n}.{ext}")),
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

/// Removes a reserved name that never got its content (the save or recording failed).
/// A file with data in it is left alone.
pub fn discard_reserved(path: &Path) {
    if fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0) {
        let _ = fs::remove_file(path);
    }
}

/// Writes PNG or JPEG depending on the extension.
pub fn save_image(path: &Path, image: &RgbaImage) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    crate::atomic_file::write(path, |target| {
        let mut file = BufWriter::new(target);
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
        if ext == "jpg" || ext == "jpeg" {
            let rgb = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
            JpegEncoder::new_with_quality(&mut file, 92).write_image(rgb.as_raw(), rgb.width(), rgb.height(), ExtendedColorType::Rgb8)?;
        } else {
            PngEncoder::new_with_quality(&mut file, CompressionType::Fast, FilterType::Adaptive).write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                ExtendedColorType::Rgba8,
            )?;
        }
        file.flush().with_context(|| format!("flushing {}", path.display()))?;
        Ok(())
    })
}

/// PNG bytes for uploading (smaller than the fast files written to disk).
pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Default, FilterType::Adaptive).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}

/// Puts the file itself on the clipboard, so pasting into a chat sends it.
pub fn copy_file(path: &Path) -> Result<()> {
    arboard::Clipboard::new()?.set().file_list(&[path])?;
    Ok(())
}

pub fn copy_image(image: &RgbaImage) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new()?;
    clipboard.set_image(arboard::ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: image.as_raw().into(),
    })?;
    Ok(())
}

pub fn copy_text(text: &str) -> Result<()> {
    arboard::Clipboard::new()?.set_text(text)?;
    Ok(())
}

