//! A board as one `.snapy` file, to reopen later and keep working:
//!
//! ```text
//! "SNAPYBRD" · u32 version · u32 json length · project JSON
//! u32 picture count · per picture: u64 asset id · u32 png length · png
//! ```
//! Numbers are little-endian. The JSON is a `history::Project`.
//!
//! Version 2 adds, after the pictures, the picture under the shapes:
//! `u32 png length · png`. It is the layers file of a capture (see
//! `history::save_layers`); boards stay version 1.

use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use image::ImageEncoder;

use crate::editor::document::Kind;
use crate::history::Project;

pub const EXTENSION: &str = "snapy";
const MAGIC: &[u8; 8] = b"SNAPYBRD";
const VERSION: u32 = 2;
/// Guards against a damaged length making us allocate gigabytes.
const MAX_PART: u32 = 512 * 1024 * 1024;

pub fn is_board_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// Writes a board.
pub fn save(path: &Path, project: &Project) -> Result<()> {
    crate::atomic_file::write(path, |f| { f.write_all(&encode(project, None)?)?; Ok(()) })
}

/// The file's bytes; with `original`, the layers of a capture (version 2).
pub fn encode(project: &Project, original: Option<&image::RgbaImage>) -> Result<Vec<u8>> {
    project.document.validate()?;
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(if original.is_some() { VERSION } else { 1 }).to_le_bytes());
    let json = serde_json::to_vec(project)?;
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    let mut ids: Vec<u64> = project.document.shapes.iter().filter_map(|s| if let Kind::Image { asset, .. } = s.kind { Some(asset) } else { None }).collect();
    ids.sort_unstable();
    ids.dedup();
    out.extend_from_slice(&(ids.len() as u32).to_le_bytes());
    for id in ids {
        let image = project.document.assets.get(id).with_context(|| format!("missing board picture {id}"))?;
        let mut png = Vec::new();
        image.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&png);
    }
    if let Some(original) = original {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(&mut png, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Adaptive)
            .write_image(original.as_raw(), original.width(), original.height(), image::ExtendedColorType::Rgba8)?;
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&png);
    }
    Ok(out)
}

/// Reads a board.
pub fn load(path: &Path) -> Result<Project> {
    let (project, _) = load_full(path)?;
    ensure!(project.document.board, "this is not a snapy board");
    Ok(project)
}

/// Reads any `.snapy`: a board, or the layers of a capture with its original.
pub fn load_full(path: &Path) -> Result<(Project, Option<image::RgbaImage>)> {
    let bytes = std::fs::read(path)?;
    let mut r = Cursor::new(bytes.as_slice());
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "this is not a snapy board");
    let version = read_u32(&mut r)?;
    ensure!(version <= VERSION, "the board was saved by a newer snapy (format {version})");
    let json = read_part(&mut r)?;
    let mut project: Project = serde_json::from_slice(&json)?;
    project.document.validate()?;
    for _ in 0..read_u32(&mut r)? {
        let mut id = [0u8; 8];
        r.read_exact(&mut id)?;
        let png = read_part(&mut r)?;
        let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)?.to_rgba8();
        project.document.assets.insert(u64::from_le_bytes(id), Arc::new(image));
    }
    for shape in &project.document.shapes {
        if let Kind::Image { asset, .. } = shape.kind {
            ensure!(project.document.assets.get(asset).is_some(), "the board misses picture {asset}");
        }
    }
    let original = if version >= 2 {
        let png = read_part(&mut r)?;
        let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)?.to_rgba8();
        ensure!(project.document.board || (project.document.width == image.width() && project.document.height == image.height()), "the layers do not match their picture");
        Some(image)
    } else {
        None
    };
    Ok((project, original))
}

fn read_u32(r: &mut impl Read) -> Result<u32> {
    let mut n = [0u8; 4];
    r.read_exact(&mut n)?;
    Ok(u32::from_le_bytes(n))
}

fn read_part(r: &mut impl Read) -> Result<Vec<u8>> {
    let len = read_u32(r)?;
    ensure!(len <= MAX_PART, "damaged board file");
    let mut part = vec![0u8; len as usize];
    r.read_exact(&mut part).context("damaged board file")?;
    Ok(part)
}

