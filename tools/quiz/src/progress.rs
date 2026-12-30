//! What the user already knows: a question answered right a few times in a
//! row, without looking it up in the browser, rests for a while. Kept in the
//! data folder, so that it lasts from one run to the next.

use crate::questions::Question;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Right answers in a row, without the browser, before a question rests.
pub const IN_A_ROW: u32 = 3;
/// How long it rests, in seconds.
pub const REST: u64 = 7 * 24 * 60 * 60;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Outcome {
    /// Right, and the browser was not opened.
    Known,
    /// Right, after a look in the browser.
    LookedUp,
    /// Wrong too many times: the answer was shown.
    Missed,
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
struct Item {
    in_a_row: u32,
    /// Seconds since 1970 until which the question is not asked.
    rests_until: u64,
}

pub struct Progress {
    /// None: kept in memory only.
    file: Option<PathBuf>,
    items: HashMap<String, Item>,
}

impl Progress {
    /// The saved progress; nothing when there is none or it cannot be read.
    pub fn load() -> Progress {
        let file = dirs::data_dir().map(|d| d.join("sec-tools").join("quiz-progress.json"));
        let text = file.as_ref().and_then(|f| fs::read_to_string(f).ok()).unwrap_or_default();
        let value: Value = serde_json::from_str(&text).unwrap_or_default();
        let items = value
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, v)| {
                let number = |name: &str| v.get(name).and_then(Value::as_u64).unwrap_or(0);
                (key.clone(), Item { in_a_row: number("in_a_row") as u32, rests_until: number("rests_until") })
            })
            .collect();
        Progress { file, items }
    }

    #[cfg(test)]
    pub fn in_memory() -> Progress {
        Progress { file: None, items: HashMap::new() }
    }

    pub fn resting(&self, question: &Question, now: u64) -> bool {
        self.items.get(&key(question)).is_some_and(|item| item.rests_until > now)
    }

    /// How many of these rest now.
    pub fn resting_count(&self, questions: &[Question], now: u64) -> usize {
        questions.iter().filter(|q| self.resting(q, now)).count()
    }

    /// Remember how a question went. Returns what to tell the user, and
    /// whether the question now rests.
    pub fn record(&mut self, question: &Question, outcome: Outcome, now: u64) -> (String, bool) {
        let item = self.items.entry(key(question)).or_default();
        let (note, rests) = match outcome {
            Outcome::Known if item.in_a_row + 1 >= IN_A_ROW => {
                *item = Item { in_a_row: 0, rests_until: now + REST };
                (format!("Right {IN_A_ROW} times in a row without the browser: this question rests for a week."), true)
            }
            Outcome::Known => {
                item.in_a_row += 1;
                let left = IN_A_ROW - item.in_a_row;
                (format!("Right {} time(s) in a row without the browser; {left} more and it rests for a week.", item.in_a_row), false)
            }
            Outcome::LookedUp | Outcome::Missed => {
                let note = match (outcome, item.in_a_row) {
                    (_, 0) => String::new(),
                    (Outcome::LookedUp, _) => "Looked up in the browser: the count of right answers starts again.".to_string(),
                    _ => "The count of right answers starts again.".to_string(),
                };
                item.in_a_row = 0;
                (note, false)
            }
        };
        self.save(now);
        (note, rests)
    }

    /// Best effort: progress that cannot be saved is only lost at the end.
    fn save(&mut self, now: u64) {
        // What says nothing any more is left out.
        self.items.retain(|_, item| item.in_a_row > 0 || item.rests_until > now);
        let Some(file) = &self.file else { return };
        let all: Map<String, Value> = self
            .items
            .iter()
            .map(|(key, item)| (key.clone(), json!({ "in_a_row": item.in_a_row, "rests_until": item.rests_until })))
            .collect();
        if let Some(dir) = file.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(file, Value::Object(all).to_string());
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The same question in any file, by its words.
fn key(question: &Question) -> String {
    let digest = Sha256::digest(question.question.trim().as_bytes());
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(text: &str) -> Question {
        Question { question: text.into(), answer: String::new(), ..Question::default() }
    }

    #[test]
    fn three_right_answers_in_a_row_rest_a_question_for_a_week() {
        let (mut progress, q, now) = (Progress::in_memory(), question("q"), 1000);
        assert!(!progress.record(&q, Outcome::Known, now).1);
        assert!(!progress.record(&q, Outcome::Known, now).1);
        assert!(!progress.resting(&q, now));
        let (note, rests) = progress.record(&q, Outcome::Known, now);
        assert!(rests && note.contains("a week"));
        assert!(progress.resting(&q, now + REST - 1));
        assert!(!progress.resting(&q, now + REST));
        assert!(!progress.resting(&question("other"), now));
    }

    #[test]
    fn the_browser_or_a_miss_starts_the_count_again() {
        let (mut progress, q, now) = (Progress::in_memory(), question("q"), 1000);
        for breaker in [Outcome::LookedUp, Outcome::Missed] {
            progress.record(&q, Outcome::Known, now);
            progress.record(&q, Outcome::Known, now);
            assert!(!progress.record(&q, breaker, now).0.is_empty());
            assert!(!progress.record(&q, Outcome::Known, now).1, "after {breaker:?}");
            progress.record(&q, Outcome::Missed, now);
        }
        assert_eq!(progress.record(&q, Outcome::LookedUp, now).0, "", "nothing to start again");
    }

    #[test]
    fn progress_lasts_from_one_run_to_the_next() {
        let file = std::env::temp_dir().join(format!("quiz-progress-{}.json", std::process::id()));
        let q = question("  q ");
        let mut progress = Progress { file: Some(file.clone()), items: HashMap::new() };
        (0..IN_A_ROW).for_each(|_| drop(progress.record(&q, Outcome::Known, 1000)));
        let text = fs::read_to_string(&file).unwrap();
        let _ = fs::remove_file(&file);
        let value: Value = serde_json::from_str(&text).unwrap();
        let (key, item) = value.as_object().unwrap().iter().next().unwrap();
        assert_eq!(key, &super::key(&question("q")));
        assert_eq!(item["rests_until"], 1000 + REST);
    }
}
