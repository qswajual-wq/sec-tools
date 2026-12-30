//! The question on the screen on Windows: one topmost window over all
//! monitors, and a low-level keyboard hook that keeps every key for the
//! question until it is answered.
//!
//! Windows cannot be made to give one program all keys: the hook takes them
//! before any window sees them, Alt+Tab and the Windows key too. Ctrl+Alt+Del
//! and Win+L stay with Windows. The window and the hook live on a thread that
//! does nothing else, because Windows drops a hook that answers slowly. Both
//! are gone when the program ends, however it ends.

use crate::browser::Browser;
use crate::input::{Key, Typing};
use crate::round::{End, Round, Source, BACK};
use crate::text::Fonts;
use anyhow::{bail, Result};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, StretchDIBits,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, GetKeyboardLayout, ToUnicodeEx, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F1, VK_F12, VK_F2, VK_F3, VK_HOME, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL, VK_RETURN,
    VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow, GetSystemMetrics,
    GetWindowThreadProcessId, LoadCursorW, MsgWaitForMultipleObjects, PeekMessageW, RegisterClassW, SetForegroundWindow, SetWindowPos,
    SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx, HC_ACTION, HHOOK, HWND_TOPMOST, IDC_ARROW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    PM_REMOVE, QS_ALLINPUT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WH_KEYBOARD_LL, WM_CLOSE, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT,
    WM_SYSKEYDOWN, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// How often to look after the browser while it is open.
const BROWSER_LOOK: Duration = Duration::from_millis(100);
/// How long a browser has to show its first window.
const BROWSER_START: Duration = Duration::from_secs(30);
/// How long Windows has to put the browser in front.
const BROWSER_FRONT: Duration = Duration::from_secs(3);
/// How often the question goes back over windows that came on top.
const RAISE_EVERY: Duration = Duration::from_millis(250);
/// Only one question on the screen at a time, from any copy of the tool.
const ONE_SCREEN: &str = "Local\\sec-tools-quiz-screen";

/// What the user sees.
#[derive(Debug, PartialEq)]
enum View {
    Question,
    /// The browser starts; the question stays until its window comes.
    Opening,
    /// The browser is in front and has the keyboard. `seen`: it has been in
    /// front, so leaving it now means the user went to another window.
    Browser { since: Instant, seen: bool },
}

/// Fails when this machine cannot show a question.
pub fn probe() -> Result<()> {
    Fonts::load().map(drop)
}

/// Lock the screen until a question is answered. `source` gives the questions,
/// `typing` keeps what F2 chose for the next time.
pub fn ask(source: &mut dyn Source, typing: &mut Typing, model: &str, stop: &AtomicBool) -> Result<End> {
    let Some(_one) = OneScreen::take() else { return Ok(End::Busy) };
    let mut fonts = Fonts::load()?;
    let ui = Ui::start()?;
    ui.order(Order::Lock);
    let mut round = Round::new(source.next(), *typing, model);
    // Closed when it is dropped, at the end of the question, before the window.
    let mut browser: Option<Browser> = None;
    let mut view = View::Question;
    let mut looked = Instant::now();
    let mut dirty = true;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(End::Stopped);
        }
        let browsing = matches!(view, View::Browser { .. });
        while let Ok(news) = ui.news.try_recv() {
            match news {
                // While the browser is open only F3, back to the question, and
                // F12 come here: the way out never depends on the browser.
                News::Key(Key::F3) if browsing => {
                    ui.order(Order::Lock);
                    view = View::Question;
                    dirty = true;
                }
                News::Key(Key::F12) if browsing => return Ok(End::Skipped),
                News::Key(_) if browsing => {}
                News::Key(key) => {
                    if let Some(end) = round.on_key(key, &mut || source.next()) {
                        return Ok(end);
                    }
                    *typing = round.line.typing();
                    dirty = true;
                }
                News::Resized => dirty = true,
            }
        }
        if std::mem::take(&mut round.browse) && view == View::Question {
            round.browser_note.clear();
            if browser.as_ref().is_none_or(|b| !b.has_windows()) {
                // The one before was closed by the user.
                browser = None;
                match Browser::open() {
                    Ok(b) => {
                        browser = Some(b);
                        view = View::Opening;
                        round.browser_note = "Opening the browser...".into();
                    }
                    Err(e) => round.browser_note = format!("{e:#}"),
                }
            } else {
                view = View::Opening;
            }
            dirty = true;
        }
        if let (Some(b), false) = (browser.as_mut(), view == View::Question) {
            if looked.elapsed() >= BROWSER_LOOK {
                looked = Instant::now();
                let before = std::mem::discriminant(&view);
                view = look_after(b, view, &ui, &mut round)?;
                dirty |= std::mem::discriminant(&view) != before;
            }
        }
        dirty |= round.take_verdict();
        if let Some(outcome) = round.outcome.take() {
            round.progress_note = source.record(&round.question, outcome);
        }
        if dirty {
            ui.order(Order::Show(frame(&round, &mut fonts)));
            dirty = false;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

/// One look at the open browser: what the user sees next.
fn look_after(browser: &mut Browser, view: View, ui: &Ui, round: &mut Round) -> Result<View> {
    browser.look()?;
    match view {
        View::Question => Ok(View::Question),
        View::Opening if browser.has_windows() => {
            round.browser_note.clear();
            ui.order(Order::Release);
            browser.bring()?;
            Ok(View::Browser { since: Instant::now(), seen: false })
        }
        View::Opening if browser.opened.elapsed() >= BROWSER_START => {
            round.browser_note = "The browser did not open.".into();
            Ok(View::Question)
        }
        View::Opening => Ok(View::Opening),
        View::Browser { since, seen } => {
            if !browser.has_windows() {
                ui.order(Order::Lock);
                return Ok(View::Question);
            }
            let in_front = browser.in_front()?;
            if !in_front && (seen || since.elapsed() >= BROWSER_FRONT) {
                ui.order(Order::Lock);
                round.browser_note = "Only the browser can be used while a question is on the screen.".into();
                return Ok(View::Question);
            }
            if !in_front {
                browser.bring()?;
            }
            Ok(View::Browser { since, seen: seen || in_front })
        }
    }
}

/// The question drawn for the main monitor, placed in the window, which starts
/// at the top left corner of all monitors together.
fn frame(round: &Round, fonts: &mut Fonts) -> Frame {
    let (left, top) = (metric(SM_XVIRTUALSCREEN), metric(SM_YVIRTUALSCREEN));
    let monitor = main_monitor().unwrap_or(RECT { left, top, right: left + metric(SM_CXVIRTUALSCREEN), bottom: top + metric(SM_CYVIRTUALSCREEN) });
    let (width, height) = ((monitor.right - monitor.left).max(1), (monitor.bottom - monitor.top).max(1));
    let canvas = round.draw(fonts, width as usize, height as usize);
    Frame { pixels: canvas.pixels, width, height, x: monitor.left - left, y: monitor.top - top }
}

fn main_monitor() -> Option<RECT> {
    // SAFETY: cbSize tells the size of the struct.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcMonitor)
    }
}

fn metric(index: windows_sys::Win32::UI::WindowsAndMessaging::SYSTEM_METRICS_INDEX) -> i32 {
    // SAFETY: a plain query.
    unsafe { GetSystemMetrics(index) }
}

/// Held while a question is on the screen.
struct OneScreen(HANDLE);

impl OneScreen {
    fn take() -> Option<OneScreen> {
        let name = wide(ONE_SCREEN);
        // SAFETY: the name ends with a NUL; the handle is closed on drop.
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            if handle.is_null() {
                // Cannot tell: better a question than none.
                return Some(OneScreen(handle));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return None;
            }
            Some(OneScreen(handle))
        }
    }
}

impl Drop for OneScreen {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a handle from CreateMutexW.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// From the question to the window's thread.
enum Order {
    Show(Frame),
    /// Show the question over everything, and keep every key.
    Lock,
    /// Hide the question and let keys through, but F3 and F12.
    Release,
    Quit,
}

/// From the window's thread to the question.
enum News {
    Key(Key),
    /// A monitor came or went.
    Resized,
}

struct Frame {
    /// 0xRRGGBB, which Windows reads as blue, green, red, unused.
    pixels: Vec<u32>,
    width: i32,
    height: i32,
    x: i32,
    y: i32,
}

/// The window, its thread and its hook; all gone when dropped.
struct Ui {
    orders: Sender<Order>,
    news: Receiver<News>,
    thread: Option<JoinHandle<()>>,
}

impl Ui {
    fn start() -> Result<Ui> {
        let (orders, their_orders) = mpsc::channel();
        let (their_news, news) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let thread = thread::spawn(move || window_thread(their_orders, their_news, ready));
        match started.recv() {
            Ok(Ok(())) => Ok(Ui { orders, news, thread: Some(thread) }),
            Ok(Err(e)) => Err(e),
            Err(_) => bail!("the question window did not start"),
        }
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.order(Order::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Lock,
    Browse,
}

#[derive(Clone, Copy, Default)]
struct Mods {
    shift: bool,
    ctrl: bool,
    alt: bool,
    caps: bool,
}

thread_local! {
    // All used on the window's thread only: the hook runs there too.
    static MODE: Cell<Mode> = const { Cell::new(Mode::Lock) };
    static MODS: Cell<Mods> = Cell::new(Mods::default());
    static NEWS: RefCell<Option<Sender<News>>> = const { RefCell::new(None) };
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

fn window_thread(orders: Receiver<Order>, news: Sender<News>, ready: Sender<Result<()>>) {
    let (window, hook) = match open_window() {
        Ok(made) => made,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    NEWS.with(|n| *n.borrow_mut() = Some(news));
    let _ = ready.send(Ok(()));
    let mut raised = Instant::now();
    'run: loop {
        // SAFETY: MSG is plain data that PeekMessageW fills.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        }
        loop {
            match orders.try_recv() {
                Ok(Order::Show(frame)) => {
                    FRAME.with(|f| *f.borrow_mut() = Some(frame));
                    // SAFETY: our window.
                    unsafe { InvalidateRect(window, std::ptr::null(), 0) };
                }
                Ok(Order::Lock) => lock(window),
                Ok(Order::Release) => {
                    MODE.set(Mode::Browse);
                    // SAFETY: our window.
                    unsafe { ShowWindow(window, SW_HIDE) };
                }
                Ok(Order::Quit) | Err(mpsc::TryRecvError::Disconnected) => break 'run,
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if MODE.get() == Mode::Lock && raised.elapsed() >= RAISE_EVERY {
            raise(window);
            raised = Instant::now();
        }
        // Wakes for input, so the hook answers at once, or after 10 ms.
        // SAFETY: no handles to wait for.
        unsafe { MsgWaitForMultipleObjects(0, std::ptr::null(), 0, 10, QS_ALLINPUT) };
    }
    // SAFETY: the hook and window made by open_window on this thread.
    unsafe {
        UnhookWindowsHookEx(hook);
        DestroyWindow(window);
    }
    NEWS.with(|n| n.borrow_mut().take());
    FRAME.with(|f| f.borrow_mut().take());
}

fn open_window() -> Result<(HWND, HHOOK)> {
    let class_name = wide("SecToolsQuiz");
    // SAFETY: the strings end with NULs and outlive the calls that read them;
    // what fails is checked.
    unsafe {
        // Real pixels on every monitor, not ones scaled by Windows.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(std::ptr::null());
        let class = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        // Fails only when the class is there already, from the question before.
        RegisterClassW(&class);
        let title = wide("Question");
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            metric(SM_XVIRTUALSCREEN),
            metric(SM_YVIRTUALSCREEN),
            metric(SM_CXVIRTUALSCREEN),
            metric(SM_CYVIRTUALSCREEN),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if window.is_null() {
            bail!("cannot open the question window (error {})", GetLastError());
        }
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), instance, 0);
        if hook.is_null() {
            let code = GetLastError();
            DestroyWindow(window);
            bail!("cannot hold the keyboard (error {code})");
        }
        Ok((window, hook))
    }
}

/// Over all monitors, over every window, with every key.
fn lock(window: HWND) {
    // What the keys held now are: the hook did not see them go down.
    // SAFETY: plain queries.
    let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
    // SAFETY: a plain query.
    let caps = unsafe { GetKeyState(i32::from(VK_CAPITAL)) } & 1 != 0;
    MODS.set(Mods { shift: down(VK_SHIFT), ctrl: down(VK_CONTROL), alt: down(VK_MENU), caps });
    MODE.set(Mode::Lock);
    // SAFETY: our window.
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            metric(SM_XVIRTUALSCREEN),
            metric(SM_YVIRTUALSCREEN),
            metric(SM_CXVIRTUALSCREEN),
            metric(SM_CYVIRTUALSCREEN),
            SWP_NOACTIVATE,
        );
        ShowWindow(window, SW_SHOW);
        // Not needed for the keys, which come through the hook; it keeps the
        // window of a full screen video from staying over the question.
        SetForegroundWindow(window);
    }
    raise(window);
}

fn raise(window: HWND) {
    // SAFETY: our window.
    unsafe { SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW) };
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: called by Windows for our window, on its thread.
    unsafe {
        match message {
            WM_PAINT => {
                let mut paint: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(window, &mut paint);
                let (r, g, b) = ((BACK >> 16) & 0xff, (BACK >> 8) & 0xff, BACK & 0xff);
                let brush = CreateSolidBrush(r | (g << 8) | (b << 16));
                FillRect(dc, &paint.rcPaint, brush);
                DeleteObject(brush);
                FRAME.with(|f| {
                    if let Some(f) = f.borrow().as_ref() {
                        let mut info: BITMAPINFO = std::mem::zeroed();
                        info.bmiHeader = BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: f.width,
                            // Negative: the first row is the top one.
                            biHeight: -f.height,
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB,
                            ..std::mem::zeroed()
                        };
                        StretchDIBits(dc, f.x, f.y, f.width, f.height, 0, 0, f.width, f.height, f.pixels.as_ptr().cast(), &info, DIB_RGB_COLORS, SRCCOPY);
                    }
                });
                EndPaint(window, &paint);
                0
            }
            // Painted whole in WM_PAINT: no flicker.
            WM_ERASEBKGND => 1,
            WM_DISPLAYCHANGE => {
                if MODE.get() == Mode::Lock {
                    lock(window);
                }
                tell(News::Resized);
                0
            }
            // Only the tool closes it.
            WM_CLOSE => 0,
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }
}

/// Every key comes here first. While the question is up, all of them are kept
/// and told to it; while the browser is in front only F3 and F12 are.
unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
    unsafe {
        if code != HC_ACTION as i32 {
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }
        let info = &*(lparam as *const KBDLLHOOKSTRUCT);
        // Keys sent by programs, such as the Alt that brings the browser.
        if info.flags & LLKHF_INJECTED != 0 {
            return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
        }
        let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let vk = info.vkCode;
        let mode = MODE.get();
        let mut mods = MODS.get();
        let is = |keys: &[u16]| keys.iter().any(|k| u32::from(*k) == vk);
        if is(&[VK_SHIFT, VK_LSHIFT, VK_RSHIFT]) {
            mods.shift = down;
        } else if is(&[VK_CONTROL, VK_LCONTROL, VK_RCONTROL]) {
            mods.ctrl = down;
        } else if is(&[VK_MENU, VK_LMENU, VK_RMENU]) {
            mods.alt = down;
        } else if is(&[VK_CAPITAL]) && down && mode == Mode::Lock {
            // Kept from Windows, so it does not toggle by itself.
            mods.caps = !mods.caps;
        }
        MODS.set(mods);
        match mode {
            Mode::Lock => {
                if down {
                    if let Some(key) = translate(vk, info.scanCode, mods) {
                        tell(News::Key(key));
                    }
                }
                1
            }
            Mode::Browse if is(&[VK_F3, VK_F12]) => {
                if down {
                    tell(News::Key(if is(&[VK_F3]) { Key::F3 } else { Key::F12 }));
                }
                1
            }
            Mode::Browse => CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam),
        }
    }
}

fn tell(news: News) {
    NEWS.with(|n| {
        if let Some(tx) = n.borrow().as_ref() {
            let _ = tx.send(news);
        }
    });
}

/// What a key press means, with the keyboard layout of the window in front.
fn translate(vk: u32, scan: u32, mods: Mods) -> Option<Key> {
    let named = [
        (VK_RETURN, Key::Enter),
        (VK_BACK, Key::Backspace),
        (VK_ESCAPE, Key::Escape),
        (VK_DELETE, Key::Delete),
        (VK_LEFT, Key::Left),
        (VK_RIGHT, Key::Right),
        (VK_UP, Key::Up),
        (VK_DOWN, Key::Down),
        (VK_HOME, Key::Home),
        (VK_END, Key::End),
        (VK_F1, Key::F1),
        (VK_F2, Key::F2),
        (VK_F3, Key::F3),
        (VK_F12, Key::F12),
    ];
    if let Some((_, key)) = named.iter().find(|(code, _)| u32::from(*code) == vk) {
        return Some(*key);
    }
    // Ctrl and Alt together is AltGr, which types letters on some layouts.
    let altgr = mods.ctrl && mods.alt;
    let c = char_of(vk, scan, Mods { ctrl: altgr, alt: altgr, ..mods })?;
    if mods.ctrl && !altgr {
        return c.eq_ignore_ascii_case(&'u').then_some(Key::Clear);
    }
    if mods.alt && !altgr {
        return None;
    }
    Some(Key::Char(c))
}

fn char_of(vk: u32, scan: u32, mods: Mods) -> Option<char> {
    let mut state = [0u8; 256];
    let set = |state: &mut [u8; 256], key: u16, on: bool| state[usize::from(key)] = if on { 0x80 } else { 0 };
    set(&mut state, VK_SHIFT, mods.shift);
    set(&mut state, VK_CONTROL, mods.ctrl);
    set(&mut state, VK_MENU, mods.alt);
    state[usize::from(VK_CAPITAL)] = u8::from(mods.caps);
    let mut buffer = [0u16; 8];
    // SAFETY: the state has 256 entries and the length is the buffer's. Flag 4
    // keeps a dead key of the layout from changing what comes next.
    let count = unsafe {
        let layout = GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut()));
        ToUnicodeEx(vk, scan, state.as_ptr(), buffer.as_mut_ptr(), buffer.len() as i32, 4, layout)
    };
    if count <= 0 {
        return None;
    }
    String::from_utf16_lossy(&buffer[..count as usize]).chars().next().filter(|c| !c.is_control())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
