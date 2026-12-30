//! Tell work from free time: which window is in front, and when a key or the
//! mouse was last used. All of it stays on this machine.
//!
//! What is not known counts as work, so that a question never cuts into it.

use crate::history::History;
use crate::{sessions, vscode};
use anyhow::{Context, Result};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, GrabMode, ModMask, Window};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// The key, with Ctrl and Alt, that brings a question right away.
const HOTKEY: u32 = 0x71; // q
pub const HOTKEY_NAME: &str = "Ctrl+Alt+Q";

/// Nobody is at the machine after this long without a key or the mouse.
const AWAY: Duration = Duration::from_secs(5 * 60);
/// Waiting for Claude: it has worked for this long, and nothing was touched for
/// as long. Someone who reads along moves the mouse.
const WAITING: Duration = Duration::from_secs(60);
/// A look at YouTube is not a break yet: free time has to last this long.
const FREE_FOR: Duration = Duration::from_secs(2 * 60);

pub const BROWSERS: &[&str] =
    &["chrom", "firefox", "brave", "edge", "opera", "vivaldi", "librewolf", "zen", "epiphany"];
/// Parts of the names of apps that are not for work.
const FREE_APPS: &[&str] = &["vlc", "mpv", "totem", "celluloid", "spotify", "rhythmbox", "steam", "lutris", "heroic"];
/// In a browser only these sites are work, all others free time: a part of
/// the site's domain, or of the title while the domain is not known.
const WORK_SITES: &[&str] = &["github", "hasura", "grafana", "fastboy", "linear"];

/// The window in front.
#[derive(Debug, Default, PartialEq, Clone)]
pub struct Front {
    pub app: String,
    pub title: String,
    /// In a browser: the domain of the page, when its history knows it.
    pub host: Option<String>,
    /// In VS Code: the folder that is open. More than one when several have
    /// the name in the title and nothing tells which one it is.
    pub folders: Vec<PathBuf>,
    /// Claude Code has been busy in this window for a while.
    pub claude: bool,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum State {
    Working,
    Free,
    /// Claude is working and the user is not.
    Waiting,
    Away,
}

/// The user's own rules, which go before the lists above.
#[derive(Debug, Default, PartialEq)]
pub struct Rules {
    list: Vec<(State, Rule)>,
}

#[derive(Debug, PartialEq)]
enum Rule {
    /// Part of the name of an app or of a title.
    Word(String),
    /// Everything opened in VS Code from inside this folder.
    Folder(PathBuf),
}

impl Rule {
    fn fits(&self, app: &str, title: &str, host: &str, folders: &[PathBuf]) -> bool {
        match self {
            Rule::Word(word) => app.contains(word) || title.contains(word) || host.contains(word),
            // All of them: a name used both here and elsewhere decides nothing.
            Rule::Folder(root) => !folders.is_empty() && folders.iter().all(|f| f.starts_with(root)),
        }
    }
}

impl Rules {
    pub fn file() -> Option<PathBuf> {
        let own = std::env::var_os("SEC_TOOLS_CONFIG_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
        Some(own.or_else(|| Some(dirs::config_dir()?.join("sec-tools")))?.join("quiz-activity"))
    }

    /// The saved rules; none when there is no file.
    pub fn load() -> Result<Rules> {
        let Some(path) = Rules::file() else { return Ok(Rules::default()) };
        match fs::read_to_string(&path) {
            Ok(text) => Rules::parse(&text).with_context(|| format!("in {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Rules::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    fn parse(text: &str) -> Result<Rules> {
        let mut list = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (state, word) = match line.split_once(':') {
                Some(("work", word)) => (State::Working, word),
                Some(("free", word)) => (State::Free, word),
                _ => anyhow::bail!("expected `work: word` or `free: word`, found: {line}"),
            };
            let word = word.trim();
            anyhow::ensure!(!word.is_empty(), "no word after the colon: {line}");
            let rule = match (word.strip_prefix("~/"), dirs::home_dir()) {
                (Some(rest), Some(home)) => Rule::Folder(home.join(rest)),
                _ if word.starts_with('/') => Rule::Folder(PathBuf::from(word)),
                _ => Rule::Word(word.to_lowercase()),
            };
            list.push((state, rule));
        }
        Ok(Rules { list })
    }

    pub fn judge(&self, front: Option<&Front>, idle: Duration) -> State {
        if idle >= AWAY {
            return State::Away;
        }
        // Nothing open, or only the desktop.
        let Some(front) = front else { return State::Free };
        if front.claude && idle >= WAITING {
            return State::Waiting;
        }
        let (app, title) = (front.app.to_lowercase(), front.title.to_lowercase());
        let host = front.host.as_deref().unwrap_or_default();
        if let Some((state, _)) = self.list.iter().find(|(_, rule)| rule.fits(&app, &title, host, &front.folders)) {
            return *state;
        }
        let has = |list: &[&str]| list.iter().any(|name| app.contains(name));
        if has(BROWSERS) {
            // The domain when it is known: a YouTube video about GitHub is free time.
            let site = front.host.as_deref().unwrap_or(&title);
            return if WORK_SITES.iter().any(|w| site.contains(w)) { State::Working } else { State::Free };
        }
        if has(FREE_APPS) {
            return State::Free;
        }
        State::Working
    }
}

/// Remembers how long work has been over.
#[derive(Default)]
pub struct Hold {
    last_work: Option<Instant>,
}

impl Hold {
    pub fn see(&mut self, state: State, now: Instant) {
        match state {
            State::Working => self.last_work = Some(now),
            State::Waiting | State::Away => self.last_work = None,
            State::Free => {}
        }
    }

    pub fn working(&self, now: Instant) -> bool {
        self.last_work.is_some_and(|last| now.duration_since(last) < FREE_FOR)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn judge(rules: &str, app: &str, title: &str) -> State {
        let front = Front { app: app.into(), title: title.into(), ..Front::default() };
        Rules::parse(rules).unwrap().judge(Some(&front), Duration::ZERO)
    }

    fn browse(host: &str, title: &str) -> State {
        let front = Front { app: "Chromium".into(), title: title.into(), host: Some(host.into()), ..Front::default() };
        Rules::default().judge(Some(&front), Duration::ZERO)
    }

    #[test]
    fn free_time_is_told_from_work() {
        for title in [
            "(3) Lofi hip hop - YouTube - Chromium",
            "YouTube — Mozilla Firefox",
            "Some unknown site - Chromium",
            "New Tab - Google Chrome",
        ] {
            assert_eq!(judge("", "Chromium", title), State::Free, "{title}");
        }
        for (app, title) in [
            ("com.microsoft.VSCode", "youtube.rs - facebook - Visual Studio Code"),
            ("Gnome-terminal", "YouTube"),
            ("Chromium", "Pull request #12 - GitHub - Chromium"),
            ("Chromium", "Explore - dev-loki - Grafana - Chromium"),
            ("Chromium", "Fastboy CRM - Chromium"),
            ("SomethingNew", "unknown"),
        ] {
            assert_eq!(judge("", app, title), State::Working, "{app}: {title}");
        }
        assert_eq!(judge("", "vlc", "film.mkv"), State::Free);
        // The domain decides when the history knows it.
        assert_eq!(browse("feat-d2-2235.fastboy-portal.pages.dev", "Staff | Portal - Chromium"), State::Working);
        assert_eq!(browse("linear.app", "D2-2269 Merge users - Chromium"), State::Working);
        assert_eq!(browse("github.com", "FastboyMarketing/gift-card-backend - Chromium"), State::Working);
        assert_eq!(browse("www.youtube.com", "GitHub Actions in 10 minutes - YouTube - Chromium"), State::Free);
        assert_eq!(Rules::default().judge(None, Duration::ZERO), State::Free);
        assert_eq!(Rules::default().judge(None, AWAY), State::Away);
    }

    #[test]
    fn own_words_go_first_in_their_order() {
        let rules = "# mine\nwork: khoá học\nfree: Truyện\n\nfree: discord\n";
        assert_eq!(judge(rules, "Chromium", "Khoá học Rust - YouTube - Chromium"), State::Working);
        assert_eq!(judge(rules, "Chromium", "Đọc truyện tranh - Chromium"), State::Free);
        assert_eq!(judge(rules, "discord", "#general"), State::Free);
        let front = Front { app: "Chromium".into(), title: "Docs".into(), host: Some("docs.rs".into()), ..Front::default() };
        assert_eq!(Rules::parse("work: docs.rs").unwrap().judge(Some(&front), Duration::ZERO), State::Working);
        assert!(Rules::parse("fun: x").is_err() && Rules::parse("free:").is_err());
    }

    #[test]
    fn a_folder_rule_needs_every_folder_inside_it() {
        let rules = Rules::parse("free: /w/Learn\nwork: /w/Work").unwrap();
        let judge = |folders: &[&str]| {
            let folders = folders.iter().map(PathBuf::from).collect();
            rules.judge(Some(&Front { app: "Code".into(), folders, ..Front::default() }), Duration::ZERO)
        };
        assert_eq!(judge(&["/w/Learn/sec-tools"]), State::Free);
        assert_eq!(judge(&["/w/Work/portal"]), State::Working);
        assert_eq!(judge(&["/w/Learn/same", "/w/Work/same"]), State::Working);
        assert_eq!(judge(&["/w/Learning/x"]), State::Working);
        assert_eq!(judge(&[]), State::Working);
        let home = Rules::parse("free: ~/Learn").unwrap();
        assert_eq!(home.list, [(State::Free, Rule::Folder(dirs::home_dir().unwrap().join("Learn")))]);
    }

    #[test]
    fn waiting_for_claude_is_a_break_even_at_work() {
        let rules = Rules::parse("work: code").unwrap();
        let judge = |claude, idle| rules.judge(Some(&Front { app: "Code".into(), claude, ..Front::default() }), idle);
        assert_eq!(judge(true, WAITING), State::Waiting);
        assert_eq!(judge(true, WAITING / 2), State::Working, "still reading or typing");
        assert_eq!(judge(false, WAITING), State::Working);
        let (mut hold, now) = (Hold::default(), Instant::now());
        hold.see(State::Working, now);
        hold.see(State::Waiting, now);
        assert!(!hold.working(now));
    }

    #[test]
    fn a_short_look_away_from_work_is_still_work() {
        let (mut hold, start) = (Hold::default(), Instant::now());
        assert!(!hold.working(start));
        hold.see(State::Working, start);
        hold.see(State::Free, start + FREE_FOR / 2);
        assert!(hold.working(start + FREE_FOR / 2));
        assert!(!hold.working(start + FREE_FOR));
        // Away already means minutes without a key.
        hold.see(State::Working, start);
        hold.see(State::Away, start);
        assert!(!hold.working(start));
    }
}
