//! Study by force: from time to time a question covers the whole screen and
//! holds the keyboard and mouse until it is answered. Claude checks the answer.
//!
//! This makes the user of the machine study; it is not a security lock. The
//! screen opens again when the program ends for any reason: the X server
//! drops the window and the grabs with the connection, and Windows drops the
//! window and the keyboard hook with the process.

use anyhow::Result;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

// Shared by every desktop the quiz runs on.
#[cfg(any(target_os = "linux", windows))]
mod activity;
#[cfg(any(target_os = "linux", windows))]
mod claude;
#[cfg(any(target_os = "linux", windows))]
mod history;
#[cfg(any(target_os = "linux", windows))]
mod input;
#[cfg(any(target_os = "linux", windows))]
mod progress;
#[cfg(any(target_os = "linux", windows))]
mod questions;
#[cfg(any(target_os = "linux", windows))]
mod round;
#[cfg(any(target_os = "linux", windows))]
mod run;
#[cfg(any(target_os = "linux", windows))]
mod sessions;
#[cfg(any(target_os = "linux", windows))]
mod text;
#[cfg(any(target_os = "linux", windows))]
mod vscode;

// The desktop itself: X11 on Linux, Win32 on Windows, with the same names.
#[cfg(target_os = "linux")]
mod browser;
#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "linux")]
mod password;
#[cfg(target_os = "linux")]
mod screen;
#[cfg(windows)]
#[path = "win/browser.rs"]
mod browser;
#[cfg(windows)]
#[path = "win/desktop.rs"]
mod desktop;
#[cfg(windows)]
#[path = "win/password.rs"]
mod password;
#[cfg(windows)]
#[path = "win/screen.rs"]
mod screen;

pub const DEFAULT_MODEL: &str = "opus";

pub struct QuizOpts {
    /// Markdown, text or PDF file the questions come from; `None` for the
    /// questions that come with the tool.
    pub file: Option<PathBuf>,
    /// The next question comes after a random time between these two.
    pub min: Duration,
    pub max: Duration,
    /// Ask the first question right away.
    pub now: bool,
    /// Ask also while the user is working, instead of waiting for a break.
    pub always: bool,
    /// Claude model that checks the answers, as `claude --model` takes it.
    pub model: String,
}

/// Ask questions until `stop` becomes true.
pub fn run_start(opts: &QuizOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    #[cfg(any(target_os = "linux", windows))]
    return run::start(opts, out, stop);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (opts, out, stop);
        anyhow::bail!("quiz only works on Linux with X11 and on Windows for now")
    }
}

/// Print the questions of a file, or the ones that come with the tool, without
/// locking anything.
pub fn run_check(file: Option<&std::path::Path>, model: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    #[cfg(any(target_os = "linux", windows))]
    return run::check(file, model, out, stop);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (file, model, out, stop);
        anyhow::bail!("quiz only works on Linux with X11 and on Windows for now")
    }
}

/// Show live whether the window in front counts as work or as free time.
pub fn run_activity(out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    #[cfg(any(target_os = "linux", windows))]
    return run::activity(out, stop);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (out, stop);
        anyhow::bail!("quiz only works on Linux with X11 and on Windows for now")
    }
}
