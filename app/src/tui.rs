//! k9s-style terminal UI: pick a tool, pick an action, fill in the form, run.

use crate::places::{self, Pane, Picker, Target};
use crate::registry::{self, Action, Kind, Run, Tool};
use crate::tone::{self, Tone};
use crate::update;
use anyhow::Result;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Padding, Paragraph, Row, Table, TableState, Wrap};
use ratatui::{DefaultTerminal, Frame};
use std::cell::Cell as StdCell;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const ORANGE: Color = Color::Indexed(214);
const BLUE: Color = Color::Indexed(39);
const AQUA: Color = Color::Cyan;
const DIM: Color = Color::DarkGray;

const LOGO: [&str; 4] = [
    r" ___ ___ ___   _____ ___   ___  _    ___ ",
    r"/ __| __/ __|_|_   _/ _ \ / _ \| |  / __|",
    r"\__ \ _| (_|___|| || (_) | (_) | |__\__ \",
    r"|___/___\___|   |_| \___/ \___/|____|___/",
];

/// Set this variable to any value to skip the login check at startup.
pub const NO_LOGIN_CHECK_ENV: &str = "SEC_TOOLS_NO_LOGIN_CHECK";

pub fn run() -> Result<()> {
    let mut app = App::new();
    // Before the UI takes over the terminal, so the login link stays visible.
    ensure_login(&mut app);
    let mut term = ratatui::init();
    // Pasted text then arrives in one piece, and a line break in it cannot
    // start the action. Terminals without this deliver a paste as key presses.
    let _ = ratatui::crossterm::execute!(io::stdout(), EnableBracketedPaste);
    let res = event_loop(&mut term, &mut app);
    let _ = ratatui::crossterm::execute!(io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    res?;
    // Update only after the terminal is back to normal, so progress is visible.
    match app.install_update {
        Some(version) => update::install_and_restart(&version),
        None => Ok(()),
    }
}

/// Start the browser login right away when there is no working token.
/// When the server cannot be reached the UI opens anyway: tools that work
/// offline stay usable, and a login could not succeed either.
fn ensure_login(app: &mut App) {
    if std::env::var_os(NO_LOGIN_CHECK_ENV).is_some() {
        return;
    }
    let why = match auth::session(Duration::from_secs(5)) {
        auth::Session::Valid { username } => {
            app.user = Some(username);
            return;
        }
        auth::Session::Unknown(_) => {
            app.user = auth::saved_username();
            return;
        }
        auth::Session::Missing => "You are not logged in.",
        auth::Session::Expired => "Your login has expired.",
    };
    println!("{why} Starting the login...");
    let opts = auth::LoginOpts {
        login_url: None,
        timeout: Duration::from_secs(300),
        open_browser: true,
        require_browser: false,
    };
    match auth::run_login(&opts, &mut io::stdout(), &mut io::stderr()) {
        Ok(()) => app.user = auth::saved_username(),
        Err(e) => app.show_login_failure(&format!("{e:#}")),
    }
}

fn event_loop(term: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let newer = update::spawn_check();
    while !app.quit {
        term.draw(|f| draw(f, app))?;
        // Wake up regularly so the update notice can appear without a keypress.
        if event::poll(Duration::from_millis(200))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => app.on_key(key),
                Event::Paste(text) => app.on_paste(&text),
                _ => {}
            }
        }
        app.pump_live();
        if let Ok(version) = newer.try_recv() {
            app.notify_update(version);
        }
    }
    Ok(())
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Screen {
    Tools,
    Actions,
    Form,
    Output,
    /// The folder picker: change the folder the app works in, or fill in a path field.
    Dir,
}

/// Most lines kept from an action that runs for days.
const MAX_LIVE_LINES: usize = 2000;

/// An action still running on its own thread.
struct Live {
    lines: Receiver<LiveMsg>,
    stop: Arc<AtomicBool>,
    /// The last line shown is progress: the next one takes its place.
    passing: bool,
}

enum LiveMsg {
    Line(String),
    /// A line of progress, which ended in `\r`.
    Progress(String),
    Done { ok: bool },
}

/// Turns what a live action writes into one message per line.
struct LineSender {
    tx: Sender<LiveMsg>,
    partial: Vec<u8>,
}

impl Write for LineSender {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.partial.extend_from_slice(buf);
        while let Some(end) = self.partial.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            let text = String::from_utf8_lossy(&line[..end]).into_owned();
            // The UI may have gone away; the action then just runs to its stop.
            let _ = self.tx.send(if line[end] == b'\r' { LiveMsg::Progress(text) } else { LiveMsg::Line(text) });
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct App {
    screen: Screen,
    tool: usize,
    action: usize,
    field: usize,
    values: Vec<String>,
    output: Vec<String>,
    ok: bool,
    scroll: usize,
    /// The action whose output is still coming in, if any.
    live: Option<Live>,
    /// Keep the newest output lines in view.
    follow: bool,
    /// Rows the output panel had when last drawn.
    view_rows: StdCell<usize>,
    /// Who is logged in, as far as known.
    user: Option<String>,
    /// Newer release found on the server, if any.
    update: Option<String>,
    update_popup: bool,
    /// Which button of the update popup is highlighted.
    update_yes: bool,
    /// Set when the user accepted the update: install this version on exit.
    install_update: Option<String>,
    /// The folder picker, while it is open.
    picker: Option<Picker>,
    /// The screen it was opened from, to go back to.
    dir_back: Screen,
    /// Where the saved folders are kept.
    saved_dirs: Option<std::path::PathBuf>,
    quit: bool,
}

impl App {
    fn new() -> Self {
        App {
            screen: Screen::Tools,
            tool: 0,
            action: 0,
            field: 0,
            values: Vec::new(),
            output: Vec::new(),
            ok: true,
            scroll: 0,
            live: None,
            follow: false,
            view_rows: StdCell::new(0),
            user: None,
            update: None,
            update_popup: false,
            update_yes: true,
            install_update: None,
            picker: None,
            dir_back: Screen::Tools,
            saved_dirs: places::file().ok(),
            quit: false,
        }
    }

    /// Open the folder picker; `from` is where to start (empty: the current folder).
    fn open_picker(&mut self, target: Target, from: &str) {
        self.picker = Some(Picker::new(self.saved_dirs.clone(), target, from));
        self.dir_back = self.screen;
        self.screen = Screen::Dir;
    }

    fn on_dir_key(&mut self, key: KeyEvent) {
        let Some(picker) = &mut self.picker else { return };
        match picker.on_key(key) {
            places::Done::Stay => {}
            places::Done::Back => {
                self.picker = None;
                self.screen = self.dir_back;
            }
            places::Done::Picked(path) => {
                // Only a form opens the picker for a field.
                if let Some(value) = self.values.get_mut(self.field) {
                    *value = path.display().to_string();
                }
                self.picker = None;
                self.screen = self.dir_back;
            }
            places::Done::Quit => self.quit = true,
        }
    }

    /// The field being edited takes a path.
    fn on_path_field(&self) -> bool {
        self.screen == Screen::Form && self.cur_action().fields[self.field].kind.is_path()
    }

    fn notify_update(&mut self, version: String) {
        self.update = Some(version);
        self.update_popup = true;
        self.update_yes = true;
    }

    fn on_update_key(&mut self, key: KeyEvent) {
        let answer = match key.code {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab | KeyCode::Char('h' | 'l') => {
                self.update_yes = !self.update_yes;
                return;
            }
            KeyCode::Char('y' | 'Y') => true,
            KeyCode::Char('n' | 'N') | KeyCode::Esc => false,
            KeyCode::Enter => self.update_yes,
            _ => return,
        };
        self.update_popup = false;
        if answer {
            self.install_update = self.update.clone();
            self.quit = true;
        }
    }

    fn cur_tool(&self) -> &'static Tool {
        &registry::tools()[self.tool]
    }

    fn cur_action(&self) -> &'static Action {
        &self.cur_tool().actions[self.action]
    }

    fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if self.update_popup {
            // The question is modal: keys answer it and never reach the screen below.
            self.on_update_key(key);
            return;
        }
        match self.screen {
            Screen::Tools => self.on_list_key(key, registry::tools().len()),
            Screen::Actions => self.on_list_key(key, self.cur_tool().actions.len()),
            Screen::Form => self.on_form_key(key),
            Screen::Output => self.on_output_key(key),
            Screen::Dir => self.on_dir_key(key),
        }
    }

    fn on_list_key(&mut self, key: KeyEvent, len: usize) {
        let on_tools = self.screen == Screen::Tools;
        let sel = if on_tools { &mut self.tool } else { &mut self.action };
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            // Ask again after an earlier "No".
            KeyCode::Char('u') if self.update.is_some() => self.update_popup = true,
            KeyCode::Char('d') => self.open_picker(Target::Cwd, ""),
            KeyCode::Down | KeyCode::Char('j') => *sel = (*sel + 1) % len,
            KeyCode::Up | KeyCode::Char('k') => *sel = (*sel + len - 1) % len,
            KeyCode::Home | KeyCode::Char('g') => *sel = 0,
            KeyCode::End | KeyCode::Char('G') => *sel = len - 1,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') if on_tools => {
                self.action = 0;
                self.screen = Screen::Actions;
            }
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                self.field = 0;
                self.values = self.cur_action().fields.iter().map(|f| f.start()).collect();
                if self.values.is_empty() {
                    // Nothing to fill in: run right away.
                    self.run_action();
                } else {
                    self.screen = Screen::Form;
                }
            }
            KeyCode::Esc | KeyCode::Left | KeyCode::Char('h') if !on_tools => self.screen = Screen::Tools,
            _ => {}
        }
    }

    fn run_action(&mut self) {
        self.stop_live();
        self.scroll = 0;
        self.follow = false;
        self.screen = Screen::Output;
        match self.cur_action().run {
            Run::Once(run) => {
                let res = run(&self.values);
                self.output = res.text.lines().map(str::to_string).collect();
                self.ok = res.ok;
            }
            Run::Live(run) => {
                let (tx, lines) = mpsc::channel();
                let stop = Arc::new(AtomicBool::new(false));
                let (values, flag) = (self.values.clone(), Arc::clone(&stop));
                thread::spawn(move || {
                    let mut out = LineSender { tx: tx.clone(), partial: Vec::new() };
                    let res = run(&values, &mut out, &flag);
                    if let Err(e) = &res {
                        let _ = tx.send(LiveMsg::Line(format!("Error: {e:#}")));
                    }
                    let _ = tx.send(LiveMsg::Done { ok: res.is_ok() });
                });
                self.output.clear();
                self.ok = true;
                self.follow = true;
                self.live = Some(Live { lines, stop, passing: false });
            }
        }
        if self.cur_tool().name == "auth" {
            // Login and logout change who is shown in the header.
            self.user = auth::saved_username();
        }
    }

    /// Take in what the running action has written since the last call.
    fn pump_live(&mut self) {
        let Some(live) = &mut self.live else { return };
        let mut finished = None;
        while let Ok(msg) = live.lines.try_recv() {
            let progress = matches!(msg, LiveMsg::Progress(_));
            match msg {
                LiveMsg::Line(line) | LiveMsg::Progress(line) if live.passing => {
                    live.passing = progress;
                    self.output.pop();
                    self.output.push(line);
                }
                LiveMsg::Line(line) | LiveMsg::Progress(line) => {
                    live.passing = progress;
                    self.output.push(line);
                }
                LiveMsg::Done { ok } => finished = Some(ok),
            }
        }
        if self.output.len() > MAX_LIVE_LINES {
            let extra = self.output.len() - MAX_LIVE_LINES;
            self.output.drain(..extra);
            self.scroll = self.scroll.saturating_sub(extra);
        }
        if let Some(ok) = finished {
            self.ok = ok;
            self.live = None;
        }
    }

    /// Ask the running action to end; it stops within a moment on its own thread.
    fn stop_live(&mut self) {
        if let Some(live) = self.live.take() {
            live.stop.store(true, Ordering::Relaxed);
        }
    }

    /// First output line shown: the tail while following, else where the user scrolled.
    fn first_line(&self) -> usize {
        if self.follow {
            self.output.len().saturating_sub(self.view_rows.get().max(1))
        } else {
            self.scroll
        }
    }

    /// Open on the failed result of `auth login`, so the reason is visible
    /// and Esc leads to the login form for another try.
    fn show_login_failure(&mut self, reason: &str) {
        let tools = registry::tools();
        let Some(tool) = tools.iter().position(|t| t.name == "auth") else { return };
        let Some(action) = tools[tool].actions.iter().position(|a| a.name == "login") else { return };
        (self.tool, self.action, self.field) = (tool, action, 0);
        self.values = self.cur_action().fields.iter().map(|f| f.start()).collect();
        self.output = vec![
            format!("Error: {reason}"),
            String::new(),
            "You are not logged in. Press Esc to open the login form and try again.".to_string(),
        ];
        self.ok = false;
        self.scroll = 0;
        self.screen = Screen::Output;
    }

    /// Pasted text goes into the field being edited; anything else ignores it.
    fn on_paste(&mut self, text: &str) {
        if self.update_popup {
            return;
        }
        if let (Screen::Dir, Some(picker)) = (self.screen, &mut self.picker) {
            // A pasted path opens that folder in the browser.
            picker.jump(text.trim());
            return;
        }
        if self.screen != Screen::Form {
            return;
        }
        let kind = self.cur_action().fields[self.field].kind;
        let value = &mut self.values[self.field];
        match kind {
            Kind::Toggle => return,
            // A hidden value cannot be edited in place: the paste is the new value.
            Kind::Secret => value.clear(),
            Kind::Text | Kind::Folder | Kind::FolderOrZip | Kind::Image => {}
        }
        value.extend(text.chars().filter(|c| !c.is_control()));
    }

    fn on_form_key(&mut self, key: KeyEvent) {
        let fields = self.cur_action().fields;
        let len = fields.len();
        let kind = fields[self.field].kind;
        let toggle = kind == Kind::Toggle;
        let secret = kind == Kind::Secret;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // Ctrl-O (or F2) on a path field: pick the path in the folder browser.
        if kind.is_path() && (key.code == KeyCode::F(2) || (ctrl && key.code == KeyCode::Char('o'))) {
            let from = self.values[self.field].clone();
            self.open_picker(Target::Field { files: kind.files() }, &from);
            return;
        }
        let value = &mut self.values[self.field];
        match key.code {
            KeyCode::Esc => self.screen = Screen::Actions,
            KeyCode::Down | KeyCode::Tab => self.field = (self.field + 1) % len,
            KeyCode::Up | KeyCode::BackTab => self.field = (self.field + len - 1) % len,
            KeyCode::Enter => self.run_action(),
            KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right if toggle => {
                *value = (value != "true").to_string();
            }
            // Other control keys type nothing.
            KeyCode::Char(c) if !toggle && !ctrl => value.push(c),
            // What is hidden cannot be corrected letter by letter.
            KeyCode::Backspace if secret => value.clear(),
            KeyCode::Backspace if !toggle => {
                value.pop();
            }
            _ => {}
        }
    }

    fn on_output_key(&mut self, key: KeyEvent) {
        let last = self.output.len().saturating_sub(1);
        // Scrolling starts from what is on screen and stops following the tail.
        let from = self.first_line();
        let scroll_to = |app: &mut App, line: usize| {
            app.scroll = line.min(last);
            app.follow = false;
        };
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc | KeyCode::Enter | KeyCode::Left | KeyCode::Char('h') => {
                self.stop_live();
                // An action without fields has no form to go back to.
                self.screen = if self.values.is_empty() { Screen::Actions } else { Screen::Form };
            }
            KeyCode::Down | KeyCode::Char('j') => scroll_to(self, from + 1),
            KeyCode::Up | KeyCode::Char('k') => scroll_to(self, from.saturating_sub(1)),
            KeyCode::PageDown | KeyCode::Char(' ') => scroll_to(self, from + 10),
            KeyCode::PageUp => scroll_to(self, from.saturating_sub(10)),
            KeyCode::Home | KeyCode::Char('g') => scroll_to(self, 0),
            // While the action runs, the end means "keep showing new lines".
            KeyCode::End | KeyCode::Char('G') if self.live.is_some() => self.follow = true,
            KeyCode::End | KeyCode::Char('G') => scroll_to(self, last),
            _ => {}
        }
    }

    fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match self.screen {
            Screen::Tools => &[("↑/↓ j/k", "Move"), ("enter", "Open tool"), ("d", "Change dir"), ("q", "Quit")],
            Screen::Actions => {
                &[("↑/↓ j/k", "Move"), ("enter", "Select"), ("d", "Change dir"), ("esc", "Back"), ("q", "Quit")]
            }
            Screen::Dir if self.picker_is(Target::Cwd, Pane::Saved) => &[
                ("↑/↓ j/k", "Move"),
                ("enter", "Go there"),
                ("d/del", "Remove saved"),
                ("tab", "Browse"),
                ("esc", "Back"),
            ],
            Screen::Dir if self.picker_is(Target::Cwd, Pane::Browse) => &[
                ("enter", "Open / go to ./"),
                ("space", "Go there"),
                ("s", "Save, stay here"),
                ("←/h bksp", "Parent folder"),
                ("tab/esc", "Saved / Back"),
            ],
            Screen::Dir if self.picker.as_ref().is_some_and(|p| p.pane == Pane::Saved) => &[
                ("↑/↓ j/k", "Move"),
                ("enter", "Use it"),
                ("d/del", "Remove saved"),
                ("tab", "Browse"),
                ("esc", "Back"),
            ],
            Screen::Dir => &[
                ("enter", "Open / use"),
                ("space", "Use this"),
                ("s", "Save, stay here"),
                ("←/h bksp", "Parent folder"),
                ("tab/esc", "Saved / Back"),
            ],
            Screen::Form if self.on_path_field() => &[
                ("↑/↓ tab", "Next field"),
                ("ctrl-o/f2", "Browse"),
                ("enter", "Run"),
                ("esc", "Back"),
                ("ctrl-c", "Quit"),
            ],
            Screen::Form => &[
                ("↑/↓ tab", "Next field"),
                ("space", "Toggle"),
                ("enter", "Run"),
                ("esc", "Back"),
                ("ctrl-c", "Quit"),
            ],
            Screen::Output if self.live.is_some() => {
                &[("↑/↓ j/k", "Scroll"), ("G", "Newest"), ("esc", "Stop, back"), ("q", "Quit")]
            }
            Screen::Output => &[("↑/↓ j/k", "Scroll"), ("pgup/pgdn", "Page"), ("esc", "Back"), ("q", "Quit")],
        }
    }

    fn picker_is(&self, target: Target, pane: Pane) -> bool {
        self.picker.as_ref().is_some_and(|p| p.target == target && p.pane == pane)
    }
}

fn draw(f: &mut Frame, app: &App) {
    let [header, body, crumbs] =
        Layout::vertical([Constraint::Length(5), Constraint::Min(3), Constraint::Length(1)]).areas(f.area());
    draw_header(f, app, header);
    match app.screen {
        Screen::Tools => draw_tools(f, app, body),
        Screen::Actions => draw_actions(f, app, body),
        Screen::Form => draw_form(f, app, body),
        Screen::Output => draw_output(f, app, body),
        Screen::Dir => {
            if let Some(picker) = &app.picker {
                draw_dir(f, picker, field_label(app), body);
            }
        }
    }
    draw_crumbs(f, app, crumbs);
    if app.update_popup {
        draw_update_popup(f, app);
    }
}

fn draw_update_popup(f: &mut Frame, app: &App) {
    let Some(latest) = &app.update else { return };
    let bold = Style::new().add_modifier(Modifier::BOLD);
    let button = |label: &'static str, selected: bool| {
        let style = if selected { bold.bg(ORANGE).fg(Color::Black) } else { Style::new().fg(DIM) };
        Span::styled(format!("  {label}  "), style)
    };
    let lines = vec![
        Line::raw(""),
        Line::raw("A newer version of sec-tools is available."),
        Line::raw(""),
        Line::from(vec![
            Span::styled("Installed  ", Style::new().fg(DIM)),
            Span::styled(update::CURRENT, bold.fg(Color::Red)),
            Span::styled("    Latest  ", Style::new().fg(DIM)),
            Span::styled(latest.clone(), bold.fg(Color::Green)),
        ]),
        Line::raw(""),
        Line::styled("Update now?", bold),
        Line::raw(""),
        Line::from(vec![button("Yes", app.update_yes), Span::raw("   "), button("No", !app.update_yes)]),
        Line::raw(""),
        Line::styled("<←/→> choose   <enter> confirm   <y>/<n>", Style::new().fg(BLUE)),
    ];
    let area = f.area();
    let width = 54.min(area.width.saturating_sub(4));
    let height = (lines.len() as u16 + 2).min(area.height);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    let block = panel("update available", None, ORANGE)
        .border_style(Style::new().fg(ORANGE))
        .padding(Padding::horizontal(1));
    f.render_widget(Clear, popup);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center).block(block), popup);
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let logo_w = if area.width >= 100 { LOGO[0].chars().count() as u16 + 1 } else { 0 };
    let [info, hints, logo] =
        Layout::horizontal([Constraint::Length(40), Constraint::Min(10), Constraint::Length(logo_w)]).areas(area);

    let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
    let cwd = tail(&cwd, info.width.saturating_sub(12) as usize);
    let kv = |k: &'static str, v: String| {
        Line::from(vec![
            Span::styled(format!(" {k:<9}"), Style::new().fg(ORANGE)),
            Span::styled(v, Style::new().add_modifier(Modifier::BOLD)),
        ])
    };
    f.render_widget(
        Paragraph::new(vec![
            kv("Version:", env!("CARGO_PKG_VERSION").to_string()),
            kv("User:", app.user.clone().unwrap_or_else(|| "not logged in".to_string())),
            kv("Tools:", registry::tools().len().to_string()),
            kv("Dir:", cwd),
            match &app.update {
                Some(v) => Line::styled(format!(" Update:  {v} available <u>"), Style::new().fg(Color::Green)),
                None => Line::raw(""),
            },
        ]),
        info,
    );

    let lines: Vec<Line> = app
        .hints()
        .iter()
        .map(|(k, d)| {
            Line::from(vec![
                Span::styled(format!("{:<12}", format!("<{k}>")), Style::new().fg(BLUE).add_modifier(Modifier::BOLD)),
                Span::styled(*d, Style::new().fg(DIM)),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), hints);

    if logo_w > 0 {
        let lines: Vec<Line> = LOGO.iter().map(|l| Line::styled(*l, Style::new().fg(ORANGE))).collect();
        f.render_widget(Paragraph::new(lines), logo);
    }
}

/// Keep the tail of a long path: it is the part that tells folders apart.
fn tail(text: &str, room: usize) -> String {
    let len = text.chars().count();
    if len <= room {
        return text.to_string();
    }
    format!("…{}", text.chars().skip(len + 1 - room.max(1)).collect::<String>())
}

/// Bordered panel with a centered k9s-like title: ` name[count] `.
fn panel(name: &str, count: Option<usize>, color: Color) -> Block<'static> {
    let mut title = vec![
        Span::raw(" "),
        Span::styled(name.to_string(), Style::new().fg(color).add_modifier(Modifier::BOLD)),
    ];
    if let Some(n) = count {
        title.push(Span::styled("[", Style::new().fg(AQUA)));
        title.push(Span::styled(n.to_string(), Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD)));
        title.push(Span::styled("]", Style::new().fg(AQUA)));
    }
    title.push(Span::raw(" "));
    Block::bordered()
        .border_style(Style::new().fg(BLUE))
        .title(Line::from(title))
        .title_alignment(Alignment::Center)
}

fn draw_table(f: &mut Frame, area: Rect, block: Block, head: &[&'static str], rows: Vec<Row>, widths: &[Constraint], sel: usize) {
    draw_table_in(f, area, block, head, rows, widths, sel, true);
}

/// A table; the selected row is shown dimmed when the table does not have the keyboard.
#[allow(clippy::too_many_arguments)]
fn draw_table_in(
    f: &mut Frame,
    area: Rect,
    block: Block,
    head: &[&'static str],
    rows: Vec<Row>,
    widths: &[Constraint],
    sel: usize,
    active: bool,
) {
    let header = Row::new(head.iter().map(|h| Cell::from(*h)))
        .style(Style::new().add_modifier(Modifier::BOLD));
    let highlight = if active {
        Style::new().bg(AQUA).fg(Color::Black).add_modifier(Modifier::BOLD)
    } else {
        Style::new().bg(DIM).fg(Color::Black)
    };
    let table = Table::new(rows, widths.iter().copied())
        .header(header)
        .block(block)
        .style(Style::new().fg(AQUA))
        .row_highlight_style(highlight);
    let mut state = TableState::default().with_selected(Some(sel));
    f.render_stateful_widget(table, area, &mut state);
}

/// The label of the field the picker fills in, if it is filling one in.
fn field_label(app: &App) -> Option<&'static str> {
    match app.picker.as_ref()?.target {
        Target::Cwd => None,
        Target::Field { .. } => app.cur_action().fields.get(app.field).map(|f| f.label),
    }
}

/// Saved folders on the left, the folder browser on the right, a note below.
/// `field`: the label of the form field being filled in, if any.
fn draw_dir(f: &mut Frame, p: &Picker, field: Option<&str>, area: Rect) {
    let [panes, note] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
    let [left, right] = Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(panes);
    let framed = |block: Block<'static>, active: bool| {
        if active {
            block.border_style(Style::new().fg(ORANGE))
        } else {
            block
        }
    };

    let saved_on = p.pane == Pane::Saved;
    let block = framed(panel("saved", Some(p.saved.len()), AQUA), saved_on);
    if p.saved.is_empty() {
        let text = Paragraph::new(vec![
            Line::raw(""),
            Line::styled(" No saved folders yet.", Style::new().fg(DIM)),
            Line::styled(" Press s on folders on the right to keep them here.", Style::new().fg(DIM)),
        ]);
        f.render_widget(text.wrap(Wrap { trim: false }).block(block), left);
    } else {
        let cwd = std::env::current_dir().ok();
        let room = left.width.saturating_sub(6) as usize;
        let rows = p
            .saved
            .iter()
            .map(|dir| {
                let mark = if cwd.as_ref() == Some(dir) { "*" } else { " " };
                if dir.is_dir() {
                    Row::new([mark.to_string(), tail(&dir.display().to_string(), room)])
                } else {
                    let text = tail(&format!("{} (gone)", dir.display()), room);
                    Row::new([mark.to_string(), text]).style(Style::new().fg(DIM))
                }
            })
            .collect();
        draw_table_in(f, left, block, &["", "FOLDER"], rows, &[Constraint::Length(1), Constraint::Min(5)], p.saved_sel, saved_on);
    }

    let title = match &p.at {
        Some(at) => tail(&at.display().to_string(), right.width.saturating_sub(12) as usize),
        None => "drives".to_string(),
    };
    let entries = p.rows.iter().filter(|r| matches!(r, places::Row::Dir { .. } | places::Row::File { .. })).count();
    let block = framed(panel(&title, Some(entries), AQUA), !saved_on);
    let here = if field.is_some() { "use this folder" } else { "pick this folder" };
    let rows = p
        .rows
        .iter()
        .map(|r| match r {
            places::Row::Here => Row::new(["./", here]).style(Style::new().fg(Color::Green)),
            places::Row::Up => Row::new(["../", ""]),
            places::Row::Dir { name, .. } => Row::new([format!("{name}/"), String::new()]),
            places::Row::File { name, .. } => Row::new([name.clone(), String::new()]).style(Style::new().fg(Color::White)),
        })
        .collect();
    let hidden = if p.hidden { "HIDDEN SHOWN <.>" } else { "<.> hidden" };
    draw_table_in(f, right, block, &["NAME", hidden], rows, &[Constraint::Min(10), Constraint::Length(18)], p.row, !saved_on);

    let help = match (field, saved_on) {
        (None, true) => " Folders picked before, newest first. Enter works there; d removes it from this list only.".to_string(),
        (None, false) => {
            " Enter opens a folder; Space (or Enter on ./) goes there; s saves it to the list and stays. Paste a path to jump."
                .to_string()
        }
        (Some(label), true) => format!(" {label}: Enter puts the saved folder in the field; d removes it from this list only."),
        (Some(label), false) => {
            let what = match p.files() {
                [] => "Enter opens a folder",
                ["zip"] => "Enter opens a folder or picks a zip",
                _ => "Enter opens a folder or picks an image",
            };
            format!(" {label}: {what}; Space (or Enter on ./) puts the folder in the field; s saves it. Paste a path to jump.")
        }
    };
    let line = match &p.note {
        Some(n) => Line::styled(format!(" {}", n.text), Style::new().fg(if n.error { Color::Red } else { Color::Green })),
        None => Line::styled(help, Style::new().fg(DIM)),
    };
    f.render_widget(Paragraph::new(line), note);
}

fn draw_tools(f: &mut Frame, app: &App, area: Rect) {
    let tools = registry::tools();
    let rows = tools
        .iter()
        .map(|t| {
            let actions: Vec<&str> = t.actions.iter().map(|a| a.name).collect();
            Row::new([t.name.to_string(), actions.join(", "), t.desc.to_string()])
        })
        .collect();
    draw_table(
        f,
        area,
        panel("tools", Some(tools.len()), AQUA),
        &["NAME", "ACTIONS", "DESCRIPTION"],
        rows,
        &[Constraint::Length(10), Constraint::Length(33), Constraint::Min(10)],
        app.tool,
    );
}

fn draw_actions(f: &mut Frame, app: &App, area: Rect) {
    let tool = app.cur_tool();
    let rows = tool.actions.iter().map(|a| Row::new([a.name, a.desc])).collect();
    draw_table(
        f,
        area,
        panel(tool.name, Some(tool.actions.len()), AQUA),
        &["ACTION", "DESCRIPTION"],
        rows,
        &[Constraint::Length(16), Constraint::Min(10)],
        app.action,
    );
}

fn draw_form(f: &mut Frame, app: &App, area: Rect) {
    let action = app.cur_action();
    let mut lines = vec![Line::raw("")];
    for (i, field) in action.fields.iter().enumerate() {
        let selected = i == app.field;
        let label_style = if selected {
            Style::new().fg(ORANGE).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(AQUA)
        };
        let mut spans = vec![
            Span::styled(if selected { " > " } else { "   " }, label_style),
            Span::styled(format!("{:<15}", field.label), label_style),
        ];
        match field.kind {
            Kind::Toggle => {
                let on = app.values[i] == "true";
                spans.push(Span::raw(if on { "[x] on" } else { "[ ] off" }));
            }
            Kind::Text | Kind::Secret | Kind::Folder | Kind::FolderOrZip | Kind::Image => {
                let value = &app.values[i];
                spans.push(Span::raw(match field.kind {
                    // Never on screen: only how much was entered.
                    Kind::Secret if !value.is_empty() => {
                        format!("{} ({} characters)", "•".repeat(value.chars().count().min(16)), value.chars().count())
                    }
                    _ => value.clone(),
                }));
                if selected {
                    spans.push(Span::styled(" ", Style::new().bg(Color::White)));
                }
                if selected && field.kind.is_path() {
                    spans.push(Span::styled("   <ctrl-o> browse", Style::new().fg(BLUE)));
                }
            }
        }
        lines.push(Line::from(spans));
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(format!("   {}", action.fields[app.field].help), Style::new().fg(DIM)));
    let title = format!("{} {}", app.cur_tool().name, action.name);
    f.render_widget(Paragraph::new(lines).block(panel(&title, None, AQUA)), area);
}

/// An output line in the color of what it tells.
fn output_line(text: &str) -> Line<'static> {
    let style = match tone::of(text) {
        Tone::Plain => Style::new(),
        Tone::Step => Style::new().fg(AQUA),
        Tone::Success => Style::new().fg(Color::Green),
        Tone::Warning => Style::new().fg(Color::Yellow),
        Tone::Error => Style::new().fg(Color::Red),
    };
    Line::styled(format!(" {text}"), style)
}

fn draw_output(f: &mut Frame, app: &App, area: Rect) {
    let (name, color) = match (&app.live, app.ok) {
        (Some(_), _) => ("running", ORANGE),
        (None, true) => ("output", Color::Green),
        (None, false) => ("failed", Color::Red),
    };
    app.view_rows.set(area.height.saturating_sub(2) as usize);
    let lines: Vec<Line> = app.output.iter().skip(app.first_line()).map(|l| output_line(l)).collect();
    // Wrap so long paths stay readable in a narrow terminal.
    let text = Paragraph::new(lines).wrap(Wrap { trim: false });
    f.render_widget(text.block(panel(name, Some(app.output.len()), color)), area);
}

fn draw_crumbs(f: &mut Frame, app: &App, area: Rect) {
    let mut names = vec!["tools"];
    // The dir screen sits on top of the screen it was opened from.
    let under = if app.screen == Screen::Dir { app.dir_back } else { app.screen };
    if under != Screen::Tools {
        names.push(app.cur_tool().name);
    }
    if matches!(under, Screen::Form | Screen::Output) {
        names.push(app.cur_action().name);
    }
    if under == Screen::Output {
        names.push("output");
    }
    if app.screen == Screen::Dir {
        names.push(field_label(app).unwrap_or("dir"));
    }
    let last = names.len() - 1;
    let mut spans = Vec::new();
    for (i, n) in names.iter().enumerate() {
        let bg = if i == last { ORANGE } else { AQUA };
        spans.push(Span::styled(format!(" <{n}> "), Style::new().bg(bg).fg(Color::Black)));
        spans.push(Span::raw(" "));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    /// Keep the tests away from what is saved on this machine (login, cookie).
    fn own_config_dir() -> std::path::PathBuf {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let dir = std::env::temp_dir().join(format!("sec-tools-tui-{}", std::process::id()));
        ONCE.call_once(|| std::env::set_var("SEC_TOOLS_CONFIG_DIR", &dir));
        dir
    }

    fn press(app: &mut App, code: KeyCode) {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn screen_text(app: &App) -> String {
        let mut term = Terminal::new(TestBackend::new(110, 20)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        let mut s = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                s.push_str(buf[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn lists_tools_on_start() {
        let app = App::new();
        let text = screen_text(&app);
        assert!(text.contains("tools[3]"), "{text}");
        assert!(text.contains("manga") && text.contains("count, pack, compare, dupes"), "{text}");
        assert!(text.contains("quiz") && text.contains("start, check, activity"), "{text}");
        assert!(text.contains("auth"));
        assert!(!text.contains("ichigo") && !text.contains("zipsort"), "{text}");
    }

    #[test]
    fn walks_from_tool_to_output_and_back() {
        own_config_dir();
        let mut app = App::new();
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Actions);
        press(&mut app, KeyCode::Char('j')); // count -> pack
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Form);
        assert_eq!(app.cur_action().name, "pack");
        assert_eq!(app.cur_action().fields[0].label, "Refresh token", "the cookie comes first");
        assert_eq!(app.values[5], "false", "pack writes files unless dry run is switched on");
        assert_eq!(app.values[7], "65", "an hour and five minutes between two batches");

        // No upload here, whatever another test has saved meanwhile.
        app.values[0].clear();
        // Replace the input path with one that does not exist.
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Backspace);
        for c in "/no/such/dir".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        assert_eq!(app.values[1], "/no/such/dir");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Output);
        wait_done(&mut app);
        assert!(!app.ok);
        let text = screen_text(&app);
        assert!(text.contains("Error: not found: /no/such/dir"));

        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen, Screen::Tools);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.quit);
    }

    #[test]
    fn a_failed_startup_login_is_shown_and_esc_opens_the_login_form() {
        let mut app = App::new();
        app.show_login_failure("timed out waiting for the login");
        let text = screen_text(&app);
        assert!(text.contains("failed"));
        assert!(text.contains("Error: timed out waiting for the login"));
        assert!(text.contains("not logged in"));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen, Screen::Form);
        assert_eq!((app.cur_tool().name, app.cur_action().name), ("auth", "login"));
    }

    #[test]
    fn header_shows_the_logged_in_user() {
        let mut app = App::new();
        app.user = Some("quang".to_string());
        assert!(screen_text(&app).contains("User:    quang"));
    }

    /// Pump the live action until it has ended.
    fn wait_done(app: &mut App) {
        for _ in 0..200 {
            app.pump_live();
            if app.live.is_none() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("the action never ended: {:?}", app.output);
    }

    /// Open the form of `manga pack`.
    fn pack_form() -> App {
        own_config_dir();
        let mut app = App::new();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!((app.cur_action().name, app.screen), ("pack", Screen::Form));
        app
    }

    #[test]
    fn pack_copies_and_says_so_when_no_cookie_was_given() {
        let root = std::env::temp_dir().join(format!("sec-tools-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("in/a")).unwrap();
        std::fs::write(root.join("in/a/1.png"), b"x").unwrap();

        let mut app = pack_form();
        app.values[0].clear();
        app.values[1] = root.join("in").display().to_string();
        app.values[2] = root.join("out").display().to_string();
        press(&mut app, KeyCode::Enter);
        wait_done(&mut app);
        assert!(app.ok, "{:?}", app.output);
        assert!(root.join("out/batch_001/a.zip").exists());
        assert!(app.output.iter().any(|l| l.contains("No refresh token given: nothing uploaded.")), "{:?}", app.output);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn output_lines_are_colored() {
        let color = |text| output_line(text).style.fg;
        assert_eq!(color("FAILED: x"), Some(Color::Red));
        assert_eq!(color("Warning: x"), Some(Color::Yellow));
        assert_eq!(color("Step 1: x"), Some(AQUA));
        assert_eq!(color("Finished."), Some(Color::Green));
        assert_eq!(color("a.zip"), None);
    }

    #[test]
    fn progress_stays_on_one_line() {
        let mut app = pack_form();
        app.output.clear();
        let (tx, lines) = std::sync::mpsc::channel();
        app.live = Some(Live { lines, stop: Arc::new(AtomicBool::new(false)), passing: false });
        let mut out = LineSender { tx, partial: Vec::new() };
        write!(out, "a.zip\n10%\r20%\r").unwrap();
        app.pump_live();
        assert_eq!(app.output, ["a.zip", "20%"]);
        write!(out, "100%\ntranslating\rdone\nb.zip\n").unwrap();
        app.pump_live();
        assert_eq!(app.output, ["a.zip", "100%", "done", "b.zip"]);
    }

    #[test]
    fn a_bad_cookie_is_refused_before_anything_is_copied() {
        let root = std::env::temp_dir().join(format!("sec-tools-badcookie-{}", std::process::id()));
        let mut app = pack_form();
        app.values[0] = "not-a-cookie".to_string();
        app.values[2] = root.join("out").display().to_string();
        press(&mut app, KeyCode::Enter);
        wait_done(&mut app);
        assert!(!app.ok);
        assert!(app.output.iter().any(|l| l.contains("does not look like the refresh_token_cookie")), "{:?}", app.output);
        assert!(!root.exists(), "nothing was created");
    }

    #[test]
    fn a_wait_that_is_not_a_number_is_refused() {
        let mut app = pack_form();
        app.values[0] = "eyJhbGci.eyJzdWIi.c2lnbmF0dXJl".to_string();
        app.values[7] = "an hour".to_string();
        press(&mut app, KeyCode::Enter);
        wait_done(&mut app);
        assert!(!app.ok);
        assert!(app.output.iter().any(|l| l.contains("Wait must be a whole number of minutes")), "{:?}", app.output);
    }

    #[test]
    fn the_cookie_is_pasted_in_one_piece_and_never_shown() {
        let mut app = pack_form();
        assert_eq!((app.field, app.cur_action().fields[0].label), (0, "Refresh token"));
        app.values[0] = "an-old-one".to_string();
        app.on_paste("eyJhbGci.eyJzdWIi.c2lnbmF0dXJl\n");
        assert_eq!(app.values[0], "eyJhbGci.eyJzdWIi.c2lnbmF0dXJl", "a paste replaces what was there, without its line break");
        assert_eq!(app.screen, Screen::Form, "a paste never starts the action");
        let text = screen_text(&app);
        assert!(text.contains("Refresh token"));
        assert!(text.contains("(30 characters)"), "{text}");
        assert!(!text.contains("eyJ"), "the value itself stays off the screen");

        press(&mut app, KeyCode::Backspace);
        assert_eq!(app.values[0], "", "one Backspace clears what cannot be seen");

        // In a plain field a paste adds to the text; on a toggle or outside a form it does nothing.
        press(&mut app, KeyCode::Down);
        app.on_paste("/zips");
        assert_eq!(app.values[1], "./zips");
        for _ in 0..4 {
            press(&mut app, KeyCode::Down);
        }
        app.on_paste("true");
        assert_eq!(app.values[5], "false");
        press(&mut app, KeyCode::Esc);
        app.on_paste("x");
        assert_eq!(app.screen, Screen::Actions);
    }

    #[test]
    fn a_saved_cookie_is_filled_in_until_it_is_forgotten() {
        let dir = own_config_dir();
        // Claims: {"type":"access","exp":4102444800}, far in the future.
        let cookie = "eyJhbGciOiJIUzI1NiJ9.eyJ0eXBlIjoiYWNjZXNzIiwiZXhwIjo0MTAyNDQ0ODAwfQ.c2ln";
        ichigo::UploadOpts::new(cookie, "vi", Duration::ZERO).unwrap().save().unwrap();
        assert!(dir.join("ichigo-cookie").exists());

        let app = pack_form();
        assert_eq!(app.values[0], cookie, "filled in from the last run");
        let text = screen_text(&app);
        assert!(text.contains(&format!("({} characters)", cookie.len())) && !text.contains("eyJ"), "{text}");

        // Once it is forgotten, the form is empty again.
        ichigo::forget_cookie().unwrap();
        assert_eq!(pack_form().values[0], "");
    }

    #[test]
    fn leaving_the_output_stops_a_running_action() {
        let mut app = pack_form();
        let (tx, lines) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        app.live = Some(Live { lines, stop: Arc::clone(&stop), passing: false });
        app.screen = Screen::Output;
        tx.send(LiveMsg::Line("working".to_string())).unwrap();
        app.pump_live();
        let text = screen_text(&app);
        assert!(text.contains("running") && text.contains("working"), "{text}");

        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen, Screen::Form);
        assert!(app.live.is_none() && stop.load(Ordering::Relaxed));
    }

    fn app_with_update() -> App {
        let mut app = App::new();
        app.notify_update("9.9.9".to_string());
        app
    }

    #[test]
    fn update_popup_asks_yes_or_no() {
        assert!(!screen_text(&App::new()).contains("update available"));
        let text = screen_text(&app_with_update());
        assert!(text.contains("update available"));
        assert!(text.contains("9.9.9"));
        assert!(text.contains("Yes") && text.contains("No"));
    }

    #[test]
    fn answering_no_closes_the_popup_and_keeps_a_reminder() {
        for keys in [vec![KeyCode::Char('n')], vec![KeyCode::Esc], vec![KeyCode::Right, KeyCode::Enter]] {
            let mut app = app_with_update();
            for key in keys {
                press(&mut app, key);
            }
            assert!(!app.update_popup && !app.quit);
            assert_eq!(app.install_update, None);
            assert_eq!(app.screen, Screen::Tools, "keys must not reach the list under the popup");
            assert!(screen_text(&app).contains("Update:  9.9.9 available"));
        }
    }

    #[test]
    fn answering_yes_quits_to_install_that_version() {
        for key in [KeyCode::Enter, KeyCode::Char('y')] {
            let mut app = app_with_update();
            press(&mut app, key);
            assert!(app.quit);
            assert_eq!(app.install_update.as_deref(), Some("9.9.9"));
        }
    }

    #[test]
    fn other_keys_do_not_answer_and_u_reopens_the_popup() {
        let mut app = app_with_update();
        press(&mut app, KeyCode::Char('j'));
        assert!(app.update_popup, "a stray key must not dismiss the question");
        press(&mut app, KeyCode::Char('n'));
        press(&mut app, KeyCode::Char('u'));
        assert!(app.update_popup);
    }

    #[test]
    fn typing_q_in_a_form_does_not_quit() {
        let mut app = App::new();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.quit);
        assert_eq!(app.values[0], ".q");
    }

    #[test]
    fn an_action_without_fields_runs_at_once_and_goes_back_to_the_list() {
        own_config_dir();
        let mut app = App::new();
        press(&mut app, KeyCode::Down); // manga -> quiz
        press(&mut app, KeyCode::Down); // quiz -> auth
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::End); // logout: no fields, and no saved token here
        assert_eq!(app.cur_action().name, "logout");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Output);
        assert!(screen_text(&app).contains("Not logged in."));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen, Screen::Actions);
    }

    #[test]
    fn d_picks_a_folder_to_work_in_keeps_it_and_can_forget_it() {
        let saved_file = own_config_dir().join("saved-dirs");
        let _ = std::fs::remove_file(&saved_file);
        let root = std::env::temp_dir().join(format!("sec-tools-dirpick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["alpha", "beta", ".hidden"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let before = std::env::current_dir().unwrap();

        let mut app = App::new();
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.screen, Screen::Dir);
        assert_eq!(app.picker.as_ref().unwrap().pane, Pane::Browse, "nothing saved yet");
        app.on_paste(&format!("{}\n", root.display()));
        let text = screen_text(&app);
        assert!(text.contains("alpha/") && text.contains("beta/") && !text.contains(".hidden/"), "{text}");
        press(&mut app, KeyCode::Char('.'));
        assert!(screen_text(&app).contains(".hidden/"));
        press(&mut app, KeyCode::Char('.'));

        // ./, ../, alpha: open alpha, then pick it with Enter on ./
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.picker.as_ref().unwrap().at.as_deref(), Some(root.join("alpha").as_path()));
        press(&mut app, KeyCode::Enter);
        let now = std::env::current_dir().unwrap();
        std::env::set_current_dir(&before).unwrap();
        assert_eq!(now.canonicalize().unwrap(), root.join("alpha").canonicalize().unwrap());
        assert_eq!(app.screen, Screen::Tools);
        assert_eq!(places::load_from(&saved_file), [root.join("alpha")]);

        // Next time it is offered first; d removes it from the list only.
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(app.picker.as_ref().unwrap().pane, Pane::Saved);
        assert!(screen_text(&app).contains("saved[1]"));
        press(&mut app, KeyCode::Char('d'));
        assert!(places::load_from(&saved_file).is_empty());
        assert!(root.join("alpha").is_dir(), "the folder itself stays");
        assert!(screen_text(&app).contains("Removed"));
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.screen, Screen::Tools);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ctrl_o_on_a_path_field_picks_a_zip_or_a_folder_into_it() {
        let root = std::env::temp_dir().join(format!("sec-tools-fieldpick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("out")).unwrap();
        std::fs::write(root.join("a.zip"), b"").unwrap();
        let mut app = pack_form();
        // Its own saved list, apart from the dir picker test.
        app.saved_dirs = Some(root.join("conf/saved-dirs"));
        let ctrl_o = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);

        // The cookie field takes no path: Ctrl-O does nothing there, and types nothing.
        app.values[0].clear();
        app.on_key(ctrl_o);
        assert_eq!((app.screen, app.values[0].as_str()), (Screen::Form, ""));

        // Input takes a zip or a folder.
        press(&mut app, KeyCode::Down);
        assert!(screen_text(&app).contains("<ctrl-o> browse"));
        app.on_key(ctrl_o);
        assert_eq!(app.screen, Screen::Dir);
        assert_eq!(app.picker.as_ref().unwrap().target, Target::Field { files: &["zip"] });
        app.on_paste(&root.display().to_string());
        let text = screen_text(&app);
        assert!(text.contains("<Input>") && text.contains("a.zip") && text.contains("out/"), "{text}");
        press(&mut app, KeyCode::End); // rows: ./ ../ out/ a.zip
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Form);
        assert_eq!(app.values[1], root.join("a.zip").display().to_string());

        // Output takes a folder: it opens where the field points, F2 works too.
        press(&mut app, KeyCode::Down);
        app.values[2] = root.join("out").display().to_string();
        press(&mut app, KeyCode::F(2));
        let picker = app.picker.as_ref().unwrap();
        assert_eq!(picker.target, Target::Field { files: &[] });
        assert_eq!(picker.at.as_deref(), Some(root.join("out").as_path()));
        press(&mut app, KeyCode::Left); // up to root, out/ highlighted
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.screen, Screen::Form);
        assert_eq!(app.values[2], root.join("out").display().to_string());
        assert_eq!(places::load_from(&root.join("conf/saved-dirs")), [root.join("out")]);

        // Esc leaves the field as it was.
        app.on_key(ctrl_o);
        press(&mut app, KeyCode::Esc);
        assert_eq!((app.screen, app.values[2].clone()), (Screen::Form, root.join("out").display().to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn compare_picks_images_and_names_a_missing_one() {
        let root = std::env::temp_dir().join(format!("sec-tools-compare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for file in ["a.PNG", "b.zip"] {
            std::fs::write(root.join(file), b"").unwrap();
        }
        let mut app = App::new();
        app.saved_dirs = None;
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!((app.cur_action().name, app.screen), ("compare", Screen::Form));
        app.values[0] = root.display().to_string();
        press(&mut app, KeyCode::F(2));
        let text = screen_text(&app);
        assert!(text.contains("a.PNG") && !text.contains("b.zip"), "{text}");
        press(&mut app, KeyCode::End);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.values[0], root.join("a.PNG").display().to_string());

        // Quotes, as "Copy as path" on Windows puts them, are no part of the path.
        app.values[0] = format!("\"{}\"", root.join("none.png").display());
        app.values[1] = app.values[0].clone();
        press(&mut app, KeyCode::Enter);
        wait_done(&mut app);
        assert!(app.output.iter().any(|l| l.contains("Error: cannot read") && !l.contains('"')), "{:?}", app.output);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn space_toggles_dry_run() {
        let mut app = pack_form();
        for _ in 0..5 {
            press(&mut app, KeyCode::Down);
        }
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.values[5], "true");
    }
}
