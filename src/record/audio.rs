//! Sound for recordings: what the computer plays (WASAPI loopback of the
//! default output) and the default microphone, mixed into one 48 kHz stereo
//! stream on the recording's clock.
//!
//! Every captured packet carries the moment it was captured (QPC); it is put
//! at that place on the recording's timeline, so the silence when nothing
//! plays (loopback delivers no packets then) and dropouts become zeros, and
//! the sound stays in step with the frames. Paused stretches are cut from the
//! sound exactly as from the video (`Pauses`).

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, EDataFlow, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub const RATE: u32 = 48_000;
pub const CHANNELS: u32 = 2;
/// Sound is mixed this far behind real time, so late packets still land.
const LATENCY: i64 = RATE as i64 / 10;
/// A gap shorter than this between packets is jitter, not silence.
const JITTER: i64 = RATE as i64 / 100;

/// The recording's clock in 100 ns units (the unit WASAPI stamps packets with).
pub fn now_100ns() -> i64 {
    let (mut count, mut freq) = (0i64, 0i64);
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut freq);
    }
    (count as i128 * 10_000_000 / freq.max(1) as i128) as i64
}

/// 100 ns → frames at `RATE`.
pub fn frames(hns: i64) -> i64 {
    (hns as i128 * RATE as i128 / 10_000_000) as i64
}

/// Paused stretches of the recording, in frames since its start; the last
/// one is open (`None`) while paused.
#[derive(Default)]
pub struct Pauses(Mutex<Vec<(i64, Option<i64>)>>);

impl Pauses {
    pub fn begin(&self, at: i64) {
        self.0.lock().unwrap().push((at, None));
    }

    pub fn end(&self, at: i64) {
        if let Some(last) = self.0.lock().unwrap().last_mut()
            && last.1.is_none()
        {
            last.1 = Some(at);
        }
    }

    fn snapshot(&self) -> Vec<(i64, Option<i64>)> {
        self.0.lock().unwrap().clone()
    }
}

/// Where frame `f` goes in the file: `None` while paused, else `f` minus the
/// paused frames before it.
fn place(f: i64, pauses: &[(i64, Option<i64>)]) -> Option<i64> {
    let mut cut = 0;
    for &(start, end) in pauses {
        if f < start {
            break;
        }
        match end {
            Some(end) if f >= end => cut += end - start,
            _ => return None,
        }
    }
    Some(f - cut)
}

/// A device's format turned into 48 kHz stereo f32.
struct Converter {
    channels: usize,
    float: bool,
    bits: u16,
    /// Input frames per output frame.
    step: f64,
    /// Position of the next output frame between `prev` (0) and the next input frame (1).
    pos: f64,
    prev: [f32; 2],
}

impl Converter {
    fn new(rate: u32, channels: usize, float: bool, bits: u16) -> Self {
        Self { channels: channels.max(1), float, bits, step: rate as f64 / RATE as f64, pos: 0.0, prev: [0.0; 2] }
    }

    fn sample(&self, data: &[u8], i: usize) -> f32 {
        match (self.float, self.bits) {
            (true, 32) => f32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap()),
            (false, 16) => i16::from_le_bytes(data[i * 2..i * 2 + 2].try_into().unwrap()) as f32 / 32768.0,
            (false, 32) => i32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap()) as f32 / 2_147_483_648.0,
            (false, 24) => {
                let b = &data[i * 3..i * 3 + 3];
                (((b[2] as i32) << 24 | (b[1] as i32) << 16 | (b[0] as i32) << 8) >> 8) as f32 / 8_388_608.0
            }
            _ => 0.0,
        }
    }

    /// Stereo frames of the packet (mono doubled, extra channels dropped), resampled.
    fn convert(&mut self, data: &[u8], count: usize, out: &mut Vec<f32>) {
        for n in 0..count {
            let left = self.sample(data, n * self.channels);
            let right = if self.channels > 1 { self.sample(data, n * self.channels + 1) } else { left };
            self.push([left, right], out);
        }
    }

    fn silence(&mut self, count: usize, out: &mut Vec<f32>) {
        for _ in 0..count {
            self.push([0.0, 0.0], out);
        }
    }

    /// One input frame; emits the output frames that fall before it (linear).
    fn push(&mut self, frame: [f32; 2], out: &mut Vec<f32>) {
        while self.pos < 1.0 {
            let k = self.pos as f32;
            out.push(self.prev[0] + (frame[0] - self.prev[0]) * k);
            out.push(self.prev[1] + (frame[1] - self.prev[1]) * k);
            self.pos += self.step;
        }
        self.pos -= 1.0;
        self.prev = frame;
    }
}

/// Stereo frames placed on the recording's timeline, waiting to be mixed.
#[derive(Default)]
struct Timeline {
    /// Interleaved stereo frames starting at frame `start`.
    pending: VecDeque<f32>,
    start: i64,
}

impl Timeline {
    fn end(&self) -> i64 {
        self.start + (self.pending.len() / 2) as i64
    }

    /// Frames that start at `at`: a gap before them is silence, an overlap is jitter.
    fn put(&mut self, at: i64, stereo: &[f32]) {
        if self.pending.is_empty() {
            // Nothing waiting: the packet sets the place (before the start, or after a gap).
            self.start = at;
        }
        let end = self.end();
        if at > end + JITTER {
            self.pending.extend(std::iter::repeat_n(0.0, ((at - end) * 2) as usize));
        }
        self.pending.extend(stereo.iter().copied());
    }

    /// Adds frames `[from, to)` into `mix` (nothing where nothing was captured) and drops them.
    fn take(&mut self, from: i64, to: i64, mix: &mut [f32]) {
        // Frames before `from` were mixed already (or came before the start).
        while self.start < from && !self.pending.is_empty() {
            self.pending.pop_front();
            self.pending.pop_front();
            self.start += 1;
        }
        if self.pending.is_empty() {
            self.start = self.start.max(to);
            return;
        }
        let first = self.start.max(from);
        for f in first..to {
            let (Some(l), Some(r)) = (self.pending.pop_front(), self.pending.pop_front()) else {
                self.start = to;
                return;
            };
            let i = ((f - from) * 2) as usize;
            mix[i] += l;
            mix[i + 1] += r;
            self.start = f + 1;
        }
    }
}

/// One capture device and the frames it delivered.
struct Source {
    name: &'static str,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    converter: Converter,
    rate: u32,
    timeline: Timeline,
}

impl Source {
    fn open(flow: EDataFlow, name: &'static str) -> Result<Self> {
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(flow, eConsole).with_context(|| format!("no {name} device"))?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let wave: WAVEFORMATEX = std::ptr::read_unaligned(format);
            let (tag, rate, channels, bits) = (wave.wFormatTag, wave.nSamplesPerSec, wave.nChannels, wave.wBitsPerSample);
            let mut float = tag == 3;
            if tag == 0xFFFE {
                let ext: WAVEFORMATEXTENSIBLE = std::ptr::read_unaligned(format as *const WAVEFORMATEXTENSIBLE);
                let sub = ext.SubFormat;
                float = sub.data1 == 3;
            }
            let flags = if flow == eRender { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
            let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, format, None);
            CoTaskMemFree(Some(format as *const _));
            init?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            log::info!("recording {name} sound: {rate} Hz, {channels} channels, {bits} bit{}", if float { " float" } else { "" });
            Ok(Self {
                name,
                client,
                capture,
                converter: Converter::new(rate, channels as usize, float, bits),
                rate,
                timeline: Timeline::default(),
            })
        }
    }

    /// Takes every waiting packet and puts it at its time since `origin`.
    fn read(&mut self, origin: i64) -> Result<()> {
        let mut out = Vec::new();
        unsafe {
            loop {
                let size = self.capture.GetNextPacketSize()?;
                if size == 0 {
                    return Ok(());
                }
                let (mut data, mut count, mut flags, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                self.capture.GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut qpc))?;
                out.clear();
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    self.converter.silence(count as usize, &mut out);
                } else {
                    let bytes = count as usize * self.converter.channels * (self.converter.bits as usize / 8);
                    self.converter.convert(std::slice::from_raw_parts(data, bytes), count as usize, &mut out);
                }
                self.capture.ReleaseBuffer(count)?;
                let at = frames(qpc as i64 - origin);
                self.timeline.put(at, &out);
            }
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// A block of the mixed track: 16-bit stereo at `RATE`, `time` in 100 ns.
pub struct Block {
    pub time: i64,
    pub pcm: Vec<i16>,
}

pub struct Capture {
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    /// Opens the devices asked for; `None` when none of them could be opened
    /// (the recording then has no sound).
    pub fn start(system: bool, microphone: bool, origin: Arc<std::sync::atomic::AtomicI64>, pauses: Arc<Pauses>, out: Sender<Block>) -> Option<Self> {
        if !system && !microphone {
            return None;
        }
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::Builder::new()
            .name("recorder-sound".into())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                let mut sources = Vec::new();
                for (on, flow, name) in [(system, eRender, "system"), (microphone, eCapture, "microphone")] {
                    if on {
                        match Source::open(flow, name) {
                            Ok(source) => sources.push(source),
                            Err(err) => log::warn!("no {name} sound in the recording: {err:#}"),
                        }
                    }
                }
                let _ = ready_tx.send(!sources.is_empty());
                if !sources.is_empty() {
                    mix_loop(&mut sources, &origin, &pauses, &out, &stopping);
                }
                drop(sources);
                unsafe { CoUninitialize() };
            })
            .ok()?;
        match ready_rx.recv() {
            Ok(true) => Some(Self { stop, thread: Some(thread) }),
            _ => {
                let _ = thread.join();
                None
            }
        }
    }

    /// Mixes what is left up to now and stops.
    pub fn finish(mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn mix_loop(sources: &mut [Source], origin: &std::sync::atomic::AtomicI64, pauses: &Pauses, out: &Sender<Block>, stop: &std::sync::atomic::AtomicBool) {
    // Until the first frame fixes the start, what the devices deliver is thrown away.
    let origin = loop {
        let at = origin.load(std::sync::atomic::Ordering::Acquire);
        if at != 0 {
            break at;
        }
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        for source in sources.iter_mut() {
            let _ = source.read(now_100ns());
            source.timeline = Timeline::default();
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut done = 0i64;
    let mut mix = Vec::new();
    loop {
        let last = stop.load(std::sync::atomic::Ordering::Acquire);
        for source in sources.iter_mut() {
            if let Err(err) = source.read(origin) {
                log::warn!("{} sound: {err:#}", source.name);
            }
        }
        let now = frames(now_100ns() - origin);
        // While running, stay behind real time so late packets still land; at the end take everything.
        let upto = if last { now } else { now - LATENCY };
        if upto > done {
            mix.clear();
            mix.resize(((upto - done) * 2) as usize, 0.0);
            for source in sources.iter_mut() {
                source.timeline.take(done, upto, &mut mix);
            }
            for block in split(done, &mix, &pauses.snapshot()) {
                if out.send(block).is_err() {
                    return;
                }
            }
            done = upto;
        }
        if last {
            log::info!("recorded {:.1} s of sound from {}", done as f64 / RATE as f64, sources.iter().map(|s| format!("{} ({} Hz)", s.name, s.rate)).collect::<Vec<_>>().join(" + "));
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The mixed frames starting at frame `from`, as blocks in file time: paused
/// frames are dropped, a pause splits a block, levels are clipped to 16 bits.
fn split(from: i64, mix: &[f32], pauses: &[(i64, Option<i64>)]) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut expect = None;
    for (n, frame) in mix.chunks_exact(2).enumerate() {
        let Some(at) = place(from + n as i64, pauses) else {
            expect = None;
            continue;
        };
        if expect != Some(at) {
            blocks.push(Block { time: at * 10_000_000 / RATE as i64, pcm: Vec::new() });
        }
        let block = blocks.last_mut().expect("pushed above");
        for &v in frame {
            block.pcm.push((v.clamp(-1.0, 1.0) * 32767.0).round() as i16);
        }
        expect = Some(at + 1);
    }
    blocks
}

/// Whether a capture device of this kind exists (the settings can say so).
#[allow(dead_code)]
pub fn has_device(system: bool) -> Result<bool> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        match devices.GetDefaultAudioEndpoint(if system { eRender } else { eCapture }, eConsole) {
            Ok(_) => Ok(true),
            Err(_) => bail!("none"),
        }
    }
}

