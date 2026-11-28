//! Top-level windows by name and their pixels, for `snapy-cli`: a window is
//! captured with `PrintWindow`, so other windows in front of it do not matter.

use std::ffi::c_void;
use std::ptr::null_mut;

use anyhow::{Result, bail};
use image::RgbaImage;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC,
    SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

use crate::geom::IRect;

/// `PW_RENDERFULLCONTENT`: also DirectComposition and GPU-drawn content.
const PW_RENDERFULLCONTENT: u32 = 2;

#[derive(Clone, Debug)]
pub struct TopWindow {
    pub hwnd: isize,
    /// Executable file name, e.g. `Discord.exe` ("" when it cannot be read).
    pub process: String,
    pub title: String,
    /// Visible frame (DWM bounds) in physical screen coordinates.
    pub rect: IRect,
    pub minimized: bool,
}

/// Visible, titled top-level windows, front to back.
pub fn top_windows() -> Vec<TopWindow> {
    let mut list: Vec<TopWindow> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut Vec<TopWindow> as isize));
    }
    list
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = unsafe { &mut *(lparam.0 as *mut Vec<TopWindow>) };
    if let Some(window) = describe(hwnd) {
        list.push(window);
    }
    BOOL::from(true)
}

fn describe(hwnd: HWND) -> Option<TopWindow> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut cloaked: u32 = 0;
        let is_cloaked = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, size_of::<u32>() as u32).is_ok() && cloaked != 0;
        if is_cloaked || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return None;
        }
    }
    let title = title(hwnd);
    if title.is_empty() {
        return None;
    }
    let minimized = unsafe { IsIconic(hwnd).as_bool() };
    let rect = super::window_list::window_rect(hwnd).unwrap_or(IRect::EMPTY);
    Some(TopWindow { hwnd: hwnd.0 as isize, process: process_name(hwnd), title, rect, minimized })
}

fn title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn process_name(hwnd: HWND) -> String {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return String::new() };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.is_ok();
    unsafe {
        let _ = CloseHandle(process);
    }
    if !ok {
        return String::new();
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    path.rsplit(['\\', '/']).next().unwrap_or_default().to_string()
}

/// The foreground window.
pub fn active() -> Option<TopWindow> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    describe(hwnd).or_else(|| {
        let rect = super::window_list::window_rect(hwnd)?;
        Some(TopWindow { hwnd: hwnd.0 as isize, process: process_name(hwnd), title: title(hwnd), rect, minimized: false })
    })
}

/// The window's visible frame as RGBA, even when other windows cover it.
/// Falls back to the screen when `PrintWindow` fails or draws nothing.
pub fn capture(window: &TopWindow) -> Result<RgbaImage> {
    if window.minimized {
        bail!("the window \"{}\" is minimized", window.title);
    }
    if window.rect.is_empty() {
        bail!("the window \"{}\" has no visible area", window.title);
    }
    match print_window(window) {
        Ok(image) if !all_black(&image) => Ok(image),
        _ => super::screen::capture_rect(window.rect, false),
    }
}

fn all_black(image: &RgbaImage) -> bool {
    image.pixels().all(|p| p.0[0] == 0 && p.0[1] == 0 && p.0[2] == 0)
}

fn print_window(window: &TopWindow) -> Result<RgbaImage> {
    let hwnd = HWND(window.hwnd as *mut c_void);
    // PrintWindow draws the whole window rect, invisible resize borders included.
    let mut full = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut full)? };
    let (w, h) = (full.right - full.left, full.bottom - full.top);
    if w <= 0 || h <= 0 {
        bail!("empty window");
    }
    let pixels = unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        let bitmap = match CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) => b,
            Err(e) => {
                let _ = DeleteDC(mem);
                ReleaseDC(None, screen);
                bail!("CreateDIBSection failed: {e}");
            }
        };
        let previous = SelectObject(mem, bitmap.into());
        let printed = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
        let _ = GdiFlush();
        let copy = (printed && !bits.is_null()).then(|| std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec());
        SelectObject(mem, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        match copy {
            Some(c) => c,
            None => bail!("PrintWindow failed"),
        }
    };
    // Cut the visible frame out of the full window rect, BGRA -> RGBA.
    let frame = window.rect.translate(-full.left, -full.top).intersect(&IRect::new(0, 0, w, h));
    if frame.is_empty() {
        bail!("the frame is outside the window");
    }
    let mut rgba = Vec::with_capacity((frame.width() * frame.height() * 4) as usize);
    for y in frame.y0..frame.y1 {
        let start = (y * w + frame.x0) as usize * 4;
        for p in pixels[start..start + frame.width() as usize * 4].chunks_exact(4) {
            rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Ok(RgbaImage::from_raw(frame.width() as u32, frame.height() as u32, rgba).expect("buffer size matches"))
}
