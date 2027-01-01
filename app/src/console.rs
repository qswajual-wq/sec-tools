//! What the tools print on the command line: lines that matter in
//! color, and progress that stays on one line.

use crate::tone::{self, Tone};
use std::io::{self, Write};

/// A line that ends in `\r` is progress: the next one takes its place. When
/// the output is not a terminal (a file, a pipe) progress is left out, and
/// there are no colors.
pub struct Console<'a> {
    out: &'a mut dyn Write,
    /// Columns of the terminal, if it is one.
    width: Option<usize>,
    colors: bool,
    line: Vec<u8>,
    /// Columns taken by the progress on screen.
    shown: usize,
}

impl<'a> Console<'a> {
    pub fn new(out: &'a mut dyn Write, is_terminal: bool) -> Console<'a> {
        let width = is_terminal.then(|| ratatui::crossterm::terminal::size().map_or(80, |(columns, _)| usize::from(columns)));
        // https://no-color.org
        let wanted = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
        Console { out, width, colors: is_terminal && wanted && ansi(), line: Vec::new(), shown: 0 }
    }
}

/// Whether the terminal knows color codes. Asking switches them on in the
/// older Windows console.
fn ansi() -> bool {
    #[cfg(windows)]
    return ratatui::crossterm::ansi_support::supports_ansi();
    #[cfg(not(windows))]
    true
}

fn paint(text: &str, tone: Tone) -> String {
    let code = match tone {
        Tone::Plain => return text.to_string(),
        Tone::Step => 36,
        Tone::Success => 32,
        Tone::Warning => 33,
        Tone::Error => 31,
    };
    format!("\x1b[{code}m{text}\x1b[0m")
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
            let tone = if self.colors { tone::of(&text) } else { Tone::Plain };
            // Spaces wipe what is left of a longer line before.
            let old = self.shown;
            if *b == b'\n' {
                if old > 0 {
                    write!(self.out, "\r{:old$}\r", "")?;
                }
                writeln!(self.out, "{}", paint(&text, tone))?;
                self.shown = 0;
            } else if let Some(width) = self.width {
                // A line that wraps could not be replaced.
                let text: String = text.chars().take(width.saturating_sub(1)).collect();
                write!(self.out, "\r{}", paint(&format!("{text:old$}"), tone))?;
                self.out.flush()?;
                self.shown = old.max(text.chars().count());
            }
        }
        Ok(buf.len())
    }

    /// Also shows a line that has not ended, such as a question.
    fn flush(&mut self) -> io::Result<()> {
        self.out.write_all(&std::mem::take(&mut self.line))?;
        self.out.flush()
    }
}

impl Drop for Console<'_> {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(text: &str, width: Option<usize>, colors: bool) -> String {
        let mut raw = Vec::new();
        write!(Console { out: &mut raw, width, colors, line: Vec::new(), shown: 0 }, "{text}").unwrap();
        String::from_utf8(raw).unwrap()
    }

    #[test]
    fn replaces_progress_or_leaves_it_out() {
        let text = "a\n10 percent\r20%\rnext\nb\n";
        assert_eq!(show(text, None, false), "a\nnext\nb\n");
        assert_eq!(show(text, Some(80), true), "a\n\r10 percent\r20%       \r          \rnext\nb\n");
        assert_eq!(show(text, Some(5), true), "a\n\r10 p\r20% \r    \rnext\nb\n", "cut off where it would wrap");
    }

    #[test]
    fn colors_only_on_a_terminal() {
        let text = "ok\nError: x\nWarning: y\nStep 1: z\nFinished.\nName: ";
        assert_eq!(show(text, Some(80), true), "ok\n\x1b[31mError: x\x1b[0m\n\x1b[33mWarning: y\x1b[0m\n\x1b[36mStep 1: z\x1b[0m\n\x1b[32mFinished.\x1b[0m\nName: ");
        assert_eq!(show(text, None, false), text);
    }
}
