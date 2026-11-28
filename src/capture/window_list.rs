//! Window rectangles for hover-to-select, ported from ShareX's
//! `WindowsRectangleList` (GPL-3.0). Rects are in physical screen coordinates
//! and ordered so that the first rect containing a point is the one the user
//! sees there: windows front-to-back, each window's controls before the window.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GWL_EXSTYLE, GetClassNameW, GetClientRect, GetWindowLongPtrW,
    GetWindowRect, IsIconic, IsWindowVisible, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::geom::IRect;

/// Classes that are never a meaningful capture target.
const IGNORED_CLASSES: &[&str] = &[
    "CEF-OSC-WIDGET", // NVIDIA GeForce overlay
    "Progman",        // desktop: fall back to the monitor instead
    "WorkerW",
];

#[derive(Clone, Debug, Default)]
pub struct WindowList {
    /// Top-level windows only.
    pub windows: Vec<IRect>,
    /// Child controls, client areas and windows (used while Ctrl is held).
    pub detailed: Vec<IRect>,
}

impl WindowList {
    pub fn enumerate(ignore: &[HWND]) -> Self {
        let mut collector = Collector { ignore, list: WindowList::default() };
        unsafe {
            let _ = EnumWindows(Some(enum_top_level), LPARAM(&mut collector as *mut Collector as isize));
        }
        collector.list
    }
}

struct Collector<'a> {
    ignore: &'a [HWND],
    list: WindowList,
}

unsafe extern "system" fn enum_top_level(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let collector = unsafe { &mut *(lparam.0 as *mut Collector) };
    collector.visit(hwnd);
    BOOL::from(true)
}

unsafe extern "system" fn enum_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let children = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    children.push(hwnd);
    BOOL::from(true)
}

impl Collector<'_> {
    fn visit(&mut self, hwnd: HWND) {
        if self.ignore.contains(&hwnd) || !is_candidate(hwnd) {
            return;
        }
        let Some(rect) = window_rect(hwnd) else { return };

        // EnumChildWindows walks all descendants, so no recursion is needed.
        // Smaller controls go first so the innermost one wins the hit test.
        let mut children = Vec::new();
        unsafe {
            let _ = EnumChildWindows(Some(hwnd), Some(enum_child), LPARAM(&mut children as *mut Vec<HWND> as isize));
        }
        let mut controls: Vec<IRect> = children
            .into_iter()
            .filter(|&child| unsafe { IsWindowVisible(child).as_bool() })
            .filter_map(raw_window_rect)
            .map(|r| r.intersect(&rect))
            .filter(|r| !r.is_empty() && *r != rect)
            .collect();
        controls.sort_by_key(IRect::area);
        controls.dedup();

        // Like ShareX: drop controls fully hidden behind something in front.
        for control in controls {
            if !self.list.detailed.iter().any(|front| front.contains_rect(&control)) {
                self.list.detailed.push(control);
            }
        }
        if let Some(client) = client_rect(hwnd)
            && !client.is_empty()
            && client != rect
        {
            self.list.detailed.push(client.intersect(&rect));
        }
        self.list.detailed.push(rect);
        self.list.windows.push(rect);
    }
}

fn is_candidate(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || is_cloaked(hwnd) {
            return false;
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let tool_overlay = WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0;
        if ex_style & tool_overlay == tool_overlay {
            return false;
        }
    }
    let class = class_name(hwnd);
    !IGNORED_CLASSES.iter().any(|ignored| class.eq_ignore_ascii_case(ignored))
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let result = unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, size_of::<u32>() as u32)
    };
    result.is_ok() && cloaked != 0
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

fn to_irect(r: RECT) -> IRect {
    IRect::new(r.left, r.top, r.right, r.bottom)
}

/// Visible frame of a top-level window: DWM extended bounds exclude the
/// invisible resize borders that `GetWindowRect` includes on Windows 10+.
pub fn window_rect(hwnd: HWND) -> Option<IRect> {
    let mut rect = RECT::default();
    let dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    };
    let r = if dwm.is_ok() { to_irect(rect) } else { raw_window_rect(hwnd)? };
    (!r.is_empty()).then_some(r)
}

fn raw_window_rect(hwnd: HWND) -> Option<IRect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect).ok()? };
    let r = to_irect(rect);
    (!r.is_empty()).then_some(r)
}

fn client_rect(hwnd: HWND) -> Option<IRect> {
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect).ok()? };
    let mut origin = POINT { x: 0, y: 0 };
    if !unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool() {
        return None;
    }
    Some(IRect::from_xywh(origin.x, origin.y, rect.right - rect.left, rect.bottom - rect.top))
}
