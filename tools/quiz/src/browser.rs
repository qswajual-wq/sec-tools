//! The one browser that can be used while a question is on the screen, to look
//! the answer up. It runs with a profile of its own, so it never becomes one
//! more window of a browser that was already open, and it is closed when the
//! question screen goes away.

use crate::activity::BROWSERS;
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window};
use x11rb::rust_connection::RustConnection;

const HOME_PAGE: &str = "https://www.google.com";
/// Tried in this order. Firefox last: it shows pages of its own on a new profile.
const COMMANDS: &[&str] =
    &["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "brave-browser", "microsoft-edge", "firefox"];
/// Asking the window manager again too often makes windows flicker.
const BRING_EVERY: Duration = Duration::from_millis(700);
/// How long a closed browser has to end on its own.
const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// The second _NET source: a pager, which window managers always obey.
const FROM_PAGER: u32 = 2;
const STATE_ADD: u32 = 1;

struct Atoms {
    clients: u32,
    active: u32,
    close: u32,
    state: u32,
    tall: u32,
    wide: u32,
}

pub struct Browser {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
    child: Option<Child>,
    /// Windows that are not this browser's: those open before it started,
    /// and later ones of other apps.
    others: HashSet<Window>,
    windows: Vec<Window>,
    /// What the window manager put around each of them, on the root window.
    frames: Vec<Window>,
    /// The browser window used last, which comes back to the front.
    front: Option<Window>,
    brought: Option<Instant>,
    pub opened: Instant,
}

impl Browser {
    pub fn open() -> Result<Browser> {
        let (conn, number) = x11rb::connect(None).context("cannot reach the X display")?;
        let root = conn.setup().roots[number].root;
        let atom = |name: &str| -> Result<u32> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let atoms = Atoms {
            clients: atom("_NET_CLIENT_LIST")?,
            active: atom("_NET_ACTIVE_WINDOW")?,
            close: atom("_NET_CLOSE_WINDOW")?,
            state: atom("_NET_WM_STATE")?,
            tall: atom("_NET_WM_STATE_MAXIMIZED_VERT")?,
            wide: atom("_NET_WM_STATE_MAXIMIZED_HORZ")?,
        };
        let mut browser = Browser {
            conn,
            root,
            atoms,
            child: None,
            others: HashSet::new(),
            windows: Vec::new(),
            frames: Vec::new(),
            front: None,
            brought: None,
            opened: Instant::now(),
        };
        browser.others = browser.clients()?.into_iter().collect();
        let (name, path) = find().context("no browser found: install Chromium or Firefox")?;
        let mut command = Command::new(&path);
        let profile = profile(name)?;
        if name == "firefox" {
            firefox_prefs(&profile)?;
            command.arg("--new-instance").arg("--profile").arg(&profile);
        } else {
            command.arg(format!("--user-data-dir={}", profile.display()));
            command.args(["--no-first-run", "--no-default-browser-check", "--start-maximized", "--new-window"]);
        }
        // Nothing of it on the terminal, where the tool may draw its own screen.
        command.arg(HOME_PAGE).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        browser.child = Some(command.spawn().with_context(|| format!("cannot start {}", path.display()))?);
        browser.opened = Instant::now();
        Ok(browser)
    }

    /// Find the browser's windows again: new ones come, closed ones go.
    pub fn look(&mut self) -> Result<()> {
        let clients = self.clients()?;
        let mut windows = Vec::new();
        for window in clients {
            if self.others.contains(&window) {
                continue;
            }
            if self.windows.contains(&window) {
                windows.push(window);
            } else if self.is_browser(window) {
                self.maximize(window)?;
                windows.push(window);
            } else {
                self.others.insert(window);
            }
        }
        self.windows = windows;
        self.frames = self.windows.iter().filter_map(|w| self.frame(*w)).collect();
        if self.front.is_some_and(|f| !self.windows.contains(&f)) {
            self.front = None;
        }
        Ok(())
    }

    pub fn has_windows(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn frames(&self) -> &[Window] {
        &self.frames
    }

    /// The window in front is one of the browser's.
    pub fn in_front(&mut self) -> Result<bool> {
        let reply = self.conn.get_property(false, self.root, self.atoms.active, AtomEnum::WINDOW, 0, 1)?.reply()?;
        let active = reply.value32().and_then(|mut v| v.next()).filter(|w| self.windows.contains(w));
        if active.is_some() {
            self.front = active;
        }
        Ok(active.is_some())
    }

    /// Ask the window manager to put the browser in front and give it the
    /// keyboard. Does nothing when it was just asked.
    pub fn bring(&mut self) -> Result<()> {
        if self.brought.is_some_and(|at| at.elapsed() < BRING_EVERY) {
            return Ok(());
        }
        let Some(window) = self.front.or(self.windows.first().copied()) else { return Ok(()) };
        self.send(window, self.atoms.active, [FROM_PAGER, x11rb::CURRENT_TIME, 0, 0, 0])?;
        self.brought = Some(Instant::now());
        Ok(())
    }

    fn clients(&self) -> Result<Vec<Window>> {
        let reply = self.conn.get_property(false, self.root, self.atoms.clients, AtomEnum::WINDOW, 0, 4096)?.reply()?;
        Ok(reply.value32().map(Iterator::collect).unwrap_or_default())
    }

    fn is_browser(&self, window: Window) -> bool {
        let class = self.conn.get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256);
        let class = class.ok().and_then(|c| c.reply().ok()).map(|r| String::from_utf8_lossy(&r.value).to_lowercase());
        class.is_some_and(|class| BROWSERS.iter().any(|name| class.contains(name)))
    }

    /// The window on the root that holds this one: the frame of the window manager.
    fn frame(&self, mut window: Window) -> Option<Window> {
        loop {
            let tree = self.conn.query_tree(window).ok()?.reply().ok()?;
            if tree.parent == self.root || tree.parent == x11rb::NONE {
                return Some(window);
            }
            window = tree.parent;
        }
    }

    /// Big, so that it covers what is behind it. The user may make it smaller.
    fn maximize(&self, window: Window) -> Result<()> {
        self.send(window, self.atoms.state, [STATE_ADD, self.atoms.tall, self.atoms.wide, FROM_PAGER, 0])
    }

    fn send(&self, window: Window, kind: u32, data: [u32; 5]) -> Result<()> {
        let event = ClientMessageEvent::new(32, window, kind, data);
        let to = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn.send_event(false, self.root, to, event)?;
        self.conn.flush()?;
        Ok(())
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // As if the user closed each window: the browser ends cleanly.
        for window in std::mem::take(&mut self.windows) {
            let _ = self.send(window, self.atoms.close, [x11rb::CURRENT_TIME, FROM_PAGER, 0, 0, 0]);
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

/// The first browser on the PATH.
fn find() -> Option<(&'static str, PathBuf)> {
    let path = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    COMMANDS.iter().find_map(|name| dirs.iter().map(|d| d.join(name)).find(|p| runs(p)).map(|p| (*name, p)))
}

fn runs(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Where the browser keeps its profile, so that sign-ins stay for the next
/// question.
fn profile(name: &str) -> Result<PathBuf> {
    let home = dirs::home_dir().context("no home folder")?;
    let data = dirs::data_dir().context("no data folder")?;
    let dir = profile_in(&home, &data, name);
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

/// A snap browser can write only inside its own folder.
fn profile_in(home: &Path, data: &Path, name: &str) -> PathBuf {
    let snap = home.join("snap").join(name.trim_end_matches("-browser"));
    match snap.is_dir() {
        true => snap.join("common").join("sec-tools-quiz"),
        false => data.join("sec-tools").join(format!("quiz-{name}")),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snap_browser_keeps_its_profile_in_its_own_folder() {
        let home = std::env::temp_dir().join(format!("quiz-browser-{}", std::process::id()));
        fs::create_dir_all(home.join("snap/chromium")).unwrap();
        let data = home.join(".local/share");
        let (chromium, firefox) = (profile_in(&home, &data, "chromium-browser"), profile_in(&home, &data, "firefox"));
        let _ = fs::remove_dir_all(&home);
        assert_eq!(chromium, home.join("snap/chromium/common/sec-tools-quiz"));
        assert_eq!(firefox, data.join("sec-tools/quiz-firefox"));
    }
}
