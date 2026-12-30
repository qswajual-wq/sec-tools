//! One question on the screen, whatever the screen is made of: what was typed,
//! what Claude said, and the picture of it all.

use crate::claude::{self, Verdict};
use crate::input::{self, Key, Line, Typing};
use crate::password;
use crate::progress::Outcome;
use crate::questions::Question;
use crate::text::{Canvas, Fonts};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;

use anyhow::Result;

/// Wrong answers to one question before its answer is shown and another comes.
pub const TRIES: u32 = 3;

pub const BACK: u32 = 0x14171c;
pub(crate) const BOX: u32 = 0x262b33;
pub(crate) const TEXT: u32 = 0xf2f4f7;
pub(crate) const DIM: u32 = 0x98a2b3;
pub(crate) const GREEN: u32 = 0x6ce9a6;
pub(crate) const RED: u32 = 0xfda29b;
pub(crate) const AMBER: u32 = 0xfec84b;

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

#[derive(Debug)]
pub(crate) enum Phase {
    Typing,
    Checking,
    Correct,
    /// Too many wrong answers: the answer is shown.
    Missed,
    NotChecked(String),
}

/// Where the questions come from, and where it is told how each went.
pub trait Source {
    fn next(&mut self) -> Question;
    /// Returns what to tell the user about it.
    fn record(&mut self, question: &Question, outcome: Outcome) -> String;
}

/// One stay on the question screen.
pub(crate) struct Round<'a> {
    pub(crate) question: Question,
    pub(crate) line: Line,
    /// The lengths of the lines of the answer, as last drawn.
    pub(crate) rows: RefCell<Vec<usize>>,
    pub(crate) tries: u32,
    pub(crate) phase: Phase,
    pub(crate) feedback: String,
    /// The password being typed, while F1 has its field open.
    pub(crate) password: Option<String>,
    pub(crate) password_note: String,
    pub(crate) verdict: Option<mpsc::Receiver<Result<Verdict>>>,
    /// Ends a check that is still running when the screen opens.
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) model: &'a str,
    /// F3 was pressed: the browser is wanted.
    pub(crate) browse: bool,
    /// What became of the browser, when there is something to say.
    pub(crate) browser_note: String,
    /// F3 was pressed for this question.
    pub(crate) looked_up: bool,
    /// How the question went, once that is known; taken by `ask`.
    pub(crate) outcome: Option<Outcome>,
    /// What that changed for the question.
    pub(crate) progress_note: String,
}

impl Drop for Round<'_> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl<'a> Round<'a> {
    pub(crate) fn new(question: Question, typing: Typing, model: &'a str) -> Round<'a> {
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
            looked_up: false,
            outcome: None,
            progress_note: String::new(),
        }
    }

    pub(crate) fn on_key(&mut self, key: Key, next: &mut dyn FnMut() -> Question) -> Option<End> {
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
            (self.browse, self.looked_up) = (true, true);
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
                self.progress_note.clear();
                (self.tries, self.looked_up) = (0, false);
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
    pub(crate) fn take_verdict(&mut self) -> bool {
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
                let phase = match verdict.correct {
                    true => Phase::Correct,
                    false if self.tries >= TRIES => Phase::Missed,
                    false => Phase::Typing,
                };
                self.outcome = match phase {
                    Phase::Correct if self.looked_up => Some(Outcome::LookedUp),
                    Phase::Correct => Some(Outcome::Known),
                    Phase::Missed => Some(Outcome::Missed),
                    _ => None,
                };
                phase
            }
        };
        true
    }

    /// The text under the answer: color and content of each paragraph.
    pub(crate) fn notes(&self) -> Vec<(u32, String)> {
        let reference = || match self.question.answer.as_str() {
            "" => "The file gives no answer to this question.".to_string(),
            answer => format!("Answer: {answer}"),
        };
        let wrong = || (RED, format!("Not right yet. {}", self.feedback));
        let mut notes = match &self.phase {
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
        };
        if !self.progress_note.is_empty() {
            notes.insert(notes.len().saturating_sub(1), (DIM, self.progress_note.clone()));
        }
        notes
    }

    /// Draw on a canvas of the size of a monitor. Long questions get smaller
    /// letters, so that everything fits.
    pub(crate) fn draw(&self, fonts: &mut Fonts, width: usize, height: usize) -> Canvas {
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
        if !self.question.topic.is_empty() {
            para(&mut canvas, fonts, &self.question.topic, &mut y, size * 0.9, AMBER);
            y += step * 0.15;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn question(n: &str) -> Question {
        Question { question: format!("q{n}"), answer: format!("a{n}"), ..Question::default() }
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
    fn how_a_question_went_is_told_once() {
        let mut next = || question("2");
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        judge(&mut round, said(false));
        assert_eq!(round.outcome, None, "tries are left");
        judge(&mut round, said(true));
        assert_eq!(round.outcome.take(), Some(Outcome::Known));
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        round.on_key(Key::F3, &mut next);
        judge(&mut round, said(true));
        assert_eq!(round.outcome, Some(Outcome::LookedUp));
        let mut round = Round::new(question("1"), Typing::Vni, "opus");
        round.on_key(Key::F3, &mut next);
        (0..TRIES).for_each(|_| judge(&mut round, said(false)));
        assert_eq!(round.outcome, Some(Outcome::Missed));
        // The next question starts without the browser.
        round.on_key(Key::Enter, &mut next);
        judge(&mut round, said(true));
        assert_eq!(round.outcome, Some(Outcome::Known));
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
