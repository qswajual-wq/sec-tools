//! Watch the Downloads folder and move every new `.zip` / `.rar` file into
//! another folder.
//!
//! The folder is polled instead of using OS file events: polling behaves the
//! same on Linux, macOS and Windows, and it is what tells a finished download
//! from one still being written (see `Watcher::poll`).

use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

const ARCHIVE_EXTS: &[&str] = &["zip", "rar"];
/// Suffixes browsers add to a file that is still downloading.
const PARTIAL_SUFFIXES: &[&str] = &[".part", ".crdownload", ".download", ".opdownload"];

pub struct WatchOpts {
    /// Folder to watch; `None` means this system's Downloads folder.
    pub dir: Option<PathBuf>,
    /// Folder new archives are moved into; `None` means `default_dest()`.
    pub dest: Option<PathBuf>,
    pub interval: Duration,
}

/// The Downloads folder of the current user: the system's own setting on
/// Windows and on Linux (XDG user dirs), `~/Downloads` on macOS and as a fallback.
pub fn download_dir() -> Result<PathBuf> {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .context("cannot find the Downloads folder; pass the folder to watch explicitly")
}

/// The folder the program was started from: where the terminal stands.
pub fn default_dest() -> Result<PathBuf> {
    std::env::current_dir().context("cannot find the current folder; pass the destination explicitly")
}

/// Watch until `stop` becomes true. Progress is written to `out` line by line.
pub fn run_watch(opts: &WatchOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    let dir = match &opts.dir {
        Some(d) => d.clone(),
        None => download_dir()?,
    };
    if !dir.is_dir() {
        bail!("not a folder: {}", dir.display());
    }
    let dest = match &opts.dest {
        Some(d) => d.clone(),
        None => default_dest()?,
    };
    fs::create_dir_all(&dest).with_context(|| format!("cannot create {}", dest.display()))?;
    if dir.canonicalize()? == dest.canonicalize()? {
        bail!(
            "the watched folder and the destination are the same: {}\nStart sec-tools from the folder that should receive the files, or name a destination.",
            dir.display()
        );
    }

    let mut watcher = Watcher::new(&dir).with_context(|| format!("cannot read {}", dir.display()))?;
    writeln!(out, "Watching {} for new .zip and .rar files", dir.display())?;
    writeln!(out, "Moving them to {}", dest.display())?;
    if !watcher.known.is_empty() {
        writeln!(out, "{} archive(s) already there are left alone.", watcher.known.len())?;
    }
    out.flush()?;

    while !sleep_unless(stop, opts.interval) {
        watcher.poll(&dir, &dest, out)?;
        out.flush()?;
    }
    writeln!(out, "Stopped.")?;
    Ok(())
}

/// Sleep in short steps so a stop request is noticed quickly. Returns true
/// when asked to stop.
fn sleep_unless(stop: &AtomicBool, total: Duration) -> bool {
    let step = Duration::from_millis(100);
    let mut left = total.max(step);
    while !left.is_zero() {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let nap = left.min(step);
        thread::sleep(nap);
        left -= nap;
    }
    stop.load(Ordering::Relaxed)
}

struct Watcher {
    /// Archives that were there before watching started: never moved.
    known: HashSet<OsString>,
    /// New archives with the size and time seen at the previous poll.
    pending: HashMap<OsString, (u64, SystemTime)>,
    /// Archives whose move failed, so the problem is reported only once.
    warned: HashSet<OsString>,
}

struct Found {
    name: OsString,
    path: PathBuf,
    stamp: (u64, SystemTime),
}

impl Watcher {
    fn new(dir: &Path) -> io::Result<Self> {
        let known = archives(dir)?.into_iter().map(|f| f.name).collect();
        Ok(Watcher { known, pending: HashMap::new(), warned: HashSet::new() })
    }

    /// Look once. A new archive is moved when it is finished: not empty, no
    /// browser "still downloading" file next to it, and size and time
    /// unchanged since the previous poll.
    fn poll(&mut self, dir: &Path, dest: &Path, out: &mut dyn Write) -> Result<()> {
        let found = match archives(dir) {
            Ok(found) => found,
            Err(e) => {
                writeln!(out, "cannot read {}: {e} (will retry)", dir.display())?;
                return Ok(());
            }
        };
        // Forget files that are gone, so downloading the same name again counts as new.
        let present: HashSet<&OsString> = found.iter().map(|f| &f.name).collect();
        self.known.retain(|n| present.contains(n));
        self.pending.retain(|n, _| present.contains(n));
        self.warned.retain(|n| present.contains(n));

        for file in found {
            if self.known.contains(&file.name) {
                continue;
            }
            // Firefox reserves the final name with an empty file while it downloads.
            if file.stamp.0 == 0 || still_downloading(&file.path) {
                self.pending.remove(&file.name);
                continue;
            }
            if self.pending.get(&file.name) != Some(&file.stamp) {
                self.pending.insert(file.name, file.stamp);
                continue;
            }
            let shown = file.name.to_string_lossy().into_owned();
            match move_into(&file.path, dest) {
                Ok(to) => {
                    writeln!(out, "moved {shown} -> {}", to.display())?;
                    self.pending.remove(&file.name);
                    self.warned.remove(&file.name);
                }
                Err(e) => {
                    // Typically still open in another program; try again next time.
                    if self.warned.insert(file.name) {
                        writeln!(out, "cannot move {shown} yet: {e:#} (will retry)")?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Zip and rar files directly inside `dir`.
fn archives(dir: &Path) -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let is_archive = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ARCHIVE_EXTS.iter().any(|a| e.eq_ignore_ascii_case(a)));
        // A file can vanish between listing and inspecting it.
        let Ok(meta) = entry.metadata() else { continue };
        if is_archive && meta.is_file() {
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push(Found { name: entry.file_name(), path, stamp: (meta.len(), modified) });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

fn still_downloading(path: &Path) -> bool {
    PARTIAL_SUFFIXES.iter().any(|suffix| {
        let mut partial = path.as_os_str().to_os_string();
        partial.push(suffix);
        Path::new(&partial).exists()
    })
}

/// Move `from` into `dest` without overwriting: a taken name gets " (1)", " (2)", ...
fn move_into(from: &Path, dest: &Path) -> Result<PathBuf> {
    let name = from.file_name().context("file has no name")?;
    let mut to = dest.join(name);
    let mut n = 0;
    while to.exists() {
        n += 1;
        let stem = from.file_stem().unwrap_or(name).to_string_lossy();
        let ext = from.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        to = dest.join(format!("{stem} ({n}){ext}"));
    }
    match fs::rename(from, &to) {
        Ok(()) => {}
        // Downloads and the destination are on different drives.
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            if let Err(e) = fs::copy(from, &to) {
                let _ = fs::remove_file(&to);
                return Err(e).with_context(|| format!("copy to {}", to.display()));
            }
            fs::remove_file(from).with_context(|| format!("remove {}", from.display()))?;
        }
        Err(e) => return Err(e.into()),
    }
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh pair of folders: (watched, destination).
    fn dirs_for(test: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("dlwatch-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (dir, dest) = (root.join("Downloads"), root.join("test test"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&dest).unwrap();
        (dir, dest)
    }

    fn poll(w: &mut Watcher, dir: &Path, dest: &Path) -> String {
        let mut out = Vec::new();
        w.poll(dir, dest, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn moves_a_new_archive_once_it_is_stable() {
        let (dir, dest) = dirs_for("stable");
        let mut w = Watcher::new(&dir).unwrap();
        fs::write(dir.join("a.zip"), b"data").unwrap();
        fs::write(dir.join("B.RAR"), b"data").unwrap();
        fs::write(dir.join("notes.txt"), b"data").unwrap();

        assert_eq!(poll(&mut w, &dir, &dest), "", "first sighting only records the file");
        assert!(dir.join("a.zip").exists());
        let log = poll(&mut w, &dir, &dest);
        assert!(log.contains("moved a.zip") && log.contains("moved B.RAR"), "{log}");
        assert_eq!(fs::read(dest.join("a.zip")).unwrap(), b"data");
        assert!(dest.join("B.RAR").exists());
        assert!(!dir.join("a.zip").exists() && !dir.join("B.RAR").exists());
        assert!(dir.join("notes.txt").exists(), "other files are not touched");
    }

    #[test]
    fn leaves_archives_that_were_already_there() {
        let (dir, dest) = dirs_for("existing");
        fs::write(dir.join("old.zip"), b"data").unwrap();
        let mut w = Watcher::new(&dir).unwrap();
        poll(&mut w, &dir, &dest);
        poll(&mut w, &dir, &dest);
        assert!(dir.join("old.zip").exists());

        // Deleted and downloaded again: now it is a new file.
        fs::remove_file(dir.join("old.zip")).unwrap();
        poll(&mut w, &dir, &dest);
        fs::write(dir.join("old.zip"), b"again").unwrap();
        poll(&mut w, &dir, &dest);
        poll(&mut w, &dir, &dest);
        assert!(dest.join("old.zip").exists());
    }

    #[test]
    fn waits_while_a_download_is_in_progress() {
        let (dir, dest) = dirs_for("partial");
        let mut w = Watcher::new(&dir).unwrap();

        // Firefox: empty placeholder under the final name.
        fs::write(dir.join("ff.zip"), b"").unwrap();
        // Chrome-style partial file next to the final name.
        fs::write(dir.join("cr.zip"), b"half").unwrap();
        fs::write(dir.join("cr.zip.crdownload"), b"half").unwrap();
        // A tool writing straight into the final name: it keeps growing.
        fs::write(dir.join("curl.zip"), b"1").unwrap();
        poll(&mut w, &dir, &dest);
        fs::write(dir.join("curl.zip"), b"12").unwrap();
        poll(&mut w, &dir, &dest);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0, "nothing is finished yet");

        fs::write(dir.join("ff.zip"), b"done").unwrap();
        fs::remove_file(dir.join("cr.zip.crdownload")).unwrap();
        poll(&mut w, &dir, &dest);
        poll(&mut w, &dir, &dest);
        for name in ["ff.zip", "cr.zip", "curl.zip"] {
            assert!(dest.join(name).exists(), "{name} should have been moved");
        }
    }

    #[test]
    fn does_not_overwrite_a_file_with_the_same_name() {
        let (dir, dest) = dirs_for("collision");
        fs::write(dest.join("a.zip"), b"first").unwrap();
        let mut w = Watcher::new(&dir).unwrap();
        fs::write(dir.join("a.zip"), b"second").unwrap();
        poll(&mut w, &dir, &dest);
        poll(&mut w, &dir, &dest);
        assert_eq!(fs::read(dest.join("a.zip")).unwrap(), b"first");
        assert_eq!(fs::read(dest.join("a (1).zip")).unwrap(), b"second");
    }

    #[test]
    fn run_watch_stops_when_asked_and_creates_the_destination() {
        let (dir, dest) = dirs_for("run");
        let dest = dest.join("made on demand");
        let stop = AtomicBool::new(true);
        let opts = WatchOpts { dir: Some(dir.clone()), dest: Some(dest.clone()), interval: Duration::from_secs(60) };
        let mut out = Vec::new();
        run_watch(&opts, &mut out, &stop).unwrap();
        let log = String::from_utf8(out).unwrap();
        assert!(log.contains("Watching") && log.contains("Stopped."), "{log}");
        assert!(dest.is_dir());

        let same = WatchOpts { dir: Some(dir.clone()), dest: Some(dir), interval: Duration::from_secs(1) };
        assert!(run_watch(&same, &mut Vec::new(), &stop).is_err());
    }
}
