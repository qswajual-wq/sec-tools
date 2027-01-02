//! Which output lines stand out, in the terminal UI and on the command line:
//! failures (red), warnings (yellow), steps (cyan) and what is done (green).

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Plain,
    /// A new step begins.
    Step,
    /// Something is done.
    Success,
    Warning,
    Error,
}

/// Judged by how the tools begin (and end) such lines, not by words anywhere
/// in them: a file may well be called `error.zip`.
pub fn of(line: &str) -> Tone {
    let text = without_time(line);
    let text = text.rsplit_once(ichigo::COUNTDOWN).map_or(text, |(text, _)| text).trim();
    let starts = |words: &[&str]| words.iter().any(|w| text.starts_with(w));
    let ends = |words: &[&str]| words.iter().any(|w| text.ends_with(w));
    if ends(&["(will retry)", "; trying again"])
        || starts(&["Warning:", "warning:", "skipped:", "Skipped (", "skip ", "Could not ", "done: only ", "ALMOST THE SAME: ", "SIMILAR: "])
    {
        Tone::Warning
    } else if starts(&["FAILED", "Error:", "error:", "DIFFERENT: ", "DUPLICATE: "]) || some_failed(text) {
        Tone::Error
    } else if text == "Started." || starts(&["Step ", "Waiting "]) {
        Tone::Step
    } else if matches!(text, "Finished." | "done" | "Got a new access cookie") || starts(&["done: ", "downloaded: ", "moved to: ", "SAME: "]) {
        Tone::Success
    } else {
        Tone::Plain
    }
}

/// A summary such as "3 translated, 0 uploaded earlier, 1 failed, 2 left".
fn some_failed(text: &str) -> bool {
    text.split(", ").skip(1).any(|part| {
        let mut words = part.split_whitespace();
        words.next().and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n > 0) && words.next() == Some("failed")
    })
}

/// The line without the "[31/12 23:59:59] " that `pack` puts in front.
fn without_time(line: &str) -> &str {
    let shape = b"[00/00 00:00:00] ";
    let stamped = line.len() >= shape.len()
        && line.bytes().zip(shape).all(|(b, s)| if *s == b'0' { b.is_ascii_digit() } else { b == *s });
    if stamped { &line[shape.len()..] } else { line }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_what_stands_out_from_the_rest() {
        for line in [
            "Error: not found: /x",
            "[01/01 14:03:22] FAILED: stopped at [2/3] batch_001/bad.zip: not uploaded",
            "    FAILED: not a valid zip",
            "FAILED (2):",
            "[01/01 14:03:22] 1 translated, 0 uploaded earlier, 1 failed, 1 left",
            "5 item(s) -> 3 zip(s) in out, 0 skipped, 2 failed",
        ] {
            assert_eq!(of(line), Tone::Error, "{line}");
        }
        for line in [
            "Warning: the access cookie could not be saved",
            "[01/01 14:03:22]     warning: cannot write .ichigo-uploaded",
            "    skipped: no images",
            "Skipped (1):",
            "[01/01 14:03:22]     download failed (timeout); trying again",
            "[01/01 14:03:22]     download failed (timeout); trying again  | next batch in 45 min",
            "cannot move a.zip yet: in use (will retry)",
            "    done: only 3 of 4 images translated (job j)",
        ] {
            assert_eq!(of(line), Tone::Warning, "{line}");
        }
        for line in ["[01/01 14:03:22] Started.", "[01/01 14:03:22] Step 1: rezip, at most 300 images per zip", "Waiting 1 h 05 min before batch_002: x"] {
            assert_eq!(of(line), Tone::Step, "{line}");
        }
        for line in ["    done: 4 of 4 images translated (job j)", "    downloaded: a.zip  (1 B)", "    moved to: /x/a.zip", "[01/01 14:03:22] Finished."] {
            assert_eq!(of(line), Tone::Success, "{line}");
        }
        for line in [
            "",
            "[01/01 14:03:22] [1/4] batch_001/Error 404.zip  (1.0 MB)",
            "[01/01 14:03:22] in/FAILED hero.zip  [zip]",
            "4 translated, 0 uploaded earlier, 0 failed, 0 left",
            "2 item(s) -> 4 zip(s) in out, 0 skipped, 0 failed",
        ] {
            assert_eq!(of(line), Tone::Plain, "{line}");
        }
    }
}
