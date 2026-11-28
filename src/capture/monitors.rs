use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::core::BOOL;

use crate::geom::IRect;

#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    /// Full monitor area in physical screen coordinates.
    pub rect: IRect,
    /// Area not covered by the taskbar.
    pub work: IRect,
    /// DPI scale (1.0 = 96 DPI).
    pub scale: f32,
}

pub fn enumerate() -> Vec<Monitor> {
    let mut monitors: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_monitor), LPARAM(&mut monitors as *mut Vec<Monitor> as isize));
    }
    monitors
}

unsafe extern "system" fn enum_monitor(monitor: HMONITOR, _dc: HDC, _rect: *mut RECT, lparam: LPARAM) -> BOOL {
    let monitors = unsafe { &mut *(lparam.0 as *mut Vec<Monitor>) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
        let r = info.rcMonitor;
        let w = info.rcWork;
        monitors.push(Monitor {
            rect: IRect::new(r.left, r.top, r.right, r.bottom),
            work: IRect::new(w.left, w.top, w.right, w.bottom),
            scale: dpi_x as f32 / 96.0,
        });
    }
    BOOL::from(true)
}

/// Monitor containing the point, or the nearest one.
pub fn at(monitors: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    monitors.iter().find(|m| m.rect.contains(x, y)).or_else(|| {
        monitors.iter().min_by_key(|m| {
            let (cx, cy) = m.rect.center();
            (cx - x).unsigned_abs() as u64 + (cy - y).unsigned_abs() as u64
        })
    })
}
