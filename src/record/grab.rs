//! Frames for the recorder: one screen rect into a reused DIB, converted to
//! NV12 (BT.709, limited range) for the H.264 encoder.
//!
//! The pixels come from DXGI Desktop Duplication when the rect lies on one
//! unrotated monitor: the GPU copies just the rect, and an unchanged screen
//! costs nothing. Otherwise, and whenever duplication fails (the secure
//! desktop, a mode change), a GDI `BitBlt` grabs the rect as before. The
//! cursor is drawn into the DIB with GDI either way.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1,
    IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface;

use crate::capture::screen::draw_cursor;
use crate::geom::IRect;

/// Largest frame the H.264 encoders take everywhere (level 5.1).
const MAX_W: i32 = 4096;
const MAX_H: i32 = 2304;

/// Encoded size for a screen rect: even sides, downscaled by a whole factor when too big.
pub fn output_size(w: i32, h: i32) -> (u32, u32, u32) {
    let factor = ((w + MAX_W - 1) / MAX_W).max((h + MAX_H - 1) / MAX_H).max(1);
    let ow = (w / factor) & !1;
    let oh = (h / factor) & !1;
    (ow.max(2) as u32, oh.max(2) as u32, factor as u32)
}

/// How long to wait before trying duplication again after it was lost
/// (the secure desktop refuses it while it is up).
const RETRY: Duration = Duration::from_secs(1);

pub struct Grabber {
    /// Duplication of the monitor the rect is on; `None` means GDI.
    dxgi: Option<Duplication>,
    /// Duplication was lost: when to try to get it back.
    retry_at: Option<Instant>,
    /// The DIB holds a complete frame (the previous one counts while the screen is unchanged).
    filled: bool,
    screen: HDC,
    mem: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *const u8,
    rect: IRect,
    cursor: bool,
}

impl Grabber {
    pub fn new(rect: IRect, cursor: bool) -> Result<Self> {
        if rect.is_empty() {
            bail!("empty recording area");
        }
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                bail!("GetDC failed");
            }
            let mem = CreateCompatibleDC(Some(screen));
            if mem.is_invalid() { ReleaseDC(None, screen); bail!("CreateCompatibleDC failed"); }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: rect.width(),
                    biHeight: -rect.height(),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = null_mut();
            let bitmap = match CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bitmap) => bitmap,
                Err(err) => {
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                    bail!("CreateDIBSection failed: {err}");
                }
            };
            let previous = SelectObject(mem, bitmap.into());
            if previous.is_invalid() || previous.0 as isize == -1 || bits.is_null() {
                let _ = DeleteDC(mem);
                let _ = DeleteObject(bitmap.into());
                ReleaseDC(None, screen);
                bail!("selecting recording bitmap failed");
            }
            let dxgi = Duplication::new(rect).map_err(|e| log::info!("recording through GDI: {e:#}")).ok();
            Ok(Self { dxgi, retry_at: None, filled: false, screen, mem, bitmap, previous, bits: bits as *const u8, rect, cursor })
        }
    }

    /// Whether frames come from Desktop Duplication right now.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn duplicating(&self) -> bool {
        self.dxgi.is_some()
    }

    pub fn stride(&self) -> usize {
        self.rect.width() as usize * 4
    }

    /// BGRA rows, top-down.
    pub fn grab(&mut self) -> Result<&[u8]> {
        let r = self.rect;
        if self.dxgi.is_none() && self.retry_at.is_some_and(|at| Instant::now() >= at) {
            self.retry_at = None;
            match Duplication::new(r) {
                Ok(d) => self.dxgi = Some(d),
                Err(_) => self.retry_at = Some(Instant::now() + RETRY),
            }
        }
        let len = self.stride() * r.height() as usize;
        // SAFETY: the DIB section is `stride × height` bytes and lives as long as `self`.
        let dib = unsafe { std::slice::from_raw_parts_mut(self.bits as *mut u8, len) };
        let stride = self.stride();
        let fresh = match self.dxgi.as_mut().map(|d| d.frame(dib, stride)) {
            Some(Ok(true)) => true,
            // Nothing changed on screen: the previous frame stands, if there is one.
            Some(Ok(false)) => false,
            Some(Err(err)) => {
                log::info!("desktop duplication lost, grabbing through GDI: {err:#}");
                self.dxgi = None;
                self.retry_at = Some(Instant::now() + RETRY);
                self.filled = false;
                false
            }
            None => {
                self.filled = false;
                false
            }
        };
        unsafe {
            if !fresh && !self.filled {
                BitBlt(self.mem, 0, 0, r.width(), r.height(), Some(self.screen), r.x0, r.y0, SRCCOPY | CAPTUREBLT)?;
            }
            // An unchanged frame keeps the cursor drawn into it, which is still right:
            // a moving cursor makes duplication report a new frame.
            if self.cursor && (fresh || !self.filled) {
                draw_cursor(self.mem, r.x0, r.y0);
            }
            if !GdiFlush().as_bool() { bail!("GdiFlush failed"); }
            self.filled = self.dxgi.is_some();
            Ok(std::slice::from_raw_parts(self.bits, len))
        }
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.mem);
            ReleaseDC(None, self.screen);
        }
    }
}

/// Desktop Duplication of the monitor a rect lies on, with a staging texture
/// the size of the rect.
struct Duplication {
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    /// The rect in the monitor's own coordinates.
    area: D3D11_BOX,
    _device: ID3D11Device,
}

impl Duplication {
    fn new(rect: IRect) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut a = 0;
            while let Ok(adapter) = factory.EnumAdapters1(a) {
                a += 1;
                let mut o = 0;
                while let Ok(output) = adapter.EnumOutputs(o) {
                    o += 1;
                    let desc = output.GetDesc()?;
                    let d = desc.DesktopCoordinates;
                    let monitor = IRect::new(d.left, d.top, d.right, d.bottom);
                    if !desc.AttachedToDesktop.as_bool() || rect.intersect(&monitor) != rect {
                        continue;
                    }
                    if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED {
                        bail!("the monitor is rotated");
                    }
                    return Self::on(&adapter, &output.cast::<IDXGIOutput1>()?, rect, monitor);
                }
            }
            bail!("the area is not on one monitor")
        }
    }

    unsafe fn on(adapter: &IDXGIAdapter1, output: &IDXGIOutput1, rect: IRect, monitor: IRect) -> Result<Self> {
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let (Some(device), Some(context)) = (device, context) else { bail!("no D3D11 device") };
            let duplication = output.DuplicateOutput(&device)?;
            let format = duplication.GetDesc().ModeDesc.Format;
            if format != DXGI_FORMAT_B8G8R8A8_UNORM {
                bail!("the desktop is not 8-bit BGRA ({format:?})");
            }
            let desc = D3D11_TEXTURE2D_DESC {
                Width: rect.width() as u32,
                Height: rect.height() as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging = None;
            device.CreateTexture2D(&desc, None, Some(&mut staging))?;
            let Some(staging) = staging else { bail!("no staging texture") };
            let (x, y) = ((rect.x0 - monitor.x0) as u32, (rect.y0 - monitor.y0) as u32);
            let area = D3D11_BOX { left: x, top: y, front: 0, right: x + rect.width() as u32, bottom: y + rect.height() as u32, back: 1 };
            Ok(Self { context, duplication, staging, area, _device: device })
        }
    }

    /// Copies a new frame into `dib` (rows of `stride` bytes): `false` when the
    /// screen has not changed since the last call, an error when the
    /// duplication is gone (access lost, secure desktop).
    fn frame(&mut self, dib: &mut [u8], stride: usize) -> Result<bool> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            match self.duplication.AcquireNextFrame(0, &mut info, &mut resource) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => bail!("access lost"),
                Err(e) => return Err(e.into()),
            }
            let copied = (|| -> Result<()> {
                let texture: ID3D11Texture2D = resource.context("no frame")?.cast()?;
                self.context.CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &texture, 0, Some(&self.area));
                Ok(())
            })();
            let _ = self.duplication.ReleaseFrame();
            copied?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let src = mapped.pData as *const u8;
            let row = stride.min(pitch);
            for (y, out) in dib.chunks_exact_mut(stride).enumerate() {
                std::ptr::copy_nonoverlapping(src.add(y * pitch), out.as_mut_ptr(), row);
            }
            self.context.Unmap(&self.staging, 0);
            Ok(true)
        }
    }
}

/// RGB → limited-range YCbCr, coefficients ×256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Matrix {
    y: [i32; 3],
    u: [i32; 3],
    v: [i32; 3],
}

pub const BT709: Matrix = Matrix { y: [47, 157, 16], u: [-26, -87, 112], v: [112, -102, -10] };
pub const BT601: Matrix = Matrix { y: [66, 129, 25], u: [-38, -74, 112], v: [112, -94, -18] };

/// Players read untagged video as BT.709 when it is HD and BT.601 otherwise,
/// and the encoders do not tag it, so convert the way it will be read.
pub fn matrix_for(w: u32, h: u32) -> Matrix {
    if w >= 1280 || h > 576 { BT709 } else { BT601 }
}

impl Matrix {
    fn luma(&self, (r, g, b): (i32, i32, i32)) -> u8 {
        (((self.y[0] * r + self.y[1] * g + self.y[2] * b + 128) >> 8) + 16) as u8
    }

    fn chroma(&self, (r, g, b): (i32, i32, i32)) -> [u8; 2] {
        let c = |k: [i32; 3]| (((k[0] * r + k[1] * g + k[2] * b + 128) >> 8) + 128).clamp(0, 255) as u8;
        [c(self.u), c(self.v)]
    }
}

/// BGRA → NV12. Every output pixel averages a `factor`×`factor` block of the source;
/// `w` and `h` (output size) are even.
pub fn to_nv12(src: &[u8], stride: usize, factor: usize, m: Matrix, out: &mut [u8], w: usize, h: usize) {
    let (luma, chroma) = out.split_at_mut(w * h);
    if factor <= 1 {
        to_nv12_full(src, stride, m, luma, chroma, w, h);
        return;
    }
    let f = factor;
    let n = (f * f) as u32;
    let rgb = |x: usize, y: usize| -> (i32, i32, i32) {
        let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
        for dy in 0..f {
            let row = (y * f + dy) * stride + x * f * 4;
            for px in src[row..row + f * 4].chunks_exact(4) {
                b += px[0] as u32;
                g += px[1] as u32;
                r += px[2] as u32;
            }
        }
        ((r / n) as i32, (g / n) as i32, (b / n) as i32)
    };
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let (mut sr, mut sg, mut sb) = (0, 0, 0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let p = rgb(x + dx, y + dy);
                luma[(y + dy) * w + x + dx] = m.luma(p);
                sr += p.0;
                sg += p.1;
                sb += p.2;
            }
            let i = (y / 2) * w + x;
            chroma[i..i + 2].copy_from_slice(&m.chroma((sr >> 2, sg >> 2, sb >> 2)));
        }
    }
}

/// Full-size path: two rows at a time over slices, so the loop has no bounds checks.
fn to_nv12_full(src: &[u8], stride: usize, m: Matrix, luma: &mut [u8], chroma: &mut [u8], w: usize, h: usize) {
    let rows = luma.chunks_exact_mut(2 * w).zip(chroma.chunks_exact_mut(w)).take(h / 2);
    for (y, (l, c)) in rows.enumerate() {
        let (l0, l1) = l.split_at_mut(w);
        let r0 = &src[2 * y * stride..2 * y * stride + w * 4];
        let r1 = &src[(2 * y + 1) * stride..(2 * y + 1) * stride + w * 4];
        let pixels = r0.chunks_exact(8).zip(r1.chunks_exact(8));
        let outs = l0.chunks_exact_mut(2).zip(l1.chunks_exact_mut(2)).zip(c.chunks_exact_mut(2));
        for ((a, b), ((ya, yb), uv)) in pixels.zip(outs) {
            let p = |s: &[u8], i: usize| (s[i + 2] as i32, s[i + 1] as i32, s[i] as i32);
            let (p0, p1, p2, p3) = (p(a, 0), p(a, 4), p(b, 0), p(b, 4));
            ya[0] = m.luma(p0);
            ya[1] = m.luma(p1);
            yb[0] = m.luma(p2);
            yb[1] = m.luma(p3);
            let avg = ((p0.0 + p1.0 + p2.0 + p3.0) >> 2, (p0.1 + p1.1 + p2.1 + p3.1) >> 2, (p0.2 + p1.2 + p2.2 + p3.2) >> 2);
            uv.copy_from_slice(&m.chroma(avg));
        }
    }
}

