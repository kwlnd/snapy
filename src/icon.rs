//! The Snapy logo, drawn in code so there are no binary assets to ship:
//! a graphite tile with a lit rim, white capture-frame corners and an ink swoosh.

use tiny_skia::{Color, GradientStop, LineCap, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode, Stroke, Transform};

use crate::editor::render::rounded_rect;

/// Straight (non-premultiplied) RGBA pixels of a `size`×`size` icon.
pub fn rgba(size: u32) -> Vec<u8> {
    straight(&logo(size))
}

/// The logo with a red dot in the corner, shown in the tray while recording.
pub fn recording_rgba(size: u32) -> Vec<u8> {
    let mut pixmap = logo(size);
    let s = size as f32 / 64.0;
    let mut red = Paint::default();
    red.anti_alias = true;
    red.set_color_rgba8(0xEF, 0x53, 0x50, 0xFF);
    let mut ring = Paint::default();
    ring.anti_alias = true;
    ring.set_color_rgba8(0x0A, 0x0A, 0x0A, 0xFF);
    for (paint, r) in [(&ring, 17.0), (&red, 13.0)] {
        if let Some(dot) = PathBuilder::from_circle(46.0 * s, 46.0 * s, r * s) {
            pixmap.fill_path(&dot, paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
        }
    }
    straight(&pixmap)
}

fn straight(pixmap: &Pixmap) -> Vec<u8> {
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

fn logo(size: u32) -> Pixmap {
    let mut pixmap = Pixmap::new(size, size).expect("icon size is non-zero");
    let s = size as f32 / 64.0;

    let tile = rounded_rect(2.0 * s, 2.0 * s, 60.0 * s, 60.0 * s, 15.0 * s).expect("valid tile");
    let mut paint = Paint::default();
    paint.anti_alias = true;
    paint.set_color_rgba8(0x14, 0x14, 0x14, 0xFF);
    pixmap.fill_path(&tile, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);

    // Rim: lit top-left corner fading to a faint bottom-right, like the glass chrome.
    let mut rim = Paint::default();
    rim.anti_alias = true;
    rim.shader = LinearGradient::new(
        Point::from_xy(2.0 * s, 2.0 * s),
        Point::from_xy(62.0 * s, 62.0 * s),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(255, 255, 255, 110)),
            GradientStop::new(0.35, Color::from_rgba8(255, 255, 255, 18)),
            GradientStop::new(1.0, Color::from_rgba8(255, 255, 255, 40)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .expect("valid gradient");
    let rim_stroke = Stroke { width: (1.5 * s).max(1.0), ..Default::default() };
    pixmap.stroke_path(&tile, &rim, &rim_stroke, Transform::identity(), None);

    let mut white = Paint::default();
    white.anti_alias = true;
    white.set_color_rgba8(0xFA, 0xFA, 0xFA, 0xFF);
    let stroke = Stroke { width: 4.5 * s, line_cap: LineCap::Round, ..Default::default() };

    let (a, b, l) = (14.0 * s, 50.0 * s, 10.0 * s);
    let mut corners = PathBuilder::new();
    for (x, y, dx, dy) in [(a, a, 1.0, 1.0), (b, a, -1.0, 1.0), (b, b, -1.0, -1.0), (a, b, 1.0, -1.0)] {
        corners.move_to(x + dx * l, y);
        corners.line_to(x, y);
        corners.line_to(x, y + dy * l);
    }
    if let Some(path) = corners.finish() {
        pixmap.stroke_path(&path, &white, &stroke, Transform::identity(), None);
    }

    let mut swoosh = PathBuilder::new();
    swoosh.move_to(21.0 * s, 39.0 * s);
    swoosh.cubic_to(27.0 * s, 25.0 * s, 33.0 * s, 47.0 * s, 43.0 * s, 26.0 * s);
    if let Some(path) = swoosh.finish() {
        let stroke = Stroke { width: 5.5 * s, line_cap: LineCap::Round, ..Default::default() };
        pixmap.stroke_path(&path, &white, &stroke, Transform::identity(), None);
    }

    pixmap
}

