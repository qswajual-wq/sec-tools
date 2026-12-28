//! Turning key presses into text: the keyboard map of the X server, and
//! Vietnamese Telex. The input methods of the desktop cannot reach the
//! question screen, because it holds the keyboard.

/// What one key press means.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Escape,
    F1,
    F2,
    F12,
    /// Ctrl-U: empty the line.
    Clear,
}

const SHIFT: u16 = 1;
const CAPS: u16 = 2;
const CTRL: u16 = 4;
const ALT: u16 = 8;
const NUM: u16 = 16;

/// The keyboard map: `per_key` symbols for every key code from `first` on.
pub struct Keymap {
    pub first: u8,
    pub per_key: usize,
    pub syms: Vec<u32>,
}

impl Keymap {
    pub fn key(&self, code: u8, state: u16) -> Option<Key> {
        let start = usize::from(code.checked_sub(self.first)?) * self.per_key;
        let syms = self.syms.get(start..start + self.per_key)?;
        let sym = |i: usize| syms.get(i).copied().unwrap_or(0);
        // The second layout, when it is the active one, sits in columns 2 and 3.
        let base = if (state >> 13) & 3 == 1 && sym(2) != 0 { 2 } else { 0 };
        let (plain, shifted) = (sym(base), sym(base + 1));
        let shift = state & SHIFT != 0;
        let keypad = (0xff80..=0xffb9).contains(&shifted);
        let upper = if keypad { shift != (state & NUM != 0) } else { shift };
        let sym = if upper && shifted != 0 { shifted } else { plain };
        match sym {
            0xff0d | 0xff8d => return Some(Key::Enter),
            0xff08 => return Some(Key::Backspace),
            0xff1b => return Some(Key::Escape),
            0xffbe => return Some(Key::F1),
            0xffbf => return Some(Key::F2),
            0xffc9 => return Some(Key::F12),
            _ => {}
        }
        let c = to_char(sym)?;
        if state & CTRL != 0 {
            return (c.eq_ignore_ascii_case(&'u')).then_some(Key::Clear);
        }
        if state & ALT != 0 {
            return None;
        }
        let one = |mut it: std::char::ToUppercase| it.next().filter(|_| it.next().is_none());
        let c = match (state & CAPS != 0, c.is_lowercase()) {
            (true, true) => one(c.to_uppercase()).unwrap_or(c),
            (true, false) if shift && c.is_uppercase() => c.to_lowercase().next().unwrap_or(c),
            // A map that lists only the small letter.
            (false, true) if shift && shifted == 0 => one(c.to_uppercase()).unwrap_or(c),
            _ => c,
        };
        Some(Key::Char(c))
    }
}

fn to_char(sym: u32) -> Option<char> {
    match sym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(sym),
        // Keypad characters are ASCII with an offset.
        0xff80 | 0xffaa..=0xffb9 => char::from_u32(sym - 0xff80).map(|c| if c == '\0' { ' ' } else { c }),
        0x0100_0100..=0x0110_ffff => char::from_u32(sym - 0x0100_0000),
        _ => None,
    }
}

/// The answer being typed.
#[derive(Default)]
pub struct Line {
    /// Everything before the word being typed.
    done: String,
    /// The keys of the word being typed.
    raw: String,
    pub telex: bool,
}

impl Line {
    pub fn push(&mut self, c: char) {
        if self.telex && c.is_alphabetic() {
            self.raw.push(c);
        } else {
            self.settle();
            self.done.push(c);
        }
    }

    pub fn backspace(&mut self) {
        self.settle();
        self.done.pop();
    }

    pub fn clear(&mut self) {
        self.done.clear();
        self.raw.clear();
    }

    pub fn toggle_telex(&mut self) {
        self.settle();
        self.telex = !self.telex;
    }

    pub fn text(&self) -> String {
        let mut text = self.done.clone();
        if !self.raw.is_empty() {
            vi::transform_buffer(&vi::TELEX, self.raw.chars(), &mut text);
        }
        text
    }

    fn settle(&mut self) {
        self.done = self.text();
        self.raw.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(telex: bool, keys: &str) -> String {
        let mut line = Line { telex, ..Line::default() };
        keys.chars().for_each(|c| if c == '<' { line.backspace() } else { line.push(c) });
        line.text()
    }

    #[test]
    fn telex_writes_vietnamese_only_when_on() {
        assert_eq!(typed(true, "Tieengs Vieetj, ddungs 100%"), "Tiếng Việt, đúng 100%");
        assert_eq!(typed(false, "Tieengs Vieetj"), "Tieengs Vieetj");
        assert_eq!(typed(true, "Vieetj<<t"), "Vit");
    }

    #[test]
    fn switching_telex_keeps_what_is_written() {
        let mut line = Line { telex: true, ..Line::default() };
        "vieetj ".chars().for_each(|c| line.push(c));
        line.toggle_telex();
        "test".chars().for_each(|c| line.push(c));
        assert_eq!(line.text(), "việt test");
        line.clear();
        assert_eq!(line.text(), "");
    }

    #[test]
    fn keys_follow_shift_caps_and_num_lock() {
        // Codes 8..: a, 1, keypad 1, Return, u.
        let map = Keymap {
            first: 8,
            per_key: 2,
            syms: vec![0x61, 0x41, 0x31, 0x21, 0xff9c, 0xffb1, 0xff0d, 0, 0x75, 0x55],
        };
        let c = |c| Some(Key::Char(c));
        assert_eq!((map.key(8, 0), map.key(8, SHIFT), map.key(8, CAPS), map.key(8, SHIFT | CAPS)), (c('a'), c('A'), c('A'), c('a')));
        assert_eq!((map.key(9, 0), map.key(9, SHIFT), map.key(9, CAPS)), (c('1'), c('!'), c('1')));
        assert_eq!((map.key(10, NUM), map.key(10, 0)), (c('1'), None));
        assert_eq!((map.key(11, 0), map.key(12, CTRL), map.key(8, CTRL)), (Some(Key::Enter), Some(Key::Clear), None));
        assert_eq!((map.key(7, 0), map.key(200, 0)), (None, None));
    }
}
