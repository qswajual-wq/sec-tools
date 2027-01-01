//! `manga pack`, optionally followed by uploading the copies to ichigo.moe.
//! Every line it prints starts with the time. The first failure ends the run.

use anyhow::Result;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

/// Where translated zips are moved unless another folder is given.
const DONE_DIR: &str = if cfg!(windows) { r"D:\Workspace\mn\Translated\Done\P_2" } else { "/mnt/d/Workspace/mn/Translated/Done/P_2" };

/// The usual folder for translated zips, on a machine that has it.
pub fn done_dir() -> Option<String> {
    std::path::Path::new(DONE_DIR).is_dir().then(|| DONE_DIR.to_string())
}

/// Copy the zips into batch folders, then upload the copies batch by batch
/// when `upload` is given. A dry run uploads nothing.
pub fn run(opts: &zipsort::PackOpts, upload: Option<&ichigo::UploadOpts>, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    let mut out = Stamped { out, line: Vec::new() };
    let res = steps(opts, upload, &mut out, stop);
    match &res {
        Ok(()) => writeln!(out, "Finished.")?,
        Err(e) => writeln!(out, "FAILED: {e:#}")?,
    }
    res
}

fn steps(opts: &zipsort::PackOpts, upload: Option<&ichigo::UploadOpts>, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    writeln!(out, "Started.")?;
    // An expired login is renewed first: if that fails, nothing is copied.
    let upload = match upload {
        Some(upload) if !opts.dry_run => Some(upload.renewed(out)?),
        other => other.cloned(),
    };
    let batches = zipsort::run_pack(opts, out)?;
    let Some(upload) = upload else { return Ok(()) };
    writeln!(out)?;
    if opts.dry_run {
        writeln!(out, "Dry run: nothing uploaded.")?;
        return Ok(());
    }
    let zips: Vec<PathBuf> = batches.into_iter().flatten().collect();
    ichigo::run_upload(&zips, &upload, out, stop)
}

/// Puts the local date and time in front of every line that is not empty.
struct Stamped<'a> {
    out: &'a mut dyn Write,
    /// The line so far, until its end arrives.
    line: Vec<u8>,
}

impl Write for Stamped<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for part in buf.split_inclusive(|b| *b == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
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
    fn an_unreadable_zip_stops_the_run_before_anything_is_copied() {
        let root = std::env::temp_dir().join(format!("sec-tools-badzip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("in")).unwrap();
        std::fs::write(root.join("in/bad.zip"), b"no zip").unwrap();
        let opts = zipsort::PackOpts {
            inputs: vec![root.join("in")],
            out: root.join("out"),
            max: 300,
            prefix: "batch".to_string(),
            dry_run: false,
        };
        let mut out = Vec::new();
        assert!(run(&opts, None, &mut out, &AtomicBool::new(false)).is_err());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("] FAILED: cannot read") && text.contains("bad.zip"), "{text}");
        assert!(!root.join("out").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
