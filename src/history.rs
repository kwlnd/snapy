//! The history is the files themselves: pictures and recordings in the
//! captures folder, and boards saved anywhere (their paths are remembered in
//! `boards.json`). A file that is gone is gone from the history too.
//!
//! When the setting keeps them, a picture's layers sit beside it in a hidden
//! `<name>.<ext>.snapy`: the project and the picture under the shapes.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use crate::board_file;
use crate::editor::document::Document;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub created: DateTime<Local>,
    pub output: Option<PathBuf>,
    pub document: Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Video,
    Board,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub kind: Kind,
    pub modified: DateTime<Local>,
    /// Pixels of a picture (read from its header).
    pub size: Option<(u32, u32)>,
    pub bytes: u64,
    /// A layers file sits beside the picture.
    pub layers: bool,
}

pub const PICTURES: &[&str] = &["png", "jpg", "jpeg"];
const VIDEOS: &[&str] = &["mp4", "gif"];
/// Sub-folder patterns like `%Y\%m` nest a level or two.
const DEPTH: usize = 3;

static BOARDS: Mutex<()> = Mutex::new(());

fn extension(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

/// `shot.png.snapy` for `shot.png`.
pub fn layers_path(picture: &Path) -> PathBuf {
    let mut name = picture.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(board_file::EXTENSION);
    picture.with_file_name(name)
}

/// A layers file: `.snapy` whose name without it ends in a picture extension.
fn is_layers_file(path: &Path) -> bool {
    board_file::is_board_file(path) && path.file_stem().map(Path::new).and_then(extension).is_some_and(|e| PICTURES.contains(&e.as_str()))
}

fn kind_of(path: &Path) -> Option<Kind> {
    let ext = extension(path)?;
    if PICTURES.contains(&ext.as_str()) {
        Some(Kind::Picture)
    } else if VIDEOS.contains(&ext.as_str()) {
        Some(Kind::Video)
    } else if ext == board_file::EXTENSION && !is_layers_file(path) {
        Some(Kind::Board)
    } else {
        None
    }
}

fn item(path: PathBuf, kind: Kind, meta: &std::fs::Metadata, layers: bool) -> Item {
    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let size = (kind == Kind::Picture).then(|| image::image_dimensions(&path).ok()).flatten();
    Item { path, kind, modified: modified.into(), size, bytes: meta.len(), layers }
}

/// Every capture under `folder` and every remembered board, newest first.
pub fn list(folder: &Path) -> Vec<Item> {
    let mut files = Vec::new();
    collect(folder, DEPTH, &mut files);
    let layers: std::collections::HashSet<PathBuf> = files.iter().filter(|(p, _)| is_layers_file(p)).map(|(p, _)| p.clone()).collect();
    let mut items: Vec<Item> = files
        .into_iter()
        .filter_map(|(path, meta)| {
            let kind = kind_of(&path)?;
            let has_layers = kind == Kind::Picture && layers.contains(&layers_path(&path));
            Some(item(path, kind, &meta, has_layers))
        })
        .collect();
    let seen: std::collections::HashSet<String> = items.iter().map(|i| key(&i.path)).collect();
    for path in boards() {
        if seen.contains(&key(&path)) {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(&path) {
            items.push(item(path, Kind::Board, &meta, false));
        }
    }
    items.sort_by(|a, b| b.modified.cmp(&a.modified));
    items
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, std::fs::Metadata)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            if depth > 0 {
                collect(&entry.path(), depth - 1, out);
            }
        } else {
            out.push((entry.path(), meta));
        }
    }
}

/// Paths compare without case, as Windows does.
fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn boards_file() -> PathBuf {
    crate::config::data_dir().join("boards.json")
}

/// Remembered boards that still exist; the gone ones are forgotten.
fn boards() -> Vec<PathBuf> {
    let _guard = BOARDS.lock().unwrap();
    let all: Vec<PathBuf> = std::fs::read(boards_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let alive: Vec<PathBuf> = all.iter().filter(|p| p.is_file()).cloned().collect();
    if alive.len() != all.len() {
        write_boards(&alive);
    }
    alive
}

fn write_boards(paths: &[PathBuf]) {
    let result = serde_json::to_vec_pretty(paths).map_err(anyhow::Error::from).and_then(|bytes| {
        crate::atomic_file::write(&boards_file(), |f| {
            use std::io::Write;
            f.write_all(&bytes)?;
            Ok(())
        })
    });
    if let Err(e) = result {
        log::warn!("remembering boards: {e:#}");
    }
}

/// A board saved or opened at `path` shows in the history from now on.
pub fn remember_board(path: &Path) {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let _guard = BOARDS.lock().unwrap();
    let mut all: Vec<PathBuf> = std::fs::read(boards_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    if all.iter().any(|p| key(p) == key(&path)) {
        return;
    }
    all.push(path);
    write_boards(&all);
}

fn forget_board(path: &Path) {
    let _guard = BOARDS.lock().unwrap();
    let all: Vec<PathBuf> = std::fs::read(boards_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let kept: Vec<PathBuf> = all.iter().filter(|p| key(p) != key(path)).cloned().collect();
    if kept.len() != all.len() {
        write_boards(&kept);
    }
}

/// Writes the layers of `picture` beside it (hidden).
pub fn save_layers(picture: &Path, project: &Project, original: &RgbaImage) -> Result<()> {
    let bytes = board_file::encode(project, Some(original))?;
    crate::atomic_file::write_hidden(&layers_path(picture), |f| {
        use std::io::Write;
        f.write_all(&bytes)?;
        Ok(())
    })
}

/// The layers of `picture` and the picture under them.
pub fn load_layers(picture: &Path) -> Result<(Project, RgbaImage)> {
    let (project, original) = board_file::load_full(&layers_path(picture))?;
    Ok((project, original.context("the layers file has no picture")?))
}

/// Removes the layers beside `picture`, if any.
pub fn drop_layers(picture: &Path) {
    let path = layers_path(picture);
    if path.exists()
        && let Err(e) = std::fs::remove_file(&path)
    {
        log::warn!("removing {}: {e}", path.display());
    }
}

/// Sends the item (and its layers) to the Recycle Bin.
pub fn delete(item: &Item) -> Result<()> {
    let mut paths = vec![item.path.clone()];
    if item.kind == Kind::Picture && item.layers {
        paths.push(layers_path(&item.path));
    }
    crate::platform::recycle(&paths)?;
    if item.kind == Kind::Board {
        forget_board(&item.path);
    }
    Ok(())
}

/// What the history card shows: a small picture of the item.
pub fn thumbnail(item: &Item) -> Option<RgbaImage> {
    match item.kind {
        Kind::Picture => image::open(&item.path).ok().map(|img| img.thumbnail(464, 292).to_rgba8()),
        Kind::Board => board_file::load(&item.path).ok().and_then(|p| crate::editor::render::preview_board(&p.document)),
        Kind::Video => None,
    }
}

/// The item as one picture: a capture as saved, a board rendered.
pub fn picture(item: &Item) -> Result<RgbaImage> {
    match item.kind {
        Kind::Picture => Ok(image::open(&item.path)?.to_rgba8()),
        Kind::Board => {
            let project = board_file::load(&item.path)?;
            crate::editor::render::export_board(&project.document, &mut Default::default()).context(crate::lang::t("Доска пуста или больше 32 млн пикселей / 16384 px", "The board is empty or over 32 million pixels / 16384 px"))
        }
        Kind::Video => anyhow::bail!("a recording is not a picture"),
    }
}

