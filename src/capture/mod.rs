//! Freezing the screen: pixels of the whole virtual desktop plus the window
//! and monitor geometry needed by the region picker.

pub mod monitors;
pub mod top;
pub mod screen;
pub mod scroll;
pub mod window_list;

use std::sync::Arc;

use anyhow::Result;
use chrono::{DateTime, Local};
use gpui::RenderImage;
use image::RgbaImage;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};

use crate::geom::IRect;
pub use monitors::Monitor;
pub use window_list::WindowList;

pub struct Capture {
    /// Pixels of `bounds`, BGRA, ready for the region picker to draw.
    pub picture: Arc<RenderImage>,
    width: u32,
    height: u32,
    /// Virtual desktop rect in physical screen coordinates.
    pub bounds: IRect,
    pub monitors: Vec<Monitor>,
    pub windows: WindowList,
    /// Cursor in screen coordinates at capture time.
    pub cursor: (i32, i32),
    /// Visible frame of the window that had focus when capture started.
    pub foreground: Option<IRect>,
    pub taken_at: DateTime<Local>,
}

/// A finished capture ready for clipboard / disk / editor.
pub struct Shot {
    /// Shared by the clipboard, the save, the upload and the editor.
    pub image: Arc<RgbaImage>,
    /// DPI scale of the monitor the shot came from; annotation sizes follow it.
    pub scale: f32,
    /// Where it was on screen (screen coordinates), used to place the editor.
    pub screen_rect: IRect,
    pub taken_at: DateTime<Local>,
}

impl Capture {
    pub fn take(with_cursor: bool, ignore: &[HWND]) -> Result<Self> {
        let foreground = unsafe { GetForegroundWindow() };
        let foreground = (!foreground.is_invalid()).then(|| window_list::window_rect(foreground)).flatten();
        let bounds = screen::virtual_screen();
        let image = screen::capture_rect_bgra(bounds, with_cursor)?;
        let (width, height) = image.dimensions();
        let picture = Arc::new(RenderImage::new(vec![image::Frame::new(image)]));
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        Ok(Self {
            picture,
            width,
            height,
            bounds,
            monitors: monitors::enumerate(),
            windows: WindowList::enumerate(ignore),
            cursor: (cursor.x, cursor.y),
            foreground,
            taken_at: Local::now(),
        })
    }

    /// The whole picture in image coordinates.
    pub fn full(&self) -> IRect {
        IRect::new(0, 0, self.width as i32, self.height as i32)
    }

    fn bgra(&self) -> &[u8] {
        self.picture.as_bytes(0).expect("one frame")
    }

    /// The colour at an image point, if inside.
    pub fn rgb_at(&self, x: i32, y: i32) -> Option<[u8; 3]> {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return None;
        }
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let p = &self.bgra()[i..i + 4];
        Some([p[2], p[1], p[0]])
    }

    pub fn to_image_rect(&self, screen: IRect) -> IRect {
        screen.translate(-self.bounds.x0, -self.bounds.y0)
    }

    pub fn to_screen_rect(&self, image: IRect) -> IRect {
        image.translate(self.bounds.x0, self.bounds.y0)
    }

    pub fn monitor_at(&self, x: i32, y: i32) -> Option<&Monitor> {
        monitors::at(&self.monitors, x, y)
    }

    /// Crops a rect given in image coordinates into a finished shot.
    pub fn shot(&self, image_rect: IRect) -> Option<Shot> {
        let r = image_rect.intersect(&self.full());
        if r.is_empty() {
            return None;
        }
        // Only the picked rect becomes RGBA.
        let (stride, row) = (self.width as usize * 4, r.width() as usize * 4);
        let mut rgba = Vec::with_capacity(row * r.height() as usize);
        for y in r.y0..r.y1 {
            let start = y as usize * stride + r.x0 as usize * 4;
            for p in self.bgra()[start..start + row].chunks_exact(4) {
                rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
        let image = Arc::new(RgbaImage::from_raw(r.width() as u32, r.height() as u32, rgba)?);
        let screen_rect = self.to_screen_rect(r);
        let (cx, cy) = screen_rect.center();
        let scale = self.monitor_at(cx, cy).map_or(1.0, |m| m.scale);
        Some(Shot { image, scale, screen_rect, taken_at: self.taken_at })
    }
}

