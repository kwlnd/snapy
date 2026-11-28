//! The annotation model: shapes in image pixel coordinates plus their style.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use emath::{Pos2, Rect, Vec2, pos2, vec2};
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use super::text;
use crate::geom::IRect;
use crate::lang::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    Select,
    Pen,
    Marker,
    Line,
    Arrow,
    Rect,
    Ellipse,
    Text,
    Step,
    Blur,
    Pixelate,
    Spotlight,
    Crop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FillMode {
    #[default]
    Outline,
    Tinted,
    Solid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextStyle {
    Plain,
    #[default]
    Outline,
    Label,
}

/// How shapes are drawn: sketched like a marker on a whiteboard, or crisp and bold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    Sketch,
    Clean,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Style {
    /// Straight RGBA.
    pub color: [u8; 4],
    /// 1..=5
    pub size: u8,
    pub fill: FillMode,
    pub text: TextStyle,
    #[serde(default)]
    pub look: Look,
    /// Exact font size in pixels (at scale 1); 0 = follow `size`.
    #[serde(default)]
    pub font_px: u16,
    /// Second colour of text: the outline of outlined text, the letters of a
    /// label. None = black or white, whichever reads on `color`.
    #[serde(default)]
    pub color2: Option<[u8; 4]>,
    /// A font picked for text instead of the look's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<text::FontFile>,
}

/// A style the user saved under a name, applied from the «стиль» group in one click.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StylePreset {
    pub name: String,
    pub style: Style,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: PALETTE[0],
            size: 3,
            fill: FillMode::Outline,
            text: TextStyle::Outline,
            look: Look::Sketch,
            font_px: 0,
            color2: None,
            font: None,
        }
    }
}

/// Font sizes a text can be dragged or typed to.
pub const FONT_PX: std::ops::RangeInclusive<u16> = 6..=400;

pub const PALETTE: [[u8; 4]; 8] = [
    [0xFF, 0x3B, 0x30, 0xFF], // red
    [0xFF, 0x95, 0x00, 0xFF], // orange
    [0xFF, 0xCC, 0x00, 0xFF], // yellow
    [0x34, 0xC7, 0x59, 0xFF], // green
    [0x0A, 0x84, 0xFF, 0xFF], // blue
    [0xFA, 0xFA, 0xFA, 0xFF], // white
    [0x8A, 0x8A, 0x8A, 0xFF], // grey
    [0x0A, 0x0A, 0x0A, 0xFF], // black
];

fn level<T: Copy>(size: u8, values: [T; 5]) -> T {
    values[(size.clamp(1, 5) - 1) as usize]
}

impl Style {
    pub fn stroke_width(&self, scale: f32) -> f32 {
        level(self.size, [2.0, 3.0, 5.0, 8.0, 12.0]) * scale
    }

    pub fn font_em(&self, scale: f32) -> f32 {
        if self.font_px > 0 {
            return self.font_px as f32 * scale;
        }
        level(self.size, [14.0, 18.0, 24.0, 32.0, 44.0]) * scale
    }

    /// Font size in pixels at scale 1, whether exact or from `size`.
    pub fn font_px(&self) -> u16 {
        self.font_em(1.0).round() as u16
    }

    /// Faces text of this style is set in.
    pub fn fonts(&self) -> &'static text::Fonts {
        text::fonts(self.look, self.font)
    }

    pub fn second_color(&self) -> [u8; 4] {
        self.color2.unwrap_or_else(|| self.contrast_color())
    }

    pub fn step_radius(&self, scale: f32) -> f32 {
        level(self.size, [10.0, 12.0, 15.0, 19.0, 24.0]) * scale
    }

    pub fn blur_radius(&self, scale: f32) -> f32 {
        level(self.size, [3.0, 5.0, 8.0, 12.0, 18.0]) * scale
    }

    pub fn pixel_block(&self, scale: f32) -> f32 {
        level(self.size, [5.0, 7.0, 10.0, 14.0, 20.0]) * scale
    }

    pub fn highlighter_width(&self, scale: f32) -> f32 {
        level(self.size, [10.0, 14.0, 20.0, 28.0, 38.0]) * scale
    }

    /// Readable foreground (white or near-black) on top of `color`.
    pub fn contrast_color(&self) -> [u8; 4] {
        let [r, g, b, _] = self.color;
        let luma = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
        if luma > 170.0 { [0x0A, 0x0A, 0x0A, 0xFF] } else { [0xFA, 0xFA, 0xFA, 0xFF] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Pen(Vec<Pos2>),
    /// Freehand marker of older versions: still rendered, no tool draws it any more.
    Highlighter(Vec<Pos2>),
    /// `bend` is a point the curve passes through (its midpoint), if bent.
    Line { a: Pos2, b: Pos2, bend: Option<Pos2> },
    Arrow { a: Pos2, b: Pos2, bend: Option<Pos2> },
    Rect(Rect),
    Ellipse(Rect),
    /// Text marker: a box that tints what is under it and keeps it readable.
    Marker(Rect),
    /// `pos` is the top-left of the text box.
    Text { pos: Pos2, text: String },
    Step { center: Pos2, n: u32 },
    Blur(Rect),
    Pixelate(Rect),
    Spotlight(Rect),
    /// A picture placed on a board; the pixels live in `Document::assets`.
    Image { rect: Rect, asset: u64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub id: u64,
    pub kind: Kind,
    pub style: Style,
    /// Name given in the outliner; `Document::display_name` makes one up otherwise.
    #[serde(default)]
    pub name: Option<String>,
    /// Hidden from the canvas, hit testing and export (the outliner eye).
    #[serde(default)]
    pub hidden: bool,
    /// Outliner collection the shape belongs to.
    #[serde(default)]
    pub collection: Option<u64>,
}

/// A named group of board shapes, like a Blender collection. Purely for
/// organising: drawing order is still the order of `Document::shapes`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// 0..8 clockwise from top-left: corners at even indices, edges at odd.
    Box(u8),
    Start,
    End,
    Bend,
}

/// Quadratic Bézier control point so the curve passes through `through` at t = 0.5.
pub fn bend_control(a: Pos2, b: Pos2, through: Pos2) -> Pos2 {
    pos2(2.0 * through.x - (a.x + b.x) / 2.0, 2.0 * through.y - (a.y + b.y) / 2.0)
}

pub fn quad_point(a: Pos2, c: Pos2, b: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    pos2(u * u * a.x + 2.0 * u * t * c.x + t * t * b.x, u * u * a.y + 2.0 * u * t * c.y + t * t * b.y)
}

/// Points along a straight or bent segment.
pub fn segment_points(a: Pos2, b: Pos2, bend: Option<Pos2>, n: usize) -> Vec<Pos2> {
    match bend {
        None => vec![a, b],
        Some(h) => {
            let c = bend_control(a, b, h);
            (0..=n).map(|i| quad_point(a, c, b, i as f32 / n as f32)).collect()
        }
    }
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq == 0.0 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn distance_to_polyline(p: Pos2, points: &[Pos2]) -> f32 {
    match points {
        [] => f32::MAX,
        [only] => p.distance(*only),
        _ => points.windows(2).map(|w| distance_to_segment(p, w[0], w[1])).fold(f32::MAX, f32::min),
    }
}

fn points_bounds(points: &[Pos2]) -> Rect {
    let mut r = Rect::NOTHING;
    for p in points {
        r.extend_with(*p);
    }
    r
}

fn hash_pos(h: &mut DefaultHasher, p: Pos2) {
    p.x.to_bits().hash(h);
    p.y.to_bits().hash(h);
}

fn hash_rect(h: &mut DefaultHasher, r: Rect) {
    hash_pos(h, r.min);
    hash_pos(h, r.max);
}

/// The 8 box handle positions, clockwise from top-left.
pub fn box_handles(r: Rect) -> [Pos2; 8] {
    let c = r.center();
    [
        r.left_top(),
        pos2(c.x, r.top()),
        r.right_top(),
        pos2(r.right(), c.y),
        r.right_bottom(),
        pos2(c.x, r.bottom()),
        r.left_bottom(),
        pos2(r.left(), c.y),
    ]
}

/// Moves corner `handle` (0, 2, 4, 6) with the opposite corner fixed and the
/// aspect ratio kept: the side that moved more decides the size.
pub fn drag_corner_keep_aspect(r: Rect, handle: u8, p: Pos2) -> Rect {
    let anchor = box_handles(r)[((handle + 4) % 8) as usize];
    let (w, h) = (r.width().max(1.0), r.height().max(1.0));
    let k = ((p.x - anchor.x).abs() / w).max((p.y - anchor.y).abs() / h).max(8.0 / w.min(h));
    let corner = anchor + vec2((w * k).copysign(p.x - anchor.x), (h * k).copysign(p.y - anchor.y));
    Rect::from_two_pos(anchor, corner)
}

/// Moves one box handle; returns the normalized rect.
pub fn drag_box(r: Rect, handle: u8, p: Pos2) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
    match handle {
        0 => (x0, y0) = (p.x, p.y),
        1 => y0 = p.y,
        2 => (x1, y0) = (p.x, p.y),
        3 => x1 = p.x,
        4 => (x1, y1) = (p.x, p.y),
        5 => y1 = p.y,
        6 => (x0, y1) = (p.x, p.y),
        _ => x0 = p.x,
    }
    Rect::from_two_pos(pos2(x0, y0), pos2(x1, y1))
}

impl Shape {
    pub fn is_effect(&self) -> bool {
        matches!(self.kind, Kind::Blur(_) | Kind::Pixelate(_) | Kind::Spotlight(_))
    }

    pub fn fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.style.hash(&mut h);
        std::mem::discriminant(&self.kind).hash(&mut h);
        self.hidden.hash(&mut h);
        self.collection.hash(&mut h);
        match &self.kind {
            Kind::Pen(points) | Kind::Highlighter(points) => {
                points.len().hash(&mut h);
                for p in points {
                    hash_pos(&mut h, *p);
                }
            }
            Kind::Line { a, b, bend } | Kind::Arrow { a, b, bend } => {
                hash_pos(&mut h, *a);
                hash_pos(&mut h, *b);
                if let Some(bend) = bend {
                    hash_pos(&mut h, *bend);
                }
            }
            Kind::Rect(r) | Kind::Ellipse(r) | Kind::Marker(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r) => {
                hash_rect(&mut h, *r)
            }
            Kind::Text { pos, text } => {
                hash_pos(&mut h, *pos);
                text.hash(&mut h);
            }
            Kind::Step { center, n } => {
                hash_pos(&mut h, *center);
                n.hash(&mut h);
            }
            Kind::Image { rect, asset } => {
                hash_rect(&mut h, *rect);
                asset.hash(&mut h);
            }
        }
        h.finish()
    }

    /// Text box of text shapes: the layout box, or the background of a label.
    pub fn text_box(&self, scale: f32) -> Option<Rect> {
        let Kind::Text { pos, text } = &self.kind else { return None };
        let em = self.style.font_em(scale);
        let layout = text::layout(text, em, self.style.fonts());
        if self.style.text == TextStyle::Label {
            return Some(label_frame(&layout, *pos));
        }
        // The letters' own outline plus what the renderer paints around it:
        // the outline stroke, or the handwriting face's hairline.
        let ink = layout.path(*pos).and_then(|p| p.compute_tight_bounds()).filter(|b| b.width() > 0.0);
        let Some(b) = ink else {
            // Nothing typed yet: the line box, so the caret has room.
            return Some(Rect::from_min_size(*pos, vec2(layout.size.x.max(em * 0.3), layout.size.y)));
        };
        let pad = match (self.style.text, self.style.look) {
            (TextStyle::Outline, _) => em * 0.1,
            (_, Look::Sketch) => em * 0.0225,
            _ => 0.0,
        };
        Some(Rect::from_min_max(pos2(b.left(), b.top()), pos2(b.right(), b.bottom())).expand(pad))
    }

    /// Geometry bounds without stroke width.
    pub fn geometry_bounds(&self, scale: f32) -> Rect {
        match &self.kind {
            Kind::Pen(points) | Kind::Highlighter(points) => points_bounds(points),
            Kind::Line { a, b, bend } | Kind::Arrow { a, b, bend } => points_bounds(&segment_points(*a, *b, *bend, 16)),
            Kind::Rect(r) | Kind::Ellipse(r) | Kind::Marker(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r) => *r,
            Kind::Text { .. } => self.text_box(scale).unwrap_or(Rect::NOTHING),
            Kind::Step { center, .. } => Rect::from_center_size(*center, Vec2::splat(self.style.step_radius(scale) * 2.0)),
            Kind::Image { rect, .. } => *rect,
        }
    }

    /// Everything the shape may paint, including strokes and arrow heads.
    pub fn paint_bounds(&self, scale: f32) -> IRect {
        let g = self.geometry_bounds(scale);
        let w = self.style.stroke_width(scale);
        let pad = match &self.kind {
            Kind::Pen(_) => w * 1.5,
            Kind::Highlighter(_) => self.style.highlighter_width(scale),
            Kind::Line { .. } => w,
            Kind::Arrow { .. } => w * 4.0 + 6.0 * scale,
            Kind::Ellipse(_) if self.style.look == Look::Sketch => w + g.width().max(g.height()) * 0.1,
            Kind::Rect(_) | Kind::Ellipse(_) => w,
            Kind::Text { .. } => self.style.font_em(scale) * 0.2,
            Kind::Step { .. } => 2.0 * scale,
            Kind::Marker(_) | Kind::Blur(_) | Kind::Pixelate(_) | Kind::Spotlight(_) | Kind::Image { .. } => 0.0,
        };
        // Hand-drawn strokes wobble a few pixels off the geometry; clean steps have a rim.
        let wobble = if self.is_effect() || matches!(self.kind, Kind::Image { .. }) {
            0.0
        } else {
            5.0 * scale + self.style.step_radius(scale) * 0.16
        };
        IRect::covering(g.expand(pad + wobble + 2.0))
    }

    pub fn hit(&self, p: Pos2, tolerance: f32, scale: f32) -> bool {
        let w = self.style.stroke_width(scale);
        match &self.kind {
            Kind::Pen(points) => distance_to_polyline(p, points) <= w + tolerance,
            Kind::Highlighter(points) => distance_to_polyline(p, points) <= self.style.highlighter_width(scale) / 2.0 + tolerance,
            Kind::Line { a, b, bend } | Kind::Arrow { a, b, bend } => {
                distance_to_polyline(p, &segment_points(*a, *b, *bend, 24)) <= w + tolerance
            }
            Kind::Rect(r) => {
                if self.style.fill == FillMode::Outline {
                    let outer = r.expand(w / 2.0 + tolerance);
                    let inner = r.shrink(w / 2.0 + tolerance);
                    outer.contains(p) && !(inner.is_positive() && inner.contains(p))
                } else {
                    r.expand(tolerance).contains(p)
                }
            }
            Kind::Ellipse(r) => {
                let c = r.center();
                let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
                if rx <= 0.0 || ry <= 0.0 {
                    return false;
                }
                let d = ((p.x - c.x) / rx).powi(2) + ((p.y - c.y) / ry).powi(2);
                let band = (w / 2.0 + tolerance) / rx.min(ry);
                if self.style.fill == FillMode::Outline { (d.sqrt() - 1.0).abs() <= band } else { d.sqrt() <= 1.0 + band }
            }
            Kind::Text { .. } => self.text_box(scale).is_some_and(|r| r.expand(tolerance).contains(p)),
            Kind::Step { center, .. } => p.distance(*center) <= self.style.step_radius(scale) + tolerance,
            Kind::Marker(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r) => r.expand(tolerance).contains(p),
            Kind::Image { rect, .. } => rect.expand(tolerance).contains(p),
        }
    }

    pub fn handles(&self, scale: f32) -> Vec<(Handle, Pos2)> {
        match &self.kind {
            // Corners scale the font, like a picture keeps its proportions.
            Kind::Text { .. } => self
                .text_box(scale)
                .map(|r| box_handles(r).into_iter().enumerate().step_by(2).map(|(i, p)| (Handle::Box(i as u8), p)).collect())
                .unwrap_or_default(),
            Kind::Line { a, b, bend } | Kind::Arrow { a, b, bend } => vec![
                (Handle::Start, *a),
                (Handle::End, *b),
                (Handle::Bend, bend.unwrap_or_else(|| a.lerp(*b, 0.5))),
            ],
            Kind::Rect(r) | Kind::Ellipse(r) | Kind::Marker(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r) => {
                box_handles(*r).into_iter().enumerate().map(|(i, p)| (Handle::Box(i as u8), p)).collect()
            }
            // Corners only: a picture keeps its proportions.
            Kind::Image { rect, .. } => {
                box_handles(*rect).into_iter().enumerate().step_by(2).map(|(i, p)| (Handle::Box(i as u8), p)).collect()
            }
            _ => Vec::new(),
        }
    }

    pub fn drag_handle(&mut self, handle: Handle, p: Pos2, scale: f32) {
        if let (Kind::Text { .. }, Handle::Box(i)) = (&self.kind, handle) {
            self.drag_text_corner(i, p, scale);
            return;
        }
        match (&mut self.kind, handle) {
            (Kind::Line { a, b, bend } | Kind::Arrow { a, b, bend }, h) => {
                // Keep the bend's relative position when moving an end.
                let rel = bend.map(|m| m - a.lerp(*b, 0.5));
                match h {
                    Handle::Start => *a = p,
                    Handle::End => *b = p,
                    Handle::Bend => {
                        let mid = a.lerp(*b, 0.5);
                        // Snap back to straight when the bend is tiny.
                        *bend = (p.distance(mid) > 3.0).then_some(p);
                        return;
                    }
                    Handle::Box(_) => {}
                }
                if let Some(rel) = rel {
                    *bend = Some(a.lerp(*b, 0.5) + rel);
                }
            }
            (Kind::Rect(r) | Kind::Ellipse(r) | Kind::Marker(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r), Handle::Box(i)) => {
                *r = drag_box(*r, i, p);
            }
            (Kind::Image { rect, .. }, Handle::Box(i)) => *rect = drag_corner_keep_aspect(*rect, i, p),
            _ => {}
        }
    }

    pub fn translate(&mut self, d: Vec2) {
        match &mut self.kind {
            Kind::Pen(points) | Kind::Highlighter(points) => points.iter_mut().for_each(|p| *p += d),
            Kind::Line { a, b, bend } | Kind::Arrow { a, b, bend } => {
                *a += d;
                *b += d;
                if let Some(m) = bend {
                    *m += d;
                }
            }
            Kind::Rect(r) | Kind::Ellipse(r) | Kind::Marker(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r) => *r = r.translate(d),
            Kind::Text { pos, .. } => *pos += d,
            Kind::Step { center, .. } => *center += d,
            Kind::Image { rect, .. } => *rect = rect.translate(d),
        }
    }

    /// Scales a text by one corner of its box; the opposite corner stays put.
    fn drag_text_corner(&mut self, corner: u8, p: Pos2, scale: f32) {
        let Some(r) = self.text_box(scale) else { return };
        let fixed = (corner + 4) % 8;
        let anchor = box_handles(r)[fixed as usize];
        let k = drag_corner_keep_aspect(r, corner, p).height() / r.height().max(1.0);
        let px = (self.style.font_em(1.0) * k).round().clamp(*FONT_PX.start() as f32, *FONT_PX.end() as f32) as u16;
        if px == self.style.font_px() && self.style.font_px > 0 {
            return;
        }
        self.style.font_px = px;
        // Keep the fixed corner where it was.
        if let Some(r2) = self.text_box(scale) {
            let moved = anchor - box_handles(r2)[fixed as usize];
            self.translate(moved);
        }
    }

    /// Shapes too small to keep after drawing (accidental clicks).
    pub fn is_degenerate(&self, scale: f32) -> bool {
        let min = 3.0 * scale;
        match &self.kind {
            Kind::Pen(points) | Kind::Highlighter(points) => points.is_empty(),
            Kind::Line { a, b, .. } | Kind::Arrow { a, b, .. } => a.distance(*b) < min,
            Kind::Rect(r) | Kind::Ellipse(r) | Kind::Marker(r) | Kind::Blur(r) | Kind::Pixelate(r) | Kind::Spotlight(r) => {
                r.width() < min || r.height() < min
            }
            Kind::Text { text, .. } => text.trim().is_empty(),
            Kind::Step { .. } => false,
            Kind::Image { rect, .. } => rect.width() < min || rect.height() < min,
        }
    }
}

/// Background of a label: the same padding on every side of the letters. Vertically
/// it spans from the top of the tallest letter to the last baseline, so lowercase
/// text sits in the middle and descenders hang into the bottom padding. The text
/// itself never moves, so the caret stays where the letters are.
pub fn label_frame(layout: &text::Layout, pos: Pos2) -> Rect {
    let em = layout.em;
    let baseline = pos.y + layout.size.y - layout.line_height + layout.ascent;
    // Tight bounds: the outline itself, not the curves' control points.
    let ink = layout.path(pos).and_then(|p| p.compute_tight_bounds()).filter(|b| b.width() > 0.0);
    let (left, right, top) = match ink {
        Some(b) => (b.left(), b.right(), b.top().min(baseline - em * 0.3)),
        // Nothing typed yet: room for a lowercase letter.
        None => (pos.x, pos.x + em * 0.3, baseline - em * 0.5),
    };
    Rect::from_min_max(pos2(left, top), pos2(right, baseline)).expand2(vec2(em * 0.42, em * 0.3))
}

/// Pictures of a board, shared with undo snapshots and render threads.
/// Stored next to the project as PNG files, not in its JSON.
#[derive(Clone, Default)]
pub struct Assets(HashMap<u64, Arc<RgbaImage>>);

impl std::fmt::Debug for Assets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Assets({} images)", self.0.len())
    }
}

impl Assets {
    pub fn add(&mut self, image: Arc<RgbaImage>) -> u64 {
        let id = self.0.keys().max().map_or(1, |m| m + 1);
        self.0.insert(id, image);
        id
    }

    pub fn insert(&mut self, id: u64, image: Arc<RgbaImage>) {
        self.0.insert(id, image);
    }

    pub fn get(&self, id: u64) -> Option<&Arc<RgbaImage>> {
        self.0.get(&id)
    }

    pub fn retain(&mut self, used: &std::collections::HashSet<u64>) { self.0.retain(|id, _| used.contains(id)); }
}

/// Undo snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub shapes: Vec<Shape>,
    pub crop: Option<IRect>,
    pub collections: Vec<Collection>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    pub width: u32,
    pub height: u32,
    /// DPI scale of the capture; tool sizes are multiplied by it.
    pub scale: f32,
    pub shapes: Vec<Shape>,
    pub crop: Option<IRect>,
    /// Darkening of everything outside spotlights even when there are none (0..=255).
    #[serde(default)]
    pub dim: u8,
    next_id: u64,
    /// An endless board instead of a screenshot: no base image, pictures are shapes.
    #[serde(default)]
    pub board: bool,
    #[serde(skip)]
    pub assets: Assets,
    #[serde(default)]
    pub collections: Vec<Collection>,
}

impl Document {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.next_id > 0 && self.next_id < u64::MAX, "invalid next shape id");
        anyhow::ensure!(self.scale.is_finite() && self.scale > 0.0 && self.scale <= 16.0, "invalid project scale");
        anyhow::ensure!(self.width <= i32::MAX as u32 && self.height <= i32::MAX as u32, "invalid project dimensions");
        let mut ids = std::collections::HashSet::new();
        for shape in &self.shapes {
            anyhow::ensure!(shape.id > 0 && ids.insert(shape.id) && shape.id < self.next_id, "invalid or duplicate shape id");
            let r = shape.geometry_bounds(self.scale);
            anyhow::ensure!([r.min.x, r.min.y, r.max.x, r.max.y].iter().all(|n| n.is_finite() && n.abs() <= 100_000_000.0), "invalid shape geometry");
        }
        ids.clear();
        for collection in &self.collections { anyhow::ensure!(collection.id > 0 && ids.insert(collection.id), "invalid or duplicate collection id"); }
        Ok(())
    }
    pub fn new(width: u32, height: u32, scale: f32) -> Self {
        Self {
            width,
            height,
            scale,
            shapes: Vec::new(),
            crop: None,
            dim: 0,
            next_id: 1,
            board: false,
            assets: Assets::default(),
            collections: Vec::new(),
        }
    }

    pub fn new_board(scale: f32) -> Self {
        Self { board: true, ..Self::new(0, 0, scale) }
    }

    /// Everything that is drawn, for exporting a board.
    pub fn content_bounds(&self) -> Option<IRect> {
        self.shapes.iter().filter(|s| self.shown(s)).map(|s| s.paint_bounds(self.scale)).reduce(|a, b| a.union(&b))
    }

    /// Not hidden itself nor by its collection.
    pub fn shown(&self, shape: &Shape) -> bool {
        !shape.hidden && !shape.collection.and_then(|c| self.collection(c)).is_some_and(|c| c.hidden)
    }

    pub fn collection(&self, id: u64) -> Option<&Collection> {
        self.collections.iter().find(|c| c.id == id)
    }

    pub fn collection_mut(&mut self, id: u64) -> Option<&mut Collection> {
        self.collections.iter_mut().find(|c| c.id == id)
    }

    pub fn add_collection(&mut self) -> u64 {
        let id = self.collections.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        let n = self.collections.len() + 1;
        self.collections.push(Collection { id, name: tr!("Коллекция {n}", "Collection {n}"), hidden: false, collapsed: false });
        id
    }

    /// Drops a collection; its shapes stay, outside any collection.
    pub fn remove_collection(&mut self, id: u64) {
        self.collections.retain(|c| c.id != id);
        for s in self.shapes.iter_mut().filter(|s| s.collection == Some(id)) {
            s.collection = None;
        }
    }

    /// The outliner name: the one given, the text of a text, or kind and number.
    pub fn display_name(&self, shape: &Shape) -> String {
        if let Some(name) = shape.name.as_ref().filter(|n| !n.trim().is_empty()) {
            return name.clone();
        }
        if let Kind::Text { text, .. } = &shape.kind {
            let line = text.lines().next().unwrap_or("").trim();
            if !line.is_empty() {
                return line.chars().take(28).collect();
            }
        }
        let kind = std::mem::discriminant(&shape.kind);
        let n = self.shapes.iter().filter(|s| std::mem::discriminant(&s.kind) == kind && s.id <= shape.id).count();
        let word = match shape.kind {
            Kind::Pen(_) | Kind::Highlighter(_) => t("Линия от руки", "Freehand line"),
            Kind::Line { .. } => t("Линия", "Line"),
            Kind::Arrow { .. } => t("Стрелка", "Arrow"),
            Kind::Rect(_) => t("Прямоугольник", "Rectangle"),
            Kind::Ellipse(_) => t("Эллипс", "Ellipse"),
            Kind::Marker(_) => t("Маркер", "Marker"),
            Kind::Text { .. } => t("Текст", "Text"),
            Kind::Step { .. } => t("Номер", "Step"),
            Kind::Blur(_) => t("Размытие", "Blur"),
            Kind::Pixelate(_) => t("Пиксели", "Pixelate"),
            Kind::Spotlight(_) => t("Прожектор", "Spotlight"),
            Kind::Image { .. } => t("Картинка", "Picture"),
        };
        format!("{word} {n}")
    }

    /// Moves selected layers together, preserving their relative order.
    pub fn shift_layers(&mut self, ids: &[u64], step: i64) {
        if step.unsigned_abs() >= self.shapes.len() as u64 {
            // Stable partition preserves the selection's internal drawing order.
            self.shapes.sort_by_key(|s| ids.contains(&s.id) == (step > 0));
        } else {
            for _ in 0..step.unsigned_abs() {
                if step > 0 {
                    for i in (0..self.shapes.len().saturating_sub(1)).rev() {
                        if ids.contains(&self.shapes[i].id) && !ids.contains(&self.shapes[i + 1].id) { self.shapes.swap(i, i + 1); }
                    }
                } else {
                    for i in 1..self.shapes.len() {
                        if ids.contains(&self.shapes[i].id) && !ids.contains(&self.shapes[i - 1].id) { self.shapes.swap(i, i - 1); }
                    }
                }
            }
        }
    }

    /// Drawing position of a shape, 0 = bottom.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.shapes.iter().position(|s| s.id == id)
    }

    pub fn bounds(&self) -> IRect {
        IRect::new(0, 0, self.width as i32, self.height as i32)
    }

    /// Area that ends up in the exported image.
    pub fn visible(&self) -> IRect {
        let r = self.crop.map_or(self.bounds(), |c| c.intersect(&self.bounds()));
        if r.is_empty() { self.bounds() } else { r }
    }

    pub fn add(&mut self, kind: Kind, style: Style) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.shapes.push(Shape { id, kind, style, name: None, hidden: false, collection: None });
        id
    }

    pub fn get(&self, id: u64) -> Option<&Shape> {
        self.shapes.iter().find(|s| s.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Shape> {
        self.shapes.iter_mut().find(|s| s.id == id)
    }

    pub fn remove(&mut self, id: u64) {
        self.shapes.retain(|s| s.id != id);
    }

    /// Topmost visible shape under the point.
    pub fn hit(&self, p: Pos2, tolerance: f32) -> Option<u64> {
        self.shapes.iter().rev().find(|s| self.shown(s) && s.hit(p, tolerance, self.scale)).map(|s| s.id)
    }

    pub fn next_step(&self) -> u32 {
        self.shapes.iter().filter_map(|s| if let Kind::Step { n, .. } = s.kind { Some(n) } else { None }).max().unwrap_or(0) + 1
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot { shapes: self.shapes.clone(), crop: self.crop, collections: self.collections.clone() }
    }

    pub fn restore(&mut self, snapshot: Snapshot) {
        self.shapes = snapshot.shapes;
        self.crop = snapshot.crop;
        self.collections = snapshot.collections;
        self.next_id = self.shapes.iter().map(|s| s.id).max().unwrap_or(0).max(self.next_id - 1) + 1;
    }
}

