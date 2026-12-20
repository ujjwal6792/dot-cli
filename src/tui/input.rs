//! The one text input every field uses: the text, where the cursor is, and
//! the keys that edit it. Enter, Esc and Backspace stay actions of the field's
//! table; the input takes the keys no row binds: characters, ←/→, Home/End
//! and Delete, and with Ctrl or Alt the word and line keys of [`EDIT_KEYS`].

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// What drawing puts at the cursor.
pub const CURSOR: char = '█';

/// The editing keys every text field takes, fixed (no `[keys]` name reaches
/// them), as `?` lists them.
pub const EDIT_KEYS: [(&str, &str); 6] = [
    (
        "←/→  Home/End",
        "Move by character, to the start or end of the line",
    ),
    ("Ctrl-←/→  Alt-b/f", "Move by word"),
    ("Delete", "Delete the character after the cursor"),
    ("Ctrl-W  Alt-Backspace", "Delete the word before the cursor"),
    ("Alt-d", "Delete the word after the cursor"),
    (
        "Ctrl-U  Ctrl-K",
        "Delete to the start or the end of the line",
    ),
];

/// A letter or digit of a word, or a mark (an accent) drawn on one.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() || unicode_width::UnicodeWidthChar::width(c) == Some(0)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    text: String,
    /// The cursor, as a byte offset on a character boundary.
    at: usize,
    kind: Kind,
    mask: Mask,
}

/// Which part of the text is drawn as bullets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mask {
    #[default]
    None,
    All,
    /// "NAME VALUE": the value after the first space.
    AfterSpace,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Line,
    /// Line breaks are kept (the commit message).
    Lines,
    /// Spaces are refused (a remote's name).
    Word,
}

/// What a key or a paste did to the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edited {
    Text,
    Cursor,
    Nothing,
}

impl Edited {
    pub fn text(self) -> bool {
        self == Edited::Text
    }
}

impl TextInput {
    /// A one-line input holding `text`, the cursor after it.
    pub fn new(text: impl Into<String>) -> Self {
        Self::of(text.into(), Kind::Line)
    }

    /// An input that keeps line breaks.
    pub fn lines(text: impl Into<String>) -> Self {
        Self::of(text.into(), Kind::Lines)
    }

    /// A one-line input that refuses spaces.
    pub fn word(text: impl Into<String>) -> Self {
        Self::of(text.into(), Kind::Word)
    }

    fn of(text: String, kind: Kind) -> Self {
        let at = text.len();
        TextInput {
            text,
            at,
            kind,
            mask: Mask::None,
        }
    }

    /// The same input, drawn with `mask`.
    pub fn masked(mut self, mask: Mask) -> Self {
        self.mask = mask;
        self
    }

    /// Where the masked part starts, if any of the text is masked.
    fn mask_start(&self) -> Option<usize> {
        match self.mask {
            Mask::None => None,
            Mask::All => Some(0),
            Mask::AfterSpace => self.text.find(' ').map(|i| i + 1),
        }
    }

    /// The text as drawn: the masked part one bullet per character as seen.
    pub fn drawn(&self, bullet: char) -> String {
        match self.mask_start() {
            None => self.text.clone(),
            Some(m) => {
                let mut out = self.text[..m].to_string();
                out.extend(self.text[m..].graphemes(true).map(|_| bullet));
                out
            }
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn into_text(self) -> String {
        self.text
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.at = 0;
    }

    /// One character at the cursor; control characters and, in a word,
    /// spaces are refused.
    pub fn insert(&mut self, c: char) -> Edited {
        let refused = match self.kind {
            Kind::Lines => c.is_control() && c != '\n',
            Kind::Line => c.is_control(),
            Kind::Word => c.is_control() || c.is_whitespace(),
        };
        if refused {
            return Edited::Nothing;
        }
        self.text.insert(self.at, c);
        self.at += c.len_utf8();
        Edited::Text
    }

    /// A line break at the cursor, when the input keeps them.
    pub fn new_line(&mut self) -> Edited {
        self.insert('\n')
    }

    /// Pasted text at the cursor: an input with lines keeps its line breaks,
    /// a one-line input takes the first line.
    pub fn paste(&mut self, text: &str) -> Edited {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = if self.kind == Kind::Lines {
            text
        } else {
            text.lines().next().unwrap_or("").to_string()
        };
        let mut edited = Edited::Nothing;
        for c in text.chars() {
            if self.insert(c).text() {
                edited = Edited::Text;
            }
        }
        edited
    }

    /// The length of the character as seen (a grapheme cluster, so `e` with
    /// its accent) before the cursor.
    fn before(&self) -> Option<usize> {
        self.text[..self.at]
            .graphemes(true)
            .next_back()
            .map(str::len)
    }

    /// The length of the character as seen after the cursor.
    fn after(&self) -> Option<usize> {
        self.text[self.at..].graphemes(true).next().map(str::len)
    }

    /// Backspace: the character before the cursor.
    pub fn delete_back(&mut self) -> Edited {
        match self.before() {
            Some(n) => self.cut(self.at - n, self.at),
            None => Edited::Nothing,
        }
    }

    /// The fixed editing keys [`TextInput::key`] takes past characters: a
    /// row bound to one would take it from the field.
    pub fn edits(code: KeyCode, mods: KeyModifiers) -> bool {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        match code {
            KeyCode::Char('w' | 'u' | 'k') => ctrl,
            KeyCode::Char('d' | 'b' | 'f') => alt && !ctrl,
            KeyCode::Backspace => ctrl || alt,
            KeyCode::Left | KeyCode::Right => true,
            KeyCode::Home | KeyCode::End | KeyCode::Delete => !ctrl && !alt,
            _ => false,
        }
    }

    /// A key no row of the field's table binds.
    pub fn key(&mut self, key: &KeyEvent) -> Edited {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let before = self.at;
        match key.code {
            KeyCode::Char('w') if ctrl => return self.cut(self.word_start(), self.at),
            KeyCode::Backspace if ctrl || alt => return self.cut(self.word_start(), self.at),
            KeyCode::Char('d') if alt => return self.cut(self.at, self.word_end()),
            KeyCode::Char('u') if ctrl => return self.cut(self.line_start(), self.at),
            KeyCode::Char('k') if ctrl => return self.cut(self.at, self.line_end()),
            KeyCode::Char('b') if alt => self.at = self.word_start(),
            KeyCode::Char('f') if alt => self.at = self.word_end(),
            KeyCode::Left if ctrl || alt => self.at = self.word_start(),
            KeyCode::Right if ctrl || alt => self.at = self.word_end(),
            _ if ctrl || alt => return Edited::Nothing,
            KeyCode::Char(c) => return self.insert(c),
            KeyCode::Delete => {
                return match self.after() {
                    Some(n) => self.cut(self.at, self.at + n),
                    None => Edited::Nothing,
                };
            }
            KeyCode::Left => {
                if let Some(n) = self.before() {
                    self.at -= n;
                }
            }
            KeyCode::Right => {
                if let Some(n) = self.after() {
                    self.at += n;
                }
            }
            KeyCode::Home => self.at = self.line_start(),
            KeyCode::End => self.at = self.line_end(),
            _ => {}
        }
        if self.at == before {
            Edited::Nothing
        } else {
            Edited::Cursor
        }
    }

    /// Remove `from..to`, leaving the cursor at `from`. A cut that takes the
    /// space before a masked value would show the value: it is refused.
    fn cut(&mut self, from: usize, to: usize) -> Edited {
        if from == to {
            return Edited::Nothing;
        }
        if self.mask == Mask::AfterSpace
            && let Some(m) = self.mask_start()
            && (from..to).contains(&(m - 1))
            && m < self.text.len()
        {
            return Edited::Nothing;
        }
        self.text.replace_range(from..to, "");
        self.at = from;
        Edited::Text
    }

    fn line_start(&self) -> usize {
        self.text[..self.at].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.at
            + self.text[self.at..]
                .find('\n')
                .unwrap_or(self.text.len() - self.at)
    }

    /// The start of the word before the cursor, spaces before it skipped. A
    /// masked part is one word, so its word breaks stay hidden.
    fn word_start(&self) -> usize {
        match self.mask_start() {
            Some(m) if self.at > m => return m,
            _ => {}
        }
        let before = self.text[..self.at].trim_end_matches(|c: char| !in_word(c));
        before
            .char_indices()
            .rev()
            .find(|(_, c)| !in_word(*c))
            .map_or(0, |(i, c)| i + c.len_utf8())
    }

    /// The end of the word after the cursor, spaces before it skipped; a
    /// masked part is one word.
    fn word_end(&self) -> usize {
        let end = self.plain_word_end();
        match self.mask_start() {
            Some(m) if end > m => self.text.len(),
            _ => end,
        }
    }

    fn plain_word_end(&self) -> usize {
        let after = &self.text[self.at..];
        let skipped = after.len() - after.trim_start_matches(|c: char| !in_word(c)).len();
        let rest = &after[skipped..];
        self.at + skipped + rest.find(|c: char| !in_word(c)).unwrap_or(rest.len())
    }

    /// `shown` (the text, or the text masked one character for one) with
    /// [`CURSOR`] where the cursor is.
    pub fn with_cursor(&self, shown: &str) -> String {
        let at = self.text[..self.at].graphemes(true).count();
        let mut out: String = shown.graphemes(true).take(at).collect();
        out.push(CURSOR);
        out.extend(shown.graphemes(true).skip(at));
        out
    }

    /// The text with the cursor.
    pub fn shown(&self) -> String {
        self.with_cursor(&self.text)
    }

    /// [`TextInput::with_cursor`] cut to `width` terminal columns around the
    /// cursor, for a line that does not wrap: the end shows while the cursor
    /// is there, and the window scrolls left as the cursor goes past its
    /// start. A wide character cut by an edge is left out.
    pub fn fit(&self, shown: &str, width: usize) -> String {
        let line = self.with_cursor(shown);
        let total = line.width();
        if total <= width {
            return line;
        }
        let at = self.text[..self.at].graphemes(true).count();
        let cursor: usize = line.graphemes(true).take(at).map(str::width).sum();
        let skip = (total - width).min(cursor);
        let mut col = 0;
        let mut out = String::new();
        for g in line.graphemes(true) {
            let w = g.width();
            if col >= skip && col + w <= skip + width {
                out.push_str(g);
            }
            col += w;
        }
        out
    }
}

impl std::ops::Deref for TextInput {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Display for TextInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(i: &mut TextInput, code: KeyCode) -> Edited {
        i.key(&KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn typing_after_moving_left_inserts_in_the_middle() {
        let mut i = TextInput::new("fix the bug");
        for _ in 0.."bug".len() {
            press(&mut i, KeyCode::Left);
        }
        "nasty ".chars().for_each(|c| assert!(i.insert(c).text()));
        assert_eq!(i.text(), "fix the nasty bug");
        assert_eq!(i.shown(), "fix the nasty █bug");
        press(&mut i, KeyCode::Delete);
        i.delete_back();
        assert_eq!(i.text(), "fix the nastyug");
    }

    #[test]
    fn home_and_end_stay_on_the_cursors_line() {
        let mut i = TextInput::lines("Subject\n\nBody");
        press(&mut i, KeyCode::Home);
        i.insert('>');
        press(&mut i, KeyCode::End);
        assert_eq!(i.shown(), "Subject\n\n>Body█");
    }

    #[test]
    fn a_paste_keeps_line_breaks_only_where_the_input_has_lines() {
        let mut line = TextInput::new("");
        line.paste("one\rtwo");
        let mut lines = TextInput::lines("");
        lines.paste("one\r\ntwo");
        let mut word = TextInput::word("");
        word.paste("my origin\nx");
        assert_eq!(
            (line.text(), lines.text(), word.text()),
            ("one", "one\ntwo", "myorigin")
        );
    }

    #[test]
    fn ctrl_w_deletes_the_word_before_and_ctrl_k_the_rest_of_the_line() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let mut i = TextInput::new("git commit --amend now");
        press(&mut i, KeyCode::Home);
        i.key(&KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
        i.key(&KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
        assert_eq!(i.shown(), "git commit█ --amend now");
        i.key(&ctrl('w'));
        assert_eq!(i.shown(), "git █ --amend now");
        i.key(&ctrl('k'));
        i.key(&KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT));
        i.key(&ctrl('u'));
        assert_eq!(i.shown(), "█git ");
    }

    #[test]
    fn a_long_line_scrolls_to_keep_the_cursor_in_view() {
        let mut i = TextInput::new("abcdefghij");
        assert_eq!(i.fit(&i.clone(), 5), "ghij█");
        for _ in 0..8 {
            press(&mut i, KeyCode::Left);
        }
        assert_eq!(i.fit(&i.clone(), 5), "█cdef");
    }

    #[test]
    fn a_masked_input_shows_the_cursor_among_the_bullets() {
        let mut i = TextInput::new("pässwort");
        press(&mut i, KeyCode::Home);
        press(&mut i, KeyCode::Right);
        press(&mut i, KeyCode::Right);
        assert_eq!(i.with_cursor(&"•".repeat(i.chars().count())), "••█••••••");
    }

    #[test]
    fn wide_text_past_the_right_edge_keeps_the_cursor_on_screen() {
        let mut i = TextInput::new("");
        for c in "東京都千代田区丸の内一丁目".chars() {
            i.insert(c);
        }
        let shown = i.fit(&i, 10);
        assert!(shown.width() <= 10, "{shown}");
        assert!(shown.ends_with("目█"), "{shown}");
        for _ in 0..12 {
            press(&mut i, KeyCode::Left);
        }
        let shown = i.fit(&i, 10);
        assert!(shown.width() <= 10 && shown.starts_with("█京"), "{shown}");
    }

    #[test]
    fn an_accent_typed_as_its_own_mark_moves_and_deletes_with_its_letter() {
        let mut i = TextInput::new("cafe\u{301}!");
        press(&mut i, KeyCode::Left);
        press(&mut i, KeyCode::Left);
        assert_eq!(i.shown(), "caf█e\u{301}!");
        press(&mut i, KeyCode::Delete);
        assert_eq!(i.text(), "caf!");
        let mut i = TextInput::new("cafe\u{301}");
        i.delete_back();
        assert_eq!(i.text(), "caf");
    }
}
