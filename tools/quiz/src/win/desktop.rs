//! The desktop on Windows: which window is in front, how long no key was
//! touched, the hot key, and whether the microphone is in use.

use crate::activity::{Front, BROWSERS, WAITING};
use crate::history::History;
use crate::{sessions, vscode};
use anyhow::Result;
use std::cell::RefCell;
use std::path::Path;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, RegisterHotKey, LASTINPUTINFO, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId, PeekMessageW, MSG, PM_REMOVE, WM_HOTKEY,
};

const HOTKEY_ID: i32 = 1;

/// Every Windows can hold the keyboard.
pub fn check_session() -> Result<()> {
    Ok(())
}

pub struct Desktop {
    history: RefCell<History>,
}

impl Desktop {
    pub fn connect() -> Result<Desktop> {
        Ok(Desktop { history: RefCell::new(History::find()) })
    }

    /// Take Ctrl+Alt+Q for this program; false when another program has it.
    /// It comes as a message to this thread.
    pub fn grab_hotkey(&self) -> Result<bool> {
        // SAFETY: a hot key of the thread, with no window.
        Ok(unsafe { RegisterHotKey(std::ptr::null_mut(), HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(b'Q')) } != 0)
    }

    /// Whether the hot key was pressed since the last call.
    pub fn hotkey_pressed(&self) -> Result<bool> {
        let mut pressed = false;
        // SAFETY: MSG is plain data that PeekMessageW fills.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) != 0 {
                pressed = true;
            }
        }
        Ok(pressed)
    }

    /// The window in front and the time since the last key or mouse move.
    pub fn look(&self) -> Result<(Option<Front>, Duration)> {
        let idle = idle();
        // SAFETY: no arguments.
        let window = unsafe { GetForegroundWindow() };
        // The desktop and the taskbar: nothing open.
        if window.is_null() || matches!(class(window).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return Ok((None, idle));
        }
        let app = app(window);
        let title = title(window);
        let folders = if vscode::is(&app) { vscode::folders(&title) } else { Vec::new() };
        let claude = sessions::busy(&app, &folders, WAITING);
        let lower = app.to_lowercase();
        let host = if BROWSERS.iter().any(|b| lower.contains(b)) { self.history.borrow_mut().host(&title) } else { None };
        Ok((Some(Front { app, title, host, folders, claude }), idle))
    }
}

fn idle() -> Duration {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: cbSize tells the size of the struct.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return Duration::ZERO;
    }
    // SAFETY: no arguments. Both count milliseconds and wrap together.
    let now = unsafe { GetTickCount() };
    Duration::from_millis(u64::from(now.wrapping_sub(info.dwTime)))
}

fn title(window: HWND) -> String {
    let mut buffer = [0u16; 512];
    // SAFETY: the length given is the length of the buffer.
    let len = unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

pub(crate) fn class(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: the length given is the length of the buffer.
    let len = unsafe { GetClassNameW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

/// The program of a window, as its file name without `.exe`: `chrome`, `Code`.
fn app(window: HWND) -> String {
    exe(window).and_then(|path| Some(Path::new(&path).file_stem()?.to_string_lossy().into_owned())).unwrap_or_default()
}

/// The full path of the program a window belongs to.
pub(crate) fn exe(window: HWND) -> Option<String> {
    let mut pid = 0;
    // SAFETY: pid is written by the call.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    exe_of(pid)
}

pub(crate) fn exe_of(pid: u32) -> Option<String> {
    // SAFETY: the handle is checked and closed; the size is the buffer's.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut size);
        CloseHandle(process);
        (ok != 0).then(|| String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

/// Someone is likely in a call: Windows notes, for each app that may use the
/// microphone, when it last started and stopped using it. Started and not
/// stopped yet means in use now.
pub fn microphone_in_use() -> bool {
    const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    let Some(store) = Key::open(HKEY_CURRENT_USER, STORE) else { return false };
    let apps = store.children();
    apps.iter().any(|name| {
        let Some(app) = Key::open(store.0, name) else { return false };
        // Programs that are not from the Store sit one level lower.
        if name == "NonPackaged" {
            return app.children().iter().any(|exe| Key::open(app.0, exe).is_some_and(|k| k.in_use()));
        }
        app.in_use()
    })
}

/// A registry key, closed when dropped.
struct Key(HKEY);

impl Key {
    fn open(parent: HKEY, path: &str) -> Option<Key> {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: the path ends with a NUL; the key is closed on drop.
        (unsafe { RegOpenKeyExW(parent, wide.as_ptr(), 0, KEY_READ, &mut key) } == ERROR_SUCCESS).then_some(Key(key))
    }

    fn children(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0.. {
            let mut buffer = [0u16; 512];
            let mut len = buffer.len() as u32;
            // SAFETY: the length given is the length of the buffer.
            let found = unsafe {
                RegEnumKeyExW(self.0, index, buffer.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
            };
            if found != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..len as usize]));
        }
        names
    }

    fn number(&self, name: &str) -> Option<u64> {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let (mut value, mut size) = (0u64, 8u32);
        // SAFETY: room for the 8 bytes of a QWORD.
        let found = unsafe {
            RegQueryValueExW(self.0, wide.as_ptr(), std::ptr::null(), std::ptr::null_mut(), (&mut value as *mut u64).cast(), &mut size)
        };
        (found == ERROR_SUCCESS).then_some(value)
    }

    fn in_use(&self) -> bool {
        self.number("LastUsedTimeStart").is_some_and(|t| t != 0) && self.number("LastUsedTimeStop") == Some(0)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key opened by RegOpenKeyExW.
        unsafe { RegCloseKey(self.0) };
    }
}
