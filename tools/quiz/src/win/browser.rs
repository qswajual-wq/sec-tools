//! The one browser that can be used while a question is on the screen, to look
//! the answer up. It runs with a profile of its own, so it never becomes one
//! more window of a browser that was already open, and it is closed when the
//! question screen goes away.

use crate::desktop::exe;
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_MENU};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetForegroundWindow, GetWindow, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow,
    ShowWindow, GA_ROOTOWNER, GW_OWNER, SW_MAXIMIZE, SW_RESTORE, WM_CLOSE,
};

const HOME_PAGE: &str = "https://chatgpt.com";
/// Asking for the front again too often makes windows flicker.
const BRING_EVERY: Duration = Duration::from_millis(700);
/// How long a closed browser has to end on its own.
const CLOSE_WAIT: Duration = Duration::from_secs(5);

pub struct Browser {
    child: Option<Child>,
    /// The program, to tell its windows from those of other programs.
    exe: String,
    /// Windows that are not this browser's: those open before it started,
    /// and later ones of other programs.
    others: HashSet<usize>,
    windows: Vec<HWND>,
    /// The browser window used last, which comes back to the front.
    front: Option<HWND>,
    brought: Option<Instant>,
    pub opened: Instant,
}

impl Browser {
    pub fn open() -> Result<Browser> {
        let (name, path) = find().context("no browser found: install Chrome, Edge or Firefox")?;
        let others = top_windows().into_iter().map(|w| w as usize).collect();
        let profile = profile(name)?;
        let mut command = Command::new(&path);
        if name == "firefox" {
            firefox_prefs(&profile)?;
            command.arg("-no-remote").arg("-profile").arg(&profile);
        } else {
            command.arg(format!("--user-data-dir={}", profile.display()));
            command.args(["--no-first-run", "--no-default-browser-check", "--start-maximized", "--new-window"]);
        }
        command.arg(HOME_PAGE).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let child = command.spawn().with_context(|| format!("cannot start {}", path.display()))?;
        Ok(Browser {
            child: Some(child),
            exe: path.to_string_lossy().to_lowercase(),
            others,
            windows: Vec::new(),
            front: None,
            brought: None,
            opened: Instant::now(),
        })
    }

    /// Find the browser's windows again: new ones come, closed ones go.
    pub fn look(&mut self) -> Result<()> {
        let mut windows = Vec::new();
        for window in top_windows() {
            if self.others.contains(&(window as usize)) {
                continue;
            }
            if self.windows.contains(&window) {
                windows.push(window);
            } else if exe(window).is_some_and(|e| e.to_lowercase() == self.exe) {
                // SAFETY: a window that EnumWindows just gave.
                unsafe { ShowWindow(window, SW_MAXIMIZE) };
                windows.push(window);
            } else {
                self.others.insert(window as usize);
            }
        }
        self.windows = windows;
        if self.front.is_some_and(|f| !self.windows.contains(&f)) {
            self.front = None;
        }
        Ok(())
    }

    pub fn has_windows(&self) -> bool {
        !self.windows.is_empty()
    }

    /// The window in front is one of the browser's, or a dialog of one.
    pub fn in_front(&mut self) -> Result<bool> {
        // SAFETY: no arguments; a null window is checked.
        let active = unsafe { GetForegroundWindow() };
        if active.is_null() {
            return Ok(false);
        }
        // SAFETY: a live window.
        let root = unsafe { GetAncestor(active, GA_ROOTOWNER) };
        let found = [active, root].into_iter().find(|w| self.windows.contains(w));
        if found.is_some() {
            self.front = found;
        }
        Ok(found.is_some())
    }

    /// Put the browser in front with the keyboard. Windows lets a program in
    /// the background do that only right after a key press, so it presses Alt.
    /// Does nothing when it was just asked.
    pub fn bring(&mut self) -> Result<()> {
        if self.brought.is_some_and(|at| at.elapsed() < BRING_EVERY) {
            return Ok(());
        }
        let Some(window) = self.front.or(self.windows.first().copied()) else { return Ok(()) };
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_MENU, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        };
        let alt = [key(0), key(KEYEVENTF_KEYUP)];
        // SAFETY: a window of the browser, and inputs of the size given.
        unsafe {
            SendInput(alt.len() as u32, alt.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            if IsIconic(window) != 0 {
                ShowWindow(window, SW_RESTORE);
            }
            SetForegroundWindow(window);
        }
        self.brought = Some(Instant::now());
        Ok(())
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // As if the user closed each window: the browser ends cleanly.
        for window in std::mem::take(&mut self.windows) {
            // SAFETY: posting to a window that may already be gone is harmless.
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        }
        let Some(mut child) = self.child.take() else { return };
        thread::spawn(move || {
            let end = Instant::now() + CLOSE_WAIT;
            while Instant::now() < end {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                thread::sleep(Duration::from_millis(200));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

/// The visible windows of the desktop that no other window owns.
fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the Vec below, alive during EnumWindows.
        unsafe {
            if IsWindowVisible(window) != 0 && GetWindow(window, GW_OWNER).is_null() {
                (*(list as *mut Vec<HWND>)).push(window);
            }
        }
        1
    }
    let mut list: Vec<HWND> = Vec::new();
    // SAFETY: the callback only pushes to `list`, which outlives the call.
    unsafe { EnumWindows(Some(add), &mut list as *mut Vec<HWND> as LPARAM) };
    list
}

/// The first browser installed, in the places installers put them.
fn find() -> Option<(&'static str, PathBuf)> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let (programs, programs_x86, local) = (env("ProgramFiles"), env("ProgramFiles(x86)"), env("LOCALAPPDATA"));
    let roots = [&programs, &programs_x86, &local];
    let browsers: [(&str, &str); 4] = [
        ("chrome", r"Google\Chrome\Application\chrome.exe"),
        ("brave", r"BraveSoftware\Brave-Browser\Application\brave.exe"),
        ("edge", r"Microsoft\Edge\Application\msedge.exe"),
        ("firefox", r"Mozilla Firefox\firefox.exe"),
    ];
    browsers.iter().find_map(|(name, path)| {
        roots.iter().filter_map(|root| root.as_ref()).map(|root| root.join(path)).find(|p| p.is_file()).map(|p| (*name, p))
    })
}

/// Where the browser keeps its profile, so that sign-ins stay for the next
/// question.
fn profile(name: &str) -> Result<PathBuf> {
    let dir = dirs::data_local_dir().context("no local data folder")?.join("sec-tools").join(format!("quiz-{name}"));
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

/// No welcome pages and no questions about the default browser.
fn firefox_prefs(profile: &Path) -> Result<()> {
    let file = profile.join("user.js");
    if file.exists() {
        return Ok(());
    }
    let prefs = [
        ("browser.shell.checkDefaultBrowser", "false"),
        ("browser.aboutwelcome.enabled", "false"),
        ("datareporting.policy.dataSubmissionPolicyBypassNotification", "true"),
        ("browser.startup.homepage_override.mstone", "\"ignore\""),
    ];
    let text: String = prefs.iter().map(|(name, value)| format!("user_pref(\"{name}\", {value});\n")).collect();
    fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))
}
