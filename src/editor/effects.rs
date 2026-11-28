//! Pixel effects: blur and pixelate regions of the screenshot. Effects read
//! from the untouched screenshot so overlapping effects never compound.

use tiny_skia::{Pixmap, PixmapRef};

use crate::geom::IRect;

/// Three box-blur passes ≈ a Gaussian (premultiplied RGBA, edges clamped).
pub fn box_blur(data: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![0u8; data.len()];
    for _ in 0..3 {
        blur_pass(data, &mut tmp, w, h, radius, true);
        blur_pass(&tmp, data, w, h, radius, false);
    }
}

fn blur_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, horizontal: bool) {
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let index = |line: usize, i: usize| if horizontal { (line * w + i) * 4 } else { (i * w + line) * 4 };
    let window = (2 * r + 1) as u32;
    for line in 0..lines {
        let mut acc = [0u32; 4];
        for k in 0..=2 * r {
            let i = (k as isize - r as isize).clamp(0, len as isize - 1) as usize;
            let p = index(line, i);
            for c in 0..4 {
                acc[c] += src[p + c] as u32;
            }
        }
        for i in 0..len {
            let p = index(line, i);
            for c in 0..4 {
                dst[p + c] = ((acc[c] + window / 2) / window) as u8;
            }
            let add = index(line, (i + r + 1).min(len - 1));
            let sub = index(line, i.saturating_sub(r));
            for c in 0..4 {
                acc[c] = acc[c] + src[add + c] as u32 - src[sub + c] as u32;
            }
        }
    }
}

/// Copies `area` of `src` into a standalone buffer.
fn copy_out(src: PixmapRef, area: IRect) -> Vec<u8> {
    let stride = src.width() as usize * 4;
    let mut out = Vec::with_capacity(area.area() as usize * 4);
    for y in area.y0..area.y1 {
        let start = y as usize * stride + area.x0 as usize * 4;
        out.extend_from_slice(&src.data()[start..start + area.width() as usize * 4]);
    }
    out
}

/// Writes `buf` (covering `buf_area`) into `dst` (covering `dst_area`), limited to `clip`.
fn paste_region(buf: &[u8], buf_area: IRect, dst: &mut Pixmap, dst_area: IRect, clip: IRect) {
    let r = clip.intersect(&buf_area).intersect(&dst_area);
    if r.is_empty() {
        return;
    }
    let dst_stride = dst.width() as usize * 4;
    let buf_stride = buf_area.width() as usize * 4;
    let row = r.width() as usize * 4;
    let data = dst.data_mut();
    for y in r.y0..r.y1 {
        let s = (y - buf_area.y0) as usize * buf_stride + (r.x0 - buf_area.x0) as usize * 4;
        let d = (y - dst_area.y0) as usize * dst_stride + (r.x0 - dst_area.x0) as usize * 4;
        data[d..d + row].copy_from_slice(&buf[s..s + row]);
    }
}

/// Copies the overlap of two placed pixmaps: `src` covers `src_area`, `dst` covers `dst_area`.
pub fn copy_region(src: PixmapRef, src_area: IRect, dst: &mut Pixmap, dst_area: IRect) {
    paste_region(src.data(), src_area, dst, dst_area, src_area);
}

/// Blurs `shape` of the screenshot and writes the part inside `region`
/// into `dst`, whose top-left corresponds to `region.x0, region.y0`.
pub fn blur(base: PixmapRef, shape: IRect, radius: f32, region: IRect, dst: &mut Pixmap) {
    let image = IRect::new(0, 0, base.width() as i32, base.height() as i32);
    let r = radius.round().max(1.0) as i32;
    // Pixels further than 3r from the region cannot influence it.
    let work = shape.intersect(&image).intersect(&region.expand(3 * r + 1));
    if work.is_empty() {
        return;
    }
    let mut buf = copy_out(base, work);
    box_blur(&mut buf, work.width() as usize, work.height() as usize, r as usize);
    paste_region(&buf, work, dst, region, shape);
}

/// Pixelates `shape` with `block`-sized cells aligned to the shape's corner.
pub fn pixelate(base: PixmapRef, shape: IRect, block: f32, region: IRect, dst: &mut Pixmap) {
    let image = IRect::new(0, 0, base.width() as i32, base.height() as i32);
    let area = shape.intersect(&image);
    let block = block.round().max(2.0) as i32;
    if area.is_empty() {
        return;
    }
    let stride = base.width() as usize * 4;
    let src = base.data();
    let mut by = area.y0;
    while by < area.y1 {
        let mut bx = area.x0;
        while bx < area.x1 {
            let cell = IRect::new(bx, by, (bx + block).min(area.x1), (by + block).min(area.y1));
            let visible = cell.intersect(&region);
            if !visible.is_empty() {
                let mut acc = [0u64; 4];
                for y in cell.y0..cell.y1 {
                    for x in cell.x0..cell.x1 {
                        let p = y as usize * stride + x as usize * 4;
                        for c in 0..4 {
                            acc[c] += src[p + c] as u64;
                        }
                    }
                }
                let n = cell.area() as u64;
                let color: Vec<u8> = acc.iter().map(|v| ((v + n / 2) / n) as u8).collect();
                let buf: Vec<u8> = color.iter().copied().cycle().take(visible.area() as usize * 4).collect();
                paste_region(&buf, visible, dst, region, visible);
            }
            bx += block;
        }
        by += block;
    }
}

