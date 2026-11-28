//! Hand-drawn look, after rough.js (MIT) — the renderer behind Excalidraw.
//! Outlines are drawn twice with small wobbles. The wobbles come from a
//! generator seeded per shape, so a shape keeps its exact look while it moves.

use std::f32::consts::{PI, TAU};

use emath::{Pos2, Vec2, pos2, vec2};
use tiny_skia::PathBuilder;

pub struct Rough {
    seed: u32,
    /// Capture DPI scale: offsets are in screen pixels at 100%.
    scale: f32,
    roughness: f32,
    bowing: f32,
}

impl Rough {
    pub fn new(seed: u64, scale: f32) -> Self {
        let mixed = (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) as u32;
        Self { seed: (mixed % 0x7fff_fffe) + 1, scale, roughness: 1.0, bowing: 1.0 }
    }

    /// rough.js' LCG: the same sequence for the same seed.
    fn random(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(48271) & 0x7fff_ffff;
        self.seed as f32 / 2_147_483_648.0
    }

    fn offset(&mut self, min: f32, max: f32, gain: f32) -> f32 {
        self.roughness * gain * (self.random() * (max - min) + min)
    }

    fn jitter(&mut self, x: f32, gain: f32) -> f32 {
        self.offset(-x, x, gain)
    }

    fn jitter2(&mut self, x: f32) -> Vec2 {
        vec2(self.jitter(x, 1.0), self.jitter(x, 1.0))
    }

    fn max_offset(&self) -> f32 {
        2.0 * self.scale
    }

    /// A straight stroke, drawn twice.
    pub fn line(&mut self, pb: &mut PathBuilder, a: Pos2, b: Pos2) {
        self.line_pass(pb, a, b, false);
        self.line_pass(pb, a, b, true);
    }

    fn line_pass(&mut self, pb: &mut PathBuilder, a: Pos2, b: Pos2, overlay: bool) {
        let length = a.distance(b);
        let gain = if length < 200.0 * self.scale {
            1.0
        } else if length > 500.0 * self.scale {
            0.4
        } else {
            -0.0016668 * length / self.scale + 1.233334
        };
        let mut offset = self.max_offset();
        if offset * offset * 100.0 > length * length {
            offset = length / 10.0;
        }
        let half = offset / 2.0;
        let diverge = 0.2 + self.random() * 0.2;
        let bow = self.bowing * self.max_offset() / 200.0;
        let mid = vec2(self.jitter(bow * (b.y - a.y), gain), self.jitter(bow * (a.x - b.x), gain));
        let r = if overlay { half } else { offset };
        let start = a + vec2(self.jitter(r, gain), self.jitter(r, gain));
        pb.move_to(start.x, start.y);
        let d = b - a;
        let c1 = a + mid + d * diverge + vec2(self.jitter(r, gain), self.jitter(r, gain));
        let c2 = a + mid + d * 2.0 * diverge + vec2(self.jitter(r, gain), self.jitter(r, gain));
        let end = b + vec2(self.jitter(r, gain), self.jitter(r, gain));
        pb.cubic_to(c1.x, c1.y, c2.x, c2.y, end.x, end.y);
    }

    /// A smooth stroke through `points`, drawn twice.
    pub fn curve(&mut self, pb: &mut PathBuilder, points: &[Pos2]) {
        for spread in [1.0 + self.roughness * 0.2, 1.5 * (1.0 + self.roughness * 0.22)] {
            let r = spread * self.scale;
            let mut ps = Vec::with_capacity(points.len() + 2);
            let Some(&first) = points.first() else { return };
            ps.push(first + self.jitter2(r));
            ps.push(first + self.jitter2(r));
            for (i, &p) in points.iter().enumerate().skip(1) {
                ps.push(p + self.jitter2(r));
                if i == points.len() - 1 {
                    ps.push(p + self.jitter2(r));
                }
            }
            catmull_rom(pb, &ps);
        }
    }

    /// A cubic segment, drawn twice (rounded corners).
    pub fn bezier(&mut self, pb: &mut PathBuilder, from: Pos2, c1: Pos2, c2: Pos2, to: Pos2) {
        let spread = [self.max_offset() * 0.5, self.max_offset() * 0.65];
        for (i, r) in spread.into_iter().enumerate() {
            let start = if i == 0 { from } else { from + self.jitter2(spread[0]) };
            pb.move_to(start.x, start.y);
            let (c1, c2, to) = (c1 + self.jitter2(r), c2 + self.jitter2(r), to + self.jitter2(r));
            pb.cubic_to(c1.x, c1.y, c2.x, c2.y, to.x, to.y);
        }
    }

    /// An ellipse outline that overshoots where it closes, drawn twice.
    pub fn ellipse(&mut self, pb: &mut PathBuilder, center: Pos2, rx: f32, ry: f32) {
        let steps = 9.0f32;
        let size = (PI * 2.0 * ((rx * rx + ry * ry) / 2.0).sqrt() / self.scale).sqrt();
        let count = steps.max(steps / 200f32.sqrt() * size).ceil();
        let increment = TAU / count;
        let rx = rx + self.jitter(rx * 0.05, 1.0);
        let ry = ry + self.jitter(ry * 0.05, 1.0);
        let spread = self.offset(0.4, 1.0, 1.0);
        let overlap = increment * self.offset(0.1, spread, 1.0);
        let first = self.ellipse_points(center, rx, ry, increment, 1.0, overlap);
        catmull_rom(pb, &first);
        let second = self.ellipse_points(center, rx, ry, increment, 1.5, 0.0);
        catmull_rom(pb, &second);
    }

    fn ellipse_points(&mut self, c: Pos2, rx: f32, ry: f32, increment: f32, spread: f32, overlap: f32) -> Vec<Pos2> {
        let r = spread * self.scale;
        let at = |a: f32, k: f32| pos2(c.x + k * rx * a.cos(), c.y + k * ry * a.sin());
        let start = self.jitter(0.5, 1.0) - PI / 2.0;
        let mut points = vec![at(start - increment, 0.9) + self.jitter2(r)];
        let mut a = start;
        while a < TAU + start - 0.01 {
            points.push(at(a, 1.0) + self.jitter2(r));
            a += increment;
        }
        points.push(at(start + TAU + overlap * 0.5, 1.0) + self.jitter2(r));
        points.push(at(start + overlap, 0.98) + self.jitter2(r));
        points.push(at(start + overlap * 0.5, 0.9) + self.jitter2(r));
        points
    }

    /// A rounded rectangle: wobbly edges with hand-drawn corners.
    pub fn rounded_rect(&mut self, pb: &mut PathBuilder, r: emath::Rect, radius: f32) {
        let k = radius * 0.552_284_8;
        let (x0, y0, x1, y1) = (r.min.x, r.min.y, r.max.x, r.max.y);
        self.line(pb, pos2(x0 + radius, y0), pos2(x1 - radius, y0));
        if radius > 0.5 {
            self.bezier(pb, pos2(x1 - radius, y0), pos2(x1 - radius + k, y0), pos2(x1, y0 + radius - k), pos2(x1, y0 + radius));
        }
        self.line(pb, pos2(x1, y0 + radius), pos2(x1, y1 - radius));
        if radius > 0.5 {
            self.bezier(pb, pos2(x1, y1 - radius), pos2(x1, y1 - radius + k), pos2(x1 - radius + k, y1), pos2(x1 - radius, y1));
        }
        self.line(pb, pos2(x1 - radius, y1), pos2(x0 + radius, y1));
        if radius > 0.5 {
            self.bezier(pb, pos2(x0 + radius, y1), pos2(x0 + radius - k, y1), pos2(x0, y1 - radius + k), pos2(x0, y1 - radius));
        }
        self.line(pb, pos2(x0, y1 - radius), pos2(x0, y0 + radius));
        if radius > 0.5 {
            self.bezier(pb, pos2(x0, y0 + radius), pos2(x0, y0 + radius - k), pos2(x0 + radius - k, y0), pos2(x0 + radius, y0));
        }
    }

    /// One closed, gently uneven contour for a filled text label.
    pub fn label(&mut self, r: emath::Rect, radius: f32) -> Option<tiny_skia::Path> {
        let radius = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
        let j = (self.max_offset() * 0.75).min(radius * 0.25).min(r.height() / 8.0);
        let points = [
            r.left_top() + vec2(radius, 0.0), r.right_top() - vec2(radius, 0.0),
            r.right_top() + vec2(0.0, radius), r.right_bottom() - vec2(0.0, radius),
            r.right_bottom() - vec2(radius, 0.0), r.left_bottom() + vec2(radius, 0.0),
            r.left_bottom() - vec2(0.0, radius), r.left_top() + vec2(0.0, radius),
        ].map(|p| p + self.jitter2(j));
        let corners = [r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
        let mut pb = PathBuilder::new();
        pb.move_to(points[0].x, points[0].y);
        for (i, corner) in corners.into_iter().enumerate() {
            let (a, b, next) = (points[i * 2], points[i * 2 + 1], points[(i * 2 + 2) % 8]);
            let mid = a.lerp(b, 0.5) + self.jitter2(j * 1.5);
            pb.quad_to(mid.x, mid.y, b.x, b.y);
            let corner = corner + self.jitter2(j * 0.5);
            pb.quad_to(corner.x, corner.y, next.x, next.y);
        }
        pb.close();
        pb.finish()
    }

    /// A filled area with slightly uneven edges, like a marker swipe.
    pub fn swipe(&mut self, r: emath::Rect) -> Option<tiny_skia::Path> {
        let j = (self.max_offset() * 0.75).min(r.height() / 6.0);
        let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|p| p + self.jitter2(j));
        let mut pb = PathBuilder::new();
        pb.move_to(corners[0].x, corners[0].y);
        for i in 0..4 {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let mid = a.lerp(b, 0.5) + self.jitter2(j);
            pb.quad_to(mid.x, mid.y, b.x, b.y);
        }
        pb.close();
        pb.finish()
    }
}

/// Uniform Catmull-Rom through `ps[1..len-1]` (the ends are tangents), as in rough.js.
fn catmull_rom(pb: &mut PathBuilder, ps: &[Pos2]) {
    match ps.len() {
        0 | 1 => {}
        2 => {
            pb.move_to(ps[0].x, ps[0].y);
            pb.line_to(ps[1].x, ps[1].y);
        }
        3 => {
            pb.move_to(ps[1].x, ps[1].y);
            pb.line_to(ps[2].x, ps[2].y);
        }
        n => {
            pb.move_to(ps[1].x, ps[1].y);
            for i in 1..n - 2 {
                let c1 = ps[i] + (ps[i + 1] - ps[i - 1]) / 6.0;
                let c2 = ps[i + 1] + (ps[i] - ps[i + 2]) / 6.0;
                pb.cubic_to(c1.x, c1.y, c2.x, c2.y, ps[i + 1].x, ps[i + 1].y);
            }
        }
    }
}

