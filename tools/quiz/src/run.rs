//! When to ask, and what to do around a question.

use crate::activity::{Hold, Rules, State, HOTKEY_NAME};
use crate::desktop::{self, Desktop};
use crate::input::Typing;
use crate::progress::{self, Outcome, Progress};
use crate::questions::{self, Question};
use crate::round::{End, Source};
use crate::screen;
use crate::{claude, QuizOpts};
use anyhow::{bail, Result};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// How often to look at what the user is doing.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// How long to wait when the keyboard cannot be taken, as on the lock screen.
const BUSY_PAUSE: Duration = Duration::from_secs(60);

pub fn start(opts: &QuizOpts, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    // Always leaves time to stop the tool between two questions.
    if opts.min < Duration::from_secs(60) {
        bail!("the time between questions must be at least 1 minute");
    }
    if opts.min > opts.max {
        bail!("the shortest time between questions is longer than the longest");
    }
    // Everything a question needs is tried now, not when the screen is locked.
    desktop::check_session()?;
    screen::probe()?;
    if !claude::installed() {
        bail!("the claude command (Claude Code) is needed to check answers, but it does not run here");
    }
    let mut deck = Deck::new(questions::load(opts.file.as_deref(), &opts.model, out, stop)?, Progress::load());
    let from = opts.file.as_ref().map_or("the built-in set".to_string(), |f| f.display().to_string());
    writeln!(out, "{} question(s) from {from}, in random order", deck.all.len())?;
    match deck.progress.resting_count(&deck.all, progress::now()) {
        0 => {}
        n => writeln!(out, "{n} of them rest, answered right {} times in a row", progress::IN_A_ROW)?,
    }

    let desktop = Desktop::connect()?;
    if desktop.grab_hotkey()? {
        writeln!(out, "{HOTKEY_NAME}: a question right away")?;
    } else {
        writeln!(out, "{HOTKEY_NAME} is taken by another program: no question on demand")?;
    }
    let rules = Rules::load()?;
    let mut hold = Hold::default();
    // The hot key was pressed: ask now, whatever the user is doing.
    let mut wanted = false;
    let mut typing = Typing::of_user();
    // The first question of --now does not ask what the user is doing.
    let mut any_time = opts.now;
    let mut due = Instant::now();
    if !opts.now {
        due += announce(opts, out)?;
    }
    // Why the question that is due does not come, when that was already said.
    let mut told = None;
    loop {
        let now = Instant::now();
        let (front, idle) = desktop.look()?;
        hold.see(rules.judge(front.as_ref(), idle), now);
        let mut pause = LOOK_EVERY.min(due.saturating_duration_since(now));
        if now >= due {
            pause = LOOK_EVERY;
            let reason = if !wanted && desktop::microphone_in_use() {
                "the microphone is in use"
            } else if !wanted && !any_time && !opts.always && hold.working(now) {
                "you are working. It comes when you take a break"
            } else {
                wanted = false;
                let end = screen::ask(&mut deck, &mut typing, &opts.model, stop)?;
                for question in deck.rested.drain(..) {
                    writeln!(out, "Rests for a week: {question}")?;
                }
                // Pressed while the browser of the question was in front.
                desktop.hotkey_pressed()?;
                match end {
                    End::Busy => {
                        pause = BUSY_PAUSE;
                        "another program holds the keyboard"
                    }
                    End::Stopped => break,
                    end => {
                        match end {
                            End::Skipped => writeln!(out, "Skipped.")?,
                            End::Password => writeln!(out, "Unlocked with the password.")?,
                            End::NotChecked(reason) => writeln!(out, "Unlocked, the answer could not be checked: {reason}")?,
                            _ => writeln!(out, "Answered.")?,
                        }
                        (any_time, told) = (false, None);
                        due = Instant::now() + announce(opts, out)?;
                        continue;
                    }
                }
            };
            if told != Some(reason) {
                writeln!(out, "Question put off: {reason}.")?;
                out.flush()?;
                told = Some(reason);
            }
        }
        match wait(stop, &desktop, pause)? {
            Wake::Stop => break,
            Wake::Key => (wanted, due) = (true, Instant::now()),
            Wake::Time => {}
        }
    }
    writeln!(out, "Stopped.")?;
    Ok(())
}

/// Pick the time to the next question and say it.
fn announce(opts: &QuizOpts, out: &mut dyn Write) -> Result<Duration> {
    let wait = pick(opts.min, opts.max);
    writeln!(out, "Next question in {}.", minutes(wait))?;
    out.flush()?;
    Ok(wait)
}

/// Show live what each window in front counts as.
pub fn activity(out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    desktop::check_session()?;
    let (desktop, rules) = (Desktop::connect()?, Rules::load()?);
    writeln!(out, "Switch to other windows, then come back here to see what each one counts as.")?;
    if let Some(file) = Rules::file() {
        writeln!(out, "Change it with lines like `free: discord` or `free: ~/Learn` (folders in VS Code) in {}\n", file.display())?;
    }
    let mut last = None;
    loop {
        let (front, idle) = desktop.look()?;
        let seen = (rules.judge(front.as_ref(), idle), front);
        if last.as_ref() != Some(&seen) {
            let state = match seen.0 {
                State::Working => "working",
                State::Free => "free",
                State::Waiting => "waiting",
                State::Away => "away",
            };
            match &seen.1 {
                Some(f) => writeln!(out, "{state:<8} {}: {}", f.app, f.title.chars().filter(|c| !c.is_control()).take(80).collect::<String>())?,
                None => writeln!(out, "{state:<8} (no window)")?,
            }
            if let Some(host) = seen.1.as_ref().and_then(|f| f.host.as_ref()) {
                writeln!(out, "         on {host}")?;
            }
            for folder in seen.1.iter().flat_map(|f| &f.folders) {
                writeln!(out, "         in {}", folder.display())?;
            }
            if seen.1.as_ref().is_some_and(|f| f.claude) {
                writeln!(out, "         Claude is busy here: a break once nothing is touched for a minute")?;
            }
            out.flush()?;
            last = Some(seen);
        }
        if sleep_unless(stop, Duration::from_millis(500)) {
            return Ok(());
        }
    }
}


pub fn check(file: Option<&Path>, model: &str, out: &mut dyn Write, stop: &AtomicBool) -> Result<()> {
    let list = questions::load(file, model, out, stop)?;
    for (i, q) in list.iter().enumerate() {
        if !q.topic.is_empty() && (i == 0 || list[i - 1].topic != q.topic) {
            writeln!(out, "\n## {}\n", q.topic)?;
        }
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
    progress: Progress,
    /// Questions that began to rest, to be told.
    rested: Vec<String>,
}

impl Deck {
    fn new(all: Vec<Question>, progress: Progress) -> Deck {
        Deck { all, left: Vec::new(), last: None, progress, rested: Vec::new() }
    }
}

impl Source for Deck {
    fn next(&mut self) -> Question {
        let now = progress::now();
        let resting = |i: &usize| self.progress.resting(&self.all[*i], now);
        self.left.retain(|i| !resting(i));
        if self.left.is_empty() {
            self.left = (0..self.all.len()).filter(|i| !resting(i)).collect();
            // All of them rest: better one more time than no question.
            if self.left.is_empty() {
                self.left = (0..self.all.len()).collect();
            }
            // Not the same one twice in a row, unless it is the only one.
            if self.left.len() > 1 {
                self.left.retain(|i| Some(*i) != self.last);
            }
        }
        let at = self.left.swap_remove(random_below(self.left.len() as u64) as usize);
        self.last = Some(at);
        self.all[at].clone()
    }

    fn record(&mut self, question: &Question, outcome: Outcome) -> String {
        let (note, rests) = self.progress.record(question, outcome, progress::now());
        if rests {
            self.rested.push(question.question.chars().take(80).collect());
        }
        note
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

enum Wake {
    Time,
    Key,
    Stop,
}

/// Sleep, unless the hot key is pressed or the tool is stopped.
fn wait(stop: &AtomicBool, desktop: &Desktop, time: Duration) -> Result<Wake> {
    let end = Instant::now() + time;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(Wake::Stop);
        }
        if desktop.hotkey_pressed()? {
            return Ok(Wake::Key);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(Wake::Time);
        }
        thread::sleep(left.min(Duration::from_millis(100)));
    }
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
        let all: Vec<_> = (0..5).map(|i| Question { question: i.to_string(), answer: String::new(), ..Question::default() }).collect();
        let mut deck = Deck::new(all, Progress::in_memory());
        let mut first: Vec<_> = (0..5).map(|_| deck.next().question).collect();
        let last = first[4].clone();
        first.sort();
        assert_eq!(first, ["0", "1", "2", "3", "4"]);
        assert_ne!(deck.next().question, last);
        let mut one = Deck::new(vec![Question { question: "x".into(), answer: String::new(), ..Question::default() }], Progress::in_memory());
        assert_eq!((one.next().question, one.next().question), ("x".to_string(), "x".to_string()));
    }

    #[test]
    fn resting_questions_are_not_asked_until_all_rest() {
        let q = |s: &str| Question { question: s.into(), answer: String::new(), ..Question::default() };
        let mut deck = Deck::new(vec![q("a"), q("b")], Progress::in_memory());
        for _ in 0..progress::IN_A_ROW {
            deck.record(&q("a"), Outcome::Known);
        }
        assert_eq!(deck.rested, ["a"]);
        assert!((0..6).all(|_| deck.next().question == "b"));
        for _ in 0..progress::IN_A_ROW {
            deck.record(&q("b"), Outcome::Known);
        }
        let mut seen: Vec<_> = (0..20).map(|_| deck.next().question).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen, ["a", "b"], "all rest: asked anyway");
    }

    #[test]
    fn waits_stay_between_the_limits() {
        let (min, max) = (Duration::from_secs(60), Duration::from_secs(63));
        assert!((0..200).all(|_| (min..=max).contains(&pick(min, max))));
        assert_eq!(pick(min, min), min);
        assert_eq!((minutes(Duration::from_secs(45)), minutes(Duration::from_secs(1500))), ("45 seconds".into(), "25 minutes".into()));
    }
}
