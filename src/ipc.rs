//! Forward "open with Snapy" to the existing process without creating a GPU window.
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, RegisterClassW, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_COPYDATA, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP};

/// What another process asked this one to do.
pub enum Msg {
    Open(PathBuf),
    Quit,
}

type Sink = Box<dyn Fn(Msg) + Send + Sync>;

static WAKER: OnceLock<Mutex<Option<Sink>>> = OnceLock::new();
const TAG: usize = 0x534e4150;
const QUIT_TAG: usize = 0x534e4151;
pub struct Receiver(HWND);
impl Receiver {
    pub fn new(sink: impl Fn(Msg) + Send + Sync + 'static) -> anyhow::Result<Self> {
        *WAKER.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(Box::new(sink));
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: w!("SnapyOpenFile"), ..Default::default() };
            anyhow::ensure!(RegisterClassW(&class) != 0, "registering file receiver");
            Ok(Self(CreateWindowExW(WS_EX_TOOLWINDOW, w!("SnapyOpenFile"), w!("SnapyOpenFile"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None)?))
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        unsafe { let _ = DestroyWindow(self.0); }
        if let Some(waker) = WAKER.get() { *waker.lock().unwrap() = None; }
    }
}
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && lparam.0 != 0 {
        let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
        if data.dwData == QUIT_TAG && let Some(waker) = WAKER.get() && let Some(waker) = &*waker.lock().unwrap() {
            waker(Msg::Quit);
            return LRESULT(1);
        }
        if data.dwData == TAG && !data.lpData.is_null() && data.cbData > 0 && data.cbData <= 65534 && data.cbData % 2 == 0 {
            let units = unsafe { std::slice::from_raw_parts(data.lpData as *const u16, data.cbData as usize / 2) };
            let path = PathBuf::from(std::ffi::OsString::from_wide(units));
            if path.is_absolute() && path.is_file() && let Some(waker) = WAKER.get() && let Some(waker) = &*waker.lock().unwrap() {
                waker(Msg::Open(path));
                return LRESULT(1);
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
pub fn forward(path: &Path) -> bool {
    let Ok(path) = std::path::absolute(path) else { return false };
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.len() > 32767 { return false }
    let data = COPYDATASTRUCT { dwData: TAG, cbData: (units.len() * 2) as u32, lpData: units.as_ptr() as *mut _ };
    // The first process may still be starting its event loop.
    for _ in 0..20 {
        if let Ok(hwnd) = unsafe { FindWindowW(w!("SnapyOpenFile"), w!("SnapyOpenFile")) } {
            let mut result = 0;
            let sent = unsafe { SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 2000, Some(&mut result)) };
            return sent.0 != 0 && result == 1;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// Asks the running snapy to quit, as the tray's exit does; `true` if it heard.
pub fn ask_to_quit() -> bool {
    let Ok(hwnd) = (unsafe { FindWindowW(w!("SnapyOpenFile"), w!("SnapyOpenFile")) }) else { return false };
    let data = COPYDATASTRUCT { dwData: QUIT_TAG, cbData: 0, lpData: std::ptr::null_mut() };
    let mut result = 0;
    let sent = unsafe { SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 2000, Some(&mut result)) };
    sent.0 != 0 && result == 1
}
