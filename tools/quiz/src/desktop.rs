//! The desktop on X11: which window is in front, how long no key was
//! touched, the hot key, and whether the microphone is in use.

use crate::activity::{Front, BROWSERS, WAITING};
use crate::history::History;
use crate::{sessions, vscode};
use anyhow::{bail, Context, Result};
use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, GrabMode, ModMask, Window};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// The key of the hot key, with Ctrl and Alt.
const HOTKEY: u32 = 0x71; // q

/// Fails where a question cannot hold the keyboard.
pub fn check_session() -> Result<()> {
    if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland") {
        bail!("quiz cannot hold the keyboard on Wayland; choose an Xorg session on the login screen");
    }
    Ok(())
}

/// Someone is likely in a call. ALSA knows it for every sound system, but not
/// for Bluetooth microphones.
pub fn microphone_in_use() -> bool {
    let list = |dir: &Path, start: &str, end: &str| -> Vec<_> {
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        let named = entries.filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(start) && n.ends_with(end)));
        named.map(|e| e.path()).collect()
    };
    let cards = list(Path::new("/proc/asound"), "card", "");
    let inputs = cards.iter().flat_map(|card| list(card, "pcm", "c")).flat_map(|pcm| list(&pcm, "sub", ""));
    inputs.into_iter().any(|sub| fs::read_to_string(sub.join("status")).is_ok_and(|s| s.contains("RUNNING")))
}

pub struct Desktop {
    conn: RustConnection,
    root: Window,
    active: u32,
    name: u32,
    history: RefCell<History>,
}

impl Desktop {
    pub fn connect() -> Result<Desktop> {
        let (conn, number) = x11rb::connect(None).context("cannot reach the X display (quiz needs a desktop on X11)")?;
        let root = conn.setup().roots[number].root;
        let atom = |name: &str| -> Result<u32> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let (active, name) = (atom("_NET_ACTIVE_WINDOW")?, atom("_NET_WM_NAME")?);
        Ok(Desktop { conn, root, active, name, history: RefCell::new(History::find()) })
    }

    /// Take the hot key for this program in every window. False when another
    /// program has it.
    pub fn grab_hotkey(&self) -> Result<bool> {
        let codes = crate::screen::keymap(&self.conn)?.codes(HOTKEY);
        let mut any = false;
        for code in codes {
            // Caps Lock and Num Lock on or off: the key is the same.
            for extra in [ModMask::from(0u16), ModMask::LOCK, ModMask::M2, ModMask::LOCK | ModMask::M2] {
                let mods = ModMask::CONTROL | ModMask::M1 | extra;
                let mode = GrabMode::ASYNC;
                any |= self.conn.grab_key(false, self.root, mods, code, mode, mode)?.check().is_ok();
            }
        }
        Ok(any)
    }

    /// Whether the hot key was pressed since the last call.
    pub fn hotkey_pressed(&self) -> Result<bool> {
        let mut pressed = false;
        while let Some(event) = self.conn.poll_for_event()? {
            pressed |= matches!(event, Event::KeyPress(_));
        }
        Ok(pressed)
    }

    /// The window in front and the time since the last key or mouse move.
    pub fn look(&self) -> Result<(Option<Front>, Duration)> {
        let active = self.conn.get_property(false, self.root, self.active, AtomEnum::WINDOW, 0, 1)?.reply()?;
        let window = active.value32().and_then(|mut v| v.next()).filter(|w| *w != 0);
        // A server that cannot tell: then only the window counts.
        let idle = self.conn.screensaver_query_info(self.root).ok().and_then(|c| c.reply().ok());
        let idle = Duration::from_millis(idle.map_or(0, |i| u64::from(i.ms_since_user_input)));
        let Some(window) = window else { return Ok((None, idle)) };
        let class = self.text(window, AtomEnum::WM_CLASS.into())?;
        // Two names, each with a NUL at its end; the second is the app.
        let app = class.split('\0').rfind(|n| !n.is_empty()).unwrap_or_default().to_string();
        let mut title = self.text(window, self.name)?;
        if title.is_empty() {
            title = self.text(window, AtomEnum::WM_NAME.into())?;
        }
        let folders = if vscode::is(&app) { vscode::folders(&title) } else { Vec::new() };
        let claude = sessions::busy(&app, &folders, WAITING);
        let lower = app.to_lowercase();
        let host = if BROWSERS.iter().any(|b| lower.contains(b)) { self.history.borrow_mut().host(&title) } else { None };
        Ok((Some(Front { app, title, host, folders, claude }), idle))
    }

    /// A text property; empty when the window has none or was just closed.
    fn text(&self, window: Window, property: u32) -> Result<String> {
        let reply = self.conn.get_property(false, window, property, AtomEnum::ANY, 0, 1024)?.reply();
        Ok(reply.map(|r| String::from_utf8_lossy(&r.value).into_owned()).unwrap_or_default())
    }
}
