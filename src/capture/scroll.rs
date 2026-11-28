//! Long screenshots: the window under a screen rect is scrolled step by step
//! (WM_MOUSEWHEEL sent to it, the real cursor stays put) and the grabs of the
//! rect are stitched into one tall picture.
//!
//! Consecutive grabs are matched row by row. Rows that do not move between
//! them at the top and bottom (a sticky header, a footer bar) are found on the
//! first step and kept once; the rest is matched to find how far the content
//! moved, and only the new rows are appended. Columns at the right edge are
//! left out of the match: a scrollbar thumb moves with every step.

use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use image::RgbaImage;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_MOUSEWHEEL, WindowFromPoint};

use crate::geom::IRect;

/// Wheel notches per step: about a third of a typical page.
const NOTCHES: i32 = 3;
/// Width left out of the match at the right edge (a scrollbar).
const SCROLLBAR: usize = 24;
/// Overlap that must agree before an offset is trusted, in rows.
const MIN_OVERLAP: usize = 12;
/// Share of overlapping rows that must agree (a blinking caret, an animation).
const AGREE: f32 = 0.9;
/// Steps without any movement before the end of the page is assumed.
const STILL_STEPS: u32 = 2;

/// Why the capture stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The page stopped moving.
    End,
    /// Esc.
    Cancelled,
    /// `max_height` reached.
    Tall,
}

/// A hash per row of a BGRA frame, over the columns that take part in matching.
fn row_hashes(frame: &RgbaImage) -> Vec<u64> {
    let w = frame.width() as usize;
    let cols = if w > SCROLLBAR * 4 { w - SCROLLBAR } else { w };
    frame
        .as_raw()
        .chunks_exact(w * 4)
        .map(|row| {
            // FNV-1a over the pixels, alpha ignored.
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for px in row[..cols * 4].chunks_exact(4) {
                for &b in &px[..3] {
                    h ^= b as u64;
                    h = h.wrapping_mul(0x0100_0000_01b3);
                }
            }
            h
        })
        .collect()
}

/// Rows equal at the top and at the bottom of two frames (sticky bands).
fn fixed_bands(a: &[u64], b: &[u64]) -> (usize, usize) {
    let h = a.len().min(b.len());
    let top = (0..h).take_while(|&i| a[i] == b[i]).count();
    if top == h {
        return (h, 0);
    }
    let bottom = (0..h - top).take_while(|&i| a[h - 1 - i] == b[h - 1 - i]).count();
    (top, bottom)
}

/// How many rows the content between the bands moved up from `prev` to
/// `next`: the smallest shift where the overlap agrees; None if none does.
fn offset(prev: &[u64], next: &[u64], top: usize, bottom: usize) -> Option<usize> {
    let h = prev.len().min(next.len());
    if top + bottom >= h {
        return Some(0);
    }
    let (start, end) = (top, h - bottom);
    let span = end - start;
    if prev[start..end] == next[start..end] {
        return Some(0);
    }
    for d in 1..span {
        let overlap = span - d;
        if overlap < MIN_OVERLAP.min(span / 2).max(1) {
            break;
        }
        let agree = (0..overlap).filter(|&i| prev[start + d + i] == next[start + i]).count();
        if agree as f32 >= overlap as f32 * AGREE {
            return Some(d);
        }
    }
    None
}

/// The picture being built: the first frame down to the footer band, then
/// the new rows of every step; the footer goes on at the end.
pub struct Stitcher {
    width: u32,
    height: u32,
    /// Sticky bands, set on the first step that moved.
    bands: Option<(usize, usize)>,
    rows: Vec<u8>,
    first: Option<RgbaImage>,
    last: Option<(RgbaImage, Vec<u64>)>,
    pub max_height: u32,
}

impl Stitcher {
    pub fn new(max_height: u32) -> Self {
        Self { width: 0, height: 0, bands: None, rows: Vec::new(), first: None, last: None, max_height: max_height.max(1) }
    }

    fn row_bytes(&self) -> usize {
        self.width as usize * 4
    }

    /// The rows stitched so far (footer not included).
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Adds a grab; returns how many rows the content moved (0: it did not),
    /// or None when the grab could not be matched to the previous one.
    pub fn push(&mut self, frame: RgbaImage) -> Option<usize> {
        let hashes = row_hashes(&frame);
        let Some((prev, prev_hashes)) = self.last.take() else {
            self.width = frame.width();
            self.first = Some(frame.clone());
            self.last = Some((frame, hashes));
            return Some(0);
        };
        if frame.dimensions() != prev.dimensions() {
            self.last = Some((prev, prev_hashes));
            return None;
        }
        let (top, bottom) = self.bands.unwrap_or_else(|| fixed_bands(&prev_hashes, &hashes));
        let Some(d) = offset(&prev_hashes, &hashes, top, bottom) else {
            self.last = Some((prev, prev_hashes));
            return None;
        };
        if d > 0 {
            if self.bands.is_none() {
                // The bands are known now: the picture starts with the first
                // frame down to the footer.
                self.bands = Some((top, bottom));
                let first = self.first.take().unwrap_or_else(|| prev.clone());
                let keep = first.height() as usize - bottom;
                self.rows = first.as_raw()[..keep * self.row_bytes()].to_vec();
                self.height = keep as u32;
            }
            let h = frame.height() as usize;
            let new_from = h - bottom - d;
            let room = (self.max_height.saturating_sub(self.height)) as usize;
            let take = d.min(room);
            let rb = self.row_bytes();
            self.rows.extend_from_slice(&frame.as_raw()[new_from * rb..(new_from + take) * rb]);
            self.height += take as u32;
        }
        self.last = Some((frame, hashes));
        Some(d)
    }

    pub fn full(&self) -> bool {
        self.height >= self.max_height
    }

    /// The picture: the stitched rows plus the last frame's footer band; a
    /// page that never moved is just its one grab.
    pub fn finish(self) -> Option<RgbaImage> {
        let (top_bottom, last) = (self.bands, self.last);
        let Some((top, bottom)) = top_bottom else {
            return last.map(|(frame, _)| frame);
        };
        let _ = top;
        let mut rows = self.rows;
        let mut height = self.height;
        if let Some((frame, _)) = &last {
            let rb = self.width as usize * 4;
            let h = frame.height() as usize;
            rows.extend_from_slice(&frame.as_raw()[(h - bottom) * rb..h * rb]);
            height += bottom as u32;
        }
        RgbaImage::from_raw(self.width, height, rows)
    }
}

/// Scrolls the window under `rect` and stitches the grabs (BGRA, like the
/// screen capture). `stop` ends it early (Esc is watched too).
pub fn capture(rect: IRect, max_height: u32, stop: &AtomicBool) -> Result<(RgbaImage, Stop)> {
    let (cx, cy) = rect.center();
    let target = unsafe { WindowFromPoint(POINT { x: cx, y: cy }) };
    let mut stitcher = Stitcher::new(max_height);
    stitcher.push(settled(rect)?);
    let mut still = 0;
    let reason = loop {
        if stop.load(Ordering::Relaxed) || esc_down() {
            break Stop::Cancelled;
        }
        if stitcher.full() {
            break Stop::Tall;
        }
        wheel(target, cx, cy, -NOTCHES);
        let frame = settled(rect)?;
        match stitcher.push(frame) {
            Some(0) | None => {
                still += 1;
                if still >= STILL_STEPS {
                    break Stop::End;
                }
            }
            Some(_) => still = 0,
        }
    };
    let image = stitcher.finish().ok_or_else(|| anyhow::anyhow!("nothing was captured"))?;
    Ok((image, reason))
}

fn esc_down() -> bool {
    unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 }
}

/// Posts a wheel turn to the window; `notches` < 0 scrolls down. The point
/// is in screen coordinates, as WM_MOUSEWHEEL wants.
fn wheel(target: HWND, x: i32, y: i32, notches: i32) {
    let delta = (notches * 120) as i16 as u16 as usize;
    let point = ((y as u16 as isize) << 16) | (x as u16 as isize);
    unsafe {
        let _ = PostMessageW(Some(target), WM_MOUSEWHEEL, WPARAM(delta << 16), LPARAM(point));
    }
}

/// A grab of the rect once the content stops moving (smooth scrolling).
fn settled(rect: IRect) -> Result<RgbaImage> {
    std::thread::sleep(std::time::Duration::from_millis(120));
    let mut last = super::screen::capture_rect_bgra(rect, false)?;
    for _ in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(60));
        let next = super::screen::capture_rect_bgra(rect, false)?;
        if next.as_raw() == last.as_raw() {
            return Ok(next);
        }
        last = next;
    }
    Ok(last)
}

