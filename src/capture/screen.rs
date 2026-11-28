//! GDI screen grabbing (same approach as ShareX: BitBlt with CAPTUREBLT so
//! layered windows are included, cursor drawn on top with DrawIconEx).

use std::ffi::c_void;
use std::ptr::null_mut;

use anyhow::{Result, bail};
use image::RgbaImage;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HDC, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, GetSystemMetrics,
    HICON, ICONINFO, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::geom::IRect;

/// Bounds of all monitors in physical screen coordinates.
pub fn virtual_screen() -> IRect {
    unsafe {
        IRect::from_xywh(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// The screen rect as RGBA.
pub fn capture_rect(rect: IRect, with_cursor: bool) -> Result<RgbaImage> {
    let mut image = capture_rect_bgra(rect, with_cursor)?;
    for px in image.pixels_mut() {
        px.0.swap(0, 2);
    }
    Ok(image)
}

/// The screen rect as BGRA (in an `RgbaImage` buffer), opaque: what gpui
/// draws as is, so the region picker shows it without another copy.
pub fn capture_rect_bgra(rect: IRect, with_cursor: bool) -> Result<RgbaImage> {
    if rect.is_empty() {
        bail!("nothing to capture");
    }
    let (w, h) = (rect.width(), rect.height());
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            bail!("GetDC failed");
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            bail!("CreateCompatibleDC failed");
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        let bitmap = match CreateDIBSection(Some(screen_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) => bitmap,
            Err(err) => {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                bail!("CreateDIBSection failed: {err}");
            }
        };
        let previous = SelectObject(mem_dc, bitmap.into());
        if previous.is_invalid() || previous.0 as isize == -1 || bits.is_null() {
            let _ = DeleteDC(mem_dc);
            let _ = DeleteObject(bitmap.into());
            ReleaseDC(None, screen_dc);
            bail!("selecting capture bitmap failed");
        }
        let blit = BitBlt(mem_dc, 0, 0, w, h, Some(screen_dc), rect.x0, rect.y0, SRCCOPY | CAPTUREBLT);
        if blit.is_ok() && with_cursor {
            draw_cursor(mem_dc, rect.x0, rect.y0);
        }
        let flushed = GdiFlush().as_bool();

        let len = (w as usize) * (h as usize) * 4;
        let bgra = std::slice::from_raw_parts(bits as *const u8, len);
        let mut pixels = bgra.to_vec();
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }

        SelectObject(mem_dc, previous);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        if let Err(err) = blit {
            bail!("BitBlt failed: {err}");
        }
        if !flushed { bail!("GdiFlush failed"); }
        Ok(RgbaImage::from_raw(w as u32, h as u32, pixels).expect("buffer size matches"))
    }
}

pub(crate) unsafe fn draw_cursor(dc: HDC, origin_x: i32, origin_y: i32) {
    unsafe {
        let mut cursor = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut cursor).is_err() || cursor.flags != CURSOR_SHOWING {
            return;
        }
        let icon = HICON(cursor.hCursor.0);
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info).is_err() {
            return;
        }
        let x = cursor.ptScreenPos.x - info.xHotspot as i32 - origin_x;
        let y = cursor.ptScreenPos.y - info.yHotspot as i32 - origin_y;
        let _ = DrawIconEx(dc, x, y, icon, 0, 0, 0, None, DI_NORMAL);
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask.into());
        }
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor.into());
        }
    }
}
