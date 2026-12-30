//! Study by force: from time to time a question covers the whole screen and
//! holds the keyboard and mouse until it is answered. Claude checks the answer.
//!
//! This makes the user of the machine study; it is not a security lock. The
//! screen opens again when the program ends for any reason, because the X
//! server drops the window and the grabs together with the connection.

use anyhow::Result;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[cfg(target_os = "linux")]
mod activity;
#[cfg(target_os = "linux")]
mod browser;
#[cfg(target_os = "linux")]
mod claude;
#[cfg(target_os = "linux")]
mod history;
#[cfg(target_os = "linux")]
mod input;
#[cfg(target_os = "linux")]
mod password;
#[cfg(target_os = "linux")]
mod questions;
#[cfg(target_os = "linux")]
mod run;
#[cfg(target_os = "linux")]
mod screen;
#[cfg(target_os = "linux")]
mod sessions;
#[cfg(target_os = "linux")]
mod text;
#[cfg(target_os = "linux")]
mod vscode;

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
    #[cfg(target_os = "linux")]
    return run::start(opts, out, stop);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (opts, out, stop);
        anyhow::bail!("quiz only works on Linux with X11 for now")
    }
}

/// Print the questions of a file, or the ones that come with the tool, without
/// locking anything.
pub fn run_check(file: Option<&std::path::Path>, model: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    #[cfg(target_os = "linux")]
    return run::check(file, model, out, stop);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, model, out, stop);
        anyhow::bail!("quiz only works on Linux with X11 for now")
    }
}

/// Show live whether the window in front counts as work or as free time.
pub fn run_activity(out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    #[cfg(target_os = "linux")]
    return run::activity(out, stop);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (out, stop);
        anyhow::bail!("quiz only works on Linux with X11 for now")
    }
}
