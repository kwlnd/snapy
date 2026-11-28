//! Recording to GIF: frames are scaled down, compared with the last one and
//! only the changed rectangle is written (an unchanged frame just makes the
//! previous one last longer). Each written part gets its own palette
//! (NeuQuant). The encoder runs on its own thread behind a short queue, so a
//! slow frame drops a frame instead of stalling the capture.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;

use anyhow::{Context, Result};
use image::RgbaImage;

/// NeuQuant sampling: 1 is best and slowest, 30 fastest.
const SPEED: i32 = 10;

/// The size of the GIF for a `w`×`h` area: the long side at most `max_side`, even-free.
pub fn output_size(w: u32, h: u32, max_side: u32) -> (u32, u32) {
    let long = w.max(h).max(1);
    let max_side = max_side.max(16);
    if long <= max_side {
        return (w.max(1), h.max(1));
    }
    let k = max_side as f64 / long as f64;
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

/// BGRA rows (`stride` bytes each) of a `w`×`h` area → RGBA of `size`.
pub fn to_rgba(bgra: &[u8], stride: usize, w: u32, h: u32, size: (u32, u32)) -> RgbaImage {
    let mut full = RgbaImage::new(w, h);
    for (y, row) in full.chunks_exact_mut(w as usize * 4).enumerate() {
        let src = &bgra[y * stride..y * stride + w as usize * 4];
        for (d, s) in row.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
            d.copy_from_slice(&[s[2], s[1], s[0], 255]);
        }
    }
    if size == (w, h) {
        return full;
    }
    image::imageops::resize(&full, size.0, size.1, image::imageops::FilterType::Triangle)
}

/// The rectangle (x, y, w, h) where `a` and `b` differ; `None` when they are equal.
pub fn changed(a: &RgbaImage, b: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let w = a.width() as usize;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (y, (ra, rb)) in a.as_raw().chunks_exact(w * 4).zip(b.as_raw().chunks_exact(w * 4)).enumerate() {
        if ra == rb {
            continue;
        }
        let first = ra.chunks_exact(4).zip(rb.chunks_exact(4)).position(|(p, q)| p != q).unwrap_or(0);
        let last = w - 1 - ra.chunks_exact(4).rev().zip(rb.chunks_exact(4).rev()).position(|(p, q)| p != q).unwrap_or(0);
        x0 = x0.min(first);
        x1 = x1.max(last);
        y0 = y0.min(y);
        y1 = y;
    }
    (x0 != usize::MAX).then(|| (x0 as u32, y0 as u32, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32))
}

/// A frame and the time it was taken, in centiseconds of the recording.
struct Shot {
    image: RgbaImage,
    cs: u64,
}

pub struct GifWriter {
    send: Option<SyncSender<Shot>>,
    thread: Option<JoinHandle<Result<()>>>,
    end: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl GifWriter {
    pub fn new(path: &Path, size: (u32, u32)) -> Result<Self> {
        let file = BufWriter::new(File::create(path).with_context(|| format!("creating {}", path.display()))?);
        let (send, receive) = sync_channel::<Shot>(3);
        let end = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let end2 = end.clone();
        let thread = std::thread::Builder::new().name("recorder-gif".into()).spawn(move || encode(file, size, receive, &end2))?;
        Ok(Self { send: Some(send), thread: Some(thread), end })
    }

    /// Queues a frame taken `cs` centiseconds into the recording; `false` when
    /// the encoder is behind and the frame was dropped.
    pub fn push(&self, image: RgbaImage, cs: u64) -> bool {
        match self.send.as_ref().map(|s| s.try_send(Shot { image, cs })) {
            Some(Ok(())) => true,
            Some(Err(TrySendError::Full(_))) => false,
            _ => false,
        }
    }

    /// Writes the last frame (lasting until `end_cs`) and closes the file.
    pub fn finish(mut self, end_cs: u64) -> Result<()> {
        self.end.store(end_cs, std::sync::atomic::Ordering::Release);
        drop(self.send.take());
        self.thread.take().expect("joined once").join().map_err(|_| anyhow::anyhow!("the GIF encoder crashed"))?
    }
}

fn encode(file: BufWriter<File>, (w, h): (u32, u32), receive: Receiver<Shot>, end: &std::sync::atomic::AtomicU64) -> Result<()> {
    let mut encoder = gif::Encoder::new(file, w as u16, h as u16, &[])?;
    encoder.set_repeat(gif::Repeat::Infinite)?;
    let mut last: Option<RgbaImage> = None;
    // The frame waiting for its length: the part to write and when it started.
    let mut pending: Option<(gif::Frame<'static>, u64)> = None;
    for shot in receive {
        let rect = match &last {
            None => Some((0, 0, w, h)),
            Some(previous) => changed(previous, &shot.image),
        };
        let Some((x, y, rw, rh)) = rect else { continue };
        if let Some((mut frame, start)) = pending.take() {
            frame.delay = (shot.cs.saturating_sub(start)).clamp(2, u16::MAX as u64) as u16;
            encoder.write_frame(&frame)?;
        }
        let mut part = image::imageops::crop_imm(&shot.image, x, y, rw, rh).to_image().into_raw();
        let mut frame = gif::Frame::from_rgba_speed(rw as u16, rh as u16, &mut part, SPEED);
        frame.left = x as u16;
        frame.top = y as u16;
        frame.dispose = gif::DisposalMethod::Keep;
        pending = Some((frame, shot.cs));
        last = Some(shot.image);
    }
    if let Some((mut frame, start)) = pending {
        let end = end.load(std::sync::atomic::Ordering::Acquire);
        frame.delay = end.saturating_sub(start).clamp(2, u16::MAX as u64) as u16;
        encoder.write_frame(&frame)?;
    }
    Ok(())
}

