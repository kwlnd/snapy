//! Text for annotations: glyph outlines laid out by hand and turned into
//! tiny-skia paths, so text renders identically on screen and on export.
//! The sketched look writes in Ink Free, the clean look in Segoe UI Variable Bold;
//! a style can pick any installed font instead.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use ab_glyph::{Font, FontArc, FontVec, GlyphId, OutlineCurve, VariableFont};
use emath::{Pos2, Vec2, pos2, vec2};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tiny_skia::PathBuilder;

use super::document::Look;

pub struct Fonts {
    faces: Vec<FontArc>,
}

static SKETCH: OnceLock<Fonts> = OnceLock::new();
static CLEAN: OnceLock<Fonts> = OnceLock::new();

/// A font file picked by the user: a file name in the Windows fonts folder, or a
/// full path for fonts installed per user. Interned, so a style stays `Copy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontFile(&'static str);

impl FontFile {
    pub fn new(file: &str) -> Self {
        static NAMES: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        let names = names.get_or_insert_with(HashSet::new);
        if let Some(name) = names.get(file) {
            return Self(name);
        }
        let name: &'static str = Box::leak(file.to_owned().into_boxed_str());
        names.insert(name);
        Self(name)
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

impl Serialize for FontFile {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for FontFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::new(&String::deserialize(d)?))
    }
}

/// Faces for a look, or for a picked font with the usual fallbacks. A font that
/// is not installed here (a project from another computer) falls back to the look.
pub fn fonts(look: Look, font: Option<FontFile>) -> &'static Fonts {
    if let Some(font) = font {
        type Picked = HashMap<(Look, FontFile), &'static Fonts>;
        static PICKED: Mutex<Option<Picked>> = Mutex::new(None);
        let mut picked = PICKED.lock().unwrap_or_else(|e| e.into_inner());
        let picked = picked.get_or_insert_with(HashMap::new);
        if let Some(fonts) = picked.get(&(look, font)) {
            return fonts;
        }
        let fonts = match read(font.as_str()) {
            Some(face) => &*Box::leak(Box::new(Fonts::with_fallbacks(vec![FontArc::new(face)]))),
            None => {
                log::warn!("font {} not found; using the look's font", font.as_str());
                fonts(look, None)
            }
        };
        picked.insert((look, font), fonts);
        return fonts;
    }
    match look {
        Look::Sketch => SKETCH.get_or_init(|| Fonts::load(look)),
        Look::Clean => CLEAN.get_or_init(|| Fonts::load(look)),
    }
}

fn fonts_dir() -> String {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    format!("{windir}\\Fonts")
}

/// A bare name is looked up in the Windows fonts folder.
fn read(name: &str) -> Option<FontVec> {
    let path = if name.contains(['\\', '/']) { name.into() } else { format!("{}\\{name}", fonts_dir()) };
    let bytes = std::fs::read(path).ok()?;
    FontVec::try_from_vec(bytes).ok()
}

/// Installed fonts as (display name, file), sorted by name, from the registry
/// lists for all users and for this one. Read once.
pub fn installed() -> &'static [(String, FontFile)] {
    static LIST: OnceLock<Vec<(String, FontFile)>> = OnceLock::new();
    LIST.get_or_init(|| {
        let system = fonts_dir().to_lowercase();
        let mut list: Vec<(String, FontFile)> = crate::platform::installed_fonts()
            .into_iter()
            .filter(|(_, file)| {
                let lower = file.to_lowercase();
                [".ttf", ".otf", ".ttc"].iter().any(|ext| lower.ends_with(ext))
            })
            .map(|(name, file)| {
                let name = name.trim_end_matches(" (TrueType)").trim_end_matches(" (OpenType)").to_owned();
                // The registry keeps system fonts by file name and user fonts by full path.
                let file = if file.to_lowercase().starts_with(&system) { file.rsplit('\\').next().unwrap_or(&file).to_owned() } else { file };
                (name, FontFile::new(&file))
            })
            .collect();
        list.sort_by_key(|(name, _)| name.to_lowercase());
        list.dedup_by(|a, b| a.1 == b.1);
        list
    })
}

/// Display name of a font file, or the file itself.
pub fn font_name(font: FontFile) -> String {
    match installed().iter().find(|(_, f)| *f == font) {
        Some((name, _)) => name.clone(),
        None => font.as_str().rsplit(['\\', '/']).next().unwrap_or_default().to_owned(),
    }
}

impl Fonts {
    fn load(look: Look) -> Self {
        let mut faces = Vec::new();
        match look {
            // Handwriting, then a handwriting face with more symbols.
            Look::Sketch => faces.extend(["Inkfree.ttf", "segoeprb.ttf"].into_iter().filter_map(read).map(FontArc::new)),
            // Windows 11's display face at its boldest weight.
            Look::Clean => {
                if let Some(mut face) = read("SegUIVar.ttf") {
                    face.set_variation(b"wght", 700.0);
                    face.set_variation(b"opsz", 36.0);
                    faces.push(FontArc::new(face));
                }
            }
        }
        Self::with_fallbacks(faces)
    }

    /// `faces` first, then fonts for older systems, symbols, emoji and CJK.
    fn with_fallbacks(mut faces: Vec<FontArc>) -> Self {
        let fallbacks = ["segoeuib.ttf", "arialbd.ttf", "seguisym.ttf", "seguiemj.ttf", "malgunbd.ttf"];
        faces.extend(fallbacks.into_iter().filter_map(read).map(FontArc::new));
        if faces.is_empty() {
            log::error!("no annotation fonts found; text will not render");
        }
        Self { faces }
    }

    fn glyph(&self, c: char) -> Option<(usize, GlyphId)> {
        self.faces
            .iter()
            .enumerate()
            .map(|(i, face)| (i, face.glyph_id(c)))
            .find(|(_, id)| id.0 != 0)
            .or_else(|| self.faces.first().map(|face| (0, face.glyph_id(c))))
    }
}

#[derive(Clone, Copy)]
pub struct Glyph {
    face: usize,
    id: GlyphId,
    /// Baseline origin relative to the layout's top-left.
    origin: Pos2,
}

#[derive(Clone)]
pub struct Layout {
    pub glyphs: Vec<Glyph>,
    /// Top of the caret before each char (and one after the last), relative to the top-left.
    pub carets: Vec<Pos2>,
    pub line_height: f32,
    pub size: Vec2,
    pub em: f32,
    /// Baseline distance from the top of a line.
    pub ascent: f32,
    fonts: &'static Fonts,
}

pub fn layout(text: &str, em: f32, fonts: &'static Fonts) -> Layout {
    let Some(main) = fonts.faces.first() else {
        return Layout { glyphs: Vec::new(), carets: vec![Pos2::ZERO], line_height: em, size: vec2(0.0, em), em, ascent: em, fonts };
    };
    let upem = main.units_per_em().unwrap_or(2048.0);
    let scale = em / upem;
    let ascent = main.ascent_unscaled() * scale;
    let line_height = (main.ascent_unscaled() - main.descent_unscaled() + main.line_gap_unscaled()) * scale;

    let mut glyphs = Vec::new();
    let mut carets = Vec::new();
    let mut x = 0.0f32;
    let mut line = 0usize;
    let mut width = 0.0f32;
    let mut prev: Option<(usize, GlyphId)> = None;
    for c in text.chars() {
        carets.push(pos2(x, line as f32 * line_height));
        if c == '\n' {
            width = width.max(x);
            x = 0.0;
            line += 1;
            prev = None;
            continue;
        }
        let Some((face_idx, id)) = fonts.glyph(c) else { continue };
        let face = &fonts.faces[face_idx];
        let face_scale = em / face.units_per_em().unwrap_or(upem);
        if let Some((prev_face, prev_id)) = prev
            && prev_face == face_idx
        {
            x += face.kern_unscaled(prev_id, id) * face_scale;
        }
        glyphs.push(Glyph { face: face_idx, id, origin: pos2(x, line as f32 * line_height + ascent) });
        x += face.h_advance_unscaled(id) * face_scale;
        prev = Some((face_idx, id));
    }
    carets.push(pos2(x, line as f32 * line_height));
    width = width.max(x);
    Layout { glyphs, carets, line_height, size: vec2(width, (line + 1) as f32 * line_height), em, ascent, fonts }
}

impl Layout {
    /// All glyph outlines as one path, with the layout's top-left at `origin`.
    pub fn path(&self, origin: Pos2) -> Option<tiny_skia::Path> {
        let fonts = self.fonts;
        let mut pb = PathBuilder::new();
        for glyph in &self.glyphs {
            let face = &fonts.faces[glyph.face];
            let Some(outline) = face.outline(glyph.id) else { continue };
            let s = self.em / face.units_per_em().unwrap_or(2048.0);
            let base = origin + glyph.origin.to_vec2();
            // Font units are y-up; screen is y-down.
            let map = |p: ab_glyph::Point| (base.x + p.x * s, base.y - p.y * s);
            let mut last: Option<ab_glyph::Point> = None;
            for curve in &outline.curves {
                let start = match curve {
                    OutlineCurve::Line(a, _) | OutlineCurve::Quad(a, _, _) | OutlineCurve::Cubic(a, _, _, _) => *a,
                };
                if last != Some(start) {
                    if last.is_some() {
                        pb.close();
                    }
                    let (x, y) = map(start);
                    pb.move_to(x, y);
                }
                match *curve {
                    OutlineCurve::Line(_, b) => {
                        let (x, y) = map(b);
                        pb.line_to(x, y);
                        last = Some(b);
                    }
                    OutlineCurve::Quad(_, c, b) => {
                        let (cx, cy) = map(c);
                        let (x, y) = map(b);
                        pb.quad_to(cx, cy, x, y);
                        last = Some(b);
                    }
                    OutlineCurve::Cubic(_, c1, c2, b) => {
                        let (c1x, c1y) = map(c1);
                        let (c2x, c2y) = map(c2);
                        let (x, y) = map(b);
                        pb.cubic_to(c1x, c1y, c2x, c2y, x, y);
                        last = Some(b);
                    }
                }
            }
            if last.is_some() {
                pb.close();
            }
        }
        pb.finish()
    }
}

