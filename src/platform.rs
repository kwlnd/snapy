//! Thin wrappers around the Win32 calls Snapy needs outside of capture.

use std::ffi::c_void;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{
    COLORREF, POINT, CloseHandle, ERROR_ALREADY_EXISTS, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, CreateMutexW, GetCurrentProcess, GetCurrentThreadId, SetProcessWorkingSetSize,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowThreadProcessId, HTTRANSPARENT, LWA_ALPHA, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND,
    MessageBoxW, RegisterClassW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowLongPtrW, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_NCDESTROY, WM_NCHITTEST, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, PCWSTR, w};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use crate::lang::t;

pub fn enable_dpi_awareness() {
    // winit does the same when the event loop starts; doing it first makes sure
    // nothing measures the screen in virtualized coordinates before that.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Holds a named mutex for the process lifetime so a second Snapy exits early.
pub struct SingleInstance(#[allow(dead_code)] HANDLE);

impl Drop for SingleInstance {
    fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } }
}

impl SingleInstance {
    pub fn acquire() -> Option<Self> {
        unsafe {
            let handle = CreateMutexW(None, true, w!("Local\\Snapy.SingleInstance")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self(handle))
        }
    }
}

pub fn message_box(text: &str, error: bool) {
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("snapy"), MB_OK | MB_SETFOREGROUND | icon);
    }
}

/// Same as [`message_box`] but does not block the caller.
pub fn message_box_async(text: String, error: bool) {
    std::thread::spawn(move || message_box(&text, error));
}

/// Other screenshot tools that are running and typically own PrintScreen.
pub fn running_screenshot_tools() -> Vec<&'static str> {
    const KNOWN: &[(&str, &str)] = &[
        ("sharex.exe", "ShareX"),
        ("lightshot.exe", "Lightshot"),
        ("greenshot.exe", "Greenshot"),
        ("flameshot.exe", "Flameshot"),
        ("snagit32.exe", "Snagit"),
        ("snagiteditor.exe", "Snagit"),
        ("picpick.exe", "PicPick"),
        ("screenpresso.exe", "Screenpresso"),
        ("gyazo.exe", "Gyazo"),
        ("dropbox.exe", "Dropbox"),
        ("onedrive.exe", "OneDrive"),
    ];
    let mut found = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snapshot, &mut entry).is_ok();
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..len]).to_ascii_lowercase();
            if let Some((_, name)) = KNOWN.iter().find(|(e, _)| *e == exe)
                && !found.contains(name)
            {
                found.push(*name);
            }
            ok = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        if !cfg!(debug_assertions) {
            message_box(&tr!("Snapy упал:\n\n{info}", "Snapy crashed:\n\n{info}"), true);
        }
    }));
}

pub fn hwnd(window: &(impl HasWindowHandle + ?Sized)) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut c_void)),
        _ => None,
    }
}

/// Stops DWM from fading the window in and out (the overlay must appear instantly).
pub fn disable_transitions(window: &(impl HasWindowHandle + ?Sized)) {
    if let Some(hwnd) = hwnd(window) {
        let disabled: i32 = 1;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disabled as *const i32 as *const c_void,
                size_of::<i32>() as u32,
            );
        }
    }
}

/// Windows 11 rounds the corners of the window itself.
pub fn round_corners(window: &(impl HasWindowHandle + ?Sized)) {
    if let Some(hwnd) = hwnd(window) {
        // DWMWA_WINDOW_CORNER_PREFERENCE = 33, DWMWCP_ROUND = 2
        let round: i32 = 2;
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33), &round as *const i32 as *const c_void, size_of::<i32>() as u32);
        }
    }
}

/// Raw window handle that can be stored without borrowing the window.
pub fn raw_hwnd(window: &(impl HasWindowHandle + ?Sized)) -> isize {
    hwnd(window).map_or(0, |h| h.0 as isize)
}

/// Keeps the window out of every screen capture (recordings, screen sharing).
pub fn exclude_from_capture(window: &(impl HasWindowHandle + ?Sized)) -> bool {
    hwnd(window).is_some_and(|h| unsafe { SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) }.is_ok())
}

/// Keeps the window above every other window without activating it.
pub fn set_topmost(window: &(impl HasWindowHandle + ?Sized)) {
    if let Some(h) = hwnd(window) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                h,
                Some(windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST),
                0,
                0,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            );
        }
    }
}

/// Takes the window out of the always-on-top band again.
pub fn set_not_topmost(window: &(impl HasWindowHandle + ?Sized)) {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_NOTOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
    if let Some(h) = hwnd(window) {
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// Lets every click fall through the window to whatever is under it, in any
/// program (`WS_EX_TRANSPARENT` with `WS_EX_LAYERED` at full alpha), or stops that.
pub fn set_click_through(window: isize, on: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{LWA_ALPHA, SetLayeredWindowAttributes, WS_EX_LAYERED, WS_EX_TRANSPARENT};
    if window == 0 {
        return;
    }
    let h = HWND(window as *mut c_void);
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let bits = (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0) as isize;
        if on {
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | bits);
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
        } else {
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex & !bits);
        }
    }
}

/// Starts moving the window with the mouse, as a press on a title bar does.
/// gpui swallows the press on a focusable element (it marks it handled), so a
/// drag area there never reaches Windows; this asks Windows directly.
pub fn start_window_drag(window: isize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, PostMessageW, SC_MOVE, WM_SYSCOMMAND};
    if window == 0 {
        return;
    }
    unsafe {
        let _ = ReleaseCapture();
        let _ = PostMessageW(Some(HWND(window as *mut c_void)), WM_SYSCOMMAND, WPARAM((SC_MOVE | HTCAPTION) as usize), LPARAM(0));
    }
}

/// The window's rect in physical screen pixels.
pub fn window_rect(window: isize) -> Option<crate::geom::IRect> {
    let mut r = windows::Win32::Foundation::RECT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(HWND(window as *mut c_void), &mut r) }.ok()?;
    Some(crate::geom::IRect::new(r.left, r.top, r.right, r.bottom))
}

/// Moves and sizes the window (physical pixels), keeping it on top, without activating it.
pub fn set_window_rect(window: isize, rect: crate::geom::IRect) {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOACTIVATE, SetWindowPos};
    unsafe {
        let _ = SetWindowPos(HWND(window as *mut c_void), Some(HWND_TOPMOST), rect.x0, rect.y0, rect.width(), rect.height(), SWP_NOACTIVATE);
    }
}

/// The mouse cursor in physical screen pixels.
pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) };
    (p.x, p.y)
}

/// Puts the window exactly over `rect` (physical screen pixels), above everything.
pub fn place_topmost(window: &(impl HasWindowHandle + ?Sized), rect: crate::geom::IRect) {
    borderless(window);
    if let Some(h) = hwnd(window) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                h,
                Some(windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST),
                rect.x0,
                rect.y0,
                rect.width(),
                rect.height(),
                windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW | windows::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED,
            );
        }
    }
}

/// A screen-covering surface, not a window: gpui gives even its pop-ups a
/// caption style, and Windows 11 then rounds the corners and draws a border,
/// so the overlay looked like a window stretched over the screen.
pub fn borderless(window: &(impl HasWindowHandle + ?Sized)) {
    use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME};
    let Some(h) = hwnd(window) else { return };
    unsafe {
        // gpui insets the client area of a window without a system title bar by
        // the resize frame (8 px left/right/bottom, 1 px top on Windows 11), so
        // the picture sat shifted against the real screen. Here the client is the window.
        let _ = SetWindowSubclass(h, Some(borderless_subclass), BORDERLESS_SUBCLASS, 0);
        let frame = (WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0 as isize;
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        SetWindowLongPtrW(h, GWL_STYLE, (style & !frame) | WS_POPUP.0 as isize);
        // DWMWA_WINDOW_CORNER_PREFERENCE = 33 → DWMWCP_DONOTROUND; DWMWA_BORDER_COLOR = 34 → DWMWA_COLOR_NONE.
        let square: i32 = 1;
        let _ = DwmSetWindowAttribute(h, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33), &square as *const i32 as *const c_void, size_of::<i32>() as u32);
        let no_border: u32 = 0xFFFF_FFFE;
        let _ = DwmSetWindowAttribute(h, windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(34), &no_border as *const u32 as *const c_void, size_of::<u32>() as u32);
    }
}

/// Puts the window over `rect` (physical screen pixels), above everything, without activating it.
pub fn place_noactivate(window: &(impl HasWindowHandle + ?Sized), rect: crate::geom::IRect) {
    if let Some(h) = hwnd(window) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                h,
                Some(windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST),
                rect.x0,
                rect.y0,
                rect.width(),
                rect.height(),
                windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW | windows::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED,
            );
        }
    }
}

const BORDERLESS_SUBCLASS: usize = 0x534e_4242;

unsafe extern "system" fn borderless_subclass(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::WM_NCCALCSIZE;
    match msg {
        // Leaving the proposed rect untouched makes the client area the whole window.
        WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(borderless_subclass), BORDERLESS_SUBCLASS);
        },
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Makes `owner` (a raw HWND) the owner of `window`: it then always stays above it.
pub fn set_owner(window: &(impl HasWindowHandle + ?Sized), owner: isize) {
    if let Some(h) = hwnd(window) {
        unsafe {
            SetWindowLongPtrW(h, windows::Win32::UI::WindowsAndMessaging::GWLP_HWNDPARENT, owner);
        }
    }
}

/// Clicks on the window no longer take focus from the app underneath. Call it
/// after showing the window: winit rewrites the extended style when its flags change.
pub fn set_no_activate(window: &(impl HasWindowHandle + ?Sized)) {
    if let Some(h) = hwnd(window) {
        unsafe {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
        }
    }
}

unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// A red frame just outside a screen rect: four thin click-through windows,
/// plain GDI so they cost nothing to show.
pub struct FrameStrips(Vec<HWND>);

impl FrameStrips {
    pub fn new(rect: crate::geom::IRect, thickness: i32) -> Option<Self> {
        static CLASS: OnceLock<bool> = OnceLock::new();
        let class = w!("SnapyRecordingFrame");
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let registered = *CLASS.get_or_init(|| {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(frame_proc),
                    hInstance: instance,
                    lpszClassName: class,
                    // theme::DANGER as 0x00BBGGRR
                    hbrBackground: CreateSolidBrush(COLORREF(0x0050_53EF)),
                    ..Default::default()
                };
                RegisterClassW(&wc) != 0
            });
            if !registered {
                return None;
            }
            let (r, t) = (rect, thickness.max(1));
            let parts = [
                (r.x0 - t, r.y0 - t, r.width() + 2 * t, t),
                (r.x0 - t, r.y1, r.width() + 2 * t, t),
                (r.x0 - t, r.y0, t, r.height()),
                (r.x1, r.y0, t, r.height()),
            ];
            let mut windows = Vec::new();
            for (x, y, w, h) in parts {
                let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED;
                let Ok(hwnd) = CreateWindowExW(ex, class, w!(""), WS_POPUP, x, y, w, h, None, None, Some(instance), None) else {
                    continue;
                };
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                windows.push(hwnd);
            }
            Some(Self(windows))
        }
    }
}

impl Drop for FrameStrips {
    fn drop(&mut self) {
        for hwnd in self.0.drain(..) {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

/// Grabs `rect` of the screen as if the window were not there, while it stays
/// visible. The window is hidden from capture only for this moment, so screen
/// sharing and recording still show it the rest of the time.
pub fn capture_under(window: isize, rect: crate::geom::IRect) -> anyhow::Result<image::RgbaImage> {
    let hwnd = HWND(window as *mut c_void);
    let excluded = window != 0 && unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok();
    if excluded {
        // Let DWM compose a frame without the window before reading the screen.
        unsafe {
            if let Err(error) = DwmFlush() {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
                anyhow::bail!(tr!("Не удалось подготовить экран без окна рисования: {error}", "Couldn't prepare the screen without the drawing window: {error}"));
            }
        }
    } else if window != 0 {
        anyhow::bail!(t("Не удалось исключить окно рисования из снимка", "Couldn't exclude the drawing window from the capture"));
    }
    let shot = crate::capture::screen::capture_rect(rect, false);
    if excluded {
        unsafe {
            SetWindowDisplayAffinity(hwnd, WDA_NONE)?;
        }
    }
    shot
}

/// Brings a window to the foreground even when Windows' focus-stealing rules
/// would refuse it, by briefly attaching to the current foreground thread.
pub fn force_foreground(window: &(impl HasWindowHandle + ?Sized)) {
    let Some(hwnd) = hwnd(window) else { return };
    unsafe {
        if SetForegroundWindow(hwnd).as_bool() {
            return;
        }
        let foreground = GetForegroundWindow();
        let fg_thread = GetWindowThreadProcessId(foreground, None);
        let our_thread = GetCurrentThreadId();
        if fg_thread != 0 && fg_thread != our_thread {
            let _ = AttachThreadInput(our_thread, fg_thread, true);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = AttachThreadInput(our_thread, fg_thread, false);
        }
    }
}

/// Gives the pages the process no longer touches back to Windows (after the GPU
/// driver is let go its memory stays resident otherwise).
pub fn trim_working_set() {
    // SAFETY: the pseudo handle of the own process; (MAX, MAX) means "trim".
    if let Err(err) = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) } {
        log::warn!("trim working set: {err}");
    }
}

pub fn open_path(path: &Path) {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(path.as_os_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// A window by its HWND, to own a file dialog: an owned dialog stays above
/// its window (without an owner it can open behind a full-screen board).
pub struct Owner(pub isize);

impl raw_window_handle::HasWindowHandle for Owner {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let hwnd = std::num::NonZeroIsize::new(self.0).ok_or(raw_window_handle::HandleError::Unavailable)?;
        let raw = raw_window_handle::RawWindowHandle::Win32(raw_window_handle::Win32WindowHandle::new(hwnd));
        // SAFETY: the window outlives the dialog it owns (the dialog is modal to it).
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) })
    }
}

impl raw_window_handle::HasDisplayHandle for Owner {
    fn display_handle(&self) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Ok(raw_window_handle::DisplayHandle::windows())
    }
}

/// Sends files to the Recycle Bin, silently (no confirmation, no progress).
pub fn recycle(paths: &[std::path::PathBuf]) -> anyhow::Result<()> {
    use windows::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
    use std::os::windows::ffi::OsStrExt;
    // A list of paths, each null-terminated, and one more null at the end.
    let mut from: Vec<u16> = Vec::new();
    for path in paths.iter().filter(|p| p.exists()) {
        let path = std::path::absolute(path)?;
        from.extend(path.as_os_str().encode_wide());
        from.push(0);
    }
    if from.is_empty() {
        return Ok(());
    }
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    anyhow::ensure!(code == 0 && !op.fAnyOperationsAborted.as_bool(), "SHFileOperation failed ({code:#x})");
    Ok(())
}

/// Debug: `SNAPY_OFFSCREEN=1` opens editor windows off the screen, without
/// activating them, so tests can drive them (posted messages, PrintWindow)
/// without anything showing over the user's windows.
pub fn offscreen_tests() -> bool {
    std::env::var_os("SNAPY_OFFSCREEN").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Debug (`offscreen_tests`): moves a hidden window off the screen, to the
/// bottom of the z-order, and shows it there without activating it.
pub fn park_offscreen(window: &(impl HasWindowHandle + ?Sized)) {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos};
    if let Some(h) = hwnd(window) {
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_BOTTOM), -4000, 0, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

pub fn show_in_explorer(path: &Path) {
    let _ = std::process::Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
        .spawn();
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Snapy");

fn open_run_key(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let mut key = HKEY::default();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, access, &mut key) };
    (status == ERROR_SUCCESS).then_some(key)
}

pub fn autostart_enabled() -> bool {
    let Some(key) = open_run_key(KEY_READ) else { return false };
    let status = unsafe { RegQueryValueExW(key, RUN_VALUE, None, None, None, None) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    status == ERROR_SUCCESS
}

pub fn set_autostart(enabled: bool) -> anyhow::Result<()> {
    let key = open_run_key(KEY_SET_VALUE).ok_or_else(|| anyhow::anyhow!("cannot open the Run registry key"))?;
    let status = if enabled {
        let exe = std::env::current_exe()?;
        let value = format!("\"{}\"", exe.display());
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
        unsafe { RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes)) }
    } else {
        unsafe { RegDeleteValueW(key, RUN_VALUE) }
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    anyhow::ensure!(status == ERROR_SUCCESS, "registry error {}", status.0);
    Ok(())
}

/// Installed fonts as (registry name, file): fonts for all users by file name,
/// fonts installed per user by full path.
pub fn installed_fonts() -> Vec<(String, String)> {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RegEnumValueW};
    const FONTS_KEY: PCWSTR = w!("Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts");
    let mut fonts = Vec::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut key = HKEY::default();
        if unsafe { RegOpenKeyExW(root, FONTS_KEY, None, KEY_READ, &mut key) } != ERROR_SUCCESS {
            continue;
        }
        for index in 0.. {
            let mut name = [0u16; 512];
            let mut name_len = name.len() as u32;
            let mut data = [0u16; 1024];
            let mut data_len = (data.len() * 2) as u32;
            let status = unsafe {
                RegEnumValueW(key, index, Some(windows::core::PWSTR(name.as_mut_ptr())), &mut name_len, None, None, Some(data.as_mut_ptr() as *mut u8), Some(&mut data_len))
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status != ERROR_SUCCESS {
                continue;
            }
            let file = &data[..(data_len as usize / 2).min(data.len())];
            let file = String::from_utf16_lossy(file).trim_end_matches('\0').to_owned();
            fonts.push((String::from_utf16_lossy(&name[..name_len as usize]), file));
        }
        unsafe {
            let _ = RegCloseKey(key);
        }
    }
    fonts
}

/// Parts of a window (client physical pixels) that take the mouse; clicks
/// anywhere else fall through to the window below it.
#[derive(Clone, Default)]
pub struct HitRegions(Arc<Mutex<Vec<crate::geom::IRect>>>);

impl HitRegions {
    pub fn set(&self, rects: Vec<crate::geom::IRect>) {
        if let Ok(mut r) = self.0.lock() {
            *r = rects;
        }
    }

    fn contains(&self, x: i32, y: i32) -> bool {
        self.0.lock().map_or(true, |r| r.iter().any(|r| r.contains(x, y)))
    }
}

const HIT_SUBCLASS: usize = 0x5e17;

/// Makes `window` click-through outside `regions`. The window below must belong
/// to the same thread (HTTRANSPARENT only passes the mouse within a thread).
pub fn pass_clicks_outside(window: &(impl HasWindowHandle + ?Sized), regions: &HitRegions) -> bool {
    let Some(h) = hwnd(window) else { return false };
    let data = Box::into_raw(Box::new(regions.clone())) as usize;
    let ok = unsafe { SetWindowSubclass(h, Some(hit_subclass), HIT_SUBCLASS, data) }.as_bool();
    if !ok {
        drop(unsafe { Box::from_raw(data as *mut HitRegions) });
    }
    ok
}

unsafe extern "system" fn hit_subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            let regions = unsafe { &*(data as *const HitRegions) };
            let mut p = POINT { x: (lparam.0 & 0xffff) as i16 as i32, y: ((lparam.0 >> 16) & 0xffff) as i16 as i32 };
            let _ = unsafe { ScreenToClient(hwnd, &mut p) };
            if !regions.contains(p.x, p.y) {
                return LRESULT(HTTRANSPARENT as isize);
            }
        }
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(hit_subclass), HIT_SUBCLASS);
            drop(Box::from_raw(data as *mut HitRegions));
        },
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}
