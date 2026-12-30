//! The question on the screen: one window over all monitors that holds the
//! keyboard and the mouse until the question is answered.

use crate::browser::Browser;
use crate::input::{self, Key, Keymap, Typing};
use crate::round::{End, Round, Source, BACK};
use crate::text::Fonts;
use anyhow::{bail, Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, GrabMode,
    GrabStatus, ImageFormat, ImageOrder, ModMask, StackMode, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME};

/// How long to try for the keyboard: an open menu may hold it for a moment.
const GRAB_WAIT: Duration = Duration::from_secs(3);
/// How often to look after the browser while it is open.
const BROWSER_LOOK: Duration = Duration::from_millis(100);
/// How long a browser has to show its first window.
const BROWSER_START: Duration = Duration::from_secs(30);
/// How long the window manager has to put the browser in front.
const BROWSER_FRONT: Duration = Duration::from_secs(3);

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

/// Fails when this display cannot show a question.
pub fn probe() -> Result<()> {
    Fonts::load()?;
    Screen::connect().map(drop)
}

/// Lock the screen until a question is answered. `source` gives the questions,
/// `typing` keeps what F2 chose for the next time.
pub fn ask(source: &mut dyn Source, typing: &mut Typing, model: &str, stop: &AtomicBool) -> Result<End> {
    let mut fonts = Fonts::load()?;
    let mut screen = Screen::connect()?;
    if !screen.lock()? {
        return Ok(End::Busy);
    }
    let mut round = Round::new(source.next(), *typing, model);
    // Closed when it is dropped, at the end of the question.
    let mut browser: Option<Browser> = None;
    let mut view = View::Question;
    let mut looked = Instant::now();
    let mut dirty = true;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(End::Stopped);
        }
        let browsing = matches!(view, View::Browser { .. });
        while let Some(event) = screen.conn.poll_for_event()? {
            match event {
                // While the browser is open only F3, back to the question, and
                // F12 come here: the way out never depends on the browser.
                Event::KeyPress(press) if browsing => match screen.keymap.key(press.detail, press.state.into()) {
                    Some(Key::F3) => {
                        if !screen.take_back()? {
                            return Ok(End::Busy);
                        }
                        view = View::Question;
                        dirty = true;
                    }
                    Some(Key::F12) => return Ok(End::Skipped),
                    _ => {}
                },
                Event::KeyPress(press) => {
                    if let Some(key) = screen.keymap.key(press.detail, press.state.into()) {
                        if let Some(end) = round.on_key(key, &mut || source.next()) {
                            return Ok(end);
                        }
                        *typing = round.line.typing();
                        dirty = true;
                    }
                }
                Event::Expose(_) => dirty = true,
                // Something came up over the question.
                Event::VisibilityNotify(_) if !browsing => screen.raise()?,
                Event::ConfigureNotify(change) if change.window == screen.root => {
                    screen.resize(change.width, change.height)?;
                    if !browsing {
                        screen.raise()?;
                    }
                    dirty = true;
                }
                Event::MappingNotify(_) => screen.keymap = keymap(&screen.conn)?,
                _ => {}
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
                view = look_after(b, view, &mut screen, &mut round)?;
                if std::mem::discriminant(&view) != before {
                    if view == View::Question && !screen.grabbed {
                        return Ok(End::Busy);
                    }
                    dirty = true;
                }
            }
        }
        dirty |= round.take_verdict();
        if let Some(outcome) = round.outcome.take() {
            round.progress_note = source.record(&round.question, outcome);
        }
        if dirty {
            screen.show(&round, &mut fonts)?;
            dirty = false;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

/// One look at the open browser: what the user sees next.
fn look_after(browser: &mut Browser, view: View, screen: &mut Screen, round: &mut Round) -> Result<View> {
    browser.look()?;
    match view {
        View::Question => Ok(View::Question),
        View::Opening if browser.has_windows() => {
            round.browser_note.clear();
            screen.release()?;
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
                screen.take_back()?;
                return Ok(View::Question);
            }
            let in_front = browser.in_front()?;
            if !in_front && (seen || since.elapsed() >= BROWSER_FRONT) {
                screen.take_back()?;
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

struct Screen {
    conn: RustConnection,
    root: Window,
    size: (u16, u16),
    window: Window,
    gc: u32,
    keymap: Keymap,
    swap: bool,
    /// Keyboard and mouse are held.
    grabbed: bool,
}

impl Screen {
    fn connect() -> Result<Screen> {
        let (conn, number) = x11rb::connect(None).context("cannot reach the X display (quiz needs a desktop on X11)")?;
        let setup = conn.setup();
        let root = &setup.roots[number];
        let pixels = setup.pixmap_formats.iter().find(|f| f.depth == root.root_depth);
        if root.root_depth != 24 || pixels.is_none_or(|f| f.bits_per_pixel != 32) {
            bail!("this display does not use 24-bit colors");
        }
        let (id, size) = (root.root, (root.width_in_pixels, root.height_in_pixels));
        let swap = setup.image_byte_order == ImageOrder::MSB_FIRST;
        let keymap = keymap(&conn)?;
        let (window, gc) = (conn.generate_id()?, conn.generate_id()?);
        Ok(Screen { conn, root: id, size, window, gc, keymap, swap, grabbed: false })
    }

    /// Take keyboard and mouse, then cover the screen. Returns false, with
    /// nothing changed, when another program holds them.
    fn lock(&mut self) -> Result<bool> {
        if !self.grab_wait()? {
            return Ok(false);
        }
        let look = CreateWindowAux::new()
            // The window manager has no say: it cannot move, cover or close it.
            .override_redirect(1)
            .background_pixel(BACK)
            .event_mask(EventMask::EXPOSURE | EventMask::VISIBILITY_CHANGE);
        let (width, height) = self.size;
        self.conn
            .create_window(COPY_DEPTH_FROM_PARENT, self.window, self.root, 0, 0, width, height, 0, WindowClass::INPUT_OUTPUT, COPY_FROM_PARENT, &look)?
            .check()?;
        self.conn.create_gc(self.gc, self.window, &CreateGCAux::new())?.check()?;
        // Told when a monitor is plugged in or out.
        let watch = ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY);
        self.conn.change_window_attributes(self.root, &watch)?.check()?;
        self.conn.map_window(self.window)?;
        self.raise()?;
        Ok(true)
    }

    /// Take keyboard and mouse; false when another program keeps them.
    fn grab_wait(&mut self) -> Result<bool> {
        let end = Instant::now() + GRAB_WAIT;
        while !self.grab()? {
            self.conn.ungrab_keyboard(CURRENT_TIME)?;
            self.conn.ungrab_pointer(CURRENT_TIME)?;
            self.conn.flush()?;
            if Instant::now() >= end {
                return Ok(false);
            }
            thread::sleep(Duration::from_millis(100));
        }
        self.grabbed = true;
        Ok(true)
    }

    /// Hide the question and let the keyboard and the mouse go to the
    /// browser. F3 and F12 still come here.
    ///
    /// Hidden, not kept under the browser: GNOME shows a window that covers
    /// the whole screen without its compositor, and then nothing over it is
    /// drawn. The question stayed on the screen while the keys went to the
    /// browser behind it.
    fn release(&mut self) -> Result<()> {
        self.conn.ungrab_keyboard(CURRENT_TIME)?;
        self.conn.ungrab_pointer(CURRENT_TIME)?;
        self.grabbed = false;
        self.conn.unmap_window(self.window)?;
        let mode = GrabMode::ASYNC;
        for code in self.browser_keys() {
            // Another program may have F3 for itself: then switching to any
            // other window, or closing the browser, brings the question back.
            let _ = self.conn.grab_key(false, self.root, ModMask::ANY, code, mode, mode)?.check();
        }
        self.conn.flush()?;
        Ok(())
    }

    /// The question again over everything, with keyboard and mouse. False
    /// when another program keeps them.
    fn take_back(&mut self) -> Result<bool> {
        for code in self.browser_keys() {
            self.conn.ungrab_key(code, self.root, ModMask::ANY)?;
        }
        self.conn.map_window(self.window)?;
        self.raise()?;
        self.grab_wait()
    }

    /// The keys that work while the browser is in front.
    fn browser_keys(&self) -> Vec<u8> {
        let mut codes = self.keymap.codes(input::F3);
        codes.extend(self.keymap.codes(input::F12));
        codes
    }

    fn grab(&self) -> Result<bool> {
        let mode = GrabMode::ASYNC;
        let keys = self.conn.grab_keyboard(false, self.root, CURRENT_TIME, mode, mode)?.reply()?;
        let mouse = self
            .conn
            .grab_pointer(false, self.root, EventMask::NO_EVENT, mode, mode, x11rb::NONE, x11rb::NONE, CURRENT_TIME)?
            .reply()?;
        Ok(keys.status == GrabStatus::SUCCESS && mouse.status == GrabStatus::SUCCESS)
    }

    fn raise(&self) -> Result<()> {
        self.conn.configure_window(self.window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        self.conn.flush()?;
        Ok(())
    }

    fn resize(&mut self, width: u16, height: u16) -> Result<()> {
        self.size = (width, height);
        let size = ConfigureWindowAux::new().x(0).y(0).width(u32::from(width)).height(u32::from(height));
        self.conn.configure_window(self.window, &size)?;
        self.conn.clear_area(false, self.window, 0, 0, 0, 0)?;
        self.conn.flush()?;
        Ok(())
    }

    /// Where the question goes: the main monitor. The others stay dark.
    fn monitor(&self) -> (i16, i16, u16, u16) {
        let monitors = self.conn.randr_get_monitors(self.root, true).ok().and_then(|c| c.reply().ok());
        monitors
            .and_then(|m| m.monitors.iter().find(|m| m.primary).or(m.monitors.first()).map(|m| (m.x, m.y, m.width, m.height)))
            .filter(|(_, _, width, height)| *width > 0 && *height > 0)
            .unwrap_or((0, 0, self.size.0, self.size.1))
    }

    fn show(&self, round: &Round, fonts: &mut Fonts) -> Result<()> {
        let (x, y, width, height) = self.monitor();
        let canvas = round.draw(fonts, usize::from(width), usize::from(height));
        let row = canvas.width * 4;
        // One request holds only so many bytes.
        let rows = ((self.conn.maximum_request_bytes() - 64) / row).clamp(1, canvas.height);
        for (i, part) in canvas.pixels.chunks(rows * canvas.width).enumerate() {
            let bytes: Vec<u8> = part.iter().flat_map(|p| if self.swap { p.to_be_bytes() } else { p.to_le_bytes() }).collect();
            let (top, tall) = (y + (i * rows) as i16, (part.len() / canvas.width) as u16);
            self.conn.put_image(ImageFormat::Z_PIXMAP, self.window, self.gc, width, tall, x, top, 0, 24, &bytes)?;
        }
        self.conn.flush()?;
        Ok(())
    }
}

pub(crate) fn keymap(conn: &RustConnection) -> Result<Keymap> {
    let (first, last) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let map = conn.get_keyboard_mapping(first, last - first + 1)?.reply()?;
    Ok(Keymap { first, per_key: usize::from(map.keysyms_per_keycode), syms: map.keysyms })
}
