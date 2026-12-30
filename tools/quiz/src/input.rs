//! Turning key presses into text: the keyboard map of the X server, and
//! Vietnamese typing, VNI or Telex. The input methods of the desktop cannot reach the
//! question screen, because it holds the keyboard.

use std::fs;
use unicode_normalization::UnicodeNormalization;

/// What one key press means.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Escape,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    F1,
    F2,
    F3,
    F12,
    /// Ctrl-U: empty the line.
    Clear,
}

#[cfg(target_os = "linux")]
/// The key symbol of F3.
pub const F3: u32 = 0xffc0;
#[cfg(target_os = "linux")]
/// The key symbol of F12.
pub const F12: u32 = 0xffc9;

#[cfg(target_os = "linux")]
const SHIFT: u16 = 1;
#[cfg(target_os = "linux")]
const CAPS: u16 = 2;
#[cfg(target_os = "linux")]
const CTRL: u16 = 4;
#[cfg(target_os = "linux")]
const ALT: u16 = 8;
#[cfg(target_os = "linux")]
const NUM: u16 = 16;

#[cfg(target_os = "linux")]
/// The keyboard map: `per_key` symbols for every key code from `first` on.
pub struct Keymap {
    pub first: u8,
    pub per_key: usize,
    pub syms: Vec<u32>,
}

#[cfg(target_os = "linux")]
impl Keymap {
    /// The key codes that give this symbol.
    pub fn codes(&self, sym: u32) -> Vec<u8> {
        let keys = self.syms.chunks(self.per_key.max(1)).enumerate();
        keys.filter(|(_, syms)| syms.contains(&sym)).filter_map(|(i, _)| u8::try_from(usize::from(self.first) + i).ok()).collect()
    }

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
            0xffff | 0xff9f => return Some(Key::Delete),
            // On their own keys, and on the keypad without Num Lock.
            0xff50 | 0xff95 => return Some(Key::Home),
            0xff51 | 0xff96 => return Some(Key::Left),
            0xff52 | 0xff97 => return Some(Key::Up),
            0xff53 | 0xff98 => return Some(Key::Right),
            0xff54 | 0xff99 => return Some(Key::Down),
            0xff57 | 0xff9c => return Some(Key::End),
            0xffbe => return Some(Key::F1),
            0xffbf => return Some(Key::F2),
            F3 => return Some(Key::F3),
            F12 => return Some(Key::F12),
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

#[cfg(target_os = "linux")]
fn to_char(sym: u32) -> Option<char> {
    match sym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(sym),
        // Keypad characters are ASCII with an offset.
        0xff80 | 0xffaa..=0xffb9 => char::from_u32(sym - 0xff80).map(|c| if c == '\0' { ' ' } else { c }),
        0x0100_0100..=0x0110_ffff => char::from_u32(sym - 0x0100_0000),
        _ => None,
    }
}

/// How Vietnamese is typed.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Typing {
    Vni,
    Telex,
    Off,
}

impl Typing {
    /// The way the user types everywhere else, as set in ibus-bamboo. Without
    /// that VNI, which leaves words without digits alone.
    pub fn of_user() -> Typing {
        let file = dirs::config_dir().map(|d| d.join("ibus-bamboo/ibus-bamboo.config.json"));
        let config = file.and_then(|f| fs::read(f).ok()).unwrap_or_default();
        Typing::from_bamboo(&config)
    }

    fn from_bamboo(config: &[u8]) -> Typing {
        let config: serde_json::Value = serde_json::from_slice(config).unwrap_or_default();
        match config["InputMethod"].as_str() {
            Some(name) if name.starts_with("Telex") => Typing::Telex,
            _ => Typing::Vni,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Typing::Vni => "VNI",
            Typing::Telex => "Telex",
            Typing::Off => "off",
        }
    }

    fn next(self) -> Typing {
        match self {
            Typing::Vni => Typing::Telex,
            Typing::Telex => Typing::Off,
            Typing::Off => Typing::Vni,
        }
    }

    /// Can this key be part of a word or change one?
    fn takes(self, c: char) -> bool {
        match self {
            Typing::Vni => c.is_alphabetic() || c.is_ascii_digit(),
            Typing::Telex => c.is_alphabetic(),
            Typing::Off => false,
        }
    }

    fn word(self, keys: &str) -> String {
        let mut word = String::new();
        match self {
            Typing::Vni => drop(vi::transform_buffer(&vi::VNI, keys.chars(), &mut word)),
            Typing::Telex => drop(vi::transform_buffer(&vi::TELEX, keys.chars(), &mut word)),
            Typing::Off => word.push_str(keys),
        }
        word
    }

    /// Keys that write this word, if there are any. English words often have
    /// none in Telex.
    fn keys(self, word: &str) -> Option<String> {
        let (mut keys, mut tone) = (String::new(), None);
        for c in word.nfd() {
            let (vni, telex) = match c {
                '\u{301}' => ('1', 's'),
                '\u{300}' => ('2', 'f'),
                '\u{309}' => ('3', 'r'),
                '\u{303}' => ('4', 'x'),
                '\u{323}' => ('5', 'j'),
                '\u{302}' => ('6', keys.chars().last()?.to_ascii_lowercase()),
                '\u{31b}' => ('7', 'w'),
                '\u{306}' => ('8', 'w'),
                'đ' | 'Đ' => {
                    keys.push(if c == 'đ' { 'd' } else { 'D' });
                    ('9', 'd')
                }
                _ => {
                    keys.push(c);
                    continue;
                }
            };
            let key = if self == Typing::Vni { vni } else { telex };
            match c {
                '\u{301}' | '\u{300}' | '\u{309}' | '\u{303}' | '\u{323}' => tone = Some(key),
                _ => keys.push(key),
            }
        }
        keys.extend(tone);
        (self.word(&keys) == word).then_some(keys)
    }
}

/// The answer being typed.
pub struct Line {
    text: Vec<char>,
    /// The next character goes in front of this one.
    cursor: usize,
    /// The keys of the word being typed, which ends at the cursor.
    raw: String,
    typing: Typing,
}

impl Line {
    pub fn new(typing: Typing) -> Line {
        Line { text: Vec::new(), cursor: 0, raw: String::new(), typing }
    }

    pub fn push(&mut self, c: char) {
        if !self.typing.takes(c) {
            return self.insert(c);
        }
        if self.raw.is_empty() {
            // Go on with the word in front of the cursor, to correct its marks.
            let letters = self.text[..self.cursor].iter().rev().take_while(|c| c.is_alphabetic()).count();
            let word: String = self.text[self.cursor - letters..self.cursor].iter().collect();
            self.raw = self.typing.keys(&word).unwrap_or_default();
        }
        if self.raw.is_empty() && !c.is_alphabetic() {
            return self.insert(c);
        }
        let old = self.typing.word(&self.raw);
        self.raw.push(c);
        let new = self.typing.word(&self.raw);
        if new == old {
            // Nothing to change in this word, such as no tone to take away.
            return self.insert(c);
        }
        let start = self.cursor - old.chars().count();
        self.text.splice(start..self.cursor, new.chars());
        self.cursor = start + new.chars().count();
    }

    fn insert(&mut self, c: char) {
        self.raw.clear();
        self.text.insert(self.cursor, c);
        self.cursor += 1;
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.move_to(self.cursor - 1);
            self.delete();
        }
    }

    pub fn delete(&mut self) {
        self.raw.clear();
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        }
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.move_to(0);
    }

    /// Move the cursor with a key; `rows` are the lengths of the lines on the
    /// screen.
    pub fn go(&mut self, key: Key, rows: &[usize]) {
        let (row, column) = place(self.cursor, rows);
        let start = |row: usize| rows[..row].iter().sum::<usize>();
        let to = match key {
            Key::Left => self.cursor.saturating_sub(1),
            Key::Right => self.cursor + 1,
            Key::Up if row == 0 => 0,
            Key::Up => start(row - 1) + column.min(rows[row - 1].saturating_sub(1)),
            Key::Down if row + 1 >= rows.len() => self.text.len(),
            // The end of a line in the middle is the start of the next one.
            Key::Down if row + 2 == rows.len() => start(row + 1) + column.min(rows[row + 1]),
            Key::Down => start(row + 1) + column.min(rows[row + 1].saturating_sub(1)),
            Key::Home => 0,
            Key::End => self.text.len(),
            _ => return,
        };
        self.move_to(to);
    }

    fn move_to(&mut self, to: usize) {
        self.raw.clear();
        self.cursor = to.min(self.text.len());
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn typing(&self) -> Typing {
        self.typing
    }

    pub fn switch_typing(&mut self) {
        self.raw.clear();
        self.typing = self.typing.next();
    }

    pub fn text(&self) -> String {
        self.text.iter().collect()
    }
}

/// The line and the column of the cursor, in lines of these lengths.
pub fn place(cursor: usize, rows: &[usize]) -> (usize, usize) {
    let mut column = cursor;
    for (row, len) in rows.iter().enumerate() {
        if column < *len || row + 1 == rows.len() {
            return (row, column);
        }
        column -= len;
    }
    (0, cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `<` is Backspace, `[` and `]` are the arrows to the left and right.
    fn press(line: &mut Line, keys: &str) {
        for c in keys.chars() {
            match c {
                '<' => line.backspace(),
                '[' => line.go(Key::Left, &[line.text.len()]),
                ']' => line.go(Key::Right, &[line.text.len()]),
                c => line.push(c),
            }
        }
    }

    fn typed(typing: Typing, keys: &str) -> String {
        let mut line = Line::new(typing);
        press(&mut line, keys);
        line.text()
    }

    #[test]
    fn writes_vietnamese_the_way_that_is_chosen() {
        assert_eq!(typed(Typing::Telex, "Tieengs Vieetj, ddungs 100%"), "Tiếng Việt, đúng 100%");
        assert_eq!(typed(Typing::Vni, "Tie61ng Viet65, d9ung1 100%"), "Tiếng Việt, đúng 100%");
        assert_eq!(typed(Typing::Vni, "nguoi72 d9u7o7c5 DUOC975 gio72"), "người được ĐƯỢC giờ");
        assert_eq!(typed(Typing::Off, "Tieengs Viet65"), "Tieengs Viet65");
    }

    #[test]
    fn vni_leaves_english_and_numbers_alone() {
        let text = "server http2 sha256 ipv4 port 80, 3 process 2024 utf8 top0";
        assert_eq!(typed(Typing::Vni, text), text);
        // The same digit twice writes the digit.
        assert_eq!(typed(Typing::Vni, "a11"), "a1");
    }

    #[test]
    fn a_word_can_be_corrected_later() {
        assert_eq!(typed(Typing::Vni, "vie65t<<t"), "vit");
        assert_eq!(typed(Typing::Vni, "vie65t<c"), "việc");
        // Other marks for a word that was finished before.
        assert_eq!(typed(Typing::Vni, "hoi thi[[[[3"), "hỏi thi");
        assert_eq!(typed(Typing::Vni, "tie61ng [2"), "tiềng ");
        assert_eq!(typed(Typing::Telex, "tieengs [f"), "tiềng ");
        assert_eq!(typed(Typing::Vni, "D9U7O7NG2<<NG"), "ĐƯỜNG");
        // No Telex keys write "tes": it stays as it is.
        assert_eq!(typed(Typing::Telex, "tesst<t"), "test");
    }

    #[test]
    fn every_word_gives_back_its_keys() {
        for word in "tiếng Việt được đường người giờ quyền nghiêng khuyến ngoặc thuỷ hoà ĐẦU trước xử ăn ở".split(' ') {
            for typing in [Typing::Vni, Typing::Telex] {
                let keys = typing.keys(word);
                assert_eq!(keys.map(|k| typing.word(&k)).as_deref(), Some(word), "{typing:?}");
            }
        }
        assert_eq!(Typing::Telex.keys("server"), None);
    }

    #[test]
    fn the_cursor_moves_and_edits_in_the_middle() {
        assert_eq!(typed(Typing::Vni, "ac[b"), "abc");
        assert_eq!(typed(Typing::Vni, "[<abc]]d[[["), "abcd");
        let mut line = Line::new(Typing::Vni);
        press(&mut line, "abcd");
        line.go(Key::Home, &[4]);
        line.delete();
        press(&mut line, "x");
        line.go(Key::End, &[4]);
        line.delete();
        press(&mut line, "y");
        assert_eq!(line.text(), "xbcdy");
        line.clear();
        assert_eq!((line.text().as_str(), line.cursor()), ("", 0));
    }

    #[test]
    fn up_and_down_follow_the_lines_on_the_screen() {
        let mut line = Line::new(Typing::Off);
        press(&mut line, "aaaa bb cccc dd");
        let rows = [5, 3, 7];
        let mut go = |key| {
            line.go(key, &rows);
            line.cursor()
        };
        assert_eq!([go(Key::Up), go(Key::Up), go(Key::Up)], [7, 2, 0]);
        assert_eq!([go(Key::Down), go(Key::Down), go(Key::Down), go(Key::Down)], [5, 8, 15, 15]);
        assert_eq!((place(5, &rows), place(15, &rows), place(0, &[0])), ((1, 0), (2, 7), (0, 0)));
    }

    #[test]
    fn typing_follows_bamboo_and_f2() {
        assert_eq!(Typing::from_bamboo(br#"{"InputMethod":"VNI"}"#), Typing::Vni);
        assert_eq!(Typing::from_bamboo(br#"{"InputMethod":"Telex 2"}"#), Typing::Telex);
        assert_eq!(Typing::from_bamboo(b""), Typing::Vni);
        let mut line = Line::new(Typing::Telex);
        press(&mut line, "vieetj ");
        line.switch_typing();
        press(&mut line, "test");
        assert_eq!((line.text().as_str(), line.typing()), ("việt test", Typing::Off));
    }

    #[cfg(target_os = "linux")]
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
        assert_eq!((map.key(10, NUM), map.key(10, 0)), (c('1'), Some(Key::End)));
        assert_eq!((map.key(11, 0), map.key(12, CTRL), map.key(8, CTRL)), (Some(Key::Enter), Some(Key::Clear), None));
        assert_eq!((map.key(7, 0), map.key(200, 0)), (None, None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn f3_is_found_on_its_keys() {
        let map = Keymap { first: 8, per_key: 2, syms: vec![0x61, 0x41, F3, 0, 0xff0d, 0, 0, F3] };
        assert_eq!(map.codes(F3), [9, 11]);
        assert_eq!(map.key(9, 0), Some(Key::F3));
    }
}
