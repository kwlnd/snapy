//! Pressure-like variable-width ink strokes.
//!
//! Port of `perfect-freehand` by Steve Ruiz (MIT license,
//! https://github.com/steveruizok/perfect-freehand). Pressure is simulated
//! from pointer speed: slow strokes are thick, fast strokes thin out.

use emath::{Pos2, Vec2, pos2, vec2};

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Base diameter of the stroke.
    pub size: f32,
    /// How much speed affects width (0 = constant width).
    pub thinning: f32,
    /// Minimum distance between outline points, relative to `size`.
    pub smoothing: f32,
    /// How much the stroke lags behind the pointer to smooth jitter.
    pub streamline: f32,
}

impl Options {
    pub fn pen(size: f32) -> Self {
        Self { size, thinning: 0.55, smoothing: 0.5, streamline: 0.45 }
    }
}

const RATE_OF_PRESSURE_CHANGE: f32 = 0.275;
const FIXED_PI: f32 = std::f32::consts::PI + 0.0001;

#[derive(Clone, Copy, Debug)]
pub struct StrokePoint {
    pub point: Pos2,
    pub pressure: f32,
    pub vector: Vec2,
    pub distance: f32,
    pub running_length: f32,
}

fn lerp(a: Pos2, b: Pos2, t: f32) -> Pos2 {
    a + (b - a) * t
}

fn unit(v: Vec2) -> Vec2 {
    let len = v.length();
    if len == 0.0 { v } else { v / len }
}

fn perp(v: Vec2) -> Vec2 {
    vec2(v.y, -v.x)
}

fn rotate_around(p: Pos2, center: Pos2, angle: f32) -> Pos2 {
    let (s, c) = angle.sin_cos();
    let d = p - center;
    pos2(d.x * c - d.y * s + center.x, d.x * s + d.y * c + center.y)
}

/// Streamlined points with running length and direction.
pub fn stroke_points(input: &[Pos2], options: &Options, complete: bool) -> Vec<StrokePoint> {
    stroke_points_with_pressure(input, None, options, complete)
}

/// Like [`stroke_points`], carrying a pressure per input point when given.
fn stroke_points_with_pressure(input: &[Pos2], pressures: Option<&[f32]>, options: &Options, complete: bool) -> Vec<StrokePoint> {
    if input.is_empty() {
        return Vec::new();
    }
    let pressure_at = |i: usize| pressures.and_then(|p| p.get(i).copied()).unwrap_or(0.5);
    let t = 0.15 + (1.0 - options.streamline) * 0.85;
    let mut pts: Vec<Pos2> = input.to_vec();
    if pts.len() == 2 {
        let last = pts[1];
        pts.truncate(1);
        for i in 1..5 {
            pts.push(lerp(pts[0], last, i as f32 / 4.0));
        }
    }
    if pts.len() == 1 {
        pts.push(pts[0] + vec2(1.0, 1.0));
    }

    let mut out = vec![StrokePoint { point: pts[0], pressure: 0.25, vector: vec2(1.0, 1.0), distance: 0.0, running_length: 0.0 }];
    let mut reached_min_length = false;
    let mut running_length = 0.0;
    let max = pts.len() - 1;
    for (i, &input_point) in pts.iter().enumerate().skip(1) {
        let prev = *out.last().unwrap();
        let point = if complete && i == max { input_point } else { lerp(prev.point, input_point, t) };
        if point == prev.point {
            continue;
        }
        let distance = point.distance(prev.point);
        running_length += distance;
        if i < max && !reached_min_length {
            if running_length < options.size {
                continue;
            }
            reached_min_length = true;
        }
        out.push(StrokePoint {
            point,
            pressure: pressure_at(i),
            vector: unit(prev.point - point),
            distance,
            running_length,
        });
    }
    out[0].vector = out.get(1).map_or(Vec2::ZERO, |p| p.vector);
    out
}

fn radius(size: f32, thinning: f32, pressure: f32) -> f32 {
    size * (0.5 - thinning * (0.5 - pressure))
}

fn simulated_pressure(prev: f32, distance: f32, size: f32) -> f32 {
    let speed = (distance / size).min(1.0);
    let rp = (1.0 - speed).min(1.0);
    (prev + (rp - prev) * (speed * RATE_OF_PRESSURE_CHANGE)).min(1.0)
}

/// Centripetal Catmull-Rom point between `p1` and `p2` at `u` in 0..1.
fn catmull_rom(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, u: f32) -> Pos2 {
    let knot = |t: f32, a: Pos2, b: Pos2| t + a.distance(b).max(1e-3).sqrt();
    let (t0, t1) = (0.0, knot(0.0, p0, p1));
    let t2 = knot(t1, p1, p2);
    let t3 = knot(t2, p2, p3);
    let t = t1 + (t2 - t1) * u;
    let mix = |a: Pos2, b: Pos2, ta: f32, tb: f32| a + (b - a) * ((t - ta) / (tb - ta));
    let a1 = mix(p0, p1, t0, t1);
    let a2 = mix(p1, p2, t1, t2);
    let a3 = mix(p2, p3, t2, t3);
    let b1 = mix(a1, a2, t0, t2);
    let b2 = mix(a2, a3, t1, t3);
    mix(b1, b2, t1, t2)
}

/// Fills the gaps between sparse samples with a smooth curve. Fast mouse
/// movement reports few points; joining them with straight lines turns
/// circles into polygons. `values` (e.g. pressure) are interpolated linearly.
pub fn resample(points: &[Pos2], values: &[f32], spacing: f32) -> (Vec<Pos2>, Vec<f32>) {
    if points.len() < 3 {
        return (points.to_vec(), values.to_vec());
    }
    let n = points.len();
    let at = |i: isize| -> Pos2 {
        if i < 0 {
            points[0] + (points[0] - points[1])
        } else if i as usize >= n {
            points[n - 1] + (points[n - 1] - points[n - 2])
        } else {
            points[i as usize]
        }
    };
    let mut out_points = vec![points[0]];
    let mut out_values = vec![values[0]];
    for i in 0..n - 1 {
        let (p1, p2) = (points[i], points[i + 1]);
        let steps = (p1.distance(p2) / spacing).ceil().max(1.0) as usize;
        for k in 1..=steps {
            let u = k as f32 / steps as f32;
            let p = if k == steps { p2 } else { catmull_rom(at(i as isize - 1), p1, p2, at(i as isize + 2), u) };
            out_points.push(p);
            out_values.push(values[i] + (values[i + 1] - values[i]) * u);
        }
    }
    (out_points, out_values)
}

/// Polygon outlining the stroke (fill it with the non-zero rule).
pub fn outline(input: &[Pos2], options: &Options, complete: bool) -> Vec<Pos2> {
    if input.len() < 3 || options.thinning == 0.0 {
        let points = stroke_points(input, options, complete);
        return outline_from_points(&points, options, complete, true);
    }
    // Pressure from the real speed between samples, before densifying evens out the distances.
    let size = options.size;
    let mut prev = 0.5;
    let pressures: Vec<f32> = input
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let distance = if i == 0 { 0.0 } else { p.distance(input[i - 1]) };
            prev = simulated_pressure(prev, distance, size);
            prev
        })
        .collect();
    // Densify first, then streamline: smoothing sparse samples would cut the
    // corners of a fast circle and leave a cusp where the stroke ends.
    let (dense, dense_pressure) = resample(input, &pressures, (size * 0.2).clamp(0.75, 3.0));
    let points = stroke_points_with_pressure(&dense, Some(&dense_pressure), options, complete);
    outline_from_points(&points, options, complete, false)
}

pub fn outline_from_points(points: &[StrokePoint], options: &Options, complete: bool, simulate: bool) -> Vec<Pos2> {
    let size = options.size;
    if points.is_empty() || size <= 0.0 {
        return Vec::new();
    }
    let total_length = points[points.len() - 1].running_length;
    let min_distance = (size * options.smoothing).powi(2);

    let mut left: Vec<Pos2> = Vec::new();
    let mut right: Vec<Pos2> = Vec::new();

    let mut prev_pressure = points.iter().take(10).fold(points[0].pressure, |acc, p| {
        (acc + simulated_pressure(acc, p.distance, size)) / 2.0
    });
    let mut r = radius(size, options.thinning, points[points.len() - 1].pressure);
    let mut first_radius: Option<f32> = None;
    let mut prev_vector = points[0].vector;
    let mut pl = points[0].point;
    let mut pr = pl;
    let mut tl;
    let mut tr;
    let mut prev_sharp = false;

    for i in 0..points.len() {
        let StrokePoint { point, vector, distance, running_length, .. } = points[i];
        if i < points.len() - 1 && total_length - running_length < 3.0 {
            continue;
        }
        let pressure = if options.thinning != 0.0 {
            let p = if simulate { simulated_pressure(prev_pressure, distance, size) } else { points[i].pressure };
            r = radius(size, options.thinning, p);
            p
        } else {
            r = size / 2.0;
            points[i].pressure
        };
        if first_radius.is_none() {
            first_radius = Some(r);
        }
        r = r.max(0.01);

        let next_vector = if i < points.len() - 1 { points[i + 1].vector } else { vector };
        let next_dpr = if i < points.len() - 1 { vector.dot(next_vector) } else { 1.0 };
        let prev_dpr = vector.dot(prev_vector);
        let is_sharp = prev_dpr < 0.0 && !prev_sharp;
        let next_sharp = next_dpr < 0.0;

        if is_sharp || next_sharp {
            // Round the corner with a half-circle of points.
            let offset = perp(prev_vector) * r;
            let mut t = 0.0;
            tl = point;
            tr = point;
            while t <= 1.0 {
                tl = rotate_around(point - offset, point, FIXED_PI * t);
                left.push(tl);
                tr = rotate_around(point + offset, point, FIXED_PI * -t);
                right.push(tr);
                t += 1.0 / 13.0;
            }
            pl = tl;
            pr = tr;
            if next_sharp {
                prev_sharp = true;
            }
            continue;
        }
        prev_sharp = false;

        if i == points.len() - 1 {
            let offset = perp(vector) * r;
            left.push(point - offset);
            right.push(point + offset);
            continue;
        }

        let offset = perp(next_vector + (vector - next_vector) * next_dpr) * r;
        tl = point - offset;
        if i <= 1 || pl.distance_sq(tl) > min_distance {
            left.push(tl);
            pl = tl;
        }
        tr = point + offset;
        if i <= 1 || pr.distance_sq(tr) > min_distance {
            right.push(tr);
            pr = tr;
        }
        prev_pressure = pressure;
        prev_vector = vector;
    }

    let first_point = points[0].point;
    let last_point = if points.len() > 1 { points[points.len() - 1].point } else { first_point + vec2(1.0, 1.0) };

    if points.len() == 1 || left.is_empty() || right.is_empty() {
        // A dot.
        if !complete && points.len() > 1 {
            return Vec::new();
        }
        let rr = first_radius.unwrap_or(r);
        let start = first_point + unit(perp(first_point - last_point)) * -rr;
        let mut dot = Vec::new();
        let mut t = 1.0 / 13.0;
        while t <= 1.0 {
            dot.push(rotate_around(start, first_point, FIXED_PI * 2.0 * t));
            t += 1.0 / 13.0;
        }
        return dot;
    }

    // Round caps at both ends.
    let mut start_cap = Vec::new();
    let mut t = 1.0 / 13.0;
    while t <= 1.0 {
        start_cap.push(rotate_around(right[0], first_point, FIXED_PI * t));
        t += 1.0 / 13.0;
    }
    let direction = perp(-points[points.len() - 1].vector);
    let start = last_point + direction * r;
    let mut end_cap = Vec::new();
    let mut t = 1.0 / 29.0;
    while t < 1.0 {
        end_cap.push(rotate_around(start, last_point, FIXED_PI * 3.0 * t));
        t += 1.0 / 29.0;
    }

    let mut result = left;
    result.extend(end_cap);
    result.extend(right.into_iter().rev());
    result.extend(start_cap);
    result
}

/// Smooth closed path through the outline: quadratic curves via midpoints.
pub fn to_path(outline: &[Pos2]) -> Option<tiny_skia::Path> {
    if outline.len() < 3 {
        return None;
    }
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(outline[0].x, outline[0].y);
    for i in 0..outline.len() {
        let a = outline[i];
        let b = outline[(i + 1) % outline.len()];
        let mid = lerp(a, b, 0.5);
        pb.quad_to(a.x, a.y, mid.x, mid.y);
    }
    pb.close();
    pb.finish()
}

