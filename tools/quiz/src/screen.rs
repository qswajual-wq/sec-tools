//! The question on the screen: one window over all monitors that holds the
//! keyboard and the mouse until the question is answered.

use crate::browser::Browser;
use crate::claude::{self, Verdict};
use crate::input::{self, Key, Keymap, Line, Typing};
use crate::password;
use crate::questions::Question;
use crate::text::{Canvas, Fonts};
use anyhow::{bail, Context, Result};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, GrabMode,
    GrabStatus, ImageFormat, ImageOrder, MapState, ModMask, StackMode, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME};

/// Wrong answers to one question before its answer is shown and another comes.
const TRIES: u32 = 3;
/// How long to try for the keyboard: an open menu may hold it for a moment.
const GRAB_WAIT: Duration = Duration::from_secs(3);
/// How often to look after the browser while it is open.
const BROWSER_LOOK: Duration = Duration::from_millis(100);
/// How long a browser has to show its first window.
const BROWSER_START: Duration = Duration::from_secs(30);
/// How long the window manager has to put the browser in front.
const BROWSER_FRONT: Duration = Duration::from_secs(3);

const BACK: u32 = 0x14171c;
const BOX: u32 = 0x262b33;
const TEXT: u32 = 0xf2f4f7;
const DIM: u32 = 0x98a2b3;
const GREEN: u32 = 0x6ce9a6;
const RED: u32 = 0xfda29b;
const AMBER: u32 = 0xfec84b;

#[derive(Debug, PartialEq)]
pub enum End {
    Answered,
    /// Opened with the login password.
    Password,
    /// Something urgent came up: opened with F12.
    Skipped,
    /// Claude could not check the answer: never a reason to stay locked.
    NotChecked(String),
    /// Another program holds the keyboard; nothing was shown.
    Busy,
    Stopped,
}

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

#[derive(Debug)]
enum Phase {
    Typing,
    Checking,
    Correct,
    /// Too many wrong answers: the answer is shown.
    Missed,
    NotChecked(String),
}

/// Fails when this display cannot show a question.
pub fn probe() -> Result<()> {
    Fonts::load()?;
    Screen::connect().map(drop)
}

/// Lock the screen until a question is answered. `next` gives the questions,
/// `typing` keeps what F2 chose for the next time.
pub fn ask(next: &mut dyn FnMut() -> Question, typing: &mut Typing, model: &str, stop: &AtomicBool) -> Result<End> {
    let mut fonts = Fonts::load()?;
    let mut screen = Screen::connect()?;
    if !screen.lock()? {
        return Ok(End::Busy);
    }
    let mut round = Round::new(next(), *typing, model);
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
                // While the browser is open only F3 comes here: back to the question.
                Event::KeyPress(press) if browsing => {
                    if screen.keymap.key(press.detail, press.state.into()) == Some(Key::F3) {
                        if !screen.take_back()? {
                            return Ok(End::Busy);
                        }
                        view = View::Question;
                        dirty = true;
                    }
                }
                Event::KeyPress(press) => {
                    if let Some(key) = screen.keymap.key(press.detail, press.state.into()) {
                        if let Some(end) = round.on_key(key, next) {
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
            screen.restack(browser.frames())?;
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
            if !screen.restack(browser.frames())? || !in_front {
                browser.bring()?;
            }
            Ok(View::Browser { since, seen: seen || in_front })
        }
    }
}

/// One stay on the question screen.
struct Round<'a> {
    question: Question,
    line: Line,
    /// The lengths of the lines of the answer, as last drawn.
    rows: RefCell<Vec<usize>>,
    tries: u32,
    phase: Phase,
    feedback: String,
    /// The password being typed, while F1 has its field open.
    password: Option<String>,
    password_note: String,
    verdict: Option<mpsc::Receiver<Result<Verdict>>>,
    /// Ends a check that is still running when the screen opens.
    cancel: Arc<AtomicBool>,
    model: &'a str,
    /// F3 was pressed: the browser is wanted.
    browse: bool,
    /// What became of the browser, when there is something to say.
    browser_note: String,
}

impl Drop for Round<'_> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl<'a> Round<'a> {
    fn new(question: Question, typing: Typing, model: &'a str) -> Round<'a> {
        Round {
            question,
            line: Line::new(typing),
            rows: RefCell::default(),
            tries: 0,
            phase: Phase::Typing,
            feedback: String::new(),
            password: None,
            password_note: String::new(),
            verdict: None,
            cancel: Arc::default(),
            model,
            browse: false,
            browser_note: String::new(),
        }
    }

    fn on_key(&mut self, key: Key, next: &mut dyn FnMut() -> Question) -> Option<End> {
        // Works at any moment, also while the password is typed or Claude checks.
        if key == Key::F12 {
            return Some(End::Skipped);
        }
        if let Some(typed) = &mut self.password {
            match key {
                Key::Char(c) => typed.push(c),
                Key::Backspace => drop(typed.pop()),
                Key::Clear => typed.clear(),
                Key::Escape | Key::F1 => self.password = None,
                Key::Enter => {
                    let typed = std::mem::take(typed);
                    self.password_note = match password::verify(&typed) {
                        Ok(true) => return Some(End::Password),
                        Ok(false) => "Wrong password.".to_string(),
                        Err(e) => format!("{e:#}"),
                    };
                }
                _ => {}
            }
            return None;
        }
        if key == Key::F3 {
            self.browse = true;
            return None;
        }
        if key == Key::F1 {
            self.password = Some(String::new());
            self.password_note.clear();
            return None;
        }
        match (&self.phase, key) {
            (Phase::Correct, Key::Enter) => return Some(End::Answered),
            (Phase::NotChecked(reason), Key::Enter) => return Some(End::NotChecked(reason.clone())),
            (Phase::Missed, Key::Enter) => {
                self.question = next();
                self.line.clear();
                self.feedback.clear();
                self.tries = 0;
                self.phase = Phase::Typing;
            }
            (Phase::Typing, Key::Enter) => self.check(),
            (Phase::Typing, Key::Char(c)) => self.line.push(c),
            (Phase::Typing, Key::Backspace) => self.line.backspace(),
            (Phase::Typing, Key::Clear) => self.line.clear(),
            (Phase::Typing, Key::Delete) => self.line.delete(),
            (Phase::Typing, Key::F2) => self.line.switch_typing(),
            (Phase::Typing, key) => self.line.go(key, &self.rows.borrow()),
            _ => {}
        }
        None
    }

    fn check(&mut self) {
        let answer = self.line.text().trim().to_string();
        if answer.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (question, model, cancel) = (self.question.clone(), self.model.to_string(), Arc::clone(&self.cancel));
        let attempt = self.tries + 1;
        thread::spawn(move || {
            // Nobody listens any more once the screen is open again.
            let _ = tx.send(claude::grade(&question, &answer, attempt, &model, &cancel));
        });
        self.verdict = Some(rx);
        self.phase = Phase::Checking;
    }

    /// Returns true when Claude's verdict has arrived.
    fn take_verdict(&mut self) -> bool {
        let verdict = match self.verdict.as_ref().map(mpsc::Receiver::try_recv) {
            None | Some(Err(mpsc::TryRecvError::Empty)) => return false,
            Some(Ok(verdict)) => verdict,
            Some(Err(mpsc::TryRecvError::Disconnected)) => Err(anyhow::anyhow!("the check ended without a result")),
        };
        self.verdict = None;
        self.phase = match verdict {
            Err(e) => Phase::NotChecked(format!("{e:#}")),
            Ok(verdict) => {
                self.feedback = verdict.feedback;
                self.tries += 1;
                match verdict.correct {
                    true => Phase::Correct,
                    false if self.tries >= TRIES => Phase::Missed,
                    false => Phase::Typing,
                }
            }
        };
        true
    }

    /// The text under the answer: color and content of each paragraph.
    fn notes(&self) -> Vec<(u32, String)> {
        let reference = || match self.question.answer.as_str() {
            "" => "The file gives no answer to this question.".to_string(),
            answer => format!("Answer: {answer}"),
        };
        let wrong = || (RED, format!("Not right yet. {}", self.feedback));
        match &self.phase {
            Phase::Typing if self.tries == 0 => vec![],
            Phase::Typing => vec![wrong(), (DIM, format!("Tries left: {}", TRIES - self.tries))],
            Phase::Checking => vec![(AMBER, "Claude is checking your answer...".into())],
            Phase::Correct => vec![(GREEN, format!("Correct. {}", self.feedback)), (TEXT, "Press Enter to go on working.".into())],
            Phase::Missed => vec![wrong(), (TEXT, reference()), (TEXT, "Press Enter for another question.".into())],
            Phase::NotChecked(reason) => vec![
                (AMBER, format!("Your answer could not be checked: {reason}")),
                (TEXT, reference()),
                (TEXT, "Press Enter to unlock.".into()),
            ],
        }
    }

    /// Draw on a canvas of the size of a monitor. Long questions get smaller
    /// letters, so that everything fits.
    fn draw(&self, fonts: &mut Fonts, width: usize, height: usize) -> Canvas {
        let mut size = (height as f32 / 38.0).clamp(18.0, 60.0);
        loop {
            let (canvas, used) = self.draw_sized(fonts, width, height, size);
            if used <= height as f32 || size <= 11.0 {
                return canvas;
            }
            size *= 0.85;
        }
    }

    fn draw_sized(&self, fonts: &mut Fonts, width: usize, height: usize, size: f32) -> (Canvas, f32) {
        let mut canvas = Canvas::new(width, height, BACK);
        let column = (width as f32 * 0.9).min((height as f32 / 38.0).clamp(18.0, 60.0) * 40.0);
        let (left, step) = ((width as f32 - column) / 2.0, size * 1.45);
        let mut y = height as f32 * 0.12;
        let para = |canvas: &mut Canvas, fonts: &mut Fonts, text: &str, y: &mut f32, size: f32, color: u32| {
            for line in fonts.wrap(text, size, column) {
                canvas.text(fonts, &line, left, *y, size, color);
                *y += size * 1.45;
            }
        };
        para(&mut canvas, fonts, "Answer the question to unlock the screen", &mut y, size * 0.8, DIM);
        y += step * 0.6;
        para(&mut canvas, fonts, &self.question.question, &mut y, size * 1.25, TEXT);
        y += step * 0.6;

        let pad = size * 0.7;
        let (label, text) = match &self.password {
            Some(typed) => ("Login password", "•".repeat(typed.chars().count())),
            None => ("Your answer", self.line.text()),
        };
        para(&mut canvas, fonts, label, &mut y, size * 0.8, DIM);
        let lines = fonts.wrap(&text, size, column - 2.0 * pad);
        let tall = lines.len() as f32 * step + pad;
        canvas.rect(left as usize, y as usize, column as usize, tall as usize, BOX);
        for (i, line) in lines.iter().enumerate() {
            canvas.text(fonts, line, left + pad, y + pad / 2.0 + size * 0.15 + i as f32 * step, size, TEXT);
        }
        if self.password.is_some() || matches!(self.phase, Phase::Typing) {
            let rows: Vec<usize> = lines.iter().map(|l| l.chars().count()).collect();
            let cursor = if self.password.is_some() { rows.iter().sum() } else { self.line.cursor() };
            let (row, column) = input::place(cursor, &rows);
            let before: String = lines[row].chars().take(column).collect();
            let end = left + pad + fonts.width(&before, size);
            let top = y + pad / 2.0 + row as f32 * step;
            canvas.rect(end as usize + 1, top as usize, (size / 10.0).max(2.0) as usize, (size * 1.2) as usize, AMBER);
            if self.password.is_none() {
                self.rows.replace(rows);
            }
        }
        y += tall + step * 0.4;

        let help = if self.password.is_some() {
            if !self.password_note.is_empty() {
                para(&mut canvas, fonts, &self.password_note, &mut y, size, RED);
            }
            "Enter: unlock    Esc: back to the question    F12: urgent, skip".to_string()
        } else {
            for (color, text) in self.notes() {
                para(&mut canvas, fonts, &text, &mut y, size, color);
                y += step * 0.2;
            }
            if !self.browser_note.is_empty() {
                para(&mut canvas, fonts, &self.browser_note, &mut y, size * 0.8, AMBER);
            }
            let typing = match self.phase {
                Phase::Typing => format!("Enter: send    F2: Vietnamese ({})    Ctrl-U: clear    ", self.line.typing().name()),
                _ => String::new(),
            };
            format!("{typing}F3: browser    F1: login password    F12: urgent, skip")
        };
        y += step * 0.6;
        para(&mut canvas, fonts, &help, &mut y, size * 0.8, DIM);
        (canvas, y)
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

    /// Let the keyboard and the mouse go to the browser. F3 still comes here.
    fn release(&mut self) -> Result<()> {
        self.conn.ungrab_keyboard(CURRENT_TIME)?;
        self.conn.ungrab_pointer(CURRENT_TIME)?;
        self.grabbed = false;
        let mode = GrabMode::ASYNC;
        for code in self.keymap.codes(input::F3) {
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
        for code in self.keymap.codes(input::F3) {
            self.conn.ungrab_key(code, self.root, ModMask::ANY)?;
        }
        self.raise()?;
        self.grab_wait()
    }

    /// Keep the browser over the question and everything else under it.
    /// Returns false when the browser is not over all other windows.
    fn restack(&self, frames: &[Window]) -> Result<bool> {
        let children = self.conn.query_tree(self.root)?.reply()?.children;
        let Some(top_browser) = children.iter().rposition(|w| frames.contains(w)) else { return Ok(false) };
        let Some(cover) = children.iter().position(|w| *w == self.window) else { return Ok(false) };
        // The highest window of another app; menus and tips do not count.
        let mut top_other = None;
        for (i, window) in children.iter().enumerate().rev() {
            if *window == self.window || frames.contains(window) {
                continue;
            }
            let Ok(look) = self.conn.get_window_attributes(*window)?.reply() else { continue };
            if look.map_state == MapState::VIEWABLE && !look.override_redirect {
                top_other = Some(i);
                break;
            }
        }
        let on_top = top_other.is_none_or(|other| other < top_browser);
        // Right over that window, which hides it; else right under the browser.
        let (place, mode, fits) = match top_other {
            Some(other) if on_top => (children[other], StackMode::ABOVE, cover == other + 1),
            _ => (children[top_browser], StackMode::BELOW, cover + 1 == top_browser),
        };
        if !fits {
            self.conn.configure_window(self.window, &ConfigureWindowAux::new().sibling(place).stack_mode(mode))?;
            self.conn.flush()?;
        }
        Ok(on_top)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn question(n: &str) -> Question {
        Question { question: format!("q{n}"), answer: format!("a{n}") }
    }

    /// Let Claude's verdict arrive without calling Claude.
    fn judge(round: &mut Round, verdict: Result<Verdict>) {
        let (tx, rx) = mpsc::channel();
        tx.send(verdict).unwrap();
        (round.verdict, round.phase) = (Some(rx), Phase::Checking);
        assert!(round.take_verdict());
    }

    fn said(correct: bool) -> Result<Verdict> {
        Ok(Verdict { correct, feedback: "hint".into() })
    }

    #[test]
    fn only_a_right_answer_opens_the_screen() {
        let mut next = || question("2");
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        // Nothing typed: nothing is sent, nothing opens.
        assert_eq!(round.on_key(Key::Enter, &mut next), None);
        assert!(matches!(round.phase, Phase::Typing));
        assert_eq!(round.on_key(Key::Escape, &mut next), None);

        judge(&mut round, said(false));
        assert!(matches!(round.phase, Phase::Typing));
        assert!(!round.notes().iter().any(|(_, t)| t.contains("a1")), "the answer is not given away");
        judge(&mut round, said(true));
        assert_eq!(round.on_key(Key::Enter, &mut next), Some(End::Answered));
    }

    #[test]
    fn three_wrong_answers_show_the_answer_and_bring_another_question() {
        let mut next = || question("2");
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        (0..TRIES).for_each(|_| judge(&mut round, said(false)));
        assert!(round.notes().iter().any(|(_, t)| t == "Answer: a1"));
        assert_eq!(round.on_key(Key::Enter, &mut next), None);
        assert_eq!((round.question.question.as_str(), round.tries), ("q2", 0));
        assert!(matches!(round.phase, Phase::Typing));
    }

    #[test]
    fn a_failed_check_never_keeps_the_screen_locked() {
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        judge(&mut round, Err(anyhow::anyhow!("no network")));
        assert_eq!(round.on_key(Key::Enter, &mut || question("2")), Some(End::NotChecked("no network".into())));
    }

    #[test]
    fn f12_opens_the_screen_at_any_moment() {
        let mut next = || question("2");
        for prepare in [|_: &mut Round| {}, |r: &mut Round| r.phase = Phase::Checking, |r: &mut Round| r.password = Some("x".into())] {
            let mut round = Round::new(question("1"), Typing::Vni, "opus");
            prepare(&mut round);
            assert_eq!(round.on_key(Key::F12, &mut next), Some(End::Skipped));
        }
    }

    #[test]
    fn f3_asks_for_the_browser_but_not_inside_the_password() {
        let mut next = || question("2");
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        round.phase = Phase::Checking;
        assert_eq!(round.on_key(Key::F3, &mut next), None);
        assert!(std::mem::take(&mut round.browse));
        round.on_key(Key::F1, &mut next);
        round.on_key(Key::F3, &mut next);
        assert!(!round.browse);
        assert_eq!(round.line.text(), "");
    }

    #[test]
    fn keys_do_not_leak_between_password_and_answer() {
        let mut next = || question("2");
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        for key in [Key::Char('x'), Key::F1, Key::Char('s'), Key::Char('e')] {
            assert_eq!(round.on_key(key, &mut next), None);
        }
        assert_eq!((round.password.as_deref(), round.line.text().as_str()), (Some("se"), "x"));
        round.on_key(Key::Escape, &mut next);
        round.on_key(Key::Char('y'), &mut next);
        assert_eq!((round.password.as_deref(), round.line.text().as_str()), (None, "xy"));
    }

    #[test]
    fn arrows_and_vietnamese_work_in_the_answer() {
        let mut next = || question("2");
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        // As drawn: one line.
        round.rows.replace(vec![0]);
        "vie65t".chars().for_each(|c| drop(round.on_key(Key::Char(c), &mut next)));
        assert_eq!(round.line.text(), "việt");
        for key in [Key::Home, Key::Right, Key::Delete, Key::Left, Key::Char('x'), Key::Up, Key::Char('y'), Key::Down, Key::Char('z')] {
            assert_eq!(round.on_key(key, &mut next), None);
        }
        assert_eq!(round.line.text(), "yxvệtz");
    }
}
