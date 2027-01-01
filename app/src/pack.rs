//! `manga pack`: bring every zip and folder into one shape (like `rezip`),
//! splitting what has too many images (like `split`), sort the new zips into
//! batch folders, and optionally have them translated on ichigo.moe.
//! Every line it prints starts with the time. The first failure ends the run.

use anyhow::{bail, Result};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Where translated zips are moved unless another folder is given.
const DONE_DIR: &str = if cfg!(windows) { r"D:\Workspace\mn\Translated\Done\P_2" } else { "/mnt/d/Workspace/mn/Translated/Done/P_2" };

/// The usual folder for translated zips, on a machine that has it.
pub fn done_dir() -> Option<String> {
    Path::new(DONE_DIR).is_dir().then(|| DONE_DIR.to_string())
}

/// Folder inside the output folder where the new zips are made.
const WORK_DIR: &str = "__pack_tmp";

/// Make the zips and sort them into batch folders, then upload them batch by
/// batch when `upload` is given. The originals are only read. A dry run
/// writes and uploads nothing.
pub fn run(
    inputs: Vec<PathBuf>,
    opts: &zipsort::PackOpts,
    upload: Option<&ichigo::UploadOpts>,
    out: &mut dyn Write,
    stop: &AtomicBool,
) -> Result<()> {
    let mut out = Stamped { out, line: Vec::new() };
    let res = steps(inputs, opts, upload, &mut out, stop);
    match &res {
        Ok(()) => writeln!(out, "Finished.")?,
        Err(e) => writeln!(out, "FAILED: {e:#}")?,
    }
    res
}

fn steps(
    inputs: Vec<PathBuf>,
    opts: &zipsort::PackOpts,
    upload: Option<&ichigo::UploadOpts>,
    out: &mut dyn Write,
    stop: &AtomicBool,
) -> Result<()> {
    writeln!(out, "Started.")?;
    if opts.max == 0 {
        bail!("Max images must be greater than 0");
    }
    // An expired login is renewed first: if that fails, nothing is written.
    let upload = match upload {
        Some(upload) if !opts.dry_run => Some(upload.renewed(out)?),
        other => other.cloned(),
    };
    writeln!(out, "Step 1: rezip, at most {} images per zip", opts.max)?;
    let work = opts.out.join(WORK_DIR);
    // Gone again at the end of this function, whatever happens.
    let _work = if opts.dry_run { None } else { Some(WorkDir::new(&work)?) };
    let rezip = rezip::RezipOpts { inputs, out: work, dry_run: opts.dry_run };
    let zips = rezip::run_rezip_split(&rezip, opts.max, &opts.out, out, stop)?;
    if zips.is_empty() {
        bail!("no images found: nothing to pack");
    }
    writeln!(out, "\nStep 2: sort into folders")?;
    let batches = zipsort::run_pack(zips, opts, out)?;
    let Some(upload) = upload else { return Ok(()) };
    writeln!(out, "\nStep 3: upload, translate, download")?;
    if opts.dry_run {
        writeln!(out, "Dry run: nothing uploaded.")?;
        return Ok(());
    }
    let zips: Vec<PathBuf> = batches.into_iter().flatten().collect();
    ichigo::run_upload(&zips, &upload, out, stop)
}

/// A folder that only this run writes to. It is made when the first zip is
/// written, and removed at the end with what is left in it.
struct WorkDir(PathBuf);

impl WorkDir {
    fn new(path: &Path) -> Result<WorkDir> {
        if path.exists() {
            bail!("{} is left from a run that was cut off; delete it and run again", path.display());
        }
        Ok(WorkDir(path.to_path_buf()))
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Shows progress on the command line. A line that ends in `\r` is replaced
/// by the next one; when the output is not a terminal (a file, a pipe) it is
/// left out.
pub struct Console<'a> {
    out: &'a mut dyn Write,
    /// Columns of the terminal, if it is one.
    width: Option<usize>,
    line: Vec<u8>,
    /// Columns taken by the progress on screen.
    shown: usize,
}

impl<'a> Console<'a> {
    pub fn new(out: &'a mut dyn Write, is_terminal: bool) -> Console<'a> {
        let width = is_terminal.then(|| ratatui::crossterm::terminal::size().map_or(80, |(columns, _)| usize::from(columns)));
        Console { out, width, line: Vec::new(), shown: 0 }
    }
}

impl Write for Console<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for b in buf {
            if !matches!(b, b'\n' | b'\r') {
                self.line.push(*b);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let text = String::from_utf8_lossy(&line);
            // Spaces wipe what is left of a longer line before.
            let old = self.shown;
            if *b == b'\n' {
                if old > 0 {
                    write!(self.out, "\r{:old$}\r", "")?;
                }
                writeln!(self.out, "{text}")?;
                self.shown = 0;
            } else if let Some(width) = self.width {
                // A line that wraps could not be replaced.
                let text: String = text.chars().take(width.saturating_sub(1)).collect();
                write!(self.out, "\r{text:old$}")?;
                self.out.flush()?;
                self.shown = old.max(text.chars().count());
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Puts the local date and time in front of every line that is not empty.
struct Stamped<'a> {
    out: &'a mut dyn Write,
    /// The line so far, until its end arrives.
    line: Vec<u8>,
}

impl Write for Stamped<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for part in buf.split_inclusive(|b| matches!(b, b'\n' | b'\r')) {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") || part.ends_with(b"\r") {
                let line = std::mem::take(&mut self.line);
                if line.len() > 1 {
                    write!(self.out, "[{}] ", chrono::Local::now().format("%d/%m %H:%M:%S"))?;
                }
                self.out.write_all(&line)?;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_starts_with_the_time() {
        let mut raw = Vec::new();
        let mut out = Stamped { out: &mut raw, line: Vec::new() };
        writeln!(out, "one {}", 1).unwrap();
        write!(out, "\n    two\nthree\n").unwrap();
        let text = String::from_utf8(raw).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!((lines.len(), lines[1]), (4, ""), "{text}");
        for (line, want) in [(lines[0], "one 1"), (lines[2], "    two"), (lines[3], "three")] {
            let (time, rest) = line.strip_prefix('[').unwrap().split_once("] ").unwrap();
            assert!(chrono::NaiveDateTime::parse_from_str(&format!("2027/{time}"), "%Y/%d/%m %H:%M:%S").is_ok(), "{line}");
            assert_eq!(rest, want);
        }
    }

    #[test]
    fn the_command_line_replaces_progress_or_leaves_it_out() {
        let show = |width| {
            let mut raw = Vec::new();
            let mut out = Console { out: &mut raw, width, line: Vec::new(), shown: 0 };
            write!(out, "a\n10 percent\r20%\rdone\nb\n").unwrap();
            String::from_utf8(raw).unwrap()
        };
        assert_eq!(show(None), "a\ndone\nb\n");
        assert_eq!(show(Some(80)), "a\n\r10 percent\r20%       \r          \rdone\nb\n");
        assert_eq!(show(Some(5)), "a\n\r10 p\r20% \r    \rdone\nb\n", "cut off where it would wrap");
    }

    /// Run without upload on `<root>/in`, into `<root>/out`.
    fn run_in(root: &Path, max: usize, dry_run: bool) -> (Result<()>, String) {
        let opts = zipsort::PackOpts { out: root.join("out"), max, prefix: "batch".to_string(), dry_run };
        let mut out = Vec::new();
        let res = run(vec![root.join("in")], &opts, None, &mut out, &AtomicBool::new(false));
        (res, String::from_utf8(out).unwrap())
    }

    fn temp(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("sec-tools-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("in")).unwrap();
        root
    }

    #[test]
    fn a_book_with_too_many_images_is_split_before_it_is_packed() {
        let root = temp("packsplit");
        for (book, pages) in [("big", 5), ("small", 1)] {
            std::fs::create_dir_all(root.join("in").join(book)).unwrap();
            for page in 1..=pages {
                std::fs::write(root.join("in").join(book).join(format!("{page}.png")), b"x").unwrap();
            }
        }
        let (res, text) = run_in(&root, 2, true);
        res.unwrap();
        assert!(text.contains("4 zips, 6 images -> 3 folders") && !root.join("out").exists(), "{text}");

        let (res, text) = run_in(&root, 2, false);
        res.unwrap_or_else(|e| panic!("{e:#}\n{text}"));
        assert!(text.contains("5 images, more than 2: split into 3 zips"), "{text}");
        for zip in ["batch_001/big_1.zip", "batch_002/big_2.zip", "batch_003/big_3.zip", "batch_003/small.zip"] {
            assert!(root.join("out").join(zip).exists(), "{zip}: {text}");
        }
        assert!(!root.join("out").join(WORK_DIR).exists(), "nothing temporary stays");
        assert!(root.join("in/big/5.png").exists(), "the originals stay");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_temporary_folder_from_before_is_not_touched() {
        let root = temp("leftover");
        std::fs::write(root.join("in/1.png"), b"x").unwrap();
        let old = root.join("out").join(WORK_DIR).join("old.zip");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, b"old").unwrap();
        let (res, _) = run_in(&root, 300, false);
        assert!(res.unwrap_err().to_string().contains("delete it and run again"));
        assert!(old.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_unreadable_zip_stops_the_run_before_anything_is_packed() {
        let root = temp("badzip");
        std::fs::write(root.join("in/bad.zip"), b"no zip").unwrap();
        let (res, text) = run_in(&root, 300, false);
        assert!(res.is_err());
        assert!(text.contains("] FAILED: ") && text.contains("bad.zip: not a valid zip"), "{text}");
        assert!(!root.join("out").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
