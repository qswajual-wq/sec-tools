//! When to ask, and what to do around a question.

use crate::questions::{self, Question};
use crate::screen::{self, End};
use crate::{claude, password, QuizOpts};
use anyhow::{bail, Result};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// How long to wait when a question comes at a bad moment.
const PUT_OFF: Duration = Duration::from_secs(60);

pub fn start(opts: &QuizOpts, password: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    // Always leaves time to stop the tool between two questions.
    if opts.min < Duration::from_secs(60) {
        bail!("the time between questions must be at least 1 minute");
    }
    if opts.min > opts.max {
        bail!("the shortest time between questions is longer than the longest");
    }
    if !password::verify(password)? {
        bail!("wrong password");
    }
    // Everything a question needs is tried now, not when the screen is locked.
    if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland") {
        bail!("quiz cannot hold the keyboard on Wayland; choose an Xorg session on the login screen");
    }
    screen::probe()?;
    if !claude::installed() {
        bail!("the claude command (Claude Code) is needed to check answers, but it does not run here");
    }
    let mut deck = Deck::new(questions::load(&opts.file, &opts.model, out, stop)?);
    writeln!(out, "{} question(s) from {}", deck.all.len(), opts.file.display())?;

    let mut wait = if opts.now { Duration::ZERO } else { pick(opts.min, opts.max) };
    loop {
        if !wait.is_zero() {
            writeln!(out, "Next question in {}.", minutes(wait))?;
        }
        out.flush()?;
        if sleep_unless(stop, wait) {
            break;
        }
        let mut why = None;
        let end = loop {
            let end = if microphone_in_use() { None } else { Some(screen::ask(&mut || deck.next(), &opts.model, stop)?) };
            let reason = match end {
                Some(End::Busy) => "another program holds the keyboard",
                None => "the microphone is in use",
                Some(end) => break end,
            };
            if why != Some(reason) {
                writeln!(out, "Question put off: {reason}.")?;
                out.flush()?;
                why = Some(reason);
            }
            if sleep_unless(stop, PUT_OFF) {
                break End::Stopped;
            }
        };
        match end {
            End::Answered => writeln!(out, "Answered.")?,
            End::Password => writeln!(out, "Unlocked with the password.")?,
            End::NotChecked(reason) => writeln!(out, "Unlocked, the answer could not be checked: {reason}")?,
            End::Stopped | End::Busy => break,
        }
        wait = pick(opts.min, opts.max);
    }
    writeln!(out, "Stopped.")?;
    Ok(())
}

pub fn check(file: &Path, model: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    let list = questions::load(file, model, out, stop)?;
    for (i, q) in list.iter().enumerate() {
        let answer = if q.answer.is_empty() { "(none in the file)" } else { &q.answer };
        writeln!(out, "{}. {}\n   -> {}", i + 1, q.question.replace('\n', "\n   "), answer.replace('\n', "\n      "))?;
    }
    writeln!(out, "\n{} question(s)", list.len())?;
    Ok(())
}

/// Questions in random order; each comes once before any comes again.
struct Deck {
    all: Vec<Question>,
    left: Vec<usize>,
    last: Option<usize>,
}

impl Deck {
    fn new(all: Vec<Question>) -> Deck {
        Deck { all, left: Vec::new(), last: None }
    }

    fn next(&mut self) -> Question {
        if self.left.is_empty() {
            self.left = (0..self.all.len()).collect();
            // Not the same one twice in a row, unless it is the only one.
            if self.left.len() > 1 {
                self.left.retain(|i| Some(*i) != self.last);
            }
        }
        let at = self.left.swap_remove(random_below(self.left.len() as u64) as usize);
        self.last = Some(at);
        self.all[at].clone()
    }
}

fn random_below(limit: u64) -> u64 {
    // Without random numbers the order is dull, but everything still works.
    getrandom::u64().unwrap_or(0) % limit.max(1)
}

fn pick(min: Duration, max: Duration) -> Duration {
    min + Duration::from_secs(random_below((max - min).as_secs() + 1))
}

fn minutes(time: Duration) -> String {
    match time.as_secs() {
        s @ 0..=89 => format!("{s} seconds"),
        s => format!("{} minutes", (s + 30) / 60),
    }
}

/// Someone is likely in a call. ALSA knows it for every sound system, but not
/// for Bluetooth microphones.
fn microphone_in_use() -> bool {
    let list = |dir: &Path, start: &str, end: &str| -> Vec<_> {
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        let named = entries.filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(start) && n.ends_with(end)));
        named.map(|e| e.path()).collect()
    };
    let cards = list(Path::new("/proc/asound"), "card", "");
    let inputs = cards.iter().flat_map(|card| list(card, "pcm", "c")).flat_map(|pcm| list(&pcm, "sub", ""));
    inputs.into_iter().any(|sub| fs::read_to_string(sub.join("status")).is_ok_and(|s| s.contains("RUNNING")))
}

/// Returns true when asked to stop.
fn sleep_unless(stop: &AtomicBool, time: Duration) -> bool {
    let end = Instant::now() + time;
    loop {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        thread::sleep(left.min(Duration::from_millis(100)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_question_comes_before_any_repeats() {
        let all: Vec<_> = (0..5).map(|i| Question { question: i.to_string(), answer: String::new() }).collect();
        let mut deck = Deck::new(all);
        let mut first: Vec<_> = (0..5).map(|_| deck.next().question).collect();
        let last = first[4].clone();
        first.sort();
        assert_eq!(first, ["0", "1", "2", "3", "4"]);
        assert_ne!(deck.next().question, last);
        let mut one = Deck::new(vec![Question { question: "x".into(), answer: String::new() }]);
        assert_eq!((one.next().question, one.next().question), ("x".to_string(), "x".to_string()));
    }

    #[test]
    fn waits_stay_between_the_limits() {
        let (min, max) = (Duration::from_secs(60), Duration::from_secs(63));
        assert!((0..200).all(|_| (min..=max).contains(&pick(min, max))));
        assert_eq!(pick(min, min), min);
        assert_eq!((minutes(Duration::from_secs(45)), minutes(Duration::from_secs(1500))), ("45 seconds".into(), "25 minutes".into()));
    }
}
