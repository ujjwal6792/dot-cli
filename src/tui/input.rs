//! The one text input every field uses: the text, where the cursor is, and
//! the keys that edit it. Enter, Esc and Backspace stay actions of the field's
//! table; the input takes the keys no row binds: characters, ←/→, Home/End
//! and Delete.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What drawing puts at the cursor.
pub const CURSOR: char = '█';

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInput {
    text: String,
    /// The cursor, as a byte offset on a character boundary.
    at: usize,
    kind: Kind,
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
        TextInput { text, at, kind }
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
        let text = if self.kind == Kind::Lines {
            text.replace("\r\n", "\n").replace('\r', "\n")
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

    /// Backspace: the character before the cursor.
    pub fn delete_back(&mut self) -> Edited {
        match self.text[..self.at].chars().next_back() {
            Some(c) => {
                self.at -= c.len_utf8();
                self.text.remove(self.at);
                Edited::Text
            }
            None => Edited::Nothing,
        }
    }

    /// A key no row of the field's table binds.
    pub fn key(&mut self, key: &KeyEvent) -> Edited {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Edited::Nothing;
        }
        let before = self.at;
        match key.code {
            KeyCode::Char(c) => return self.insert(c),
            KeyCode::Delete => {
                if self.at == self.text.len() {
                    return Edited::Nothing;
                }
                self.text.remove(self.at);
                return Edited::Text;
            }
            KeyCode::Left => {
                if let Some(c) = self.text[..self.at].chars().next_back() {
                    self.at -= c.len_utf8();
                }
            }
            KeyCode::Right => {
                if let Some(c) = self.text[self.at..].chars().next() {
                    self.at += c.len_utf8();
                }
            }
            KeyCode::Home => self.at = self.text[..self.at].rfind('\n').map_or(0, |i| i + 1),
            KeyCode::End => {
                self.at += self.text[self.at..]
                    .find('\n')
                    .unwrap_or(self.text.len() - self.at)
            }
            _ => {}
        }
        if self.at == before {
            Edited::Nothing
        } else {
            Edited::Cursor
        }
    }

    /// `shown` (the text, or the text masked one character for one) with
    /// [`CURSOR`] where the cursor is.
    pub fn with_cursor(&self, shown: &str) -> String {
        let at = self.text[..self.at].chars().count();
        let mut out: String = shown.chars().take(at).collect();
        out.push(CURSOR);
        out.extend(shown.chars().skip(at));
        out
    }

    /// The text with the cursor.
    pub fn shown(&self) -> String {
        self.with_cursor(&self.text)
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
        line.paste("one\r\ntwo");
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
    fn a_masked_input_shows_the_cursor_among_the_bullets() {
        let mut i = TextInput::new("pässwort");
        press(&mut i, KeyCode::Home);
        press(&mut i, KeyCode::Right);
        press(&mut i, KeyCode::Right);
        assert_eq!(i.with_cursor(&"•".repeat(i.chars().count())), "••█••••••");
    }
}
