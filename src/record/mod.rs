//! Screen recording to MP4. The area is picked in the region overlay; a red
//! frame marks it and a small glass panel (`views::recorder`) controls it.
//! Neither ends up in the video: the frame sits just outside the area, the
//! panel is excluded from capture.

pub mod audio;
pub mod encoder;
pub mod gif;
pub mod grab;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};

use crate::config;
use crate::geom::IRect;
use crate::lang::t;
use crate::platform;

pub enum Finished {
    Saved { path: PathBuf, seconds: f64 },
    Discarded,
    Failed(String),
}

const RUN: u8 = 0;
const PAUSE: u8 = 1;
const STOP: u8 = 2;
const DISCARD: u8 = 3;

/// What the recorder thread is doing, as the panel shows it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    /// Stopping or discarding: the file is being finished.
    Stopping,
}

/// Shared with the recorder thread.
pub struct Control {
    cmd: AtomicU8,
    /// Recorded time without pauses.
    elapsed_ms: AtomicU64,
}

impl Control {
    pub fn state(&self) -> State {
        match self.cmd.load(Ordering::Acquire) {
            RUN => State::Running,
            PAUSE => State::Paused,
            _ => State::Stopping,
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.elapsed_ms.load(Ordering::Relaxed)
    }

    /// Pause or resume.
    pub fn toggle_pause(&self) {
        let cmd = self.cmd.load(Ordering::Acquire);
        let next = if cmd == PAUSE { RUN } else { PAUSE };
        let _ = self.cmd.compare_exchange(cmd, next, Ordering::AcqRel, Ordering::Acquire);
    }

    /// Stops and keeps the video.
    pub fn stop(&self) {
        let _ = self.cmd.compare_exchange(RUN, STOP, Ordering::AcqRel, Ordering::Acquire);
        let _ = self.cmd.compare_exchange(PAUSE, STOP, Ordering::AcqRel, Ordering::Acquire);
    }

    /// Stops and throws the video away.
    pub fn discard(&self) {
        let cmd = self.cmd.load(Ordering::Acquire);
        if cmd < STOP {
            let _ = self.cmd.compare_exchange(cmd, DISCARD, Ordering::AcqRel, Ordering::Acquire);
        }
    }
}

pub struct Recording {
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
    _frame: Option<platform::FrameStrips>,
}

impl Recording {
    /// Starts recording `rect` (screen coordinates) into `path`; `done` is called
    /// from the recorder thread when the file is finished.
    pub fn start(rect: IRect, path: PathBuf, cfg: &config::Recording, done: impl FnOnce(Finished) + Send + 'static) -> Result<Self> {
        ensure!(rect.width() >= 16 && rect.height() >= 16, t("Область слишком маленькая для видео", "The region is too small for a video"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let monitors = crate::capture::monitors::enumerate();
        let (cx, cy) = rect.center();
        let monitor = crate::capture::monitors::at(&monitors, cx, cy).copied();
        let scale = monitor.map_or(1.0, |m| m.scale);
        let frame = platform::FrameStrips::new(rect, (2.0 * scale).round() as i32);

        let control = Arc::new(Control { cmd: AtomicU8::new(RUN), elapsed_ms: AtomicU64::new(0) });
        let cfg = cfg.clone();
        let c = control.clone();
        let thread = std::thread::Builder::new().name("recorder".into()).spawn(move || run(rect, path, cfg, c, done))?;
        Ok(Self { control, thread: Some(thread), _frame: frame })
    }

    pub fn control(&self) -> Arc<Control> {
        self.control.clone()
    }

    /// Stops and keeps the video (the same hotkey that started it).
    pub fn stop(&self) {
        self.control.stop();
    }

    /// Waits for the recorder thread (it has already reported back or is about to).
    pub fn finish(mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        // Quitting mid-recording still leaves a playable file.
        if let Some(thread) = self.thread.take() {
            self.stop();
            let _ = thread.join();
        }
    }
}

/// Where the panel goes for a recorded `rect`: below it, else above, else inside
/// (the panel is never captured). `size` is in physical pixels.
pub fn panel_rect(rect: IRect, size: (i32, i32)) -> (IRect, f32) {
    let monitors = crate::capture::monitors::enumerate();
    let (cx, cy) = rect.center();
    let monitor = crate::capture::monitors::at(&monitors, cx, cy).copied();
    let scale = monitor.map_or(1.0, |m| m.scale);
    let (w, h) = size;
    let work = monitor.map_or(rect, |m| m.work);
    let gap = (8.0 * scale).round() as i32;
    let x = (rect.center().0 - w / 2).clamp(work.x0, (work.x1 - w).max(work.x0));
    let (below, above) = (rect.y1 + gap, rect.y0 - gap - h);
    let y = if below + h <= work.y1 {
        below
    } else if above >= work.y0 {
        above
    } else {
        rect.y1 - gap - h
    };
    let y = y.clamp(work.y0, (work.y1 - h).max(work.y0));
    (IRect::new(x, y, x + w, y + h), scale)
}

pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn run(rect: IRect, path: PathBuf, cfg: config::Recording, control: Arc<Control>, done: impl FnOnce(Finished)) {
    let result = match cfg.format {
        config::RecordFormat::Mp4 => record(rect, &path, &cfg, &control),
        config::RecordFormat::Gif => record_gif(rect, &path, &cfg, &control),
    };
    let finished = match result {
        Ok(_) if control.cmd.load(Ordering::Acquire) == DISCARD => {
            let _ = std::fs::remove_file(&path);
            Finished::Discarded
        }
        Ok(seconds) => Finished::Saved { path, seconds },
        Err(err) => {
            log::error!("recording: {err:#}");
            let _ = std::fs::remove_file(&path);
            Finished::Failed(format!("{err:#}"))
        }
    };
    done(finished);
}

/// The capture loop. Frames sit on a fixed time grid; when grabbing falls
/// behind, frames are skipped rather than bunched up. Returns the duration.
///
/// The sound (`audio`) runs on its own thread on the same clock: it starts
/// when the first frame's time is fixed (`origin`), gets the pauses as they
/// happen and hands its blocks back here, where they go into the same file.
fn record(rect: IRect, path: &std::path::Path, cfg: &config::Recording, control: &Control) -> Result<f64> {
    let _mf = encoder::MediaFoundation::start()?;
    // Let the region picker leave the screen before the first frame.
    std::thread::sleep(Duration::from_millis(120));
    unsafe {
        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
    }
    let fps = cfg.fps.clamp(5, 60);
    let (w, h, factor) = grab::output_size(rect.width(), rect.height());
    let mut grabber = grab::Grabber::new(rect, cfg.show_cursor)?;
    let origin = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let pauses = Arc::new(audio::Pauses::default());
    let (sound_tx, sound_rx) = std::sync::mpsc::channel();
    let sound = audio::Capture::start(cfg.system_audio, cfg.microphone, origin.clone(), pauses.clone(), sound_tx);
    let mut encoder = encoder::Encoder::new(path, w, h, fps, sound.is_some())?;
    let sound = sound.filter(|_| encoder.has_audio());
    let mut nv12 = vec![0u8; (w * h * 3 / 2) as usize];
    let matrix = grab::matrix_for(w, h);
    let frame = 10_000_000 / fps as i64;
    let interval = Duration::from_secs(1) / fps;
    origin.store(audio::now_100ns(), Ordering::Release);
    let started = Instant::now();
    let since = |at: Instant| audio::frames(at.duration_since(started).as_nanos() as i64 / 100);
    let mut paused_for = Duration::ZERO;
    let mut paused_at: Option<Instant> = None;
    let mut last: i64 = -1;
    let mut next = Instant::now();
    let mut failed_grabs = 0u32;
    loop {
        while let Ok(block) = sound_rx.try_recv() {
            encoder.write_audio(&block.pcm, block.time)?;
        }
        let cmd = control.cmd.load(Ordering::Acquire);
        if cmd == STOP || cmd == DISCARD {
            break;
        }
        if cmd == PAUSE {
            if paused_at.is_none() {
                let at = Instant::now();
                paused_at = Some(at);
                pauses.begin(since(at));
            }
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        if let Some(at) = paused_at.take() {
            paused_for += at.elapsed();
            pauses.end(since(Instant::now()));
            next = Instant::now();
        }
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
        let t = started.elapsed().saturating_sub(paused_for);
        let index = (t.as_nanos() * fps as u128 / 1_000_000_000) as i64;
        if index > last {
            let stride = grabber.stride();
            match grabber.grab() {
                Ok(pixels) => {
                    grab::to_nv12(pixels, stride, factor as usize, matrix, &mut nv12, w as usize, h as usize);
                    encoder.write(&nv12, index * frame, frame)?;
                    last = index;
                    control.elapsed_ms.store(t.as_millis() as u64, Ordering::Relaxed);
                }
                // The secure desktop (UAC) cannot be read; keep the last frame.
                Err(err) => {
                    if failed_grabs == 0 {
                        log::warn!("grabbing a frame failed: {err:#}");
                    }
                    failed_grabs += 1;
                }
            }
        }
        next += interval;
        let now = Instant::now();
        if next + interval < now {
            next = now;
        }
    }
    if last < 0 {
        // Stopped before the first frame: still write one so the file plays.
        let stride = grabber.stride();
        let pixels = grabber.grab()?;
        grab::to_nv12(pixels, stride, factor as usize, matrix, &mut nv12, w as usize, h as usize);
        encoder.write(&nv12, 0, frame)?;
        last = 0;
    }
    // The sound up to now, then everything it handed over.
    if let Some(sound) = sound {
        sound.finish();
    }
    let video_end = (last + 1) * frame;
    while let Ok(block) = sound_rx.try_recv() {
        // Not past the last frame: the file would get a black tail.
        let frames_left = ((video_end - block.time).max(0) as i128 * audio::RATE as i128 / 10_000_000) as usize;
        let keep = (frames_left * audio::CHANNELS as usize).min(block.pcm.len());
        encoder.write_audio(&block.pcm[..keep], block.time)?;
    }
    encoder.finish()?;
    Ok((last + 1) as f64 / fps as f64)
}

/// The GIF loop: like `record`, at the GIF's own rate and size, no sound.
fn record_gif(rect: IRect, path: &std::path::Path, cfg: &config::Recording, control: &Control) -> Result<f64> {
    std::thread::sleep(Duration::from_millis(120));
    unsafe {
        let _ = windows::Win32::Graphics::Dwm::DwmFlush();
    }
    let fps = cfg.gif_fps.clamp(5, 30);
    let (w, h) = (rect.width() as u32, rect.height() as u32);
    let size = gif::output_size(w, h, cfg.gif_max_side);
    let mut grabber = grab::Grabber::new(rect, cfg.show_cursor)?;
    let writer = gif::GifWriter::new(path, size)?;
    let interval = Duration::from_secs(1) / fps;
    let started = Instant::now();
    let mut paused_for = Duration::ZERO;
    let mut paused_at: Option<Instant> = None;
    let mut last: i64 = -1;
    let mut next = Instant::now();
    let (mut dropped, mut t) = (0u32, Duration::ZERO);
    loop {
        let cmd = control.cmd.load(Ordering::Acquire);
        if cmd == STOP || cmd == DISCARD {
            break;
        }
        if cmd == PAUSE {
            paused_at.get_or_insert_with(Instant::now);
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        if let Some(at) = paused_at.take() {
            paused_for += at.elapsed();
            next = Instant::now();
        }
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
        t = started.elapsed().saturating_sub(paused_for);
        let index = (t.as_nanos() * fps as u128 / 1_000_000_000) as i64;
        if index > last {
            let stride = grabber.stride();
            if let Ok(pixels) = grabber.grab() {
                let image = gif::to_rgba(pixels, stride, w, h, size);
                if !writer.push(image, (t.as_millis() / 10) as u64) {
                    dropped += 1;
                }
                last = index;
                control.elapsed_ms.store(t.as_millis() as u64, Ordering::Relaxed);
            }
        }
        next += interval;
        let now = Instant::now();
        if next + interval < now {
            next = now;
        }
    }
    if dropped > 0 {
        log::info!("gif: {dropped} frames dropped (the encoder was behind)");
    }
    writer.finish((t.as_millis() / 10) as u64)?;
    Ok(t.as_secs_f64())
}

