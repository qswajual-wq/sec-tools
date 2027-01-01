//! A folder browser, and the folders picked before, kept in
//! `<config dir>/sec-tools/saved-dirs` (one per line, newest first) so they
//! can be picked again quickly. It changes the folder the app works in (Dir,
//! top left), or fills in a form field that takes a path.

use anyhow::{Context, Result};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Overrides the directory the file lives in (shared with `auth` and `ichigo`).
const CONFIG_DIR_ENV: &str = "SEC_TOOLS_CONFIG_DIR";

/// Most folders kept; the one used longest ago goes first.
pub const MAX_SAVED: usize = 50;

/// Where the saved folders are kept.
pub fn file() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = match var(CONFIG_DIR_ENV) {
        Some(dir) => dir,
        None => {
            let base = if cfg!(windows) {
                var("APPDATA")
            } else {
                var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
            };
            base.context("cannot find a config directory (HOME is not set)")?.join("sec-tools")
        }
    };
    Ok(dir.join("saved-dirs"))
}

/// The saved folders, newest first. A missing or unreadable file is an empty list.
pub fn load_from(path: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut list = Vec::new();
    for line in text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.trim().is_empty()) {
        remember_last(&mut list, PathBuf::from(line));
    }
    list
}

fn remember_last(list: &mut Vec<PathBuf>, dir: PathBuf) {
    if list.len() < MAX_SAVED && !list.contains(&dir) {
        list.push(dir);
    }
}

/// Write the list so that a reader sees the old file or the new one, never a
/// half-written one. A path that cannot be written as one line of text is left out.
pub fn save_to(path: &Path, list: &[PathBuf]) -> Result<()> {
    let mut text = String::new();
    for dir in list.iter().filter_map(|d| d.to_str()).filter(|d| !d.contains(['\n', '\r'])) {
        text.push_str(dir);
        text.push('\n');
    }
    let parent = path.parent().context("bad saved-dirs path")?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = fs::File::create(&temp)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written.with_context(|| format!("cannot write {}", path.display()))
}

/// Put `dir` first, without a second copy, and keep at most `MAX_SAVED`.
pub fn remember(list: &mut Vec<PathBuf>, dir: &Path) {
    list.retain(|d| d != dir);
    list.insert(0, dir.to_path_buf());
    list.truncate(MAX_SAVED);
}

/// One line of the folder browser.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// The folder being browsed itself: Enter picks it.
    Here,
    /// The folder above (or the list of drives, on Windows).
    Up,
    /// A folder inside, or a drive.
    Dir { name: String, path: PathBuf },
    /// A file inside, of a type that can be picked.
    File { name: String, path: PathBuf },
}

/// Drive roots that exist, for going above `C:\`. Empty outside Windows.
fn drives() -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    (b'A'..=b'Z').map(|l| PathBuf::from(format!("{}:\\", l as char))).filter(|p| p.is_dir()).collect()
}

/// The rows for `at` (`None`: the list of drives): its folders, then its
/// files with an extension of `files`, each sorted by name. Names starting with a dot
/// only when `hidden` is set.
pub fn rows_for(at: Option<&Path>, hidden: bool, files: &[&str]) -> io::Result<Vec<Row>> {
    let Some(at) = at else {
        return Ok(drives().into_iter().map(|path| Row::Dir { name: path.display().to_string(), path }).collect());
    };
    let (mut dirs, mut picks) = (Vec::new(), Vec::new());
    for entry in fs::read_dir(at)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        // Follows links, so a link to a folder is a folder.
        if path.is_dir() {
            dirs.push((name, path));
        } else if path.is_file() && has_extension(&path, files) {
            picks.push((name, path));
        }
    }
    for list in [&mut dirs, &mut picks] {
        list.sort_by_cached_key(|(name, _)| (name.to_lowercase(), name.clone()));
    }
    let mut rows = vec![Row::Here];
    if parent(at).is_some() {
        rows.push(Row::Up);
    }
    rows.extend(dirs.into_iter().map(|(name, path)| Row::Dir { name, path }));
    rows.extend(picks.into_iter().map(|(name, path)| Row::File { name, path }));
    Ok(rows)
}

fn has_extension(path: &Path, wanted: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| wanted.iter().any(|w| e.eq_ignore_ascii_case(w)))
}

/// `raw` as an absolute path without `.` parts, `~` meaning the home folder.
fn absolute(raw: &str) -> Option<PathBuf> {
    let path = crate::registry::path(raw, "").ok()?;
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir().map(|cwd| cwd.join(&path)).unwrap_or(path)
    };
    Some(path.components().filter(|c| *c != std::path::Component::CurDir).collect())
}

/// Where "up" leads: `Some(None)` is the list of drives, `None` is nowhere.
fn parent(at: &Path) -> Option<Option<PathBuf>> {
    match at.parent() {
        Some(p) => Some(Some(p.to_path_buf())),
        None if cfg!(windows) => Some(None),
        None => None,
    }
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Pane {
    Saved,
    Browse,
}

pub struct Note {
    pub text: String,
    pub error: bool,
}

/// What a pick is for.
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Target {
    /// Change the folder the app works in.
    Cwd,
    /// Fill in a form field; files with an extension of `files` can be picked too.
    Field { files: &'static [&'static str] },
}

/// What the screen should do after a key.
#[derive(PartialEq, Debug)]
pub enum Done {
    Stay,
    /// The folder was changed, or the user left.
    Back,
    /// The path picked for a form field.
    Picked(PathBuf),
    Quit,
}

/// State of the folder picker screen.
pub struct Picker {
    pub target: Target,
    pub pane: Pane,
    pub saved: Vec<PathBuf>,
    pub saved_sel: usize,
    /// Folder being browsed; `None` is the list of drives (Windows).
    pub at: Option<PathBuf>,
    pub rows: Vec<Row>,
    pub row: usize,
    pub hidden: bool,
    /// Result of the last key, shown under the lists.
    pub note: Option<Note>,
    /// Where the saved list is kept; `None` when no config directory is known.
    file: Option<PathBuf>,
}

impl Picker {
    /// Browse from `from` (what the field holds; empty: the current folder),
    /// with the saved folders from `file`.
    pub fn new(file: Option<PathBuf>, target: Target, from: &str) -> Self {
        let saved = file.as_deref().map(load_from).unwrap_or_default();
        // A typed path opens where it is, with a typed file highlighted.
        let typed = absolute(from);
        let (start, select) = match typed {
            Some(p) if p.is_dir() => (Some(p), None),
            Some(p) if p.is_file() => (p.parent().map(Path::to_path_buf), Some(p)),
            Some(p) => (p.parent().filter(|d| d.is_dir()).map(Path::to_path_buf), None),
            None => (None, None),
        };
        let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let start = start.or_else(|| std::env::current_dir().ok()).or_else(home);
        // A field with something typed in starts in the browser, at that path.
        let browse_first = saved.is_empty() || (target != Target::Cwd && !from.trim().is_empty());
        let mut picker = Picker {
            target,
            pane: if browse_first { Pane::Browse } else { Pane::Saved },
            saved,
            saved_sel: 0,
            at: None,
            rows: Vec::new(),
            row: 0,
            hidden: false,
            note: None,
            file,
        };
        if !start.is_some_and(|dir| picker.open(Some(dir))) {
            // The current folder is gone or unreadable: start from the top.
            let top = if cfg!(windows) { None } else { Some(PathBuf::from("/")) };
            picker.open(top);
        }
        if let Some(i) = select.and_then(|p| picker.rows.iter().position(|r| matches!(r, Row::File { path, .. } if *path == p))) {
            picker.row = i;
        }
        picker
    }

    /// The extensions of the files that are listed too.
    pub fn files(&self) -> &'static [&'static str] {
        match self.target {
            Target::Field { files } => files,
            Target::Cwd => &[],
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Done {
        self.note = None;
        match key.code {
            KeyCode::Esc => Done::Back,
            KeyCode::Char('q') => Done::Quit,
            KeyCode::Tab | KeyCode::BackTab => {
                self.pane = if self.pane == Pane::Saved { Pane::Browse } else { Pane::Saved };
                Done::Stay
            }
            _ if self.pane == Pane::Saved => self.on_saved_key(key),
            _ => self.on_browse_key(key),
        }
    }

    fn on_saved_key(&mut self, key: KeyEvent) -> Done {
        let len = self.saved.len();
        if len == 0 {
            return Done::Stay;
        }
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.saved_sel = (self.saved_sel + 1) % len,
            KeyCode::Up | KeyCode::Char('k') => self.saved_sel = (self.saved_sel + len - 1) % len,
            KeyCode::Home | KeyCode::Char('g') => self.saved_sel = 0,
            KeyCode::End | KeyCode::Char('G') => self.saved_sel = len - 1,
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                let dir = self.saved[self.saved_sel].clone();
                if !dir.is_dir() {
                    self.fail(format!("{} no longer exists. Press d to remove it from the list.", dir.display()));
                    return Done::Stay;
                }
                return self.choose(&dir);
            }
            KeyCode::Char('d' | 'x') | KeyCode::Delete | KeyCode::Backspace => self.remove_selected(),
            _ => {}
        }
        Done::Stay
    }

    fn remove_selected(&mut self) {
        let dir = self.saved.remove(self.saved_sel);
        self.saved_sel = self.saved_sel.min(self.saved.len().saturating_sub(1));
        match self.store() {
            Ok(()) => {
                self.note = Some(Note {
                    text: format!("Removed {} from the saved folders (the folder itself is untouched).", dir.display()),
                    error: false,
                })
            }
            Err(e) => self.fail(format!("{e:#}")),
        }
        if self.saved.is_empty() {
            self.pane = Pane::Browse;
        }
    }

    fn on_browse_key(&mut self, key: KeyEvent) -> Done {
        let len = self.rows.len().max(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.row = (self.row + 1) % len,
            KeyCode::Up | KeyCode::Char('k') => self.row = (self.row + len - 1) % len,
            KeyCode::Home | KeyCode::Char('g') => self.row = 0,
            KeyCode::End | KeyCode::Char('G') => self.row = len - 1,
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Backspace => self.go_up(),
            KeyCode::Char('.') => {
                self.hidden = !self.hidden;
                // Keep the highlight on the same row when it is still listed.
                let keep = self.rows.get(self.row).cloned();
                self.open(self.at.clone());
                if let Some(i) = keep.and_then(|r| self.rows.iter().position(|x| *x == r)) {
                    self.row = i;
                }
            }
            KeyCode::Enter => match self.rows.get(self.row).cloned() {
                Some(Row::Here) => return self.choose_here(),
                Some(Row::Up) => self.go_up(),
                Some(Row::Dir { path, .. }) => {
                    self.open(Some(path));
                }
                Some(Row::File { path, .. }) => return Done::Picked(path),
                None => {}
            },
            KeyCode::Right | KeyCode::Char('l') => {
                if let Some(Row::Dir { path, .. }) = self.rows.get(self.row).cloned() {
                    self.open(Some(path));
                }
            }
            // Pick the highlighted folder without opening it.
            KeyCode::Char(' ') => match self.rows.get(self.row) {
                Some(Row::File { path, .. }) => return Done::Picked(path.clone()),
                _ => {
                    if let Some(dir) = self.highlighted() {
                        return self.choose(&dir);
                    }
                }
            },
            // Save it for later and stay: several folders can be saved in a row.
            KeyCode::Char('s') => self.save_highlighted(),
            _ => {}
        }
        Done::Stay
    }

    /// The folder the highlighted row stands for (none for a file).
    fn highlighted(&self) -> Option<PathBuf> {
        match self.rows.get(self.row)? {
            Row::Here => self.at.clone(),
            Row::Up => self.at.as_deref().and_then(parent).flatten(),
            Row::Dir { path, .. } => Some(path.clone()),
            Row::File { .. } => None,
        }
    }

    /// Put the highlighted folder at the top of the saved list, without going there.
    fn save_highlighted(&mut self) {
        let Some(dir) = self.highlighted() else {
            if matches!(self.rows.get(self.row), Some(Row::File { .. })) {
                self.fail("Only folders are saved. Enter picks this file.".to_string());
            }
            return;
        };
        remember(&mut self.saved, &dir);
        self.saved_sel = 0;
        match self.store() {
            Ok(()) => {
                self.note = Some(Note {
                    text: format!("Saved {} ({} saved). Tab shows the list.", dir.display(), self.saved.len()),
                    error: false,
                })
            }
            Err(e) => self.fail(format!("{e:#}")),
        }
    }

    fn choose_here(&mut self) -> Done {
        match self.at.clone() {
            Some(dir) => self.choose(&dir),
            None => Done::Stay,
        }
    }

    /// Browse the folder typed or pasted, `~` meaning the home folder.
    pub fn jump(&mut self, text: &str) {
        let Some(dir) = absolute(text) else { return };
        self.pane = Pane::Browse;
        if !dir.is_dir() {
            self.fail(format!("Not a folder: {}", dir.display()));
            return;
        }
        self.open(Some(dir));
    }

    fn go_up(&mut self) {
        let Some(from) = self.at.clone() else { return };
        let Some(up) = parent(&from) else { return };
        if self.open(up) {
            // Land on the folder we came from.
            let back = self.rows.iter().position(|r| matches!(r, Row::Dir { path, .. } if *path == from));
            self.row = back.unwrap_or(0);
        }
    }

    /// Show the folders inside `at`. On failure nothing changes and the reason is shown.
    fn open(&mut self, at: Option<PathBuf>) -> bool {
        match rows_for(at.as_deref(), self.hidden, self.files()) {
            Ok(rows) => {
                self.rows = rows;
                self.row = 0;
                self.at = at;
                true
            }
            Err(e) => {
                let name = at.as_deref().map(|p| p.display().to_string()).unwrap_or_else(|| "drives".to_string());
                self.fail(format!("Cannot open {name}: {e}"));
                false
            }
        }
    }

    /// Use `dir`, and keep it at the top of the saved list. For the app, that
    /// means working in it from now on; for a field, it becomes the value.
    fn choose(&mut self, dir: &Path) -> Done {
        if let Target::Field { .. } = self.target {
            remember(&mut self.saved, dir);
            // The pick matters more than keeping it for next time.
            let _ = self.store();
            return Done::Picked(dir.to_path_buf());
        }
        if let Err(e) = std::env::set_current_dir(dir) {
            self.fail(format!("Cannot change to {}: {e}", dir.display()));
            return Done::Stay;
        }
        remember(&mut self.saved, dir);
        self.saved_sel = 0;
        match self.store() {
            Ok(()) => Done::Back,
            Err(e) => {
                self.fail(format!("Now in {}, but it could not be saved for next time: {e:#}", dir.display()));
                Done::Stay
            }
        }
    }

    fn store(&self) -> Result<()> {
        match &self.file {
            Some(file) => save_to(file, &self.saved),
            None => anyhow::bail!("cannot find a config directory to keep the saved folders in"),
        }
    }

    fn fail(&mut self, text: String) {
        self.note = Some(Note { text, error: true });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sec-tools-places-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn remember_puts_the_folder_first_once_and_keeps_a_few() {
        let mut list = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        remember(&mut list, Path::new("/b"));
        assert_eq!(list, [PathBuf::from("/b"), PathBuf::from("/a")]);
        let extra = MAX_SAVED + 10;
        for i in 0..extra {
            remember(&mut list, &PathBuf::from(format!("/n{i}")));
        }
        assert_eq!(list.len(), MAX_SAVED);
        assert_eq!(list[0], PathBuf::from(format!("/n{}", extra - 1)));
    }

    #[test]
    fn the_saved_list_survives_a_round_trip() {
        let dir = temp("file");
        let file = dir.join("conf/saved-dirs");
        assert!(load_from(&file).is_empty(), "no file yet: nothing saved");
        let list = vec![PathBuf::from("/x y/z"), PathBuf::from("bad\nname"), PathBuf::from("C:\\Users\\a b")];
        save_to(&file, &list).unwrap();
        assert_eq!(load_from(&file), [PathBuf::from("/x y/z"), PathBuf::from("C:\\Users\\a b")]);
        fs::write(&file, "/a\r\n\n/b\n/a\n").unwrap();
        assert_eq!(load_from(&file), [PathBuf::from("/a"), PathBuf::from("/b")], "blank lines and copies are dropped");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rows_list_folders_only_sorted_and_hide_dot_folders() {
        let dir = temp("rows");
        for d in ["beta", "Alpha", ".git"] {
            fs::create_dir(dir.join(d)).unwrap();
        }
        fs::write(dir.join("file.zip"), b"").unwrap();
        let names = |hidden| {
            rows_for(Some(&dir), hidden, &[])
                .unwrap()
                .into_iter()
                .map(|r| match r {
                    Row::Here => ".".to_string(),
                    Row::Up => "..".to_string(),
                    Row::Dir { name, .. } | Row::File { name, .. } => name,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), [".", "..", "Alpha", "beta"]);
        assert_eq!(names(true), [".", "..", ".git", "Alpha", "beta"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn s_saves_several_folders_without_going_there() {
        let dir = temp("save");
        for d in ["a", "b"] {
            fs::create_dir(dir.join(d)).unwrap();
        }
        let file = dir.join("conf/saved-dirs");
        let mut p = Picker::new(Some(file.clone()), Target::Cwd, "");
        p.jump(&dir.display().to_string());
        let key = |code| KeyEvent::new(code, ratatui::crossterm::event::KeyModifiers::NONE);
        // ./, ../, a, b
        for code in [KeyCode::Down, KeyCode::Down, KeyCode::Char('s'), KeyCode::Down, KeyCode::Char('s')] {
            assert_eq!(p.on_key(key(code)), Done::Stay, "s never leaves the screen nor changes the folder");
        }
        assert_eq!(load_from(&file), [dir.join("b"), dir.join("a")]);
        assert_eq!(p.saved, load_from(&file), "the list on screen is the one on disk");
        assert!(p.note.as_ref().is_some_and(|n| !n.error && n.text.contains("2 saved")));

        // s on ./ saves the folder being browsed.
        p.on_key(key(KeyCode::Home));
        p.on_key(key(KeyCode::Char('s')));
        assert_eq!(load_from(&file)[0], dir);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_field_picker_lists_zips_and_hands_back_the_pick_without_changing_dir() {
        let dir = temp("field");
        fs::create_dir(dir.join("batch_001")).unwrap();
        for f in ["b.ZIP", "a.zip", "notes.txt"] {
            fs::write(dir.join(f), b"").unwrap();
        }
        let file = dir.join("conf/saved-dirs");
        let key = |code| KeyEvent::new(code, ratatui::crossterm::event::KeyModifiers::NONE);

        // Opens where the typed file is, with that file highlighted.
        let typed = dir.join("b.ZIP");
        let mut p = Picker::new(Some(file.clone()), Target::Field { files: &["zip"] }, &typed.display().to_string());
        assert_eq!((p.pane, p.at.as_deref()), (Pane::Browse, Some(dir.as_path())));
        let names: Vec<_> = p
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Dir { name, .. } | Row::File { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["batch_001", "a.zip", "b.ZIP"], "folders first, then zips only");
        assert_eq!(p.rows[p.row], Row::File { name: "b.ZIP".into(), path: typed.clone() });
        assert_eq!(p.on_key(key(KeyCode::Enter)), Done::Picked(typed));
        assert!(load_from(&file).is_empty(), "a file is not a saved folder");

        // A folder field lists no files; picking a folder keeps it for later.
        let mut p = Picker::new(Some(file.clone()), Target::Field { files: &[] }, &dir.display().to_string());
        assert!(!p.rows.iter().any(|r| matches!(r, Row::File { .. })));
        assert_eq!(p.on_key(key(KeyCode::Down)), Done::Stay);
        assert_eq!(p.on_key(key(KeyCode::Down)), Done::Stay);
        assert_eq!(p.on_key(key(KeyCode::Char(' '))), Done::Picked(dir.join("batch_001")));
        assert_eq!(load_from(&file), [dir.join("batch_001")]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_saved_folder_is_refused_and_can_be_removed() {
        let dir = temp("missing");
        let file = dir.join("saved-dirs");
        save_to(&file, &[dir.join("gone")]).unwrap();
        let mut p = Picker::new(Some(file.clone()), Target::Cwd, "");
        assert_eq!(p.pane, Pane::Saved);
        let key = |code| KeyEvent::new(code, ratatui::crossterm::event::KeyModifiers::NONE);
        assert_eq!(p.on_key(key(KeyCode::Enter)), Done::Stay);
        assert!(p.note.as_ref().is_some_and(|n| n.error && n.text.contains("no longer exists")));
        assert_eq!(p.on_key(key(KeyCode::Char('d'))), Done::Stay);
        assert!(p.saved.is_empty() && load_from(&file).is_empty());
        assert_eq!(p.pane, Pane::Browse, "nothing left to pick from");
        let _ = fs::remove_dir_all(&dir);
    }
}
