//! CPU rendering of the document with tiny-skia. The same code paints the
//! on-screen canvas and the exported image, so what you see is what you save.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use emath::{Pos2, Vec2, pos2, vec2};
use image::RgbaImage;
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, PixmapRef, Rect, Stroke,
    Transform,
};

use super::document::{Document, FillMode, Kind, Look, Shape, TextStyle, bend_control, label_frame, quad_point};
use super::effects;
use super::freehand;
use super::sketch::Rough;
use super::text;
use crate::geom::IRect;

/// Rounded rectangle path.
pub fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = r * 0.552_284_8; // cubic approximation of a quarter circle
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn skia_rect(r: emath::Rect) -> Option<Rect> {
    Rect::from_ltrb(r.min.x, r.min.y, r.max.x, r.max.y)
}

fn paint(rgba: [u8; 4], alpha: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.anti_alias = true;
    p.set_color_rgba8(rgba[0], rgba[1], rgba[2], (rgba[3] as f32 * alpha).round() as u8);
    p
}

fn round_stroke(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

fn smooth_open_path(points: &[Pos2]) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let first = *points.first()?;
    pb.move_to(first.x, first.y);
    if points.len() == 1 {
        pb.line_to(first.x + 0.01, first.y);
    } else if points.len() == 2 {
        pb.line_to(points[1].x, points[1].y);
    } else {
        for w in points.windows(2).skip(1) {
            let mid = w[0].lerp(w[1], 0.5);
            pb.quad_to(w[0].x, w[0].y, mid.x, mid.y);
        }
        let last = points[points.len() - 1];
        pb.line_to(last.x, last.y);
    }
    pb.finish()
}

fn segment_path(a: Pos2, b: Pos2, bend: Option<Pos2>) -> Option<Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(a.x, a.y);
    match bend {
        Some(h) => {
            let c = bend_control(a, b, h);
            pb.quad_to(c.x, c.y, b.x, b.y);
        }
        None => pb.line_to(b.x, b.y),
    }
    pb.finish()
}

fn unit(v: Vec2) -> Vec2 {
    let len = v.length();
    if len > 1e-6 { v / len } else { Vec2::ZERO }
}

/// Arrow for the clean look, as filled paths: a shaft that thickens toward a wide
/// head. The caller strokes them with round joins to soften the corners.
pub fn arrow_paths(a: Pos2, b: Pos2, bend: Option<Pos2>, width: f32) -> Vec<Path> {
    let len = a.distance(b);
    if len < 1.0 {
        return Vec::new();
    }
    let control = bend.map(|h| bend_control(a, b, h));
    let mut dir = unit(b - control.unwrap_or(a));
    if dir == Vec2::ZERO {
        dir = unit(b - a);
    }
    let head_len = (width * 4.0 + 6.0).min(len * 0.5);
    let head_half = head_len * 0.6;
    let normal = vec2(-dir.y, dir.x);
    let base = b - dir * head_len;

    let mut paths = Vec::new();
    // Shaft: sample the curve until it reaches into the head.
    let samples = if control.is_some() { 32 } else { 1 };
    let mut pts: Vec<Pos2> = Vec::with_capacity(samples + 1);
    for i in 0..=samples {
        let t = i as f32 / samples as f32;
        let p = match control {
            Some(c) => quad_point(a, c, b, t),
            None => a.lerp(b, t),
        };
        if p.distance(b) < head_len * 0.8 {
            pts.push(b - dir * head_len * 0.8);
            break;
        }
        pts.push(p);
    }
    if pts.len() >= 2 {
        let n = pts.len();
        let half = |i: usize| width / 2.0 * (0.5 + 0.5 * i as f32 / (n - 1) as f32);
        let normal_at = |i: usize| {
            let prev = pts[i.saturating_sub(1)];
            let next = pts[(i + 1).min(n - 1)];
            let d = unit(next - prev);
            vec2(-d.y, d.x)
        };
        let mut pb = PathBuilder::new();
        for i in 0..n {
            let p = pts[i] + normal_at(i) * half(i);
            if i == 0 { pb.move_to(p.x, p.y) } else { pb.line_to(p.x, p.y) }
        }
        for i in (0..n).rev() {
            let p = pts[i] - normal_at(i) * half(i);
            pb.line_to(p.x, p.y);
        }
        pb.close();
        paths.extend(pb.finish());
        paths.extend(PathBuilder::from_circle(a.x, a.y, half(0)));
    }

    let left = base + normal * head_half;
    let right = base - normal * head_half;
    let mut pb = PathBuilder::new();
    pb.move_to(b.x, b.y);
    pb.line_to(left.x, left.y);
    pb.line_to(right.x, right.y);
    pb.close();
    paths.extend(pb.finish());
    paths
}

/// Mean brightness (0..1) of `r` in the picture, sampled on a coarse grid. It
/// comes from the whole base image, so every tile of a partial repaint agrees.
fn mean_luma(base: PixmapRef, r: emath::Rect) -> f32 {
    let (w, h) = (base.width() as f32, base.height() as f32);
    let (x0, y0) = (r.min.x.clamp(0.0, w - 1.0), r.min.y.clamp(0.0, h - 1.0));
    let (x1, y1) = (r.max.x.clamp(0.0, w - 1.0), r.max.y.clamp(0.0, h - 1.0));
    const N: usize = 24;
    let (mut sum, mut count) = (0.0, 0.0);
    for j in 0..N {
        for i in 0..N {
            let x = x0 + (x1 - x0) * (i as f32 + 0.5) / N as f32;
            let y = y0 + (y1 - y0) * (j as f32 + 0.5) / N as f32;
            if let Some(px) = base.pixel(x as u32, y as u32) {
                // Premultiplied: see-through (live screen) pixels count as dark.
                sum += 0.2126 * px.red() as f32 + 0.7152 * px.green() as f32 + 0.0722 * px.blue() as f32;
                count += 255.0;
            }
        }
    }
    if count > 0.0 { sum / count } else { 0.0 }
}

/// Straight or bent stroke from `a` to `b`, hand-drawn.
fn rough_segment(rough: &mut Rough, pb: &mut PathBuilder, a: Pos2, b: Pos2, bend: Option<Pos2>) {
    match bend {
        None => rough.line(pb, a, b),
        Some(h) => {
            let c = bend_control(a, b, h);
            let n = ((a.distance(h) + h.distance(b)) / 40.0).clamp(6.0, 24.0) as usize;
            let points: Vec<Pos2> = (0..=n).map(|i| quad_point(a, c, b, i as f32 / n as f32)).collect();
            rough.curve(pb, &points);
        }
    }
}

/// Strokes sketch lines with round ends, the way a marker leaves them.
fn stroke_sketch(pixmap: &mut Pixmap, pb: PathBuilder, color: [u8; 4], width: f32, t: Transform) {
    if let Some(path) = pb.finish() {
        pixmap.stroke_path(&path, &paint(color, 1.0), &round_stroke(width * 0.8), t, None);
    }
}

/// Corner radius of rectangles: soft, but never a pill.
fn box_radius(r: emath::Rect, w: f32, scale: f32) -> f32 {
    (r.width().min(r.height()) * 0.2).min(16.0 * scale).max(w * 1.2)
}

fn draw_shape(pixmap: &mut Pixmap, shape: &Shape, scale: f32, t: Transform, base: PixmapRef) {
    let style = &shape.style;
    let w = style.stroke_width(scale);
    let sketch = style.look == Look::Sketch;
    let mut rough = Rough::new(shape.id, scale);
    match &shape.kind {
        Kind::Pen(points) => {
            let outline = freehand::outline(points, &freehand::Options::pen(w * 1.6), true);
            if let Some(path) = freehand::to_path(&outline) {
                pixmap.fill_path(&path, &paint(style.color, 1.0), FillRule::Winding, t, None);
            }
        }
        Kind::Highlighter(points) => {
            let hw = style.highlighter_width(scale);
            let smoothed: Vec<Pos2> = if points.len() > 2 {
                let options = freehand::Options { size: hw, thinning: 0.0, smoothing: 0.5, streamline: 0.5 };
                let dense = freehand::resample(points, &vec![0.0; points.len()], 3.0).0;
                freehand::stroke_points(&dense, &options, true).iter().map(|p| p.point).collect()
            } else {
                points.clone()
            };
            if let Some(path) = smooth_open_path(&smoothed) {
                let mut p = paint(style.color, 0.55);
                p.blend_mode = BlendMode::Multiply;
                pixmap.stroke_path(&path, &p, &round_stroke(hw), t, None);
            }
        }
        Kind::Marker(r) => {
            let path = if sketch { rough.swipe(*r) } else { rounded_rect(r.min.x, r.min.y, r.width(), r.height(), 3.0 * scale) };
            let Some(path) = path else { return };
            // Like a real highlighter: on light backgrounds multiply keeps dark text
            // dark, on dark ones screen keeps light text light.
            let p = if mean_luma(base, *r) >= 0.45 {
                let mut p = paint(style.color, 0.6);
                p.blend_mode = BlendMode::Multiply;
                p
            } else {
                let mut p = paint(style.color, 0.5);
                p.blend_mode = BlendMode::Screen;
                p
            };
            pixmap.fill_path(&path, &p, FillRule::Winding, t, None);
        }
        Kind::Line { a, b, bend } => {
            if sketch {
                let mut pb = PathBuilder::new();
                rough_segment(&mut rough, &mut pb, *a, *b, *bend);
                stroke_sketch(pixmap, pb, style.color, w, t);
            } else if let Some(path) = segment_path(*a, *b, *bend) {
                pixmap.stroke_path(&path, &paint(style.color, 1.0), &round_stroke(w), t, None);
            }
        }
        Kind::Arrow { a, b, bend } => {
            if sketch {
                let mut pb = PathBuilder::new();
                rough_segment(&mut rough, &mut pb, *a, *b, *bend);
                // Two strokes at the tip, along the direction the shaft arrives in.
                let from = bend.map_or(*a, |h| quad_point(*a, bend_control(*a, *b, h), *b, 0.85));
                let dir = unit(*b - from);
                let len = a.distance(*b);
                if dir != Vec2::ZERO && len > 1.0 {
                    let head = (10.0 * scale + w * 3.2).min(len * 0.45);
                    for side in [-1.0f32, 1.0] {
                        let (sin, cos) = (side * 0.48f32).sin_cos();
                        let back = vec2(-dir.x * cos + dir.y * sin, -dir.x * sin - dir.y * cos);
                        rough.line(&mut pb, *b, *b + back * head);
                    }
                }
                stroke_sketch(pixmap, pb, style.color, w, t);
            } else {
                let p = paint(style.color, 1.0);
                let soften = Stroke { width: w * 0.35, line_join: LineJoin::Round, ..Default::default() };
                for path in arrow_paths(*a, *b, *bend, w) {
                    pixmap.fill_path(&path, &p, FillRule::Winding, t, None);
                    pixmap.stroke_path(&path, &p, &soften, t, None);
                }
            }
        }
        Kind::Rect(r) | Kind::Ellipse(r) => {
            let is_rect = matches!(shape.kind, Kind::Rect(_));
            let radius = box_radius(*r, w, scale);
            let path = if is_rect {
                rounded_rect(r.min.x, r.min.y, r.width(), r.height(), radius)
            } else {
                skia_rect(*r).and_then(PathBuilder::from_oval)
            };
            let Some(path) = path else { return };
            if style.fill != FillMode::Outline {
                let alpha = if style.fill == FillMode::Solid { 1.0 } else { 0.22 };
                pixmap.fill_path(&path, &paint(style.color, alpha), FillRule::Winding, t, None);
                if style.fill == FillMode::Solid && !sketch {
                    return;
                }
            }
            if sketch {
                let mut pb = PathBuilder::new();
                if is_rect {
                    rough.rounded_rect(&mut pb, *r, radius);
                } else {
                    rough.ellipse(&mut pb, r.center(), r.width() / 2.0, r.height() / 2.0);
                }
                stroke_sketch(pixmap, pb, style.color, w, t);
            } else {
                let stroke = Stroke { width: w, line_join: LineJoin::Round, ..Default::default() };
                pixmap.stroke_path(&path, &paint(style.color, 1.0), &stroke, t, None);
            }
        }
        Kind::Text { pos, text } => {
            let em = style.font_em(scale);
            let layout = text::layout(text, em, style.fonts());
            let glyphs = layout.path(*pos);
            // The handwriting face is thin: a hairline of its own color gives it marker weight.
            let ink = |pixmap: &mut Pixmap, path: &tiny_skia::Path, color: [u8; 4]| {
                pixmap.fill_path(path, &paint(color, 1.0), FillRule::Winding, t, None);
                if sketch {
                    pixmap.stroke_path(path, &paint(color, 1.0), &round_stroke(em * 0.045), t, None);
                }
            };
            match style.text {
                TextStyle::Plain => {
                    if let Some(path) = &glyphs {
                        ink(pixmap, path, style.color);
                    }
                }
                TextStyle::Outline => {
                    if let Some(path) = &glyphs {
                        pixmap.stroke_path(path, &paint(style.second_color(), 1.0), &round_stroke(em * 0.2), t, None);
                        ink(pixmap, path, style.color);
                    }
                }
                TextStyle::Label => {
                    let r = label_frame(&layout, *pos);
                    let bg = if sketch {
                        rough.label(r, em * 0.3)
                    } else {
                        rounded_rect(r.min.x, r.min.y, r.width(), r.height(), r.height() / 2.0)
                    };
                    if let Some(bg) = bg {
                        pixmap.fill_path(&bg, &paint(style.color, 1.0), FillRule::Winding, t, None);
                    }
                    if let Some(path) = &glyphs {
                        ink(pixmap, path, style.second_color());
                    }
                }
            }
        }
        Kind::Step { center, n } => {
            let r = style.step_radius(scale);
            if sketch {
                if let Some(c) = PathBuilder::from_circle(center.x, center.y, r) {
                    pixmap.fill_path(&c, &paint(style.color, 1.0), FillRule::Winding, t, None);
                }
                let mut pb = PathBuilder::new();
                rough.ellipse(&mut pb, *center, r, r);
                stroke_sketch(pixmap, pb, style.color, (r * 0.16).max(2.0 * scale), t);
            } else {
                // A light rim keeps the badge readable on any background.
                let rim = (r * 0.16).max(2.0 * scale);
                if let Some(c) = PathBuilder::from_circle(center.x, center.y, r + rim) {
                    pixmap.fill_path(&c, &paint([0xFA, 0xFA, 0xFA, 0xFF], 1.0), FillRule::Winding, t, None);
                }
                if let Some(c) = PathBuilder::from_circle(center.x, center.y, r) {
                    pixmap.fill_path(&c, &paint(style.color, 1.0), FillRule::Winding, t, None);
                }
            }
            let label = n.to_string();
            let em = r * match (label.len(), sketch) {
                (1, true) => 1.35,
                (2, true) => 1.1,
                (_, true) => 0.85,
                (1, false) => 1.15,
                (2, false) => 0.95,
                (_, false) => 0.72,
            };
            if let Some(path) = text::layout(&label, em, style.fonts()).path(pos2(0.0, 0.0)) {
                let b = path.bounds();
                let shift = Transform::from_translate(center.x - (b.left() + b.right()) / 2.0, center.y - (b.top() + b.bottom()) / 2.0);
                let t = t.pre_concat(shift);
                let ink = paint(style.contrast_color(), 1.0);
                pixmap.fill_path(&path, &ink, FillRule::Winding, t, None);
                if sketch {
                    pixmap.stroke_path(&path, &ink, &round_stroke(em * 0.05), t, None);
                }
            }
        }
        // Effects are layers of the base; pictures are drawn by `render_board`.
        Kind::Blur(_) | Kind::Pixelate(_) | Kind::Spotlight(_) | Kind::Image { .. } => {}
    }
}

fn darken_outside_spotlights(dst: &mut Pixmap, doc: &Document, region: IRect, dim: u8) {
    let spots: Vec<emath::Rect> =
        doc.shapes.iter().filter_map(|s| if let Kind::Spotlight(r) = s.kind { Some(r) } else { None }).collect();
    if spots.is_empty() && dim == 0 {
        return;
    }
    let Some(mut mask) = Mask::new(dst.width(), dst.height()) else { return };
    let t = Transform::from_translate(-region.x0 as f32, -region.y0 as f32);
    for r in &spots {
        if let Some(hole) = rounded_rect(r.min.x, r.min.y, r.width(), r.height(), 4.0 * doc.scale) {
            mask.fill_path(&hole, FillRule::Winding, true, t);
        }
    }
    mask.invert();
    let mut shade = Paint::default();
    // A spotlight needs real contrast; the plain screen-mode dim is only a hint.
    let alpha = if spots.is_empty() { dim } else { dim.max(150) };
    shade.set_color(Color::from_rgba8(0, 0, 0, alpha));
    if let Some(all) = Rect::from_xywh(0.0, 0.0, dst.width() as f32, dst.height() as f32) {
        dst.fill_rect(all, &shade, Transform::identity(), Some(&mask));
    }
}

/// Blur / pixelate results, kept until the effect shape changes, so moving
/// other shapes across an effect does not recompute it every frame.
#[derive(Default)]
pub struct EffectCache {
    entries: HashMap<u64, (u64, IRect, Pixmap)>,
}

impl EffectCache {
    fn get(&mut self, base: PixmapRef, shape: &Shape, scale: f32) -> Option<&(u64, IRect, Pixmap)> {
        let fingerprint = shape.fingerprint();
        let fresh = self.entries.get(&shape.id).is_some_and(|(f, _, _)| *f == fingerprint);
        if !fresh {
            let image = IRect::new(0, 0, base.width() as i32, base.height() as i32);
            let rect = match shape.kind {
                Kind::Blur(r) | Kind::Pixelate(r) => IRect::covering(r),
                _ => return None,
            };
            let area = rect.intersect(&image);
            let mut layer = Pixmap::new(area.width().max(1) as u32, area.height().max(1) as u32)?;
            match shape.kind {
                Kind::Blur(_) => effects::blur(base, rect, shape.style.blur_radius(scale), area, &mut layer),
                Kind::Pixelate(_) => effects::pixelate(base, rect, shape.style.pixel_block(scale), area, &mut layer),
                _ => {}
            }
            self.entries.insert(shape.id, (fingerprint, area, layer));
        }
        self.entries.get(&shape.id)
    }

    fn retain(&mut self, doc: &Document) {
        let ids: HashSet<u64> = doc.shapes.iter().filter(|s| s.is_effect()).map(|s| s.id).collect();
        self.entries.retain(|id, _| ids.contains(id));
    }
}

/// Renders `region` of the document: screenshot, effects, then shapes.
/// The picture as saved: without the screen-mode dim, which only marks draw
/// mode on screen (spotlights still darken around themselves).
pub fn render_region(base: PixmapRef, doc: &Document, region: IRect, cache: &mut EffectCache) -> Option<Pixmap> {
    render_region_dimmed(base, doc, region, cache, 0)
}

/// `render_region` with the plain dim (outside spotlights) set to `dim`.
fn render_region_dimmed(base: PixmapRef, doc: &Document, region: IRect, cache: &mut EffectCache, dim: u8) -> Option<Pixmap> {
    let image = IRect::new(0, 0, base.width() as i32, base.height() as i32);
    let r = region.intersect(&image);
    if r.is_empty() {
        return None;
    }
    let mut out = Pixmap::new(r.width() as u32, r.height() as u32)?;
    effects::copy_region(base, image, &mut out, r);
    let scale = doc.scale;
    for shape in doc.shapes.iter().filter(|s| doc.shown(s)) {
        if matches!(shape.kind, Kind::Blur(_) | Kind::Pixelate(_))
            && let Some((_, area, layer)) = cache.get(base, shape, scale)
            && !area.intersect(&r).is_empty()
        {
            effects::copy_region(layer.as_ref(), *area, &mut out, r);
        }
    }
    darken_outside_spotlights(&mut out, doc, r, dim);

    let t = Transform::from_translate(-r.x0 as f32, -r.y0 as f32);
    for shape in doc.shapes.iter().filter(|s| !s.is_effect() && doc.shown(s)) {
        if !shape.paint_bounds(scale).intersect(&r).is_empty() {
            draw_shape(&mut out, shape, scale, t, base);
        }
    }
    Some(out)
}

pub fn pixmap_from_image(image: &RgbaImage) -> Pixmap {
    let size = tiny_skia::IntSize::from_wh(image.width().max(1), image.height().max(1)).expect("non-zero size");
    let mut data = image.as_raw().clone();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u16;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
    Pixmap::from_vec(data, size).expect("buffer matches size")
}

fn image_from_pixmap(p: &Pixmap) -> RgbaImage {
    let data: Vec<u8> = p
        .pixels()
        .iter()
        .flat_map(|px| {
            let c = px.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    RgbaImage::from_raw(p.width(), p.height(), data).expect("buffer matches size")
}

/// Final image of a picture's document: everything rendered and cropped.
pub fn export_picture(image: &Arc<RgbaImage>, doc: &Document) -> Option<RgbaImage> {
    export(Picture::new(image.clone()).as_ref(), doc, &mut EffectCache::default())
}

/// Final image: everything rendered and cropped.
pub fn export(base: PixmapRef, doc: &Document, cache: &mut EffectCache) -> Option<RgbaImage> {
    render_region(base, doc, doc.visible(), cache).map(|p| image_from_pixmap(&p))
}

/// Background of a board where nothing is drawn (exported images get it too).
/// Soft graphite: lighter than the window chrome, so the bars float above it.
pub const BOARD_BG: [u8; 4] = [0x1f, 0x20, 0x23, 0xff];

/// Board pictures read as premultiplied pixels (an opaque one in place, see
/// [`Picture`]), each with smaller copies for zooming out (a 4x smaller
/// picture sampled bilinearly would shimmer).
#[derive(Default)]
pub struct ImageCache {
    levels: HashMap<u64, (Picture, Vec<Pixmap>)>,
}

impl ImageCache {
    fn level(&mut self, doc: &Document, asset: u64, scale: f32) -> Option<PixmapRef<'_>> {
        if !self.levels.contains_key(&asset) {
            let image = doc.assets.get(asset)?;
            self.levels.insert(asset, (Picture::new(image.clone()), Vec::new()));
        }
        let (picture, smaller) = self.levels.get_mut(&asset)?;
        // Each level halves the size; use the smallest one still at least as big as shown.
        let mut wanted = 0;
        let mut s = scale;
        while s < 0.5 {
            s *= 2.0;
            wanted += 1;
        }
        while smaller.len() < wanted {
            let last = smaller.last().map_or_else(|| picture.as_ref(), |p| p.as_ref());
            if last.width() < 16 || last.height() < 16 {
                break;
            }
            let mut half = Pixmap::new(last.width().div_ceil(2), last.height().div_ceil(2))?;
            half.draw_pixmap(
                0,
                0,
                last,
                &PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() },
                Transform::from_scale(half.width() as f32 / last.width() as f32, half.height() as f32 / last.height() as f32),
                None,
            );
            smaller.push(half);
        }
        Some(match wanted.min(smaller.len()) {
            0 => picture.as_ref(),
            n => smaller[n - 1].as_ref(),
        })
    }

    /// Forgets pictures no shape uses any more.
    pub fn retain(&mut self, doc: &Document) {
        self.levels.retain(|id, _| doc.shapes.iter().any(|s| matches!(s.kind, Kind::Image { asset, .. } if asset == *id)));
    }
}

/// Renders the board area that starts at `origin` (board coordinates) into a
/// `width` x `height` pixmap at `zoom` pixels per board unit. Without `bg` the
/// empty board stays transparent (the window paints its grid under it).
pub fn render_board(doc: &Document, images: &mut ImageCache, origin: Pos2, zoom: f32, width: u32, height: u32, bg: Option<[u8; 4]>) -> Option<Pixmap> {
    render_board_with(doc, images, origin, zoom, width, height, bg, doc.shapes.len(), None)
}

/// Board tiles: [`render_board`] with every marker's grey taken from
/// `grays` (see [`marker_grays`]), so tiles that split a marker agree.
pub fn render_board_tile(doc: &Document, images: &mut ImageCache, origin: Pos2, zoom: f32, size: u32, grays: &HashMap<u64, u8>) -> Option<Pixmap> {
    render_board_with(doc, images, origin, zoom, size, size, None, doc.shapes.len(), Some(grays))
}

/// Side of a board tile in device pixels.
pub const BOARD_TILE: u32 = 256;

/// The grey each shown board marker blends against: the mean luma of the
/// shapes under it on the board colour, measured on a small render of its
/// rect. `cache` keeps a grey until what lies under the marker changes.
pub fn marker_grays(doc: &Document, images: &mut ImageCache, cache: &mut HashMap<u64, (u64, u8)>) -> HashMap<u64, u8> {
    let mut grays = HashMap::new();
    for (index, shape) in doc.shapes.iter().enumerate() {
        let Kind::Marker(r) = &shape.kind else { continue };
        if !doc.shown(shape) {
            continue;
        }
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&(r.min.x.to_bits(), r.min.y.to_bits(), r.max.x.to_bits(), r.max.y.to_bits()), &mut hasher);
        for below in doc.shapes[..index].iter().filter(|s| doc.shown(s) && s.paint_bounds(doc.scale).to_rect().intersects(*r)) {
            std::hash::Hash::hash(&(below.id, below.fingerprint(), grays.get(&below.id)), &mut hasher);
        }
        let key = std::hash::Hasher::finish(&hasher);
        let gray = match cache.get(&shape.id) {
            Some((k, gray)) if *k == key => *gray,
            _ => {
                // Enough pixels for `mean_luma`'s 24 x 24 samples.
                let zoom = (48.0 / r.width().max(r.height()).max(1.0)).min(1.0);
                let (w, h) = ((r.width() * zoom).ceil().max(1.0) as u32, (r.height() * zoom).ceil().max(1.0) as u32);
                let under = render_board_with(doc, images, r.min, zoom, w, h, Some(BOARD_BG), index, Some(&grays));
                let gray = under.map_or(0, |p| (mean_luma(p.as_ref(), emath::Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32))) * 255.0).round() as u8);
                cache.insert(shape.id, (key, gray));
                gray
            }
        };
        grays.insert(shape.id, gray);
    }
    cache.retain(|id, _| grays.contains_key(id));
    grays
}

/// Renders the shapes before `upto`; markers listed in `grays` use that grey
/// instead of sampling what this render has under them.
#[allow(clippy::too_many_arguments)]
fn render_board_with(doc: &Document, images: &mut ImageCache, origin: Pos2, zoom: f32, width: u32, height: u32, bg: Option<[u8; 4]>, upto: usize, grays: Option<&HashMap<u64, u8>>) -> Option<Pixmap> {
    let mut out = Pixmap::new(width.max(1), height.max(1))?;
    let backdrop = bg.unwrap_or(BOARD_BG);
    if let Some(c) = bg {
        out.fill(Color::from_rgba8(c[0], c[1], c[2], c[3]));
    }
    // The marker picks its blend from what is under it: the board colour.
    let mut base = Pixmap::new(1, 1)?;
    base.fill(Color::from_rgba8(backdrop[0], backdrop[1], backdrop[2], 255));
    let t = Transform::from_scale(zoom, zoom).pre_translate(-origin.x, -origin.y);
    let view = emath::Rect::from_min_size(origin, vec2(width as f32, height as f32) / zoom);
    for shape in doc.shapes[..upto.min(doc.shapes.len())].iter().filter(|s| doc.shown(s)) {
        if !shape.paint_bounds(doc.scale).to_rect().intersects(view) {
            continue;
        }
        match &shape.kind {
            Kind::Image { rect, asset } => {
                let Some(image) = doc.assets.get(*asset) else { continue };
                let shown = rect.width() / image.width().max(1) as f32 * zoom;
                let Some(level) = images.level(doc, *asset, shown) else { continue };
                let (sx, sy) = (rect.width() / level.width() as f32, rect.height() / level.height() as f32);
                // At 100% and above a picture keeps crisp pixels; smaller, it is smoothed.
                let quality = if shown >= 0.99 { tiny_skia::FilterQuality::Nearest } else { tiny_skia::FilterQuality::Bilinear };
                out.draw_pixmap(
                    0,
                    0,
                    level,
                    &PixmapPaint { quality, ..Default::default() },
                    t.pre_translate(rect.min.x, rect.min.y).pre_scale(sx, sy),
                    None,
                );
            }
            Kind::Marker(r) => {
                let gray = match grays.and_then(|g| g.get(&shape.id)) {
                    Some(gray) => *gray,
                    None => {
                        let area = emath::Rect::from_min_max(((r.min - origin) * zoom).to_pos2(), ((r.max - origin) * zoom).to_pos2());
                        (mean_luma(out.as_ref(), area) * 255.0).round() as u8
                    }
                };
                base.fill(Color::from_rgba8(gray, gray, gray, 255));
                draw_shape(&mut out, shape, doc.scale, t, base.as_ref());
            }
            _ => draw_shape(&mut out, shape, doc.scale, t, base.as_ref()),
        }
    }
    Some(out)
}

/// The whole board as one picture, at one pixel per board unit plus a margin.
pub fn export_board(doc: &Document, images: &mut ImageCache) -> Option<RgbaImage> {
    let bounds = doc.content_bounds()?.expand(24);
    if !export_size_allowed(bounds.width(), bounds.height()) { return None }
    render_board(doc, images, pos2(bounds.x0 as f32, bounds.y0 as f32), 1.0, bounds.width() as u32, bounds.height() as u32, Some(BOARD_BG))
        .map(|p| image_from_pixmap(&p))
}

pub fn export_size_allowed(width: i32, height: i32) -> bool {
    width > 0 && height > 0 && width <= 16384 && height <= 16384 && i64::from(width) * i64::from(height) <= 32_000_000
}

pub fn preview_board(doc: &Document) -> Option<RgbaImage> {
    let bounds = doc.content_bounds().unwrap_or(IRect::new(0, 0, 464, 292)).expand(24);
    let zoom = (464.0 / bounds.width().max(1) as f32).min(292.0 / bounds.height().max(1) as f32).min(1.0);
    render_board(doc, &mut Default::default(), pos2(bounds.x0 as f32, bounds.y0 as f32), zoom, 464, 292, Some(BOARD_BG)).map(|p| image_from_pixmap(&p))
}

#[derive(Clone, Copy)]
struct Seen {
    id: u64,
    fingerprint: u64,
    bounds: IRect,
    spotlight: bool,
}

/// What changed between two frames; `None` when nothing needs repainting.
fn dirty_region(prev: &[Seen], cur: &[Seen], full: IRect) -> Option<IRect> {
    let prev_map: HashMap<u64, &Seen> = prev.iter().map(|s| (s.id, s)).collect();
    let cur_ids: HashSet<u64> = cur.iter().map(|s| s.id).collect();
    let mut dirty = IRect::EMPTY;
    let mut everything = false;
    for s in cur {
        match prev_map.get(&s.id) {
            None => {
                dirty = dirty.union(&s.bounds);
                everything |= s.spotlight;
            }
            Some(p) if p.fingerprint != s.fingerprint => {
                dirty = dirty.union(&s.bounds).union(&p.bounds);
                everything |= s.spotlight || p.spotlight;
            }
            _ => {}
        }
    }
    for p in prev.iter().filter(|p| !cur_ids.contains(&p.id)) {
        dirty = dirty.union(&p.bounds);
        everything |= p.spotlight;
    }
    let prev_order = prev.iter().map(|s| s.id).filter(|id| cur_ids.contains(id));
    let cur_order = cur.iter().map(|s| s.id).filter(|id| prev_map.contains_key(id));
    if !prev_order.eq(cur_order) {
        everything = true;
    }
    if everything {
        Some(full)
    } else {
        let d = dirty.intersect(&full);
        (!d.is_empty()).then_some(d)
    }
}

/// The picture under the shapes, read as premultiplied pixels.
///
/// An opaque picture is already premultiplied, so it is read in place
/// (screenshots, nearly always); only one with transparency gets a copy.
pub struct Picture {
    image: Arc<RgbaImage>,
    premultiplied: Option<Pixmap>,
}

impl Picture {
    pub fn new(image: Arc<RgbaImage>) -> Self {
        // Opaque and fully clear pixels read the same premultiplied, so such a
        // picture (a screenshot; the clear base of live draw mode) needs no copy.
        let in_place = image.pixels().all(|p| p.0[3] == 255 || p.0 == [0; 4]);
        let premultiplied = (!in_place || image.width() == 0 || image.height() == 0).then(|| pixmap_from_image(&image));
        Self { image, premultiplied }
    }

    pub fn as_ref(&self) -> PixmapRef<'_> {
        match &self.premultiplied {
            Some(p) => p.as_ref(),
            None => PixmapRef::from_bytes(self.image.as_raw(), self.image.width(), self.image.height()).expect("buffer matches size"),
        }
    }

    pub fn image(&self) -> &Arc<RgbaImage> {
        &self.image
    }
}

/// The picture under the shapes and what was last drawn over it. The drawn
/// pixels themselves live with the view (as tiles): `sync` hands it patches.
pub struct Canvas {
    base: Picture,
    /// The base is clear (live draw mode): the plain dim is left to the view,
    /// so empty parts of the screen stay clear tiles that are never uploaded.
    dim_apart: bool,
    drawn: bool,
    seen: Vec<Seen>,
    effects: EffectCache,
    force_full: bool,
}

impl Canvas {
    pub fn new(image: Arc<RgbaImage>) -> Self {
        Self { base: Picture::new(image), dim_apart: false, drawn: false, seen: Vec::new(), effects: EffectCache::default(), force_full: false }
    }

    pub fn size(&self) -> Vec2 {
        let image = self.base.image();
        vec2(image.width() as f32, image.height() as f32)
    }

    pub fn export(&mut self, doc: &Document) -> Option<RgbaImage> {
        export(self.base.as_ref(), doc, &mut self.effects)
    }

    /// Whether the plain dim is painted by the view (see `dim_apart`).
    pub fn set_dim_apart(&mut self, apart: bool) {
        if self.dim_apart != apart {
            self.dim_apart = apart;
            self.force_full = true;
        }
    }

    /// The dim the view paints under the picture: with `dim_apart`, unless a
    /// spotlight needs the dim cut around it in the pixels.
    pub fn dim_for_view(&self, doc: &Document) -> Option<u8> {
        (self.dim_apart && doc.dim > 0 && !doc.shapes.iter().any(|s| matches!(s.kind, Kind::Spotlight(_)))).then_some(doc.dim)
    }

    /// Swaps the picture under the shapes (live and frozen screen); repaints everything.
    pub fn set_base(&mut self, image: Arc<RgbaImage>) {
        self.base = Picture::new(image);
        self.effects = EffectCache::default();
        self.seen.clear();
        self.drawn = false;
        self.force_full = true;
    }

    /// Re-renders what changed since the last call: the changed rect of the
    /// picture and its new pixels (premultiplied RGBA), or `None` when
    /// nothing changed. The first call after `new` or `set_base` covers all.
    pub fn sync(&mut self, doc: &Document) -> Option<(IRect, Pixmap)> {
        let size = self.size();
        let full = IRect::new(0, 0, size.x as i32, size.y as i32);
        let cur: Vec<Seen> = doc
            .shapes
            .iter()
            .map(|s| Seen {
                id: s.id,
                // A shape hidden in the layers looks the same but must go away.
                fingerprint: s.fingerprint() ^ u64::from(!doc.shown(s)).wrapping_mul(0x9e37_79b9_7f4a_7c15),
                bounds: s.paint_bounds(doc.scale),
                spotlight: matches!(s.kind, Kind::Spotlight(_)),
            })
            .collect();
        let region = if !self.drawn || std::mem::take(&mut self.force_full) { Some(full) } else { dirty_region(&self.seen, &cur, full) };
        self.seen = cur;
        self.effects.retain(doc);
        let region = region?;
        let dim = if self.dim_for_view(doc).is_some() { 0 } else { doc.dim };
        let rendered = render_region_dimmed(self.base.as_ref(), doc, region, &mut self.effects, dim)?;
        self.drawn = true;
        Some((region.intersect(&full), rendered))
    }
}

